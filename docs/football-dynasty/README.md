# Football Dynasty

Football Dynasty is a long-running strategy simulation inside Sherlock. The family dynasty, not one manager's career, is the unit of progression. The design target combines football operations, family succession, finance, rival houses, politics and a persistent causal world.

## Included backend

The separate Rust service in `services/football-dynasty` contains:
- campaign, character, family and succession lifecycle;
- fictional club ownership and balanced opening/journal transactions;
- a bounded campaign calendar and persisted decision inbox;
- fictional competitions, fixtures, deterministic match results, standings and match reports;
- match rosters, goals, substitutions, spatial events and player-match records;
- persistent world incidents, actor knowledge, player responses and delayed reactions;
- PostgreSQL migrations, security policies and PostgreSQL-backed integration tests.

Real-world football catalogue data and the Football Alias game are separate domains. Dynasty data is fictional and isolated in the private `fd` schema.

Read [GDD](GDD.md), [Architecture](ARCHITECTURE.md), [Data Model](DATA_MODEL.md), [Living World](LIVING_WORLD.md), and [Implementation Plan](IMPLEMENTATION_PLAN.md).
## Current client integration

The Leptos client contains a separate cloud campaign panel. It is included in the frontend build only when `SHERLOCK_DYNASTY_API_URL` is set to the API origin, for example `https://api.example.com` (without a trailing slash). The frontend must be opened as a Telegram Mini App; it sends Telegram's signed `initData` to the backend and never sends a browser-supplied owner ID.

The panel currently supports:
- listing campaigns for the authenticated Telegram user;
- creating a campaign with a selectable origin;
- loading a selected campaign from the API;
- advancing the game calendar by one day;
- adding an heir;
- advancing the calendar by one day or a bounded 31-day step;
- listing persisted world incidents and responding to the first club-theft incident with help, report or ignore;
- previewing eligible heirs and executing succession when the founder dies;
- re-reading the campaign and event feed after mutations and on a fresh page load.

The existing club/squad interface still uses local browser storage. The cloud panel does not yet provide season tables or match reports. Production API routing, `FD_ALLOWED_ORIGIN`, `FD_TELEGRAM_BOT_TOKEN`, a dedicated database and authenticated end-to-end verification are not configured yet. A successful frontend build is not evidence that the panel is connected to a live backend.
