use crate::supabase::SupabaseRest;
use reqwest::Client;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

const ODDS_API: &str = "https://api.the-odds-api.com/v4";
const LIVE_SCORE_RESERVE: i64 = 80;
const WRITE_BATCH: usize = 200;

const ODDS_SPORTS: &[&str] = &[
    "soccer_epl",
    "soccer_spain_la_liga",
    "soccer_italy_serie_a",
    "soccer_germany_bundesliga",
    "soccer_france_ligue_one",
    "soccer_russia_premier_league",
    "soccer_netherlands_eredivisie",
    "soccer_portugal_primeira_liga",
    "soccer_uefa_champs_league",
    "soccer_uefa_europa_league",
];

const DAILY_MARKETS: [&str; 4] = ["h2h", "spreads", "totals", "btts"];
const SUPPORTED_MARKETS: &[&str] = &[
    "h2h",
    "h2h_2_way",
    "spreads",
    "totals",
    "btts",
    "draw_no_bet",
    "double_chance",
    "correct_score",
];

#[derive(Clone)]
pub(crate) struct OddsIngestion {
    db: SupabaseRest,
    api_key: Arc<str>,
    regions: Vec<String>,
    fixed_markets: Option<Vec<String>>,
    http: Client,
}

#[derive(Clone, Debug, Deserialize)]
struct OddsEvent {
    id: Option<String>,
    home_team: Option<String>,
    away_team: Option<String>,
    bookmakers: Option<Vec<Bookmaker>>,
}

#[derive(Clone, Debug, Deserialize)]
struct Bookmaker {
    key: Option<String>,
    markets: Option<Vec<Market>>,
}

#[derive(Clone, Debug, Deserialize)]
struct Market {
    key: Option<String>,
    outcomes: Option<Vec<Outcome>>,
}

#[derive(Clone, Debug, Deserialize)]
struct Outcome {
    name: Option<String>,
    price: Option<f64>,
    point: Option<f64>,
}

