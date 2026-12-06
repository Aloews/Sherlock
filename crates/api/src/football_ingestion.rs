use crate::supabase::SupabaseRest;
use reqwest::Client;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

const ODDS_API: &str = "https://api.the-odds-api.com/v4";
const SCORES_DAYS_FROM: u8 = 3;
const SPORT_KEYS: &[&str] = &[
    "soccer_epl",
    "soccer_spain_la_liga",
    "soccer_italy_serie_a",
    "soccer_germany_bundesliga",
    "soccer_france_ligue_one",
    "soccer_russia_premier_league",
    "soccer_netherlands_eredivisie",
    "soccer_portugal_primeira_liga",
    "soccer_turkey_super_league",
    "soccer_japan_j_league",
    "soccer_korea_kleague1",
    "soccer_china_superleague",
    "soccer_usa_mls",
    "soccer_mexico_ligamx",
    "soccer_brazil_campeonato",
    "soccer_argentina_primera_division",
    "soccer_uefa_champs_league",
    "soccer_uefa_europa_league",
    "soccer_uefa_europa_conference_league",
    "soccer_uefa_champs_league_qualification",
    "soccer_conmebol_copa_libertadores",
    "soccer_conmebol_copa_sudamericana",
    "soccer_uefa_nations_league",
];

#[derive(Clone)]
pub(crate) struct FootballIngestion {
    db: SupabaseRest,
    api_key: Arc<str>,
    http: Client,
}

#[derive(Clone, Debug, Deserialize)]
struct OddsEvent {
    id: Option<String>,
    sport_key: Option<String>,
    commence_time: Option<String>,
    home_team: Option<String>,
    away_team: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct OddsScore {
    id: Option<String>,
    completed: Option<bool>,
    home_team: Option<String>,
    away_team: Option<String>,
    scores: Option<Vec<NamedScore>>,
}

#[derive(Clone, Debug, Deserialize)]
struct NamedScore {
    name: Option<String>,
    score: Option<Value>,
}

#[derive(Clone, Debug, Deserialize)]
struct SportRow {
    sport_key: Option<String>,
}

impl FootballIngestion {
    pub(crate) fn new(db: SupabaseRest, api_key: &str) -> Result<Self, String> {
        if api_key.trim().is_empty() {
            return Err("ODDS_API_KEY is empty".into());
        }
        let http = Client::builder()
            .timeout(Duration::from_secs(20))
            .user_agent("SherlockScholesBot/1.0 (+https://github.com/Aloews/Sherlock)")
            .build()
            .map_err(|error| format!("Odds API HTTP client setup failed: {error}"))?;
        Ok(Self {
            db,
            api_key: Arc::from(api_key.trim()),
            http,
        })
    }

    async fn reserve_credits(&self, credits: i32) -> Result<bool, String> {
        self.db.rpc(
            "spend_odds_credits",
            &json!({ "p_credits": credits }),
        ).await
    }

    async fn credits_left(&self) -> Option<i64> {
        self.db.rpc("odds_credits_left", &json!({})).await.ok()
    }

    async fn fetch_events(&self, sport: &str) -> Result<Vec<OddsEvent>, String> {
        let response = self.http.get(format!("{ODDS_API}/sports/{sport}/events"))
            .query(&[("apiKey", self.api_key.as_ref())])
            .send().await
            .map_err(|error| format!("The Odds API events request failed: {error}"))?;
        let status = response.status();
        if !status.is_success() {
            return Err(format!("The Odds API events returned HTTP {status}"));
        }
        response.json::<Vec<OddsEvent>>().await
            .map_err(|error| format!("The Odds API events payload was invalid: {error}"))
    }

    async fn fetch_scores(&self, sport: &str) -> Result<Vec<OddsScore>, String> {
        let response = self.http.get(format!("{ODDS_API}/sports/{sport}/scores"))
            .query(&[
                ("daysFrom", SCORES_DAYS_FROM.to_string()),
                ("apiKey", self.api_key.to_string()),
            ])
            .send().await
            .map_err(|error| format!("The Odds API scores request failed: {error}"))?;
        let status = response.status();
        if !status.is_success() {
            return Err(format!("The Odds API scores returned HTTP {status}"));
        }
        response.json::<Vec<OddsScore>>().await
            .map_err(|error| format!("The Odds API scores payload was invalid: {error}"))
    }

