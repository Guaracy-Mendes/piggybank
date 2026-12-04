# Domain services runbook

How to run, watch and recover the seven domain services after the microservices refactoring ([ADR 0003](../decisions/0003-microservices-architecture.md)). Read it with the [Kubernetes runbook](kubernetes.md) (cluster layout), the [local deployment runbook](local-deployment.md) (compose), the [event replay runbook](event-replay.md) (quarantine and replay) and the [on-call runbook](oncall.md) (paging). Synthetic local profile only.

## 1. The services

Each domain service is one `bank-api` process and one `bank-worker` process started with `BANK_SERVICE=<service>`. Each holds only the database roles of the modules it owns plus the shared platform runtime (jobs, operations, rate limits). `Module::connect` refuses anything else. Local launchers use the ports below. In Kubernetes every API listens on 4200 and every worker on 4210, each behind its own Service.

| Service | Owns (modules / schemas) | API port | Worker port | Publishes (exchange `piggybank.<producer>`) | Consumes (queues) |
| --- | --- | --- | --- | --- | --- |
| controls | `identity`, `controls` | 4201 | 4211 | controls | `controls-monitoring-v1`, `controls-data-quality-v1`, `controls-audit-v1`, `controls-finance-cases-v1` |
| onboarding | `journeys` (and the `platform` runtime it shares) | 4202 | 4212 | journeys, platform | none |
| ledger | `core`, the only money authority | 4203 | 4213 | core | none |
| documents | `documents` | 4204 | 4214 | documents | `documents-ledger-v1` |
| data | `data` | 4205 | 4215 | data | `data-operation-v1`, `data-core-v1`, `data-security-v1`, `data-identity-v1`, `data-notices-v1`, `data-cases-v1` |
| payments | `payments`, `simulator` | 4206 | 4216 | payments | none |
| finance | `finance` | 4207 | 4217 | finance | `finance-cases-v1` |

`api-router` (:4190 locally) sends each public path to its owner using [`contracts/openapi/services/index.json`](../../contracts/openapi/services/index.json) and marks the answer with `x-served-by: <service>-service`. Services reach each other only through the owners' internal APIs under `/internal/v1/<owner>/`, which [`contracts/openapi/internal/`](../../contracts/openapi/internal/README.md) documents. Every service asks controls for persons and authorization decisions, and the ledger for accounts, authority and periodic facts. Controls asks data, finance and onboarding for operations facts. The [event catalog](../../contracts/events/catalog.json) and the generated [AsyncAPI document](../../contracts/asyncapi/piggybank.asyncapi.yaml) list every event and binding.

Models: [containers](../implementation/current-containers.svg), [Kubernetes deployment](../implementation/current-kubernetes-deployment.svg), [decoupled call](../implementation/current-internal-call.svg) and [event flow](../implementation/current-event-flow.svg).

## 2. Health

| Check | Command | Healthy answer |
| --- | --- | --- |
| A service is alive | `curl -fsS http://127.0.0.1:<api port>/health/live` | 200 |
| A service can work | `curl -fsS http://127.0.0.1:<api port>/health/ready` | 200 (database, broker and issuer reachable) |
| A worker is alive | `curl -fsS http://127.0.0.1:<worker port>/health/live` | 200 |
| Every owner is reachable from the router | `curl -sS http://127.0.0.1:4190/router/health/ready` | 200 with `"status":"ready"`. A 503 lists `dependencies` with `false` for each unreachable service |
| Who answered a public call | `curl -sSI .../api/v1/... \| grep -i x-served-by` | The owning service. No header means the router answered with its own error |
| Kubernetes | `python3 scripts/kubernetes.py status` | Every pod `Running` and ready |

## 3. Symptoms and actions

