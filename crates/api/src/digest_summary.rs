use crate::supabase::SupabaseRest;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const TOPICS_LIMIT: i32 = 8;
const TOPIC_WINDOW_HOURS: i32 = 24;
const RESULTS_WINDOW_HOURS: i32 = 48;
const RESULTS_LIMIT: i32 = 6;
const MODEL: &str = "ollama/qwen2.5:3b";
const LANGUAGES: &[&str] = &["ru", "en", "es", "pt", "fr", "ar", "ja", "ko", "zh"];

static REQUEST_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Default, Deserialize)]
pub(crate) struct DigestSummaryRequest {
    pub lang: Option<String>,
    pub request_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct DigestResult {
    sport_key: String,
    home_team: String,
    away_team: String,
    home_score: i16,
    away_score: i16,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct DigestTopic {
    topic: String,
    outlets: i32,
    headlines: i32,
    langs: Vec<String>,
    sources: Vec<String>,
    url: String,
    first_seen: String,
    last_seen: String,
}

#[derive(Clone, Debug, Deserialize)]
struct DigestCacheRow {
    summary: String,
    model: String,
    generated_at: String,
    topics_key: String,
}

#[derive(Clone, Debug, Deserialize)]
struct LocalJobRow {
    status: String,
}

fn query(items: &[(&str, String)]) -> Vec<(String, String)> {
    items.iter().map(|(key, value)| ((*key).to_owned(), value.clone())).collect()
}

fn valid_request_id(value: &str) -> bool {
    (8..=80).contains(&value.len())
        && value.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
}

fn request_id_or_new(value: Option<&str>) -> String {
    if let Some(value) = value.filter(|value| valid_request_id(value)) {
        return value.to_owned();
    }
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    let sequence = REQUEST_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{nanos:x}-{sequence:x}")
}

fn normalize_language(value: Option<&str>) -> String {
    let candidate = value.unwrap_or("ru").trim().to_ascii_lowercase();
    if LANGUAGES.contains(&candidate.as_str()) {
        candidate
    } else {
        "en".into()
    }
}

fn topic_key(value: Value) -> Result<String, String> {
    match value {
        Value::String(value) => Ok(value),
        Value::Null => Ok(String::new()),
        other => Err(format!("digest_topics_key returned an invalid response: {other}")),
    }
}

fn results_key(results: &[DigestResult]) -> String {
    results.iter().map(|row| {
        format!(
            "{}:{}{}-{}{}",
            row.sport_key, row.home_team, row.home_score, row.away_score, row.away_team
        )
    }).collect::<Vec<_>>().join("|")
}

/// Reuse the production Edge Function's local-inference contract. This handler
/// only gathers current source-backed topics/results, checks cache, and queues
/// the local Ollama worker. It never calls a hosted model.
pub(crate) async fn request_digest_summary(
    db: &SupabaseRest,
    request: DigestSummaryRequest,
) -> Result<(u16, Value), String> {
    let lang = normalize_language(request.lang.as_deref());
    let request_id = request_id_or_new(request.request_id.as_deref());

    let key_value: Value = db.rpc(
        "digest_topics_key",
        &json!({
            "p_lang": lang,
            "p_limit": TOPICS_LIMIT,
            "p_hours": TOPIC_WINDOW_HOURS,
        }),
    ).await?;
    let topics_key = topic_key(key_value)?;
    if topics_key.is_empty() {
        return Ok((200, json!({ "status": "no_topics" })));
    }

    let results: Vec<DigestResult> = db.rpc(
        "digest_results",
        &json!({
            "p_hours": RESULTS_WINDOW_HOURS,
            "p_limit": RESULTS_LIMIT,
        }),
    ).await.unwrap_or_default();
    let results_key = results_key(&results);
    let cache_key = format!("local-qwen25-3b-v1#{topics_key}#{results_key}");

    let cached: Vec<DigestCacheRow> = db.select(
        "digest_summary",
        &query(&[
            ("select", "summary,model,generated_at,topics_key".into()),
            ("lang", format!("eq.{lang}")),
            ("limit", "1".into()),
        ]),
    ).await?;
    if let Some(cached) = cached.first().filter(|row| row.topics_key == cache_key) {
        return Ok((200, json!({
            "status": "ok",
            "cached": true,
            "summary": cached.summary,
            "model": cached.model,
            "generated_at": cached.generated_at,
        })));
    }

    let topics: Vec<DigestTopic> = db.rpc(
        "digest_topics",
        &json!({
            "p_lang": lang,
            "p_limit": TOPICS_LIMIT,
            "p_hours": TOPIC_WINDOW_HOURS,
        }),
    ).await?;
    if topics.is_empty() {
        return Ok((200, json!({ "status": "no_topics" })));
    }

    let dedupe_key = format!("digest-summary:{lang}:{cache_key}");
    let payload = json!({
        "lang": lang,
        "cache_key": cache_key,
        "topics": topics,
        "results": results,
    });

    let mut job_id: String = db.rpc(
        "enqueue_local_ai_job",
        &json!({
            "p_kind": "digest_summary",
            "p_owner_telegram_id": Value::Null,
            "p_dedupe_key": dedupe_key,
            "p_payload": payload,
        }),
    ).await?;
    let mut status = load_job_status(db, &job_id).await?;

    if status == "failed" {
        let retry_key = format!("{dedupe_key}:retry:{request_id}");
        job_id = db.rpc(
            "enqueue_local_ai_job",
            &json!({
                "p_kind": "digest_summary",
                "p_owner_telegram_id": Value::Null,
                "p_dedupe_key": retry_key,
                "p_payload": payload,
            }),
        ).await?;
        status = load_job_status(db, &job_id).await?;
    }

    if status == "failed" {
        return Ok((502, json!({ "status": "failed" })));
    }

    Ok((202, json!({
        "status": "pending",
        "job_id": job_id,
        "model": MODEL,
    })))
}

async fn load_job_status(db: &SupabaseRest, job_id: &str) -> Result<String, String> {
    let rows: Vec<LocalJobRow> = db.select(
        "local_ai_jobs",
        &query(&[
            ("select", "status".into()),
            ("id", format!("eq.{job_id}")),
            ("limit", "1".into()),
        ]),
    ).await?;
    rows.into_iter().next()
        .map(|row| row.status)
        .ok_or_else(|| format!("local AI job {job_id} is missing after enqueue"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supported_languages_and_invalid_request_ids_follow_edge_contract() {
        assert_eq!(normalize_language(Some("ru")), "ru");
        assert_eq!(normalize_language(Some("JA")), "ja");
        assert_eq!(normalize_language(Some("de")), "en");
        assert!(valid_request_id("12345678-abcd"));
        assert!(!valid_request_id("short"));
        assert!(!valid_request_id("12345678/unsafe"));
    }

    #[test]
    fn result_cache_key_uses_fixture_identity_and_full_scoreline() {
        let results = vec![DigestResult {
            sport_key: "soccer_epl".into(),
            home_team: "Home".into(),
            away_team: "Away".into(),
            home_score: 2,
            away_score: 1,
        }];
        assert_eq!(results_key(&results), "soccer_epl:Home2-1Away");
    }
}
