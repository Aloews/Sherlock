CREATE SCHEMA IF NOT EXISTS sherlock_world;

CREATE TABLE IF NOT EXISTS sherlock_world.worlds (
    id UUID PRIMARY KEY,
    owner_actor_id TEXT NOT NULL,
    name TEXT NOT NULL CHECK (length(trim(name)) BETWEEN 1 AND 100),
    seed BIGINT NOT NULL CHECK (seed >= 0),
    tick BIGINT NOT NULL DEFAULT 0 CHECK (tick >= 0),
    ruleset_version INTEGER NOT NULL DEFAULT 1 CHECK (ruleset_version > 0),
    state_version BIGINT NOT NULL DEFAULT 0 CHECK (state_version >= 0),
    event_sequence BIGINT NOT NULL DEFAULT 0 CHECK (event_sequence >= 0),
    initial_snapshot JSONB NOT NULL,
    snapshot JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS worlds_owner_updated_idx
    ON sherlock_world.worlds (owner_actor_id, updated_at DESC);

CREATE TABLE IF NOT EXISTS sherlock_world.events (
    world_id UUID NOT NULL REFERENCES sherlock_world.worlds(id) ON DELETE CASCADE,
    sequence BIGINT NOT NULL CHECK (sequence > 0),
    event_id UUID NOT NULL,
    schema_version SMALLINT NOT NULL DEFAULT 1 CHECK (schema_version > 0),
    tick BIGINT NOT NULL CHECK (tick >= 0),
    actor_id TEXT NOT NULL,
    cause_id TEXT NOT NULL,
    ruleset_version INTEGER NOT NULL CHECK (ruleset_version > 0),
    event_type TEXT NOT NULL,
    payload JSONB NOT NULL,
    provenance JSONB NOT NULL,
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (world_id, sequence),
    UNIQUE (world_id, event_id)
);

CREATE INDEX IF NOT EXISTS world_events_tick_idx
    ON sherlock_world.events (world_id, tick, sequence);

CREATE TABLE IF NOT EXISTS sherlock_world.commands (
    world_id UUID NOT NULL REFERENCES sherlock_world.worlds(id) ON DELETE CASCADE,
    sequence BIGINT NOT NULL CHECK (sequence > 0),
    idempotency_key TEXT NOT NULL CHECK (length(idempotency_key) BETWEEN 8 AND 128),
    command_type TEXT NOT NULL,
    request_hash TEXT NOT NULL,
    command JSONB NOT NULL,
    response JSONB NOT NULL,
    actor_id TEXT NOT NULL,
    applied_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (world_id, sequence),
    UNIQUE (world_id, idempotency_key)
);

CREATE TABLE IF NOT EXISTS sherlock_world.create_receipts (
    actor_id TEXT NOT NULL,
    idempotency_key TEXT NOT NULL CHECK (length(idempotency_key) BETWEEN 8 AND 128),
    request_hash TEXT NOT NULL,
    world_id UUID NOT NULL REFERENCES sherlock_world.worlds(id) ON DELETE CASCADE,
    response JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (actor_id, idempotency_key)
);

REVOKE ALL ON SCHEMA sherlock_world FROM PUBLIC;
REVOKE ALL ON ALL TABLES IN SCHEMA sherlock_world FROM PUBLIC;
