use crate::supabase::SupabaseRest;
use reqwest::Client;
use serde::Deserialize;
use serde_json::{json, Value};
use chrono::Datelike;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

const SCOREBOARD: &str = "https://site.api.espn.com/apis/site/v2/sports/soccer";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(12);
const RUN_BUDGET: Duration = Duration::from_secs(100);
const SCORES_BACK_HOURS: i64 = 4;
const USER_AGENT: &str = "SherlockScholesBot/1.0 (+https://github.com/Aloews/Sherlock)";

const PLAYED_STATUSES: &[&str] = &[
    "STATUS_IN_PROGRESS",
    "STATUS_FIRST_HALF",
    "STATUS_HALFTIME",
    "STATUS_SECOND_HALF",
    "STATUS_END_PERIOD",
    "STATUS_OVERTIME",
    "STATUS_SHOOTOUT",
    "STATUS_FULL_TIME",
    "STATUS_FINAL",
    "STATUS_FINAL_PEN",
];
const DONE_STATUSES: &[&str] = &[
    "STATUS_FULL_TIME",
    "STATUS_FINAL",
    "STATUS_FINAL_PEN",
];

#[derive(Clone)]
pub(crate) struct EspnIngestion {
    db: SupabaseRest,
    http: Client,
}

#[derive(Clone, Debug, Deserialize)]
struct League {
    espn_slug: String,
    sport_key: String,
}

fn as_i16(value: Option<&Value>) -> Option<i16> {
    let value = value?;
    let parsed = value.as_i64()
        .or_else(|| value.as_str().and_then(|text| text.parse::<i64>().ok()))?;
    i16::try_from(parsed).ok().filter(|score| *score >= 0)
}

fn month_key(date: chrono::DateTime<chrono::Utc>) -> String {
    format!("{:04}{:02}", date.year(), date.month())
}

fn full_calendar_months(now: chrono::DateTime<chrono::Utc>) -> Vec<String> {
    (-1..=1).map(|offset| {
        let total_months = now.year() * 12 + now.month0() as i32 + offset;
        let year = total_months.div_euclid(12);
        let month = total_months.rem_euclid(12) + 1;
        format!("{year:04}{month:02}")
    }).collect()
}

fn score_window_months(
    now: chrono::DateTime<chrono::Utc>,
    back_hours: i64,
) -> Vec<String> {
    let back = now - chrono::Duration::hours(back_hours);
    let mut months = vec![month_key(back)];
    let current = month_key(now);
    if months.first() != Some(&current) {
        months.push(current);
    }
    months
}

impl EspnIngestion {
    pub(crate) fn new(db: SupabaseRest) -> Result<Self, String> {
        let http = Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .user_agent(USER_AGENT)
            .build()
            .map_err(|error| format!("ESPN HTTP client setup failed: {error}"))?;
        Ok(Self { db, http })
    }

    async fn leagues(&self, rpc_name: &str) -> Result<Vec<League>, String> {
        self.db.rpc(rpc_name, &json!({})).await
    }

    async fn scoreboard(&self, slug: &str, month: Option<&str>) -> Result<Value, String> {
        let mut request = self.http.get(format!("{SCOREBOARD}/{slug}/scoreboard"));
        if let Some(month) = month {
            request = request.query(&[("dates", month)]);
        }
        let response = request.send().await
            .map_err(|error| format!("ESPN {slug} request failed: {error}"))?;
        let status = response.status();
        if !status.is_success() {
            return Err(format!("ESPN {slug} returned HTTP {status}"));
        }
        response.json::<Value>().await
            .map_err(|error| format!("ESPN {slug} returned invalid JSON: {error}"))
    }

