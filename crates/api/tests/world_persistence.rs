use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header},
};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sherlock_api::{AppState, MIGRATOR, connect_pool, router};
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;

const API_TOKEN: &str = "ci-world-test-token";

async fn call(
    app: Router,
    method: &str,
    uri: &str,
    idempotency_key: Option<&str>,
    body: Value,
    token: &str,
) -> (StatusCode, Value) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(key) = idempotency_key {
        builder = builder.header("Idempotency-Key", key);
    }
    let request = builder.body(Body::from(body.to_string())).expect("request");
    let response = app.oneshot(request).await.expect("router response");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    let json = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("JSON response")
    };
    (status, json)
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL; run in rust-world-simulation CI"]
async fn world_creation_tick_trade_snapshot_and_replay_are_durable() {
    let database_url = std::env::var("DATABASE_URL")
        .expect("DATABASE_URL must be supplied by the PostgreSQL CI service");
    let pool = connect_pool(&database_url)
        .await
        .expect("PostgreSQL connection");
    MIGRATOR.run(&pool).await.expect("world migrations");
    let app = router(AppState::new(pool.clone(), API_TOKEN, "ci-operator"));

    let create_body = json!({
        "name": "Seeded river settlements",
        "seed": 42,
        "locations": [
            {
                "id": 90,
                "name": "River valley",
                "latitude_microdegrees": 55750000,
                "longitude_microdegrees": 37620000,
                "resources": {
                    "iron": {
                        "kind": "iron",
                        "stock": 5,
                        "regeneration_per_tick": 2,
                        "capacity": 8
                    }
                }
            }
        ],
        "settlements": [
            {
                "id": 1,
                "name": "Upper Ford",
                "population": 10,
                "food_stock": 5,
                "food_production_per_tick": 12,
                "food_consumption_per_person": 1,
                "location_id": 90,
                "deposits": {},
                "inventory": {"timber": 5},
                "treasury_balance": 100
            },
            {
                "id": 2,
                "name": "Lower Ford",
                "population": 10,
                "food_stock": 5,
                "food_production_per_tick": 12,
                "food_consumption_per_person": 1,
                "location_id": 90,
                "deposits": {},
                "inventory": {},
                "treasury_balance": 500
            }
        ]
    });
    let (created_status, created) = call(
        app.clone(),
        "POST",
        "/api/v1/worlds",
        Some("world-create-0001"),
        create_body.clone(),
        API_TOKEN,
    )
    .await;
    assert_eq!(created_status, StatusCode::CREATED, "{created}");
    let world_id = created["id"].as_str().expect("world UUID").to_string();
    assert_eq!(
        created["world"]["settlements"].as_object().unwrap().len(),
        2
    );

    let (create_replay_status, create_replay) = call(
        app.clone(),
        "POST",
        "/api/v1/worlds",
        Some("world-create-0001"),
        create_body,
        API_TOKEN,
    )
    .await;
    assert_eq!(create_replay_status, StatusCode::CREATED);
    assert_eq!(create_replay, created, "world creation must be idempotent");

    let (tick_status, ticked) = call(
        app.clone(),
        "POST",
        &format!("/api/v1/worlds/{world_id}/tick"),
        Some("world-tick-0001"),
        json!({}),
        API_TOKEN,
    )
    .await;
    assert_eq!(tick_status, StatusCode::OK, "{ticked}");
    assert_eq!(ticked["world"]["tick"], 1);
    assert_eq!(ticked["world"]["settlements"]["1"]["food_stock"], 7);
    assert_eq!(
        ticked["world"]["locations"]["90"]["resources"]["iron"]["stock"],
        7
    );
    assert_eq!(ticked["world"]["settlements"]["1"]["location_id"], 90);

    let (tick_replay_status, tick_replay) = call(
        app.clone(),
        "POST",
        &format!("/api/v1/worlds/{world_id}/tick"),
        Some("world-tick-0001"),
        json!({}),
        API_TOKEN,
    )
    .await;
    assert_eq!(tick_replay_status, StatusCode::OK);
    assert_eq!(
        tick_replay, ticked,
        "a repeated tick command must not advance twice"
    );

    let extraction = json!({
        "location_id": 90,
        "settlement_id": 1,
        "kind": "iron",
        "quantity": 3
    });
    let (extract_status, extracted) = call(
        app.clone(),
        "POST",
        &format!("/api/v1/worlds/{world_id}/extract"),
        Some("world-extract-0001"),
        extraction.clone(),
        API_TOKEN,
    )
    .await;
    assert_eq!(extract_status, StatusCode::OK, "{extracted}");
    assert_eq!(
        extracted["world"]["locations"]["90"]["resources"]["iron"]["stock"],
        4
    );
    assert_eq!(
        extracted["world"]["settlements"]["1"]["inventory"]["iron"],
        3
    );

    let (extract_replay_status, extract_replay) = call(
        app.clone(),
        "POST",
        &format!("/api/v1/worlds/{world_id}/extract"),
        Some("world-extract-0001"),
        extraction,
        API_TOKEN,
    )
    .await;
    assert_eq!(extract_replay_status, StatusCode::OK);
    assert_eq!(
        extract_replay, extracted,
        "repeated extraction must not duplicate resource stock"
    );

    let trade = json!({
        "seller_id": 1,
        "buyer_id": 2,
        "kind": "timber",
        "quantity": 2,
        "unit_price_minor": 25
    });
    let (trade_status, traded) = call(
        app.clone(),
        "POST",
        &format!("/api/v1/worlds/{world_id}/trades"),
        Some("world-trade-0001"),
        trade.clone(),
        API_TOKEN,
    )
    .await;
    assert_eq!(trade_status, StatusCode::OK, "{traded}");
    assert_eq!(
        traded["world"]["settlements"]["1"]["inventory"]["timber"],
        3
    );
    assert_eq!(traded["world"]["settlements"]["1"]["treasury_balance"], 150);
    assert_eq!(
        traded["world"]["settlements"]["2"]["inventory"]["timber"],
        2
    );
    assert_eq!(traded["world"]["settlements"]["2"]["treasury_balance"], 450);

    let (trade_replay_status, trade_replay) = call(
        app.clone(),
        "POST",
        &format!("/api/v1/worlds/{world_id}/trades"),
        Some("world-trade-0001"),
        trade,
        API_TOKEN,
    )
    .await;
    assert_eq!(trade_replay_status, StatusCode::OK);
    assert_eq!(
        trade_replay, traded,
        "a repeated trade must replay its receipt"
    );

    let (conflict_status, _) = call(
        app.clone(),
        "POST",
        &format!("/api/v1/worlds/{world_id}/trades"),
        Some("world-trade-0001"),
        json!({"seller_id":1,"buyer_id":2,"kind":"timber","quantity":1,"unit_price_minor":25}),
        API_TOKEN,
    )
    .await;
    assert_eq!(
        conflict_status,
        StatusCode::CONFLICT,
        "one key cannot identify two different commands"
    );

    let (events_status, events) = call(
        app.clone(),
        "GET",
        &format!("/api/v1/worlds/{world_id}/events"),
        None,
        Value::Null,
        API_TOKEN,
    )
    .await;
    assert_eq!(events_status, StatusCode::OK);
    assert!(events.as_array().unwrap().len() >= 7);
    assert!(events.as_array().unwrap().iter().all(|event| {
        event["actor_id"] == "ci-operator"
            && event["schema_version"] == 1
            && event["provenance"]["kind"] == "generated_simulation"
    }));

    let (replay_status, replay) = call(
        app.clone(),
        "GET",
        &format!("/api/v1/worlds/{world_id}/verify-replay"),
        None,
        Value::Null,
        API_TOKEN,
    )
    .await;
    assert_eq!(replay_status, StatusCode::OK, "{replay}");
    assert_eq!(replay["matches_persisted_snapshot"], true);
    assert_eq!(replay["commands_replayed"], 3);

    // Re-load via a separate router instance and connection pool: this proves
    // the API state is in PostgreSQL, not retained in process memory.
    let second_pool = PgPoolOptions::new()
        .max_connections(2)
        .connect(&database_url)
        .await
        .expect("second database connection");
    let second_app = router(AppState::new(second_pool.clone(), API_TOKEN, "ci-operator"));
    let (reload_status, reloaded) = call(
        second_app.clone(),
        "GET",
        &format!("/api/v1/worlds/{world_id}"),
        None,
        Value::Null,
        API_TOKEN,
    )
    .await;
    assert_eq!(reload_status, StatusCode::OK);
    assert_eq!(reloaded["world"]["tick"], 1);
    assert_eq!(
        reloaded["world"]["locations"]["90"]["resources"]["iron"]["stock"],
        4
    );
    assert_eq!(
        reloaded["world"]["settlements"]["1"]["inventory"]["iron"],
        3
    );
    assert_eq!(
        reloaded["world"]["event_log"].as_array().unwrap().len(),
        events.as_array().unwrap().len()
    );

    let (unauthorized_status, _) = call(
        second_app.clone(),
        "GET",
        &format!("/api/v1/worlds/{world_id}"),
        None,
        Value::Null,
        "incorrect-token",
    )
    .await;
    assert_eq!(unauthorized_status, StatusCode::UNAUTHORIZED);

    let (list_status, listed) = call(
        second_app,
        "GET",
        "/api/v1/worlds",
        None,
        Value::Null,
        API_TOKEN,
    )
    .await;
    assert_eq!(list_status, StatusCode::OK);
    assert!(
        listed
            .as_array()
            .unwrap()
            .iter()
            .any(|world| world["id"] == world_id)
    );

    pool.close().await;
    second_pool.close().await;
}
