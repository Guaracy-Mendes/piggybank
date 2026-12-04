# Internal service APIs

API first (ADR 0003, P5 later steps): what an owning service offers other domain services, authored here as
`<owner>.openapi.json` before the code. Paths live under `/internal/v1/<owner>/` and are implemented in
[`apps/bank-api/src/internal.rs`](../../../apps/bank-api/src/internal.rs); `make contracts` checks that every route
there is declared in its owner's file with the same methods, and that none of them appears in the public contract.

- They are never routed by the gateway or api-router: the public partition (`../services/index.json`) does not list them.
- Callers authenticate as a first-party service (client-credentials token of `bank-worker`, audience `bank-service`).
- Calls that act for someone carry the actor the caller built from verified identity in `x-bank-actor`
  (base64url JSON). The owner trusts it only together with a valid service token and applies the same authorization
  and invariants as its public routes.
- Every operation says why it is synchronous rather than an event and a read model (`x-synchronous`: `command`, `decision`, `receipt`, `fact-cut`, `projection-source` or `query`; ADR 0004 rule 2). `make contracts` refuses an operation without a reason. Prefer an event and a read model for a new need unless one of these applies.
- Errors are status codes only; the caller maps them back to its own public error (`bank_platform::remote::status_of`).
- Reads may be retried once on connection failure; commands are never retried by the client and carry their own
  idempotency (request keys or approval proposals).
