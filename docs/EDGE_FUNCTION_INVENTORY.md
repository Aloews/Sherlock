# Live Supabase Edge Function inventory

Project: `konoavrduynecxblqfvq` (ACTIVE_HEALTHY, eu-central-1).
Inspected: 2026-12-05. All 14 functions below are ACTIVE. This list was read from the connected Supabase project, not inferred from the legacy Git repository.

## Deployed functions

Environment variable names below are references found in function source code. They are not secret values and do not prove that a value is currently configured. `verify_jwt` is the deployed gateway setting.

| Function | Version | verify_jwt | Source/runtime responsibility | Environment references |
|---|---:|:---:|---|---|
| `football-fixtures` | 28 | true | Pull fixture schedules, normalize external competitions/teams, write fixtures and use odds data as configured | `ODDS_API_KEY`, `SUPABASE_URL`, `SUPABASE_SERVICE_ROLE_KEY` |
| `football-scores-espn` | 4 | true | ESPN score/result refresh | `SUPABASE_URL`, `SUPABASE_SERVICE_ROLE_KEY` |
| `football-national` | 3 | true | National-team fixtures/data | `SUPABASE_URL`, `SUPABASE_SERVICE_ROLE_KEY` |
| `football-odds` | 7 | true | Odds retrieval, market normalization and quota-aware storage; has helper `markets.ts` | `ODDS_API_KEY`, `SUPABASE_URL`, `SUPABASE_SERVICE_ROLE_KEY`, `ODDS_MARKETS`, `ODDS_REGION` |
| `football-digest` | 36 | true | News/video digest collection and content orchestration | `SUPABASE_URL`, `SUPABASE_SERVICE_ROLE_KEY`, `YOUTUBE_API_KEY`, `VK_SERVICE_TOKEN` |
| `digest-summary` | 26 | true | Digest summary and local-AI job handoff | `SUPABASE_URL`, `SUPABASE_SERVICE_ROLE_KEY` |
| `smart-deck-builder` | 21 | false | Intent parsing, card/player discovery, City Football/historical paths, recovery and local-AI job scheduling; 5 helper modules | `SUPABASE_URL`, `SUPABASE_SERVICE_ROLE_KEY` |
| `smart-deck-editorial` | 4 | true | Editorial deck descriptions from cards/news/cache and local-AI jobs | `SUPABASE_URL`, `SUPABASE_SERVICE_ROLE_KEY` |
| `assistant-bot` | 28 | false | Telegram assistant, LLM fallback/routing and repository-aware flows | `ASSISTANT_BOT_TOKEN`, `ANTHROPIC_API_KEY`, `GEMINI_API_KEY`, `SUPABASE_URL`, `SUPABASE_SERVICE_ROLE_KEY`, `SUPABASE_ANON_KEY`, `GEMINI_MODEL`, `ASSISTANT_REPO`, `ASSISTANT_BRANCH` |
| `tg-pay` | 38 | false | Telegram webhook, Stars payment and subscription handling; has helper `rich-quiz.ts` | `TELEGRAM_BOT_TOKEN`, `TG_WEBHOOK_SECRET`, `PAY_WEBHOOK_SECRET`, `SUPABASE_URL`, `SUPABASE_SERVICE_ROLE_KEY`, `PRO_PRICE_STARS`, `APP_URL` |
| `live-streams` | 20 | true | Live stream and digest source discovery; has helper `verdict.ts` | `SUPABASE_URL`, `SUPABASE_SERVICE_ROLE_KEY`, `YOUTUBE_API_KEY` |
| `livekit-token` | 38 | false | Room voice provider token issuance (LiveKit/Daily/Agora) | `VOICE_PROVIDER`, `LIVEKIT_API_KEY`, `LIVEKIT_API_SECRET`, `DAILY_API_KEY`, `DAILY_DOMAIN`, `AGORA_APP_ID`, `AGORA_APP_CERTIFICATE`, `SUPABASE_URL`, `SUPABASE_SERVICE_ROLE_KEY` |
| `amateur-logo` | 4 | true | Amateur club logo resolution/generation path | `SUPABASE_URL`, `SUPABASE_SERVICE_ROLE_KEY` |
| `product-factory-llm-proxy` | 3 | false | LLM proxy for the product factory | `ANTHROPIC_API_KEY` |

This is a live deployment inventory, not a claim that each function has passed a fresh runtime smoke test. Never copy a service-role key, Telegram secret, LLM key or voice-provider secret into the Rust client.

## Live database snapshot

Exact counts queried on 2026-12-05 from the connected production database:

| Table / cohort | Rows |
|---|---:|
| Active player and woman cards | 25,969 |
| `soccerwiki_club` | 4,468 |
| `soccerwiki_player` | 77,199 |
| `profile_backfill_jobs` | 26,207 |
| `player_season_stat` | 894,337 |
| `fixtures` | 3,094 |
| `forecast_pick` | 4,710 |
| `fixture_odds` | 84,707 |
| `fixture_market_quotes` | 149,382 |

### Profile-backfill state

