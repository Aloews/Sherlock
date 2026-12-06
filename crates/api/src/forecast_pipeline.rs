use crate::supabase::SupabaseRest;
use sherlock_football_data::forecast::{
    CalibrationSample, ForecastInput, ForecastModel, Outcome,
};
use serde::Deserialize;
use serde_json::{json, Value};

const PAGE_SIZE: usize = 1000;
const ACTIVE_MODELS: [&str; 2] = ["llm", "own"];
const LINEAR_FEATURES: [&str; 15] = [
    "h_gf", "h_ga", "a_gf", "a_ga", "h_wr", "a_wr", "h_dr", "a_dr",
    "h_home_gf", "h_home_ga", "h_home_wr", "a_away_gf", "a_away_ga",
    "a_away_wr", "expected_diff",
];

#[derive(Clone, Debug, Deserialize)]
struct UpcomingFixture {
    fixture_id: String,
    home_team: String,
    away_team: String,
    #[serde(flatten)]
    features: ForecastInput,
}

#[derive(Clone, Debug, Deserialize)]
struct ForecastPickRow {
    model: String,
    confidence: f64,
    correct: Option<bool>,
    commence_at: String,
}

#[derive(Clone, Debug, Deserialize)]
struct StoredModelRow {
    params: Value,
}

fn query(items: &[(&str, String)]) -> Vec<(String, String)> {
    items.iter().map(|(key, value)| ((*key).to_owned(), value.clone())).collect()
}

async fn read_all<T: serde::de::DeserializeOwned>(
    db: &SupabaseRest,
    table: &str,
    base_query: &[(&str, String)],
) -> Result<Vec<T>, String> {
    let mut output = Vec::new();
    let mut offset = 0usize;
    loop {
        let mut page_query = base_query.to_vec();
        page_query.push(("limit", PAGE_SIZE.to_string()));
        page_query.push(("offset", offset.to_string()));
        let page: Vec<T> = db.select(table, &query(&page_query)).await?;
        let count = page.len();
        output.extend(page);
        if count < PAGE_SIZE {
            return Ok(output);
        }
        offset += PAGE_SIZE;
        if offset > 200_000 {
            return Err(format!("{table} pagination exceeded the safety bound"));
        }
    }
}

fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339()
}

fn outcome_code(value: Outcome) -> Result<String, String> {
    serde_json::to_value(value).map_err(|error| error.to_string())?
        .as_str().map(str::to_owned)
        .ok_or_else(|| "forecast outcome did not serialize to a string".into())
}

async fn train_and_store(db: &SupabaseRest) -> Result<(ForecastModel, Value), String> {
    let rows: Vec<ForecastInput> = read_all(
        db,
        "duel_features",
        &[("select", "*".into()), ("order", "match_date.asc,home_key.asc,away_key.asc".into())],
    ).await?;
    let fit = ForecastModel::fit(&rows)?;
    let fitted_at = now_iso();
    let params = json!({
        "engine": "sherlock-rust-forecast-v1",
        "llm": {
            "lambda": fit.model.lambda,
            "W": fit.model.weights,
            "features": LINEAR_FEATURES,
        },
        "own": fit.model.own,
        "fitted_at": fitted_at,
        "trained_on": fit.model.trained_on,
        "trained_through": fit.model.trained_through,
        "rust_model": fit.model,
        "evaluation": fit.report,
    });
    let body = json!({
        "id": "current",
        "params": params,
        "fitted_at": fitted_at,
    });
    db.upsert(
        "forecast_model",
        &query(&[("on_conflict", "id".into())]),
        &body,
    ).await?;

    let persisted: Vec<StoredModelRow> = db.select(
        "forecast_model",
        &query(&[
            ("select", "params".into()),
            ("id", "eq.current".into()),
            ("limit", "1".into()),
        ]),
    ).await?;
    let stored = persisted.into_iter().next()
        .ok_or_else(|| "forecast model write was not visible after upsert".to_owned())?;
    let model_value = stored.params.get("rust_model").cloned()
        .ok_or_else(|| "persisted forecast model has no rust_model payload".to_owned())?;
    let model: ForecastModel = serde_json::from_value(model_value)
        .map_err(|error| format!("persisted forecast model could not be reloaded: {error}"))?;
    Ok((model, json!({
        "trained_on": fit.report.train_matches,
        "validation_matches": fit.report.validation_matches,
        "test_matches": fit.report.test_matches,
        "chosen_lambda": fit.report.chosen_lambda,
        "validation_accuracy": fit.report.validation_accuracy,
        "llm_test_accuracy": fit.report.llm_test.accuracy,
        "own_test_accuracy": fit.report.own_test.accuracy,
        "baseline_test_accuracy": fit.report.baseline_test.accuracy,
        "trained_through": fit.model.trained_through,
        "fitted_at": fitted_at,
    })))
}

