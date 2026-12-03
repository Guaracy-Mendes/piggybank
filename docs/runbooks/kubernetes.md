# Kubernetes runbook (local kind and cloud overlay)

This runbook covers P7 of the [microservices program](../implementation/MICROSERVICES_PROGRAM.md) and
[ADR 0003](../decisions/0003-microservices-architecture.md). The Compose stack ([local development](local-development.md))
stays the day-to-day environment. The kind cluster runs the same deployables as Kubernetes workloads, with the
platform services that need the Kubernetes API (configuration-service and discovery-service). Everything is
synthetic: TST has no monetary value, and every credential in the local overlay is a documented synthetic value.

## 1. Layout

| Path | Contents |
| --- | --- |
| `scripts/kubernetes.py` | The specification the base is generated from, the policy check, and the cluster lifecycle (`up`, `smoke`, `status`, `down`). |
| `infra/kubernetes/base/` | Generated manifests, one directory per component. Do not edit by hand: change the specification and run `make kubernetes`. `make kubernetes-check` fails when they drift. |
| `infra/kubernetes/overlays/local-kind/` | Synthetic Secrets, loopback NodePorts, and operator access to PostgreSQL and RabbitMQ from the host. |
| `infra/kubernetes/overlays/cloud/` | The forward deployment target: registry images, public HTTPS names through an Ingress, two replicas, Keycloak in production mode, and no Secrets (the cluster's secret manager supplies them). |
| `infra/kubernetes/kind/cluster.yaml` | One-node kind cluster that publishes the NodePorts on 127.0.0.1. |
| `infra/kubernetes/images/` | Containerfiles: `runtime` (all Rust binaries), `web` (`portals` nginx and `ssr` renderer targets), `keycloak` (realms and theme baked in). The library-tools platform images use `infra/platform/Containerfile`. |
| `scripts/kind.sh` | Downloads kind v0.33.0 (checksum-verified) into `.cache/kind` and runs it with the Podman provider. |

## 2. Workloads

Namespace `piggybank`. Each workload has its own ServiceAccount, a restricted security context (non-root, no privilege
escalation, all capabilities dropped, RuntimeDefault seccomp, read-only root file system except PostgreSQL's data
directory, RabbitMQ and Keycloak), resource requests and a memory limit, readiness and liveness probes, a
PodDisruptionBudget and a NetworkPolicy. Stateless services also have a HorizontalPodAutoscaler (1 to 3 replicas
locally, 2 to 6 in the cloud overlay). kind has no metrics-server, so the local autoscalers report unknown metrics and
stay at their minimum.

| Tier | Workloads |
| --- | --- |
| Data | `postgres` and `rabbitmq` StatefulSets; the `evidence` volume (case and journey evidence files) |
| Identity | `keycloak` (token engine), `iam` (iam-service, the public issuer on port 18280) |
| Edge | `gateway`, `customer-web` and `staff-web` (nginx: SPA assets, the portal root from the BFF's SSR renderer, the channel trust boundary) |
| Platform | `notification-service`, `configuration-service`, `discovery-service` |
| App | `customer-bff` and `workforce-bff` (each with a pod-local SSR renderer), `api-router`, seven `<domain>-service` and seven `<domain>-worker` Deployments, `provider-simulator` |
| Jobs | `migrate` (bank-migrate), `platform-bootstrap` (projects the session key ring) |

### Network policy

Ingress is denied by default. The gateway, the portals and the issuer accept traffic from anywhere; everything else
accepts only its callers: the gateway reaches the BFFs and the router, the BFFs reach the router, the router reaches
the domain services, the domain pods reach the notification service and the provider simulator, and application pods
reach PostgreSQL and RabbitMQ. Workers accept no connections. The local overlay also lets the host reach PostgreSQL
and RabbitMQ through their loopback NodePorts, for `make dev-seed`, the database setup and diagnostics.

### The issuer address inside the cluster

Tokens name the issuer `http://127.0.0.1:18280`, the address browsers use. Every pod that validates or requests
tokens runs the `platform-agent` as a native sidecar, which forwards its own `127.0.0.1:18280` to the `iam` Service.
The issuer, the redirect URIs and `make identity-setup` therefore work unchanged. The cloud overlay uses a public HTTPS
issuer and turns the forward off (`AGENT_FORWARD=`).

### Session keys through configuration-service

The BFF and service pods read their session key ring from `BANK_SESSION_KEYS_FILE`. It reaches them like this:

1. The `platform-bootstrap` Job seals the key ring with the key-encryption key (`platform-kek`, AES-256-GCM, bound to
   the property name) and stores the ciphertext in configuration-service (`storageTarget: SECRET`), authenticated by a
   client-credentials token from the workforce realm's `platform-agent` client.
2. configuration-service projects it as the Secret `pecai-<platform tenant>-session-keys`. That Secret holds only
   ciphertext.
3. Each pod's agent opens it into an in-memory file before the application starts, and checks it every 15 seconds,
   so a rotated key ring arrives without a restart.

configuration-service and discovery-service verify platform tokens with the workforce realm's signing key. `up`
stores it as the `platform-jwt` Secret after the realm exists.

### Registration through discovery-service

`provider-simulator` has no static Service. Its agent registers the pod with discovery-service, which creates the
selectorless `provider-simulator` Service, an EndpointSlice and Endpoints, heartbeats `/health/live`, and removes the
registration when the pod stops. The domain services reach it as `http://provider-simulator:4182`, as they would an
external provider registered the same way.

### Client addresses behind proxies

Every request reaches a domain service through the gateway, a BFF or the router. With `BANK_TRUSTED_PROXIES` set (the
pod network, `10.244.0.0/16` in kind), bank-api and the BFFs take the right-most `X-Forwarded-For` address that is not
a trusted proxy as the client, for rate limiting. Without it (the Compose stack) the TCP peer is the client, as before.
Requests from the portals carry the portal pod's address, because the gateway replaces `X-Forwarded-For` with its own
peer; locally that matches the Compose stack, where every client is 127.0.0.1. In the cloud, the ingress controller
is the outermost trusted proxy.

## 3. Prerequisites

- Podman (rootless) with cgroup v2 delegation of cpu, memory and pids (`cat /sys/fs/cgroup/user.slice/user-$(id -u).slice/cgroup.controllers`).
- `kubectl` 1.36 or later (it includes kustomize). Python 3 with PyYAML.
- About 6 GB of free memory for the cluster, and the Rust and Node toolchains the Compose stack already uses.
- The Compose stack stopped (`make dev-down`): both publish the same loopback ports. `up` refuses to start otherwise.

## 4. Bring it up

```sh
make dev-down          # the Compose stack uses the same ports
make kind-up           # build images, create the cluster, deploy and bootstrap (about 9 minutes with cached images; first image builds add about 20)
make kind-smoke        # API and browser checks against the cluster
make kind-status       # pods
```

`make kind-deploy` skips the image builds. `up` runs these steps, and each can be repeated:

1. Builds the images with Podman and loads them into the kind node.
2. Applies the local overlay and waits for PostgreSQL and RabbitMQ.
3. Creates the service roles and databases (`scripts/database.py` through `kubectl exec`), then restarts the workloads that started before them. Before each wait, pods in crash-loop backoff are restarted, because a dependency that arrives later would otherwise wait out the kubelet's backoff.
4. Re-runs the migration Job and waits for Keycloak, iam-service and the migrations.
5. Configures the realms and clients (`scripts/identity.py`, unchanged), then stores the workforce signing key as `platform-jwt`.
6. Runs the bootstrap Job, which projects the session key ring.
7. Seeds the synthetic workforce fixtures (`scripts/seed.py` with `BANK_POSTGRES_EXEC` pointing at the pod).
8. Waits for every Deployment to be ready.

Then the portals are at http://127.0.0.1:4300 (customer) and http://127.0.0.1:4301 (staff), the API at
http://127.0.0.1:4180 and the issuer at http://127.0.0.1:18280.

## 5. Checks

| Command | What it checks |
| --- | --- |
| `make kubernetes-check` | The base matches its specification; both overlays render; every workload has its own ServiceAccount, a restricted security context, resources, probes, a PDB and a NetworkPolicy; no inline secret values; pinned images; cloud images come from a registry and no cloud Service is a NodePort. Runs in CI. |
| `python3 scripts/kubernetes.py smoke` | Readiness through gateway, router and services; each channel's BFF answers in the requested language; both portal roots are server-rendered; the customer portal refuses workforce routes; issuer discovery; a platform token cannot call banking APIs; the simulator is registered through discovery-service; the projected session keys are ciphertext only. |
| `playwright.kind.config.ts` | Browser sign-in through the issuer on both channels, the server-rendered root with the session, an account opened across the onboarding, ledger and controls services and activated by their workers, and language selection. |

## 6. Operate

- **Logs:** `kubectl --context kind-piggybank -n piggybank logs deploy/<name> [-c <container>]` (the agent container is `platform-agent`).
- **Database:** `psql postgres://dev_admin:synthetic-admin-only@127.0.0.1:15432/piggybank`, as with Compose.
- **Restart a workload:** `kubectl --context kind-piggybank -n piggybank rollout restart deploy/<name>`.
- **Rotate the session key ring:** put the new ring (new key first, old keys after) in `session-keys-bootstrap`, then delete and re-apply the `platform-bootstrap` Job. The agents pick it up within 15 seconds.
- **Remove everything:** `make kind-down` deletes the cluster and its volumes. The Compose volumes are untouched.

## 7. Cloud overlay

`kubectl kustomize --load-restrictor LoadRestrictionsNone infra/kubernetes/overlays/cloud` renders the cloud
deployment. It replaces the sealed schema-56 VM package ([deployment package](../deployment/README.md)) as the
forward target, but it is a template, not a qualified environment. Before using it:

- Set the image tags or digests from the release pipeline (`kustomize edit set image`).
- Replace the `*.piggybank.example` names, the ingress class and the `BANK_TRUSTED_PROXIES` pod network.
- Create the Secrets listed at the top of its `kustomization.yaml` from the cluster's secret manager.
- Replace the in-cluster PostgreSQL and RabbitMQ with managed services if available. Production remains blocked on
  DEC-07 and DEC-12.
- Know what the application still assumes. It accepts only `BANK_PROFILE=local`, and its session cookies are built
  for loopback HTTP (no `Secure` attribute, no public-domain scoping). Public HTTPS names render and route, but Secure
  cookies, qualified providers and the other items in the [deployment package limits](../deployment/README.md) are
  still open work.
