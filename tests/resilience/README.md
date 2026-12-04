# Resilience drills (WP-30)

`tests/resilience/drills.py` starts its own disposable database and runs the API, worker and provider simulator as
separate processes on ports 4180–4182, so each process can be killed on its own. RabbitMQ and Keycloak are paused and
resumed through podman, and are always resumed in `finally`.

```sh
cargo build -p bank-api -p bank-worker -p provider-simulator
make test-resilience
```

| Drill | Fault | What must hold |
| --- | --- | --- |
| D1 | Worker SIGKILL while Core keeps committing | Events wait in the outbox. After restart they publish and are projected exactly once. |
| D2 | API SIGKILL during 20 concurrent payment commands | Every acknowledged command is still queryable. Same-key retries return the same payment. At most one intent exists per quote. |
| D3 | RabbitMQ paused | Core commits stay durable and the outbox backlog drains after resume. |
| D4 | Keycloak paused | The API stays live. Protected calls fail closed with the standard error envelope only. Sign-in recovers. |
| D5 | Rail provider SIGKILL before an approved payment is submitted | The payment never reports SETTLED while the provider is down. After restart, recovery settles it once. |

## Per-service drills (P8)

`tests/resilience/service_drills.py` runs the split topology on its own disposable database: `api-router` on 4190,
the seven domain services on 4201–4207 and their workers on 4211–4217 (each with only its own database role), and the
provider simulator on 4182. See the [domain services runbook](../../docs/runbooks/microservices.md).

| Drill | Fault | What must hold |
| --- | --- | --- |
| S1 | Each domain service SIGKILLed in turn | Its paths answer the router's 503 envelope at once (never a hang, a 500 or another service's answer). Every other service stays live. After restart its paths are served by it again (`x-served-by`). |
| S2 | An owner that a caller asks over its internal API SIGKILLed (ledger for documents, controls for the ledger) | The caller answers 503 with the standard envelope from its own process, never a domain status such as 409, and recovers with the owner. |
| S3 | The ledger's worker (the `core.outbox` relay) SIGKILLed while Core keeps committing | Events wait in the outbox and the projection does not advance. After restart they are projected exactly once. |
| S4 | The data worker (the consumer) SIGKILLed | The relay still publishes and the quorum queue holds the events. After restart the projection catches up exactly once. |

S2 found that an unreachable owner reached customers as 409 Conflict. Internal-call failures that are not the owner's
answer now surface as 503, and every route error mapper keeps an owner's status.

The ledger invariants are asserted after every drill:
- every journal batch balances;
- booked balances equal the journal sums;
- no economic posting is duplicated.

Related drills live elsewhere:
- Backup and restore: `tests/integration/deployment/operations.py`.
- Lost responses and timeouts from slow or unresponsive providers, using the simulator's `LOST_RESPONSE` and
  `BEFORE_ACCEPT_TIMEOUT` modes: the payments, controls and finance database suites.

**Scope.** These are local, single-host drills that kill processes and pause containers. They are not multi-zone or
regional failover, and they do not verify NFR-06 (RTO/RPO) or NFR-07 (zone loss). Those objectives need the
production topology in WP-31/WP-32.