The 26,207 jobs currently divide into 15,097 succeeded, 6,782 pending, 3,313 no_data, 1,013 failed and 2 running. The pending queue is not evidence that a worker is presently processing it.

The failed Transfermarkt photo jobs contain repeated source transport outcomes including 955 empty HTTP 202 responses and 48 HTTP 403 responses in the inspected grouped error records. Some `no_data` rows contain large HTTP 200 HTML responses which did not yield a verified portrait. A valid empty profile, a CloudFront/anti-bot response, an empty transport response and a parser/layout change must not collapse into one terminal `no_data` result.

SoccerWiki has 77,199 player rows: 20,570 linked rows whose detail page has been read, 5,831 unlinked rows whose detail page has been read, and 50,798 unlinked rows with no detail read recorded. The unlinked total is 56,629. This is a material profile-enrichment/linking backlog, not a cosmetic missing-field issue.

## Migration decisions

1. Preserve the active Edge Functions during the Rust transition. They are the live fallback until the Rust replacements pass API/database/browser parity and a release switch is explicitly authorized.
2. Port each function independently behind a stable compatibility contract; preserve the current JWT mode and implement explicit application-level auth where `verify_jwt=false`.
3. Port the scheduled invocations that call these functions as well as the handlers. An endpoint without a real scheduler/worker does not replace an Edge Function's operational behavior.
4. Keep secrets in the API/runtime secret store. The Edge Function source scan above does not show a `JUICE_API_KEY` reference; the Rust API proxy reads that key server-side. The connected tools do not expose secret values, so actual runtime presence still requires a server-side health check.
5. The Rust API must expose Juice generation status and HTML retrieval without leaking the bearer key. Juice's official API contract is documented at https://tryjuice.ai/platform/docs/generations and its quick start at https://tryjuice.ai/platform/docs/quick-start.
6. Do not remove any live function or alter production schema as part of this port until replacement behavior, RLS and rollback are verified.

## Existing scheduled collectors and workers

The legacy automation is split between active Supabase pg_cron jobs and GitHub Actions. A read-only `cron.job` inspection found 28 active Postgres-scheduled jobs; none directly runs the profile-backfill worker. The profile queue is scheduled by GitHub Actions and must be retained or migrated with equivalent semantics.

| GitHub workflow | UTC schedule | Role |
|---|---|---|
| `soccerwiki-roster-refresh` | `10 0 * * *` | Daily SoccerWiki squad crawl (70-minute bound) followed by player detail crawl (30-minute bound); concurrency serialized |
| `profile-backfill-queue` | `17 */4 * * *` | Enqueue gaps and process bounded profile jobs; also triggered on completion of SoccerWiki roster refresh |
| `player-profile-data` | `0 11 * * *`, `0 3,19 * * *` | Source parser tests, SoccerWiki link/rating/photo work, Transfermarkt stats and player-photo pipeline |
| `player-market-value-refresh` | `0 7 * * *` | Dated Transfermarkt market value and youth market watch |
| `player-stats` | `40 4 * * *` | Per-match player statistics |
| `espn-results-refresh` | `0 4 * * *` | Independent ESPN score/stat refresh |
| `forecast` | `40 5 * * *` | Forecast training/picking/evaluation cycle |
| `multimarket-odds-collection` | `20 7 * * *` | Daily quota-guarded odds collection through `football-odds` |
| `local-ai-queue-worker` | `*/5 * * * *` | Local AI content/deck job worker |

The profile-backfill queue's successful GitHub Actions run at 2026-12-05 08:33 UTC completed its bounded batch. The current `player-profile-data` scheduled run at 2026-12-05 11:27 UTC had passed all source parser/regression tests and completed its SoccerWiki link/rating and player-detail-photo steps; its verified photo backfill step was still running when inspected. This is separate from the Rust PR CI status.


## Transfermarkt profile queue hotfix (2026-12-05)

Applied additive migrations:
- `20261205134153_profile_backfill_transfermarkt_circuit_breaker`
- `20261205134257_profile_backfill_circuit_cooldown_guard`
- `20261205135005_profile_backfill_retry_provider_failures`

The live provider circuit is paused until **2026-12-06 01:42:57 UTC**. New `photo_tm` claims are suppressed while the circuit is open; other source task types remain eligible. Already leased jobs do not extend an existing cooldown. After the cooldown expires, the claim RPC allows at most one Transfermarkt probe in each claim batch; a valid profile shell resets the circuit even when that individual player has no portrait. HTTP 403/429, empty 202, 5xx, challenge pages, and transient transport failures keep the job retryable and extend the circuit only after the current cooldown has elapsed.

A separate migration preserved all 1,009 exhausted job errors in `provider_previous_error`, increased each job's retry budget by three attempts without resetting its existing attempt counter, and moved them back to `pending` while the circuit was open. Live `photo_tm` queue snapshot: 7,731 pending (including the 1,009 audit-preserved retries), 0 running, 0 failed, 54 no_data, 3,066 succeeded. The pending Transfermarkt jobs cannot run until the cooldown expires.
