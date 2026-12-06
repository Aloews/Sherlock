# Football data migration — implementation status

## Scope and evidence source

Live deployment inventory and exact production row counts: [EDGE_FUNCTION_INVENTORY.md](EDGE_FUNCTION_INVENTORY.md). The connected Supabase project currently exposes 14 active Edge Functions; the inventory records their deployed versions and source-referenced environment variable names.

Source reference: Aloews/sherlock-scholes- (legacy main tree inspected 2026-12-05; 1,302 paths, tree not truncated). Implementation target: Aloews/Sherlock, branch feat/football-data-rust-port.

The old project already contains tested Python collectors and Supabase SQL/RPC logic. This migration must preserve those measured contracts rather than re-invent them from names or UI screenshots.

## Implemented in this branch

| Area | Rust implementation | Current boundary |
|---|---|---|
| Server-side PostgREST | `crates/api/src/supabase.rs` | Server-only API adapter; supports legacy JWT service keys and new `sb_secret_*` keys without sending non-JWT secrets as Bearer |
| Profile backfill | `crates/api/src/profile_backfill.rs` | Claims the existing leased queue, handles `photo_qid`, `photo_tm`, `photo_sw`, `season_stats`, calls the existing finish RPC and keeps transient failures distinct from true no-data |
| SoccerWiki squads | `refresh_soccerwiki_country` | Live country index and squad pages, bounded per-country batches, fresh-club skip, existing transactional squad RPC, then current-club/link/rating RPCs |
| SoccerWiki player details | `refresh_soccerwiki_player_details` | Fetches un-read player detail pages and writes through `apply_soccerwiki_details`; country-by-country resumable global schedule remains to be wired |
| SoccerWiki portraits | `run_photo_sw` | Linked identity, name/birth-date guard, source CDN allowlist, image MIME/reachability, fill-if-empty and read-after-write |
| Transfermarkt portraits | `run_photo_tm` + `TransfermarktClient::portrait` | Regional fallback, source/CDN allowlists, challenge/403/429/empty-202 handling; finish RPC applies the production circuit-breaker semantics |
| Transfermarkt seasonal stats | `run_season_stats` | Match-level performance aggregation by season/competition/club, transactional `apply_player_season_stats`, read-after-write |
| Transfermarkt market value | `crates/api/src/market_value.rs` | Bounded candidate rotation, top-value cohort with 20-hour recheck guard, source-dated values only, valid no-value checkpoint, batched `apply_card_market_values`, read-after-write |
| Transfermarkt transfers / passport / club squads / crests | Not yet ported | Client supports market value, performance and portrait; these other endpoints and their DB refresh semantics remain outstanding |
| Wikidata entity and portrait | `providers/wikidata.rs` + `run_photo_qid` | QID entity reads, P106 footballer guard, deprecated-claim filtering, P2446/P18/P154, labels/sitelinks, Commons image and fill-if-empty |
| Wikidata bulk ID resolver | Partial | Entity lookup and candidate search exist; full card-wide QID resolution, P27→P297 country resolution, batch conflict audit and resumable enrichment remain outstanding |
| Forecast math and persistent cycle | `crates/football-data/src/forecast.rs`; `crates/api/src/forecast_pipeline.rs` | Legacy-compatible ridge + venue model, chronological split, raw confidence, Platt calibration with Brier baseline, grade RPC, model store/reload, create-only upcoming picks with read-after-write |
| Forecast history / duel / settlement | Partial | Live picks can be created and graded; historical backfill, model duel tables, virtual bankroll settlement and complete UI/report parity are outstanding |
| Juice design proxy | API-side generation create/status routes | Server-held key and internal token; runtime endpoint/key presence remains unverified |
| Browser presentation | Leptos/WASM editorial interface | User-requested redundant brand labels and explanatory block removed; preview has not yet been rebuilt at the latest Rust PR head |

All internal collector routes are protected by `x-sherlock-internal-token`. The Edge Functions remain ACTIVE; the Rust handlers have not yet taken over production schedules.
 
## Legacy contracts that must survive

