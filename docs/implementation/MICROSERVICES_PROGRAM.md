# Microservices program

This program implements [ADR 0003](../decisions/0003-microservices-architecture.md): microservices, SSR with BFF and SPA, RabbitMQ events, resilience, CQRS, RBAC, API first, pt-BR/en/es-MX internationalization and Kubernetes support. It reuses the library-tools platform services through a git submodule. It runs as a strangler-fig migration: public URLs and existing acceptance suites stay valid throughout.

**Rules for every phase.**
- **Gated pipeline.** The phase ends with `python3 scripts/ci.py --apply-local --device` passing and is committed on its own.
- **Never weaken a guarantee.** A phase that would weaken an existing guarantee (money authority, idempotency, step-up, maker/checker, immutable migrations, synthetic-only) stops and is reported.
- **Expand-only migrations.** Applied migrations stay locked; new ones remain expand-only.
- **No load tests by default.** Capacity is re-measured only on request.

## Target services

| Service | Origin | Owns (schemas) | Notes |
| --- | --- | --- | --- |
| `gateway-service` | library-tools (submodule) | none | Only public entry; routes, rate limits, circuit breakers, localized errors |
| `iam-service` | library-tools, extended | `iam` + Keycloak's own database | OIDC discovery, authorize+PKCE, token, JWKS, end-session; customer, workforce and partner issuers; user, role and recovery administration. Password-grant login stays disabled |
| `notification-service` | library-tools | its own | Email/SMS/WhatsApp through simulated HTTP providers locally; consumes RabbitMQ |
| `configuration-service` | library-tools | its own | Caller-encrypted configuration; ConfigMap/Secret projection in Kubernetes |
| `discovery-service` | library-tools | none (Kubernetes objects) | Service registration and lookup in Kubernetes mode |
| `customer-bff` | from `bank-api` (identity sessions and customer routes) | `identity` (sessions) | Cookie sessions, sealed tokens, CSRF, native bearer mode, query composition |
| `workforce-bff` | from `bank-api` (workforce routes) | `identity` (sessions) | Staff sessions and composition |
| `customer-ssr`, `workforce-ssr` | new (Node, React SSR) | none | Render first HTML from BFF-supplied data; no tokens or cookies |
| `controls-service` | `crates/controls` | `controls` | Entitlements, authorization API, cases, approvals, checks, role grants |
| `onboarding-service` | `crates/journeys` | `journeys` | Applications, journeys, audiences |
| `ledger-service` | `crates/core` | `core` | Accounts, journal, holds, balances, consumer workspace, wealth, savings interest. Only money authority |
| `payments-service` | `crates/payments`, `crates/rails` | `payments` | Intents, rails, routing, ATM, batch, partner-drafted payments |
| `finance-service` | `crates/finance` | `finance` | GL, reconciliation, reporting, periodic finance |
| `documents-service` | `crates/documents` | `documents` | Statements, retention, evidence, data requests |
| `data-service` | `crates/data` | `data`, `analytics` | Governed warehouse, insights |
| `provider-simulator` | `apps/provider-simulator` | `simulator` | Plays external providers (unchanged role) |
| RabbitMQ, PostgreSQL, Keycloak | infrastructure | — | Keycloak sits behind iam-service |

## Phases

| Phase | Scope | Exit criteria |
| --- | --- | --- |
| P0 Foundations | ADR 0003 and this plan; library-tools git repository on GitHub and added as a submodule; shared service kit crate (config, health, telemetry, resilience, i18n, auth middleware); `contracts/` layout for per-service OpenAPI, AsyncAPI and event JSON Schemas | Workspace builds with the submodule; contract checks run; no runtime change |
| P1 RabbitMQ | Replace JetStream transport in the monolith: topic exchanges, publisher confirms, quorum queues per consumer, dead-letter exchange; RabbitMQ in Compose; readiness checks RabbitMQ | All event, replay, foundation and resilience tests pass on RabbitMQ; no NATS left |
| P2 Platform services | Gateway in front of the monolith for all traffic; notification-service delivers one-time contact codes (configuration and discovery services moved to P7, because they need a Kubernetes API) | Browser and identity suites pass through the gateway; codes are delivered through the notification service |
| P3 OIDC via iam-service | iam-service OIDC endpoints and three issuers (Keycloak engine behind it); administration API replaces direct Keycloak admin calls; BFF, mobile, tests and fixtures switched to the iam-service issuer | Identity, security, revocation-timing, mobile and browser suites pass; password grant still refused |
| P4 BFF + SSR | `customer-bff` and `workforce-bff` extracted from `bank-api`; Node SSR renderers; hydration into the SPAs | First HTML is server-rendered; sessions, CSRF and step-up suites pass; no token reaches a renderer |
| P5 Domain services | Extract in this order: controls, documents, data, onboarding, finance, payments, ledger. Each gets a spec-first API, its own jobs, events, CQRS read models, and cross-schema SQL replaced by APIs/events; money flows use sagas with compensation | Per extraction: full gated pipeline passes; the service runs alone with only its own role |
| P6 Internationalization | pt-BR default with en and es-MX for portals, SSR, mobile, Keycloak themes, backend problem messages, notifications, PDFs and CSV; locale switcher and `Accept-Language`; translated user-facing docs | Browser suites run in all three locales; no hard-coded user-facing English remains (checked) |
| P7 Kubernetes | Kustomize bases and overlays (local kind on Podman, cloud), probes, PDB, HPA, NetworkPolicy, ServiceAccount, RBAC, RabbitMQ/PostgreSQL/Keycloak manifests; configuration-service (ConfigMap/Secret projection) and discovery-service (registration); trusted-proxy client addresses behind the gateway; manifest validation in CI | The stack deploys to a local kind cluster and passes smoke and browser checks |
| P8 Documentation and verification | C4/UML models, runbooks, deployment docs and completion status updated; resilience drills per service | Docs and models checks pass; final gated pipeline passes |

P6 can run alongside P5 once P4 is done. The cloud VM package is updated in P7.

## Progress

**P0 Foundations (2026-12-01, complete).** Gated pipeline `.local/ci/20261202T014047Z` passed 38 of 38 steps.
- **Submodule.** library-tools is now the private GitHub repository `Guaracy-Mendes/library-tools`, included at `platform/library-tools` (branch `main`). `scripts/setup_git_remote.sh` fetches it with the `.env` token. GitHub Actions does not check it out; the public workflow needs no access to it.
- **Service kit.** `crates/service-kit` (`bank-service-kit`) provides:
  - `Accept-Language` negotiation (pt-BR default, en, es-MX);
  - RFC 9457 problem responses with titles from embedded pt-BR/en/es-MX catalogues that must define the same keys;
  - a timeout helper, retries for idempotent calls only (capped exponential backoff with full jitter) and a circuit breaker.

  It has 11 unit tests and no service uses it yet.
- **Event contracts.** `contracts/asyncapi/piggybank.asyncapi.yaml` describes the RabbitMQ topology P1 builds and references the existing envelope schema. `contracts/openapi/services/` will hold per-service OpenAPI files. `scripts/contracts.py --check` now also fails if the envelope schema and the Rust `EventEnvelope` drift apart.

**P1 RabbitMQ (2026-12-02, complete).** Gated pipeline `.local/ci/20261202T023441Z` passed 38 of 38 steps.
- **Transport.** `crates/platform/src/broker.rs` (lapin 4.10.0) replaces NATS JetStream:
  - one durable topic exchange per producing module, `piggybank.<module>`, with the routing key = event type;
  - an alternate exchange and queue, `piggybank.unrouted`, so an event without a subscriber is kept, not dropped;
  - one quorum queue per consumer, with a dead-letter exchange and unlimited redelivery.
