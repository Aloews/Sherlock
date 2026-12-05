# Sherlock Scholes — project map

## Product north star

Complete the Sherlock Scholes football product in the existing Rust repository. The active product is a real-world football data and experience platform: player dossiers, clubs and squads, competitions, fixtures and results, statistics, ratings, transfers, forecasts, fantasy, news/digests, smart decks, Alias, Telegram experiences and the separate fictional Football Dynasty mode.

The legacy repository Aloews/sherlock-scholes- is a read-only reference for existing product behavior, proven collectors, SQL/RPC semantics, database schema, source priority, schedules and API contracts. The Rust repository Aloews/Sherlock is the only implementation target. Do not create a second rewrite.

Historical world simulation code remains isolated as a prototype. It must not preempt football product parity or redefine the product's north star.

## Architecture boundaries

- sherlock-football-data: pure parsing, provider clients, provenance-aware football types and forecast mathematics.
- sherlock-api: authenticated HTTP boundary, persistence adapters, workers and scheduled execution.
- sherlock-web: presentation and user interactions; no provider secrets or domain rules in WASM.
- sherlock-game-core: Alias rules.
- sherlock-dynasty-core: fictional Football Dynasty rules. Never mix fictional simulation records with real-world football data.
- PostgreSQL/Supabase: source of truth for accounts, cards, provider snapshots, profile jobs, fixtures, forecasts and user-owned data.
- Legacy Supabase Edge Functions are migration inputs. Each function must be ported to Rust or documented as a retained external integration with explicit reason and contract.

## Source and data integrity rules

1. Preserve provider identity, source timestamp, retrieval timestamp and provenance.
2. Distinguish no data, not yet fetched, transient source error, parse/schema error, stale data and confirmed value.
3. Never turn missing values into zero.
4. Never overwrite a non-empty user/editorially verified photo with a blank, placeholder or lower-priority source.
5. Wikidata external IDs are resolved through entity claims (including P2446 for Transfermarkt), not guessed by name. Candidate player entities must pass the P106 footballer guard.
6. SoccerWiki squads are collected per country/club first; player detail pages are a distinct, rate-limited pass.
7. Transfermarkt match-level performance records are aggregated by actual season, competition and club IDs. A competition aggregate must not be relabelled as a season.
8. Forecast features must be available before kick-off. Training/evaluation is chronological; predictions are immutable after creation. Raw model margins are not probabilities. Only independently evaluated calibration may be displayed as probability.
9. Queue claims must be leased, fair across task types, idempotent and finished only after read-after-write verification.
10. No legacy production secrets or destructive migrations in this repository.

See [the live Supabase Edge Function and database inventory](EDGE_FUNCTION_INVENTORY.md) for deployed versions, auth modes, source environment references and the 2026-12-05 production backlog snapshot.

## Current Rust migration slice

The migration branch adds:
- SoccerWiki parsers/client for countries, clubs, seven-column squad rows and labeled player details.
- Transfermarkt TMAPI parsing for dated market values and match-level season statistics, plus a guarded profile portrait parser.
- Wikidata entity/claim reader for footballer verification, language-edition links, P2446, P18/P154 and citizenship claims.
- A pure H/D/A ridge model plus interpretable venue-form model using chronological 60/20/20 evaluation windows.
- Internal Axum endpoints for source checks, provider reads, model train/evaluate and Juice design generation proxy, all behind SHERLOCK_INTERNAL_TOKEN.
- Warm paper/editorial client styling with original inline illustration, natural texture, restrained ink/olive/terracotta palette and responsive layout.

These are provider adapters and an initial domain slice. They are not yet a complete production ingestion pipeline. PostgreSQL persistence, leased queue execution, calibration, prediction grading/settlement, real scheduled collection, and full frontend parity remain release blockers until built and verified.

## Delivery sequence

### P0 — source inventory and contracts
- [x] Inventory the legacy source tree and identify collectors, Edge Functions, workflows and forecast pipeline.
- [ ] Machine-readable full parity matrix: each route/function/RPC/table/policy/job → Rust replacement, contract and test evidence.
- [ ] Reconcile the deployed Supabase schema and API contracts without applying production changes.

### P1 — provider data plane
- [x] Pure SoccerWiki country/club/squad/profile parsing and polite HTTP client.
- [x] Transfermarkt dated market-value, seasonal-stat aggregation and portrait parsing.
- [x] Wikidata claims, P106 guard, P2446, P18/P154, country and sitelinks.
- [ ] Persistent QID resolution and external-ID upsert with unique-conflict reporting.
- [ ] SoccerWiki full-country roster crawl with durable cursor/checkpoint, retry classification, detail enrichment and safe linking RPCs.
- [ ] Transfermarkt photo, market value, stats and transfer-history workers with batch transactions and read-after-write checks.
- [ ] Profile-backfill queue: enqueue, fair leased claims, per-provider handling, succeeded/no_data/retry/terminal failure, lease recovery.

### P2 — forecasts and match data
- [x] Pure chronological H/D/A model prototype (60/20/20; validation-only hyperparameter selection).
- [ ] Port Platt calibration and Brier/log-loss reporting; never label raw margins as probabilities.
- [ ] Persist model version/parameters, immutable predictions, prediction history and pre-kickoff feature snapshots.
- [ ] Grade forecasts against authoritative completed scores; idempotent virtual settlement and audit ledger.
- [ ] Port fixtures, score providers, competition/team mappings, odds, standings and all source refresh schedules.
- [ ] Verify temporal-leakage guards and exact historical backtests against the old pipeline.

### P3 — remaining legacy product capabilities
- [ ] Port every Supabase Edge Function: football-fixtures, football-scores-espn, football-national, football-odds, football-digest, digest-summary, smart-deck-builder, smart-deck-editorial, assistant-bot, tg-pay, livekit-token, amateur-logo, plus any functions discovered in the full inventory.
- [ ] Port scheduled GitHub Actions/collector jobs to Rust jobs or document and verify a retained external integration.
- [ ] Player/club screens, comparison, statistics, news, fantasy, smart decks, social/rooms, auth/session restoration and Telegram journeys.
- [ ] Preserve RLS ownership, role boundaries, idempotency, job leases, quota controls, attribution and retry semantics.

### P4 — release verification
- [ ] Rust fmt/clippy/tests and WebAssembly/browser build on exact candidate SHA.
- [ ] Disposable PostgreSQL migration and integration tests; production database untouched.
- [ ] Live source smoke tests with response metadata and respectful request rates.
- [ ] API authorization, RLS/advisor review, tenant/owner isolation and secrets scan.
- [ ] Browser end-to-end journeys, database write → reload, error/empty states, retry/recovery.
- [ ] Independent review and rollback/release evidence before any production switch.

## Engineering policy

Every vertical slice must include typed contracts, deterministic/pure tests where possible, integration tests against disposable infrastructure, explicit provider provenance, failure classification, and an exact-SHA CI result. Never report a feature as complete because its route, parser, plan, commit, mock, or CI-only compile exists.
