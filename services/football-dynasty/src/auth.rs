use async_trait::async_trait;
use axum::{
    extract::{Request, State},
    middleware::Next,
    response::Response,
};
use chrono::Utc;
use hmac::{Hmac, Mac};
use serde_json::Value;
use sha2::Sha256;
use std::collections::BTreeMap;
use url::form_urlencoded;

use crate::{errors::ApiError, state::AppState};

type HmacSha256 = Hmac<Sha256>;

#[derive(Clone, Copy, Debug)]
pub struct Identity {
    pub telegram_id: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum VerifyError {
    Invalid,
    Unavailable,
}

#[async_trait]
pub trait IdentityVerifier: Send + Sync {
    async fn verify(&self, init_data: &str) -> Result<i64, VerifyError>;
}

#[derive(Clone)]
pub struct TelegramIdentityVerifier {
    bot_token: String,
}

impl TelegramIdentityVerifier {
    pub fn new(bot_token: impl Into<String>) -> Result<Self, &'static str> {
        let bot_token = bot_token.into();
        if bot_token.trim().is_empty() {
            return Err("Telegram bot token must not be empty");
        }
        Ok(Self { bot_token })
    }
}

#[async_trait]
impl IdentityVerifier for TelegramIdentityVerifier {
    async fn verify(&self, init_data: &str) -> Result<i64, VerifyError> {
        verify_telegram_init_data(&self.bot_token, init_data, Utc::now().timestamp())
    }
}

fn decode_hash(value: &str) -> Result<Vec<u8>, VerifyError> {
    if value.len() != 64 || !value.is_ascii() {
        return Err(VerifyError::Invalid);
    }

    (0..value.len())
        .step_by(2)
        .map(|index| {
            u8::from_str_radix(&value[index..index + 2], 16).map_err(|_| VerifyError::Invalid)
        })
        .collect()
}

fn verify_telegram_init_data(
    bot_token: &str,
    init_data: &str,
    now_unix: i64,
) -> Result<i64, VerifyError> {
    if init_data.is_empty() || init_data.len() > 8192 || bot_token.is_empty() {
        return Err(VerifyError::Invalid);
    }

    let mut fields = BTreeMap::<String, String>::new();
    for (key, value) in form_urlencoded::parse(init_data.as_bytes()) {
        if key.is_empty()
            || fields
                .insert(key.into_owned(), value.into_owned())
                .is_some()
        {
            return Err(VerifyError::Invalid);
        }
    }

    let supplied_hash = decode_hash(
        fields
            .remove("hash")
            .as_deref()
            .ok_or(VerifyError::Invalid)?,
    )?;

    let auth_date = fields
        .get("auth_date")
        .and_then(|value| value.parse::<i64>().ok())
        .filter(|value| *value > 0)
        .ok_or(VerifyError::Invalid)?;
    if auth_date > now_unix.saturating_add(30) || now_unix.saturating_sub(auth_date) > 24 * 60 * 60
    {
        return Err(VerifyError::Invalid);
    }

    let user: Value = serde_json::from_str(fields.get("user").ok_or(VerifyError::Invalid)?)
        .map_err(|_| VerifyError::Invalid)?;
    let telegram_id = user
        .get("id")
        .and_then(Value::as_i64)
        .filter(|id| *id > 0)
        .ok_or(VerifyError::Invalid)?;

    let data_check_string = fields
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join("\n");

    // Telegram Mini Apps: secret_key = HMAC_SHA256("WebAppData", bot_token),
    // then verify HMAC_SHA256(secret_key, data_check_string) against the hash.
    let mut secret_mac =
        HmacSha256::new_from_slice(b"WebAppData").map_err(|_| VerifyError::Unavailable)?;
    secret_mac.update(bot_token.as_bytes());
    let secret_key = secret_mac.finalize().into_bytes();

    let mut data_mac =
        HmacSha256::new_from_slice(&secret_key).map_err(|_| VerifyError::Unavailable)?;
    data_mac.update(data_check_string.as_bytes());
    data_mac
        .verify_slice(&supplied_hash)
        .map_err(|_| VerifyError::Invalid)?;

    Ok(telegram_id)
}

