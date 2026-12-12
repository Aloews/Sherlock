# Football Dynasty API

Standalone Rust/Axum backend for the Football Dynasty mode in the new Sherlock repository.

## Local development

1. Start disposable PostgreSQL 17 with `docker compose up -d postgres`.
2. Set `DATABASE_URL=postgres://postgres:postgres@localhost:54329/football_dynasty` and `FD_TELEGRAM_BOT_TOKEN` to a test bot token.
3. Run `cargo test --all-targets` from this directory. The integration test injects a fixed identity verifier; unit tests exercise the production Telegram HMAC verifier.
4. Run the API with the environment settings below.

Never point local testing at a production database.

## Security boundary

Requests to campaign routes require:
- `x-tg-init-data`: Telegram Mini App initData, verified server-side with Telegram's HMAC-SHA-256 algorithm.
- `Idempotency-Key`: a unique 8–128 character key for every mutation.

The browser never supplies a Telegram user ID. The backend reads `FD_TELEGRAM_BOT_TOKEN` from its secret environment, verifies the signed data, rejects duplicate fields, and enforces a 24-hour auth-date window with a 30-second future-clock tolerance. The token is never stored in PostgreSQL or sent to the browser. The verifier has independent tests for valid signatures, tampering, wrong tokens, expired/future timestamps, duplicate fields and malformed payloads.

## Database isolation

This service is designed for a dedicated PostgreSQL database. It creates a private `fd` schema and least-privilege `fd_runtime` role. Do not connect it to the older Sherlock Scholes production database, and do not reuse its service-role key, database credentials or bot token.

Telegram identity verification is performed by the Rust API process using `FD_TELEGRAM_BOT_TOKEN` and the Telegram Mini App HMAC-SHA-256 algorithm described above. No `public.tg_validate_init_data(text)` database function is called or required. Apply migrations with the database owner, then use a dedicated non-superuser login for the API and grant it membership in `fd_runtime`; the runtime code switches to that role inside each owner-scoped transaction. Migration `0001_foundation.sql` grants `fd_runtime` to the role that applies the migration, so that role can run the same `SET LOCAL ROLE fd_runtime` boundary in tests and controlled operations.

## Runtime settings

- `FD_BIND_ADDR`: optional bind address; defaults to `0.0.0.0:$PORT` (8080).
- `FD_DATABASE_URL`: restricted runtime database URL. Prefer this over a privileged migration login.
- `POSTGRES_URL`: accepted pooler fallback.
- `POSTGRES_URL_NON_POOLING`: accepted direct/local fallback.
- `FD_MIGRATION_DATABASE_URL`: privileged migration URL, required only when `FD_RUN_MIGRATIONS=true`.
- `FD_ALLOWED_ORIGIN`: exact frontend origin allowed by CORS.
- `FD_TELEGRAM_BOT_TOKEN`: Telegram bot token, server-side secret only; required.
- `FD_MAX_CONNECTIONS`: bounded SQLx pool size.
- `FD_RUN_MIGRATIONS`: defaults to false; keep false on deployed replicas.

Apply reviewed migrations through a controlled path before switching traffic. Never put database or bot credentials in the frontend.

## API v1

- `GET /health/live`
- `GET /health/ready`
- `GET /api/v1/campaigns`
- `POST /api/v1/campaigns`
- `GET /api/v1/campaigns/{campaign_id}`
- `POST /api/v1/campaigns/{campaign_id}/heirs`
- `POST /api/v1/campaigns/{campaign_id}/time/advance` (1–31 in-game days)
- `GET /api/v1/campaigns/{campaign_id}/events`
- `POST /api/v1/campaigns/{campaign_id}/events/{event_id}/resolve`
- `GET /api/v1/campaigns/{campaign_id}/season`
- `GET /api/v1/campaigns/{campaign_id}/fixtures/{fixture_id}`
- `GET /api/v1/campaigns/{campaign_id}/world/events`
- `POST /api/v1/campaigns/{campaign_id}/world/events/{event_id}/respond`
- `GET /api/v1/campaigns/{campaign_id}/succession/preview`
- `POST /api/v1/campaigns/{campaign_id}/succession`

The old year-at-a-time route deliberately returns a conflict; campaign time advances in bounded day-level steps.

## Current scope

A single-player fictional campaign can create a founder, dynasty, club and balanced opening ledger; add heirs; progress the campaign calendar; resolve weekly decisions; complete a deterministic first league season; inspect match reports and player match events; react to the initial persisted world incident; and continue as the next generation after succession.

This is a backend implementation slice, not a fully deployed or browser-integrated game. The Leptos UI, separate database, identity configuration, API hosting and authenticated production smoke test remain release gates.
