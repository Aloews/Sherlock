# Football Dynasty — Implementation and Release Plan

## Imported backend

- Rust/Axum API, SQLx persistence, Telegram identity-verification boundary, health endpoints, graceful shutdown and structured logging.
- PostgreSQL migrations for campaign, dynasty, characters, family, club ownership, ledgers, events, seasons, fixtures, match rosters/events, spatial match events and living-world reactions.
- Founder → heir → age boundary → succession → next-generation lifecycle.
- Bounded campaign calendar and persisted weekly decision inbox with idempotent choices.
- Fictional four-team league season, deterministic results, derived standings, match reports, goal/substitution events and player-match records.
- Living-world incident chain with location, actor knowledge, witnesses, persisted facts, delayed second-order reactions and idempotency.
- PostgreSQL-backed integration coverage for campaign lifecycle, owner isolation, event resolution, seasons, match events, ledgers and succession.

## Existing Leptos client — current reality

- A mode tab opens Football Dynasty alongside Football Alias.
- The current screen still uses the local `sherlock-dynasty-core::Campaign` model and browser localStorage.
- Create, train, advance matchday, change formation, add heir and reset actions are local-only; they do not call the imported Axum API.
- Local save state now changes only after storage succeeds; deletion errors are surfaced instead of claiming the save was removed.
- The client does not yet read Telegram Mini App `initData`, send authenticated API requests, list server campaigns or restore a PostgreSQL-backed campaign.
- The API/client contract and deployment URL are not yet wired. Do not describe the game as cloud-connected.

## Not yet production-ready

- A dedicated database and restricted runtime database credentials.
- `FD_TELEGRAM_BOT_TOKEN` configured as a backend-only secret.
- API hosting, frontend API routing, exact production CORS origin and authenticated browser/Telegram smoke tests.
- Cloud client integration for create/list/read, time advance, event response, season/match report and succession, followed by save/reload verification.
- Backup/restore, production telemetry and recovery checks.
- Full game-design target: multiple countries/competitions, deeper contracts/transfers, extended family legal system, politics, multi-club holdings and long-running autonomous NPC simulation.

## Release gates

1. Green formatter, Clippy, Rust/WASM, browser-bundle, PostgreSQL integration and release builds on the exact commit.
2. Verify RLS and cross-owner denial tests.
3. Provision a separate database. Do not reuse legacy production DB, secrets or bot token.
4. Configure the Rust Telegram HMAC verifier with a backend-only `FD_TELEGRAM_BOT_TOKEN` secret and restricted runtime role.
5. Deploy the API separately from the static frontend; verify health/readiness and exact CORS.
6. Implement and verify the Leptos-to-API integration; do not claim server persistence while the client remains local-only.
7. Confirm authenticated create/save/reload, idempotent commands, calendar, event choices, season/match report, ledger balance, event causality and succession before calling the mode production-ready.

A successful code build or disposable PostgreSQL test does not prove the public production game is deployed.
