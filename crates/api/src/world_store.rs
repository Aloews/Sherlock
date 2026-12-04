use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool, Row};
use uuid::Uuid;

use sherlock_world_core::{Location, ResourceKind, Settlement, World, WorldError};

pub const RULESET_VERSION: i32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorldRecord {
    pub id: Uuid,
    pub name: String,
    pub state_version: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub world: World,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorldSummary {
    pub id: Uuid,
    pub name: String,
    pub seed: u64,
    pub tick: u64,
    pub state_version: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StoredWorldEvent {
    pub world_id: Uuid,
    pub sequence: i64,
    pub event_id: Uuid,
    pub schema_version: i16,
    pub tick: u64,
    pub actor_id: String,
    pub cause_id: String,
    pub ruleset_version: i32,
    pub event_type: String,
    pub payload: Value,
    pub provenance: Value,
    pub recorded_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReplayReport {
    pub world_id: Uuid,
    pub commands_replayed: u64,
    pub events_replayed: u64,
    pub state_version: i64,
    pub matches_persisted_snapshot: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WorldCommand {
    AdvanceTick,
    Trade {
        seller_id: u64,
        buyer_id: u64,
        kind: ResourceKind,
        quantity: u64,
        unit_price_minor: u64,
    },
    ExtractResource {
        location_id: u64,
        settlement_id: u64,
        kind: ResourceKind,
        quantity: u64,
    },
}

impl WorldCommand {
    pub fn apply(&self, world: &mut World) -> Result<(), StoreError> {
        match self {
            Self::AdvanceTick => world.advance_tick().map_err(StoreError::from),
            Self::Trade {
                seller_id,
                buyer_id,
                kind,
                quantity,
                unit_price_minor,
            } => world
                .execute_trade(*seller_id, *buyer_id, *kind, *quantity, *unit_price_minor)
                .map_err(StoreError::from),
            Self::ExtractResource {
                location_id,
                settlement_id,
                kind,
                quantity,
            } => world
                .extract_resource(*location_id, *settlement_id, *kind, *quantity)
                .map_err(StoreError::from),
        }
    }

    fn kind(&self) -> &'static str {
        match self {
            Self::AdvanceTick => "advance_tick",
            Self::Trade { .. } => "trade",
            Self::ExtractResource { .. } => "extract_resource",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CreateWorldRequest {
    pub name: String,
    pub seed: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locations: Vec<Location>,
    pub settlements: Vec<Settlement>,
}

#[derive(Debug)]
pub enum StoreError {
    NotFound,
    Conflict(String),
    Invalid(String),
    Database(sqlx::Error),
    Serialization(serde_json::Error),
    Domain(WorldError),
}

impl From<sqlx::Error> for StoreError {
    fn from(value: sqlx::Error) -> Self {
        Self::Database(value)
    }
}

impl From<serde_json::Error> for StoreError {
    fn from(value: serde_json::Error) -> Self {
        Self::Serialization(value)
    }
}

impl From<WorldError> for StoreError {
    fn from(value: WorldError) -> Self {
        Self::Domain(value)
    }
}

fn request_hash<T: Serialize>(value: &T) -> Result<String, StoreError> {
    let encoded = serde_json::to_vec(value)?;
    let digest = Sha256::digest(encoded);
    Ok(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn internal_world_id(id: Uuid) -> u64 {
    let value = (id.as_u128() & (i64::MAX as u128)) as u64;
    value.max(1)
}

pub async fn create_world(
    pool: &PgPool,
    actor_id: &str,
    idempotency_key: &str,
    request: CreateWorldRequest,
) -> Result<WorldRecord, StoreError> {
    validate_key(idempotency_key)?;
    if request.name.trim().is_empty() || request.name.trim().len() > 100 {
        return Err(StoreError::Invalid(
            "World name must contain 1–100 characters.".into(),
        ));
    }
    if request.seed > i64::MAX as u64 {
        return Err(StoreError::Invalid(
            "Seed exceeds the supported signed 64-bit range.".into(),
        ));
    }
    if !(2..=12).contains(&request.settlements.len()) {
        return Err(StoreError::Invalid(
            "A first world must contain between 2 and 12 settlements.".into(),
        ));
    }

    let hash = request_hash(&request)?;
    let mut tx = pool.begin().await?;

    // Serialize creates using this actor/key pair so the same idempotency key
    // cannot create two worlds under concurrent requests.
    let lock_key = format!("{actor_id}:{idempotency_key}");
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(&lock_key)
        .execute(&mut *tx)
        .await?;

    if let Some(row) = sqlx::query(
        "SELECT request_hash, response FROM sherlock_world.create_receipts WHERE actor_id=$1 AND idempotency_key=$2",
    )
    .bind(actor_id)
    .bind(idempotency_key)
    .fetch_optional(&mut *tx)
    .await?
    {
        let stored_hash: String = row.try_get("request_hash")?;
        if stored_hash != hash {
            return Err(StoreError::Conflict("Idempotency-Key was already used with a different world definition.".into()));
        }
        let response: Value = row.try_get("response")?;
        let record = serde_json::from_value(response)?;
        tx.commit().await?;
        return Ok(record);
    }

    let id = Uuid::new_v4();
    let mut world = World::new(internal_world_id(id), request.seed);
    for location in request.locations {
        world.add_location(location)?;
    }
    for settlement in request.settlements {
        world.add_settlement(settlement)?;
    }
    world.validate()?;

    let snapshot = serde_json::to_value(&world)?;
    let created_at = Utc::now();
    let record = WorldRecord {
        id,
        name: request.name.trim().to_string(),
        state_version: 0,
        created_at,
        updated_at: created_at,
        world: world.clone(),
    };
    let response = serde_json::to_value(&record)?;
    let event_sequence = i64::try_from(world.event_log.len())
        .map_err(|_| StoreError::Invalid("Initial event log is too large.".into()))?;

    sqlx::query(
        "INSERT INTO sherlock_world.worlds (id, owner_actor_id, name, seed, tick, ruleset_version, state_version, event_sequence, initial_snapshot, snapshot) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)",
    )
    .bind(id)
    .bind(actor_id)
    .bind(&record.name)
    .bind(i64::try_from(request.seed).map_err(|_| StoreError::Invalid("Seed exceeds the supported range.".into()))?)
    .bind(i64::try_from(world.tick).map_err(|_| StoreError::Invalid("Tick exceeds the supported range.".into()))?)
    .bind(RULESET_VERSION)
    .bind(0_i64)
    .bind(event_sequence)
    .bind(&snapshot)
    .bind(&snapshot)
    .execute(&mut *tx)
    .await?;

    append_events(&mut tx, id, actor_id, idempotency_key, 0, &world).await?;

    sqlx::query(
        "INSERT INTO sherlock_world.create_receipts (actor_id, idempotency_key, request_hash, world_id, response) VALUES ($1,$2,$3,$4,$5)",
    )
    .bind(actor_id)
    .bind(idempotency_key)
    .bind(hash)
    .bind(id)
    .bind(&response)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(record)
}

pub fn validate_key(key: &str) -> Result<(), StoreError> {
    if !(8..=128).contains(&key.len()) || key.chars().any(char::is_control) {
        return Err(StoreError::Invalid(
            "Idempotency-Key must be 8–128 visible characters.".into(),
        ));
    }
    Ok(())
}

pub async fn list_worlds(pool: &PgPool, actor_id: &str) -> Result<Vec<WorldSummary>, StoreError> {
    let rows = sqlx::query(
        "SELECT id, name, seed, tick, state_version, created_at, updated_at FROM sherlock_world.worlds WHERE owner_actor_id=$1 ORDER BY updated_at DESC, id LIMIT 100",
    )
    .bind(actor_id)
    .fetch_all(pool)
    .await?;

    rows.into_iter()
        .map(|row| {
            let seed: i64 = row.try_get("seed")?;
            let tick: i64 = row.try_get("tick")?;
            Ok(WorldSummary {
                id: row.try_get("id")?,
                name: row.try_get("name")?,
                seed: u64::try_from(seed)
                    .map_err(|_| StoreError::Invalid("Stored seed is negative.".into()))?,
                tick: u64::try_from(tick)
                    .map_err(|_| StoreError::Invalid("Stored tick is negative.".into()))?,
                state_version: row.try_get("state_version")?,
                created_at: row.try_get("created_at")?,
                updated_at: row.try_get("updated_at")?,
            })
        })
        .collect()
}

pub async fn load_world(
    pool: &PgPool,
    actor_id: &str,
    id: Uuid,
) -> Result<WorldRecord, StoreError> {
    let row = sqlx::query(
        "SELECT name, state_version, snapshot, created_at, updated_at FROM sherlock_world.worlds WHERE id=$1 AND owner_actor_id=$2",
    )
    .bind(id)
    .bind(actor_id)
    .fetch_optional(pool)
    .await?
    .ok_or(StoreError::NotFound)?;

    let snapshot: Value = row.try_get("snapshot")?;
    let world: World = serde_json::from_value(snapshot)?;
    world.validate()?;

    Ok(WorldRecord {
        id,
        name: row.try_get("name")?,
        state_version: row.try_get("state_version")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
        world,
    })
}

pub async fn list_events(
    pool: &PgPool,
    actor_id: &str,
    id: Uuid,
    after_sequence: i64,
) -> Result<Vec<StoredWorldEvent>, StoreError> {
    let owner = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM sherlock_world.worlds WHERE id=$1 AND owner_actor_id=$2",
    )
    .bind(id)
    .bind(actor_id)
    .fetch_optional(pool)
    .await?;
    if owner.is_none() {
        return Err(StoreError::NotFound);
    }

    let rows = sqlx::query(
        "SELECT world_id, sequence, event_id, schema_version, tick, actor_id, cause_id, ruleset_version, event_type, payload, provenance, recorded_at FROM sherlock_world.events WHERE world_id=$1 AND sequence>$2 ORDER BY sequence LIMIT 500",
    )
    .bind(id)
    .bind(after_sequence.max(0))
    .fetch_all(pool)
    .await?;

    rows.into_iter()
        .map(|row| {
            let tick: i64 = row.try_get("tick")?;
            Ok(StoredWorldEvent {
                world_id: row.try_get("world_id")?,
                sequence: row.try_get("sequence")?,
                event_id: row.try_get("event_id")?,
                schema_version: row.try_get("schema_version")?,
                tick: u64::try_from(tick)
                    .map_err(|_| StoreError::Invalid("Stored event tick is negative.".into()))?,
                actor_id: row.try_get("actor_id")?,
                cause_id: row.try_get("cause_id")?,
                ruleset_version: row.try_get("ruleset_version")?,
                event_type: row.try_get("event_type")?,
                payload: row.try_get("payload")?,
                provenance: row.try_get("provenance")?,
                recorded_at: row.try_get("recorded_at")?,
            })
        })
        .collect()
}

pub async fn execute_command(
    pool: &PgPool,
    actor_id: &str,
    id: Uuid,
    idempotency_key: &str,
    command: WorldCommand,
) -> Result<WorldRecord, StoreError> {
    validate_key(idempotency_key)?;
    let hash = request_hash(&command)?;
    let command_json = serde_json::to_value(&command)?;
    let mut tx = pool.begin().await?;

    let row = sqlx::query(
        "SELECT name, state_version, event_sequence, snapshot, created_at, updated_at FROM sherlock_world.worlds WHERE id=$1 AND owner_actor_id=$2 FOR UPDATE",
    )
    .bind(id)
    .bind(actor_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(StoreError::NotFound)?;

    // Locking the world row serializes all mutations for the world. Check the
    // idempotency receipt only after the lock to close the concurrent replay race.
    if let Some(existing) = sqlx::query(
        "SELECT request_hash, response FROM sherlock_world.commands WHERE world_id=$1 AND idempotency_key=$2",
    )
    .bind(id)
    .bind(idempotency_key)
    .fetch_optional(&mut *tx)
    .await?
    {
        let existing_hash: String = existing.try_get("request_hash")?;
        if existing_hash != hash {
            return Err(StoreError::Conflict("Idempotency-Key was already used with a different command.".into()));
        }
        let response: Value = existing.try_get("response")?;
        let record = serde_json::from_value(response)?;
        tx.commit().await?;
        return Ok(record);
    }

    let snapshot: Value = row.try_get("snapshot")?;
    let mut world: World = serde_json::from_value(snapshot)?;
    world.validate()?;
    let previous_event_count = world.event_log.len();
    command.apply(&mut world)?;
    world.validate()?;

    let current_version: i64 = row.try_get("state_version")?;
    let next_version = current_version
        .checked_add(1)
        .ok_or_else(|| StoreError::Invalid("World state version overflow.".into()))?;
    let previous_sequence: i64 = row.try_get("event_sequence")?;
    let event_sequence = append_events(
        &mut tx,
        id,
        actor_id,
        idempotency_key,
        previous_event_count,
        &world,
    )
    .await?;

    let created_at: DateTime<Utc> = row.try_get("created_at")?;
    let name: String = row.try_get("name")?;
    let record = WorldRecord {
        id,
        name,
        state_version: next_version,
        created_at,
        updated_at: Utc::now(),
        world: world.clone(),
    };
    let response = serde_json::to_value(&record)?;
    sqlx::query(
        "UPDATE sherlock_world.worlds SET tick=$2, state_version=$3, event_sequence=$4, snapshot=$5, updated_at=now() WHERE id=$1",
    )
    .bind(id)
    .bind(i64::try_from(world.tick).map_err(|_| StoreError::Invalid("Tick exceeds the supported range.".into()))?)
    .bind(next_version)
    .bind(event_sequence.max(previous_sequence))
    .bind(serde_json::to_value(&world)?)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT INTO sherlock_world.commands (world_id, sequence, idempotency_key, command_type, request_hash, command, response, actor_id) VALUES ($1,$2,$3,$4,$5,$6,$7,$8)",
    )
    .bind(id)
    .bind(next_version)
    .bind(idempotency_key)
    .bind(command.kind())
    .bind(hash)
    .bind(command_json)
    .bind(&response)
    .bind(actor_id)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(record)
}

async fn append_events(
    conn: &mut PgConnection,
    world_id: Uuid,
    actor_id: &str,
    cause_id: &str,
    previous_count: usize,
    world: &World,
) -> Result<i64, StoreError> {
    let mut sequence: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(sequence), 0) FROM sherlock_world.events WHERE world_id=$1",
    )
    .bind(world_id)
    .fetch_one(&mut *conn)
    .await?;

    for event in world.event_log.iter().skip(previous_count) {
        sequence = sequence
            .checked_add(1)
            .ok_or_else(|| StoreError::Invalid("World event sequence overflow.".into()))?;
        let payload = serde_json::to_value(event)?;
        let event_type = payload
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        let event_id = Uuid::new_v4();
        let tick = i64::try_from(world.tick)
            .map_err(|_| StoreError::Invalid("Tick exceeds the supported range.".into()))?;

        sqlx::query(
            "INSERT INTO sherlock_world.events (world_id, sequence, event_id, schema_version, tick, actor_id, cause_id, ruleset_version, event_type, payload, provenance) VALUES ($1,$2,$3,1,$4,$5,$6,$7,$8,$9,$10)",
        )
        .bind(world_id)
        .bind(sequence)
        .bind(event_id)
        .bind(tick)
        .bind(actor_id)
        .bind(cause_id)
        .bind(RULESET_VERSION)
        .bind(event_type)
        .bind(payload)
        .bind(json!({
            "kind": "generated_simulation",
            "source": "sherlock-world-core",
            "ruleset_version": RULESET_VERSION
        }))
        .execute(&mut *conn)
        .await?;
    }

    Ok(sequence)
}

pub async fn verify_replay(
    pool: &PgPool,
    actor_id: &str,
    id: Uuid,
) -> Result<ReplayReport, StoreError> {
    let row = sqlx::query(
        "SELECT initial_snapshot, snapshot, state_version FROM sherlock_world.worlds WHERE id=$1 AND owner_actor_id=$2",
    )
    .bind(id)
    .bind(actor_id)
    .fetch_optional(pool)
    .await?
    .ok_or(StoreError::NotFound)?;

    let initial: Value = row.try_get("initial_snapshot")?;
    let current: Value = row.try_get("snapshot")?;
    let mut replayed: World = serde_json::from_value(initial)?;
    replayed.validate()?;

    let commands = sqlx::query(
        "SELECT command FROM sherlock_world.commands WHERE world_id=$1 ORDER BY sequence",
    )
    .bind(id)
    .fetch_all(pool)
    .await?;

    for command_row in &commands {
        let command_value: Value = command_row.try_get("command")?;
        let command: WorldCommand = serde_json::from_value(command_value)?;
        command.apply(&mut replayed)?;
        replayed.validate()?;
    }

    let persisted: World = serde_json::from_value(current)?;
    let matches = replayed == persisted;
    let state_version: i64 = row.try_get("state_version")?;

    Ok(ReplayReport {
        world_id: id,
        commands_replayed: commands.len() as u64,
        events_replayed: replayed.event_log.len() as u64,
        state_version,
        matches_persisted_snapshot: matches,
    })
}
