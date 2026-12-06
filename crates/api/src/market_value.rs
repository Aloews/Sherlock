use crate::supabase::SupabaseRest;
use sherlock_football_data::providers::transfermarkt::TransfermarktClient;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

const PAGE_SIZE: usize = 1000;
const RPC_BATCH: usize = 25;
const PRIORITY_MARKET_VALUE_EUR: i64 = 20_000_000;
const PRIORITY_LIMIT: usize = 100;
const RECENT_PRIORITY_WINDOW_HOURS: i64 = 20;

#[derive(Clone, Debug, Deserialize)]
struct MarketValueCard {
    id: String,
    name: String,
    transfermarkt_id: String,
    market_value_eur: Option<i64>,
    market_value_at: Option<String>,
    market_value_checked_at: Option<String>,
}

#[derive(Clone, Debug)]
struct MarketValueWrite {
    card_id: String,
    value_eur: Option<i64>,
    valued_at: Option<String>,
}

fn query(items: &[(&str, String)]) -> Vec<(String, String)> {
    items.iter().map(|(key, value)| ((*key).to_owned(), value.clone())).collect()
}

fn parse_checked_at(value: Option<&str>) -> Option<chrono::DateTime<chrono::Utc>> {
    let raw = value?.trim();
    chrono::DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|date| date.with_timezone(&chrono::Utc))
}

fn checked_recently(card: &MarketValueCard, now: chrono::DateTime<chrono::Utc>) -> bool {
    parse_checked_at(card.market_value_checked_at.as_deref())
        .is_some_and(|checked| {
            let age = now.signed_duration_since(checked);
            !age.is_negative() && age < chrono::Duration::hours(RECENT_PRIORITY_WINDOW_HOURS)
        })
}

fn market_value_refresh_key(card: &MarketValueCard) -> (
    String, u8, String, i64, String,
) {
    let checked = card.market_value_checked_at.clone()
        .unwrap_or_else(|| "0000-00-00T00:00:00Z".into());
    let has_source_value = card.market_value_eur.unwrap_or(0) > 0
        && card.market_value_at.as_deref().is_some_and(|value| !value.is_empty());
    let source_date = if has_source_value {
        card.market_value_at.clone().unwrap_or_default()
    } else {
        "9999-99-99".into()
    };
    (
        checked,
        if has_source_value { 0 } else { 1 },
        source_date,
        -card.market_value_eur.unwrap_or(0),
        card.name.to_lowercase(),
    )
}

async fn read_all_cards(db: &SupabaseRest) -> Result<Vec<MarketValueCard>, String> {
    let mut output = Vec::new();
    let mut offset = 0usize;
    loop {
        let page: Vec<MarketValueCard> = db.select(
            "cards",
            &query(&[
                ("select", "id,name,transfermarkt_id,market_value_eur,market_value_at,market_value_checked_at".into()),
                ("category", "in.(player,woman)".into()),
                ("active", "is.true".into()),
                ("transfermarkt_id", "not.is.null".into()),
                ("order", "id.asc".into()),
                ("limit", PAGE_SIZE.to_string()),
                ("offset", offset.to_string()),
            ]),
        ).await?;
        let count = page.len();
        output.extend(page);
        if count < PAGE_SIZE {
            return Ok(output);
        }
        offset += PAGE_SIZE;
        if offset > 100_000 {
            return Err("market-value card pagination exceeded its safety bound".into());
        }
    }
}

fn select_candidates(
    mut cards: Vec<MarketValueCard>,
    limit: usize,
    now: chrono::DateTime<chrono::Utc>,
) -> Vec<MarketValueCard> {
    let mut priority: Vec<_> = cards.iter()
        .filter(|card| {
            card.market_value_eur.unwrap_or(0) >= PRIORITY_MARKET_VALUE_EUR
                && !checked_recently(card, now)
        })
        .cloned()
        .collect();
    priority.sort_by(|left, right| {
        right.market_value_eur.unwrap_or(0)
            .cmp(&left.market_value_eur.unwrap_or(0))
            .then_with(|| left.market_value_at.cmp(&right.market_value_at))
            .then_with(|| left.id.cmp(&right.id))
    });
    priority.truncate(PRIORITY_LIMIT);

    let priority_ids: BTreeSet<String> = priority.iter().map(|card| card.id.clone()).collect();
    cards.retain(|card| !priority_ids.contains(&card.id));
    cards.sort_by_key(market_value_refresh_key);
    priority.extend(cards.into_iter().take(limit.saturating_sub(priority.len())));
    priority.truncate(limit);
    priority
}

