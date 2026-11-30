# ADR-001: Separate Rust backend for Football Dynasty

- Status: accepted
- Context: Football Dynasty requires persistent state, deterministic bounded simulation, transactional succession and balanced finance. The Leptos/WebAssembly client must not be authoritative.
- Decision: use one Rust service (Axum, Tokio, SQLx) and a private PostgreSQL `fd` schema. The service is separate from the static client and owns game commands.
- Data boundary: use a new dedicated database. Do not reuse the earlier Sherlock Scholes production database, secrets or bot credentials.
- Identity: validate Telegram Mini App initData server-side with Telegram's HMAC-SHA-256 algorithm in Rust, using `FD_TELEGRAM_BOT_TOKEN` from the backend secret environment. The browser never supplies a user ID; duplicate fields and stale/future auth dates are rejected.
- Rejected alternatives: browser-only authority; public client writes to financial/ownership data; multiple premature microservices; shared legacy production tables.
