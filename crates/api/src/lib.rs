use axum::{
    Json, Router,
    body::Body,
    extract::{Extension, Path, State},
    http::{HeaderName, HeaderValue, Method, Request, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, postgres::PgPoolOptions};
use std::sync::Arc;
use tower_http::{
    cors::{AllowOrigin, CorsLayer},
    trace::TraceLayer,
};
use uuid::Uuid;

pub mod telegram_auth;
pub mod world_store;

#[derive(Clone)]
pub struct AppState {
    pool: PgPool,
    api_token: Arc<str>,
    actor_id: Arc<str>,
    telegram_bot_token: Option<Arc<str>>,
    allowed_origin: Option<HeaderValue>,
}

impl AppState {
    pub fn new(
        pool: PgPool,
        api_token: impl Into<Arc<str>>,
        actor_id: impl Into<Arc<str>>,
    ) -> Self {
        Self {
            pool,
            api_token: api_token.into(),
            actor_id: actor_id.into(),
            telegram_bot_token: None,
            allowed_origin: None,
        }
    }

    pub fn with_telegram_bot_token(mut self, token: impl Into<Arc<str>>) -> Self {
        self.telegram_bot_token = Some(token.into());
        self
    }

    pub fn with_allowed_origin(
        mut self,
        origin: &str,
    ) -> Result<Self, axum::http::header::InvalidHeaderValue> {
        self.allowed_origin = Some(HeaderValue::from_str(origin)?);
        Ok(self)
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }
}

#[derive(Clone, Debug)]
struct ActorId(String);

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
    service: &'static str,
}

#[derive(Serialize)]
struct ErrorBody {
    error: String,
}

#[derive(Debug)]
pub enum ApiError {
    Unauthorized,
    NotFound,
    BadRequest(String),
    Conflict(String),
    Internal(String),
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, message) = match self {
            Self::Unauthorized => (
                StatusCode::UNAUTHORIZED,
                "A valid Bearer token is required.".to_string(),
            ),
            Self::NotFound => (StatusCode::NOT_FOUND, "World not found.".to_string()),
            Self::BadRequest(message) => (StatusCode::BAD_REQUEST, message),
            Self::Conflict(message) => (StatusCode::CONFLICT, message),
            Self::Internal(message) => {
                tracing::error!(%message, "world API internal error");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "World API operation failed.".to_string(),
                )
            }
        };
        (status, Json(ErrorBody { error: message })).into_response()
    }
}

impl From<world_store::StoreError> for ApiError {
    fn from(error: world_store::StoreError) -> Self {
        match error {
            world_store::StoreError::NotFound => Self::NotFound,
            world_store::StoreError::Conflict(message) => Self::Conflict(message),
            world_store::StoreError::Invalid(message) => Self::BadRequest(message),
            world_store::StoreError::Domain(error) => Self::BadRequest(format!("{error:?}")),
            world_store::StoreError::Database(error) => Self::Internal(error.to_string()),
            world_store::StoreError::Serialization(error) => Self::Internal(error.to_string()),
        }
    }
}

fn constant_time_equal(left: &str, right: &str) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.as_bytes()
        .iter()
        .zip(right.as_bytes())
        .fold(0_u8, |difference, (a, b)| difference | (a ^ b))
        == 0
}

async fn authenticate(
    State(state): State<AppState>,
    mut request: Request<Body>,
    next: Next,
) -> Response {
    // Telegram identity takes precedence when initData is present. Invalid
    // initData never falls back to the operator Bearer identity.
    let telegram_init_data = request
        .headers()
        .get("x-tg-init-data")
        .and_then(|value| value.to_str().ok());
    let actor_id = if let Some(init_data) = telegram_init_data {
        let Some(bot_token) = state.telegram_bot_token.as_deref() else {
            return ApiError::Unauthorized.into_response();
        };
        match telegram_auth::verify_init_data(bot_token, init_data) {
            Ok(telegram_id) => format!("telegram:{telegram_id}"),
            Err(telegram_auth::TelegramAuthError::Invalid) => {
                return ApiError::Unauthorized.into_response();
            }
            Err(telegram_auth::TelegramAuthError::Unavailable) => {
                return ApiError::Internal("Telegram signature verifier unavailable".into())
                    .into_response();
            }
        }
    } else {
        let supplied = request
            .headers()
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "));
        if !supplied.is_some_and(|value| constant_time_equal(value, &state.api_token)) {
            return ApiError::Unauthorized.into_response();
        }
        state.actor_id.to_string()
    };
    request.extensions_mut().insert(ActorId(actor_id));
    next.run(request).await
}

