# Sherlock Scholes legacy parity matrix

Last reconciled: 2026-12-06. Repositories: `Aloews/sherlock-scholes-` (legacy source) and `Aloews/Sherlock` (Rust target). This matrix distinguishes code present from a production-ready replacement. A provider client or passing unit test is not runtime parity.

## Core profile and forecast domains

| Legacy source / contract | Rust target in this branch | What is implemented | Still required before replacing legacy job |
|---|---|---|---|
| `docs/profile_backfill_queue.py`; RPCs `claim_profile_backfill_jobs`, `finish_profile_backfill_job`, `enqueue_profile_backfill_jobs` | `crates/api/src/profile_backfill.rs`; `crates/api/src/supabase.rs` | Real PostgREST adapter; leased DB claims; bounded batches; distinct retry/no-data/failure semantics; RPC finish and result counters | Scheduler/lease watchdog; retry/recovery integration tests; production read-after-write run |
| `docs/cards_photo_from_qid.py`; `docs/cards_photo_transfermarkt.py` | `profile_backfill::run_photo_qid`, `run_photo_tm` | Queue-backed image retrieval, placeholder rejection, image MIME/reachability check, fill-if-empty update, read-after-write; Transfermarkt cooldown errors stay retryable via finish RPC | Runtime source probes, candidate identity and race tests, worker schedule |
| `docs/profile_backfill_queue.py` task `photo_sw`; `docs/soccerwiki_players.py` | `profile_backfill::run_photo_sw` | Requires an existing linked SoccerWiki identity, checks name/birth-date mismatch, restricts image host, verifies bytes, writes only through photo guard | Extend regression corpus for transliteration/aliases; runtime parity run |
| `docs/soccerwiki_squads.py`; `docs/soccerwiki_players.py`; `docs/soccerwiki_link_refresh.py` | `profile_backfill::refresh_soccerwiki_country`, `refresh_soccerwiki_player_details` | Real provider fetches, per-country bounded roster refresh, freshness skip, real `apply_soccerwiki_squad` / `apply_soccerwiki_details` RPCs, ordered club resolution/link/rating refresh | World-wide country cursor/resume, manager collector, stale detail refresh, retries/page artifacts, scheduled execution |
| `docs/players_stats_transfermarkt.py`; `apply_player_season_stats` | `profile_backfill::run_season_stats` | Validated match-level TMAPI season/competition/club aggregate, transactional RPC write, read-after-write | Preserve unknown start/substitution flags and full replacement semantics; TM directory upsert; live stats reconciliation |
| `docs/players_market_value_transfermarkt.py`; `apply_card_market_values` | `market_value::refresh_market_values`; `POST /api/v1/internal/collectors/transfermarkt/market-values` | Dated TMAPI values only; no-value preserves current value but advances checked timestamp; invalid/transient responses do not advance checkpoint; high-value priority + stale-first rotation; batches of 25; read-after-write | Schedule trigger, source smoke checks, independent verification of price/date against TM profiles |
| `docs/players_transfers_transfermarkt.py`; `docs/players_stats_transfermarkt.py` | No complete Rust equivalent yet | Transfermarkt provider client covers market-value history, season stats and portrait | Transfer history, player passport bulk endpoint, club/competition dictionaries and stats provenance |
| `docs/clubs_crests_transfermarkt.py`; `docs/clubs_roster_transfermarkt.py`; `docs/clubs_transfermarkt_id_wikidata.py` | No complete Rust equivalent yet | Wikidata entity model reads P154 logo filename; SoccerWiki squads are collected separately | TM club ID bridge, club crest image verification, club squads and persistence |
| `docs/cards_wikidata_ids.py`; `docs/cards_photo_from_qid.py`; `football_scraper/scraper/wikidata.py` | `providers/wikidata.rs`; `profile_backfill::run_photo_qid` | QID entity reads, P106 footballer guard, P2446 TM ID, P18/P154, labels/sitelinks, deprecated-claim filtering, Commons image write | DB-wide QID resolution/enrichment batches, P27→P297 country resolution, conflict audit, QID resolver checkpoint |
| `football_scraper/forecast_pipeline.py`; `forecast_winner.py`; `calibration.py`; `FORECAST_LOGIC.md` | `crates/football-data/src/forecast.rs`; `crates/api/src/forecast_pipeline.rs` | Chronological 60/20/20 training/test, matching ridge and venue model, model-specific confidence/expected-goals, Platt calibration with Brier baseline, grade RPC, immutable create-only upcoming picks, model upsert + reload verification | Backfilled historical test predictions; calibration integration fixtures; independent model comparison; scheduler and UI read path |
| `forecast_duel.py`; duel/backtest tables | Partial: forecast model stores held-out accuracy report | Rust report persists train/validation/test sample counts and accuracy against baseline | Full duel comparison/reporting, MAE/coverage, historical immutable backfills, settlement/virtual bankroll, backtest parity |
| `docs/cards_photo_transfermarkt.py`, Transfermarkt source policies | `providers/transfermarkt.rs` | Regional portrait fallback, challenge detection, HTTP 403/429/202-empty/transient distinction, image host validation | Live profile verification and retry-rate guard under actual production traffic |

