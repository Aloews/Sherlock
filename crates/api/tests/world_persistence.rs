use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header},
};
use chrono::Utc;
use hmac::{Hmac, Mac};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sha2::Sha256;
use sherlock_api::{AppState, MIGRATOR, connect_pool, router};
use sqlx::postgres::PgPoolOptions;
use std::collections::BTreeMap;
use tower::ServiceExt;
use url::form_urlencoded;

const API_TOKEN: &str = "ci-world-test-token";
const TELEGRAM_BOT_TOKEN: &str = "ci-world-telegram-bot-token";
