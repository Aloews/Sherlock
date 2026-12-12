# Project MAP — Sherlock Historical World Simulation

## North-star outcome

Deliver a persistent, inspectable simulation of human civilization in which ecology, geography, population, knowledge, production, trade, finance, organizations, power, dynasties, culture and historical memory interact over generations. Football is a specialized optional sector, not the product's organizing principle.

Authoritative concept: [PRODUCT_CONCEPT.md](PRODUCT_CONCEPT.md).

## Current repository reality (2026-12-04)

The repository is a Rust-first rebuild of the historical world simulation. The historical world domain is the product north star; football is a specialized optional sector.

- The world-core crate contains deterministic tick advancement, canonical geographic locations with integer microdegree coordinates, location-owned resource deposits, settlement-to-location links, once-per-location resource regeneration, atomic resource extraction, food production/consumption, inventories, integer treasury balances and atomic bilateral trade.
- The Axum API is no longer only a health endpoint: it has a PostgreSQL-backed world API, snapshot storage, causal event records, idempotent commands and replay verification. The durable API slice is exercised against PostgreSQL 17 in CI.
- The world API currently uses one configured Bearer operator identity. Multi-user identity, tenant provisioning, per-user UI access and deployment of a separate historical-world database are not complete.
- The Leptos/WASM client still primarily hosts the local Alias and Football Dynasty experiences. There is not yet a world-creation/inspection client.
- The Football Dynasty service is a separate fictional campaign engine and database/API. It must not be confused with real-world football facts or the historical world simulation.
- The News page is an attributed football RSS feed. It is not a historical source/evidence archive.

The durable API slice is real backend functionality, but it does not yet satisfy the first playable world milestone. Geographic resource locations, households/population cohorts, labor, production sites, transport/logistics, explicit multi-scale calendar, historical evidence imports, a secure end-user identity flow and a usable world UI remain unimplemented.

## Current world-engine implementation status

### Implemented in the current Rust branch (verify exact-head CI before claiming release acceptance)

- The world-core crate provides deterministic tick advancement with stable BTreeMap ordering.
- Settlement founding, production, consumption, resource regeneration, tick advancement and bilateral trade produce domain events.
- Failed ticks and trades are atomic in the domain model. Trade uses integer minor currency units and validates treasury/inventory before committing.
- The Axum API persists world snapshots, ordered event records and command receipts in the dedicated sherlock_world schema.
- The initial API supports 2–12 settlements per world, owner-scoped (currently configured operator principal) list/read, one-tick advance, bilateral trade, event inspection and deterministic command replay verification.
- Every mutation is transactional and idempotent. A repeated key/payload returns the stored receipt; a different payload under the same key returns conflict.
- PostgreSQL integration CI verifies world creation, tick, trade, persisted event metadata, idempotency, replay equality, unauthorized access rejection and reload via a separate connection pool.

### Explicitly not accepted yet

- The owner identity is a configured operator token, not a finished multi-user identity/tenant model.
- No separate historical-world production database or world API deployment has been provisioned.
- The browser has no historical-world creation, observer, inspector or intervention experience.
- Household structures, demographic cohorts, labor, production sites, transport/logistics, market-clearing prices, multi-calendar scheduler and environment feedback remain unimplemented.
- Historical evidence/provenance is currently marked as generated simulation provenance. No real historical facts have been imported or source-attributed in the world engine.
- The first milestone is not accepted until the missing domain layers, secure identity, UI loop and independent end-to-end runtime evidence are complete.
## Product boundaries

- The world engine is the source of truth for simulated state.
- Domain modules own rules, not UI components.
- Historical evidence is stored separately from generated simulation state.
- Football/real-world football data is a bounded specialized domain; it must not contaminate the universal economy, identity, time, resource or event abstractions.
- Legacy Sherlock Scholes compatibility work is a migration/adapter concern, not the core of the new simulation.
- Never alter the legacy production app/database as part of this rebuild without explicit release authorization.

## Execution order

### W0 — Foundations
- [ ] Establish domain glossary and units (time, money, quantity, energy, population).
- [ ] Define stable IDs, world identity, calendar, time scale and deterministic RNG.
- [ ] Define versioned event envelope, command model, event ordering and replay semantics.
- [ ] Define provenance/evidence types: source fact, derived estimate, assumption, generated outcome, disputed claim.
- [ ] Define snapshot, event log, entity history and persistence contracts.
- [ ] Add invariant/property-test harness and small deterministic reference world.

### W1 — First playable systemic vertical slice
- [x] Model canonical geography/resource locations, location-owned resource stocks/flows, settlement links and once-per-tick resource regeneration.
- [ ] Model settlements and population cohorts with household-level demography.
- [ ] Model households, labor, production sites, goods, inventories, transport and trade.
- [ ] Model treasury, ledger and prices with explicit accounting invariants.
- [ ] Advance multiple ticks and generations; inspect causes and replay from seed.
- [ ] Persist/reload a world through PostgreSQL; no browser-only save as authoritative state.

### W2 — Economic institutions
- [ ] Firms, banks, ownership, capital, credit, collateral, debt, interest and defaults.
- [ ] Investment, productivity, wages, taxes, public goods and distribution.
- [ ] Financial fragility, bubbles, contagion and crisis as emergent behavior.
- [ ] Auditable balance sheets and transaction ledger.

### W3 — Power and institutions
- [ ] States, laws, courts, enforcement, legitimacy, political coalitions and diplomacy.
- [ ] Institutional capture, corruption, conflict, regulation and public finance.
- [ ] Feedback between wealth, power, trust and institutions.

### W4 — Generational society and memory
- [ ] People, households, families, dynasties, inheritance and succession.
- [ ] Education, skills, reputation, social mobility and networks.
- [ ] Culture, identity, myths, narratives, media and expectations.
- [ ] Archives, historical memory, institutional learning and knowledge loss.

### W5 — Technology, environment and sectors
- [ ] Research, invention, diffusion, infrastructure and energy transitions.
- [ ] Climate/ecological feedback, resource depletion and restoration.
- [ ] Plug-in specialized sectors; football is one example, not a privileged core.

### W6 — Product experience
- [ ] Scenario creation and world selection.
- [ ] Observe/investigate/intervene loop and meaningful player agency.
- [ ] Causal-chain explorer, entity histories, ledgers and evidence browser.
- [ ] Save/restore, resilience, accessibility, responsive web/mobile UX.

## Engineering gates

For every vertical slice:
1. Define acceptance criteria before implementation.
2. Inspect existing implementation and preserve only reusable, compatible components.
3. Add domain logic behind typed interfaces; no business rules in UI.
4. Test invariants, edge cases, deterministic replay and persistence.
5. Run format, lint, unit, integration and browser tests on the exact candidate SHA.
6. Inspect CI results and runtime evidence; fix failures before merge.
7. Record evidence, limitations and next executable tasks here.

## First milestone definition

A small world can be created with a fixed seed; it contains resource-bearing locations, at least two settlements, population, production, inventories, trade and a treasury. The world advances through explicit ticks. Each mutation is explained by a versioned event with actor, cause, affected entities, time and provenance. Replaying the same seed and commands reproduces the same result. Snapshot persistence and reload preserve state and history. Tests verify resource non-negativity, ledger balance, inventory accounting and deterministic replay.

Do not expand into dynasties, politics, culture or football until this vertical slice is correct and observable.