- SoccerWiki: country index → country page → club squad page → individual player detail. Squad row columns are interpreted only when the observed seven-column structure is present. A zero-row parse after successful HTTP response is a parser/schema warning, not silently "no players".
- SoccerWiki photo: accept only canonical CDN image links; reject missing_player.png and spacer placeholders. Birth date is filled only where missing, preserving higher-priority facts.
- Transfermarkt: market value comes from dated TMAPI history/current payload. A valid no-value profile is different from HTTP failure or malformed JSON. Preserve source date; do not stamp today's date onto stale values.
- Transfermarkt performance: aggregate match-level records by provider season ID + competition ID + club ID. Count only records whose participation state is played. Missing fields are not evidence of zero unless the provider contract defines a boolean event.
- Transfermarkt portrait: reject default/dummy images and allow only known image hosts. The legacy pipeline also verifies image reachability and fills only blank card photos.
- Wikidata: use wbgetentities / wbgetclaims (not WDQS SPARQL as primary path due observed rate limiting). Filter deprecated claims. P106 must identify a footballer before accepting a player. P2446 is the Transfermarkt bridge; P18 image; P154 club logo. If multiple P27 values exist, do not guess a single country.
- Forecasting: order by match date and stable team keys. Split strictly by time into train/validation/test (60/20/20). Select ridge lambda and own-model thresholds on validation only. Keep the final test window untouched. A raw score margin is not a probability. Calibrate only on already graded historic predictions and report Brier scores against an appropriate baseline.

## Queue safety hotfix applied to the connected Supabase project (2026-12-05)

Three additive migrations are now in this Rust repository and have been applied to the connected Supabase project:

- `20261205134153_profile_backfill_transfermarkt_circuit_breaker.sql`: provider health table, source-specific claim pause, one Transfermarkt probe per claim batch, and status-aware provider reporting from the existing finish RPC.
- `20261205134257_profile_backfill_circuit_cooldown_guard.sql`: prevents already leased jobs from extending an open cooldown and resets the initial pause to a bounded 12-hour window.
- `20261205135005_profile_backfill_retry_provider_failures.sql`: preserves the old provider error, safely requeues the 1,009 exhausted transient Transfermarkt jobs with three additional attempts, and ensures provider challenge/empty-response outcomes cannot be marked `no_data`.

Live effect at verification: Transfermarkt circuit is open through **2026-12-06 01:42:57 UTC**. The database issues no new `photo_tm` claims during that window. The 1,009 exhausted transient jobs were moved back to `pending` with their original failure text preserved in `provider_previous_error`; existing attempt counters remain at 3 and the retry ceiling is now 6. The current queue snapshot is 7,731 pending, 0 running, 0 failed, 54 `no_data`, and 3,066 succeeded. All 1,009 retry jobs remain dormant until the cooldown expires. No job was falsely marked `no_data`. The no-data jobs remain valid per-player outcomes only when a real profile shell was returned.

The compatibility RPC still serves the currently deployed queue worker. The full long-lived Rust profile-backfill worker and its scheduler remain an outstanding migration item; do not remove the legacy scheduled worker until the Rust worker passes the same tests and read-after-write checks.

## Outstanding blocking implementation

1. **Runtime and schedules**: deploy the Rust API with `SUPABASE_URL`, `SUPABASE_SECRET_KEY` (or legacy server key), and `SHERLOCK_INTERNAL_TOKEN`; add bounded scheduled invocations for profile queue, per-country SoccerWiki crawl, market-value refresh and forecast cycle. These jobs are not yet scheduled by this branch.
2. **Profile completeness**: resumable world-wide SoccerWiki country cursor, manager crawl, re-read stale player detail, translation/alias identity matching, and full queue/lease recovery integration tests.
3. **Transfermarkt completeness**: player passport bulk endpoint, transfer history, club/competition dictionaries, club squads/crests, per-match stats refresh/checkpoints and current-club/transfer reconciliation.
4. **Wikidata completeness**: card-wide resolver/cache and batch enrichment, QID conflict reporting, P27 country batching through P297, and club identity/logo persistence.
5. **Remaining live Edge Functions**: fixture/scores/national/odds ingestion, digest/news/video, smart-deck builder/editorial, live-streams, assistant bot, Telegram payment, LiveKit/voice, amateur-logo, and their authentication/provider secrets.
6. **Release verification**: disposable Postgres integration and RLS/security checks, live provider probes, write/reload/retry evidence, scheduler overlap tests, front-end browser journeys and exact-candidate-SHA CI. No production switch has been made.

## Security / release boundary

Do not deploy the legacy application, copy its secrets into the Rust repository, run destructive SQL, or mutate the legacy production schema as part of this port. Keep JUICE_API_KEY, Supabase service credentials and internal service tokens only in the API/runtime secret store. No service-role key or Juice key may enter Leptos/WASM assets.

A parser, HTTP route, local test, CI pass, or created job is not end-to-end acceptance. Release requires live source requests, disposable Postgres integration, authorization/RLS checks, database write/reload, retry/recovery, browser journeys and exact-candidate-SHA CI.
