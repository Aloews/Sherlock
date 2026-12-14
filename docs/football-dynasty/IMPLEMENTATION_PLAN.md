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
- A separate server-backed campaign panel is now implemented and is compiled into the client only when `SHERLOCK_DYNASTY_API_URL` is set.
- The panel reads Telegram Mini App `initData`, sends it in `x-tg-init-data`, lists and creates server campaigns, loads a selected campaign, advances one game day and adds an heir with idempotency keys.
- It lists persisted world incidents and supports the server-defined help/report/ignore responses for the initial club-theft incident.
- It advances time by one day or a bounded 31-day step, previews eligible adult heirs when succession is pending, and submits the selected heir to the succession API.
- After mutations it reloads campaign/event state from the API; page reload lists campaigns again from the server instead of trusting browser localStorage.
- The existing local club/squad interface remains local-only. The cloud panel does not yet expose season tables or match reports.
- No production API URL is configured and no authenticated browser/Telegram request has been verified. Do not describe the deployed game as cloud-connected yet.

## Not yet production-ready

- A dedicated database and restricted runtime database credentials.
- `FD_TELEGRAM_BOT_TOKEN` configured as a backend-only secret.
- API hosting, frontend API routing, exact production CORS origin and authenticated browser/Telegram smoke tests.
- Finish cloud client integration for season tables and match reports; then verify create/list/read, time advance, heir persistence, event responses, delayed reactions and succession through a real authenticated browser/Telegram session and page reload.
- Backup/restore, production telemetry and recovery checks.
- Full game-design target: multiple countries/competitions, deeper contracts/transfers, extended family legal system, politics, multi-club holdings and long-running autonomous NPC simulation.

## Release gates

1. Green formatter, Clippy, Rust/WASM, browser-bundle, PostgreSQL integration and release builds on the exact commit.
2. Verify RLS and cross-owner denial tests.
3. Provision a separate database. Do not reuse legacy production DB, secrets or bot token.
4. Configure the Rust Telegram HMAC verifier with a backend-only `FD_TELEGRAM_BOT_TOKEN` secret and restricted runtime role.
5. Deploy the API separately from the static frontend; verify health/readiness and exact CORS.
6. Configure `SHERLOCK_DYNASTY_API_URL` in the frontend build and verify the cloud panel against the deployed API, including event response and delayed reaction after time advances; do not claim the existing club/squad UI is server-backed.
7. Confirm authenticated create/save/reload, idempotent commands, calendar, event choices, ledger balance, event causality and succession; then verify season/match reports before calling the mode production-ready.

A successful code build or disposable PostgreSQL test does not prove the public production game is deployed.
