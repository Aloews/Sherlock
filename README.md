# Sherlock Scholes

Rust-first implementation of the Sherlock Scholes real-world football product.

The active product is the football application: real players, clubs, squads, competitions, match data, statistics, forecasts, news, fantasy, Alias and Football Dynasty. The legacy repository Aloews/sherlock-scholes- is a read-only source of contracts and proven business logic. It is not the deployment target and must not be modified as part of this migration.

## Workspace

- crates/api: Axum HTTP API.
- crates/football-data: provider adapters and pure football domain logic.
- crates/game-core: Alias rules engine.
- crates/dynasty-core: fictional Football Dynasty rules engine.
- crates/web: Leptos/WASM client.
- crates/world-core: retained isolated prototype; it is not the Sherlock product priority.

## Football data adapters now present on the migration branch

- SoccerWiki country, club, squad and player-detail parsers/client.
- Transfermarkt TMAPI market-value history, match-level seasonal statistics aggregation and profile-portrait parser.
- Wikidata entity reads, footballer occupation guard, external Transfermarkt ID (P2446), player image (P18), club logo (P154), citizenship claims and Wikipedia language-edition links.
- A pure Rust H/D/A forecast prototype using chronological 60/20/20 train/validation/test splits and a held-out test report.
- Internal Axum routes for provider diagnostics and calls, guarded by SHERLOCK_INTERNAL_TOKEN.
- Juice design-generation proxy. JUICE_API_KEY is read by the Rust API only; it is never bundled into WebAssembly. The API runtime must have the secret configured.

These provider modules are the first migration slice, not a claim of full application parity. They do not yet constitute a production collector fleet: PostgreSQL writes, profile-backfill queue execution, calibration/forecast persistence, scheduled jobs and the remaining legacy Edge Functions still require implementation and verification. See docs/FOOTBALL_DATA_PORT.md and the live Supabase inventory in docs/EDGE_FUNCTION_INVENTORY.md.

## Design direction

The client uses a quiet editorial design system: natural ivory paper, subtle grain, dark ink, muted olive and restrained terracotta, imperfect hand-drawn accents, generous negative space and refined serif/sans-serif typography. Artwork is original vector linework; no reference photograph is embedded, split-screened or used as a background. Layouts are responsive rather than forcing a desktop 16:9 viewport onto mobile devices.

## Local development

Requires stable Rust and the wasm32-unknown-unknown target.

    cargo fmt --all -- --check
    cargo clippy --workspace --all-targets -- -D warnings
    cargo test --workspace --all-targets
    cargo check -p sherlock-web --target wasm32-unknown-unknown
    cargo run -p sherlock-api

Serve the browser client with Trunk from crates/web:

    cd crates/web
    trunk serve

## Runtime configuration

- SHERLOCK_BIND: API listen address, default 0.0.0.0:8080.
- SHERLOCK_INTERNAL_TOKEN: required for the internal provider, forecast and design-proxy routes.
- SHERLOCK_CONTACT: contact string included in provider User-Agent headers.
- JUICE_API_KEY: secret for server-side Juice API requests.
- Supabase integration is not yet a complete runtime adapter in this slice. Never put a service-role key in the browser.

## Release policy

Do not claim production readiness from a successful compile, health endpoint, fixture, mock, queued task or GitHub commit. A release requires exact-head CI, source/API contract tests, disposable-PostgreSQL integration tests, browser/API end-to-end checks, RLS verification, data provenance checks, reload/recovery checks and a documented rollback path. Do not change the legacy production app or database during the Rust migration.