    /// Collect all national-team fixtures in the previous/current/next month,
    /// or refresh scores only for national leagues in the short live window.
    pub(crate) async fn refresh_national(
        &self,
        scores_only: bool,
    ) -> Result<Value, String> {
        let started = Instant::now();
        let source = if scores_only {
            "national_leagues_in_play"
        } else {
            "espn_national_leagues"
        };
        let leagues = self.leagues(source).await?;
        if leagues.is_empty() {
            return Ok(json!({
                "mode": if scores_only { "scores" } else { "calendar" },
                "leagues": 0,
                "asked": 0,
                "fetched": 0,
                "note": "no national-team leagues in the current window",
            }));
        }

        let now = chrono::Utc::now();
        let months = if scores_only {
            score_window_months(now, SCORES_BACK_HOURS)
        } else {
            full_calendar_months(now)
        };
        let mut rows = BTreeMap::<String, Value>::new();
        let mut failures = Vec::new();
        let mut per_league = BTreeMap::<String, usize>::new();
        let mut asked = 0usize;
        let mut ran_out = false;

        'outer: for league in &leagues {
            for month in &months {
                if started.elapsed() > RUN_BUDGET {
                    ran_out = true;
                    break 'outer;
                }
                asked += 1;
                let data = match self.scoreboard(&league.espn_slug, Some(month)).await {
                    Ok(data) => data,
                    Err(error) => {
                        // Off-season/unknown ESPN competitions may return 400.
                        // Keep 4xx non-fatal and make provider/server failures visible.
                        if !error.contains("HTTP 400") && !error.contains("HTTP 404") {
                            failures.push(json!({
                                "league": league.espn_slug,
                                "month": month,
                                "reason": error,
                            }));
                        }
                        continue;
                    }
                };
                let events = data.get("events").and_then(Value::as_array)
                    .cloned().unwrap_or_default();
                for event in events {
                    let Some(row) = parse_national_event(&event, &league.sport_key) else {
                        continue;
                    };
                    *per_league.entry(league.sport_key.clone()).or_default() += 1;
                    let id = row.get("event_id").and_then(Value::as_str).unwrap_or("");
                    if !id.is_empty() {
                        rows.insert(id.to_owned(), row);
                    }
                }
            }
        }

        if rows.is_empty() {
            return Ok(json!({
                "mode": if scores_only { "scores" } else { "calendar" },
                "leagues": leagues.len(),
                "asked": asked,
                "fetched": 0,
                "failures": failures,
                "ran_out": ran_out,
            }));
        }

        let payload = Value::Array(rows.into_values().collect());
        let fetched = payload.as_array().map(Vec::len).unwrap_or(0);
        let applied: Value = self.db.rpc(
            "apply_espn_fixtures",
            &json!({ "p_rows": payload }),
        ).await?;
        let counts = applied.as_array().and_then(|items| items.first())
            .cloned().unwrap_or(Value::Null);

        Ok(json!({
            "mode": if scores_only { "scores" } else { "calendar" },
            "leagues": leagues.len(),
            "asked": asked,
            "fetched": fetched,
            "inserted": counts.get("inserted").and_then(Value::as_i64).unwrap_or(0),
            "updated": counts.get("updated").and_then(Value::as_i64).unwrap_or(0),
            "per_league": per_league,
            "failures": failures,
            "ran_out": ran_out,
            "seconds": started.elapsed().as_secs(),
        }))
    }

    /// Read current ESPN club competitions and reconcile scores through the
    /// existing name/alias-aware RPC. Scheduled fixtures remain owned by the
    /// Odds API; ESPN only fills score/status fields for matching club rows.
    pub(crate) async fn refresh_club_scores(&self) -> Result<Value, String> {
        let leagues = self.leagues("espn_leagues_in_play").await?;
        if leagues.is_empty() {
            return Ok(json!({
                "leagues": 0,
                "fetched": 0,
                "written": 0,
                "note": "no ESPN club leagues currently in play",
            }));
        }

        let mut rows = Vec::new();
        let mut failures = Vec::new();
        for league in &leagues {
            let data = match self.scoreboard(&league.espn_slug, None).await {
                Ok(data) => data,
                Err(error) => {
                    failures.push(format!("{}: {error}", league.espn_slug));
                    continue;
                }
            };
            for event in data.get("events").and_then(Value::as_array).into_iter().flatten() {
                let Some(row) = parse_club_score_event(event, &league.sport_key) else {
                    continue;
                };
                rows.push(row);
            }
        }

        if rows.is_empty() {
            return Ok(json!({
                "leagues": leagues.len(),
                "fetched": 0,
                "written": 0,
                "failures": failures,
                "note": "no played score rows returned by ESPN",
            }));
        }

        let fetched = rows.len();
        let applied: Value = self.db.rpc(
            "apply_espn_scores",
            &json!({ "p_rows": rows }),
        ).await?;
        let counts = applied.as_array().and_then(|items| items.first())
            .cloned().unwrap_or(Value::Null);
        Ok(json!({
            "leagues": leagues.len(),
            "fetched": fetched,
            "written": counts.get("written").and_then(Value::as_i64).unwrap_or(0),
            "ambiguous": counts.get("ambiguous").and_then(Value::as_i64).unwrap_or(0),
            "unmatched": counts.get("unmatched").and_then(Value::as_i64).unwrap_or(0),
            "seen": counts.get("seen").and_then(Value::as_i64).unwrap_or(0),
            "failures": failures,
        }))
    }
}

