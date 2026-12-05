use chrono::NaiveDate;
use reqwest::{Client, StatusCode};
use scraper::{Html, Selector};
use serde::Serialize;
use serde_json::Value;
use std::time::Duration;

const API: &str = "https://tmapi.transfermarkt.technology";
const PROFILE: &str = "https://www.transfermarkt.com/-/profil/spieler/";
const USER_AGENT: &str = "SherlockScholesBot/1.0 (+https://github.com/Aloews/Sherlock)";

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct MarketValue {
    pub value_eur: i64,
    pub valued_at: String,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct SeasonStat {
    pub season_id: i64,
    pub competition_id: String,
    pub club_id: String,
    pub apps: u32,
    pub minutes: u32,
    pub goals: u32,
    pub assists: u32,
    pub own_goals: u32,
    pub penalty_goals: u32,
    pub yellow: u32,
    pub yellow_red: u32,
    pub red: u32,
    pub team_goals: u32,
    pub opponent_goals: u32,
}

fn normalize_date(value: &str) -> Option<String> {
    let raw = value.trim();
    if raw.len() >= 10 {
        if let Ok(date) = NaiveDate::parse_from_str(&raw[..10], "%Y-%m-%d") {
            return Some(date.format("%Y-%m-%d").to_string());
        }
    }
    for format in ["%d/%m/%Y", "%d.%m.%Y"] {
        if let Ok(date) = NaiveDate::parse_from_str(raw, format) {
            return Some(date.format("%Y-%m-%d").to_string());
        }
    }
    None
}

fn money_to_eur(value: &Value) -> Option<i64> {
    let raw = value.get("value").or_else(|| value.get("amount"))?;
    if let Some(number) = raw.as_f64() {
        return (number > 0.0 && number.is_finite()).then(|| number.round() as i64);
    }
    let text = raw.as_str()?.trim().trim_start_matches('€').trim();
    let (number, unit) = if let Some(v) = text.strip_suffix("bn") { (v, 1_000_000_000.0) }
        else if let Some(v) = text.strip_suffix('m') { (v, 1_000_000.0) }
        else if let Some(v) = text.strip_suffix('k') { (v, 1_000.0) }
        else { (text, 1.0) };
    let parsed = number.replace(',', "").parse::<f64>().ok()?;
    let euros = (parsed * unit).round() as i64;
    (euros > 0).then_some(euros)
}

fn date_from_money(value: &Value) -> Option<String> {
    value.get("determined").or_else(|| value.get("date"))
        .and_then(Value::as_str).and_then(normalize_date)
}

pub fn parse_market_value_history(payload: &Value) -> Result<Option<MarketValue>, String> {
    if payload.get("success").and_then(Value::as_bool) != Some(true) {
        return Err("Transfermarkt TMAPI returned an unsuccessful or malformed envelope".into());
    }
    let data = payload.get("data").and_then(Value::as_object)
        .ok_or_else(|| "Transfermarkt TMAPI success response has no data object".to_owned())?;

    let mut candidates: Vec<MarketValue> = Vec::new();
    if let Some(current_money) = data.get("current").and_then(|v| v.get("marketValue")) {
        if let (Some(value_eur), Some(valued_at)) = (money_to_eur(current_money), date_from_money(current_money)) {
            candidates.push(MarketValue { value_eur, valued_at });
        }
    }
    if let Some(history) = data.get("history").and_then(Value::as_array) {
        for entry in history {
            let Some(money) = entry.get("marketValue") else { continue };
            let Some(value_eur) = money_to_eur(money) else { continue };
            let date = date_from_money(money)
                .or_else(|| entry.get("date").and_then(Value::as_str).and_then(normalize_date));
            if let Some(valued_at) = date {
                candidates.push(MarketValue { value_eur, valued_at });
            }
        }
    }
    candidates.sort_by(|a, b| a.valued_at.cmp(&b.valued_at));
    Ok(candidates.pop())
}

fn valid_portrait_url(value: &str) -> Option<String> {
    let url = if value.starts_with("//") { format!("https:{value}") } else { value.to_owned() };
    let parsed = reqwest::Url::parse(&url).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") { return None; }
    if !matches!(parsed.host_str()?, "img.a.transfermarkt.technology" | "tmssl.akamaized.net") { return None; }
    let path = parsed.path().to_ascii_lowercase();
    if path.contains("default") || path.contains("dummy") { return None; }
    Some(url)
}

fn has_profile_content(html: &str) -> bool {
    let lower = html.to_ascii_lowercase();
    [
        "data-header__market-value-wrapper",
        "data-header__profile-container",
        "data-header__profile-image",
        "databild",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn looks_like_challenge(html: &str) -> bool {
    let lower = html.to_ascii_lowercase();
    [
        "captcha",
        "just_a_moment",
        "verify you are human",
        "checking your browser",
        "enable javascript and then reload",
        "access denied",
        "too many requests",
        "robot check",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

pub fn parse_portrait_url(html: &str) -> Option<String> {
    let document = Html::parse_document(html);
    let metas = Selector::parse("meta[property='og:image'], meta[name='twitter:image'], meta[name='twitter:image:src']").ok()?;
    for meta in document.select(&metas) {
        if let Some(content) = meta.value().attr("content").and_then(valid_portrait_url) {
            return Some(content);
        }
    }

    let images = Selector::parse("img, source").ok()?;
    for image in document.select(&images) {
        let classes = image.value().attr("class").unwrap_or("").to_ascii_lowercase();
        let marked = classes.contains("profile-image") || classes.contains("data-header__profile")
            || image.value().attr("data-bild").is_some();
        if !marked { continue; }
        for key in ["src", "data-src", "data-bild", "databild", "data-original", "data-lazy-src"] {
            if let Some(url) = image.value().attr(key).and_then(valid_portrait_url) {
                return Some(url);
            }
        }
    }
    None
}

fn int_at(value: &Value, path: &[&str]) -> u32 {
    let mut current = value;
    for key in path {
        let Some(next) = current.get(*key) else { return 0 };
        current = next;
    }
    current.as_u64().and_then(|n| u32::try_from(n).ok()).or_else(|| {
        current.as_str().and_then(|s| s.parse::<u32>().ok())
    }).unwrap_or(0)
}

pub fn parse_season_stats(payload: &Value) -> Result<Vec<SeasonStat>, String> {
    if payload.get("success").and_then(Value::as_bool) != Some(true) {
        return Err("Transfermarkt TMAPI performance response is not a successful envelope".into());
    }
    let performance = payload.pointer("/data/performance").and_then(Value::as_array)
        .ok_or_else(|| "Transfermarkt TMAPI performance payload has no performance array".to_owned())?;
    if performance.iter().any(|game| {
        game.pointer("/gameInformation/seasonId").is_none()
            || game.pointer("/gameInformation/competitionId").is_none()
            || game.pointer("/clubsInformation/club/clubId").is_none()
            || !game.get("statistics").map(Value::is_object).unwrap_or(false)
    }) {
        return Err("Transfermarkt TMAPI match record shape changed; refusing partial season aggregation".into());
    }

    let mut totals = std::collections::BTreeMap::<(i64, String, String), SeasonStat>::new();
    for game in performance {
        let info = &game["gameInformation"];
        let club = &game["clubsInformation"]["club"];
        let season_id = info["seasonId"].as_i64().or_else(|| info["seasonId"].as_str().and_then(|v| v.parse().ok()))
            .ok_or_else(|| "invalid Transfermarkt season id".to_owned())?;
        let competition_id = scalar_id(&info["competitionId"]).ok_or_else(|| "invalid Transfermarkt competition id".to_owned())?;
        let club_id = scalar_id(&club["clubId"]).ok_or_else(|| "invalid Transfermarkt club id".to_owned())?;
        let key = (season_id, competition_id.clone(), club_id.clone());
        let row = totals.entry(key).or_insert_with(|| SeasonStat {
            season_id, competition_id, club_id, apps: 0, minutes: 0, goals: 0, assists: 0,
            own_goals: 0, penalty_goals: 0, yellow: 0, yellow_red: 0, red: 0,
            team_goals: 0, opponent_goals: 0,
        });
        if game.pointer("/statistics/generalStatistics/participationState").and_then(Value::as_str) != Some("played") {
            continue;
        }
        row.apps += 1;
        row.minutes += int_at(game, &["statistics", "playingTimeStatistics", "playedMinutes"]);
        row.goals += int_at(game, &["statistics", "goalStatistics", "goalsScoredTotal"]);
        row.assists += int_at(game, &["statistics", "goalStatistics", "assists"]);
        row.own_goals += int_at(game, &["statistics", "goalStatistics", "ownGoalsScored"]);
        row.penalty_goals += int_at(game, &["statistics", "goalStatistics", "penaltyGoalsScored"]);
        row.yellow += u32::from(game.pointer("/statistics/cardStatistics/yellowCard").and_then(Value::as_bool) == Some(true));
        row.yellow_red += u32::from(game.pointer("/statistics/cardStatistics/yellowRedCard").and_then(Value::as_bool) == Some(true));
        row.red += u32::from(game.pointer("/statistics/cardStatistics/redCard").and_then(Value::as_bool) == Some(true));
        row.team_goals += int_at(game, &["statistics", "goalStatistics", "teamGoalsOnThePitch"]);
        row.opponent_goals += int_at(game, &["statistics", "goalStatistics", "opponentGoalsOnThePitch"]);
    }
    Ok(totals.into_values().collect())
}

fn scalar_id(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned).or_else(|| value.as_i64().map(|n| n.to_string()))
}

#[derive(Clone)]
pub struct TransfermarktClient {
    client: Client,
}

impl TransfermarktClient {
    pub fn new(contact: Option<&str>) -> Result<Self, String> {
        let contact = contact.filter(|v| !v.trim().is_empty()).unwrap_or("https://github.com/Aloews/Sherlock");
        let client = Client::builder()
            .user_agent(format!("{USER_AGENT} ({contact})"))
            .timeout(Duration::from_secs(60))
            .build().map_err(|e| e.to_string())?;
        Ok(Self { client })
    }

    async fn request_json(&self, url: &str) -> Result<Option<Value>, String> {
        for attempt in 0..3 {
            tokio::time::sleep(Duration::from_millis(1500)).await;
            match self.client.get(url).header("Accept", "application/json").send().await {
                Ok(response) if response.status() == StatusCode::NOT_FOUND => return Ok(None),
                Ok(response) if response.status().is_success() => {
                    return response.json::<Value>().await.map(Some).map_err(|e| format!("invalid Transfermarkt JSON: {e}"));
                }
                Ok(response) if response.status().is_client_error() && response.status() != StatusCode::TOO_MANY_REQUESTS => {
                    return Err(format!("Transfermarkt TMAPI returned HTTP {}", response.status()));
                }
                Ok(response) => {
                    if attempt == 2 { return Err(format!("Transfermarkt TMAPI returned HTTP {}", response.status())); }
                }
                Err(error) if attempt == 2 => return Err(format!("Transfermarkt TMAPI request failed: {error}")),
                Err(_) => {}
            }
            tokio::time::sleep(Duration::from_secs(3 * (attempt + 1))).await;
        }
        Err("Transfermarkt retry budget exhausted".into())
    }

    pub async fn market_value(&self, tm_id: &str) -> Result<Option<MarketValue>, String> {
        if !valid_external_id(tm_id) { return Err("invalid Transfermarkt player id".into()); }
        let url = format!("{API}/player/{tm_id}/market-value-history");
        let Some(payload) = self.request_json(&url).await? else { return Ok(None) };
        parse_market_value_history(&payload)
    }

    pub async fn season_stats(&self, tm_id: &str) -> Result<Vec<SeasonStat>, String> {
        if !valid_external_id(tm_id) { return Err("invalid Transfermarkt player id".into()); }
        let url = format!("{API}/player/{tm_id}/performance-game");
        let Some(payload) = self.request_json(&url).await? else { return Ok(Vec::new()) };
        parse_season_stats(&payload)
    }

    pub async fn portrait(&self, tm_id: &str) -> Result<Option<String>, String> {
        if !valid_external_id(tm_id) { return Err("invalid Transfermarkt player id".into()); }
        let url = format!("{PROFILE}{tm_id}");
        tokio::time::sleep(Duration::from_millis(1500)).await;
        let response = self.client.get(&url).header("Accept", "text/html,application/xhtml+xml").send().await
            .map_err(|e| format!("Transfermarkt profile request failed: {e}"))?;
        if response.status() == StatusCode::NOT_FOUND { return Ok(None); }
        if !response.status().is_success() { return Err(format!("Transfermarkt profile returned HTTP {}", response.status())); }
        let html = response.text().await.map_err(|e| e.to_string())?;
        if looks_like_challenge(&html) || !has_profile_content(&html) {
            return Err("Transfermarkt returned an interstitial or non-profile HTML page; keep the backfill job retryable".into());
        }
        Ok(parse_portrait_url(&html))
    }
}

fn valid_external_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= 20 && value.chars().all(|c| c.is_ascii_digit()) && value != "0"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_transfermarkt_value_with_actual_source_date() {
        let payload = serde_json::json!({
            "success": true,
            "data": {
                "current": { "marketValue": { "value": "€15.00m", "determined": "02/06/2026" } },
                "history": []
            }
        });
        let value = parse_market_value_history(&payload).unwrap().unwrap();
        assert_eq!(value.value_eur, 15_000_000);
        assert_eq!(value.valued_at, "2026-06-02");
    }

    #[test]
    fn malformed_success_is_not_treated_as_no_data() {
        let payload = serde_json::json!({"success": false});
        assert!(parse_market_value_history(&payload).is_err());
    }

    #[test]
    fn newest_historic_value_wins_when_current_date_is_missing() {
        let payload = serde_json::json!({
            "success": true,
            "data": {
                "current": { "marketValue": { "value": "€1m" } },
                "history": [
                    {"marketValue": {"value": "€800k", "determined": "2025-01-01"}},
                    {"marketValue": {"value": "€1.2m", "determined": "2026-02-01"}}
                ]
            }
        });
        let value = parse_market_value_history(&payload).unwrap().unwrap();
        assert_eq!(value.value_eur, 1_200_000);
        assert_eq!(value.valued_at, "2026-02-01");
    }

    #[test]
    fn transfermarkt_interstitial_is_not_treated_as_a_no_photo_profile() {
        let html = "<html><title>Just a moment</title><body>Checking your browser</body></html>";
        assert!(looks_like_challenge(html));
        assert!(!has_profile_content(html));
        assert!(!has_profile_content("<html><body></body></html>"));
        assert!(has_profile_content("<div data-header__profile-container></div>"));
    }

    #[test]
    fn transfermarkt_dummy_portraits_are_rejected() {
        let html = r#"<meta property="og:image" content="https://tmssl.akamaized.net/images/portrait/default.jpg">"#;
        assert_eq!(parse_portrait_url(html), None);
    }
}