pub async fn authenticate(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let init_data = request
        .headers()
        .get("x-tg-init-data")
        .and_then(|value| value.to_str().ok())
        .filter(|value| !value.is_empty() && value.len() <= 8192)
        .ok_or_else(ApiError::unauthorized)?;

    let telegram_id = match state.verifier.verify(init_data).await {
        Ok(id) => id,
        Err(VerifyError::Invalid) => return Err(ApiError::unauthorized()),
        Err(VerifyError::Unavailable) => return Err(ApiError::unavailable()),
    };

    request.extensions_mut().insert(Identity { telegram_id });
    Ok(next.run(request).await)
}

#[cfg(test)]
mod tests {
    use super::{HmacSha256, TelegramIdentityVerifier, VerifyError, verify_telegram_init_data};
    use hmac::Mac;
    use std::collections::BTreeMap;
    use url::form_urlencoded;

    fn signed_init_data(bot_token: &str, user_id: i64, auth_date: i64) -> String {
        let mut fields = BTreeMap::from([
            ("auth_date".to_string(), auth_date.to_string()),
            (
                "user".to_string(),
                format!(r#"{{"id":{user_id},"first_name":"Test"}}"#),
            ),
            ("query_id".to_string(), "AAE-test-query".to_string()),
        ]);
        let data_check_string = fields
            .iter()
            .map(|(key, value)| format!("{key}={value}"))
            .collect::<Vec<_>>()
            .join("\n");

        let mut secret_mac = HmacSha256::new_from_slice(b"WebAppData").unwrap();
        secret_mac.update(bot_token.as_bytes());
        let secret_key = secret_mac.finalize().into_bytes();

        let mut data_mac = HmacSha256::new_from_slice(&secret_key).unwrap();
        data_mac.update(data_check_string.as_bytes());
        let hash = data_mac
            .finalize()
            .into_bytes()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        fields.insert("hash".into(), hash);

        let mut serializer = form_urlencoded::Serializer::new(String::new());
        for (key, value) in fields {
            serializer.append_pair(&key, &value);
        }
        serializer.finish()
    }

    #[test]
    fn accepts_valid_telegram_init_data() {
        let init_data = signed_init_data("test-token", 123456789, 1_800_000_000);
        assert_eq!(
            verify_telegram_init_data("test-token", &init_data, 1_800_000_030),
            Ok(123456789)
        );
    }

    #[test]
    fn rejects_tampered_data_and_wrong_bot_token() {
        let init_data = signed_init_data("test-token", 123456789, 1_800_000_000);
        assert_eq!(
            verify_telegram_init_data("wrong-token", &init_data, 1_800_000_030),
            Err(VerifyError::Invalid)
        );
        let tampered = init_data.replace("123456789", "987654321");
        assert_eq!(
            verify_telegram_init_data("test-token", &tampered, 1_800_000_030),
            Err(VerifyError::Invalid)
        );
    }

    #[test]
    fn rejects_expired_and_future_auth_dates() {
        let expired = signed_init_data("test-token", 123456789, 1_700_000_000);
        assert_eq!(
            verify_telegram_init_data("test-token", &expired, 1_800_000_000),
            Err(VerifyError::Invalid)
        );
        let future = signed_init_data("test-token", 123456789, 1_800_000_100);
        assert_eq!(
            verify_telegram_init_data("test-token", &future, 1_800_000_000),
            Err(VerifyError::Invalid)
        );
    }

    #[test]
    fn rejects_duplicate_fields_and_malformed_payloads() {
        let init_data = signed_init_data("test-token", 123456789, 1_800_000_000);
        let duplicated = format!("{init_data}&auth_date=1800000000");
        assert_eq!(
            verify_telegram_init_data("test-token", &duplicated, 1_800_000_030),
            Err(VerifyError::Invalid)
        );
        assert_eq!(
            verify_telegram_init_data("test-token", "user=%7B%22id%22%3A1%7D", 1_800_000_030),
            Err(VerifyError::Invalid)
        );
    }

    #[tokio::test]
    async fn empty_bot_token_is_rejected_at_configuration_time() {
        assert!(TelegramIdentityVerifier::new(" ").is_err());
    }
}
