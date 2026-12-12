use chrono::Utc;
use hmac::{Hmac, Mac};
use serde_json::Value;
use sha2::Sha256;
use std::collections::BTreeMap;
use url::form_urlencoded;

type HmacSha256 = Hmac<Sha256>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TelegramAuthError {
    Invalid,
    Unavailable,
}

pub fn verify_init_data(bot_token: &str, init_data: &str) -> Result<i64, TelegramAuthError> {
    verify_init_data_at(bot_token, init_data, Utc::now().timestamp())
}

fn verify_init_data_at(
    bot_token: &str,
    init_data: &str,
    now_unix: i64,
) -> Result<i64, TelegramAuthError> {
    if bot_token.trim().is_empty() || init_data.is_empty() || init_data.len() > 8192 {
        return Err(TelegramAuthError::Invalid);
    }
    let mut fields = BTreeMap::<String, String>::new();
    for (key, value) in form_urlencoded::parse(init_data.as_bytes()) {
        if key.is_empty()
            || fields
                .insert(key.into_owned(), value.into_owned())
                .is_some()
        {
            return Err(TelegramAuthError::Invalid);
        }
    }
    let supplied_hash = decode_hash(
        fields
            .remove("hash")
            .as_deref()
            .ok_or(TelegramAuthError::Invalid)?,
    )?;
    let auth_date = fields
        .get("auth_date")
        .and_then(|value| value.parse::<i64>().ok())
        .filter(|value| *value > 0)
        .ok_or(TelegramAuthError::Invalid)?;
    if auth_date > now_unix.saturating_add(30) || now_unix.saturating_sub(auth_date) > 24 * 60 * 60
    {
        return Err(TelegramAuthError::Invalid);
    }
    let user: Value = serde_json::from_str(fields.get("user").ok_or(TelegramAuthError::Invalid)?)
        .map_err(|_| TelegramAuthError::Invalid)?;
    let telegram_id = user
        .get("id")
        .and_then(Value::as_i64)
        .filter(|id| *id > 0)
        .ok_or(TelegramAuthError::Invalid)?;

    let data_check_string = fields
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut secret_mac =
        HmacSha256::new_from_slice(b"WebAppData").map_err(|_| TelegramAuthError::Unavailable)?;
    secret_mac.update(bot_token.as_bytes());
    let secret_key = secret_mac.finalize().into_bytes();
    let mut data_mac =
        HmacSha256::new_from_slice(&secret_key).map_err(|_| TelegramAuthError::Unavailable)?;
    data_mac.update(data_check_string.as_bytes());
    data_mac
        .verify_slice(&supplied_hash)
        .map_err(|_| TelegramAuthError::Invalid)?;
    Ok(telegram_id)
}

fn decode_hash(value: &str) -> Result<Vec<u8>, TelegramAuthError> {
    if value.len() != 64 || !value.is_ascii() {
        return Err(TelegramAuthError::Invalid);
    }
    (0..value.len())
        .step_by(2)
        .map(|index| {
            u8::from_str_radix(&value[index..index + 2], 16).map_err(|_| TelegramAuthError::Invalid)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{HmacSha256, TelegramAuthError, verify_init_data_at};
    use hmac::Mac;
    use std::collections::BTreeMap;
    use url::form_urlencoded;

    fn signed_init_data(bot_token: &str, user_id: i64, auth_date: i64) -> String {
        let mut fields = BTreeMap::from([
            ("auth_date".to_string(), auth_date.to_string()),
            ("query_id".to_string(), "AAE-world-test".to_string()),
            (
                "user".to_string(),
                format!(r#"{{"id":{user_id},"first_name":"World tester"}}"#),
            ),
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
    fn verifies_signed_telegram_mini_app_data() {
        let data = signed_init_data("world-test-bot-token", 42_001, 1_800_000_000);
        assert_eq!(
            verify_init_data_at("world-test-bot-token", &data, 1_800_000_030),
            Ok(42_001)
        );
    }

    #[test]
    fn rejects_tampering_and_wrong_bot_token() {
        let data = signed_init_data("world-test-bot-token", 42_001, 1_800_000_000);
        assert_eq!(
            verify_init_data_at(
                "world-test-bot-token",
                &data.replace("42001", "42002"),
                1_800_000_030
            ),
            Err(TelegramAuthError::Invalid)
        );
        assert_eq!(
            verify_init_data_at("wrong-token", &data, 1_800_000_030),
            Err(TelegramAuthError::Invalid)
        );
    }

    #[test]
    fn rejects_expired_future_duplicate_and_malformed_data() {
        let expired = signed_init_data("world-test-bot-token", 42_001, 1_700_000_000);
        assert_eq!(
            verify_init_data_at("world-test-bot-token", &expired, 1_800_000_000),
            Err(TelegramAuthError::Invalid)
        );
        let future = signed_init_data("world-test-bot-token", 42_001, 1_800_000_100);
        assert_eq!(
            verify_init_data_at("world-test-bot-token", &future, 1_800_000_000),
            Err(TelegramAuthError::Invalid)
        );
        let duplicate = format!("{expired}&auth_date=1700000000");
        assert_eq!(
            verify_init_data_at("world-test-bot-token", &duplicate, 1_800_000_000),
            Err(TelegramAuthError::Invalid)
        );
        for malformed in ["", "user=%7B%7D", "hash=xyz&auth_date=1&user=%7B%7D"] {
            assert_eq!(
                verify_init_data_at("world-test-bot-token", malformed, 1_800_000_030),
                Err(TelegramAuthError::Invalid)
            );
        }
    }
}