async fn load_stored_model(db: &SupabaseRest) -> Result<ForecastModel, String> {
    let rows: Vec<StoredModelRow> = db.select(
        "forecast_model",
        &query(&[
            ("select", "params".into()),
            ("id", "eq.current".into()),
            ("limit", "1".into()),
        ]),
    ).await?;
    let params = rows.into_iter().next()
        .ok_or_else(|| "no persisted forecast model; run a training cycle first".to_owned())?
        .params;
    if let Some(model) = params.get("rust_model") {
        return serde_json::from_value(model.clone())
            .map_err(|error| format!("stored Rust forecast model is invalid: {error}"));
    }

    // Backward-compatible loader for the existing Python model row.
    let weights = params.pointer("/llm/W").cloned()
        .ok_or_else(|| "legacy forecast model has no llm.W coefficients".to_owned())?;
    let own = params.get("own").cloned()
        .ok_or_else(|| "legacy forecast model has no own-model parameters".to_owned())?;
    let model = json!({
        "weights": weights,
        "lambda": params.pointer("/llm/lambda").and_then(Value::as_f64).unwrap_or(1.0),
        "own": own,
        "trained_on": params.get("trained_on").and_then(Value::as_u64).unwrap_or(0),
        "trained_through": params.get("fitted_at").and_then(Value::as_str).unwrap_or("").to_owned(),
    });
    serde_json::from_value(model)
        .map_err(|error| format!("legacy forecast model cannot be loaded by Rust: {error}"))
}

async fn grade_picks(db: &SupabaseRest) -> Result<Value, String> {
    db.rpc("grade_forecast_picks", &json!({})).await
}

async fn calibrate_models(db: &SupabaseRest) -> Result<Value, String> {
    let rows: Vec<ForecastPickRow> = read_all(
        db,
        "forecast_pick",
        &[
            ("select", "fixture_id,model,confidence,correct,commence_at".into()),
            ("correct", "not.is.null".into()),
            ("confidence", "not.is.null".into()),
            ("order", "commence_at.asc,fixture_id.asc".into()),
        ],
    ).await?;
    let mut output = Vec::new();
    let mut skipped = Vec::new();
    for model_name in ACTIVE_MODELS {
        let mut samples: Vec<_> = rows.iter()
            .filter(|row| row.model == model_name && row.correct.is_some())
            .map(|row| (row.commence_at.as_str(), row.confidence, row.correct.unwrap_or(false)))
            .collect();
        samples.sort_by(|left, right| left.0.cmp(right.0));
        let input: Vec<CalibrationSample> = samples.iter().map(|(_, confidence, correct)| {
            CalibrationSample { confidence: *confidence, correct: *correct }
        }).collect();
        match sherlock_football_data::forecast::fit_platt(&input) {
            Ok(calibration) => {
                let body = json!({
                    "model": model_name,
                    "a": calibration.a,
                    "b": calibration.b,
                    "trained_on": calibration.trained_on,
                    "tested_on": calibration.tested_on,
                    "brier_raw": calibration.brier_raw,
                    "brier_cal": calibration.brier_cal,
                    "brier_const": calibration.brier_const,
                    "fitted_at": now_iso(),
                });
                output.push(body);
            }
            Err(error) => skipped.push(json!({ "model": model_name, "reason": error })),
        }
    }
    if !output.is_empty() {
        db.upsert(
            "forecast_calibration",
            &query(&[("on_conflict", "model".into())]),
            &Value::Array(output.clone()),
        ).await?;
        // Read after write; successful HTTP alone is not evidence that RLS allowed
        // the calibration row to be persisted.
        for item in &output {
            let model_name = item.get("model").and_then(Value::as_str).unwrap_or("");
            let verified: Vec<Value> = db.select(
                "forecast_calibration",
                &query(&[
                    ("select", "model,a,b,brier_cal,brier_const".into()),
                    ("model", format!("eq.{model_name}")),
                    ("limit", "1".into()),
                ]),
            ).await?;
            if verified.is_empty() {
                return Err(format!("calibration row for {model_name} was not visible after upsert"));
            }
        }
    }
    Ok(json!({
        "saved": output.len(),
        "skipped": skipped,
        "calibrations": output,
    }))
}