## Live Edge Functions

All 14 listed functions were read from the connected Supabase project on 2026-12-06. They remain ACTIVE in production. "Rust status" means implementation in the Rust branch, not that production traffic has moved.

| Live Edge Function | Responsibility | Rust parity status |
|---|---|---|
| `football-fixtures` v28 | Scheduled Odds API fixture ingestion, team/competition normalization and budget accounting | `football_ingestion::refresh_fixtures`; `/api/v1/internal/collectors/fixtures` (`action=events`) |
| `football-scores-espn` v4 | ESPN live scores and score/result refresh | `espn_ingestion::refresh_club_scores`; `/api/v1/internal/collectors/espn/club-scores` |
| `football-national` v3 | National-team fixtures and results | `espn_ingestion::refresh_national`; `/api/v1/internal/collectors/espn/national-fixtures` |
| `football-odds` v7 | Quota-aware odds retrieval, market normalization, internal-only storage | `odds_ingestion::collect_odds`; `/api/v1/internal/collectors/odds` |
| `football-digest` v36 | RSS/Atom, ESPN news/video digest and content jobs | `digest_collector::collect`; `/api/v1/internal/digest/collect` |
| `digest-summary` v26 | Digest summarization/local-AI queue handoff | `digest_summary::request_digest_summary`; `/api/v1/internal/digest/summary` |
| `smart-deck-builder` v21 | Intent parsing, card/player discovery, City Football/historical paths, recovery/quota | `smart_deck_builder::build_smart_deck`; `/api/v1/internal/smart-deck/build` — Telegram validation, per-player quota, canonical catalogue filters, historical club/era selection, local job enqueue/poll/recovery, owner-scoped polling and active-card revalidation | First Rust vertical slice; CityFootball import and full Wikidata discovery/upsert parity remain outstanding |
| `smart-deck-editorial` v4 | Deck editorial generation/cache and local-AI jobs | `smart_deck_editorial::request_editorial`; `/api/v1/internal/smart-deck/editorial` |
| `assistant-bot` v28 | Private Telegram owner assistant, model fallback and repo-aware flows | Not yet ported |
| `tg-pay` v38 | Telegram Stars payments, webhook validation, subscription grant, quiz flow | Not yet ported |
| `live-streams` v20 | Official channel/live stream discovery and digest source use | Not yet ported |
| `livekit-token` v38 | Voice-provider token issuance (LiveKit/Daily/Agora) | Not yet ported |
| `amateur-logo` v4 | Telegram-authenticated logo upload/generation and ownership RPC | `amateur_logo::upload_amateur_logo`; `/api/v1/internal/amateur/logo` — HMAC validated via DB, owner preflight before upload, content signature and size checks, `amateur_set_logo` final CAS-like ownership check |
| `product-factory-llm-proxy` v3 | Factory-only Anthropic proxy with GitHub-owner authorization | Not a Sherlock football runtime function |

## Scheduled workflows and background workers