- **Delivery guarantees.**
  - The outbox row is marked delivered only after the broker's publisher confirm.
  - Consumers use prefetch 1 and retry a failed event in place, never requeueing it behind later events, which keeps per-aggregate order.
  - The worker declares every consumer queue before relaying, because RabbitMQ, unlike JetStream, does not keep events that no queue receives.
- **Readiness.** `/health/ready` reports `rabbitmq` instead of `jetstream`. `RABBITMQ_URL` replaces `NATS_URL`; `BANK_EVENT_NAMESPACE` (default `piggybank`) prefixes exchange and queue names, and `BANK_EVENT_STREAM` is gone.
- **Local stack.**
  - RabbitMQ 4.3.6 (pinned digest) replaces NATS in Compose: AMQP on `127.0.0.1:14672`, management on `127.0.0.1:14673`.
  - It runs as uid 100 with a `:U` volume, because rootless Podman otherwise leaves the Erlang cookie unreadable.
  - The pinned `podman-compose` is installed; the three containers were recreated with their volumes kept. The old `piggybank_nats-data` volume is left on disk.
  - `make dev-up` uses `--no-recreate`.
- **Cloud package.**
  - RabbitMQ runs on host networking with every listener (AMQP, management, epmd, Erlang distribution) on loopback, and node name `rabbit@localhost`.
  - Its password is generated per install, and a NATS-era credential set gains RabbitMQ credentials on upgrade without other changes (tested).
  - `nats.conf` is removed.
- **Tests.** The platform event test now checks publisher confirm, crash-before-ack redelivery and replay on RabbitMQ. The event, foundation and cloud checks (7) pass; the foundation and resilience drills pause RabbitMQ.

**P2 Platform services (2026-12-02, complete).** Gated pipeline `.local/ci/20261202T032521Z` passed 40 of 40 steps.
- **Gateway.** The library-tools `gateway-service` now owns the public API port 4180 in `make dev`, the CX preview and the shared browser fixture; bank-api moved behind it to 4190. Routes come from `infra/gateway/routes.yaml` (one catch-all route for the strangler fig). Changes made in library-tools, each keeping the old behaviour as the default:
  - redirects are returned to the client instead of followed (OIDC hand-offs);
  - a per-route `circuit.countServerErrors`, off for bank-api, so a deliberate 503 cannot block healthy traffic;
  - `/` works as a catch-all prefix;
  - `OPERATIONAL_PATH_PREFIX`, so the gateway's own health and metrics live under `/gateway/...`;
  - a client-supplied `X-Forwarded-For` is never forwarded.

  `make dev-smoke` asserts that the public port is served by the gateway. Suites that test the API's own ingress boundary (ingress, identity, lifecycle) still start bank-api directly.
- **Notification service.** One-time contact codes now reach the simulated mailbox through the library-tools notification service:
  - bank-api issues the code with `identity.contact_code_handoff_issue` (migration 0082, expand-only), then hands a localized message to the service, using the code id as the message id so retries are idempotent;
  - the service delivers through RabbitMQ to the provider simulator's new `/notifications/email`, which writes `simulator.contact_outbox` idempotently.

  Codes never enter domain events. A new opt-in in library-tools (`metadata.sensitive`) makes the notification service store such messages with the body redacted; verified after a real registration journey (inbox body `[redacted: sensitive]`, no stored 6-digit code). The service has its own database `piggybank_notifications`. Without `BANK_NOTIFICATION_URL`, the 0079 direct path remains.
- **Build and CI.** `make platform-build` builds both services with the submodule's pinned toolchain, and the gated pipeline adds platform build and test steps.

**P3 OIDC via iam-service (2026-12-02, complete).** Gated pipeline `.local/ci/20261202T042158Z` passed 40 of 40 steps.
- **Public entry.** The library-tools `iam-service` is now the public OIDC/IAM entry on 127.0.0.1:18280, as container `piggybank-iam-1` built from the submodule with `infra/platform/Containerfile` (pinned bases, cache mounts, non-root). Keycloak moved behind it, on loopback 18290 for diagnostics, and stays the token engine, as planned.
- **No client changes.** Issuer URLs, tokens and every client configuration are unchanged (`KC_HOSTNAME` is the iam-service address). bank-api, the native app, `scripts/identity.py` and the tests all reach sign-in, discovery, JWKS and administration through iam-service without modification.
- **Opt-in exposure options added in library-tools** (defaults unchanged):
  - password-login and tenant-management APIs can be switched off (both off here);
  - the permissive CORS layer can be switched off (off; Keycloak answers CORS per client);
  - `PROXY_ALLOWED_REALMS` (master, customers, workforce, partners; others get 404);
  - `PROXY_BLOCK_PASSWORD_GRANT_REALMS` (the three application realms answer `unauthorized_client` at the proxy as well as in Keycloak; master stays usable by bootstrap tooling).
- **Fixed while testing** (now covered by tests):
  - the proxy followed Keycloak's redirects;
  - it forwarded only the first `Set-Cookie` header, so re-login after logout failed with "Restart login cookie not found" in the customer browser journey;
  - it ignored SIGTERM as a container's PID 1 (now a graceful shutdown).
- **Verified through iam-service:**
  - issuer and identity suite (PKCE, refresh and revocation, logout, signing-key rotation, action-bound step-up);
  - security recovery;
  - revocation timing (grant 0.23 s, customer 32.8 s, staff 31.9 s);
  - native-app contract;
  - customer and staff browser journeys;
  - `make identity-setup`.
- **Not changed yet.** The cloud VM package still runs Keycloak directly. *(P7 decision: the VM package stays the sealed schema-56 release; the Kubernetes cloud overlay is the forward target.)*

**P4 BFF + SSR (2026-12-02, complete).** Gated pipeline `.local/ci/20261202T074743Z` passed 40 of 40 steps. The six earlier runs each exposed one problem, all fixed below except the sixth: an Android emulator timeout waiting for a balance on screen, which passed when rerun alone and in the final run (recorded as emulator timing, not a defect).
- **BFFs.** `apps/bank-bff` runs as `customer-bff` (4191) and `workforce-bff` (4192). Each owns its channel's sign-in endpoints and server-side session (from the identity crate) and forwards its own API paths to bank-api:
  - customer: `/api/v1/...` except staff and provider callbacks;
  - workforce: `/api/v1/staff/...`.

  It forwards with the session's current access token as a bearer token, via a new `IdentityService::session_bearer` that shares `authenticate`'s origin, CSRF and refresh logic. Cookies, CSRF tokens and origins never reach the API; tokens never reach the browser; the API never sets cookies through it. The native app's bearer requests pass through the customer BFF. The gateway routes `/auth/<channel>`, `/ssr/<channel>`, `/api/v1/staff` and `/api/v1` to the BFFs, and everything else (service sign-in, partner and network channels, provider callbacks, health, OpenAPI) straight to bank-api. `make dev-smoke` asserts the routing through each response's `x-bff` marker.
- **SSR.** Each portal has `src/entry-server.tsx`, and the Node renderer (`apps/ssr-renderer`, 4310/4311) renders it from `{ session: { identity }, locale }` posted by its BFF, never tokens or cookies:
  - signed-out pages are fully server-rendered;
  - signed-in pages get a route-independent shell, because hash routes never reach a server;
  - the embedded session (`window.__PB_SSR__`, escaped for inline script) starts `SessionProvider` without a second `/me` request;
  - `hydrateRoot` takes over, and `useHydrated()` mounts the routed workspace right after hydration, so server markup and the first client render always match.

  The portal Vite servers fetch `/` from the BFF and fall back to the client-rendered page on any failure. `make web-build` also builds `dist-ssr`, which the renderer's build mode serves with hashed assets.
