use crate::supabase::SupabaseRest;
use sherlock_football_data::providers::{
    soccerwiki::{SoccerWikiClient},
    transfermarkt::TransfermarktClient,
    wikidata::{commons_image_url, WikidataClient},
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Deserialize)]
struct BackfillJob {
    id: i64,
    card_id: String,
    task_type: String,
    transfermarkt_id: Option<String>,
    wikidata_qid: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct CardProfile {
    id: String,
    name: String,
    name_en: Option<String>,
    country: Option<String>,
    born_on: Option<String>,
    photo_url: Option<String>,
    wikidata_qid: Option<String>,
    transfermarkt_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct SoccerWikiProfile {
    pid: i64,
    name: String,
    full_name: Option<String>,
    born_on: Option<String>,
    nation_code: Option<String>,
    photo_url: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct SourceRow {
    pid: i64,
}

#[derive(Clone, Debug, Default)]
struct BatchSummary {
    claimed: usize,
    succeeded: usize,
    no_data: usize,
    pending: usize,
    failed: usize,
    details: Vec<Value>,
}

fn query(items: &[(&str, String)]) -> Vec<(String, String)> {
    items.iter().map(|(key, value)| ((*key).to_owned(), value.clone())).collect()
}

async fn read_card(db: &SupabaseRest, card_id: &str) -> Result<CardProfile, String> {
    let rows: Vec<CardProfile> = db.select(
        "cards",
        &query(&[
            ("select", "id,name,name_en,country,born_on,photo_url,wikidata_qid,transfermarkt_id".into()),
            ("id", format!("eq.{card_id}")),
            ("limit", "1".into()),
        ]),
    ).await?;
    rows.into_iter().next().ok_or_else(|| format!("profile card {card_id} was not found"))
}

fn trusted_image_host(host: &str) -> bool {
    matches!(
        host.to_ascii_lowercase().as_str(),
        "img.a.transfermarkt.technology"
            | "tmssl.akamaized.net"
            | "cdn.soccerwiki.org"
            | "commons.wikimedia.org"
            | "upload.wikimedia.org"
    )
}

fn usable_url(value: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(value.trim()) else { return false };
    let Some(host) = url.host_str() else { return false };
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || !trusted_image_host(host)
    {
        return false;
    }
    let path = url.path().to_ascii_lowercase();
    !["/default", "/dummy", "/missing", "missing_player", "spacer.gif"]
        .iter().any(|needle| path.contains(needle))
}

async fn verify_image(http: &reqwest::Client, value: &str) -> Result<bool, String> {
    if !usable_url(value) {
        return Ok(false);
    }
    let response = http.get(value)
        .header(reqwest::header::RANGE, "bytes=0-1023")
        .header(reqwest::header::ACCEPT, "image/*")
        .send().await
        .map_err(|error| format!("portrait verification transport failure: {error}"))?;
    if response.status().is_server_error()
        || response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS
        || response.status() == reqwest::StatusCode::FORBIDDEN
    {
        return Err(format!("portrait verification was temporarily blocked: HTTP {}", response.status()));
    }
    if !response.status().is_success()
        && response.status() != reqwest::StatusCode::PARTIAL_CONTENT
    {
        return Ok(false);
    }
    let content_type = response.headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .split(';').next().unwrap_or("")
        .trim().to_ascii_lowercase();
    Ok(content_type.starts_with("image/"))
}

fn name_tokens(value: &str) -> BTreeSet<String> {
    value.split(|ch: char| !ch.is_alphanumeric())
        .filter(|part| part.chars().count() > 1)
        .map(|part| part.to_lowercase())
        .collect()
}

fn soccerwiki_country_matches(card_country: Option<&str>, source_country: Option<&str>) -> bool {
    let (Some(card), Some(source)) = (card_country, source_country) else { return true };
    let card = card.trim().to_ascii_uppercase();
    let source = source.trim().to_ascii_uppercase();
    if card.is_empty() || source.is_empty() { return true; }
    let equivalents: &[(&str, &[&str])] = &[
        ("GB", &["ENG", "WAL", "SCO", "NIR", "GBR"]),
        ("FR", &["FRA"]), ("DE", &["GER", "DEU"]), ("ES", &["ESP"]),
        ("IT", &["ITA"]), ("PT", &["POR"]), ("NL", &["NED"]),
        ("BE", &["BEL"]), ("BR", &["BRA"]), ("AR", &["ARG"]),
        ("UY", &["URU"]), ("HR", &["CRO"]), ("RS", &["SRB", "SCG"]),
        ("ME", &["MNE"]), ("CZ", &["CZE"]), ("CH", &["SUI"]),
        ("DK", &["DEN"]), ("RU", &["RUS"]), ("SE", &["SWE"]),
        ("NO", &["NOR"]), ("FI", &["FIN"]), ("UA", &["UKR"]),
        ("US", &["USA"]), ("CA", &["CAN"]), ("AU", &["AUS"]),
        ("ZA", &["RSA"]), ("CI", &["CIV"]), ("CD", &["COD"]),
        ("KR", &["KOR"]), ("CN", &["CHN"]), ("JP", &["JPN"]),
    ];
    if card == source { return true; }
    equivalents.iter().any(|(iso, codes)| {
        card == *iso && codes.iter().any(|code| source == *code)
    })
}

fn profile_identity_matches(card: &CardProfile, profile: &SoccerWikiProfile) -> bool {
    if !soccerwiki_country_matches(card.country.as_deref(), profile.nation_code.as_deref()) {
        return false;
    }
    let card_birth = card.born_on.as_deref().unwrap_or("").get(0..10).unwrap_or("");
    let profile_birth = profile.born_on.as_deref().unwrap_or("").get(0..10).unwrap_or("");
    if !card_birth.is_empty() && !profile_birth.is_empty() && card_birth != profile_birth {
        return false;
    }

    let names = [Some(card.name.as_str()), card.name_en.as_deref()];
    let profile_names = [Some(profile.name.as_str()), profile.full_name.as_deref()];
    for card_name in names.into_iter().flatten() {
        let expected = name_tokens(card_name);
        if expected.is_empty() { continue; }
        for profile_name in profile_names.into_iter().flatten() {
            let actual = name_tokens(profile_name);
            if expected == actual {
                return true;
            }
            if expected.len() >= 2 && expected.is_subset(&actual) {
                return true;
            }
            if !card_birth.is_empty() && card_birth == profile_birth
                && !expected.is_disjoint(&actual)
            {
                return true;
            }
        }
    }
    false
}

async fn save_photo(
    db: &SupabaseRest,
    http: &reqwest::Client,
    card: &CardProfile,
    url: &str,
    source: &str,
) -> Result<bool, String> {
    if !verify_image(http, url).await? {
        return Ok(false);
    }

    if let Some(existing) = card.photo_url.as_deref().filter(|value| !value.trim().is_empty()) {
        // A verified, previously written portrait wins; collectors never replace it.
        if verify_image(http, existing).await? {
            return Ok(true);
        }
    }

    let result = db.patch(
        "cards",
        &query(&[
            ("id", format!("eq.{}", card.id)),
            ("or", "(photo_url.is.null,photo_url.eq.)".into()),
        ]),
        &json!({ "photo_url": url, "photo_source": source }),
    ).await?;
    if result.as_array().is_some_and(|rows| !rows.is_empty()) {
        let after = read_card(db, &card.id).await?;
        return Ok(after.photo_url.as_deref() == Some(url)
            && verify_image(http, url).await?);
    }

    // Another source may have won the race between the initial read and PATCH.
    let after = read_card(db, &card.id).await?;
    if let Some(value) = after.photo_url.as_deref().filter(|value| !value.trim().is_empty()) {
        return verify_image(http, value).await;
    }
    Ok(false)
}

async fn run_photo_tm(
    db: &SupabaseRest,
    http: &reqwest::Client,
    transfermarkt: &TransfermarktClient,
    job: &BackfillJob,
    card: &CardProfile,
) -> Result<Option<String>, String> {
    let id = job.transfermarkt_id.as_deref()
        .or(card.transfermarkt_id.as_deref())
        .ok_or_else(|| "photo_tm job has no Transfermarkt player id".to_owned())?;
    match transfermarkt.portrait(id).await? {
        Some(url) => {
            if save_photo(db, http, card, &url, "transfermarkt").await? {
                Ok(Some("Transfermarkt".into()))
            } else {
                Err("Transfermarkt portrait did not pass read-after-write verification".into())
            }
        }
        None => Ok(None),
    }
}

async fn run_photo_qid(
    db: &SupabaseRest,
    http: &reqwest::Client,
    wikidata: &WikidataClient,
    job: &BackfillJob,
    card: &CardProfile,
) -> Result<Option<String>, String> {
    let qid = job.wikidata_qid.as_deref()
        .or(card.wikidata_qid.as_deref())
        .ok_or_else(|| "photo_qid job has no Wikidata QID".to_owned())?;
    let Some(entity) = wikidata.entity(qid).await? else { return Ok(None) };
    if !entity.is_footballer {
        return Ok(None);
    }

    // P27 is deliberately not collapsed: multi-citizenship is not a safe
    // basis for writing one country to the card.
    if card.wikidata_qid.as_deref().is_none_or(|value| value.trim().is_empty())
        || (card.transfermarkt_id.as_deref().is_none_or(|value| value.trim().is_empty())
            && entity.transfermarkt_id.is_some())
    {
        let saved: Value = db.rpc(
            "apply_card_wikidata_ids",
            &json!({
                "p_rows": [{
                    "card_id": card.id,
                    "qid": if card.wikidata_qid.as_deref().is_none_or(|value| value.trim().is_empty()) { Some(qid) } else { None },
                    "transfermarkt_id": if card.transfermarkt_id.as_deref().is_none_or(|value| value.trim().is_empty()) { entity.transfermarkt_id.as_deref() } else { None },
                }]
            }),
        ).await?;
        let result = saved.as_array().and_then(|rows| rows.first()).cloned().unwrap_or(Value::Null);
        let seen = result.get("seen").and_then(Value::as_u64).unwrap_or(0);
        let conflicts = result.get("conflicts").and_then(Value::as_u64).unwrap_or(0);
        if seen != 1 {
            return Err(format!("Wikidata identifier RPC matched {seen} of 1 card"));
        }
        if conflicts > 0 {
            return Err(format!("Wikidata QID {qid} conflicts with another card; refusing identity-enrichment write"));
        }
        let after = read_card(db, &card.id).await?;
        if card.wikidata_qid.as_deref().is_none_or(|value| value.trim().is_empty())
            && after.wikidata_qid.as_deref() != Some(qid)
        {
            return Err("Wikidata QID was not visible after identifier RPC".into());
        }
    }
    if card.name_en.as_deref().is_none_or(|value| value.trim().is_empty()) {
        if let Some(value) = entity.label_en.as_deref().or(entity.name_en.as_deref()) {
            db.patch(
                "cards",
                &query(&[
                    ("id", format!("eq.{}", card.id)),
                    ("or", "(name_en.is.null,name_en.eq.)".into()),
                ]),
                &json!({ "name_en": value }),
            ).await?;
        }
    }

    let Some(filename) = entity.image_filename.as_deref() else { return Ok(None) };
    let Some(url) = commons_image_url(filename, 400) else { return Ok(None) };
    if save_photo(db, http, card, &url, "wikidata").await? {
        Ok(Some("Wikidata".into()))
    } else {
        Ok(None)
    }
}

async fn run_photo_sw(
    db: &SupabaseRest,
    http: &reqwest::Client,
    card: &CardProfile,
) -> Result<Option<String>, String> {
    let rows: Vec<SoccerWikiProfile> = db.select(
        "soccerwiki_player",
        &query(&[
            ("select", "pid,name,full_name,born_on,nation_code,photo_url".into()),
            ("card_id", format!("eq.{}", card.id)),
            ("order", "pid.asc".into()),
        ]),
    ).await?;

    let matching: Vec<_> = rows.into_iter()
        .filter(|row| profile_identity_matches(card, row))
        .filter(|row| row.photo_url.as_deref().is_some_and(usable_url))
        .collect();
    if matching.len() > 1 {
        return Err(format!(
            "ambiguous SoccerWiki identity: {} profiles match card {}",
            matching.len(), card.id
        ));
    }
    let Some(profile) = matching.first() else { return Ok(None) };
    let Some(url) = profile.photo_url.as_deref() else { return Ok(None) };
    let parsed = reqwest::Url::parse(url).map_err(|error| error.to_string())?;
    if parsed.host_str() != Some("cdn.soccerwiki.org") {
        return Ok(None);
    }
    if save_photo(db, http, card, url, "soccerwiki").await? {
        Ok(Some("SoccerWiki".into()))
    } else {
        Err(format!("SoccerWiki portrait {} failed image verification", profile.pid))
    }
}

async fn run_season_stats(
    db: &SupabaseRest,
    transfermarkt: &TransfermarktClient,
    job: &BackfillJob,
    card: &CardProfile,
) -> Result<Option<String>, String> {
    let id = job.transfermarkt_id.as_deref()
        .or(card.transfermarkt_id.as_deref())
        .ok_or_else(|| "season_stats job has no Transfermarkt player id".to_owned())?;
    let rows = transfermarkt.season_stats(id).await?;
    if rows.is_empty() {
        return Ok(None);
    }
    let payload: Vec<Value> = rows.iter().map(|row| json!({
        "season_id": row.season_id,
        "competition_id": row.competition_id,
        "club_id": row.club_id,
        "apps": row.apps,
        "minutes": row.minutes,
        "goals": row.goals,
        "assists": row.assists,
        "own_goals": row.own_goals,
        "penalty_goals": row.penalty_goals,
        "yellow": row.yellow,
        "yellow_red": row.yellow_red,
        "red": row.red,
        "team_goals": row.team_goals,
        "opponent_goals": row.opponent_goals,
    })).collect();

    let result: Value = db.rpc(
        "apply_player_season_stats",
        &json!({ "p_tm_id": id, "p_rows": payload }),
    ).await?;
    let written = result.as_array().and_then(|rows| rows.first())
        .and_then(|row| row.get("written"))
        .and_then(Value::as_u64).unwrap_or(0);
    if written == 0 {
        return Err(format!("Transfermarkt returned {} season rows but the database confirmed zero writes", rows.len()));
    }

    let verified: Vec<Value> = db.select(
        "player_season_stat",
        &query(&[
            ("select", "tm_player_id".into()),
            ("tm_player_id", format!("eq.{id}")),
            ("limit", "1".into()),
        ]),
    ).await?;
    if verified.is_empty() {
        return Err("season statistics were not visible after the database write".into());
    }
    Ok(Some(format!("Transfermarkt statistics: {written} rows")))
}

async fn finish_job(
    db: &SupabaseRest,
    job: &BackfillJob,
    verified: bool,
    no_data: bool,
    error: Option<&str>,
) -> Result<String, String> {
    let result: Value = db.rpc(
        "finish_profile_backfill_job",
        &json!({
            "p_job_id": job.id,
            "p_verified": verified,
            "p_no_data": no_data,
            "p_error": error,
        }),
    ).await?;
    if let Some(status) = result.as_str() {
        return Ok(status.to_owned());
    }
    if let Some(status) = result.pointer("/finish_profile_backfill_job").and_then(Value::as_str) {
        return Ok(status.to_owned());
    }
    if let Some(status) = result.as_array().and_then(|rows| rows.first())
        .and_then(|row| row.get("finish_profile_backfill_job"))
        .and_then(Value::as_str)
    {
        return Ok(status.to_owned());
    }
    Err(format!("finish_profile_backfill_job returned an unexpected response: {result}"))
}

async fn is_already_verified(
    db: &SupabaseRest,
    http: &reqwest::Client,
    job: &BackfillJob,
    card: &CardProfile,
) -> Result<bool, String> {
    match job.task_type.as_str() {
        "photo_qid" | "photo_tm" | "photo_sw" => {
            let Some(url) = card.photo_url.as_deref() else { return Ok(false) };
            verify_image(http, url).await
        }
        "season_stats" => {
            let id = job.transfermarkt_id.as_deref()
                .or(card.transfermarkt_id.as_deref());
            let Some(id) = id else { return Ok(false) };
            let rows: Vec<Value> = db.select(
                "player_season_stat",
                &query(&[
                    ("select", "tm_player_id".into()),
                    ("tm_player_id", format!("eq.{id}")),
                    ("limit", "1".into()),
                ]),
            ).await?;
            Ok(!rows.is_empty())
        }
        _ => Err(format!("unsupported profile-backfill task type: {}", job.task_type)),
    }
}

async fn process_one(
    db: &SupabaseRest,
    http: &reqwest::Client,
    transfermarkt: &TransfermarktClient,
    wikidata: &WikidataClient,
    job: &BackfillJob,
) -> Result<Option<String>, String> {
    let card = read_card(db, &job.card_id).await?;
    if is_already_verified(db, http, job, &card).await? {
        return Ok(Some("existing verified data".into()));
    }
    match job.task_type.as_str() {
        "photo_tm" => run_photo_tm(db, http, transfermarkt, job, &card).await,
        "photo_qid" => run_photo_qid(db, http, wikidata, job, &card).await,
        "photo_sw" => run_photo_sw(db, http, &card).await,
        "season_stats" => run_season_stats(db, transfermarkt, job, &card).await,
        other => Err(format!("unsupported profile-backfill task type: {other}")),
    }
}

/// Claim, collect, verify and finish a bounded profile queue batch.
/// A failed upstream request remains retryable; only a valid source response
/// with no usable matching data is classified as no_data.
pub(crate) async fn process_profile_backfill(
    db: &SupabaseRest,
    http: &reqwest::Client,
    transfermarkt: &TransfermarktClient,
    wikidata: &WikidataClient,
    limit: i32,
) -> Result<Value, String> {
    if !(1..=20).contains(&limit) {
        return Err("profile backfill batch limit must be between 1 and 20".into());
    }
    let jobs: Vec<BackfillJob> = db.rpc(
        "claim_profile_backfill_jobs",
        &json!({ "p_limit": limit, "p_lease_minutes": 45 }),
    ).await?;

    let mut summary = BatchSummary { claimed: jobs.len(), ..BatchSummary::default() };
    for job in &jobs {
        let mut detail = json!({
            "job_id": job.id,
            "card_id": job.card_id,
            "task_type": job.task_type,
        });
        let result = process_one(db, http, transfermarkt, wikidata, job).await;
        let status = match result {
            Ok(Some(source)) => {
                detail["source"] = Value::String(source);
                finish_job(db, job, true, false, None).await?
            }
            Ok(None) => {
                let reason = match job.task_type.as_str() {
                    // finish_profile_backfill_job uses shell=1 + HTTP 200
                    // to close the provider circuit even when this player has
                    // no portrait. This is a per-player no_data, not outage.
                    "photo_tm" => "status=200 shell=1 portrait=0: valid Transfermarkt profile has no usable portrait",
                    "photo_qid" => "Wikidata entity is valid but has no verified footballer portrait",
                    "photo_sw" => "No identity-verified SoccerWiki portrait was available",
                    "season_stats" => "Transfermarkt returned a valid empty season performance set",
                    _ => "valid source response contained no usable profile data",
                };
                detail["reason"] = Value::String(reason.into());
                finish_job(db, job, false, true, Some(reason)).await?
            }
            Err(error) => {
                detail["error"] = Value::String(error.clone());
                finish_job(db, job, false, false, Some(&error)).await?
            }
        };
        detail["status"] = Value::String(status.clone());
        match status.as_str() {
            "succeeded" => summary.succeeded += 1,
            "no_data" => summary.no_data += 1,
            "pending" => summary.pending += 1,
            "failed" => summary.failed += 1,
            _ => summary.pending += 1,
        }
        summary.details.push(detail);
    }

    Ok(json!({
        "claimed": summary.claimed,
        "succeeded": summary.succeeded,
        "no_data": summary.no_data,
        "pending": summary.pending,
        "failed": summary.failed,
        "jobs": summary.details,
    }))
}

/// Read the next missing SoccerWiki player details and write them via the
/// existing transactional RPC. The RPC keeps born_on provenance/priority rules.
pub(crate) async fn refresh_soccerwiki_player_details(
    db: &SupabaseRest,
    soccerwiki: &SoccerWikiClient,
    limit: i32,
) -> Result<Value, String> {
    if !(1..=50).contains(&limit) {
        return Err("SoccerWiki detail batch limit must be between 1 and 50".into());
    }
    let todo: Vec<SourceRow> = db.select(
        "soccerwiki_player",
        &query(&[
            ("select", "pid".into()),
            ("detail_at", "is.null".into()),
            ("order", "rating.desc.nullslast,pid.asc".into()),
            ("limit", limit.to_string()),
        ]),
    ).await?;
    let mut parsed = Vec::new();
    let mut lost = 0usize;
    for row in &todo {
        match soccerwiki.player_detail(row.pid as u64).await {
            Ok(Some(detail)) => {
                let value = serde_json::to_value(detail)
                    .map_err(|error| format!("SoccerWiki detail serialization failed: {error}"))?;
                if value.get("full_name").is_some_and(|v| !v.is_null())
                    || value.get("born_on").is_some_and(|v| !v.is_null())
                    || value.get("height_cm").is_some_and(|v| !v.is_null())
                    || value.get("photo_url").is_some_and(|v| !v.is_null())
                {
                    parsed.push(value);
                }
            }
            Ok(None) => {}
            Err(_) => lost += 1,
        }
    }
    let requested = todo.len();
    let parsed_count = parsed.len();
    let mut saved = 0u64;
    let mut born_filled = 0u64;
    if !parsed.is_empty() {
        let result: Value = db.rpc(
            "apply_soccerwiki_details",
            &json!({ "p_rows": parsed }),
        ).await?;
        let first = result.as_array().and_then(|rows| rows.first()).unwrap_or(&Value::Null);
        saved = first.get("saved").and_then(Value::as_u64).unwrap_or(0);
        born_filled = first.get("born_filled").and_then(Value::as_u64).unwrap_or(0);
    }
    Ok(json!({
        "requested": requested,
        "parsed": parsed_count,
        "saved": saved,
        "born_filled": born_filled,
        "lost": lost,
    }))
}

/// Refresh one country's squads through the real SoccerWiki parser, then invoke
/// the legacy transactional import/link RPCs in their original order.
pub(crate) async fn refresh_soccerwiki_country(
    db: &SupabaseRest,
    soccerwiki: &SoccerWikiClient,
    code: &str,
    limit_clubs: i32,
) -> Result<Value, String> {
    if !(1..=100).contains(&limit_clubs) {
        return Err("SoccerWiki club limit must be between 1 and 100".into());
    }
    let code = code.trim().to_ascii_uppercase();
    let countries = soccerwiki.countries().await?;
    if !countries.iter().any(|country| country.code.eq_ignore_ascii_case(&code)) {
        return Err(format!("SoccerWiki country code {code} was not present in the live country index"));
    }
    let clubs = soccerwiki.clubs(&code).await?;
    let recent_cutoff = (chrono::Utc::now() - chrono::Duration::days(7)).to_rfc3339();
    let fresh: Vec<Value> = db.select(
        "soccerwiki_club",
        &query(&[
            ("select", "club_id".into()),
            ("country_code", format!("eq.{code}")),
            ("fetched_at", format!("gte.{recent_cutoff}")),
            ("limit", "10000".into()),
        ]),
    ).await?;
    let fresh_ids: BTreeSet<i64> = fresh.iter()
        .filter_map(|row| row.get("club_id").and_then(Value::as_i64))
        .collect();

    let clubs_returned = clubs.len();
    let selected: Vec<_> = clubs.into_iter()
        .filter(|club| !fresh_ids.contains(&(club.club_id as i64)))
        .take(limit_clubs as usize)
        .collect();
    let mut processed = 0usize;
    let mut players = 0usize;
    let mut lost = 0usize;
    for club in selected {
        match soccerwiki.squad(club.club_id).await {
            Ok(rows) => {
                let count = rows.len();
                let _: Value = db.rpc(
                    "apply_soccerwiki_squad",
                    &json!({
                        "p_club_id": club.club_id,
                        "p_name": club.name,
                        "p_country": code,
                        "p_rows": rows,
                    }),
                ).await?;
                processed += 1;
                players += count;
            }
            Err(_) => lost += 1,
        }
    }

    // Current-club resolution before identity linking, then ratings.
    let _: Value = db.rpc("fill_current_club_from_soccerwiki", &json!({})).await?;
    let _: Value = db.rpc("fill_current_club_resolved_key", &json!({})).await?;
    let _: Value = db.rpc("link_soccerwiki_cards", &json!({})).await?;
    let _: Value = db.rpc("fill_sw_rating", &json!({})).await?;

    Ok(json!({
        "country": code,
        "clubs_returned": clubs_returned,
        "clubs_processed": processed,
        "players_seen": players,
        "clubs_lost": lost,
        "fresh_clubs_skipped": fresh_ids.len(),
        "photos_written": 0,
        "photo_policy": "portrait writes remain in the identity-verified backfill queue",
    }))
}
