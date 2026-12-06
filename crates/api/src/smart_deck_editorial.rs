use crate::supabase::SupabaseRest;
use chrono::{DateTime, Datelike, Duration, Utc};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

const CACHE_WINDOW_MS: i64 = 6 * 60 * 60 * 1000;
const MAX_CANDIDATES: usize = 5;
const MAX_CARDS: usize = 128;
const MAX_DECK_SIZE: usize = 20;
const MAX_GENERATIONS_PER_HOUR: usize = 80;
const MODEL_VERSION: &str = "ollama-qwen2.5-3b-v1";

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum Family {
    Form,
    FormNews,
    News,
    GoldenEra,
    Breakout,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Evidence {
    card_id: String,
    title: String,
    url: String,
    source: String,
    published_at: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Era {
    club: String,
    #[serde(rename = "startYear")]
    start_year: i32,
    #[serde(rename = "endYear")]
    end_year: i32,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Stat {
    card_id: String,
    matches: i32,
    goals: i32,
    assists: i32,
    previous_matches: Option<i32>,
    previous_goals: Option<i32>,
    previous_assists: Option<i32>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Candidate {
    id: String,
    family: Family,
    title: String,
    description: String,
    card_ids: Vec<String>,
    #[serde(default)]
    names: Vec<String>,
    #[serde(default)]
    evidence: Option<Vec<Evidence>>,
    #[serde(default)]
    era: Option<Era>,
    #[serde(default)]
    stats: Option<Vec<Stat>>,
}

#[derive(Clone, Debug, Deserialize)]
struct CardDbRow {
    id: String,
    name: String,
    name_en: Option<String>,
    active: Option<bool>,
    category: String,
    legend_career: Option<Value>,
}

#[derive(Clone, Debug, Deserialize)]
struct RatingRow {
    card_id: String,
    matches: i32,
    goals: i32,
    assists: i32,
}

#[derive(Clone, Debug, Deserialize)]
struct TrendRow {
    card_id: String,
    recent_matches: i32,
    previous_matches: i32,
    recent_points: i32,
    previous_points: i32,
    recent_goals: i32,
    recent_assists: i32,
    previous_goals: i32,
    previous_assists: i32,
    stats_collected_at: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct NewsDbRow {
    title: String,
    url: String,
    source: String,
    published_at: String,
    description: Option<String>,
    summary_short: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct EditorialCacheRow {
    payload: Value,
}

#[derive(Clone, Debug, Deserialize)]
struct LocalJobRow {
    status: String,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct EditorialRequest {
    language: Option<String>,
    candidates: Option<Vec<Candidate>>,
}

fn query(items: &[(&str, String)]) -> Vec<(String, String)> {
    items.iter().map(|(key, value)| ((*key).to_owned(), value.clone())).collect()
}

fn postgrest_in_filter(values: &BTreeSet<String>) -> String {
    if values.is_empty() {
        return String::new();
    }
    let quoted = values.iter().map(|value| {
        format!("\\"{}\\"", value.replace('\\', "\\\\").replace('"', "\\\""))
    }).collect::<Vec<_>>().join(",");
    format!("in.({quoted})")
}

fn is_uuid(value: &str) -> bool {
    let value = value.as_bytes();
    if value.len() != 36 { return false; }
    for (index, byte) in value.iter().enumerate() {
        if [8, 13, 18, 23].contains(&index) {
            if *byte != b'-' { return false; }
        } else if !byte.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

fn normalize(value: &str) -> String {
    value.nfkd()
        .filter(|ch| !is_combining_mark(*ch))
        .flat_map(char::to_lowercase)
        .map(|ch| if ch.is_alphanumeric() { ch } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn safe_text(value: &str, max_chars: usize) -> String {
    value.chars()
        .filter(|ch| *ch != '<' && *ch != '>')
        .collect::<String>()
        .trim()
        .chars()
        .take(max_chars)
        .collect()
}

fn parse_time(value: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value).ok().map(|value| value.with_timezone(&Utc))
}

fn sha256(value: &str) -> String {
    let digest = Sha256::digest(value.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn valid_evidence_time(value: &str, now: DateTime<Utc>) -> bool {
    parse_time(value).is_some_and(|time| {
        time >= now - Duration::hours(72) && time <= now + Duration::minutes(5)
    })
}

fn candidate_cache_data(candidates: &[Candidate]) -> Value {
    Value::Array(candidates.iter().map(|candidate| json!({
        "id": candidate.id,
        "family": candidate.family,
        "card_ids": candidate.card_ids,
        "names": candidate.names,
        "evidence": candidate.evidence.clone().unwrap_or_default(),
        "era": candidate.era,
        "stats": candidate.stats.clone().unwrap_or_default(),
    })).collect())
}

fn era_overlaps_card(card: &CardDbRow, era: &Era, current_year: i32) -> bool {
    let club = normalize(&era.club);
    let Some(entries) = card.legend_career.as_ref()
        .and_then(|value| value.get("clubs"))
        .and_then(Value::as_array)
    else { return false };
    let year_pattern = Regex::new(r"(\d{4})(?:\D+(\d{4}))?").expect("static regex");
    entries.iter().any(|entry| {
        let Some(name) = entry.get("club").and_then(Value::as_str) else { return false };
        if normalize(name) != club { return false; }
        let Some(years) = entry.get("years").and_then(Value::as_str) else { return false };
        let Some(captures) = year_pattern.captures(years) else { return false };
        let Some(start) = captures.get(1).and_then(|value| value.as_str().parse::<i32>().ok()) else {
            return false;
        };
        let end = captures.get(2).and_then(|value| value.as_str().parse::<i32>().ok())
            .unwrap_or(current_year);
        start <= era.end_year && end >= era.start_year && end >= start
    })
}

async fn validate_candidates(
    db: &SupabaseRest,
    candidates: &[Candidate],
) -> Result<Vec<Candidate>, String> {
    let ids: BTreeSet<String> = candidates.iter()
        .flat_map(|candidate| candidate.card_ids.iter().cloned())
        .collect();
    if ids.is_empty() || ids.len() > MAX_CARDS || ids.iter().any(|id| !is_uuid(id)) {
        return Ok(Vec::new());
    }

    let id_list = ids.iter().cloned().collect::<Vec<_>>().join(",");
    let cards: Vec<CardDbRow> = db.select(
        "cards",
        &query(&[
            ("select", "id,name,name_en,active,category,legend_career".into()),
            ("id", format!("in.({id_list})")),
            ("limit", MAX_CARDS.to_string()),
        ]),
    ).await?;
    let cards_by_id: BTreeMap<String, CardDbRow> = cards.into_iter()
        .map(|card| (card.id.clone(), card)).collect();

    let rating_rows: Vec<RatingRow> = db.rpc(
        "player_ratings",
        &json!({
            "p_days": 30,
            "p_limit": 200,
            "p_club_key": Value::Null,
            "p_league": Value::Null,
            "p_country": Value::Null,
        }),
    ).await?;
    let ratings_by_id: BTreeMap<String, RatingRow> = rating_rows.into_iter()
        .map(|row| (row.card_id.clone(), row)).collect();

    let need_trends = candidates.iter().any(|candidate| candidate.family == Family::Breakout);
    let trends: Vec<TrendRow> = if need_trends {
        db.rpc("player_smart_deck_trends", &json!({ "p_limit": 1000 })).await?
    } else {
        Vec::new()
    };
    let trends_by_id: BTreeMap<String, TrendRow> = trends.into_iter()
        .map(|row| (row.card_id.clone(), row)).collect();

    let needs_news = candidates.iter().any(|candidate| {
        candidate.family == Family::News || candidate.family == Family::FormNews
    });
    let news: Vec<NewsDbRow> = if needs_news {
        let since = (Utc::now() - Duration::hours(72)).to_rfc3339();
        let evidence_urls: BTreeSet<String> = candidates.iter()
            .flat_map(|candidate| candidate.evidence.iter().flatten())
            .map(|evidence| evidence.url.clone())
            .collect();
        let url_filter = postgrest_in_filter(&evidence_urls);
        if url_filter.is_empty() {
            Vec::new()
        } else {
            db.select(
                "news_items",
                &query(&[
                    ("select", "title,url,source,published_at,description,summary_short".into()),
                    ("url", url_filter),
                    ("published_at", format!("gte.{since}")),
                    ("limit", evidence_urls.len().to_string()),
                ]),
            ).await?
        }
    } else {
        Vec::new()
    };
    let news_by_url: BTreeMap<String, NewsDbRow> = news.into_iter()
        .map(|row| (row.url.clone(), row)).collect();

    let now = Utc::now();
    let current_year = now.year();
    let allowed = [Family::Form, Family::FormNews, Family::News, Family::GoldenEra, Family::Breakout];
    let mut verified = Vec::new();

    for candidate in candidates.iter().take(MAX_CANDIDATES) {
        if !allowed.contains(&candidate.family) || candidate.id.trim().is_empty() {
            continue;
        }
        let deck_ids: Vec<String> = candidate.card_ids.iter().cloned()
            .collect::<BTreeSet<_>>().into_iter().take(MAX_DECK_SIZE).collect();
        if deck_ids.len() < 3 || deck_ids.len() != candidate.card_ids.len() {
            continue;
        }
        let deck_cards: Vec<&CardDbRow> = deck_ids.iter()
            .filter_map(|id| cards_by_id.get(id))
            .collect();
        if deck_cards.len() != deck_ids.len()
            || deck_cards.iter().any(|card| card.active != Some(true) || card.category != "player")
        {
            continue;
        }

        if matches!(candidate.family, Family::Form | Family::FormNews)
            && deck_ids.iter().any(|id| !ratings_by_id.contains_key(id))
        {
            continue;
        }

        if candidate.family == Family::Breakout {
            let invalid = deck_ids.iter().any(|id| {
                let Some(row) = trends_by_id.get(id) else { return true };
                if row.recent_matches < 3 || row.previous_matches < 3 || row.recent_points < 12 {
                    return true;
                }
                let Some(collected_at) = row.stats_collected_at.as_deref().and_then(parse_time) else {
                    return true;
                };
                if collected_at < now - Duration::hours(72) {
                    return true;
                }
                let recent_rate = row.recent_points as f64 / row.recent_matches as f64;
                let previous_rate = row.previous_points as f64 / row.previous_matches as f64;
                recent_rate - previous_rate < 1.0 || recent_rate < previous_rate * 1.5
            });
            if invalid { continue; }
        }

        let mut grounded_evidence = Vec::new();
        if matches!(candidate.family, Family::News | Family::FormNews) {
            for evidence in candidate.evidence.as_deref().unwrap_or_default() {
                if !deck_ids.contains(&evidence.card_id)
                    || !evidence.url.starts_with("https://")
                    || !valid_evidence_time(&evidence.published_at, now)
                {
                    continue;
                }
                let Some(row) = news_by_url.get(&evidence.url) else { continue };
                let Some(card) = cards_by_id.get(&evidence.card_id) else { continue };
                let article_text = normalize(&[
                    row.title.as_str(),
                    row.summary_short.as_deref().unwrap_or(""),
                    row.description.as_deref().unwrap_or(""),
                ].join(" "));
                let names = [Some(card.name.as_str()), card.name_en.as_deref()];
                let grounded = names.into_iter().flatten().map(normalize)
                    .filter(|name| name.chars().count() >= 5 && name.contains(' '))
                    .any(|name| article_text.contains(&name));
                if grounded {
                    grounded_evidence.push(Evidence {
                        card_id: evidence.card_id.clone(),
                        title: row.title.clone(),
                        url: row.url.clone(),
                        source: row.source.clone(),
                        published_at: row.published_at.clone(),
                    });
                }
            }
            let card_count: BTreeSet<String> = grounded_evidence.iter()
                .map(|row| row.card_id.clone()).collect();
            let url_count: BTreeSet<String> = grounded_evidence.iter()
                .map(|row| row.url.clone()).collect();
            if card_count.len() < 3 || url_count.is_empty() {
                continue;
            }
        }

        let era = if candidate.family == Family::GoldenEra {
            let Some(era) = candidate.era.as_ref() else { continue };
            if era.club.trim().is_empty() || era.start_year > era.end_year
                || era.start_year < 1850 || era.end_year > current_year
            {
                continue;
            }
            let overlap_count = deck_cards.iter()
                .filter(|card| era_overlaps_card(card, era, current_year))
                .count();
            if overlap_count < 3 || overlap_count != deck_ids.len() {
                continue;
            }
            Some(Era {
                club: safe_text(&era.club, 80),
                start_year: era.start_year,
                end_year: era.end_year,
            })
        } else {
            None
        };

        let stats = if candidate.family == Family::Breakout {
            deck_ids.iter().filter_map(|id| {
                let row = trends_by_id.get(id)?;
                Some(Stat {
                    card_id: id.clone(),
                    matches: row.recent_matches,
                    goals: row.recent_goals,
                    assists: row.recent_assists,
                    previous_matches: Some(row.previous_matches),
                    previous_goals: Some(row.previous_goals),
                    previous_assists: Some(row.previous_assists),
                })
            }).collect()
        } else if matches!(candidate.family, Family::Form | Family::FormNews) {
            deck_ids.iter().filter_map(|id| {
                let row = ratings_by_id.get(id)?;
                Some(Stat {
                    card_id: id.clone(),
                    matches: row.matches,
                    goals: row.goals,
                    assists: row.assists,
                    previous_matches: None,
                    previous_goals: None,
                    previous_assists: None,
                })
            }).collect()
        } else {
            Vec::new()
        };

        verified.push(Candidate {
            id: candidate.id.clone(),
            family: candidate.family,
            title: safe_text(&candidate.title, 100),
            description: safe_text(&candidate.description, 400),
            card_ids: deck_ids,
            names: deck_cards.iter().map(|card| card.name.clone()).collect(),
            evidence: if matches!(candidate.family, Family::News | Family::FormNews) {
                Some(grounded_evidence)
            } else {
                None
            },
            era,
            stats: Some(stats),
        });
    }

    Ok(verified)
}

/// Validate candidate decks against canonical Postgres data before creating a
/// local editorial job. Candidate-generated names, evidence and statistics are
/// never trusted as the factual source.
pub(crate) async fn request_editorial(
    db: &SupabaseRest,
    request: EditorialRequest,
) -> Result<Value, String> {
    let language = if request.language.as_deref() == Some("en") { "en" } else { "ru" };
    let candidates: Vec<Candidate> = request.candidates.unwrap_or_default()
        .into_iter().take(MAX_CANDIDATES).collect();
    if candidates.is_empty() {
        return Ok(json!({ "editorials": {}, "mode": "deterministic" }));
    }

    let verified = validate_candidates(db, &candidates).await?;
    if verified.is_empty() {
        return Ok(json!({ "editorials": {}, "mode": "deterministic" }));
    }

    let canonical = json!({
        "model_version": MODEL_VERSION,
        "language": language,
        "candidates": candidate_cache_data(&verified),
    });
    let encoded = serde_json::to_string(&canonical).map_err(|error| error.to_string())?;
    let cache_key = sha256(&encoded);

    let cached: Vec<EditorialCacheRow> = db.select(
        "smart_deck_editorial_cache",
        &query(&[
            ("select", "payload".into()),
            ("cache_key", format!("eq.{cache_key}")),
            ("expires_at", format!("gt.{}", Utc::now().to_rfc3339())),
            ("limit", "1".into()),
        ]),
    ).await?;
    if let Some(row) = cached.first() {
        let mut payload = row.payload.clone();
        if let Some(object) = payload.as_object_mut() {
            object.insert("mode".into(), Value::String("cached-ai".into()));
        }
        return Ok(payload);
    }

    let cutoff = (Utc::now() - Duration::hours(1)).to_rfc3339();
    let recent: Vec<Value> = db.select(
        "smart_deck_editorial_cache",
        &query(&[
            ("select", "cache_key".into()),
            ("created_at", format!("gte.{cutoff}")),
            ("limit", MAX_GENERATIONS_PER_HOUR.to_string()),
        ]),
    ).await?;
    if recent.len() >= MAX_GENERATIONS_PER_HOUR {
        return Ok(json!({ "editorials": {}, "mode": "deterministic" }));
    }

    let window = (Utc::now().timestamp_millis() / CACHE_WINDOW_MS) as i64;
    let expires_at = (Utc::now() + Duration::milliseconds(CACHE_WINDOW_MS)).to_rfc3339();
    let model_input: Vec<Value> = verified.iter().map(|candidate| json!({
        "id": candidate.id,
        "family": candidate.family,
        "players": candidate.names,
        "verified_headlines": candidate.evidence.as_deref().unwrap_or_default().iter().map(|evidence| json!({
            "title": evidence.title,
            "source": evidence.source,
            "published_at": evidence.published_at,
        })).collect::<Vec<_>>(),
        "verified_era": candidate.era,
        "verified_recent_stats": candidate.stats,
    })).collect();

    let dedupe_key = format!("deck-editorial:{cache_key}:{window}");
    let payload: String = db.rpc(
        "enqueue_local_ai_job",
        &json!({
            "p_kind": "smart_deck_editorial",
            "p_owner_telegram_id": Value::Null,
            "p_dedupe_key": dedupe_key,
            "p_payload": {
                "cache_key": cache_key,
                "language": language,
                "candidates": model_input,
                "expires_at": expires_at,
            },
        }),
    ).await?;
    let states: Vec<LocalJobRow> = db.select(
        "local_ai_jobs",
        &query(&[
            ("select", "status".into()),
            ("id", format!("eq.{payload}")),
            ("limit", "1".into()),
        ]),
    ).await?;
    if states.first().is_none_or(|job| job.status == "failed") {
        return Ok(json!({ "editorials": {}, "mode": "deterministic" }));
    }
    Ok(json!({
        "editorials": {},
        "mode": "local-ai-pending",
        "job_id": payload,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_matches_accented_and_punctuated_names() {
        assert_eq!(normalize("Kylian Mbappé"), "kylian mbappe");
        assert_eq!(normalize("Man Utd. / FC"), "man utd fc");
    }

    #[test]
    fn card_identifiers_are_strict_uuids() {
        assert!(is_uuid("550e8400-e29b-41d4-a716-446655440000"));
        assert!(!is_uuid("550e8400-e29b-41d4-a716-446655440000,uuid"));
        assert!(!is_uuid("not-a-card"));
    }

    #[test]
    fn postgrest_url_filter_quotes_values_containing_commas() {
        let values = BTreeSet::from([
            "https://example.com/story?a=1,b=2".to_owned(),
            "https://example.com/other".to_owned(),
        ]);
        let filter = postgrest_in_filter(&values);
        assert!(filter.starts_with("in.("));
        assert!(filter.contains("\\"https://example.com/story?a=1,b=2\\""));
    }

    #[test]
    fn evidence_requires_https_and_realistic_recent_timestamp() {
        let now = DateTime::parse_from_rfc3339("2026-12-06T12:00:00Z")
            .unwrap().with_timezone(&Utc);
        assert!(valid_evidence_time("2026-12-06T11:00:00Z", now));
        assert!(!valid_evidence_time("2026-12-01T11:00:00Z", now));
        assert!(!valid_evidence_time("2026-12-06T12:10:00Z", now));
    }

    #[test]
    fn safe_text_removes_markup_and_bounds_length() {
        assert_eq!(safe_text("<b>Title</b>", 5), "bTitl");
        assert_eq!(safe_text("abcdefghijkl", 4), "abcd");
    }
}