| Symptom | Meaning | Action |
| --- | --- | --- |
| Public calls answer 503 **without** `x-served-by` | The router could not reach the owner (transport failure), or its breaker is open: it opens after 5 consecutive transport failures and probes again after 10 s. | Check the owner's `/health/live` and logs, then restart it (`kubectl -n piggybank rollout restart deployment/<service>-service`, or restart the local process). The breaker closes on the first successful probe. Commands are never retried by the router. Clients retry with the same `Idempotency-Key`, which replays the original answer. |
| Public calls answer 504 without `x-served-by` | The owner accepted the call but did not answer within the router's timeout. | Treat the outcome as unknown. Query the resource (or retry with the same key) before acting again. Look for lock waits in the owner's database (`pg_stat_activity`). |
| Public calls answer 503 **with** `x-served-by: <caller>` | The caller is up, but an owner it asks over an internal API is not, or that owner refused the caller's service token. | Find the owner in the caller's log (the internal path names it, for example `/internal/v1/ledger/...`), then check that owner's health. If the owner is healthy, check the service client: the `bank-worker` client of the workforce realm must issue tokens with the `bank-service` audience. |
| 404 / 403 / 409 with `x-served-by` | A domain answer from the owner, passed through unchanged by internal callers. | Not an outage. Investigate as a business refusal. |
| A process exits at start with `the <service> service does not own the <module> module; use its owner's internal API` | Wiring asked a decoupled service for another owner's database role. | A code or configuration defect: do not hand the service the other role. Route the read through the owner's internal API and add it to the owner's internal contract first. |
| `make ci` fails at `data-coupling` | A SQL function now reads another service's schema. | Replace the read with a fact the owner reports, as in P5 steps 9A–9E. The baseline is 0 and may not grow. |
| `make contracts` fails with an event-catalog message | Code stages an unlisted event, a listed event is no longer staged, a queue binds an unlisted key, or the AsyncAPI document is stale. | Change [`contracts/events/catalog.json`](../../contracts/events/catalog.json) first (API first), then run `python3 scripts/event_catalog.py`. |
| Rows in `<producer>.outbox` with `delivered_at IS NULL` keep growing | The producer's worker is down or cannot reach RabbitMQ. Commits stay durable. | Restart the producer's worker (the ledger's worker relays `core.outbox`). Check RabbitMQ (`podman exec piggybank-rabbitmq-1 rabbitmq-diagnostics ping`). The backlog drains in order, and consumers drop duplicates by inbox receipt. |
| A queue's ready count keeps growing | The consuming service's worker is down or failing. | Restart that worker. Events wait in the durable quorum queue. Rejections after bounded attempts go to the dead-letter queue, and quarantined events are replayed only through the controlled replay ([event replay runbook](event-replay.md)). |
| Projections lag behind Core | Consumer backlog, or a quarantined event (version gap or conflicting identity). | Follow the data-quality section of the [event replay runbook](event-replay.md). Never edit a projection by hand. |

## 4. Restart and roll out one service

1. Check that the change is compatible: migrations are expand-only and locked (`python3 scripts/migrations.py check`). Internal contracts may only add paths or optional fields while callers on the previous version still run.
2. Restart or roll out the API first, then the worker. Each service is independent, so no other service restarts.
3. Watch `/health/ready` of the service and `/router/health/ready`.
4. Confirm with one owned public read that `x-served-by` names the service.
5. In Kubernetes, rollouts surge a new pod before stopping the old one (`maxUnavailable: 0`), so a rollout does not interrupt the service. PodDisruptionBudgets allow at most one unavailable pod per workload, so draining a node does interrupt a workload that runs a single replica until it reschedules. HPAs scale the gateway, iam, both BFFs, the router and the seven domain APIs between 1 and 3 replicas. Workers run one replica each, and their jobs are leased and fenced.

## 5. Resilience drills

`python3 tests/resilience/service_drills.py` (CI step `service-drills`) runs the split topology on an isolated database and records:

- **S1:** each domain service is killed in turn. Its paths answer the router's 503 envelope at once, every other service stays live, and it serves again after restart.
- **S2:** when the ledger is down, documents answers 503 from its own process; when controls is down, the ledger does. Both recover with the owner.
- **S3:** the ledger's worker is killed while Core keeps committing. The events wait in `core.outbox` and are projected exactly once after restart.
- **S4:** the data worker is killed. The queue holds the events, and the projection catches up exactly once.

Financial invariants are checked after every drill. The co-located drills D1–D5 (`tests/resilience/drills.py`) cover API and worker crashes, broker and issuer pauses, and provider loss. Neither set is a load test, and neither covers multi-zone or regional recovery.
