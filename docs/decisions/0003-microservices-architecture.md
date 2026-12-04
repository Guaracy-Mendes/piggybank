# ADR 0003 — Microservices, SSR/BFF, RabbitMQ events, OIDC through iam-service and i18n

**Date:** 2026-12-01. **Status:** Accepted by the product owner; implementation is phased (see the [microservices program](../implementation/MICROSERVICES_PROGRAM.md)).
**Supersedes:** the topology decision in [ADR 0002](0002-capacity-and-service-boundaries.md) ("keep the modular monolith"). ADR 0002's measurements stay valid as evidence.
**Parent:** [ADR 0001](0001-local-implementation-baseline.md).

## Context

Piggybank runs as a modular monolith: `bank-api` co-locates every domain module, `bank-worker` runs every background job, and `provider-simulator` plays external providers. Each module already owns its PostgreSQL schema and login role, publishes events through a transactional outbox, and consumes them through an inbox with version checks, dead letters and audited replay. NATS JetStream is only the transport. Business rules live largely in schema-owned SQL functions, some of which read or call other schemas.

The product owner asked for the whole system (code, configuration, deployment and documentation) to follow these patterns:
- microservices;
- server-side rendering (SSR) with single-page apps (SPA);
- backend-for-frontend (BFF);
- event-driven integration;
- resilience;
- CQRS;
- role-based access control (RBAC);
- API first.

Two further requirements:
- **Internationalization:** Brazilian Portuguese (pt-BR, default), English (en) and Mexican Spanish (es-MX).
- **Kubernetes:** Kubernetes support, reusing the existing library-tools platform services (IAM, Notification, Gateway, Discovery, Configuration).

The product owner also decided four questions on 2026-12-01:

| Question | Decision |
| --- | --- |
| IAM | Extend library-tools `iam-service` into the OIDC entry point and route all sign-in through it |
| Event broker | Move every event flow from NATS JetStream to RabbitMQ |
| Reusing library-tools | Make library-tools a git repository and include it as a git submodule |
| SSR | A Rust BFF per portal plus a Node renderer that server-renders React and hydrates into the SPA |

## Decision

1. **Microservices by bounded context.** Each domain module becomes its own deployable with its own schema, role, outbox, inbox and background jobs. Services keep one shared PostgreSQL cluster at first, with **schema-per-service ownership**. Direct cross-schema SQL is removed service by service and replaced by APIs (commands and queries) or events. Core stays the only money authority: no other service posts journal entries.
   - A service is *decoupled* once it is listed in `Service::DECOUPLED`. From then on `Module::connect` refuses it any module but its own and the shared platform runtime (jobs, operations, rate limits), and the launchers and Kubernetes give it only those database credentials. What it needs from another owner goes through that owner's internal API under `/internal/v1/<owner>/`. Facades (`apps/bank-api/src/remote.rs`) call the owner's library in process when the caller may hold the owner's role (the co-located `all` process; since P5 step 9E every domain service is decoupled), and the internal API otherwise. The owner keeps every authorization and invariant. Cross-module calls never shared a database transaction, because each module already had its own pool and role, so going remote keeps their semantics. Decoupling credentials does not decouple data: SQL functions run with their owner's rights and may still read other schemas. Those references are listed and ratcheted by `scripts/coupling.py` (CI), so they can only shrink until each service reads only its own schemas. *(Added in P5 step 2.)*
2. **Strangler-fig migration behind a gateway.** The vendored `gateway-service` becomes the only public entry point first, routing to the existing monolith. Services are then extracted one at a time without changing public URLs, so every existing acceptance suite keeps its meaning.
3. **BFF + SSR + SPA.**
   - `customer-bff` and `workforce-bff` (Rust) take over sessions, sealed token custody, CSRF and response aggregation from `bank-api`.
   - Per-portal Node SSR renderers produce the first HTML from data the BFF supplies. They never receive tokens or cookies.
   - The browser then hydrates into the existing React SPAs.
   - The native app uses the customer BFF's bearer mode.
4. **RabbitMQ for events.**
   - One durable topic exchange per producing service.
   - Publisher confirms before the outbox row is marked published.
   - A durable quorum queue per consumer, with a dead-letter exchange.
   - The database outbox, inbox, version checks, dead letters and replay stay the source of truth.
   - RabbitMQ also serves the vendored `notification-service`.
5. **OIDC through iam-service.**
   - The vendored `iam-service` becomes the single IAM microservice, serving:
     - OIDC discovery, authorization (with PKCE), token, JWKS, userinfo and end-session endpoints;
     - one issuer each for customers, workforce and partners;
     - the user, role, recovery and password-reset administration APIs.
   - Keycloak stays the token engine behind it, as iam-service was designed. Piggybank does not implement a new authorization server.
   - The password-grant login (`POST /auth/login`) stays disabled for every Piggybank client. Action-bound re-authentication (`prompt=login`, `max_age=0`, nonce) and 30-second access tokens are preserved.
6. **CQRS.** Commands go to the owning service's write model: SQL functions, the outbox and idempotency keys. Queries read service-owned read models (`<service>_read` schemas) that are projected from events and rebuildable by replay. BFFs compose queries, never writes across services.
7. **API first.**
   - Every service has an authored OpenAPI 3.1 contract and every event an AsyncAPI channel with a JSON Schema, all under `contracts/`, changed before code.
   - TypeScript clients and Rust inter-service clients are generated from them.
   - Router drift and response-schema checks fail the build.
   - Internal APIs have their own authored contracts (`contracts/openapi/internal/<owner>.openapi.json`). They are never added to the public contract, so the gateway and api-router cannot route them. The Rust client (`bank_identity::internal::ServiceClient`) is hand-written over the shared domain types rather than generated, because both ends compile from the same crates. `make contracts` checks every internal route against its owner's file. *(Amended in P5 step 2.)*