async fn create_upcoming_picks(
    db: &SupabaseRest,
    model: &ForecastModel,
    limit: i32,
) -> Result<usize, String> {
    let fixtures: Vec<UpcomingFixture> = db.select(
        "forecast_inputs",
        &query(&[
            ("select", "*".into()),
            ("commence_at", format!("gt.{}", now_iso())),
            ("order", "commence_at.asc".into()),
            ("limit", limit.to_string()),
        ]),
    ).await?;
    if fixtures.is_empty() {
        return Ok(0);
    }

    let fixture_ids: Vec<String> = fixtures.iter().map(|fixture| fixture.fixture_id.clone()).collect();
    if fixture_ids.iter().any(|id| id.chars().any(|ch| !(ch.is_ascii_alphanumeric() || ch == '-' || ch == '_'))) {
        return Err("forecast_inputs returned a fixture id containing unsupported filter characters".into());
    }
    let existing: Vec<Value> = db.select(
        "forecast_pick",
        &query(&[
            ("select", "fixture_id,model".into()),
            ("fixture_id", format!("in.({})", fixture_ids.join(","))),
            ("model", "in.(llm,own)".into()),
        ]),
    ).await?;
    let existing_keys: std::collections::BTreeSet<(String, String)> = existing.iter()
        .filter_map(|row| Some((
            row.get("fixture_id")?.as_str()?.to_owned(),
            row.get("model")?.as_str()?.to_owned(),
        )))
        .collect();

    let mut inserts = Vec::new();
    for fixture in fixtures {
        let prediction = model.predict(&fixture.features)?;
        for (model_name, pick, confidence, expected_total) in [
            (
                "llm",
                outcome_code(prediction.llm_pick)?,
                prediction.llm_raw_confidence,
                prediction.llm_expected_total_goals,
            ),
            (
                "own",
                outcome_code(prediction.own_pick)?,
                prediction.own_raw_confidence,
                prediction.own_expected_total_goals,
            ),
        ] {
            if existing_keys.contains(&(fixture.fixture_id.clone(), model_name.to_owned())) {
                continue;
            }
            inserts.push(json!({
                "fixture_id": fixture.fixture_id,
                "model": model_name,
                "pick": pick,
                "confidence": confidence,
                "exp_total": expected_total,
                "commence_at": fixture.features.match_date,
                "home_team": fixture.home_team,
                "away_team": fixture.away_team,
                "backfilled": false,
            }));
        }
    }
    if inserts.is_empty() {
        return Ok(0);
    }
    let written = inserts.len();
    let requested_keys: std::collections::BTreeSet<(String, String)> = inserts.iter()
        .filter_map(|row| Some((
            row.get("fixture_id")?.as_str()?.to_owned(),
            row.get("model")?.as_str()?.to_owned(),
        )))
        .collect();
    db.upsert(
        "forecast_pick",
        &query(&[("on_conflict", "fixture_id,model".into())]),
        &Value::Array(inserts),
    ).await?;

    // Check that every created forecast exists and that reruns are idempotent.
    let verified: Vec<Value> = db.select(
        "forecast_pick",
        &query(&[
            ("select", "fixture_id,model".into()),
            ("fixture_id", format!("in.({})", fixture_ids.join(","))),
            ("model", "in.(llm,own)".into()),
        ]),
    ).await?;
    let found: std::collections::BTreeSet<(String, String)> = verified.iter()
        .filter_map(|row| Some((
            row.get("fixture_id")?.as_str()?.to_owned(),
            row.get("model")?.as_str()?.to_owned(),
        )))
        .collect();
    let missing: Vec<_> = requested_keys.difference(&found).cloned().collect();
    if !missing.is_empty() {
        return Err(format!("forecast picks failed read-after-write verification: {} missing", missing.len()));
    }
    Ok(written)
}

/// Run the production-compatible cycle: optional model fit, grade, calibrate,
/// and append forecasts for upcoming fixtures. No odds are exposed or created.
pub(crate) async fn run_forecast_cycle(
    db: &SupabaseRest,
    limit: i32,
    train: bool,
) -> Result<Value, String> {
    if !(1..=100).contains(&limit) {
        return Err("forecast pick limit must be between 1 and 100".into());
    }
    let (model, training) = if train {
        let (model, report) = train_and_store(db).await?;
        (model, Some(report))
    } else {
        (load_stored_model(db).await?, None)
    };
    let grading = grade_picks(db).await?;
    let calibration = calibrate_models(db).await?;
    let picks_created = create_upcoming_picks(db, &model, limit).await?;
    Ok(json!({
        "training": training,
        "grading": grading,
        "calibration": calibration,
        "picks_created": picks_created,
        "model_trained_on": model.trained_on,
        "model_trained_through": model.trained_through,
    }))
}
