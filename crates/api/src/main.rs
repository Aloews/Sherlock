mod smart_deck_builder;
mod amateur_logo;
mod forecast_pipeline;
mod football_ingestion;
mod espn_ingestion;
mod digest_summary;
mod digest_collector;
mod smart_deck_editorial;
mod odds_ingestion;
mod market_value;
mod profile_backfill;
mod supabase;

use axum::{
    body::Body,
    extract::{Path, Query, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::Response,
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sherlock_football_data::{
    forecast::{ForecastFit, ForecastInput, ForecastModel},
    providers::{
        soccerwiki::{PlayerDetail, SoccerWikiClient, SquadPlayer},
        transfermarkt::{MarketValue, SeasonStat, TransfermarktClient},
        wikidata::{WikidataClient, WikidataEntity},
    },
};
use std::{env, net::SocketAddr, sync::Arc, time::Duration};
use supabase::SupabaseRest;
use tokio::net::TcpListener;
use tower_http::trace::TraceLayer;

#[derive(Clone)]
struct ApiState {
    internal_token: Option<Arc<str>>,
    juice_api_key: Option<Arc<str>>,
    http: reqwest::Client,
    soccerwiki: SoccerWikiClient,
    transfermarkt: TransfermarktClient,
    wikidata: WikidataClient,
    supabase: Option<SupabaseRest>,
    football_ingestion: Option<football_ingestion::FootballIngestion>,
    espn_ingestion: Option<espn_ingestion::EspnIngestion>,
    odds_ingestion: Option<odds_ingestion::OddsIngestion>,
    digest_collector: Option<digest_collector::DigestCollector>,
}

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
    service: &'static str,
}

async fn health() -> Json<HealthResponse> {
    Json(HealthResponse { status: "ok", service: "sherlock-api" })
}

async fn source_status(State(state): State<ApiState>) -> Json<Value> {
    Json(json!({
        "soccerwiki": { "configured": true, "base_url": "https://en.soccerwiki.org" },
        "transfermarkt": { "configured": true, "api_base_url": "https://tmapi.transfermarkt.technology" },
        "wikidata": { "configured": true, "api_base_url": "https://www.wikidata.org/w/api.php" },
        "juice": { "configured": state.juice_api_key.is_some(), "base_url": "https://api.tryjuice.ai/v1" },
        "the_odds_api": { "configured": state.football_ingestion.is_some() },
        "espn": { "configured": state.espn_ingestion.is_some(), "base_url": "https://site.api.espn.com/apis/site/v2/sports/soccer" },
        "the_odds_api_quotes": { "configured": state.odds_ingestion.is_some() },
        "football_digest": { "configured": state.digest_collector.is_some() },
        "supabase": {
            "configured": state.supabase.is_some()
        }
    }))
}

fn constant_time_equal(left: &str, right: &str) -> bool {
    if left.len() != right.len() { return false; }
    left.as_bytes().iter().zip(right.as_bytes())
        .fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
}

fn require_internal(headers: &HeaderMap, state: &ApiState) -> Result<(), (StatusCode, String)> {
    let Some(expected) = state.internal_token.as_deref() else {
        return Err((StatusCode::SERVICE_UNAVAILABLE, "internal API is disabled until SHERLOCK_INTERNAL_TOKEN is configured".into()));
    };
    let supplied = headers.get("x-sherlock-internal-token").and_then(|v| v.to_str().ok()).unwrap_or("");
    if constant_time_equal(expected, supplied) {
        Ok(())
    } else {
        Err((StatusCode::UNAUTHORIZED, "invalid internal token".into()))
    }
}

async fn soccerwiki_countries(
    State(state): State<ApiState>, headers: HeaderMap,
) -> Result<Json<Vec<sherlock_football_data::Country>>, (StatusCode, String)> {
    require_internal(&headers, &state)?;
    state.soccerwiki.countries().await.map(Json).map_err(|e| (StatusCode::BAD_GATEWAY, e))
}

async fn soccerwiki_clubs(
    State(state): State<ApiState>, headers: HeaderMap, Path(code): Path<String>,
) -> Result<Json<Vec<sherlock_football_data::Club>>, (StatusCode, String)> {
    require_internal(&headers, &state)?;
    state.soccerwiki.clubs(&code).await.map(Json).map_err(|e| (StatusCode::BAD_GATEWAY, e))
}

async fn soccerwiki_squad(
    State(state): State<ApiState>, headers: HeaderMap, Path(club_id): Path<u64>,
) -> Result<Json<Vec<SquadPlayer>>, (StatusCode, String)> {
    require_internal(&headers, &state)?;
    state.soccerwiki.squad(club_id).await.map(Json).map_err(|e| (StatusCode::BAD_GATEWAY, e))
}

async fn soccerwiki_player(
    State(state): State<ApiState>, headers: HeaderMap, Path(pid): Path<u64>,
) -> Result<Json<PlayerDetail>, (StatusCode, String)> {
    require_internal(&headers, &state)?;
    match state.soccerwiki.player_detail(pid).await.map_err(|e| (StatusCode::BAD_GATEWAY, e))? {
        Some(detail) => Ok(Json(detail)),
        None => Err((StatusCode::NOT_FOUND, "SoccerWiki player was not found".into())),
    }
}

async fn transfermarkt_market_value(
    State(state): State<ApiState>, headers: HeaderMap, Path(tm_id): Path<String>,
) -> Result<Json<Option<MarketValue>>, (StatusCode, String)> {
    require_internal(&headers, &state)?;
    state.transfermarkt.market_value(&tm_id).await.map(Json).map_err(|e| (StatusCode::BAD_GATEWAY, e))
}

async fn transfermarkt_season_stats(
    State(state): State<ApiState>, headers: HeaderMap, Path(tm_id): Path<String>,
) -> Result<Json<Vec<SeasonStat>>, (StatusCode, String)> {
    require_internal(&headers, &state)?;
    state.transfermarkt.season_stats(&tm_id).await.map(Json).map_err(|e| (StatusCode::BAD_GATEWAY, e))
}

async fn transfermarkt_portrait(
    State(state): State<ApiState>, headers: HeaderMap, Path(tm_id): Path<String>,
) -> Result<Json<Value>, (StatusCode, String)> {
    require_internal(&headers, &state)?;
    let value = state.transfermarkt.portrait(&tm_id).await.map_err(|e| (StatusCode::BAD_GATEWAY, e))?;
    Ok(Json(json!({ "photo_url": value })))
}

async fn wikidata_entity(
    State(state): State<ApiState>, headers: HeaderMap, Path(qid): Path<String>,
) -> Result<Json<WikidataEntity>, (StatusCode, String)> {
    require_internal(&headers, &state)?;
    match state.wikidata.entity(&qid).await.map_err(|e| (StatusCode::BAD_GATEWAY, e))? {
        Some(entity) => Ok(Json(entity)),
        None => Err((StatusCode::NOT_FOUND, "Wikidata entity was not found".into())),
    }
}

#[derive(Deserialize)]
struct WikidataSearch {
    name: String,
    #[serde(default = "default_search_limit")]
    limit: u8,
}

fn default_search_limit() -> u8 { 5 }

async fn wikidata_search(
    State(state): State<ApiState>, headers: HeaderMap, Query(query): Query<WikidataSearch>,
) -> Result<Json<Option<WikidataEntity>>, (StatusCode, String)> {
    require_internal(&headers, &state)?;
    state.wikidata.search_footballer(&query.name, query.limit).await
        .map(Json).map_err(|e| (StatusCode::BAD_GATEWAY, e))
}

async fn forecast_train_evaluate(
    State(state): State<ApiState>, headers: HeaderMap, Json(rows): Json<Vec<ForecastInput>>,
) -> Result<Json<ForecastFit>, (StatusCode, String)> {
    require_internal(&headers, &state)?;
    ForecastModel::fit(&rows).map(Json).map_err(|e| (StatusCode::UNPROCESSABLE_ENTITY, e))
}

#[derive(Deserialize)]
struct FixtureIngestionRequest {
    action: Option<String>,
    #[serde(default)]
    include_recent: bool,
}

async fn football_fixture_ingestion(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Json(request): Json<FixtureIngestionRequest>,
) -> Result<Json<Value>, (StatusCode, String)> {
    require_internal(&headers, &state)?;
    let ingestion = state.football_ingestion.as_ref()
        .ok_or_else(|| (StatusCode::SERVICE_UNAVAILABLE, "ODDS_API_KEY or Supabase is not configured on the Rust API".into()))?;
    let result = match request.action.as_deref() {
        Some("scores") => ingestion.refresh_scores(request.include_recent).await,
        Some("events") | None => ingestion.refresh_fixtures().await,
        Some(other) => return Err((StatusCode::BAD_REQUEST, format!("unsupported fixture action: {other}"))),
    };
    result.map(Json).map_err(|error| (StatusCode::BAD_GATEWAY, error))
}

#[derive(Deserialize)]
struct NationalIngestionRequest {
    #[serde(default)]
    mode: Option<String>,
}

async fn espn_club_scores(
    State(state): State<ApiState>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, String)> {
    require_internal(&headers, &state)?;
    let ingestion = state.espn_ingestion.as_ref()
        .ok_or_else(|| (StatusCode::SERVICE_UNAVAILABLE, "Supabase is not configured on the Rust API".into()))?;
    ingestion.refresh_club_scores().await
        .map(Json).map_err(|error| (StatusCode::BAD_GATEWAY, error))
}

async fn espn_national_fixtures(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Json(request): Json<NationalIngestionRequest>,
) -> Result<Json<Value>, (StatusCode, String)> {
    require_internal(&headers, &state)?;
    let ingestion = state.espn_ingestion.as_ref()
        .ok_or_else(|| (StatusCode::SERVICE_UNAVAILABLE, "Supabase is not configured on the Rust API".into()))?;
    let scores_only = match request.mode.as_deref() {
        Some("scores") => true,
        Some("calendar") | None => false,
        Some(other) => return Err((StatusCode::BAD_REQUEST, format!("unsupported ESPN national mode: {other}"))),
    };
    ingestion.refresh_national(scores_only).await
        .map(Json).map_err(|error| (StatusCode::BAD_GATEWAY, error))
}

async fn odds_refresh(
    State(state): State<ApiState>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, String)> {
    require_internal(&headers, &state)?;
    let ingestion = state.odds_ingestion.as_ref()
        .ok_or_else(|| (StatusCode::SERVICE_UNAVAILABLE, "Supabase or ODDS_API_KEY is not configured on the Rust API".into()))?;
    ingestion.collect_odds().await
        .map(Json).map_err(|error| (StatusCode::BAD_GATEWAY, error))
}

async fn digest_summary(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Json(request): Json<digest_summary::DigestSummaryRequest>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, String)> {
    require_internal(&headers, &state)?;
    let db = state.supabase.as_ref()
        .ok_or_else(|| (StatusCode::SERVICE_UNAVAILABLE, "Supabase is not configured on the Rust API".into()))?;
    let (status, body) = digest_summary::request_digest_summary(db, request)
        .await.map_err(|error| (StatusCode::BAD_GATEWAY, error))?;
    let status = StatusCode::from_u16(status)
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    Ok((status, Json(body)))
}

async fn digest_collect(
    State(state): State<ApiState>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, String)> {
    require_internal(&headers, &state)?;
    let collector = state.digest_collector.as_ref()
        .ok_or_else(|| (StatusCode::SERVICE_UNAVAILABLE, "Supabase is not configured on the Rust API".into()))?;
    collector.collect().await.map(Json)
        .map_err(|error| (StatusCode::BAD_GATEWAY, error))
}

async fn smart_deck_editorial(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Json(request): Json<smart_deck_editorial::EditorialRequest>,
) -> Result<Json<Value>, (StatusCode, String)> {
    require_internal(&headers, &state)?;
    let db = state.supabase.as_ref()
        .ok_or_else(|| (StatusCode::SERVICE_UNAVAILABLE, "Supabase is not configured on the Rust API".into()))?;
    smart_deck_editorial::request_editorial(db, request).await.map(Json)
        .map_err(|error| (StatusCode::BAD_GATEWAY, error))
}

async fn smart_deck_build(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Json(request): Json<smart_deck_builder::SmartDeckRequest>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, String)> {
    require_internal(&headers, &state)?;
    let db = state.supabase.as_ref()
        .ok_or_else(|| (StatusCode::SERVICE_UNAVAILABLE, "Supabase is not configured on the Rust API".into()))?;
    let (status, payload) = smart_deck_builder::build_smart_deck(db, request)
        .await.map_err(|error| (StatusCode::BAD_GATEWAY, error))?;
    let status = StatusCode::from_u16(status)
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    Ok((status, Json(payload)))
}

async fn amateur_logo_upload(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Json(request): Json<amateur_logo::AmateurLogoRequest>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, String)> {
    require_internal(&headers, &state)?;
    let db = state.supabase.as_ref()
        .ok_or_else(|| (StatusCode::SERVICE_UNAVAILABLE, "Supabase is not configured on the Rust API".into()))?;
    let (status, payload) = amateur_logo::upload_amateur_logo(db, request)
        .await.map_err(|error| (StatusCode::BAD_GATEWAY, error))?;
    let status = StatusCode::from_u16(status)
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    Ok((status, Json(payload)))
}

#[derive(Deserialize)]
struct BatchRequest {
    #[serde(default = "default_profile_batch")]
    limit: i32,
}
fn default_profile_batch() -> i32 { 10 }

async fn profile_backfill_process(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Json(request): Json<BatchRequest>,
) -> Result<Json<Value>, (StatusCode, String)> {
    require_internal(&headers, &state)?;
    let db = state.supabase.as_ref()
        .ok_or_else(|| (StatusCode::SERVICE_UNAVAILABLE, "Supabase is not configured on the Rust API".into()))?;
    profile_backfill::process_profile_backfill(
        db, &state.http, &state.transfermarkt, &state.wikidata, request.limit,
    ).await.map(Json).map_err(|error| (StatusCode::BAD_GATEWAY, error))
}

async fn soccerwiki_refresh_country(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Path(code): Path<String>,
    Json(request): Json<BatchRequest>,
) -> Result<Json<Value>, (StatusCode, String)> {
    require_internal(&headers, &state)?;
    let db = state.supabase.as_ref()
        .ok_or_else(|| (StatusCode::SERVICE_UNAVAILABLE, "Supabase is not configured on the Rust API".into()))?;
    profile_backfill::refresh_soccerwiki_country(
        db, &state.soccerwiki, &code, request.limit,
    ).await.map(Json).map_err(|error| (StatusCode::BAD_GATEWAY, error))
}

async fn soccerwiki_refresh_details(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Json(request): Json<BatchRequest>,
) -> Result<Json<Value>, (StatusCode, String)> {
    require_internal(&headers, &state)?;
    let db = state.supabase.as_ref()
        .ok_or_else(|| (StatusCode::SERVICE_UNAVAILABLE, "Supabase is not configured on the Rust API".into()))?;
    profile_backfill::refresh_soccerwiki_player_details(
        db, &state.soccerwiki, request.limit,
    ).await.map(Json).map_err(|error| (StatusCode::BAD_GATEWAY, error))
}

#[derive(Deserialize)]
struct ForecastCycleRequest {
    #[serde(default = "default_forecast_limit")]
    limit: i32,
    #[serde(default)]
    train: bool,
}
fn default_forecast_limit() -> i32 { 50 }

async fn forecast_cycle(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Json(request): Json<ForecastCycleRequest>,
) -> Result<Json<Value>, (StatusCode, String)> {
    require_internal(&headers, &state)?;
    let db = state.supabase.as_ref()
        .ok_or_else(|| (StatusCode::SERVICE_UNAVAILABLE, "Supabase is not configured on the Rust API".into()))?;
    forecast_pipeline::run_forecast_cycle(db, request.limit, request.train)
        .await.map(Json).map_err(|error| (StatusCode::UNPROCESSABLE_ENTITY, error))
}

async fn transfermarkt_market_value_refresh(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Json(request): Json<BatchRequest>,
) -> Result<Json<Value>, (StatusCode, String)> {
    require_internal(&headers, &state)?;
    let db = state.supabase.as_ref()
        .ok_or_else(|| (StatusCode::SERVICE_UNAVAILABLE, "Supabase is not configured on the Rust API".into()))?;
    market_value::refresh_market_values(db, &state.transfermarkt, request.limit)
        .await.map(Json).map_err(|error| (StatusCode::BAD_GATEWAY, error))
}

const SHERLOCK_DESIGN_BRIEF: &str = r#"
Art direction for Sherlock Scholes:
Create one coherent, premium editorial football product interface, not a collage and not a photo-led layout. Use a strict wide 16:9 desktop composition. The visual world is a warm, natural ivory/cream paper surface with very subtle visible paper grain. Keep the palette restrained to paper, dark ink, muted olive/forest green and one subdued terracotta accent. Use generous negative space, asymmetric editorial composition, fine imperfect pencil and ink linework, small acrylic paint marks and flat hand-painted shapes. The main football illustration should be original and handmade-looking, occupying roughly 20–35% of the hero area; never insert source photography, stock photography, photorealism, 3D, glossy gradients, neon colors, split-screen or collage. Typography should feel like an independent design publisher: refined serif display headlines paired with quiet, highly legible sans-serif labels. UI surfaces should be flat, tactile and quiet, with thin rules and restrained corners rather than glossy cards. The result should feel warm, intellectual, poetic, modern and premium.
"#;

#[derive(Deserialize)]
struct JuiceCreateRequest {
    prompt: String,
    #[serde(default = "default_design_count")]
    count: u8,
    idempotency_key: Option<String>,
    external_reference: Option<String>,
}

fn default_design_count() -> u8 { 1 }

async fn juice_create_generation(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Json(request): Json<JuiceCreateRequest>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, String)> {
    require_internal(&headers, &state)?;
    let key = state.juice_api_key.as_deref()
        .ok_or_else(|| (StatusCode::SERVICE_UNAVAILABLE, "JUICE_API_KEY is not configured on the API service".into()))?;
    let prompt = request.prompt.trim();
    if prompt.is_empty() || prompt.len() > 30_000 {
        return Err((StatusCode::BAD_REQUEST, "prompt must contain between 1 and 30000 bytes".into()));
    }
    let count = request.count.clamp(1, 4);
    let mut body = json!({
        "prompt": format!("{SHERLOCK_DESIGN_BRIEF}\n\nProduct request:\n{prompt}"),
        "count": count
    });
    if let Some(reference) = request.external_reference.filter(|v| !v.trim().is_empty()) {
        body["external_reference"] = Value::String(reference);
    }
    let mut builder = state.http.post("https://api.tryjuice.ai/v1/generations")
        .bearer_auth(key).json(&body);
    if let Some(idempotency) = request.idempotency_key.filter(|v| !v.trim().is_empty()) {
        if idempotency.len() > 255 {
            return Err((StatusCode::BAD_REQUEST, "idempotency_key must be at most 255 characters".into()));
        }
        builder = builder.header("Idempotency-Key", idempotency);
    }
    let response = builder.send().await.map_err(|e| (StatusCode::BAD_GATEWAY, format!("Juice API request failed: {e}")))?;
    let status = response.status();
    let payload = response.json::<Value>().await.map_err(|e| (StatusCode::BAD_GATEWAY, format!("Juice API returned invalid JSON: {e}")))?;
    if !status.is_success() {
        let mapped = if status == StatusCode::PAYMENT_REQUIRED { StatusCode::PAYMENT_REQUIRED }
            else if status == StatusCode::TOO_MANY_REQUESTS { StatusCode::TOO_MANY_REQUESTS }
            else if status.is_client_error() { StatusCode::BAD_REQUEST }
            else { StatusCode::BAD_GATEWAY };
        return Err((mapped, format!("Juice API rejected design generation: {}", payload.get("error").unwrap_or(&payload))));
    }
    Ok((StatusCode::ACCEPTED, Json(payload)))
}


async fn juice_get_generation_html(
    State(state): State<ApiState>, headers: HeaderMap, Path(id): Path<String>,
) -> Result<Response, (StatusCode, String)> {
    require_internal(&headers, &state)?;
    let key = state.juice_api_key.as_deref()
        .ok_or_else(|| (StatusCode::SERVICE_UNAVAILABLE, "JUICE_API_KEY is not configured on the API service".into()))?;
    if id.is_empty() || id.len() > 128 || !id.starts_with("gen_") {
        return Err((StatusCode::BAD_REQUEST, "invalid Juice generation id".into()));
    }
    let response = state.http.get(format!("https://api.tryjuice.ai/v1/generations/{id}/html"))
        .bearer_auth(key).send().await
        .map_err(|e| (StatusCode::BAD_GATEWAY, format!("Juice HTML request failed: {e}")))?;
    let status = response.status();
    let body = response.text().await
        .map_err(|e| (StatusCode::BAD_GATEWAY, format!("Juice HTML response read failed: {e}")))?;
    if !status.is_success() {
        let mapped = if status == StatusCode::NOT_FOUND { StatusCode::NOT_FOUND }
            else if status == StatusCode::CONFLICT { StatusCode::CONFLICT }
            else if status == StatusCode::TOO_MANY_REQUESTS { StatusCode::TOO_MANY_REQUESTS }
            else if status == StatusCode::PAYMENT_REQUIRED { StatusCode::PAYMENT_REQUIRED }
            else { StatusCode::BAD_GATEWAY };
        return Err((mapped, format!("Juice HTML retrieval failed with HTTP {status}: {}", body.chars().take(500).collect::<String>())));
    }
    let mut result = Response::new(Body::from(body));
    *result.status_mut() = StatusCode::OK;
    result.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    result.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    Ok(result)
}

async fn juice_get_generation(
    State(state): State<ApiState>, headers: HeaderMap, Path(id): Path<String>,
) -> Result<Json<Value>, (StatusCode, String)> {
    require_internal(&headers, &state)?;
    let key = state.juice_api_key.as_deref()
        .ok_or_else(|| (StatusCode::SERVICE_UNAVAILABLE, "JUICE_API_KEY is not configured on the API service".into()))?;
    if id.is_empty() || id.len() > 128 || !id.starts_with("gen_") {
        return Err((StatusCode::BAD_REQUEST, "invalid Juice generation id".into()));
    }
    let response = state.http.get(format!("https://api.tryjuice.ai/v1/generations/{id}"))
        .bearer_auth(key).send().await.map_err(|e| (StatusCode::BAD_GATEWAY, e.to_string()))?;
    let status = response.status();
    let payload = response.json::<Value>().await.map_err(|e| (StatusCode::BAD_GATEWAY, e.to_string()))?;
    if !status.is_success() {
        return Err((if status == StatusCode::NOT_FOUND { StatusCode::NOT_FOUND } else { StatusCode::BAD_GATEWAY }, payload.to_string()));
    }
    Ok(Json(payload))
}

fn build_state() -> Result<ApiState, Box<dyn std::error::Error>> {
    let contact = env::var("SHERLOCK_CONTACT").ok();
    let internal_token = env::var("SHERLOCK_INTERNAL_TOKEN").ok().filter(|v| !v.trim().is_empty()).map(Arc::<str>::from);
    let juice_api_key = env::var("JUICE_API_KEY").ok().filter(|v| !v.trim().is_empty()).map(Arc::<str>::from);
    let supabase_url = env::var("SUPABASE_URL").ok().filter(|v| !v.trim().is_empty());
    let supabase_key = [
        "SUPABASE_SECRET_KEY",
        "SUPABASE_SERVICE_KEY",
        "SUPABASE_SERVICE_ROLE_KEY",
        "SUPABASE_KEY",
    ].iter().find_map(|name| {
        env::var(name).ok().filter(|value| !value.trim().is_empty())
    });
    let supabase = match (supabase_url.as_deref(), supabase_key.as_deref()) {
        (Some(url), Some(key)) => Some(SupabaseRest::new(url, key).map_err(std::io::Error::other)?),
        _ => None,
    };
    let odds_api_key = env::var("ODDS_API_KEY").ok().filter(|value| !value.trim().is_empty());
    let football_ingestion = match (supabase.as_ref(), odds_api_key.as_deref()) {
        (Some(db), Some(key)) => Some(
            football_ingestion::FootballIngestion::new(db.clone(), key)
                .map_err(std::io::Error::other)?
        ),
        _ => None,
    };
    let espn_ingestion = match supabase.as_ref() {
        Some(db) => Some(espn_ingestion::EspnIngestion::new(db.clone()).map_err(std::io::Error::other)?),
        None => None,
    };
    let odds_ingestion = match (supabase.as_ref(), odds_api_key.as_deref()) {
        (Some(db), Some(key)) => Some(
            odds_ingestion::OddsIngestion::new(
                db.clone(),
                key,
                env::var("ODDS_REGION").ok().as_deref(),
                env::var("ODDS_MARKETS").ok().as_deref(),
            ).map_err(std::io::Error::other)?
        ),
        _ => None,
    };
    let youtube_key = env::var("YOUTUBE_API_KEY").ok();
    let vk_token = env::var("VK_SERVICE_TOKEN").ok();
    let digest_collector = match supabase.as_ref() {
        Some(db) => Some(digest_collector::DigestCollector::new(
            db.clone(),
            youtube_key.as_deref(),
            vk_token.as_deref(),
        ).map_err(std::io::Error::other)?),
        None => None,
    };
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(60))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            let host = attempt.url().host_str().unwrap_or_default().to_ascii_lowercase();
            let trusted = matches!(
                host.as_str(),
                "api.tryjuice.ai"
                    | "img.a.transfermarkt.technology"
                    | "tmssl.akamaized.net"
                    | "cdn.soccerwiki.org"
                    | "commons.wikimedia.org"
                    | "upload.wikimedia.org"
            );
            if trusted { attempt.follow() } else { attempt.stop() }
        }))
        .build()?;
    Ok(ApiState {
        internal_token,
        juice_api_key,
        supabase,
        football_ingestion,
        espn_ingestion,
        odds_ingestion,
        digest_collector,
        http,
        soccerwiki: SoccerWikiClient::new(contact.as_deref()).map_err(std::io::Error::other)?,
        transfermarkt: TransfermarktClient::new(contact.as_deref()).map_err(std::io::Error::other)?,
        wikidata: WikidataClient::new(contact.as_deref()).map_err(std::io::Error::other)?,
    })
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(env::var("RUST_LOG").unwrap_or_else(|_| "sherlock_api=info,tower_http=info".into()))
        .init();

    let state = build_state()?;
    let app = Router::new()
        .route("/healthz", get(health))
        .route("/api/v1/sources", get(source_status))
        .route("/api/v1/internal/providers/soccerwiki/countries", get(soccerwiki_countries))
        .route("/api/v1/internal/providers/soccerwiki/countries/{code}/clubs", get(soccerwiki_clubs))
        .route("/api/v1/internal/providers/soccerwiki/clubs/{club_id}/squad", get(soccerwiki_squad))
        .route("/api/v1/internal/providers/soccerwiki/players/{pid}", get(soccerwiki_player))
        .route("/api/v1/internal/providers/transfermarkt/players/{tm_id}/market-value", get(transfermarkt_market_value))
        .route("/api/v1/internal/providers/transfermarkt/players/{tm_id}/season-stats", get(transfermarkt_season_stats))
        .route("/api/v1/internal/providers/transfermarkt/players/{tm_id}/portrait", get(transfermarkt_portrait))
        .route("/api/v1/internal/providers/wikidata/entities/{qid}", get(wikidata_entity))
        .route("/api/v1/internal/providers/wikidata/search", get(wikidata_search))
        .route("/api/v1/internal/forecasts/train-evaluate", post(forecast_train_evaluate))
        .route("/api/v1/internal/collectors/fixtures", post(football_fixture_ingestion))
        .route("/api/v1/internal/collectors/espn/club-scores", post(espn_club_scores))
        .route("/api/v1/internal/collectors/espn/national-fixtures", post(espn_national_fixtures))
        .route("/api/v1/internal/collectors/odds", post(odds_refresh))
        .route("/api/v1/internal/digest/summary", post(digest_summary))
        .route("/api/v1/internal/digest/collect", post(digest_collect))
        .route("/api/v1/internal/smart-deck/editorial", post(smart_deck_editorial))
        .route("/api/v1/internal/smart-deck/build", post(smart_deck_build))
        .route("/api/v1/internal/amateur/logo", post(amateur_logo_upload))
        .route("/api/v1/internal/forecasts/cycle", post(forecast_cycle))
        .route("/api/v1/internal/collectors/transfermarkt/market-values", post(transfermarkt_market_value_refresh))
        .route("/api/v1/internal/profile-backfill/process", post(profile_backfill_process))
        .route("/api/v1/internal/collectors/soccerwiki/countries/{code}/squads", post(soccerwiki_refresh_country))
        .route("/api/v1/internal/collectors/soccerwiki/player-details", post(soccerwiki_refresh_details))
        .route("/api/v1/internal/design/generations", post(juice_create_generation))
        .route("/api/v1/internal/design/generations/{id}", get(juice_get_generation))
        .route("/api/v1/internal/design/generations/{id}/html", get(juice_get_generation_html))
        .with_state(state)
        .layer(TraceLayer::new_for_http());

    let address: SocketAddr = env::var("SHERLOCK_BIND")
        .unwrap_or_else(|_| "0.0.0.0:8080".into()).parse()?;
    let listener = TcpListener::bind(address).await?;
    tracing::info!(%address, "Sherlock API listening");
    axum::serve(listener, app).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn health_endpoint_returns_service_identity() {
        let response = health().await.0;
        assert_eq!(response.status, "ok");
        assert_eq!(response.service, "sherlock-api");
    }

    #[test]
    fn internal_token_comparison_rejects_mismatched_values() {
        assert!(constant_time_equal("same-token", "same-token"));
        assert!(!constant_time_equal("same-token", "same-t0ken"));
        assert!(!constant_time_equal("short", "longer"));
    }
}