- **Tests.** A new browser test checks:
  - server-rendered signed-out pages for both portals, with `lang` from `Accept-Language`;
  - a signed-in shell with the identity and no token of any kind;
  - hydration with no mismatch or page errors.

  BFF unit tests cover path ownership and header stripping. The customer, staff, native-app and security suites pass through the BFFs.
- **Not changed yet.** bank-api still serves `/auth/*` for suites that start it directly; those routes leave it when the suites move to the BFFs.
- **Gaps found by the full consumer suite.** The browser step-up start (`/auth/<channel>/step-up/{challenge}`) lived in bank-api, not the identity router, so the BFF now serves it, with read access to controls for the pending challenge. Customer-issued scoped read tokens (`/api/v1/consumer/integrations`) are not issuer tokens, so the gateway sends them straight to bank-api. The consumer suite then passed 23 of 23.
- **API first in the BFF.** The payments suite expected 405 for an undeclared method, which bank-api's router returns before authentication, but the BFF answered 403 from its CSRF check. The BFF now embeds the implemented OpenAPI contract at build time and answers 404 for unknown paths and 405 for undeclared methods before any session work, so the contract decides and the BFF cannot drift from the API build.
- **Payments screen race fixed.** With server rendering the session is known at once, which changed timing enough to expose a race in the customer payments screen: its background load cleared every error when it finished, so a message the customer had just triggered (an invalid payment code) could vanish. Load errors and action errors are now separate; the QR payment-code journey passed 3 of 3 repeated runs afterwards.
- **Sign-in before hydration.** The customer journey clicked "Sign in" on the server-rendered welcome page before the scripts had loaded, so the click was lost. The welcome page's Sign in and Create account are now plain GET forms to the BFF, which work without JavaScript, and their submit handlers still remember the return route once hydrated. The customer journey passed 3 of 3 repeated runs, and the SSR test asserts the form is in the server HTML.
- **Finance race fixed.** The first P4 run failed one finance integration test about one run in three: a replayed report request (same idempotency key, arriving between the original's commit and its case linking) returned issues without case links. Both replay paths now run the idempotent case linking first. The test passed 6 of 6 repeated runs afterwards.

**P5 Domain services, step 1: separate deployables (2026-12-02, complete).** Gated pipeline `.local/ci/20261202T183742Z` passed 40 of 40 steps. The product owner chose to split deployables first and decouple data later, service by service.
- **Catalogue.** `crates/platform/src/service.rs` is the single catalogue of the seven domain services (controls, onboarding, ledger, documents, data, payments, finance): names, API ports 4201–4207, worker ports 4211–4217, owned modules and job kinds. Tests check that every module is relayed by exactly one service and that job kinds do not overlap.
- **APIs.** bank-api serves only the selected service's route groups when `BANK_SERVICE` is set (`all` keeps the co-located process), plus health, metrics and the public contract.
- **Workers.** `BANK_SERVICE` selects that service's loops (the consumer and savings ticks moved to the ledger; monitoring to controls; alerts, warehouse and projections to data). The worker claims only its job kinds (`Operations::claim_kinds`) and relays only its modules' outboxes. Every worker declares the whole consumer topology first, so no event is published before its queue exists.
- **Per-service contracts.** `scripts/contracts.py` assigns every implemented path to a service through the route module that defines it, writes `contracts/openapi/services/<service>.openapi.json` and `index.json`, and fails `--check` if they are stale or the partition is incomplete. It also checks that `scripts/services.py` lists the services in the Rust catalogue's order.
- **Routing.** `apps/api-router` owns the internal API port (4190): the gateway's catch-all and both BFFs reach it unchanged. Routing is by whole path template from the embedded contract, because prefixes overlap across services (`/api/v1/accounts/...` belongs to onboarding, ledger and documents). The contract matcher moved to `bank_platform::contract`, shared with the BFFs.
- **Connections.** Fourteen service processes exhausted PostgreSQL's 100 connections on the first run ("pool timed out"). The local server now allows 500 and split processes use pools of 3 per role. `make dev-smoke` asserts liveness and readiness of every service and worker, and that the router serves `/api/v1/products`, `/api/v1/consumer` and `/api/v1/staff/finance/reports` from onboarding, ledger and finance.
- **Fixture readiness.** With more processes to start, the partner suite signed a staff member in before the staff portal was listening; nine suites treat a ready public API as a ready fixture. The browser fixture now starts the gateway, which owns that public port, only after the router, notification service, both BFFs and both portals answer.
- **Concurrent token refresh fixed (pre-existing).** The payments suite sometimes lost a staff session mid-page. Several requests after an access token expired could each refresh: the second claimed the lease after the first had already rotated the refresh token, replayed the old one, and the issuer (rotation with no reuse) revoked the whole session. The refresh now re-reads the session under its lease, uses a token another request just obtained, and otherwise refreshes only with the current refresh token. A new identity test fires 8 concurrent requests after expiry and requires no sign-out; it failed 2 of 2 runs without the fix and passes with it.
- **Stuck hydration and test start.** The SSR renderer's Vite instance now has its own cache and no client dependency discovery, so it cannot hand the portal dev server outdated dependency chunks. The Playwright configs wait for the public API's readiness, which the fixture reaches last.
- **Not yet.** The services still share the domain libraries and the database cluster. Cross-module in-process calls and cross-schema SQL are removed in later P5 steps.

**P5 Domain services, step 2: controls-service decoupled (2026-12-03, complete).** Gated pipeline `.local/ci/20261203T171550Z` passed 33 of 33 steps; the partner, assisted-channel and browser suites run every service as its own process, so they exercised the internal calls. controls-service now runs with only the identity, controls and platform roles, and the application code reaches other owners only through their internal APIs. The database is not decoupled yet: see the last bullet.
- **Catalogue.** `Service::DECOUPLED` lists the decoupled services; `Service::may_use` allows a decoupled service only its own modules and the platform runtime. `Module::connect` enforces it, so a wiring mistake fails at startup instead of quietly using another service's role. `scripts/services.py` reads the same catalogue from the Rust source, the local launchers drop the other modules' database URLs from a decoupled service's environment, and `scripts/kubernetes.py` gives its pods only its own database Secrets.
- **Routes moved to their data's owner.** Delegations (`/api/v1/delegations...`) moved from controls to ledger, because they are Core records. Data quality and notifications (`/api/v1/staff/data-quality...`, `/api/v1/staff/notifications...`, `/api/v1/notifications...`) moved from the monitoring module to a data-owned `notifications` module, because data's worker already produces both. Public paths are unchanged; api-router follows the regenerated `index.json`.
- **Internal APIs.** Ledger offers accounts, account authority, balances, history, restrictions and product publication. Payments offers the consented-partner view of recipients, quotes and drafted payments. Documents offers terms publication. Contracts: `contracts/openapi/internal/`; implementation: `apps/bank-api/src/internal.rs`. Facades in `apps/bank-api/src/remote.rs` serve assisted channels, partner APIs and product administration the same values either way.
- **Service identity.** Internal calls use a cached client-credentials token of `bank-worker` (audience `bank-service`), renewed 10 seconds before it expires. Acting calls carry the actor in `x-bank-actor`. Reads are retried once on connection failure; commands are never retried by the client and rely on their own idempotency keys or approval proposals.
- **Lazy wiring.** bank-api and bank-worker build dependencies only for the routes and loops the selected service runs. Before, every process constructed journeys, payments and finance and connected all ten modules.
- **Network.** Domain service NetworkPolicies admit other domain pods on port 4200 as well as api-router, and every domain pod knows the other services' addresses (`BANK_SERVICE_<NAME>_URL`).
- **Not yet: database-level coupling.** The SQL functions run with their owner's rights and still read other services' schemas. 17 controls functions read ledger, data, payments and finance tables (monitoring scans, metrics and operations snapshots, traces, assisted permits). Across all services there are 189 such references, the most from documents to ledger (41). `scripts/coupling.py` (CI step `data-coupling`, baseline `contracts/coupling.json`) lists them and fails on any new one, so they can only shrink. Removing them means event-fed read models or internal APIs, service by service, starting with controls.
- **Not yet.** Other services still read the controls catalogue in process for authorization (`Entitlements`) and for metrics. The next extraction (documents) needs a controls authorization API first. Callers do not open a circuit breaker on repeated internal-call failures yet; the 10-second timeout and the single read retry bound them.

**P5 Domain services, step 3: controls decoupled in the database (2026-12-03, complete).** Goal: no controls function reads or writes another service's schema (`scripts/coupling.py` reaches zero for controls).
- **Part A: ledger facts, events and hand-off (migration 0084).** Gated pipeline `.local/ci/20261203T180252Z`: 32 of 33 steps passed. The consumer browser step failed once on a pre-existing hydration race (below), which is now fixed; the full consumer suite then passed 24 of 24, and the affected test passed 3 of 3 fresh runs.
  - Functions that looked up ledger facts now receive them from the caller, which asks the ledger's internal API. `open_assisted_session` gets whether the customer holds an account. `identity.consent_authorize` gets the customer's own active accounts. `request_recovery` gets a known-customer flag, recent contact changes and the owned accounts; a new `controls.recovery_subject` tells the caller who to ask about. New ledger endpoint: `GET /internal/v1/ledger/recovery-facts`.
  - `assisted_permits` no longer looks up ownership; `Entitlements::authorize` already grants only when the ledger's ResourceAuthority lists the customer as an owner.
  - `complete_recovery` records a `recovery.completed` event instead of writing data's notification tables. data's worker consumes it (queue `data-security-v1`) and queues the same notice exactly once, using the new `EventStore::begin`/`Consumption::finish` helper (inbox, aggregate version and effect in one transaction).
  - One-time contact codes always go through the notification service. The direct write to the simulator's mailbox (`identity.contact_code_issue`) is retired, and without `BANK_NOTIFICATION_URL` no code is issued. The public contract now declares the `delivery` value the API actually returns (`NOTIFICATION_SERVICE`); it had listed only `SIMULATED_OUTBOX`.
  - controls has its own `controls.canonical` instead of borrowing core's pure canonical-JSON function.
  - Superseded signatures keep their names, but refuse to run (`0A000`) and lost their grants (expand-only).
  - **Hydration race fixed (pre-existing).** The customer portal's route hook read the URL hash only in its initial state. The server renders without the hash, so after a full page load on a deep link (`#/connected/<id>`) hydration could keep the server's `/home`. The hook now re-reads the hash once mounted.
  - The coupling ratchet now ignores SQL comments. Baseline: 178 references; controls has 10 functions left (monitoring, metrics, operations report, trace and paging).
- **Part B: monitoring's own projection (migration 0085).** Transaction monitoring reads `controls.monitoring_postings` instead of data's transaction views and the ledger's journal. controls' worker consumes the ledger's `journal.batch-posted` events (queue `controls-monitoring-v1`) and records each batch's customer-account entries, which it fetches from the new `GET /internal/v1/ledger/journal/{id}`, exactly once per event. The migration backfilled the postings already projected. Rules, alerts, evidence and digests are unchanged; the scan's 5,000-fact bound now counts customer-account postings only. Baseline: 170 references; controls has 5 functions left (metrics, operations report, trace and paging).
- **Part C: operations composed from each service's facts (migration 0086).** Gated pipeline `.local/ci/20261203T191744Z` passed 34 of 34 steps. An earlier run (`20261203T184930Z`) failed the consumer browser step: its operations-monitor fixture seeded structured credits only into data's transaction views, which monitoring has not read since part B. The fixture now seeds `controls.monitoring_postings` as well. Every schema now reports its own facts: `<schema>.operations_facts()` returns its outbox, dead letters, gauges and report sections, and `<schema>.trace_facts(id)` returns its part of a trace. Each function runs with that module's own role. `bank_platform::facts` merges what a service owns.
  - Every service but controls serves its merged facts and trace parts at `GET /internal/v1/<service>/operations/facts` and `/operations/trace/{id}` (contracts: the new `onboarding`, `finance` and `data` files, plus additions to `ledger`, `payments` and `documents`).
  - controls checks access first (`controls.operations_access`), then gathers the facts in process for what it runs and through the internal APIs for the rest (`remote::Operations`). Then `operations_snapshot` and `operation_trace` compose the report and the trace; controls' own cases, alerts and overdue cases are still read in controls. The report and trace shapes are unchanged.
  - Paging takes data's open quality alerts as input. controls' worker reads them through data's `GET /internal/v1/data/quality/open-alerts`, or in process when it also runs data.
  - Each process's `/metrics` prints only the gauges its own modules report. Metric names are unchanged. The `all` process still prints every gauge, including `bank_unbalanced_journal_batches` and `bank_pages_unacknowledged`.
  - Superseded functions (`metrics_snapshot`, `operations_counts`, the old `operations_snapshot`, `operation_trace` and `page_tick`) refuse to run and lost their grants.
  - Baseline: 146 references. **controls: 0.** The remaining references belong to services that still share the database role set: documents (27 functions), data (11), finance (9), payments (7) and ledger (17). Each service's extraction removes its own references.

**P5 Domain services, step 4A: documents-service decoupled at the credential level (2026-12-03).** Gated pipeline `.local/ci/20261203T195929Z` passed 34 of 34 steps. documents-service and its worker now hold only the documents and platform roles (`Service::DECOUPLED = [Controls, Documents]`). The launchers and the Kubernetes manifests hand them only those database URLs.
- **Controls internal API.** `GET /internal/v1/controls/person` returns the authoritative person behind the actor. `POST /internal/v1/controls/changes/{id}/execution` returns an approved-change proof after the same checks as in process: an approved, unexpired change, a still-authorized independent checker, and a digest that binds exactly the submitted details. Contract: `contracts/openapi/internal/controls.openapi.json`.
- **`bank_controls::authority::Authority`.** This facade calls controls in process where the process may hold its role, and the internal API otherwise. The documents library takes it instead of `Entitlements`. A proof received over the API is checked again locally against the typed draft, so a changed draft never passes.
- **Terms publication.** `Terms::publish` reads the product version through a reader that the caller supplies. documents-service supplies the ledger's new `GET /internal/v1/ledger/product-versions/{id}`.
- **Sessions.** `IdentityService` opens the identity pool only where the process may hold that role. Decoupled services take the bearer tokens the BFF forwards; a cookie session or step-up read there answers 503 instead of borrowing controls' role.
- **Wiring.** bank-api connects controls lazily, only for the services that still read it in process. `remote::Ledger` and `remote::TermsPublisher` build their own in-process dependencies.
- **Tests.** The consumer browser suite passed 24 of 24 with documents-service split and decoupled. The staff workbench test now also publishes terms for its product through maker-checker; in the split deployment that path crosses controls, documents and the ledger. Run with the isolated fixture, it passed 1 of 1. It is in the `--apply-local` stage, not in the default `make ci`.
- **Not yet (step 4B).** documents' SQL functions still read ledger, controls, data and onboarding tables: 27 functions and 57 references in the ratchet. Next come the ledger facts that statements and periodic records need, the authorization facts (role grants, queue membership, ownership), and the data-subject request effects in data.

**P5 Domain services, step 4B: statements and retention decoupled in the database (migration 0087).** Gated pipeline `.local/ci/20261203T211206Z` passed 34 of 34 steps. An earlier run (`20261203T204834Z`) failed the consumer browser step at fixture start-up: RabbitMQ answered that the fixture's new dead-letter queue's home node was inaccessible. All queues were running afterwards; the suite then passed 24 of 24 alone and in the full rerun. 14 documents functions no longer read other services' schemas. Baseline: 122 references; documents has 13 functions left.
- **Ledger facts.** Four core functions read only core, and the ledger serves them at `GET /internal/v1/ledger/...`:
  - `periodic-status`: activations and finalization watermarks, with Core's business date;
  - `accounts/{id}/statement-source`: the journal snapshot, read after the same `FOR SHARE` wait on the account that statements always used, together with the periodic status;
  - `statement-cycle`: the month, and the accounts still awaiting periodic finalization;
  - `accounts/{id}/registration`: owners and opening time.
  `bank_core::reads::LedgerReads` calls them in process or remotely; the documents library and the workers use it.
- **documents' own projection.** `documents.statement_accounts` holds each account's owners and opening time. The documents worker fills it from the ledger's `account.changed` events (queue `documents-ledger-v1`) and the registration endpoint; the migration backfilled it. Owners are set once at opening and never revoked, so a lagging projection can only hide a brand-new account for a moment, never grant access. The upsert is idempotent, so the consumer needs no per-aggregate ordering.
- **Controls facts.** Staff calls carry the actor's current unscoped role grants from controls (`GET /internal/v1/controls/roles`). A person-scoped legal hold asks whether controls knows the person (`GET /internal/v1/controls/people/{id}`). Customer calls carry the person controls linked to the actor. The SQL still checks trust, client and roles. It no longer takes `FOR SHARE` on controls' grant rows, so a revocation that commits during a call takes effect at the next call.
- **Own helpers.** `documents.canonical` gives the same digests as before. `documents.records_clock()` is a test seam for retention and disposal dates; readiness and the listed periods follow Core's business date from the ledger's facts.
- **Statement cycle.** The cycle loop moved into the documents worker: ledger cycle, due accounts in documents, then one statement source per account. A refused source is recorded as an attempt, so an account that keeps failing cannot starve the others.
- **Tests.** The documents tests record accounts into the projection and move both clocks. The finance readiness test passes the ledger's periodic status. Consumer browser 24 of 24 and staff workbench 1 of 1 passed in the split deployment.
- **Not yet.** Data-subject requests still write data's restriction tables and compose the personal-data export from controls, core, onboarding and data (step 4C). The periodic-offer functions, which the ledger process runs, still read core and controls (step 4D). Cross-schema foreign keys from `documents.statement_versions` and `documents.legal_holds` to `core.account_registry` remain.

**P5 Domain services, step 4C: data-subject requests decoupled (migration 0088).** Gated pipeline `.local/ci/20261203T214320Z` passed 34 of 34 steps. Baseline: 112 references; documents has 11 functions left, all in the periodic-offer group (step 4D).
- **Restriction by event.** `documents.process_data_request` decides a RESTRICTION and records `data-request.restricted` in documents' outbox (aggregate = the request, version 1), with the person, the purposes, the actor and the decision time. data applies the decision exactly once from that event (`data.apply_processing_restriction`) on its existing `data-security-v1` queue, now bound to documents as well as controls (`Alerts::security_event`). The outcome items still say APPLIED: the decision is final when documents records it, and data's tables follow within the relay delay. Until then a marketing notice could still be derived; the window is the outbox relay interval.
- **Export composed from owners' parts.** Each owner reports its own part with its own role (`<schema>.personal_data(subject)`, `bank_platform::facts::PERSONAL`):
  - controls: identity links and the identity-evidence count;
  - ledger: verified contacts;
  - onboarding: applications;
  - data: notification preferences and processing restrictions.
  The owners serve them at `POST /internal/v1/<owner>/personal-data`. bank-api's `remote::PersonalData` asks controls first (its links are part of the subject the others are asked about), then the rest, in process where it runs the owner. `Records::process_request` composes only for an EXPORT not yet decided (`documents.data_request_subject`). `documents.personal_data_export(request, person, parts)` validates the parts and adds documents' own terms acceptances and statements.
- **Tests.** The privacy test applies the restriction events through data's consumer (twice: exactly once) before checking that a later preference cannot re-enable marketing, and composes the export with each owner's own role (`TestDatabase::personal_data`).
- **Not yet.** The periodic-offer functions in the documents schema, which the ledger process runs, still read core and controls (step 4D). Cross-schema foreign keys from `documents.statement_versions` and `documents.legal_holds` to `core.account_registry` remain.
- **Step 4D moved to the ledger extraction.** The documents service never runs the 11 remaining functions. They belong to periodic enrollment, which the ledger runs (and onboarding, for preview reviews). They share transactions with core in both directions: the withdrawal guard reads core's activations, and core's activation, finalization and posting read documents' consents and withdrawals, under the same row locks. Separating them means either a reservation saga between two stores for a money-bearing invariant, or giving the seven `documents.periodic_*` tables to the ledger, which is a contract migration. That choice is made with the ledger extraction, where both sides change together. Until then the ratchet keeps the references from growing.

**P5 Domain services, step 5A: data runs with only its own role.** Gated pipeline `.local/ci/20261203T221423Z` passed 34 of 34 steps. `Service::DECOUPLED` now includes Data. The launchers and the Kubernetes manifests give the data service and worker only `DATA_DATABASE_URL` and the platform URL; each deployment lost 40 lines of other services' credentials.
- **Controls through its API.** The data library's analytics, audiences, insights, outcomes and notification calls take `bank_controls::authority::Authority` (the person behind an actor, in process or `GET /internal/v1/controls/person`). The data routers keep an owner's refusal status (`status_of`). Replay, master-data conflicts and master changes still take controls' library. No data route calls them; only tests do.
- **Ledger records through its API.** data's projection consumer reads immutable journal batches and account descriptors through `bank_core::inquiry::Records`. `LedgerReads` now implements it, in process or through `GET /internal/v1/ledger/journal-batches/{id}` and `GET /internal/v1/ledger/accounts/{id}/descriptor`. The worker builds the projector with it instead of a Core pool.
- **Not yet (step 5B).** 11 data SQL functions still read other services' schemas: quality findings and views over core and payments, notification derivation over core and documents, contacts for notices, case writes in controls, and staff checks. They run with their owner's rights, so the service works with its own role. Removing them is the next step.

**P5 Domain services, step 5B: data checks actors against controls' facts (migration 0089).** Gated pipeline `.local/ci/20261203T224245Z` passed 34 of 34 steps.
- **The ratchet now counts the warehouse.** data's warehouse lives in the `analytics` schema, which is not a module, so `scripts/coupling.py` had never scanned it. It now counts `analytics` as data's. The baseline rose from 112 to 161 references: 13 warehouse functions read controls, core, documents, finance, onboarding and payments, and three finance functions read the warehouse. The higher number is the true starting point for data.
- **Actor facts per statement.** The data service gets the person behind an actor from controls, plus that person's current unscoped role grants for staff (`Authority::roles`). It passes them for one statement as the transaction-local setting `bank.actor_grants`: `WITH actor AS MATERIALIZED (SELECT set_config('bank.actor_grants',$n,true)) SELECT data.f(...) FROM actor`. The setting ends with the statement and never leaks to a pooled connection. `data.actor_grants(person)` refuses a missing setting or one for another person. `data.require_staff` and `analytics.require` check trust and roles against it, `data.require_customer` checks trust, client and person, and the warehouse view derives permitted purposes from it. About 16 functions called these checks; their signatures are unchanged, so only the checks and the 7 functions that read controls directly were redefined. A data test confirms that no grants, another person's grants, and grants without the role are refused.
- **Result.** Baseline: 152 references. data has 18 functions left.
- **Not yet.**
  - Person-to-party lookups for insights, marketing permission and notices, plus contacts for notices (step 5C).
  - Notification sources (statements, data requests, payments, developer tokens) (step 5C).
  - Quality findings, views and repair over core and payments, and case writes in controls (later renumbered 5E).
  - Warehouse snapshots and outcome KPIs (later renumbered 5F).

**P5 Domain services, step 5C: data's own identity and contact projections (migration 0090).** Gated pipeline `.local/ci/20261203T231416Z` passed 34 of 34 steps. Baseline: 139 references; data has 11 functions left.
- **Party to person.** data related a party to a person by joining `core.parties` to `controls.person_links` on issuer and subject. It now joins its own projections the same way (view `data.party_people`):
  - `data.identity_parties` is filled by core's `customer.created`, which now carries the issuer and subject;
  - `data.identity_people` is filled by controls' new `person.linked` event, staged by a trigger for every inserted link, on queue `data-identity-v1`. Links are never updated or deleted.
  The migration backfilled both. Insights, marketing permission, analytics restriction and notice recipients use the view.
- **Contacts.** `data.party_contacts` keeps only the masked recipient and the version. It is filled from core's `profile.changed` and the ledger's contact read (`Records::contact`, `GET /internal/v1/ledger/parties/{id}/contact`), and backfilled. A notice queued before data has seen a new contact goes to the in-app inbox, as for a person without a verified contact.
- **Tests.** The projection test checks that `customer.created` fills the party side, and that the relation completes only once data's consumer applies `person.linked` (twice: exactly once). Data fixtures apply the identity facts as the consumers would (`identities`).
- **Not yet.** Notification sources (step 5D); quality findings, views, repair and cases (step 5E); warehouse snapshots and outcome KPIs (step 5F).

**P5 Domain services, step 5D: data's notices come from events (migration 0091).** Gated pipeline `.local/ci/20261204T000043Z` passed 34 of 34 steps. An earlier run (`20261203T234433Z`) failed only the ATM acceptance step: it ran across UTC midnight, so the settlement file's business date (the next day) no longer matched the bank's authorizations. This is a date-boundary limit of that test, not of this change. The rerun after midnight passed. Baseline: 132 references; data has 10 functions left.
- **Announcements.** Triggers stage events in the owners' outboxes for every inserted row:
  - documents: `statement.published` (version, account, period, owners) and `data-request.completed` (request, person, kind, outcome). The completion is its own aggregate, because the request already carries `data-request.restricted`;
  - core: `consumer-token.created` (token, person).
- **data's reaction.** data queues the same notices with the same dedupe keys, exactly once per event:
  - documents' events arrive on the new queue `data-notices-v1` (`Alerts::document_notice`);
  - core's token event goes through data's core consumer.
- **Payments from data's own projections.** `data.derive_notifications` now polls only data's tables: `transaction_views` (posting kind and amount) and `account_views` (the owning party). The ledger writes exactly one owner per account, the account's party, at opening (`core.stage_account`) and never revokes it, so this finds the same person the journal and relationship join did.
- **Catch-up.** The migration queued, once, the statements, decided requests and tokens from the last 7 days that had no notice yet: exactly what the old poll would still have found.
- **Tests.** Statement versions and decided requests are each announced once, and data queues one notice per owner or request (twice: exactly once). The token notice comes through the core projection; the payment notice is derived from data's projections.

**P5 Domain services, step 5E: data's quality checks read facts, not other schemas (migration 0092).** Gated pipeline `.local/ci/20261204T003510Z` passed 34 of 34 steps. Baseline: 119 references; data has 8 functions left (3 for quality cases in controls, 5 in the warehouse).
- **Facts from the owners.** data's quality scan, view and repair read core's journal and payments' rail tables directly. The owners now report facts, and data passes them to its SQL as one JSON parameter:
  - ledger: `core.quality_facts(since, accounts)` returns the batches touching the given registry accounts since a time (at most 5000, oldest first), the newest journal time and the registered accounts (`GET /internal/v1/ledger/quality-facts`). `core.journal_repair_source(batch)` returns a batch's entries and origin event (`GET /internal/v1/ledger/journal-batches/{id}/repair-source`);
  - payments: `payments.quality_facts()` returns the 100 oldest open submissions and the 100 oldest open breaks (`GET /internal/v1/payments/quality-facts`);
  - outboxes: every service's existing operations facts (`GET /internal/v1/<owner>/operations/facts`). Controls now serves its own too.
- **data asks what it needs.** `data.quality_candidates()` names the window (7 days) and up to 100 transaction accounts with no view yet. `bank_data::quality::QualitySources` reads the facts locally in the co-located process and in tests, and over the internal API in the data service. `data.quality_scan(facts)`, `data.quality_view(actor, person, facts)` and `data.repair_projection(actor, person, batch, source)` replace the old signatures, which are retired.
- **Acknowledging a notification failure** clears its alert directly instead of running a full scan.
- **Not yet.** Quality cases in controls: opening, acknowledging and reading case state (step 5F). Warehouse snapshots and outcome KPIs (step 5G).

**P5 Domain services, step 5F: data's quality cases are opened and closed by events (migration 0093).** Gated pipeline `.local/ci/20261204T010229Z` passed 34 of 34 steps. Baseline: 114 references; data has 5 functions left, all in the warehouse.
- **Opening.** data chooses the case id when it opens an alert and announces `data-quality.detected` (alert, case, resource, next action, severity). controls opens the `DATA` case from it, exactly once (`Monitoring::data_quality`, queue `controls-data-quality-v1`, `controls.open_data_case`).
- **Closing.** Acknowledging an alert announces `data-quality.acknowledged` (alert, case, actor, person). controls closes the case, records the action and emits `case.changed` (`controls.close_data_case`). Both events come from data's outbox in order, so the close finds the case. If it ever does not, the close fails and the consumer retries it in place.
- **Case state.** data keeps each of its cases' state from controls' `case.changed` (`Alerts::case_changed`, queue `data-cases-v1`). Only a newer case version replaces it, so redelivery and reordering are harmless. The quality view shows `PENDING` until controls has opened the case. The migration copied the state of the existing alerts' cases. Paging waits for the case, as before.
- **Fingerprints.** data's events use its own `data.canonical` instead of core's.
- **Tests.** The quality tests relay the events both ways, twice each (exactly once): cases are `PENDING`, then `OPEN`, then `CLOSED` after acknowledgement.
- **Not yet.** Warehouse snapshots and outcome KPIs (steps 5G and 5H). The AsyncAPI catalog does not list the events added in P5 yet, and the operations component diagrams still show the shared-database flow; both are P8 documentation work.

**P5 Domain services, step 5G: the warehouse ingests, snapshots and audits from its own data and owners' facts (migration 0094).** Gated pipeline `.local/ci/20261204T014719Z` passed 34 of 34 steps. Baseline: 109 references; data has 2 functions left, both for outcome KPIs.
- **Account kinds.** Ingestion labelled ledger entries with the account's kind from `core.ledger_accounts`. The ledger's journal read (`JournalEntry::account_kind`, optional and left out where not set). Finance keeps kinds in its own map and clears the field, so its digested documents are unchanged; a first pipeline run (`20261204T013455Z`) failed 15 finance tests before that and repair source now report it. data keeps the kinds in `data.account_kinds`, filled by its journal projection and by repair. The migration copied every account's kind.
- **Control totals.** A snapshot compared the warehouse with core's journal for the window. The ledger reports the totals (`core.journal_totals`, `GET /internal/v1/ledger/journal-totals`, at most 92 days), and `Warehouse::snapshot` passes them in. The old signature is retired.
- **Audit.** The warehouse appended its records to controls' chain directly. It now announces `audit.recorded` with the record. controls appends it as built, exactly once (`AuditLog::recorded`, queue `controls-audit-v1`); `controls.append_audit` is idempotent per record id. Each producer may write only its own streams (data: `analytics`). The worker's controls consumers (data-quality cases and audit) share one reaction loop.
- **Events.** Snapshot announcements use `data.stage_event` and `data.canonical`.
- **Tests.** A snapshot's audit records reach the `analytics` chain once each, even when relayed twice; the chain verifies; another stream is refused.
- **Not yet.** Outcome KPIs read onboarding, ledger, payments, finance and controls tables (step 5H, done next).

**P5 Domain services, step 5H: outcome KPIs come from the owners' facts (migrations 0095 and 0096); the data extraction is complete.** Gated pipeline `.local/ci/20261204T021913Z` passed 34 of 34 steps. Baseline: 86 references; data has none left.
- **Owners count their own records.** `<schema>.kpi_facts(window)` for journeys (KPI-01/02), core (KPI-03/05), payments (KPI-04 and route-policy decisions), finance (KPI-06 and liquidity decisions) and controls (change proposals). Each service serves its modules' merge as `POST /internal/v1/<owner>/kpi-facts` (`bank_platform::facts::service_kpi_facts`). The window is `{from, to, at}`.
- **data composes.** `KpiSources` reads the parts in process or over the internal API. `analytics.kpi_compute(from, to, at, facts)` builds the same document as before: same counts, definitions, targets and labels. KPI-08's four maker/checker sources are named by their owners in their facts, so the labels are now listed in sorted order. `analytics.kpi_snapshot` refuses facts more than five minutes old or missing an owner's part. The old signatures are retired.
- **NULL-safe fact checks (0096).** `jsonb_typeof(x)<>'array'` is NULL, not true, when a part is absent, so the facts checks of 5E–5G let a document without a part through, and the part read as empty. The callers always send complete facts. Migration 0096 redefines `data.require_quality_facts`, `data.quality_view`, `data.repair_projection` and `analytics.create_snapshot` with `IS DISTINCT FROM`, so the SQL refuses an incomplete document on its own. 5H's new KPI test found this.
- **Ratchet.** It still counts schema-qualified names inside string literals. Ignoring them would also hide `finance.record_forecast` taking the warehouse's lock (`'analytics.warehouse'`), which is real coupling.
- **Tests.** The KPI test composes from every owner's facts and gets the same values. A missing part is refused, and so is incomplete quality facts.
- **Data extraction.** data runs with only its own role (5A), and none of its SQL reads or writes another service's schema. Its remaining cross-service dependencies are internal API reads (ledger, payments, controls, every service's operations and KPI facts) and events.