async fn persist_batch(
    db: &SupabaseRest,
    rows: &[MarketValueWrite],
    started_at: &str,
) -> Result<(usize, usize), String> {
    if rows.is_empty() {
        return Ok((0, 0));
    }
    let payload: Vec<Value> = rows.iter().map(|row| json!({
        "card_id": row.card_id,
        "value_eur": row.value_eur,
        "valued_at": row.valued_at,
    })).collect();
    let response: Value = db.rpc(
        "apply_card_market_values",
        &json!({ "p_rows": payload }),
    ).await?;
    let result = response.as_array().and_then(|items| items.first())
        .ok_or_else(|| format!("apply_card_market_values returned an invalid shape: {response}"))?;
    let written = result.get("written").and_then(Value::as_u64).unwrap_or(0) as usize;
    let seen = result.get("seen").and_then(Value::as_u64).unwrap_or(0) as usize;
    if seen != rows.len() {
        return Err(format!(
            "market-value RPC matched {seen} of {} cards; refusing to count the batch as successful",
            rows.len()
        ));
    }

    let ids = rows.iter().map(|row| row.card_id.as_str()).collect::<Vec<_>>().join(",");
    let verified: Vec<Value> = db.select(
        "cards",
        &query(&[
            ("select", "id,market_value_checked_at".into()),
            ("id", format!("in.({ids})")),
            ("market_value_checked_at", format!("gte.{started_at}")),
            ("limit", rows.len().to_string()),
        ]),
    ).await?;
    if verified.len() != rows.len() {
        return Err(format!(
            "market-value read-after-write saw {} of {} checked cards",
            verified.len(), rows.len()
        ));
    }
    Ok((written, seen))
}

/// Refresh current active-player market values in the same bounded order as
/// the legacy worker: high-value cohort first, then oldest checked catalogue.
/// A real source date is required to change a stored price. A valid no-value
/// response advances only market_value_checked_at; a transport/malformed
/// response never advances the checkpoint.
pub(crate) async fn refresh_market_values(
    db: &SupabaseRest,
    transfermarkt: &TransfermarktClient,
    limit: i32,
) -> Result<Value, String> {
    if !(1..=1200).contains(&limit) {
        return Err("market-value refresh limit must be between 1 and 1200".into());
    }
    let now = chrono::Utc::now();
    let mut cards = read_all_cards(db).await?;
    let invalid_ids = cards.iter().filter(|card| {
        let value = card.transfermarkt_id.trim();
        value.is_empty()
            || value == "0"
            || value.len() > 20
            || !value.chars().all(|ch| ch.is_ascii_digit())
    }).count();
    cards.retain(|card| {
        let value = card.transfermarkt_id.trim();
        !value.is_empty()
            && value != "0"
            && value.len() <= 20
            && value.chars().all(|ch| ch.is_ascii_digit())
    });
    let candidates = select_candidates(cards, limit as usize, now);
    let started_at = chrono::Utc::now().to_rfc3339();

    let mut summary = BTreeMap::<String, usize>::new();
    let mut pending = Vec::new();
    let mut invalid_profiles = 0usize;
    let mut written = 0usize;
    let mut checked = 0usize;
    let invalid_threshold = 5usize.max(candidates.len() / 10);

    for card in &candidates {
        match transfermarkt.market_value(&card.transfermarkt_id).await {
            Ok(value) => {
                let row = MarketValueWrite {
                    card_id: card.id.clone(),
                    value_eur: value.as_ref().map(|value| value.value_eur),
                    valued_at: value.as_ref().map(|value| value.valued_at.clone()),
                };
                if value.is_some() {
                    *summary.entry("with_source_value".into()).or_default() += 1;
                } else {
                    *summary.entry("valid_no_value".into()).or_default() += 1;
                }
                pending.push(row);
            }
            Err(error) => {
                invalid_profiles += 1;
                *summary.entry("transient_or_invalid".into()).or_default() += 1;
                tracing::warn!(
                    card_id = %card.id,
                    transfermarkt_id = %card.transfermarkt_id,
                    error = %error,
                    "Transfermarkt market-value request was not a valid source response"
                );
                if invalid_profiles >= invalid_threshold {
                    if !pending.is_empty() {
                        let (batch_written, batch_seen) = persist_batch(db, &pending, &started_at).await?;
                        written += batch_written;
                        checked += batch_seen;
                        pending.clear();
                    }
                    return Err(format!(
                        "Transfermarkt market-value responses unusable for {invalid_profiles}/{} candidates; valid earlier rows were flushed, failures remain eligible",
                        candidates.len()
                    ));
                }
            }
        }

        if pending.len() >= RPC_BATCH {
            let (batch_written, batch_seen) = persist_batch(db, &pending, &started_at).await?;
            written += batch_written;
            checked += batch_seen;
            pending.clear();
        }
    }

    if !pending.is_empty() {
        let (batch_written, batch_seen) = persist_batch(db, &pending, &started_at).await?;
        written += batch_written;
        checked += batch_seen;
    }

    Ok(json!({
        "cards_with_invalid_transfermarkt_ids_skipped": invalid_ids,
        "candidates": candidates.len(),
        "checked": checked,
        "price_rows_changed": written,
        "invalid_source_responses": invalid_profiles,
        "outcomes": summary,
        "source": "Transfermarkt TMAPI market-value-history",
        "source_date_required": true,
        "checked_at_cutoff": started_at,
    }))
}


