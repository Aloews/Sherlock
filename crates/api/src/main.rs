use std::{env, net::SocketAddr};

use sherlock_api::{AppState, MIGRATOR, connect_pool, router};
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            env::var("RUST_LOG").unwrap_or_else(|_| "sherlock_api=info,tower_http=info".into()),
        )
        .init();

    let database_url = env::var("DATABASE_URL")
        .map_err(|_| "DATABASE_URL is required for the persistent world API")?;
    let api_token = env::var("SHERLOCK_WORLD_API_TOKEN")
        .map_err(|_| "SHERLOCK_WORLD_API_TOKEN is required; world mutations are never anonymous")?;
    let actor_id =
        env::var("SHERLOCK_WORLD_ACTOR_ID").unwrap_or_else(|_| "world-operator".to_string());
    let pool = connect_pool(&database_url).await?;

    if env::var("SHERLOCK_WORLD_RUN_MIGRATIONS")
        .is_ok_and(|value| value.eq_ignore_ascii_case("true"))
    {
        MIGRATOR.run(&pool).await?;
    }

    let mut state = AppState::new(pool, api_token, actor_id);
    if let Ok(bot_token) = env::var("SHERLOCK_WORLD_TELEGRAM_BOT_TOKEN") {
        state = state.with_telegram_bot_token(bot_token);
    }
    if let Ok(origin) = env::var("SHERLOCK_WORLD_ALLOWED_ORIGIN") {
        state = state.with_allowed_origin(&origin)?;
    }
    let address: SocketAddr = env::var("SHERLOCK_BIND")
        .unwrap_or_else(|_| "0.0.0.0:8080".into())
        .parse()?;

    let listener = TcpListener::bind(address).await?;
    tracing::info!(%address, "Sherlock world API listening");
    axum::serve(listener, router(state)).await?;

    Ok(())
}