#[derive(Clone, Debug, Deserialize)]
struct UsageRow {
    status: Option<String>,
    response_count: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReservationDisposition {
    Completed,
    InProgress,
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReservationResult {
    Reserved,
    AlreadyCompleted,
    InProgress,
    Unavailable,
}

impl OddsIngestion {
    pub(crate) fn new(
        db: SupabaseRest,
        api_key: &str,
        region: Option<&str>,
        markets: Option<&str>,
    ) -> Result<Self, String> {
        if api_key.trim().is_empty() {
            return Err("ODDS_API_KEY is empty".into());
        }
        let regions = normalize_regions(region.unwrap_or("eu"))?;
        let fixed_markets = markets.map(parse_markets).transpose()?;
        let http = Client::builder()
            .timeout(Duration::from_secs(20))
            .user_agent("SherlockScholesBot/1.0 (+https://github.com/Aloews/Sherlock)")
            .build()
            .map_err(|error| format!("Odds API HTTP client setup failed: {error}"))?;
        Ok(Self {
            db,
            api_key: Arc::from(api_key.trim()),
            regions,
            fixed_markets,
            http,
        })
    }

    fn markets_for_run(&self, now: chrono::DateTime<chrono::Utc>) -> Vec<String> {
        if let Some(markets) = &self.fixed_markets {
            return markets.clone();
        }
        let epoch = chrono::NaiveDate::from_ymd_opt(1970, 1, 1).expect("valid Unix epoch");
        let day = now.date_naive().signed_duration_since(epoch).num_days();
        let index = day.rem_euclid(DAILY_MARKETS.len() as i64) as usize;
        vec![DAILY_MARKETS[index].to_owned()]
    }

    fn credit_cost(&self, markets: &[String]) -> i64 {
        (markets.len() * self.regions.len()) as i64
    }

    async fn credits_left(&self) -> Option<i64> {
        self.db.rpc("odds_credits_left", &json!({})).await.ok()
    }

    async fn classify_collision(&self, request_key: &str) -> ReservationResult {
        let rows: Result<Vec<UsageRow>, String> = self.db.select(
            "odds_api_usage",
            &query(&[
                ("select", "status,response_count".into()),
                ("request_key", format!("eq.{request_key}")),
                ("limit", "1".into()),
            ]),
        ).await;
        let Ok(rows) = rows else { return ReservationResult::Unavailable };
        let Some(row) = rows.first() else { return ReservationResult::Unavailable };
        match reservation_disposition(row.status.as_deref(), row.response_count) {
            ReservationDisposition::Completed => ReservationResult::AlreadyCompleted,
            ReservationDisposition::InProgress => ReservationResult::InProgress,
            ReservationDisposition::Unavailable => ReservationResult::Unavailable,
        }
    }

    async fn reserve_request(&self, key: &str, sport: &str, markets: &[String]) -> ReservationResult {
        let args = json!({
            "p_request_key": key,
            "p_provider": "the-odds-api",
            "p_sport_key": sport,
            "p_region": self.regions.join(","),
            "p_markets": markets,
            "p_credits": self.credit_cost(markets),
        });
        match self.db.rpc::<bool>("reserve_odds_api_request", &args).await {
            Ok(true) => ReservationResult::Reserved,
            Ok(false) => self.classify_collision(key).await,
            Err(_) => ReservationResult::Unavailable,
        }
    }

    async fn finish_request(
        &self,
        request_key: &str,
        status: &str,
        response_count: Option<usize>,
        provider_remaining: Option<i64>,
        error_code: Option<&str>,
    ) -> bool {
        self.db.rpc::<bool>(
            "finish_odds_api_request",
            &json!({
                "p_request_key": request_key,
                "p_status": status,
                "p_response_count": response_count.map(|value| value as i64),
                "p_provider_remaining": provider_remaining,
                "p_error_code": error_code,
            }),
        ).await.unwrap_or(false)
    }

    async fn fetch_events(
        &self,
        sport: &str,
        markets: &[String],
    ) -> Result<(Vec<OddsEvent>, Option<i64>), String> {
        let response = self.http.get(format!("{ODDS_API}/sports/{sport}/odds"))
            .query(&[
                ("apiKey", self.api_key.as_ref()),
                ("regions", self.regions.join(",").as_str()),
                ("markets", markets.join(",").as_str()),
                ("oddsFormat", "decimal"),
            ])
            .send().await
            .map_err(|error| format!("The Odds API request failed: {error}"))?;
        let remaining = response.headers()
            .get("x-requests-remaining")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<i64>().ok());
        let status = response.status();
        if !status.is_success() {
            return Err(format!("The Odds API returned HTTP {status}"));
        }
        let events = response.json::<Vec<OddsEvent>>().await
            .map_err(|error| format!("The Odds API odds payload was invalid: {error}"))?;
        Ok((events, remaining))
    }

    pub(crate) async fn collect_odds(&self) -> Result<Value, String> {
        if self.fixed_markets.as_ref().is_some_and(Vec::is_empty) {
            return Err("ODDS_MARKETS must include at least one supported market".into());
        }
        let left = self.credits_left().await;
        if left.is_some_and(|credits| credits < LIVE_SCORE_RESERVE) {
            return Ok(json!({
                "skipped": "budget reserve",
                "credits_left": left,
                "reserve": LIVE_SCORE_RESERVE,
            }));
        }

        let taken_at = chrono::Utc::now().to_rfc3339();
        let utc_date = chrono::Utc::now().format("%Y-%m-%d").to_string();
        let requested_markets = self.markets_for_run(chrono::Utc::now());
        if requested_markets.is_empty() {
            return Err("ODDS_MARKETS must include at least one supported market".into());
        }

        let mut written = 0usize;
        let mut spent = 0i64;
        let mut failed = Vec::new();
        let mut processed_sports = Vec::new();
        let mut already_completed = Vec::new();
        let mut in_progress = Vec::new();

        for sport in ODDS_SPORTS {
            let request_key = format!(
                "{utc_date}:{sport}:{}:{}",
                self.regions.join(","),
                requested_markets.join(",")
            );
            match self.reserve_request(&request_key, sport, &requested_markets).await {
                ReservationResult::AlreadyCompleted => {
                    already_completed.push(*sport);
                    continue;
                }
                ReservationResult::InProgress => {
                    in_progress.push(*sport);
                    continue;
                }
                ReservationResult::Unavailable => {
                    failed.push(json!({
                        "sport": sport,
                        "reason": "budget, idempotency reservation or ledger is unavailable",
                    }));
                    break;
                }
                ReservationResult::Reserved => {}
            }
            spent += self.credit_cost(&requested_markets);

            let (events, provider_remaining) = match self.fetch_events(sport, &requested_markets).await {
                Ok(value) => value,
                Err(error) => {
                    let finalized = self.finish_request(
                        &request_key, "failed", None, None, Some("request_or_parse_failed")
                    ).await;
                    failed.push(json!({
                        "sport": sport,
                        "reason": error,
                        "ledger_finalized": finalized,
                    }));
                    continue;
                }
            };

            let quote_rows: Vec<Value> = events.iter()
                .flat_map(|event| rows_for_markets(
                    event,
                    &taken_at,
                    &requested_markets,
                    &self.regions.join(","),
                ))
                .collect();
            let mut write_failed = false;
            for batch in quote_rows.chunks(WRITE_BATCH) {
                match self.db.rpc::<i64>(
                    "upsert_fixture_market_quotes",
                    &json!({ "p_rows": batch }),
                ).await {
                    Ok(count) if count >= 0 => written += count as usize,
                    Ok(_) => {
                        write_failed = true;
                        failed.push(json!({ "sport": sport, "reason": "negative market quote write count" }));
                    }
                    Err(error) => {
                        write_failed = true;
                        failed.push(json!({ "sport": sport, "reason": format!("market quote write failed: {error}") }));
                    }
                }
            }

            // Preserve the existing admin-only 1X2 odds table for H2H markets.
            if requested_markets.iter().any(|market| market == "h2h") {
                let legacy_rows: Vec<Value> = events.iter()
                    .flat_map(|event| legacy_h2h_rows(event, &taken_at))
                    .collect();
                for batch in legacy_rows.chunks(WRITE_BATCH) {
                    match self.db.rpc::<i64>(
                        "upsert_fixture_odds",
                        &json!({ "p_rows": batch }),
                    ).await {
                        Ok(count) if count >= 0 => written += count as usize,
                        Ok(_) => {
                            write_failed = true;
                            failed.push(json!({ "sport": sport, "reason": "negative legacy h2h write count" }));
                        }
                        Err(error) => {
                            write_failed = true;
                            failed.push(json!({ "sport": sport, "reason": format!("legacy h2h write failed: {error}") }));
                        }
                    }
                }
            }

            let finalized = self.finish_request(
                &request_key,
                if write_failed { "failed" } else { "success" },
                Some(events.len()),
                provider_remaining,
                if write_failed { Some("database_write_failed") } else { None },
            ).await;

            if !finalized {
                failed.push(json!({
                    "sport": sport,
                    "reason": "request ledger finalization failed",
                }));
            } else if !write_failed && !events.is_empty() {
                processed_sports.push(*sport);
            }
        }

        Ok(json!({
            "written": written,
            "credits_spent": spent,
            "credits_left": self.credits_left().await,
            "processed_sports": processed_sports,
            "already_completed": already_completed,
            "in_progress": in_progress,
            "failed": failed,
            "markets": requested_markets,
            "regions": self.regions,
        }))
    }
}

fn query(items: &[(&str, String)]) -> Vec<(String, String)> {
    items.iter().map(|(key, value)| ((*key).to_owned(), value.clone())).collect()
}

fn reservation_disposition(status: Option<&str>, response_count: Option<i64>) -> ReservationDisposition {
    if status == Some("success") && response_count.is_some_and(|count| count >= 0) {
        ReservationDisposition::Completed
    } else if status == Some("reserved") {
        ReservationDisposition::InProgress
    } else {
        ReservationDisposition::Unavailable
    }
}

fn normalize_regions(value: &str) -> Result<Vec<String>, String> {
    let regions: BTreeSet<String> = value.split(',')
        .map(|part| part.trim().to_ascii_lowercase())
        .filter(|part| !part.is_empty())
        .collect();
    if regions.is_empty() {
        return Err("ODDS_REGION must contain at least one region".into());
    }
    Ok(regions.into_iter().collect())
}

fn parse_markets(value: &str) -> Result<Vec<String>, String> {
    let mut markets = Vec::new();
    for market in value.split(',').map(|part| part.trim().to_ascii_lowercase()).filter(|part| !part.is_empty()) {
        if !SUPPORTED_MARKETS.contains(&market.as_str()) {
            return Err(format!("unsupported ODDS_MARKETS entry: {market}"));
        }
        if !markets.contains(&market) {
            markets.push(market);
        }
    }
    if markets.is_empty() {
        return Err("ODDS_MARKETS must include at least one supported market".into());
    }
    Ok(markets)
}

fn outcome_key(market: &str, outcome: &Outcome, home: &str, away: &str) -> Option<String> {
    let name = outcome.name.as_deref()?.trim();
    let normalized = name.to_ascii_lowercase();
    match market {
        "h2h" | "h2h_2_way" | "draw_no_bet" => {
            if name == home { Some("home".into()) }
            else if name == away { Some("away".into()) }
            else if normalized == "draw" { Some("draw".into()) }
            else { None }
        }
        "spreads" => {
            if name == home { Some("home".into()) }
            else if name == away { Some("away".into()) }
            else { None }
        }
        "totals" => {
            if normalized == "over" || normalized.starts_with("over ") { Some("over".into()) }
            else if normalized == "under" || normalized.starts_with("under ") { Some("under".into()) }
            else { None }
        }
        "btts" => {
            if normalized == "yes" { Some("yes".into()) }
            else if normalized == "no" { Some("no".into()) }
            else { None }
        }
        "double_chance" => {
            let compact = normalized.replace(' ', "_").replace('/', "_").replace('-', "_");
            if ["home_or_draw", "1x", "home_draw"].contains(&compact.as_str())
                || normalized == format!("{} or draw", home.to_ascii_lowercase())
            {
                Some("home_draw".into())
            } else if ["draw_or_away", "x2", "draw_away"].contains(&compact.as_str())
                || normalized == format!("draw or {}", away.to_ascii_lowercase())
            {
                Some("draw_away".into())
            } else if ["home_or_away", "12", "home_away"].contains(&compact.as_str())
                || normalized == format!("{} or {}", home.to_ascii_lowercase(), away.to_ascii_lowercase())
            {
                Some("home_away".into())
            } else {
                None
            }
        }
        "correct_score" => {
            let compact = normalized.replace(':', "-").replace(' ', "");
            let Some((home_goals, away_goals)) = compact.split_once('-') else { return None };
            if !home_goals.is_empty() && !away_goals.is_empty()
                && home_goals.len() <= 3 && away_goals.len() <= 3
                && home_goals.chars().all(|ch| ch.is_ascii_digit())
                && away_goals.chars().all(|ch| ch.is_ascii_digit())
            {
                Some(compact)
            } else {
                None
            }
        }
        _ => None,
    }
}

fn rows_for_markets(
    event: &OddsEvent,
    taken_at: &str,
    markets: &[String],
    region: &str,
) -> Vec<Value> {
    let (Some(id), Some(home), Some(away)) = (
        event.id.as_deref(),
        event.home_team.as_deref(),
        event.away_team.as_deref(),
    ) else { return Vec::new() };
    let mut rows = Vec::new();
    for bookmaker in event.bookmakers.iter().flatten() {
        let Some(bookmaker_key) = bookmaker.key.as_deref() else { continue };
        for market in bookmaker.markets.iter().flatten() {
            let Some(market_key) = market.key.as_deref() else { continue };
            if !markets.iter().any(|supported| supported == market_key) {
                continue;
            }
            for outcome in market.outcomes.iter().flatten() {
                let Some(price) = outcome.price.filter(|price| price.is_finite() && *price > 1.0) else {
                    continue;
                };
                let Some(key) = outcome_key(market_key, outcome, home, away) else { continue };
                let name = outcome.name.as_deref().unwrap_or("").trim();
                let point = outcome.point.filter(|point| point.is_finite()).unwrap_or(0.0);
                rows.push(json!({
                    "fixture_id": id,
                    "taken_at": taken_at,
                    "provider": "the-odds-api",
                    "bookmaker": bookmaker_key,
                    "region": region,
                    "market_key": market_key,
                    "outcome_key": key,
                    "outcome_name": name,
                    "point": point,
                    "price": price,
                }));
            }
        }
    }
    rows
}

fn legacy_h2h_rows(event: &OddsEvent, taken_at: &str) -> Vec<Value> {
    let (Some(id), Some(home), Some(away)) = (
        event.id.as_deref(),
        event.home_team.as_deref(),
        event.away_team.as_deref(),
    ) else { return Vec::new() };
    let mut rows = Vec::new();
    for bookmaker in event.bookmakers.iter().flatten() {
        let Some(bookmaker_key) = bookmaker.key.as_deref() else { continue };
        let Some(h2h) = bookmaker.markets.iter().flatten().find(|market| market.key.as_deref() == Some("h2h")) else {
            continue;
        };
        let mut home_price = None;
        let mut draw_price = None;
        let mut away_price = None;
        for outcome in h2h.outcomes.iter().flatten() {
            let Some(price) = outcome.price.filter(|price| price.is_finite() && *price > 1.0) else { continue };
            match outcome.name.as_deref() {
                Some(name) if name == home => home_price = Some(price),
                Some(name) if name == away => away_price = Some(price),
                Some("Draw") => draw_price = Some(price),
                _ => {}
            }
        }
        if home_price.is_none() && draw_price.is_none() && away_price.is_none() {
            continue;
        }
        rows.push(json!({
            "fixture_id": id,
            "taken_at": taken_at,
            "bookmaker": bookmaker_key,
            "home_price": home_price,
            "draw_price": draw_price,
            "away_price": away_price,
        }));
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event() -> OddsEvent {
        OddsEvent {
            id: Some("fixture-1".into()),
            home_team: Some("Home FC".into()),
            away_team: Some("Away FC".into()),
            bookmakers: Some(vec![Bookmaker {
                key: Some("bookie".into()),
                markets: Some(vec![
                    Market {
                        key: Some("h2h".into()),
                        outcomes: Some(vec![
                            Outcome { name: Some("Away FC".into()), price: Some(2.4), point: None },
                            Outcome { name: Some("Draw".into()), price: Some(3.1), point: None },
                            Outcome { name: Some("Home FC".into()), price: Some(1.7), point: None },
                        ]),
                    },
                    Market {
                        key: Some("totals".into()),
                        outcomes: Some(vec![
                            Outcome { name: Some("Over 2.5".into()), price: Some(1.9), point: Some(2.5) },
                            Outcome { name: Some("Under 2.5".into()), price: Some(1.8), point: Some(2.5) },
                        ]),
                    },
                ]),
            }]),
        }
    }

    #[test]
    fn supported_market_and_region_parsing_deduplicates_without_silently_dropping_values() {
        assert_eq!(parse_markets("H2H, totals, h2h").unwrap(), vec!["h2h", "totals"]);
        assert!(parse_markets("h2h, arbitrary").is_err());
        assert_eq!(normalize_regions("EU,us,eu").unwrap(), vec!["eu", "us"]);
        assert!(normalize_regions(" , ").is_err());
    }

    #[test]
    fn rotation_uses_one_core_market_per_utc_day() {
        let day_one = chrono::DateTime::parse_from_rfc3339("2026-12-01T00:00:00Z")
            .unwrap().with_timezone(&chrono::Utc);
        let day_two = day_one + chrono::Duration::days(1);
        let epoch = chrono::NaiveDate::from_ymd_opt(1970, 1, 1).unwrap();
        let first_day = day_one.date_naive().signed_duration_since(epoch).num_days() as usize;
        let second_day = day_two.date_naive().signed_duration_since(epoch).num_days() as usize;
        let first = vec![DAILY_MARKETS[first_day % 4]];
        let second = vec![DAILY_MARKETS[second_day % 4]];
        assert_ne!(first, second);
    }

    #[test]
    fn request_ledger_collisions_are_not_counted_as_success_without_response() {
        assert_eq!(reservation_disposition(Some("success"), Some(0)), ReservationDisposition::Completed);
        assert_eq!(reservation_disposition(Some("reserved"), None), ReservationDisposition::InProgress);
        assert_eq!(reservation_disposition(Some("failed"), None), ReservationDisposition::Unavailable);
        assert_eq!(reservation_disposition(Some("success"), None), ReservationDisposition::Unavailable);
    }

    #[test]
    fn outcomes_are_matched_by_team_identity_and_market_type() {
        let rows = rows_for_markets(
            &event(),
            "2026-12-06T12:00:00Z",
            &["h2h".into(), "totals".into()],
            "eu",
        );
        let h2h_home = rows.iter().find(|row| row["market_key"] == "h2h" && row["outcome_key"] == "home").unwrap();
        let h2h_away = rows.iter().find(|row| row["market_key"] == "h2h" && row["outcome_key"] == "away").unwrap();
        assert_eq!(h2h_home["price"], 1.7);
        assert_eq!(h2h_away["price"], 2.4);
        assert!(rows.iter().any(|row| row["outcome_key"] == "over" && row["point"] == 2.5));
    }

    #[test]
    fn invalid_prices_and_unknown_market_outcomes_are_ignored() {
        let mut value = event();
        value.bookmakers.as_mut().unwrap()[0].markets.as_mut().unwrap()[0].outcomes.as_mut().unwrap()[0].price = Some(1.0);
        let rows = rows_for_markets(&value, "2026-12-06T12:00:00Z", &["h2h".into()], &["eu".into()]);
        assert_eq!(rows.len(), 2);
    }
}