async fn health() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok",
        service: "sherlock-api",
    })
}

async fn readiness(State(state): State<AppState>) -> Result<Json<HealthResponse>, ApiError> {
    sqlx::query("SELECT 1")
        .execute(&state.pool)
        .await
        .map_err(|error| ApiError::Internal(error.to_string()))?;
    Ok(Json(HealthResponse {
        status: "ready",
        service: "sherlock-api",
    }))
}

#[derive(Deserialize)]
struct CreateWorldBody {
    name: String,
    seed: u64,
    #[serde(default)]
    locations: Vec<sherlock_world_core::Location>,
    settlements: Vec<sherlock_world_core::Settlement>,
}

#[derive(Deserialize)]
struct EmptyBody {}

#[derive(Deserialize)]
struct TradeBody {
    seller_id: u64,
    buyer_id: u64,
    kind: sherlock_world_core::ResourceKind,
    quantity: u64,
    unit_price_minor: u64,
}

#[derive(Deserialize)]
struct ExtractBody {
    location_id: u64,
    settlement_id: u64,
    kind: sherlock_world_core::ResourceKind,
    quantity: u64,
}

fn idempotency_key(headers: &axum::http::HeaderMap) -> Result<&str, ApiError> {
    headers
        .get("idempotency-key")
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| {
            ApiError::BadRequest("Idempotency-Key header is required for every mutation.".into())
        })
}

async fn list_worlds(
    State(state): State<AppState>,
    Extension(actor): Extension<ActorId>,
) -> Result<Json<Vec<world_store::WorldSummary>>, ApiError> {
    world_store::list_worlds(&state.pool, &actor.0)
        .await
        .map(Json)
        .map_err(Into::into)
}

async fn create_world(
    State(state): State<AppState>,
    Extension(actor): Extension<ActorId>,
    headers: axum::http::HeaderMap,
    Json(body): Json<CreateWorldBody>,
) -> Result<(StatusCode, Json<world_store::WorldRecord>), ApiError> {
    let record = world_store::create_world(
        &state.pool,
        &actor.0,
        idempotency_key(&headers)?,
        world_store::CreateWorldRequest {
            name: body.name,
            seed: body.seed,
            locations: body.locations,
            settlements: body.settlements,
        },
    )
    .await?;
    Ok((StatusCode::CREATED, Json(record)))
}

async fn get_world(
    State(state): State<AppState>,
    Extension(actor): Extension<ActorId>,
    Path(id): Path<Uuid>,
) -> Result<Json<world_store::WorldRecord>, ApiError> {
    world_store::load_world(&state.pool, &actor.0, id)
        .await
        .map(Json)
        .map_err(Into::into)
}

async fn get_events(
    State(state): State<AppState>,
    Extension(actor): Extension<ActorId>,
    Path(id): Path<Uuid>,
    query: axum::extract::Query<EventQuery>,
) -> Result<Json<Vec<world_store::StoredWorldEvent>>, ApiError> {
    world_store::list_events(&state.pool, &actor.0, id, query.after_sequence)
        .await
        .map(Json)
        .map_err(Into::into)
}

#[derive(Deserialize)]
struct EventQuery {
    #[serde(default)]
    after_sequence: i64,
}

