# Football data migration — implementation status

## Scope and evidence source

Live deployment inventory and exact production row counts: [EDGE_FUNCTION_INVENTORY.md](EDGE_FUNCTION_INVENTORY.md). The connected Supabase project currently exposes 14 active Edge Functions; the inventory records their deployed versions and source-referenced environment variable names.

Source reference: Aloews/sherlock-scholes- (legacy main tree inspected 2026-12-05; 1,302 paths, tree not truncated). Implementation target: Aloews/Sherlock, branch feat/football-data-rust-port.

The old project already contains tested Python collectors and Supabase SQL/RPC logic. This migration must preserve those measured contracts rather than re-invent them from names or UI screenshots.

## Implemented in this branch

| Area | Rust implementation | Current boundary |
|---|---|---|
| SoccerWiki countries/clubs | HTML parsers + async HTTP client | Fetches source pages; no durable crawl cursor or DB write worker yet |
| SoccerWiki squads | Measured seven-column roster parser, deduplicated PID | Does not yet persist/associate roster rows |
| SoccerWiki player details | Labeled profile fields, birth date, height/weight, foot, nation and image guard | Does not yet run a backfill queue or apply source-priority RPC |
| Transfermarkt market value | TMAPI market-value-history parser with actual date | No DB persistence / refresh schedule yet |
| Transfermarkt seasonal stats | Validated match-level payload aggregation by season/competition/club | No player passport batch lookup, transfer history storage or write queue yet |
| Transfermarkt portrait | Profile-image extraction and host/placeholder allowlist | Reachability/read-after-write and DB fill worker not yet connected |
| Wikidata | Claims, labels, sitelinks, P106 footballer guard, P2446, P18, P154 | Search candidate is validated by occupation; persistent cache/upsert not yet connected |
| Forecast mathematics | H/D/A ridge + interpretable venue model; chronological 60/20/20; held-out metrics | No persistent model registry, prediction creation, grading, calibration, virtual settlement or job schedule yet |
| Juice design proxy | API-side generation create/status routes, with server-held key and internal token | Runtime endpoint/key availability not verified from deployed service |
| Presentation | Ivory paper style system and authored vector football motif | New artwork uses inline vector drawing; no uploaded source photo included |

## Legacy contracts that must survive

- SoccerWiki: country index → country page → club squad page → individual player detail. Squad row columns are interpreted only when the observed seven-column structure is present. A zero-row parse after successful HTTP response is a parser/schema warning, not silently "no players".
- SoccerWiki photo: accept only canonical CDN image links; reject missing_player.png and spacer placeholders. Birth date is filled only where missing, preserving higher-priority facts.
- Transfermarkt: market value comes from dated TMAPI history/current payload. A valid no-value profile is different from HTTP failure or malformed JSON. Preserve source date; do not stamp today's date onto stale values.
- Transfermarkt performance: aggregate match-level records by provider season ID + competition ID + club ID. Count only records whose participation state is played. Missing fields are not evidence of zero unless the provider contract defines a boolean event.
- Transfermarkt portrait: reject default/dummy images and allow only known image hosts. The legacy pipeline also verifies image reachability and fills only blank card photos.
- Wikidata: use wbgetentities / wbgetclaims (not WDQS SPARQL as primary path due observed rate limiting). Filter deprecated claims. P106 must identify a footballer before accepting a player. P2446 is the Transfermarkt bridge; P18 image; P154 club logo. If multiple P27 values exist, do not guess a single country.
- Forecasting: order by match date and stable team keys. Split strictly by time into train/validation/test (60/20/20). Select ridge lambda and own-model thresholds on validation only. Keep the final test window untouched. A raw score margin is not a probability. Calibrate only on already graded historic predictions and report Brier scores against an appropriate baseline.

## Outstanding blocking implementation

1. Database layer and migrations compatible with the new Rust application and the existing Sherlock Supabase project:
   - tables/contracts for provider snapshots, profile backfill jobs, external IDs, season stats, model versions and immutable predictions;
   - safe RPCs for batch upsert, source provenance and photo fill-if-empty;
   - RLS and service-role-only worker functions with explicit grants;
   - migration tests against a disposable database.
2. Persistent collectors:
   - full SoccerWiki crawl with continuation cursor/checkpoints, bounded requests, retry/backoff, failure/no-data distinction;
   - roster linking by exact club-scoped identity and ambiguity guards;
   - profile detail enrichment and safe birthday/photo writes;
   - Transfermarkt passport/market value/stats/transfers/photo refresh, batched provider requests and read-after-write verification;
   - Wikidata QID resolver/cache, P2446 association and unique-conflict reports.
3. Backfill orchestration:
   - enqueue source-specific work; fair leased claims (SKIP LOCKED semantics), no-starvation cursor, bounded attempts;
   - succeeded, no_data, transient retry and terminal failure are distinct;
   - mark succeeded only after database read-after-write verification;
   - recover expired leases and preserve audit evidence.
4. Forecast service:
   - port Platt calibration and evaluation (Brier/log loss), model registry and versioned parameters;
   - pre-kickoff features + odds snapshots, immutable picks, grading and idempotent settlement;
   - chronological backtests and model report endpoints.
5. Port remaining Edge Functions and scheduled workflows, then connect every user-facing page to real Rust APIs and persisted data.

## Security / release boundary

Do not deploy the legacy application, copy its secrets into the Rust repository, run destructive SQL, or mutate the legacy production schema as part of this port. Keep JUICE_API_KEY, Supabase service credentials and internal service tokens only in the API/runtime secret store. No service-role key or Juice key may enter Leptos/WASM assets.

A parser, HTTP route, local test, CI pass, or created job is not end-to-end acceptance. Release requires live source requests, disposable Postgres integration, authorization/RLS checks, database write/reload, retry/recovery, browser journeys and exact-candidate-SHA CI.
