use chrono::NaiveDate;
use reqwest::{Client, StatusCode};
use scraper::{Html, Selector};
use serde::Serialize;
use serde_json::Value;
use std::time::Duration;

const API: &str = "https://tmapi.transfermarkt.technology";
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
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let absolute = if value.starts_with("//") {
        format!("https:{value}")
    } else if value.starts_with('/') {
        format!("https://www.transfermarkt.com{value}")
    } else {
        value.to_owned()
    };
    let parsed = reqwest::Url::parse(&absolute).ok()?;
    if parsed.scheme() != "https" {
        return None;
    }
    if !matches!(
        parsed.host_str()?,
        "img.a.transfermarkt.technology" | "tmssl.akamaized.net"
    ) {
        return None;
    }
    let path = parsed.path().to_ascii_lowercase();
    if path.contains("default") || path.contains("dummy") || path.contains("missing") {
        return None;
    }
    Some(parsed.to_string())
}

fn has_profile_content(html: &str) -> bool {
    let lower = html.to_ascii_lowercase();
    [
        "data-header__market-value-wrapper",
        "data-header__profile-container",
        "data-header__profile-image",
        "data-header__club-info",
        "data-header__info-box",
        "data-header__details",
        "databild",
        "data-bild",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn looks_like_challenge(html: &str) -> bool {
    let lower = html.to_ascii_lowercase();
    [
        "captcha",
        "just_a_moment",
        "just a moment",
        "verify you are human",
        "checking your browser",
        "enable javascript and then reload",
        "access denied",
        "too many requests",
        "rate limit",
        "robot check",
        "cf-chl-",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn first_srcset_url(value: &str) -> Option<&str> {
    value.split(',').next()?.split_whitespace().next()
}

fn append_valid_candidate(raw: Option<&str>, output: &mut Vec<String>) {
    if let Some(url) = raw.and_then(valid_portrait_url) {
        if !output.contains(&url) {
            output.push(url);
        }
    }
}

pub fn parse_portrait_url(html: &str) -> Option<String> {
    let document = Html::parse_document(html);
    let meta_selector = Selector::parse(
        "meta[property='og:image'], meta[name='twitter:image'], meta[name='twitter:image:src']"
    ).ok()?;
    let mut candidates = Vec::new();

    for meta in document.select(&meta_selector) {
        append_valid_candidate(meta.value().attr("content"), &mut candidates);
    }

    // Transfermarkt has rendered portraits on the image node, its parent
    // profile-image/profile-container, or a nested <picture><source srcset>.
    // Only inspect portrait-marked elements so team logos and unrelated page
    // thumbnails can never be mistaken for a player's photograph.
    let marked_selector = Selector::parse(
        "img.data-header__profile-image, source.data-header__profile-image, \
         [class*='profile-image'] img, [class*='profile-image'] source, \
         [class*='profile-container'] img, [class*='profile-container'] source, \
         [data-bild] img, [data-bild] source, img[data-bild], source[data-bild], \
         img[databild], source[databild]"
    ).ok()?;

    for image in document.select(&marked_selector) {
        let value = image.value();
        for key in ["src", "data-src", "data-bild", "databild", "data-original", "data-lazy-src"] {
            append_valid_candidate(value.attr(key), &mut candidates);
        }
        for key in ["srcset", "data-srcset"] {
            append_valid_candidate(value.attr(key).and_then(first_srcset_url), &mut candidates);
        }
    }

    candidates.into_iter().next()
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
        if !valid_external_id(tm_id) {
            return Err("invalid Transfermarkt player id".into());
        }

        // Match the legacy collector's regional fallback order. A block, 429,
        // empty 202 or challenge is a provider-health failure: stop immediately
        // instead of multiplying the same request across regional hosts.
        const HOSTS: [&str; 5] = [
            "www.transfermarkt.com",
            "www.transfermarkt.nl",
            "www.transfermarkt.co.uk",
            "www.transfermarkt.world",
            "www.transfermarkt.us",
        ];

        let mut saw_valid_profile_shell = false;
        for host in HOSTS {
            let url = format!("https://{host}/-/profil/spieler/{tm_id}");
            tokio::time::sleep(Duration::from_millis(1500)).await;
            let response = self.client
                .get(&url)
                .header("Accept", "text/html,application/xhtml+xml")
                .header("Accept-Language", "en")
                .send()
                .await
                .map_err(|e| format!("Transfermarkt profile transport failure for {host}: {e}"))?;

            let status = response.status();
            if status == StatusCode::NOT_FOUND {
                continue;
            }
            if status == StatusCode::FORBIDDEN || status == StatusCode::TOO_MANY_REQUESTS {
                let retry_after = response.headers().get(reqwest::header::RETRY_AFTER)
                    .and_then(|v| v.to_str().ok()).unwrap_or("unknown");
                return Err(format!("Transfermarkt blocked request: HTTP {status}, retry_after={retry_after}, host={host}"));
            }
            if status == StatusCode::ACCEPTED {
                let body = response.bytes().await.map_err(|e| format!("Transfermarkt HTTP 202 body read failed: {e}"))?;
                if body.is_empty() {
                    return Err(format!("Transfermarkt returned empty HTTP 202 response for {host}; transient_empty_response bytes=0"));
                }
                let html = String::from_utf8_lossy(&body);
                if looks_like_challenge(&html) {
                    return Err(format!("Transfermarkt HTTP 202 challenge for {host}; retryable"));
                }
                if let Some(photo) = parse_portrait_url(&html) {
                    return self.verify_portrait_image(&photo).await.map(Some);
                }
                if has_profile_content(&html) {
                    saw_valid_profile_shell = true;
                    continue;
                }
                return Err(format!("Transfermarkt HTTP 202 returned non-profile body for {host}; retryable"));
            }
            if status.is_server_error() {
                return Err(format!("Transfermarkt upstream HTTP {status} for {host}; retryable"));
            }
            if !status.is_success() {
                return Err(format!("Transfermarkt profile returned HTTP {status} for {host}"));
            }

            let body = response.bytes().await
                .map_err(|e| format!("Transfermarkt profile body read failed for {host}: {e}"))?;
            if body.is_empty() {
                return Err(format!("Transfermarkt HTTP {status} empty response for {host}; retryable bytes=0"));
            }
            let html = String::from_utf8_lossy(&body);
            if looks_like_challenge(&html) {
                return Err(format!("Transfermarkt challenge=cloudflare status={status} host={host}; retryable"));
            }

            if let Some(photo) = parse_portrait_url(&html) {
                return self.verify_portrait_image(&photo).await.map(Some);
            }
            if has_profile_content(&html) {
                saw_valid_profile_shell = true;
                // A valid player page with no portrait is confirmed no_data
                // only after trying the same player's other regional profile pages.
                continue;
            }

            return Err(format!("Transfermarkt status={status} bytes={} shell=0 portrait=0 for {host}; unknown HTML layout, retryable", body.len()));
        }

        if saw_valid_profile_shell {
            Ok(None)
        } else {
            Err("Transfermarkt profile not found on regional hosts; no valid profile shell was returned, keep job retryable".into())
        }
    }

    async fn verify_portrait_image(&self, url: &str) -> Result<String, String> {
        let response = self.client.get(url)
            .header(reqwest::header::RANGE, "bytes=0-1023")
            .header(reqwest::header::ACCEPT, "image/*")
            .send().await
            .map_err(|e| format!("Transfermarkt portrait reachability check failed: {e}"))?;
        if response.status().is_success() || response.status() == StatusCode::PARTIAL_CONTENT {
            let content_type = response.headers().get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()).unwrap_or("");
            if content_type.to_ascii_lowercase().starts_with("image/") {
                return Ok(url.to_owned());
            }
            return Err(format!("Transfermarkt portrait candidate did not return image content ({content_type})"));
        }
        if response.status() == StatusCode::FORBIDDEN || response.status() == StatusCode::TOO_MANY_REQUESTS {
            return Err(format!("Transfermarkt portrait CDN blocked request with HTTP {}", response.status()));
        }
        Err(format!("Transfermarkt portrait URL returned HTTP {}", response.status()))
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
    fn transfermarkt_nested_srcset_and_lazy_portraits_match_legacy_parser() {
        let html = r#"<div class="data-header__profile-image"><picture><source srcset="//img.a.transfermarkt.technology/portrait/big/670688-123456.jpg 1x, //img.a.transfermarkt.technology/portrait/big/670688-654321.jpg 2x"><img src="https://img.a.transfermarkt.technology/portrait/big/default.jpg"></picture></div>"#;
        assert_eq!(
            parse_portrait_url(html).as_deref(),
            Some("https://img.a.transfermarkt.technology/portrait/big/670688-123456.jpg")
        );
        let lazy = r#"<div class="data-header__profile-image"><img data-srcset="//img.a.transfermarkt.technology/portrait/big/670688-123456.jpg 1x" src="/portrait/big/default.jpg"></div>"#;
        assert_eq!(
            parse_portrait_url(lazy).as_deref(),
            Some("https://img.a.transfermarkt.technology/portrait/big/670688-123456.jpg")
        );
        let unrelated = r#"<img class="team-logo" src="https://img.a.transfermarkt.technology/portrait/big/670688-123456.jpg">"#;
        assert_eq!(parse_portrait_url(unrelated), None);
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