**P6a Internationalization, customer portal (2026-12-02, complete).** Gated pipeline `.local/ci/20261202T195446Z` passed 31 of 31 steps. pt-BR is the default, with en and es-MX.
- **Layer.** `@piggybank/web-core` `i18n.tsx` replaces the planned i18next (ADR 0003 amended): English source text as the key, `t()` with `{name}` placeholders, `msg()` to mark module-level tables, a `pb_locale` cookie read by both the browser and the BFF, `I18nProvider` and a `LanguageSwitcher` (welcome header and signed-in top bar). Money and dates format with the active locale; English keeps the historical output.
- **Coverage.** The customer portal and the shared web-core components use 1,212 translated strings in pt-BR and es-MX. Sentences built from fragments (`{a} of {b} movements`) were rewritten as whole interpolated sentences so translators see complete text.
- **Check.** `scripts/i18n.py check customer` runs in `make ui-sources` (and so in CI). It fails on missing, unused or placeholder-mismatched entries and on user-facing text left outside `t()`.
- **Tests.** The browser suites pin `en-US`. A new consumer test covers the pt-BR default for an unsupported browser language, switching to es-MX and back to English, the cookie, and server-rendered HTML in the saved language; the SSR test now expects the locale in the hydration payload.
- **Not yet.** The staff portal followed in P6b. See P6b for what remains.