    pub(crate) async fn refresh_fixtures(&self) -> Result<Value, String> {
        // /events is free, but reserve(0) deliberately goes through the same
        // quota ledger as paid calls so accounting has one source of truth.
        if !self.reserve_credits(0).await? {
            return Err("Odds API credit ledger refused the zero-cost events request".into());
        }

        let mut total = 0usize;
        let mut written = 0usize;
        let mut failures = Vec::new();
        let mut successful_sports = 0usize;

        for sport in SPORT_KEYS {
            let events = match self.fetch_events(sport).await {
                Ok(events) => events,
                Err(error) => {
                    failures.push(json!({ "sport": sport, "reason": error }));
                    continue;
                }
            };
            let rows: Vec<Value> = events.into_iter()
                .filter_map(|event| {
                    let id = event.id?;
                    let commence_at = event.commence_time?;
                    let home_team = event.home_team?;
                    let away_team = event.away_team?;
                    if id.trim().is_empty()
                        || home_team.trim().is_empty()
                        || away_team.trim().is_empty()
                    {
                        return None;
                    }
                    Some(json!({
                        "id": id,
                        "sport_key": event.sport_key.unwrap_or_else(|| (*sport).to_owned()),
                        "commence_at": commence_at,
                        "home_team": home_team,
                        "away_team": away_team,
                    }))
                })
                .collect();

            if rows.is_empty() {
                successful_sports += 1;
                continue;
            }

            total += rows.len();
            match self.db.rpc::<i64>(
                "upsert_fixtures",
                &json!({ "p_rows": rows }),
            ).await {
                Ok(count) if count >= 0 => {
                    written += count as usize;
                    successful_sports += 1;
                }
                Ok(_) => failures.push(json!({
                    "sport": sport,
                    "reason": "upsert_fixtures returned a negative row count",
                })),
                Err(error) => failures.push(json!({
                    "sport": sport,
                    "reason": format!("upsert_fixtures failed: {error}"),
                })),
            }
        }

        if total == 0 && !failures.is_empty() {
            return Err(format!(
                "no fixture rows were ingested; {} competition requests or writes failed",
                failures.len()
            ));
        }

        Ok(json!({
            "fixtures_fetched": total,
            "rows_written_or_updated": written,
            "sports_requested": SPORT_KEYS.len(),
            "sports_successful": successful_sports,
            "failures": failures,
            "credits_left": self.credits_left().await,
        }))
    }

    async fn list_sports(&self, rpc_name: &str) -> Result<Vec<String>, String> {
        let rows: Vec<SportRow> = self.db.rpc(rpc_name, &json!({})).await?;
        Ok(rows.into_iter()
            .filter_map(|row| row.sport_key)
            .filter(|sport| !sport.trim().is_empty())
            .collect())
    }