fn event_status(event: &Value) -> Option<(&str, bool)> {
    let status = event.pointer("/competitions/0/status/type")?;
    let name = status.get("name")?.as_str()?;
    let completed = status.get("completed").and_then(Value::as_bool).unwrap_or(false)
        || DONE_STATUSES.contains(&name);
    Some((name, completed))
}

fn competitors(event: &Value) -> Option<(Value, Value)> {
    let competitors = event.pointer("/competitions/0/competitors")?.as_array()?;
    let mut home = None;
    let mut away = None;
    for competitor in competitors {
        match competitor.get("homeAway").and_then(Value::as_str) {
            Some("home") => home = Some(competitor.clone()),
            Some("away") => away = Some(competitor.clone()),
            _ => {}
        }
    }
    Some((home?, away?))
}

fn team_name(competitor: &Value) -> Option<String> {
    competitor.pointer("/team/displayName")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .filter(|value| !value.trim().is_empty())
}

fn parse_national_event(event: &Value, sport_key: &str) -> Option<Value> {
    let event_id = event.get("id")?.as_str()?.trim();
    let commence_at = event.get("date")?.as_str()?;
    let (home, away) = competitors(event)?;
    let home_team = team_name(&home)?;
    let away_team = team_name(&away)?;
    let (status, completed) = event_status(event)?;
    let played = PLAYED_STATUSES.contains(&status);
    let home_score = if played { as_i16(home.get("score")) } else { None };
    let away_score = if played { as_i16(away.get("score")) } else { None };

    Some(json!({
        "event_id": event_id,
        "sport_key": sport_key,
        "commence_at": commence_at,
        "home_team": home_team,
        "away_team": away_team,
        "home_score": home_score,
        "away_score": away_score,
        "completed": completed,
    }))
}

fn parse_club_score_event(event: &Value, sport_key: &str) -> Option<Value> {
    let commence_at = event.get("date")?.as_str()?;
    let (home, away) = competitors(event)?;
    let home_team = team_name(&home)?;
    let away_team = team_name(&away)?;
    let (status, completed) = event_status(event)?;
    if !PLAYED_STATUSES.contains(&status) {
        return None;
    }
    let home_score = as_i16(home.get("score"))?;
    let away_score = as_i16(away.get("score"))?;

    Some(json!({
        "sport_key": sport_key,
        "home": home_team,
        "away": away_team,
        "home_score": home_score,
        "away_score": away_score,
        "completed": completed,
        "commence_at": commence_at,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn national_full_calendar_includes_month_boundary_and_adjacent_windows() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-01-01T00:30:00Z")
            .unwrap().with_timezone(&chrono::Utc);
        assert_eq!(full_calendar_months(now), vec!["202512", "202601", "202602"]);
        assert_eq!(score_window_months(now, 4), vec!["202512", "202601"]);
    }

    #[test]
    fn scheduled_zero_zero_is_not_a_played_score() {
        let event = json!({
            "id": "event-1",
            "date": "2026-12-06T15:00:00Z",
            "competitions": [{
                "status": { "type": { "name": "STATUS_SCHEDULED", "completed": false } },
                "competitors": [
                    { "homeAway": "home", "team": { "displayName": "Home" }, "score": "0" },
                    { "homeAway": "away", "team": { "displayName": "Away" }, "score": "0" }
                ]
            }]
        });
        assert!(parse_club_score_event(&event, "soccer_test").is_none());
    }

    #[test]
    fn score_mapping_uses_home_away_identity_and_keeps_live_state_unfinished() {
        let event = json!({
            "id": "event-2",
            "date": "2026-12-06T15:00:00Z",
            "competitions": [{
                "status": { "type": { "name": "STATUS_IN_PROGRESS", "completed": false } },
                "competitors": [
                    { "homeAway": "away", "team": { "displayName": "Away" }, "score": "1" },
                    { "homeAway": "home", "team": { "displayName": "Home" }, "score": "2" }
                ]
            }]
        });
        let row = parse_national_event(&event, "national_test").unwrap();
        assert_eq!(row["home_score"], 2);
        assert_eq!(row["away_score"], 1);
        assert_eq!(row["completed"], false);
        assert!(parse_club_score_event(&event, "club_test").is_some());
    }
}