**P6b Internationalization, staff portal (2026-12-02, complete).** Gated pipeline `.local/ci/20261202T210108Z` passed 31 of 31 steps. pt-BR is the default, with en and es-MX, as in the customer portal.
- **Coverage.** All 31 staff views use `t()`: 1,274 strings translated in pt-BR and es-MX. Strings shared with the customer portal reuse its translations, so the same term reads the same in both. Status tables in Assisted, FinanceAudit and FinanceCorrections use `msg()`. Every sentence the checker found assembled from fragments was rewritten as one interpolated sentence. The `LanguageSwitcher` sits on the welcome page and in the workbench header.
- **Check.** `make ui-sources` now runs `scripts/i18n.py check workforce` as well as `check customer`. The checker also learned to find JSX text containing parentheses ("Amount (TST)") and sentence-like string arguments (`act(..., "Restriction lifted.")`). Those two rules found 26 labels and 16 sentences in the customer portal that P6a had missed; they are translated now. The wrapper no longer adds a redundant `t as tr` alias when `t` is already imported.
- **One choice per host.** Browsers scope cookies by host, not port, so the `pb_locale` choice is shared by both portals on the same host (127.0.0.1 locally) and is separate on different host names.
- **Tests.** The SSR test expects the staff welcome in pt-BR by default and in es-MX for `Accept-Language: es-MX`. The i18n test checks that the staff portal follows the saved choice and switches to pt-BR and es-MX.
- **Not yet (done in P6c).** The native app, Keycloak themes, backend problem messages and notifications, PDFs and CSV, and translated user-facing docs. Enum values from the API shown as text (posting kinds, card and consent states in the customer portal; `words(...)` state displays in the staff portal) stay in English until P6c gives them shared labels.