async fn advance_tick(
    State(state): State<AppState>,
    Extension(actor): Extension<ActorId>,
    Path(id): Path<Uuid>,
    headers: axum::http::HeaderMap,
    Json(_body): Json<EmptyBody>,
) -> Result<Json<world_store::WorldRecord>, ApiError> {
    world_store::execute_command(
        &state.pool,
        &actor.0,
        id,
        idempotency_key(&headers)?,
        world_store::WorldCommand::AdvanceTick,
    )
    .await
    .map(Json)
    .map_err(Into::into)
}

async fn execute_trade(
    State(state): State<AppState>,
    Extension(actor): Extension<ActorId>,
    Path(id): Path<Uuid>,
    headers: axum::http::HeaderMap,
    Json(body): Json<TradeBody>,
) -> Result<Json<world_store::WorldRecord>, ApiError> {
    world_store::execute_command(
        &state.pool,
        &actor.0,
        id,
        idempotency_key(&headers)?,
        world_store::WorldCommand::Trade {
            seller_id: body.seller_id,
            buyer_id: body.buyer_id,
            kind: body.kind,
            quantity: body.quantity,
            unit_price_minor: body.unit_price_minor,
        },
    )
    .await
    .map(Json)
    .map_err(Into::into)
}

async fn extract_resource(
    State(state): State<AppState>,
    Extension(actor): Extension<ActorId>,
    Path(id): Path<Uuid>,
    headers: axum::http::HeaderMap,
    Json(body): Json<ExtractBody>,
) -> Result<Json<world_store::WorldRecord>, ApiError> {
    world_store::execute_command(
        &state.pool,
        &actor.0,
        id,
        idempotency_key(&headers)?,
        world_store::WorldCommand::ExtractResource {
            location_id: body.location_id,
            settlement_id: body.settlement_id,
            kind: body.kind,
            quantity: body.quantity,
        },
    )
    .await
    .map(Json)
    .map_err(Into::into)
}

async fn verify_replay(
    State(state): State<AppState>,
    Extension(actor): Extension<ActorId>,
    Path(id): Path<Uuid>,
) -> Result<Json<world_store::ReplayReport>, ApiError> {
    world_store::verify_replay(&state.pool, &actor.0, id)
        .await
        .map(Json)
        .map_err(Into::into)
}

pub fn router(state: AppState) -> Router {
    let cors = {
        let mut layer = CorsLayer::new()
            .allow_methods([Method::GET, Method::POST, Method::OPTIONS])
            .allow_headers([
                header::AUTHORIZATION,
                header::CONTENT_TYPE,
                HeaderName::from_static("idempotency-key"),
                HeaderName::from_static("x-tg-init-data"),
            ]);
        if let Some(origin) = state.allowed_origin.clone() {
            layer = layer.allow_origin(AllowOrigin::exact(origin));
        }
        layer
    };

    let protected = Router::new()
        .route("/api/v1/worlds", get(list_worlds).post(create_world))
        .route("/api/v1/worlds/{id}", get(get_world))
        .route("/api/v1/worlds/{id}/events", get(get_events))
        .route(
            "/api/v1/worlds/{id}/tick",
            axum::routing::post(advance_tick),
        )
        .route(
            "/api/v1/worlds/{id}/trades",
            axum::routing::post(execute_trade),
        )
        .route(
            "/api/v1/worlds/{id}/extract",
            axum::routing::post(extract_resource),
        )
        .route("/api/v1/worlds/{id}/verify-replay", get(verify_replay))
        .route_layer(middleware::from_fn_with_state(state.clone(), authenticate));

    Router::new()
        .route("/healthz", get(health))
        .route("/readyz", get(readiness))
        .merge(protected)
        .layer(cors)
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

pub async fn connect_pool(database_url: &str) -> Result<PgPool, sqlx::Error> {
    PgPoolOptions::new()
        .max_connections(8)
        .acquire_timeout(std::time::Duration::from_secs(10))
        .connect(database_url)
        .await
}

pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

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
    fn bearer_token_comparison_rejects_mismatches() {
        assert!(constant_time_equal("world-api-token", "world-api-token"));
        assert!(!constant_time_equal("world-api-token", "world-api-tokeX"));
        assert!(!constant_time_equal("short", "world-api-token"));
    }
}