    pub(crate) async fn refresh_scores(&self, include_recent: bool) -> Result<Value, String> {
        let prediction_sports = self.list_sports("sports_awaiting_scores").await?;
        let mut recent_sports = Vec::new();
        let mut failures = Vec::new();
        if include_recent {
            match self.list_sports("sports_needing_recent_scores").await {
                Ok(rows) => recent_sports = rows,
                Err(error) => failures.push(json!({
                    "source": "sports_needing_recent_scores",
                    "reason": error,
                })),
            }
        }

        let sports: BTreeSet<String> = prediction_sports.iter()
            .chain(recent_sports.iter())
            .cloned()
            .collect();
        if sports.is_empty() {
            return Ok(json!({
                "sports": 0,
                "scored": 0,
                "settled": 0,
                "credits_left": self.credits_left().await,
                "failures": failures,
            }));
        }

        let mut rows = Vec::new();
        let mut spent = 0usize;
        let mut fetched_sports = 0usize;

        for sport in &sports {
            // Reserve exactly one credit BEFORE requesting this competition.
            // A refused reservation stops the loop; it is never bypassed.
            if !self.reserve_credits(1).await? {
                failures.push(json!({ "sport": sport, "reason": "budget_exhausted" }));
                break;
            }
            spent += 1;

            match self.fetch_scores(sport).await {
                Ok(events) => {
                    fetched_sports += 1;
                    for event in events {
                        if let Some(row) = score_row(event) {
                            rows.push(row);
                        }
                    }
                }
                Err(error) => failures.push(json!({ "sport": sport, "reason": error })),
            }
        }

        let written = if rows.is_empty() {
            0
        } else {
            self.db.rpc::<i64>(
                "upsert_fixture_scores",
                &json!({ "p_rows": rows }),
            ).await?.max(0) as usize
        };

        // Settlement is intentionally invoked even with zero score rows: a
        // prior run may have stored the result but failed before settlement.
        let (settled, settlement_error) = match self.db.rpc::<i64>("settle_predictions", &json!({})).await {
            Ok(count) => (count.max(0) as usize, None),
            Err(error) => {
                failures.push(json!({
                    "source": "settle_predictions",
                    "reason": error,
                }));
                (0, Some("settlement_failed"))
            }
        };

        Ok(json!({
            "sports": sports.len(),
            "sports_from_predictions": prediction_sports.len(),
            "sports_from_recent": recent_sports.len(),
            "sports_fetched": fetched_sports,
            "credits_spent": spent,
            "scored": written,
            "settled": settled,
            "settlement_error": settlement_error,
            "failures": failures,
            "credits_left": self.credits_left().await,
        }))
    }
}

fn numeric_score(value: Option<&Value>) -> Option<i16> {
    let value = value?;
    let parsed = value.as_i64()
        .or_else(|| value.as_str().and_then(|text| text.parse::<i64>().ok()))?;
    i16::try_from(parsed).ok().filter(|score| *score >= 0)
}

fn score_row(event: OddsScore) -> Option<Value> {
    if event.completed != Some(true) {
        return None;
    }
    let id = event.id?.trim().to_owned();
    let home_team = event.home_team?;
    let away_team = event.away_team?;
    if id.is_empty() || home_team.is_empty() || away_team.is_empty() {
        return None;
    }
    let scores = event.scores?;
    let find = |team: &str| {
        scores.iter().find(|score| score.name.as_deref() == Some(team))
            .and_then(|score| numeric_score(score.score.as_ref()))
    };
    let home_score = find(&home_team)?;
    let away_score = find(&away_team)?;
    Some(json!({
        "id": id,
        "home_score": home_score,
        "away_score": away_score,
        "completed": true,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn score_rows_match_home_and_away_by_name_not_array_position() {
        let row = score_row(OddsScore {
            id: Some("event-1".into()),
            completed: Some(true),
            home_team: Some("Home FC".into()),
            away_team: Some("Away FC".into()),
            scores: Some(vec![
                NamedScore { name: Some("Away FC".into()), score: Some(json!("1")) },
                NamedScore { name: Some("Home FC".into()), score: Some(json!("3")) },
            ]),
        }).unwrap();
        assert_eq!(row["home_score"], 3);
        assert_eq!(row["away_score"], 1);
    }

    #[test]
    fn unfinished_match_and_unknown_team_score_are_never_written() {
        let mut event = OddsScore {
            id: Some("event-2".into()),
            completed: Some(false),
            home_team: Some("Home FC".into()),
            away_team: Some("Away FC".into()),
            scores: Some(vec![
                NamedScore { name: Some("Home FC".into()), score: Some(json!("0")) },
                NamedScore { name: Some("Away FC".into()), score: Some(json!("0")) },
            ]),
        };
        assert!(score_row(event.clone()).is_none());
        event.completed = Some(true);
        event.scores.as_mut().unwrap()[0].name = Some("Other FC".into());
        assert!(score_row(event).is_none());
    }
}