8. **RBAC.**
   - Token roles give coarse access, checked at the gateway and BFF.
   - Fine-grained decisions stay with `controls-service`: current role grants, queue membership, resource relationships and maker/checker. It is called per request through an authorization API.
   - Service-to-service calls use iam-service client-credential tokens with per-service audiences. *(Amended in P5 step 2: for now, one first-party service client, `bank-worker`, with the `bank-service` audience serves every internal call. Per-service clients and audiences come when a service needs to be told apart from the others.)*
   - A call that acts for someone carries the actor the calling service built from verified identity, as base64url JSON in `x-bank-actor`. The owner trusts it only together with a valid service token; an actor is never accepted from an end user. A refused service token reaches the end user as 503 (an outage of the call), and the owner's domain answers (404, 403, 409) reach them unchanged. *(Added in P5 step 2.)*
   - Kubernetes RBAC limits what the platform services may change.
9. **Resilience.**
   - Timeouts, bounded retries with idempotency keys, circuit breakers and bulkheads on every outbound call.
   - At-least-once messaging with inbox deduplication.
   - Sagas with explicit compensation for cross-service money flows; unknown outcomes keep holds.
   - Graceful shutdown, readiness and liveness probes, and the existing resilience drills extended to each service.
10. **Internationalization.**
    - pt-BR is the default locale, with en and es-MX supported, covering:
      - both portals and their SSR output;
      - the native app and the Keycloak login themes;
      - backend problem messages (`Accept-Language`) and notification templates;
      - statements and PDFs, and CSV headers.
    - Money and dates use locale formatting, and TST stays labelled synthetic.
    - Front ends use a small in-house layer in `@piggybank/web-core` (`i18n.tsx`) instead of i18next: the English source text is the key, `t(text, {name})` interpolates `{name}` placeholders, and each portal registers pt-BR and es-MX catalogues (`apps/<portal>/src/locales/`). The language choice is a non-secret `pb_locale` cookie that the BFF also reads, so server-rendered HTML, the hydrating SPA and `<html lang>` always agree; without a choice, `Accept-Language` decides, then pt-BR. Money keeps exact BigInt formatting with locale separators. *(Amended in P6: i18next added a dependency and a second key scheme for no gain at this size, and natural keys keep the source readable.)*
    - `scripts/i18n.py check` (run by `make ui-sources`) fails on missing, unused or placeholder-mismatched translations and on user-facing text left outside `t()`: JSX text, text around expressions, display attributes, template literals and literals chosen at render time. Deliberate exceptions live in `locales/untranslated.json` with a reason.
    - Rust services use embedded JSON catalogues with dotted keys (`crates/service-kit`); the vendored library-tools services keep their own `rust-i18n` YAML.
    - API error envelopes, customer notices and statement PDFs are rendered at read time in the caller's language (cookie, then `Accept-Language`, then pt-BR), with `Content-Language` set; stored facts stay language-neutral codes and parameters. Enum codes shown as text use shared web-core catalogues checked against the contract and the migrations' state vocabularies. *(Added in P6c.)*
    - User-facing documentation is translated (`*.pt-BR.md`, `*.es-MX.md` beside the English original, which stays authoritative); engineering evidence stays in English.
11. **Kubernetes.**
    - Kustomize bases per service, with overlays for a local kind cluster (Podman provider) and the cloud.
    - Probes, PodDisruptionBudgets, HPAs, NetworkPolicies and ServiceAccounts, with Secrets projected by `configuration-service` and service registration by `discovery-service`.
    - The Podman Compose stack stays for fast local work.
    - The base is generated from one specification (`scripts/kubernetes.py`) so every workload gets the same hardening, and `make kubernetes-check` (in CI) fails on drift or on a workload without its own ServiceAccount, restricted security context, resources, probes, PDB or NetworkPolicy. *(Amended in P7: hand-written per-service bases repeated about 180 near-identical files.)*
    - The loopback guarantees hold inside the cluster. Tokens keep the issuer `http://127.0.0.1:18280`, and synthetic provider endpoints stay loopback, as the services require. A `platform-agent` native sidecar extends each pod's loopback to the issuer and to the provider simulator that discovery-service registered, and it materializes the session key ring that configuration-service projects as ciphertext. The cloud overlay uses public HTTPS names and turns the issuer forward off. *(Added in P7.)*
    - Behind the gateway, client addresses come from `X-Forwarded-For` only when the peer is in `BANK_TRUSTED_PROXIES`; the right-most untrusted hop is the client. *(Added in P7.)*

## Consequences

- **Capacity.** ADR 0002 measured that this host is CPU- and commit-bound. Service extraction adds network hops and commits per request, so local single-host capacity is expected to get worse, and AT-18 is likely to fail by a wider margin. Capacity is re-measured only on request; the user excluded load tests from routine work.
- **Shared code.** The submodule makes library-tools changes (the OIDC extension, RabbitMQ topology alignment) part of a second repository with its own history and review.
- **Effort and order.** This is a multi-phase program. Each phase ends with the full gated pipeline passing and is committed separately. A phase that cannot keep an existing guarantee stops and is reported rather than weakening the guarantee.
- **Unchanged:** synthetic data only, Core as the money authority, locked expand-only migrations, loopback-only local binding and no production claims.
