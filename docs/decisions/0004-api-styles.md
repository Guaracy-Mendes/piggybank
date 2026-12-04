# ADR 0004 — API styles: REST and events now, gRPC only where measured, no GraphQL

**Date:** 2026-12-02. **Status:** Accepted and applied on 2026-12-04, after the [microservices program](../implementation/MICROSERVICES_PROGRAM.md) (ADR 0003, P0–P8) finished; see [Application](#application-2026-12-04). The product owner accepted the direction on 2026-12-02 for future enhancement.
**Parent:** [ADR 0003](0003-microservices-architecture.md).

## Context

The product owner asked whether the APIs should stay REST, move to GraphQL or gRPC, or mix them. As of P5 step 1:

- **Every implemented route is REST/JSON** with an authored OpenAPI contract (251 paths), a generated TypeScript client, router drift checks and a per-service partition (`contracts/openapi/services/`). The BFFs and `api-router` match requests against that contract.
- **The banking interaction patterns are expressed in HTTP:**
  - idempotency keys and recursively canonical request fingerprints;
  - action-bound step-up redirects;
  - the safe error envelope and RFC 9457 problems;
  - versioned partner APIs with sunset headers;
  - signed provider callbacks.
- **The edge components speak plain HTTP:** the library-tools gateway, the BFFs, rate limiting and circuit breakers.
- **Cross-service state already moves as events** (RabbitMQ, AsyncAPI) into service-owned read models.
- **Capacity evidence points elsewhere.** ADR 0002 measured database commit round trips and host CPU as the constraint, not message encoding.
- **The likely market expects REST.** Open Finance Brasil, the relevant open-banking standard for a Brazilian deployment, specifies REST/JSON APIs described in OpenAPI.

## Decision (to apply after the refactoring)

| Traffic | Style |
| --- | --- |
| Public, partner and mobile APIs, and BFF-to-service calls | REST + OpenAPI 3.1 (unchanged), API first |
| State propagation between services | Domain events on RabbitMQ, described in AsyncAPI, projected into each service's read models (CQRS) |
| A small number of internal, synchronous, latency-sensitive calls | gRPC (tonic, protobuf managed with `buf`), only where the criteria below are met |
| Anywhere | Not GraphQL for now |

1. **REST stays the contract of record.** Every externally reachable operation stays in OpenAPI, so partners, regulators, the gateway, the BFFs and the generated clients share one source.
2. **Events before synchronous calls.** When P5 removes an in-process call, the first choice is an event and a read model, so the caller no longer needs to ask at request time. A synchronous call (REST first) is used only when the caller needs an immediate, authoritative answer.
3. **gRPC is adopted per call, not per service.** It is introduced only for an internal call when both of these hold:
   - measurement on the target environment shows the REST hop materially contributes to latency or CPU, for example a p95 or CPU cost attributable to serialization or connection handling on the path;
   - the call is internal only, with no browser, partner or gateway consumer.

   Likely candidates are the per-request authorization decision from controls and ledger posting commands from payments and finance.
4. **A gRPC adoption brings matching guarantees:**
   - protobuf contracts in `contracts/proto/`, owned per service;
   - `buf lint` and `buf breaking` in CI, mirroring the OpenAPI drift checks;
   - deadlines and cancellation propagated from the incoming request;
   - the same idempotency keys and actor context as the REST operation it replaces.

   The REST operation stays until every caller has moved.
5. **GraphQL is not adopted.** It overlaps with the BFFs, which already compose screen-shaped responses such as `/api/v1/consumer`. It would also add per-field authorization, query-cost limits, persisted-query management and weaker HTTP caching for little gain. Revisit only if many independent clients need differently shaped reads; even then it would sit inside a BFF, never as the public API.

## Consequences

- **No new toolchain** during ADR 0003's program. gRPC tooling arrives only with the first call that meets the criteria.
- **One contract format per boundary:** OpenAPI for HTTP, AsyncAPI for events, protobuf only for the few internal gRPC calls.
- **Gateway unaffected.** The library-tools gateway stays HTTP-only; gRPC traffic stays inside the cluster (service-to-service, or behind a mesh in Kubernetes).
- **The criteria are evidence-based**, consistent with ADR 0002: no protocol change is made for an unmeasured benefit.

## Application (2026-12-04)

| Decision | State after the refactoring |
| --- | --- |
| REST + OpenAPI for public, partner, mobile and BFF-to-service traffic | As built. 251 public route patterns in `contracts/openapi/implemented.json`, partitioned per service. 152 internal operations in `contracts/openapi/internal/` |
| Events for state propagation | As built. 30 event types from 8 producers on RabbitMQ, listed in `contracts/events/catalog.json`, which generates the AsyncAPI document. P5 used events and read models wherever a caller did not need an immediate answer, for example data's identity, notices and quality cases |
| GraphQL | Not adopted. `scripts/contracts.py` fails on a GraphQL schema or dependency |
| gRPC | Not adopted: no call meets criterion 3. Its first condition needs measurement on the target environment, and no load or performance test has been run (they run only at the product owner's request). `scripts/contracts.py` admits protobuf only in `contracts/proto/` with `buf.yaml` and `buf lint` and `buf breaking` in CI, so the first adoption must bring its guarantees |

**Rule 2 applied to every synchronous call.** Each internal operation now records in its contract why it is synchronous rather than an event and a read model (`x-synchronous`). `scripts/contracts.py` refuses an internal operation without a reason, and a GET labelled as a command.

| Reason | Count | Meaning | Why not an event |
| --- | ---: | --- | --- |
| `command` | 46 | Changes the owner's state (postings, holds, publications, approvals, links, cases) | The caller needs the outcome; Core stays the only money authority |
| `fact-cut` | 41 | Authoritative facts at a recorded cut or cursor (reports, reconciliation, jobs, KPIs, exports, traces) | Reproducibility needs the owner's facts at that cut, not a projection with its own lag |
| `decision` | 38 | Authorization or current state the caller acts on at once (persons, roles, authority, account state, approvals, step-ups) | Re-checked in SQL after locks. A copy would be stale and break revocation timing (AT-14) |
| `query` | 11 | A user's read served from the owner's record without a copy | Candidates for read models (below) |
| `receipt` | 10 | A command's outcome by business key, read to recover a lost response | Must be the owner's authoritative record |
| `projection-source` | 6 | The owner's record read by a worker after an event | Events carry only minimized opaque references, so personal and financial detail is not broadcast |

**Read-model candidates.** These are the 11 `query` operations.
- **Stay synchronous:**
  - restricted evidence (`controls /evidence/{id}`) must not be copied;
  - the authoritative balance (`ledger /accounts/{id}/balance`) is the figure spending relies on;
  - the preview material (`ledger /periodic-accounts/{id}/disclosures/{policy}`) is archived by documents exactly as the ledger approved it.
- **Could become read models:**
  - terms in force (`documents /products/{id}/terms`);
  - a person's accounts, history and profile (`ledger /people/{person}/accounts`, `/accounts/{id}/history`, `/profile`);
  - finance's periodic bases (`ledger /finance/periodic-bases`, `/finance/periodic-bases/{id}`);
  - the partner views (`payments /partner/beneficiaries`, `/partner/payments/{id}`).
  
  None is converted now. Each is one request-time hop, and conversion trades freshness for a new projection to own. The evidence-based rule above (and ADR 0002) applies: convert one when an availability or latency need is measured. Drill S2 shows what an owner's outage means for its callers: they answer 503.

