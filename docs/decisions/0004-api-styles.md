# ADR 0004 — API styles: REST and events now, gRPC only where measured, no GraphQL

**Date:** 2026-12-02. **Status:** Deferred. The product owner accepted the direction on 2026-12-02 for future enhancement. It is taken up only after the [microservices program](../implementation/MICROSERVICES_PROGRAM.md) (ADR 0003, P0–P8) is finished, and changes nothing during that program.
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