| Legacy workflow | Cadence | Rust branch status |
|---|---|---|
| `soccerwiki-roster-refresh` | Daily 00:10 UTC; squads and details, serialized | Worker handlers exist; world-wide resumable schedule not wired |
| `profile-backfill-queue` | Every 4 hours at :17, plus after roster refresh | Rust API batch handler exists; schedule and lease recovery not wired |
| `player-profile-data` | 03:00, 11:00, 19:00 UTC | No unified Rust scheduler; source worker subpaths are partial |
| `player-market-value-refresh` | Daily 07:00 UTC | Rust batch handler exists; schedule and source guard workflow not wired |
| `player-stats` | Daily 04:40 UTC | Seasonal stats handler exists; per-match stats refresh/checkpoint not ported |
| `espn-results-refresh` | Daily 04:00 UTC | Not ported |
| `forecast` | Daily 05:40 UTC | Forecast cycle handler exists; scheduler not wired |
| `multimarket-odds-collection` | Daily 07:20 UTC | Not ported |
| `local-ai-queue-worker` | Every 5 minutes | Not ported |

## Current internal Rust API surface

All internal routes below require the server-side `x-sherlock-internal-token`. Supabase writes additionally require the API service's server-side secret key.

| Route | Purpose | Batch bound |
|---|---|---:|
| `POST /api/v1/internal/profile-backfill/process` | Claim/process/finish QID, TM portrait, SoccerWiki portrait, season-stat jobs | 1–20 |
| `POST /api/v1/internal/collectors/soccerwiki/countries/{code}/squads` | Refresh stale squads in one country and relink/rate cards | 1–100 |
| `POST /api/v1/internal/collectors/soccerwiki/player-details` | Fill unread SoccerWiki details | 1–50 |
| `POST /api/v1/internal/collectors/transfermarkt/market-values` | Dated market-value history with safe source-date RPC | 1–1200 |
| `POST /api/v1/internal/forecasts/cycle` | Optional model training, grading, calibration, upcoming picks | 1–100 |
| `POST /api/v1/internal/forecasts/train-evaluate` | Stateless train/evaluate contract for supplied historical rows | Body bounded by caller |
| `POST /api/v1/internal/collectors/fixtures` | The Odds API zero-cost fixture schedule or quota-aware scores (events/scores action) | Competition catalogue is static, one league at a time |
| `POST /api/v1/internal/collectors/espn/club-scores` | ESPN club score refresh and alias-aware DB match | Active competitions from DB |
| `POST /api/v1/internal/collectors/espn/national-fixtures` | National calendar or short-window score refresh | DB-managed league catalogue |
| `POST /api/v1/internal/collectors/odds` | Reserve/collect/finalize multi-market odds; prices stay internal | Daily market rotation per sport |
| `POST /api/v1/internal/digest/collect` | Dynamic RSS/Atom, ESPN News, YouTube, Rutube and VK collection | Dynamic source list in DB |
| `POST /api/v1/internal/digest/summary` | Cache lookup and local digest-summary job enqueue | 8 topics, last 24h / results 48h |
| `POST /api/v1/internal/smart-deck/editorial` | Validate canonical deck facts and enqueue local editorial job | At most 5 candidates / 128 cards |
| `POST /api/v1/internal/smart-deck/build` | Telegram-authenticated build/poll with catalogue-backed candidates and historical-club fallback | 3–100 cards; owner-scoped jobs |
| `POST /api/v1/internal/amateur/logo` | Telegram-signed, owner-only PNG/JPEG/WebP logo upload to public bucket | 256 KiB maximum |

## Acceptance and release boundary

- CI must pass on the exact PR head SHA after every Rust change.
- Provider errors, 404/valid no-data, parse/layout failures and write/read-after-write mismatches must remain separate states.
- Every production write must use the existing transactional RPC contract and then verify the row/checkpoint from PostgREST.
- Current production Edge Functions and schedules remain the active runtime until a scheduler, runtime secret configuration, source parity tests, DB integration tests, API/browser journeys and rollback are verified.
- No production switch, destructive migration or Edge Function replacement is included in this branch.