#[cfg(test)]
mod tests {
    use super::*;

    fn card(
        id: &str,
        value: Option<i64>,
        valued_at: Option<&str>,
        checked_at: Option<&str>,
    ) -> MarketValueCard {
        MarketValueCard {
            id: id.into(),
            name: format!("Player {id}"),
            transfermarkt_id: format!("{id}"),
            market_value_eur: value,
            market_value_at: valued_at.map(str::to_owned),
            market_value_checked_at: checked_at.map(str::to_owned),
        }
    }

    #[test]
    fn market_value_refresh_keeps_the_high_value_daily_cohort_first() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-06T12:00:00Z")
            .unwrap().with_timezone(&chrono::Utc);
        let cards = vec![
            card("1", Some(30_000_000), Some("2026-12-01"), Some("2026-12-06T00:00:00Z")),
            card("2", Some(80_000_000), Some("2026-11-01"), Some("2026-12-05T00:00:00Z")),
            card("3", Some(1_000_000), Some("2026-10-01"), None),
            card("4", None, None, Some("2026-12-05T00:00:00Z")),
        ];
        let selected = select_candidates(cards, 3, now);
        let ids: Vec<_> = selected.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(ids, vec!["2", "3", "4"]);
    }

    #[test]
    fn market_value_refresh_key_rotates_oldest_and_unchecked_values() {
        let mut cards = vec![
            card("new", Some(2_000_000), Some("2026-11-01"), Some("2026-12-05T00:00:00Z")),
            card("old", Some(3_000_000), Some("2026-10-01"), Some("2026-12-01T00:00:00Z")),
            card("unchecked", None, None, None),
        ];
        cards.sort_by_key(market_value_refresh_key);
        let ids: Vec<_> = cards.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(ids, vec!["unchecked", "old", "new"]);
    }

    #[test]
    fn twenty_hour_priority_cooldown_does_not_starve_the_catalogue() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-06T12:00:00Z")
            .unwrap().with_timezone(&chrono::Utc);
        let recent = card("recent", Some(100_000_000), Some("2026-12-01"), Some("2026-12-06T01:00:00Z"));
        let stale = card("stale", Some(30_000_000), Some("2026-12-01"), Some("2026-12-05T01:00:00Z"));
        assert!(checked_recently(&recent, now));
        assert!(!checked_recently(&stale, now));
    }
}