**P6c Internationalization, native app, issuer, API, notices, documents and docs (2026-12-03, complete).** Gated pipeline `.local/ci/20261203T014321Z` passed 31 of 31 steps. P6 is complete.
- **Native app.** `apps/mobile/src/i18n.ts` uses the web model (English source text as the key, `t()`, `msg()`). It starts in the saved choice (SecureStore `pb.locale`), then the device language, then pt-BR. A language choice sits in **Profile & device**. API calls send `Accept-Language`, sign-in passes `ui_locales`, and amounts use locale separators (English keeps `TST 1000.00`). 135 strings; `scripts/i18n.py check mobile` runs in `make ui-sources`. The mobile sources were never Prettier-formatted, and P6c does not change that.
- **Issuer.** Both realms enable pt-BR (default), en and es (Keycloak's Spanish bundle). The Piggybank theme adds `messages_pt_BR` and `messages_es`, and the password-strength meter follows `html[lang]`. The BFF passes `ui_locales` at login and registration. Realm settings converge through `make identity-setup`.
- **API errors.** `service-kit::envelope` renders the `{"error":{"code","message"},"requestId"}` envelope in the caller's language and sets `Content-Language`. The language comes from the `pb_locale` cookie, then `Accept-Language`, then pt-BR. The BFF and router re-render envelopes through a `localize` layer. The BFF sends upstream calls the portal's resolved language, because the API never sees the cookie.
- **Notices.** Migration 0083 (expand-only) adds each notice's `template` and `params` to `data.customer_messages`. bank-api renders the subject, body and purpose descriptions from the `notification.*` catalogue keys in the reader's language. Month names are localized too, and the response shape is unchanged. The English catalogue matches the SQL text word for word (unit tested). Simulated email deliveries stay English, because no recipient language is stored.
- **Documents.** Statement PDFs use WinAnsi encoding and localized labels (`statement.*`). Accents print correctly, and posting-kind codes stay as codes. The activity CSV header and disclaimer follow the portal language.
- **Enums.** Shared catalogues `enums.pt-BR.json` and `enums.es-MX.json` (365 codes) back `enumLabel`, `enumWords`, `enumCaps` and `enumCode`. Raw `replaceAll("_", " ")` and `.toLowerCase()` displays were replaced. The checker requires a label for every contract enum value and for every state vocabulary in the migrations' `CHECK ... IN (...)` constraints. Badge names and goals, which the database stores in English, are shown by code.
- **Checker.** `scripts/i18n.py` now:
  - flags JSX text containing a literal `&` (only HTML entities are skipped);
  - flags labels in navigation and tab tuples (`["save", "Savings & vaults", …]`);
  - flags "Label:" fragments and lowercase literals chosen at render time.

  These rules found and fixed the customer sidebar and bottom tabs, the investment tabs, the notification category filter and 16 headings that were still English in every language.
- **Docs.** The README, the CX walkthrough and the mobile runbook have pt-BR and es-MX versions (`*.pt-BR.md`, `*.es-MX.md`), linked from the English originals and marked for native-speaker review. Engineering evidence, ADRs, specifications and operator runbooks stay in English.
- **Tests.** The consumer i18n test checks a 401 envelope in Spanish with `Content-Language: es-MX`, and that sign-in reaches Keycloak with `ui_locales=es` and `<html lang="es">`. The security acceptance test expects the recovery notice in pt-BR when no language is sent. Unit tests cover envelope language fallback, every error code in every locale, PDF labels and accents, and notice rendering in all three languages.
- **Known limits.** Some texts still come from the database in English: spending category names, interest challenge texts and other server-provided labels. Enum codes outside both the contract and the migration vocabularies fall back to English words. These are tracked for P8.

**P7 Kubernetes (2026-12-03, complete).** The stack deploys to a local kind cluster on rootless Podman with one command (`make kind-up`) and passes 15 smoke checks and 3 browser tests against it (verified from a deleted cluster: 8 min 43 s with cached images). Gated pipeline `.local/ci/20261203T033755Z` passed 33 of 33 steps, including the new `kubernetes-manifests` and `platform-kubernetes-tests` steps.
- **Manifests.** `scripts/kubernetes.py` is the specification that generates `infra/kubernetes/base` (186 files: 26 Deployments, 2 StatefulSets and 2 Jobs). Every workload has its own ServiceAccount (an API token only for configuration-service and discovery-service, with Roles limited to their own resources), a restricted security context, resources, probes, a PDB and a NetworkPolicy behind a default deny; stateless services have an HPA. `make kubernetes-check` runs in CI. It requires the committed base to match the specification and both overlays to render, applies the workload policy, and checks that the local NodePorts match the ports kind publishes. All 170 local objects also passed a server-side dry run.
- **Overlays.** `local-kind` holds synthetic Secrets, loopback NodePorts on the Compose ports (4180, 4300, 4301, 18280, 15432, 14672, 14673) and host access to PostgreSQL and RabbitMQ, so `scripts/identity.py`, `database.py` and `seed.py` run unchanged (`seed.py` gained the `BANK_POSTGRES_EXEC` override `database.py` already had). `cloud` holds registry images, an HTTPS Ingress, two replicas, Keycloak in production mode, and no Secrets. Shared settings live in one generated ConfigMap the overlay merges over. It replaces the VM package as the forward target, but the application still accepts only the local profile and loopback-HTTP cookies.
- **Images.** `runtime` (every Rust binary, one image), `web` (`portals` nginx and `ssr` targets), `keycloak` (realms and theme baked in), plus the five library-tools images. All base images are pinned by digest.
- **Loopback inside the cluster.** The services require a loopback issuer and loopback synthetic providers, and both guards stay. A new `platform-agent` (native sidecar) forwards each pod's `127.0.0.1:18280` to iam-service. In domain pods it also forwards `127.0.0.1:4182` to the provider simulator. The simulator binds loopback, and its agent publishes it on the pod address and registers it with discovery-service. Discovery-service creates the selectorless Service and EndpointSlice and heartbeats it. The SSR renderers run as loopback containers in their BFF pods.
- **configuration-service.** A bootstrap Job seals the session key ring (AES-256-GCM, bound to the property name) and stores it with a client-credentials token from the new workforce client `platform-agent`. configuration-service projects it as a Secret holding only ciphertext, and each pod's agent opens it into an in-memory file and checks it every 15 seconds.
- **Trusted proxies.** `service-kit::client` reads `BANK_TRUSTED_PROXIES`. bank-api's rate limiter and the BFFs take the right-most untrusted `X-Forwarded-For` hop, and the BFF forwards the address it resolved. Unset (Compose) keeps the TCP peer.
- **Library-tools fixes.** configuration-service and discovery-service had never run against a cluster. Each image builds one service, so Cargo features don't unify with iam-service. Two failures followed:
  - rustls could not choose between the two linked crypto providers on the first Kubernetes API call. `main()` now installs ring.
  - jsonwebtoken had no crypto backend, so every token verification panicked. configuration-service, discovery-service and gateway-service now enable `rust_crypto`, as iam-service does.

  A new unit test per service verifies a forged RS256 token. It panics without the feature. CI now tests both services apart from iam-service.
- **Found while deploying.**
  - Keycloak was OOM-killed at 1.5 GiB during its start-dev build. The limit is now 2 GiB, with the heap capped at half of it.
  - The evidence store chmods its root to 0700, but local volume roots belong to root. `BANK_EVIDENCE_DIR` now points to a subdirectory the services create.
  - Kustomize dropped `nodePort` from Service patches without `protocol`.
  - `kind delete` can fail to stop the shared rootless network namespace after removing the node. `down` tolerates exactly that case.
  - On a fresh cluster, image pulls delayed PostgreSQL, so iam-service crash-looped before its role existed and then sat in a five-minute restart backoff past the rollout timeout. `up` now restarts the workloads that need the new roles, and restarts any crash-looping pod before each wait.
- **Not yet.** kind has no metrics-server, so the local HPAs stay at their minimum. The evidence volume is ReadWriteOnce on one node; more than one node needs an object store. Requests from the portals carry the portal pod's address, because the gateway replaces `X-Forwarded-For`. PostgreSQL and RabbitMQ run in-cluster, as single replicas.

## Decisions taken in this plan (change them before the phase starts if needed)

- **Keycloak stays the token engine behind iam-service.** "Extend iam-service to OIDC" is implemented by having iam-service own the OIDC endpoints, issuers and administration, while delegating token signing and session storage to Keycloak. This matches how iam-service is built. Writing a new authorization server is not planned.
- **One PostgreSQL cluster, schema-per-service, at first.** A database per service is possible later, once cross-schema SQL is gone.
- **Translation scope.** User-facing documentation (README, deployment runbooks, CX walkthrough, mobile runbook) is translated into pt-BR, en and es-MX. Engineering evidence and decision records stay in English. Machine-quality translations are marked for native-speaker review.
- **Local Kubernetes uses kind on Podman.** The Compose stack stays for day-to-day work.
