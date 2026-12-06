use reqwest::{Client, Method, StatusCode};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::sync::Arc;

/// Server-side PostgREST client. The service key is never serialised or logged.
#[derive(Clone)]
pub(crate) struct SupabaseRest {
    base_url: Arc<str>,
    service_key: Arc<str>,
    client: Client,
}

impl SupabaseRest {
    pub(crate) fn new(base_url: &str, service_key: &str) -> Result<Self, String> {
        let base_url = base_url.trim().trim_end_matches('/');
        if !(base_url.starts_with("https://") || base_url.starts_with("http://"))
            || service_key.trim().is_empty()
            || !(service_key.trim().starts_with("eyJ") || service_key.trim().starts_with("sb_secret_"))
        {
            return Err("Supabase URL or server-side secret key is invalid".into());
        }
        let client = Client::builder()
            .timeout(std::time::Duration::from_secs(90))
            .pool_idle_timeout(std::time::Duration::from_secs(90))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| format!("Supabase HTTP client setup failed: {error}"))?;
        Ok(Self {
            base_url: Arc::from(base_url),
            service_key: Arc::from(service_key.trim()),
            client,
        })
    }

    pub(crate) fn public_url(&self) -> Result<String, String> {
        Ok(self.base_url.to_string())
    }

    async fn send(
        &self,
        method: Method,
        path: &str,
        query: &[(String, String)],
        body: Option<&Value>,
        prefer: Option<&str>,
    ) -> Result<Value, String> {
        if path.is_empty()
            || path.starts_with('/')
            || path.contains("..")
            || path.contains("://")
        {
            return Err("invalid PostgREST resource path".into());
        }
        let url = format!("{}/rest/v1/{path}", self.base_url);
        let mut request = self.client
            .request(method.clone(), url)
            .header("apikey", self.service_key.as_ref())
            .header(reqwest::header::ACCEPT, "application/json");
        // New Supabase secret keys (sb_secret_...) are opaque and are not JWTs.
        // Sending one as Authorization: Bearer makes PostgREST reject it as an
        // invalid JWT. Legacy service_role keys are JWTs and still need Bearer.
        if self.service_key.starts_with("eyJ") {
            request = request.bearer_auth(self.service_key.as_ref());
        }
        if !query.is_empty() {
            request = request.query(query);
        }
        if let Some(prefer) = prefer {
            request = request.header("Prefer", prefer);
        }
        if let Some(body) = body {
            request = request
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .json(body);
        }
        let response = request.send().await
            .map_err(|error| format!("PostgREST {method} {path} transport failure: {error}"))?;
        let status = response.status();
        let bytes = response.bytes().await
            .map_err(|error| format!("PostgREST {method} {path} response read failure: {error}"))?;
        if !status.is_success() {
            let detail = String::from_utf8_lossy(&bytes)
                .replace(self.service_key.as_ref(), "[REDACTED]");
            return Err(format!(
                "PostgREST {method} {path} returned HTTP {status}: {}",
                detail.chars().take(1200).collect::<String>()
            ));
        }
        if bytes.is_empty() || status == StatusCode::NO_CONTENT {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&bytes)
            .map_err(|error| format!("PostgREST {method} {path} returned invalid JSON: {error}"))
    }

    pub(crate) async fn select<T: DeserializeOwned>(
        &self,
        table: &str,
        query: &[(String, String)],
    ) -> Result<Vec<T>, String> {
        let value = self.send(Method::GET, table, query, None, None).await?;
        serde_json::from_value(value)
            .map_err(|error| format!("PostgREST {table} response shape is invalid: {error}"))
    }

    pub(crate) async fn rpc<T: DeserializeOwned>(
        &self,
        function: &str,
        body: &Value,
    ) -> Result<T, String> {
        if !function.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err("invalid RPC name".into());
        }
        let value = self.send(
            Method::POST,
            &format!("rpc/{function}"),
            &[],
            Some(body),
            Some("return=representation"),
        ).await?;
        serde_json::from_value(value)
            .map_err(|error| format!("RPC {function} returned an invalid response: {error}"))
    }

    pub(crate) async fn patch(
        &self,
        table: &str,
        query: &[(String, String)],
        body: &Value,
    ) -> Result<Value, String> {
        self.send(
            Method::PATCH,
            table,
            query,
            Some(body),
            Some("return=representation"),
        ).await
    }

    pub(crate) async fn upload_storage_object(
        &self,
        bucket: &str,
        object_path: &str,
        content_type: &str,
        bytes: Vec<u8>,
    ) -> Result<(), String> {
        let valid_segment = |value: &str| {
            !value.trim().is_empty()
                && value.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
                && value != "."
                && value != ".."
        };
        if !valid_segment(bucket)
            || object_path.is_empty()
            || object_path.starts_with('/')
            || object_path.split('/').any(|segment| !valid_segment(segment))
            || object_path.contains("..")
        {
            return Err("invalid Storage bucket or object path".into());
        }
        let url = format!("{}/storage/v1/object/{bucket}/{object_path}", self.base_url);
        let mut request = self.client
            .post(url)
            .header("apikey", self.service_key.as_ref())
            .header(reqwest::header::CONTENT_TYPE, content_type)
            .header("x-upsert", "true")
            .body(bytes);
        if self.service_key.starts_with("eyJ") {
            request = request.bearer_auth(self.service_key.as_ref());
        }
        let response = request.send().await
            .map_err(|error| format!("Supabase Storage upload transport failed: {error}"))?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default()
                .replace(self.service_key.as_ref(), "[REDACTED]");
            return Err(format!(
                "Supabase Storage upload returned HTTP {status}: {}",
                body.chars().take(1000).collect::<String>()
            ));
        }
        Ok(())
    }

    pub(crate) async fn insert_ignore(
        &self,
        table: &str,
        query: &[(String, String)],
        body: &Value,
    ) -> Result<Value, String> {
        self.send(
            Method::POST,
            table,
            query,
            Some(body),
            Some("resolution=ignore-duplicates,return=representation"),
        ).await
    }

    pub(crate) async fn upsert(
        &self,
        table: &str,
        query: &[(String, String)],
        body: &Value,
    ) -> Result<Value, String> {
        self.send(
            Method::POST,
            table,
            query,
            Some(body),
            Some("resolution=merge-duplicates,return=representation"),
        ).await
    }
}
