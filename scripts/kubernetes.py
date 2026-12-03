#!/usr/bin/env python3
"""Kubernetes deployment for Piggybank (ADR 0003, P7).

    python3 scripts/kubernetes.py generate   # write infra/kubernetes/base from the specification below
    python3 scripts/kubernetes.py check      # base is up to date, overlays render, every workload meets the policy
    python3 scripts/kubernetes.py up         # kind cluster on Podman, images, deploy, bootstrap (local overlay)
    python3 scripts/kubernetes.py smoke      # health, routing, platform services and sign-in through the cluster
    python3 scripts/kubernetes.py status     # pods in the piggybank namespace
    python3 scripts/kubernetes.py down       # delete the kind cluster (its volumes go with it)

The base is generated so that every workload gets the same hardening: a ServiceAccount without a token unless it
needs the Kubernetes API, a restricted security context, resource requests and limits, liveness and readiness
probes, a PodDisruptionBudget and a NetworkPolicy. The files are committed and reviewed like any manifest; `check`
fails when they drift from this specification.

The local overlay maps the same loopback ports as the Compose stack (4180, 4300, 4301, 18280, 15432, 14672, 14673), so
issuer redirects, `make identity-setup` and `make dev-seed` work unchanged. Stop the Compose stack first.
"""
from __future__ import annotations

import base64
import json
import os
import subprocess
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

import yaml

sys.path.insert(0, str(Path(__file__).resolve().parent))
import services  # noqa: E402  (the Rust service catalogue, as the local launchers read it)

ROOT = Path(__file__).resolve().parents[1]
K8S = ROOT / "infra/kubernetes"
BASE = K8S / "base"
NAMESPACE = "piggybank"
CLUSTER = "piggybank"
CONTEXT = f"kind-{CLUSTER}"
VERSIONS = json.loads((ROOT / "infra/versions.json").read_text())
PLATFORM_TENANT = "5f0c2a9e-3b1d-4c7a-9e21-7d4b8a6c1f00"
ISSUER = "http://127.0.0.1:18280"
DOMAIN = services.DOMAIN
MODULES = ["platform", "identity", "core", "controls", "journeys", "payments", "finance", "documents", "data", "simulator"]
POD_CIDR = "10.244.0.0/16"  # kind's default pod subnet: the gateway, BFF and router pods are the trusted proxies

# Images. Local builds are tagged :local and loaded into kind; the cloud overlay replaces them with registry digests.
RUNTIME = "localhost/piggybank-runtime:local"
PORTALS = "localhost/piggybank-portals:local"
SSR = "localhost/piggybank-ssr:local"
KEYCLOAK = "localhost/piggybank-keycloak:local"
PLATFORM = {s: f"localhost/piggybank-{s}:local" for s in
            ["iam-service", "gateway-service", "notification-service", "configuration-service", "discovery-service"]}
LOCAL_IMAGES = [RUNTIME, PORTALS, SSR, KEYCLOAK, *PLATFORM.values()]


# ----------------------------------------------------------------------------------------------------------------------
# Building blocks
# ----------------------------------------------------------------------------------------------------------------------

def labels(name: str, tier: str) -> dict:
    return {"app.kubernetes.io/name": name, "app.kubernetes.io/part-of": "piggybank", "piggybank.io/tier": tier}


def meta(name: str, tier: str) -> dict:
    return {"name": name, "labels": labels(name, tier)}


def secret_env(name: str, secret: str, key: str) -> dict:
    return {"name": name, "valueFrom": {"secretKeyRef": {"name": secret, "key": key}}}


def plain(env: dict) -> list:
    return [{"name": k, "value": str(v)} for k, v in env.items()]


def http_probe(path: str, port: str | int, period: int = 10, failures: int = 3, delay: int = 0) -> dict:
    probe = {"httpGet": {"path": path, "port": port}, "periodSeconds": period, "timeoutSeconds": 3,
             "failureThreshold": failures}
    if delay:
        probe["initialDelaySeconds"] = delay
    return probe


def exec_probe(command: list, period: int = 10, failures: int = 3, timeout: int = 5) -> dict:
    return {"exec": {"command": command}, "periodSeconds": period, "timeoutSeconds": timeout, "failureThreshold": failures}


def restricted(user: int | None = None, read_only: bool = True) -> dict:
    context = {"allowPrivilegeEscalation": False, "readOnlyRootFilesystem": read_only, "runAsNonRoot": True,
               "capabilities": {"drop": ["ALL"]}}
    if user is not None:
        context["runAsUser"] = user
    return context


def resources(cpu: str, memory: str, memory_limit: str) -> dict:
    return {"requests": {"cpu": cpu, "memory": memory}, "limits": {"memory": memory_limit}}


ENVIRONMENT = "piggybank-environment"


def setting(name: str, key: str | None = None) -> dict:
    """An environment variable from the shared ConfigMap, which each overlay adjusts (issuer, origins, proxies)."""
    return {"name": name, "valueFrom": {"configMapKeyRef": {"name": ENVIRONMENT, "key": key or name}}}


DATABASE_ENV = [secret_env("DATABASE_URL", "database-urls", "platform")] + [
    secret_env(f"BANK_{m.upper()}_DATABASE_URL", "database-urls", m) for m in MODULES]


def database_env(service_name: str) -> list[dict]:
    """A decoupled domain service holds only its own modules' roles plus the platform runtime (P5, ADR 0003)."""
    allowed = services.database_modules(service_name)
    if allowed is None:
        return DATABASE_ENV
    return [secret_env("DATABASE_URL", "database-urls", "platform")] + [
        secret_env(f"BANK_{m.upper()}_DATABASE_URL", "database-urls", m) for m in MODULES if m in allowed]
BROKER_ENV = [secret_env("RABBITMQ_URL", "rabbitmq", "url")]
# The shared, non-secret settings. Application containers take all of them (envFrom); platform containers reference
# the keys they need. The cloud overlay merges its public addresses over these loopback defaults.
SETTINGS = {
    "BANK_PROFILE": "local",
    "OIDC_ISSUER": f"{ISSUER}/realms/customers",
    "BANK_ISSUER_BASE": ISSUER,
    "BANK_PUBLIC_BASE": "http://127.0.0.1:4180",
    "BANK_CUSTOMER_WEB_ORIGIN": "http://127.0.0.1:4300",
    "BANK_WORKFORCE_WEB_ORIGIN": "http://127.0.0.1:4301",
    "BANK_TRUSTED_PROXIES": POD_CIDR,
    "BANK_SESSION_KEYS_FILE": "/run/materialized/session-keys",
    # A subdirectory the services create and own: they restrict the store root to 0700, and local volume roots
    # belong to root.
    "BANK_EVIDENCE_DIR": "/var/lib/piggybank/evidence/store",
    "BANK_DB_POOL_MAX": "3",
    # Synthetic provider endpoints must be loopback (a guard in the services): each domain pod's agent forwards
    # 127.0.0.1:4182 to the provider-simulator registration, so the defaults (http://127.0.0.1:4182) stay in force.
    "BANK_NOTIFICATION_URL": "http://notification-service:4183",
    # Functional browser suites share one client address across many synthetic people (as in the Compose stack).
    "BANK_RATE_LIMIT": "5000",
    "RUST_LOG": "warn",
    # Not read by the Rust services; referenced by key from platform containers.
    "PLATFORM_TOKEN_ISSUER": f"{ISSUER}/realms/workforce",
    "AGENT_TOKEN_URL": f"{ISSUER}/realms/workforce/protocol/openid-connect/token",
    # Loopback issuer inside every pod (the same address browsers use); empty where the issuer is a public name.
    "AGENT_FORWARD": "127.0.0.1:18280=iam:18280",
}
APP_ENV_FROM = [{"configMapRef": {"name": ENVIRONMENT}}]


def agent(register: str | None = None, materialize: bool = True, forwards: list[str] | None = None) -> dict:
    """The platform-agent native sidecar: issuer loopback, session keys from configuration-service, registration."""
    env = {"AGENT_READY_FILE": "/run/agent/ready", "AGENT_CLIENT_ID": "platform-agent",
           "AGENT_CLIENT_SECRET_FILE": "/etc/platform-agent/client-secret"}
    mounts = [{"name": "agent", "mountPath": "/run/agent"},
              {"name": "platform-agent", "mountPath": "/etc/platform-agent", "readOnly": True}]
    if materialize:
        env.update({"AGENT_MATERIALIZE": "session-keys@/projected/session-keys=/run/materialized/session-keys",
                    "AGENT_KEK_FILE": "/etc/platform-kek/kek"})
        mounts += [{"name": "materialized", "mountPath": "/run/materialized"},
                   {"name": "session-keys", "mountPath": "/projected/session-keys", "readOnly": True},
                   {"name": "platform-kek", "mountPath": "/etc/platform-kek", "readOnly": True}]
    extra = [{"name": "POD_IP", "valueFrom": {"fieldRef": {"fieldPath": "status.podIP"}}},
             {"name": "POD_NAME", "valueFrom": {"fieldRef": {"fieldPath": "metadata.name"}}},
             setting("ISSUER_FORWARD", "AGENT_FORWARD"), setting("AGENT_TOKEN_URL"),
             # Kubernetes expands $(VAR) from the variables above; empty entries are ignored by the agent.
             {"name": "AGENT_FORWARD", "value": ",".join(["$(ISSUER_FORWARD)", *(forwards or [])])}]
    if register:
        env.update({"AGENT_REGISTER": register, "AGENT_DISCOVERY_URL": "http://discovery-service:9494"})
    return {"name": "platform-agent", "image": RUNTIME, "imagePullPolicy": "IfNotPresent", "restartPolicy": "Always",
            "command": ["platform-agent", "run"], "env": plain(env) + extra, "volumeMounts": mounts,
            "startupProbe": exec_probe(["platform-agent", "ready"], period=2, failures=150),
            "securityContext": restricted(), "resources": resources("10m", "16Mi", "64Mi")}


def agent_volumes(materialize: bool = True) -> list:
    volumes = [{"name": "agent", "emptyDir": {"medium": "Memory", "sizeLimit": "1Mi"}},
               {"name": "platform-agent", "secret": {"secretName": "platform-agent", "defaultMode": 0o400}}]
    if materialize:
        volumes += [{"name": "materialized", "emptyDir": {"medium": "Memory", "sizeLimit": "1Mi"}},
                    # The Secret configuration-service projects for the session-keys property (ciphertext only).
                    {"name": "session-keys", "secret": {"secretName": f"pecai-{PLATFORM_TENANT.replace('-', '')}-session-keys",
                                                        "defaultMode": 0o400}},
                    {"name": "platform-kek", "secret": {"secretName": "platform-kek", "defaultMode": 0o400}}]
    return volumes


def pod(name: str, tier: str, containers: list, *, init: list | None = None, volumes: list | None = None,
        fs_group: int | None = 10001, user: int | None = 10001) -> dict:
    spec = {"serviceAccountName": name, "automountServiceAccountToken": False, "enableServiceLinks": False,
            "securityContext": {"seccompProfile": {"type": "RuntimeDefault"}}, "containers": containers,
            "terminationGracePeriodSeconds": 40}
    if user is not None:
        spec["securityContext"].update({"runAsUser": user, "runAsGroup": user, "runAsNonRoot": True})
    if fs_group is not None:
        spec["securityContext"]["fsGroup"] = fs_group
    if init:
        spec["initContainers"] = init
    if volumes:
        spec["volumes"] = volumes
    return {"metadata": {"labels": labels(name, tier)}, "spec": spec}


def deployment(name: str, tier: str, template: dict, replicas: int = 1) -> dict:
    return {"apiVersion": "apps/v1", "kind": "Deployment", "metadata": meta(name, tier),
            "spec": {"replicas": replicas, "revisionHistoryLimit": 3,
                     "selector": {"matchLabels": {"app.kubernetes.io/name": name}},
                     "strategy": {"type": "RollingUpdate", "rollingUpdate": {"maxUnavailable": 0, "maxSurge": 1}},
                     "template": template}}


def statefulset(name: str, tier: str, template: dict, storage: str, mount: str) -> dict:
    template["spec"]["containers"][0].setdefault("volumeMounts", []).append({"name": "data", "mountPath": mount})
    return {"apiVersion": "apps/v1", "kind": "StatefulSet", "metadata": meta(name, tier),
            "spec": {"serviceName": name, "replicas": 1, "selector": {"matchLabels": {"app.kubernetes.io/name": name}},
                     "template": template,
                     "volumeClaimTemplates": [{"metadata": {"name": "data"}, "spec": {
                         "accessModes": ["ReadWriteOnce"], "resources": {"requests": {"storage": storage}}}}]}}


def service(name: str, tier: str, ports: list[tuple[str, int, int | str]]) -> dict:
    return {"apiVersion": "v1", "kind": "Service", "metadata": meta(name, tier),
            "spec": {"selector": {"app.kubernetes.io/name": name},
                     "ports": [{"name": n, "port": p, "targetPort": t, "protocol": "TCP"} for n, p, t in ports]}}


def account(name: str, tier: str, token: bool = False) -> dict:
    return {"apiVersion": "v1", "kind": "ServiceAccount", "metadata": meta(name, tier),
            "automountServiceAccountToken": token}


def disruption(name: str, tier: str) -> dict:
    # maxUnavailable keeps single-replica local workloads drainable; the cloud overlay raises replicas instead.
    return {"apiVersion": "policy/v1", "kind": "PodDisruptionBudget", "metadata": meta(name, tier),
            "spec": {"maxUnavailable": 1, "selector": {"matchLabels": {"app.kubernetes.io/name": name}}}}


def autoscaler(name: str, tier: str, maximum: int = 3) -> dict:
    return {"apiVersion": "autoscaling/v2", "kind": "HorizontalPodAutoscaler", "metadata": meta(name, tier),
            "spec": {"scaleTargetRef": {"apiVersion": "apps/v1", "kind": "Deployment", "name": name},
                     "minReplicas": 1, "maxReplicas": maximum,
                     "metrics": [{"type": "Resource", "resource": {"name": "cpu", "target": {
                         "type": "Utilization", "averageUtilization": 70}}}]}}


def allow(name: str, tier: str, ports: list[int], sources: list[dict] | None) -> dict:
    """Ingress to `name` on `ports` from pods matching any of `sources` (None: from anywhere, for public entries)."""
    rule: dict = {"ports": [{"protocol": "TCP", "port": p} for p in ports]}
    if sources is not None:
        rule["from"] = [{"podSelector": {"matchLabels": s}} for s in sources]
    return {"apiVersion": "networking.k8s.io/v1", "kind": "NetworkPolicy", "metadata": meta(name, tier),
            "spec": {"podSelector": {"matchLabels": {"app.kubernetes.io/name": name}}, "policyTypes": ["Ingress"],
                     "ingress": [rule]}}


def by_name(*names: str) -> list[dict]:
    return [{"app.kubernetes.io/name": n} for n in names]


SIMULATOR_FORWARD = "127.0.0.1:4182=provider-simulator:4182"
APP = {"piggybank.io/tier": "app"}
DOMAIN_PODS = [{"piggybank.io/role": "domain"}]


# ----------------------------------------------------------------------------------------------------------------------
# Components
# ----------------------------------------------------------------------------------------------------------------------

def postgres() -> dict:
    container = {"name": "postgres", "image": VERSIONS["images"]["postgres"], "imagePullPolicy": "IfNotPresent",
                 "args": ["-c", "max_connections=500"],
                 "env": [secret_env("POSTGRES_PASSWORD", "postgres-admin", "password")]
                 + plain({"POSTGRES_USER": "dev_admin", "POSTGRES_DB": "piggybank"}),
                 "ports": [{"name": "postgres", "containerPort": 5432}],
                 "readinessProbe": exec_probe(["pg_isready", "-U", "dev_admin", "-d", "piggybank"], period=5),
                 "livenessProbe": exec_probe(["pg_isready", "-U", "dev_admin", "-d", "piggybank"], period=15, failures=6),
                 "volumeMounts": [{"name": "bootstrap", "mountPath": "/docker-entrypoint-initdb.d", "readOnly": True},
                                  {"name": "run", "mountPath": "/var/run/postgresql"},
                                  {"name": "tmp", "mountPath": "/tmp"}],
                 "securityContext": restricted(999), "resources": resources("100m", "256Mi", "1Gi")}
    template = pod("postgres", "data", [container], user=999, fs_group=999,
                   volumes=[{"name": "bootstrap", "configMap": {"name": "postgres-bootstrap"}},
                            {"name": "run", "emptyDir": {}}, {"name": "tmp", "emptyDir": {}}])
    return {"postgres/statefulset.yaml": statefulset("postgres", "data", template, "5Gi", "/var/lib/postgresql"),
            "postgres/service.yaml": service("postgres", "data", [("postgres", 5432, "postgres")]),
            "postgres/serviceaccount.yaml": account("postgres", "data"),
            "postgres/pdb.yaml": disruption("postgres", "data"),
            "postgres/networkpolicy.yaml": allow("postgres", "data", [5432], [APP, *by_name(
                "keycloak", "iam", "notification-service", "configuration-service")]),
            "postgres/kustomization.yaml": kustomization(
                ["serviceaccount.yaml", "statefulset.yaml", "service.yaml", "pdb.yaml", "networkpolicy.yaml"],
                configmaps=[{"name": "postgres-bootstrap", "files": ["00-bootstrap.sql=../../../compose/bootstrap.sql"]}])}


def rabbitmq() -> dict:
    container = {"name": "rabbitmq", "image": VERSIONS["images"]["rabbitmq"], "imagePullPolicy": "IfNotPresent",
                 "env": [secret_env("RABBITMQ_DEFAULT_USER", "rabbitmq", "user"),
                         secret_env("RABBITMQ_DEFAULT_PASS", "rabbitmq", "password")],
                 "ports": [{"name": "amqp", "containerPort": 5672}, {"name": "management", "containerPort": 15672}],
                 "readinessProbe": exec_probe(["rabbitmq-diagnostics", "-q", "check_running"], period=10, timeout=10),
                 "livenessProbe": exec_probe(["rabbitmq-diagnostics", "-q", "ping"], period=20, failures=6, timeout=10),
                 "securityContext": restricted(100, read_only=False), "resources": resources("100m", "256Mi", "1Gi")}
    template = pod("rabbitmq", "data", [container], user=100, fs_group=101)
    template["spec"]["securityContext"]["runAsGroup"] = 101
    return {"rabbitmq/statefulset.yaml": statefulset("rabbitmq", "data", template, "2Gi", "/var/lib/rabbitmq"),
            "rabbitmq/service.yaml": service("rabbitmq", "data", [("amqp", 5672, "amqp"), ("management", 15672, "management")]),
            "rabbitmq/serviceaccount.yaml": account("rabbitmq", "data"),
            "rabbitmq/pdb.yaml": disruption("rabbitmq", "data"),
            "rabbitmq/networkpolicy.yaml": allow("rabbitmq", "data", [5672, 15672], [APP, *by_name("notification-service")]),
            "rabbitmq/kustomization.yaml": kustomization(["serviceaccount.yaml", "statefulset.yaml", "service.yaml",
                                                          "pdb.yaml", "networkpolicy.yaml"])}


def keycloak() -> dict:
    container = {"name": "keycloak", "image": KEYCLOAK, "imagePullPolicy": "IfNotPresent",
                 "args": ["start-dev", "--import-realm"],
                 "env": [secret_env("KC_DB_PASSWORD", "keycloak", "database-password"),
                         secret_env("KC_BOOTSTRAP_ADMIN_PASSWORD", "keycloak", "admin-password")]
                 + plain({"KC_DB": "postgres", "KC_DB_URL": "jdbc:postgresql://postgres:5432/keycloak",
                          "KC_DB_USERNAME": "keycloak", "KC_HEALTH_ENABLED": "true",
                          "KC_BOOTSTRAP_ADMIN_USERNAME": "local-admin",
                          # The JVM sizes its heap from the container limit; start-dev also runs the Quarkus build.
                          "JAVA_OPTS_KC_HEAP": "-XX:MaxRAMPercentage=50 -XX:InitialRAMPercentage=25"})
                 + [setting("KC_HOSTNAME", "BANK_ISSUER_BASE")],
                 "ports": [{"name": "http", "containerPort": 8080}, {"name": "management", "containerPort": 9000}],
                 "startupProbe": http_probe("/health/started", "management", period=5, failures=60),
                 "readinessProbe": http_probe("/health/ready", "management"),
                 "livenessProbe": http_probe("/health/live", "management", period=20, failures=6),
                 # Keycloak writes its build and cache under /opt/keycloak.
                 "securityContext": restricted(1000, read_only=False), "resources": resources("200m", "768Mi", "2Gi")}
    template = pod("keycloak", "identity", [container], user=1000, fs_group=1000)
    return component("keycloak", "identity", deployment("keycloak", "identity", template),
                     service("keycloak", "identity", [("http", 8080, "http")]),
                     allow("keycloak", "identity", [8080], by_name("iam")))


def iam() -> dict:
    container = {"name": "iam", "image": PLATFORM["iam-service"], "imagePullPolicy": "IfNotPresent",
                 "env": [secret_env("DATABASE_URL", "database-urls", "iam")] + plain({
                     "APP_ENV": "local", "HTTP_HOST": "0.0.0.0", "HTTP_PORT": "9191",
                     "KEYCLOAK_INTERNAL_URL": "http://keycloak:8080", "KEYCLOAK_REALM": "customers",
                     "KEYCLOAK_AUTOMATION_CLIENT_SECRET": "unused-password-api-disabled",
                     "KEYCLOAK_LOGIN_CLIENT_SECRET": "unused-password-api-disabled",
                     "NOTIFICATION_INTERNAL_TOKEN": "unused-password-api-disabled",
                     "PASSWORD_LOGIN_ENABLED": "false", "MANAGEMENT_API_ENABLED": "false", "CORS_ENABLED": "false",
                     "PROXY_ALLOWED_REALMS": "master,customers,workforce,partners",
                     "PROXY_BLOCK_PASSWORD_GRANT_REALMS": "customers,workforce,partners",
                     "DEFAULT_LOCALE": "pt-BR", "RUST_LOG": "iam_service=warn"})
                 + [setting("KEYCLOAK_PUBLIC_URL", "BANK_ISSUER_BASE")],
                 "ports": [{"name": "http", "containerPort": 9191}],
                 "readinessProbe": http_probe("/realms/customers/.well-known/openid-configuration", "http"),
                 "livenessProbe": http_probe("/health", "http", period=20),
                 "securityContext": restricted(), "resources": resources("50m", "64Mi", "256Mi")}
    template = pod("iam", "identity", [container])
    # Public: browsers sign in here, and every pod's platform-agent forwards its loopback issuer address here.
    return component("iam", "identity", deployment("iam", "identity", template),
                     service("iam", "identity", [("http", 18280, "http")]), allow("iam", "identity", [9191], None),
                     autoscale=True)


def gateway() -> dict:
    container = {"name": "gateway", "image": PLATFORM["gateway-service"], "imagePullPolicy": "IfNotPresent",
                 "env": [secret_env("ADMIN_API_KEY", "gateway", "admin-key")] + plain({
                     "SERVICE_HOST": "0.0.0.0", "SERVICE_PORT": "4180", "ROUTES_CONFIG_PATH": "/etc/gateway/routes.yaml",
                     "OPERATIONAL_PATH_PREFIX": "/gateway", "RATE_LIMIT_REQUESTS": "5000",
                     "RATE_LIMIT_WINDOW_SECONDS": "60", "UPSTREAM_TIMEOUT_SECONDS": "15",
                     "REQUEST_TIMEOUT_SECONDS": "20", "RUST_LOG": "gateway_service=warn"}),
                 "ports": [{"name": "http", "containerPort": 4180}],
                 "volumeMounts": [{"name": "routes", "mountPath": "/etc/gateway", "readOnly": True}],
                 "readinessProbe": http_probe("/gateway/ready", "http"),
                 "livenessProbe": http_probe("/gateway/health", "http", period=20),
                 "securityContext": restricted(), "resources": resources("50m", "64Mi", "256Mi")}
    template = pod("gateway", "edge", [container], volumes=[{"name": "routes", "configMap": {"name": "gateway-routes"}}])
    files = component("gateway", "edge", deployment("gateway", "edge", template),
                      service("gateway", "edge", [("http", 4180, "http")]), allow("gateway", "edge", [4180], None),
                      autoscale=True, configmaps=[{"name": "gateway-routes", "files": ["routes.yaml"]}])
    routes = (ROOT / "infra/gateway/routes.yaml").read_text()
    routes = (routes.replace("{{API_UPSTREAM}}", "http://api-router:4190")
              .replace("{{CUSTOMER_BFF}}", "http://customer-bff:4191")
              .replace("{{WORKFORCE_BFF}}", "http://workforce-bff:4192"))
    routes = routes.replace("Placeholders are filled in by scripts/gateway.py.",
                            "Generated by scripts/kubernetes.py from infra/gateway/routes.yaml.")
    files["gateway/routes.yaml"] = routes
    return files


def notification() -> dict:
    provider = "http://provider-simulator:4182/notifications"
    env = [secret_env("DATABASE_URL", "database-urls", "notification"), *BROKER_ENV,
           secret_env("HTTP_INTERNAL_TOKEN", "notification", "internal-token")]
    for channel in ["EMAIL", "SMS", "WHATSAPP"]:
        env += [{"name": f"{channel}_PROVIDER_URL", "value": f"{provider}/{channel.lower()}"},
                secret_env(f"{channel}_PROVIDER_TOKEN", "notification", "provider-token")]
    env += plain({"APP_ENV": "local", "SERVICE_NAME": "notification-service", "HTTP_HOST": "0.0.0.0",
                  "HTTP_PORT": "4183", "HTTP_RATE_LIMIT_PER_MINUTE": "5000", "DEFAULT_LOCALE": "pt-BR",
                  "RUST_LOG": "notification_service=warn,lapin=warn"})
    container = {"name": "notification-service", "image": PLATFORM["notification-service"],
                 "imagePullPolicy": "IfNotPresent", "env": env, "ports": [{"name": "http", "containerPort": 4183}],
                 "readinessProbe": http_probe("/health/ready", "http"),
                 "livenessProbe": http_probe("/health/live", "http", period=20),
                 "securityContext": restricted(), "resources": resources("25m", "64Mi", "256Mi")}
    template = pod("notification-service", "platform", [container])
    return component("notification-service", "platform", deployment("notification-service", "platform", template),
                     service("notification-service", "platform", [("http", 4183, "http")]),
                     allow("notification-service", "platform", [4183], DOMAIN_PODS))


def platform_service(name: str, port: int, api_resources: list[dict], extra_env: dict) -> dict:
    env = [secret_env("JWT_PUBLIC_KEY_PEM", "platform-jwt", "public-key")] + plain({
        "SERVICE_HOST": "0.0.0.0", "SERVICE_PORT": str(port), "KUBERNETES_NAMESPACE": NAMESPACE,
        "JWT_AUDIENCE": name, "MULTI_TENANT_ENABLED": "true",
        "REQUEST_TIMEOUT_SECONDS": "10", "RATE_LIMIT_PER_SECOND": "100", **extra_env})
    env.append(setting("JWT_ISSUER", "PLATFORM_TOKEN_ISSUER"))
    if name == "configuration-service":
        env.insert(0, secret_env("DATABASE_URL", "database-urls", "configuration"))
    container = {"name": name, "image": PLATFORM[name], "imagePullPolicy": "IfNotPresent", "env": env,
                 "ports": [{"name": "http", "containerPort": port}],
                 "readinessProbe": http_probe("/ready", "http"), "livenessProbe": http_probe("/health", "http", period=20),
                 "securityContext": restricted(), "resources": resources("25m", "64Mi", "256Mi")}
    template = pod(name, "platform", [container])
    # The only workloads that talk to the Kubernetes API: their own namespace, their own resources.
    template["spec"]["automountServiceAccountToken"] = True
    role = {"apiVersion": "rbac.authorization.k8s.io/v1", "kind": "Role", "metadata": meta(name, "platform"),
            "rules": api_resources}
    binding = {"apiVersion": "rbac.authorization.k8s.io/v1", "kind": "RoleBinding", "metadata": meta(name, "platform"),
               "subjects": [{"kind": "ServiceAccount", "name": name, "namespace": NAMESPACE}],
               "roleRef": {"apiGroup": "rbac.authorization.k8s.io", "kind": "Role", "name": name}}
    sources = by_name("platform-bootstrap") if name == "configuration-service" else [{"piggybank.io/agent": "registering"}]
    files = component(name, "platform", deployment(name, "platform", template),
                      service(name, "platform", [("http", port, "http")]),
                      allow(name, "platform", [port], sources), token=True)
    files[f"{name}/rbac.yaml"] = [role, binding]
    files[f"{name}/kustomization.yaml"]["resources"].append("rbac.yaml")
    return files


def bff(trust: str) -> dict:
    name = f"{trust}-bff"
    port = 4191 if trust == "customer" else 4192
    renderer = 4310 if trust == "customer" else 4311
    env = DATABASE_ENV + BROKER_ENV + plain(dict(BANK_BFF_TRUST=trust, BANK_BIND=f"0.0.0.0:{port}",
                                                 BANK_API_UPSTREAM="http://api-router:4190",
                                                 BANK_SSR_RENDERER=f"http://127.0.0.1:{renderer}"))
    main = {"name": "bff", "image": RUNTIME, "imagePullPolicy": "IfNotPresent", "command": ["bank-bff"],
            "envFrom": APP_ENV_FROM, "env": env,
            "ports": [{"name": "http", "containerPort": port}],
            "volumeMounts": [{"name": "materialized", "mountPath": "/run/materialized", "readOnly": True}],
            "readinessProbe": http_probe("/bff/health/ready", "http"),
            "livenessProbe": http_probe("/bff/health/live", "http", period=20),
            "securityContext": restricted(), "resources": resources("25m", "48Mi", "256Mi")}
    # The SSR renderer is pod-local: it listens on loopback, so only this BFF can reach it.
    ssr = {"name": "ssr", "image": SSR, "imagePullPolicy": "IfNotPresent",
           "env": plain({"SSR_PORTAL": trust, "SSR_PORT": str(renderer), "SSR_MODE": "build"}),
           "readinessProbe": exec_probe(["node", "-e", f"require('net').connect({renderer},'127.0.0.1').on('connect',()=>process.exit(0)).on('error',()=>process.exit(1))"]),
           "livenessProbe": exec_probe(["node", "-e", f"require('net').connect({renderer},'127.0.0.1').on('connect',()=>process.exit(0)).on('error',()=>process.exit(1))"], period=20),
           "securityContext": restricted(1000), "resources": resources("25m", "96Mi", "384Mi")}
    template = pod(name, "app", [main, ssr], init=[agent()], volumes=agent_volumes())
    template["metadata"]["labels"]["piggybank.io/role"] = "bff"
    return component(name, "app", deployment(name, "app", template), service(name, "app", [("http", port, "http")]),
                     allow(name, "app", [port], by_name("gateway")), autoscale=True)


def router() -> dict:
    env = DATABASE_ENV + BROKER_ENV + plain(dict(BANK_BIND="0.0.0.0:4190", **{
        f"BANK_SERVICE_{s.upper()}_URL": f"http://{s}-service:4200" for s in DOMAIN}))
    main = {"name": "api-router", "image": RUNTIME, "imagePullPolicy": "IfNotPresent", "command": ["api-router"],
            "envFrom": APP_ENV_FROM, "env": env, "ports": [{"name": "http", "containerPort": 4190}],
            "readinessProbe": http_probe("/router/health/ready", "http"),
            "livenessProbe": http_probe("/router/health/live", "http", period=20),
            "securityContext": restricted(), "resources": resources("25m", "32Mi", "256Mi")}
    template = pod("api-router", "app", [main], init=[agent(materialize=False)], volumes=agent_volumes(False))
    return component("api-router", "app", deployment("api-router", "app", template),
                     service("api-router", "app", [("http", 4190, "http")]),
                     allow("api-router", "app", [4190], by_name("gateway", "customer-bff", "workforce-bff")),
                     autoscale=True)


def domain(service_name: str) -> dict:
    files: dict = {}
    for kind, binary, port, health in [("service", "bank-api", 4200, "/health"), ("worker", "bank-worker", 4210, "/health")]:
        name = f"{service_name}-{kind}"
        env = database_env(service_name) + BROKER_ENV + [
            secret_env("BANK_NOTIFICATION_TOKEN", "notification", "internal-token")]
        env += [secret_env(k, "provider-keys", k.lower().replace("bank_", "").replace("_", "-")) for k in
                ["BANK_SIMULATOR_KEY", "BANK_RAIL_SIGNING_KEY", "BANK_RAIL_B_SIGNING_KEY", "BANK_FINANCE_SIGNING_KEY",
                 "BANK_LIQUIDITY_SIGNING_KEY", "BANK_JOURNEY_PARTNER_KEY", "BANK_ATM_NETWORK_KEY",
                 "BANK_BATCH_NETWORK_KEY"]]
        env += plain(dict(BANK_SERVICE=service_name, BANK_BIND=f"0.0.0.0:{port}", BANK_RATE_SCOPE="bank-api", **{
            f"BANK_SERVICE_{s.upper()}_URL": f"http://{s}-service:4200" for s in DOMAIN}))
        main = {"name": kind, "image": RUNTIME, "imagePullPolicy": "IfNotPresent", "command": [binary],
                "envFrom": APP_ENV_FROM, "env": env,
                "ports": [{"name": "http", "containerPort": port}],
                "volumeMounts": [{"name": "materialized", "mountPath": "/run/materialized", "readOnly": True},
                                 {"name": "evidence", "mountPath": "/var/lib/piggybank/evidence"}],
                "readinessProbe": http_probe(f"{health}/ready", "http"),
                "livenessProbe": http_probe(f"{health}/live", "http", period=20),
                "securityContext": restricted(), "resources": resources("25m", "48Mi", "384Mi")}
        volumes = agent_volumes() + [{"name": "evidence", "persistentVolumeClaim": {"claimName": "evidence"}}]
        template = pod(name, "app", [main], init=[agent(forwards=[SIMULATOR_FORWARD])], volumes=volumes)
        template["metadata"]["labels"]["piggybank.io/role"] = "domain"
        part = component(name, "app", deployment(name, "app", template),
                         service(name, "app", [("http", port, "http")]) if kind == "service" else None,
                         # api-router forwards public paths; other domain pods call the internal API (P5).
                         allow(name, "app", [port], by_name("api-router") + [{"piggybank.io/role": "domain"}])
                         if kind == "service" else deny(name, "app"),
                         autoscale=kind == "service")
        files.update(part)
    return files


def deny(name: str, tier: str) -> dict:
    """No ingress at all (workers only answer the kubelet's probes)."""
    return {"apiVersion": "networking.k8s.io/v1", "kind": "NetworkPolicy", "metadata": meta(name, tier),
            "spec": {"podSelector": {"matchLabels": {"app.kubernetes.io/name": name}}, "policyTypes": ["Ingress"],
                     "ingress": []}}


def simulator() -> dict:
    name = "provider-simulator"
    env = DATABASE_ENV + [secret_env(k, "provider-keys", k.lower().replace("bank_", "").replace("_", "-")) for k in
                          ["BANK_SIMULATOR_KEY", "BANK_RAIL_SIGNING_KEY", "BANK_RAIL_B_SIGNING_KEY",
                           "BANK_FINANCE_SIGNING_KEY", "BANK_LIQUIDITY_SIGNING_KEY", "BANK_JOURNEY_PARTNER_KEY",
                           "BANK_ATM_NETWORK_KEY", "BANK_BATCH_NETWORK_KEY"]]
    env += [secret_env("BANK_NOTIFICATION_PROVIDER_TOKEN", "notification", "provider-token")]
    # The simulator must bind loopback (a guard in its main); the agent publishes it on the pod address.
    env += plain({"BANK_BIND": "127.0.0.1:4182"})
    env += [setting("BANK_PROFILE"), setting("BANK_PUBLIC_BASE"), setting("RUST_LOG")]
    main = {"name": "provider-simulator", "image": RUNTIME, "imagePullPolicy": "IfNotPresent",
            "command": ["provider-simulator"], "env": env, "ports": [{"name": "http", "containerPort": 4182}],
            "readinessProbe": http_probe("/health/live", "http"), "livenessProbe": http_probe("/health/live", "http", period=20),
            "securityContext": restricted(), "resources": resources("25m", "32Mi", "256Mi")}
    # No static Service: the agent registers this pod with discovery-service, which publishes `provider-simulator`
    # as a selectorless Service and EndpointSlice, the way an external provider endpoint would be registered.
    template = pod(name, "app", [main], init=[agent(register="provider-simulator:4182", materialize=False,
                                                    forwards=["$(POD_IP):4182=127.0.0.1:4182"])],
                   volumes=agent_volumes(False))
    template["metadata"]["labels"]["piggybank.io/agent"] = "registering"
    return component(name, "app", deployment(name, "app", template), None,
                     allow(name, "app", [4182], DOMAIN_PODS + by_name("notification-service", "discovery-service")))


def portal(trust: str) -> dict:
    name = "customer-web" if trust == "customer" else "staff-web"
    port = 4300 if trust == "customer" else 4301
    container = {"name": "nginx", "image": PORTALS, "imagePullPolicy": "IfNotPresent",
                 "ports": [{"name": "http", "containerPort": 8080}],
                 "volumeMounts": [{"name": "config", "mountPath": "/etc/nginx/nginx.conf", "subPath": "nginx.conf",
                                   "readOnly": True}, {"name": "cache", "mountPath": "/var/cache/nginx"},
                                  {"name": "tmp", "mountPath": "/tmp"}],
                 "readinessProbe": http_probe("/healthz", "http"), "livenessProbe": http_probe("/healthz", "http", period=20),
                 "securityContext": restricted(101), "resources": resources("10m", "16Mi", "128Mi")}
    template = pod(name, "edge", [container], user=101, fs_group=101,
                   volumes=[{"name": "config", "configMap": {"name": f"{name}-nginx"}},
                            {"name": "cache", "emptyDir": {}}, {"name": "tmp", "emptyDir": {}}])
    files = component(name, "edge", deployment(name, "edge", template), service(name, "edge", [("http", port, "http")]),
                      allow(name, "edge", [8080], None), configmaps=[{"name": f"{name}-nginx", "files": ["nginx.conf"]}])
    files[f"{name}/nginx.conf"] = nginx(trust)
    return files


def nginx(trust: str) -> str:
    root = "customer" if trust == "customer" else "workforce"
    # The same trust boundary as the portal's Vite dev server: canonical paths only, and the other channel's routes
    # are refused here before they reach the gateway.
    if trust == "customer":
        refuse = r"~ ^/(api/v1/staff|api/v1/providers|auth/workforce|auth/service)"
        proxied = ["/api/", "/auth/customer"]
    else:
        refuse = r"~ ^/(api/(?!v1/staff)|auth/customer|auth/service)"
        proxied = ["/api/v1/staff", "/auth/workforce"]
    locations = "\n".join(f"""    location {p} {{
      proxy_pass http://gateway:4180;
      proxy_set_header Host $http_host;
      proxy_set_header X-Forwarded-For $remote_addr;
    }}""" for p in proxied)
    return f"""# {trust} portal (ADR 0003, P7). Generated by scripts/kubernetes.py.
# Static SPA assets; the portal root is the server-rendered document from the {trust} BFF (/ssr/{trust} through the
# gateway), falling back to the client-rendered index.html if it is unavailable. API and sign-in paths go to the gateway.
worker_processes 1;
pid /tmp/nginx.pid;
events {{ worker_connections 512; }}
http {{
  include /etc/nginx/mime.types;
  default_type application/octet-stream;
  access_log off;
  server_tokens off;
  client_body_temp_path /tmp/client_body;
  proxy_temp_path /tmp/proxy;
  fastcgi_temp_path /tmp/fastcgi;
  uwsgi_temp_path /tmp/uwsgi;
  scgi_temp_path /tmp/scgi;
  server {{
    listen 8080;
    root /usr/share/nginx/{root};
    add_header X-Content-Type-Options nosniff always;
    add_header Referrer-Policy no-referrer always;
    location = /healthz {{ return 200 "ok\\n"; }}
    # Percent-encoded API and sign-in paths could disguise a route from the rule below: canonical paths only.
    if ($request_uri ~ "^/(api|auth)[^?]*%") {{ return 403 "Use the canonical path for this channel.\\n"; }}
    location {refuse} {{ return 403 "This channel requires a different trust context.\\n"; }}
    location = / {{
      proxy_pass http://gateway:4180/ssr/{trust};
      proxy_set_header Host $http_host;
      proxy_set_header Cookie $http_cookie;
      proxy_set_header Accept-Language $http_accept_language;
      proxy_set_header X-Forwarded-For $remote_addr;
      proxy_intercept_errors on;
      error_page 401 403 404 500 502 503 504 = /index.html;
      add_header Cache-Control no-store always;
    }}
    location = /index.html {{ add_header Cache-Control no-store always; }}
{locations}
    location /assets/ {{ add_header Cache-Control "public, max-age=31536000, immutable"; }}
    location / {{ try_files $uri /index.html; }}
  }}
}}
"""


def jobs() -> dict:
    migrate = {"apiVersion": "batch/v1", "kind": "Job", "metadata": meta("migrate", "jobs"),
               "spec": {"backoffLimit": 6, "ttlSecondsAfterFinished": 86400, "template": pod("migrate", "jobs", [{
                   "name": "migrate", "image": RUNTIME, "imagePullPolicy": "IfNotPresent", "command": ["bank-migrate"],
                   "env": [secret_env("MIGRATION_DATABASE_URL", "database-urls", "migrator")],
                   "securityContext": restricted(), "resources": resources("50m", "64Mi", "256Mi")}])}}
    migrate["spec"]["template"]["spec"]["restartPolicy"] = "OnFailure"
    migrate["spec"]["template"]["metadata"]["labels"]["piggybank.io/tier"] = "app"
    bootstrap_agent = agent(materialize=False)
    bootstrap = {"apiVersion": "batch/v1", "kind": "Job", "metadata": meta("platform-bootstrap", "jobs"),
                 "spec": {"backoffLimit": 6, "ttlSecondsAfterFinished": 86400, "template": pod("platform-bootstrap", "jobs", [{
                     "name": "project", "image": RUNTIME, "imagePullPolicy": "IfNotPresent",
                     "command": ["platform-agent", "project", "session-keys=/bootstrap/session-keys"],
                     "env": plain({"AGENT_CONFIGURATION_URL": "http://configuration-service:9393",
                                   "AGENT_KEK_FILE": "/etc/platform-kek/kek", "AGENT_CLIENT_ID": "platform-agent",
                                   "AGENT_CLIENT_SECRET_FILE": "/etc/platform-agent/client-secret"})
                     + [setting("AGENT_TOKEN_URL")],
                     "volumeMounts": [{"name": "bootstrap", "mountPath": "/bootstrap", "readOnly": True},
                                      {"name": "platform-kek", "mountPath": "/etc/platform-kek", "readOnly": True},
                                      {"name": "platform-agent", "mountPath": "/etc/platform-agent", "readOnly": True}],
                     "securityContext": restricted(), "resources": resources("10m", "16Mi", "64Mi")}],
                     init=[bootstrap_agent], volumes=agent_volumes(False) + [
                         {"name": "bootstrap", "secret": {"secretName": "session-keys-bootstrap", "defaultMode": 0o400}},
                         {"name": "platform-kek", "secret": {"secretName": "platform-kek", "defaultMode": 0o400}}])}}
    bootstrap["spec"]["template"]["spec"]["restartPolicy"] = "OnFailure"
    evidence = {"apiVersion": "v1", "kind": "PersistentVolumeClaim", "metadata": meta("evidence", "data"),
                "spec": {"accessModes": ["ReadWriteOnce"], "resources": {"requests": {"storage": "1Gi"}}}}
    return {"jobs/migrate.yaml": migrate, "jobs/platform-bootstrap.yaml": bootstrap,
            "jobs/serviceaccounts.yaml": [account("migrate", "jobs"), account("platform-bootstrap", "jobs")],
            "jobs/evidence.yaml": evidence,
            "jobs/kustomization.yaml": kustomization(["serviceaccounts.yaml", "evidence.yaml", "migrate.yaml",
                                                      "platform-bootstrap.yaml"])}


def kustomization(resources: list, configmaps: list | None = None) -> dict:
    result: dict = {"apiVersion": "kustomize.config.k8s.io/v1beta1", "kind": "Kustomization", "resources": resources}
    if configmaps:
        result["configMapGenerator"] = configmaps
    return result


def component(name: str, tier: str, workload: dict, svc: dict | None, policy: dict, *, autoscale: bool = False,
              token: bool = False, configmaps: list | None = None) -> dict:
    files = {f"{name}/serviceaccount.yaml": account(name, tier, token), f"{name}/deployment.yaml": workload,
             f"{name}/networkpolicy.yaml": policy, f"{name}/pdb.yaml": disruption(name, tier)}
    order = ["serviceaccount.yaml", "deployment.yaml"]
    if svc:
        files[f"{name}/service.yaml"] = svc
        order.append("service.yaml")
    order += ["pdb.yaml", "networkpolicy.yaml"]
    if autoscale:
        files[f"{name}/hpa.yaml"] = autoscaler(name, tier)
        order.append("hpa.yaml")
    files[f"{name}/kustomization.yaml"] = kustomization(order, configmaps)
    return files


def specification() -> dict[str, object]:
    files: dict[str, object] = {}
    for part in [postgres(), rabbitmq(), keycloak(), iam(), gateway(), notification(),
                 platform_service("configuration-service", 9393,
                                  [{"apiGroups": [""], "resources": ["configmaps", "secrets"],
                                    "verbs": ["get", "list", "watch", "create", "update", "patch", "delete"]}],
                                  {"CONFIG_CACHE_TTL_SECONDS": "60", "RUST_LOG": "configuration_service=warn"}),
                 platform_service("discovery-service", 9494,
                                  [{"apiGroups": [""], "resources": ["services", "endpoints"],
                                    "verbs": ["get", "list", "watch", "create", "update", "patch", "delete"]},
                                   {"apiGroups": ["discovery.k8s.io"], "resources": ["endpointslices"],
                                    "verbs": ["get", "list", "watch", "create", "update", "patch", "delete"]}],
                                  {"CLUSTER_DOMAIN": "cluster.local", "HEARTBEAT_TIMEOUT_SECONDS": "5",
                                   "HEARTBEAT_MAX_RETRIES": "3", "HEARTBEAT_RETRY_DELAY_MS": "300",
                                   "CIRCUIT_BREAKER_FAILURE_THRESHOLD": "5", "CIRCUIT_BREAKER_OPEN_SECONDS": "30",
                                   "RUST_LOG": "discovery_service=warn"}),
                 bff("customer"), bff("workforce"), router(), *[domain(s) for s in DOMAIN], simulator(),
                 portal("customer"), portal("workforce"), jobs()]:
        files.update(part)
    components = sorted({path.split("/")[0] for path in files})
    files["namespace.yaml"] = {"apiVersion": "v1", "kind": "Namespace", "metadata": {"name": NAMESPACE, "labels": {
        "app.kubernetes.io/part-of": "piggybank", "pod-security.kubernetes.io/enforce": "baseline",
        "pod-security.kubernetes.io/warn": "restricted"}}}
    files["default-deny.yaml"] = {"apiVersion": "networking.k8s.io/v1", "kind": "NetworkPolicy",
                                  "metadata": {"name": "default-deny-ingress", "labels": {"app.kubernetes.io/part-of": "piggybank"}},
                                  "spec": {"podSelector": {}, "policyTypes": ["Ingress"]}}
    files["environment.env"] = "".join(f"{k}={v}\n" for k, v in SETTINGS.items())
    files["kustomization.yaml"] = {"apiVersion": "kustomize.config.k8s.io/v1beta1", "kind": "Kustomization",
                                   "namespace": NAMESPACE, "resources": ["namespace.yaml", "default-deny.yaml", *components],
                                   "configMapGenerator": [{"name": ENVIRONMENT, "envs": ["environment.env"]}]}
    return files


HEADER = "# Generated by scripts/kubernetes.py (ADR 0003, P7). Edit the specification there, then run `make kubernetes`.\n"


def render(value: object) -> str:
    if isinstance(value, str):
        return value
    documents = value if isinstance(value, list) else [value]
    return HEADER + "---\n".join(yaml.safe_dump(d, sort_keys=False, width=120) for d in documents)


def generate() -> None:
    files = specification()
    if BASE.exists():
        for old in sorted(BASE.rglob("*"), reverse=True):
            if old.is_file():
                old.unlink()
            elif old.is_dir():
                old.rmdir()
    for path, value in files.items():
        target = BASE / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(render(value))
    print(f"Wrote {len(files)} files under {BASE.relative_to(ROOT)}.")


# ----------------------------------------------------------------------------------------------------------------------
# Check
# ----------------------------------------------------------------------------------------------------------------------

def kustomize(overlay: Path) -> list[dict]:
    output = subprocess.run(["kubectl", "kustomize", "--load-restrictor", "LoadRestrictionsNone", str(overlay)],
                            capture_output=True, text=True)
    if output.returncode:
        raise SystemExit(f"kustomize failed for {overlay.relative_to(ROOT)}:\n{output.stderr}")
    return [d for d in yaml.safe_load_all(output.stdout) if d]


def policy(documents: list[dict], overlay: str) -> list[str]:
    problems: list[str] = []
    by_kind: dict[str, dict[str, dict]] = {}
    for d in documents:
        by_kind.setdefault(d["kind"], {})[d["metadata"]["name"]] = d
    workloads = {**by_kind.get("Deployment", {}), **by_kind.get("StatefulSet", {})}
    policies = by_kind.get("NetworkPolicy", {})
    selected = {p["spec"]["podSelector"].get("matchLabels", {}).get("app.kubernetes.io/name") for p in policies.values()}
    pdbs = {p["spec"]["selector"]["matchLabels"]["app.kubernetes.io/name"] for p in by_kind.get("PodDisruptionBudget", {}).values()}
    if "default-deny-ingress" not in policies:
        problems.append(f"{overlay}: no default-deny ingress NetworkPolicy")
    jobs = by_kind.get("Job", {})
    for name, w in list(workloads.items()) + list(jobs.items()):
        spec = w["spec"]["template"]["spec"]
        where = f"{overlay}: {w['kind']} {name}"
        if spec.get("serviceAccountName") in (None, "default"):
            problems.append(f"{where}: needs its own ServiceAccount")
        if spec.get("automountServiceAccountToken") and name not in ("configuration-service", "discovery-service"):
            problems.append(f"{where}: mounts a Kubernetes API token it does not need")
        if spec.get("securityContext", {}).get("seccompProfile", {}).get("type") != "RuntimeDefault":
            problems.append(f"{where}: needs the RuntimeDefault seccomp profile")
        for c in spec.get("initContainers", []) + spec["containers"]:
            cwhere = f"{where} container {c['name']}"
            sc = c.get("securityContext", {})
            if sc.get("allowPrivilegeEscalation") is not False or sc.get("runAsNonRoot") is not True:
                problems.append(f"{cwhere}: must run as non-root without privilege escalation")
            if sc.get("capabilities", {}).get("drop") != ["ALL"]:
                problems.append(f"{cwhere}: must drop all capabilities")
            if not c.get("resources", {}).get("requests") or not c.get("resources", {}).get("limits", {}).get("memory"):
                problems.append(f"{cwhere}: needs resource requests and a memory limit")
            image = c.get("image", "")
            if image.endswith(":latest") or ":" not in image.rsplit("/", 1)[-1]:
                problems.append(f"{cwhere}: image must be pinned, not {image!r}")
            if overlay == "cloud" and image.startswith("localhost/"):
                problems.append(f"{cwhere}: the cloud overlay must use registry images")
            if w["kind"] != "Job" and c.get("restartPolicy") != "Always" and c in spec["containers"]:
                if not c.get("readinessProbe") or not c.get("livenessProbe"):
                    problems.append(f"{cwhere}: needs readiness and liveness probes")
            for e in c.get("env", []):
                secretive = e["name"].rsplit("_", 1)[-1] in ("PASSWORD", "PASS", "SECRET", "TOKEN", "KEY")
                if "value" in e and secretive and not e["value"].startswith("unused-"):
                    problems.append(f"{cwhere}: {e['name']} must come from a Secret")
        if w["kind"] != "Job":
            if name not in selected:
                problems.append(f"{where}: no NetworkPolicy selects it")
            if name not in pdbs:
                problems.append(f"{where}: no PodDisruptionBudget")
    for name, s in by_kind.get("Service", {}).items():
        if s["spec"].get("type") == "NodePort" and overlay == "cloud":
            problems.append(f"{overlay}: Service {name} must not be a NodePort in the cloud")
    if overlay == "local-kind":
        # Every loopback port kind publishes must reach a fixed NodePort, and no NodePort may be left unpublished.
        cluster = yaml.safe_load((K8S / "kind/cluster.yaml").read_text())
        published = {m["containerPort"] for m in cluster["nodes"][0]["extraPortMappings"]}
        exposed = {p.get("nodePort") for s in by_kind.get("Service", {}).values() if s["spec"].get("type") == "NodePort"
                   for p in s["spec"]["ports"]}
        if exposed != published:
            problems.append(f"{overlay}: NodePorts {sorted(exposed, key=str)} differ from the ports kind publishes "
                            f"{sorted(published)}")
    return problems


def check() -> None:
    expected = specification()
    problems = []
    actual = {str(p.relative_to(BASE)) for p in BASE.rglob("*") if p.is_file()} if BASE.exists() else set()
    for path, value in expected.items():
        target = BASE / path
        if not target.exists() or target.read_text() != render(value):
            problems.append(f"base/{path} is out of date: run `make kubernetes`")
    problems += [f"base/{p} is not generated by the specification" for p in sorted(actual - set(expected))]
    counts = {}
    for overlay in sorted((K8S / "overlays").iterdir()):
        documents = kustomize(overlay)
        counts[overlay.name] = len(documents)
        problems += policy(documents, overlay.name)
    if problems:
        print("\n".join(problems))
        raise SystemExit(f"Kubernetes check failed: {len(problems)} problem(s)")
    print("Kubernetes manifests passed: base matches its specification; "
          + ", ".join(f"{k} renders {v} objects" for k, v in counts.items())
          + "; every workload has its own ServiceAccount, a restricted security context, resources, probes, "
            "a PodDisruptionBudget and a NetworkPolicy.")


# ----------------------------------------------------------------------------------------------------------------------
# Local cluster
# ----------------------------------------------------------------------------------------------------------------------

def run(command: list[str], **kwargs) -> subprocess.CompletedProcess:
    print("+ " + " ".join(command), flush=True)
    return subprocess.run(command, check=True, cwd=ROOT, **kwargs)


def kubectl(*args: str, **kwargs) -> subprocess.CompletedProcess:
    return run(["kubectl", "--context", CONTEXT, "-n", NAMESPACE, *args], **kwargs)


def kind(*args: str) -> subprocess.CompletedProcess:
    return run([str(ROOT / "scripts/kind.sh"), *args])


def cluster_exists() -> bool:
    out = subprocess.run([str(ROOT / "scripts/kind.sh"), "get", "clusters"], capture_output=True, text=True, cwd=ROOT)
    return CLUSTER in out.stdout.split()


def build_images() -> None:
    builds = [("infra/kubernetes/images/runtime.Containerfile", None, RUNTIME, "."),
              ("infra/kubernetes/images/web.Containerfile", "portals", PORTALS, "."),
              ("infra/kubernetes/images/web.Containerfile", "ssr", SSR, "."),
              ("infra/kubernetes/images/keycloak.Containerfile", None, KEYCLOAK, ".")]
    for containerfile, target, tag, context in builds:
        command = ["podman", "build", "-f", containerfile, "-t", tag]
        if target:
            command += ["--target", target]
        run(command + [context])
    for service_name, tag in PLATFORM.items():
        run(["podman", "build", "-f", str(ROOT / "infra/platform/Containerfile"), "--build-arg", f"SERVICE={service_name}",
             "-t", tag, str(ROOT / "platform/library-tools/rust")])


def load_images() -> None:
    archive = ROOT / ".local/kind-images.tar"
    archive.parent.mkdir(exist_ok=True)
    run(["podman", "save", "--format", "docker-archive", "-m", "-o", str(archive), *LOCAL_IMAGES])
    kind("load", "image-archive", str(archive), "--name", CLUSTER)
    archive.unlink()


def unstick() -> None:
    """Restart pods in crash-loop backoff: they failed while a dependency (a role, a Secret) did not exist yet, and
    the kubelet's backoff (up to five minutes) would otherwise outlast the dependency's arrival."""
    pods = json.loads(subprocess.run(["kubectl", "--context", CONTEXT, "-n", NAMESPACE, "get", "pods", "-o", "json"],
                                     capture_output=True, text=True, check=True).stdout)["items"]
    stuck = [p["metadata"]["name"] for p in pods
             if any(c.get("state", {}).get("waiting", {}).get("reason") == "CrashLoopBackOff"
                    for c in p.get("status", {}).get("containerStatuses", []))]
    if stuck:
        kubectl("delete", "pod", *stuck, "--wait=false")


def wait_rollout(names: list[str], timeout: str = "600s") -> None:
    unstick()
    for name in names:
        kind_name = "statefulset" if name in ("postgres", "rabbitmq") else "deployment"
        kubectl("rollout", "status", f"{kind_name}/{name}", f"--timeout={timeout}")


def apply(overlay: Path) -> None:
    # A Job's pod template is immutable. Both Jobs are idempotent (checksummed migrations, an upserted projection),
    # so each apply replaces and re-runs them.
    kubectl("delete", "job/migrate", "job/platform-bootstrap", "--ignore-not-found", "--wait=true")
    rendered = subprocess.run(["kubectl", "kustomize", "--load-restrictor", "LoadRestrictionsNone", str(overlay)],
                              capture_output=True, text=True, check=True).stdout
    run(["kubectl", "--context", CONTEXT, "apply", "--server-side", "--force-conflicts", "-f", "-"], input=rendered,
        text=True, stdout=subprocess.DEVNULL)


def platform_public_key() -> str:
    with urllib.request.urlopen(f"{ISSUER}/realms/workforce", timeout=10) as response:
        key = json.load(response)["public_key"]
    lines = [key[i:i + 64] for i in range(0, len(key), 64)]
    return "-----BEGIN PUBLIC KEY-----\n" + "\n".join(lines) + "\n-----END PUBLIC KEY-----\n"


def wait_url(url: str, seconds: int = 300) -> None:
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        try:
            with urllib.request.urlopen(url, timeout=3):
                return
        except urllib.error.HTTPError:
            return
        except OSError:
            time.sleep(2)
    raise SystemExit(f"Timed out waiting for {url}")


def up(build: bool = True) -> None:
    compose = subprocess.run(["podman", "ps", "--format", "{{.Names}}"], capture_output=True, text=True).stdout.split()
    if any(n.startswith("piggybank-") and n != f"{CLUSTER}-control-plane" for n in compose):
        raise SystemExit("The Compose stack uses the same loopback ports: run `make dev-down` first.")
    if build:
        build_images()
    if not cluster_exists():
        kind("create", "cluster", "--name", CLUSTER, "--config", str(K8S / "kind/cluster.yaml"), "--wait", "120s")
    load_images()
    overlay = K8S / "overlays/local-kind"
    apply(overlay)
    wait_rollout(["postgres", "rabbitmq"])
    env = dict(os.environ, BANK_POSTGRES_EXEC=f"kubectl --context {CONTEXT} -n {NAMESPACE} exec -i postgres-0 -c postgres --")
    run([sys.executable, "scripts/database.py"], env=env)
    # These started before their roles and databases existed.
    kubectl("rollout", "restart", "deployment/iam", "deployment/notification-service", "deployment/configuration-service")
    # The migration Job may have exhausted retries while the roles did not exist yet: run it again now that they do.
    apply(overlay)
    wait_rollout(["keycloak", "iam"])
    wait_url(f"{ISSUER}/realms/customers/.well-known/openid-configuration")
    kubectl("wait", "--for=condition=complete", "job/migrate", "--timeout=600s")
    run([sys.executable, "scripts/identity.py"])
    # configuration-service and discovery-service verify platform tokens with the workforce realm's signing key.
    pem = platform_public_key()
    secret = {"apiVersion": "v1", "kind": "Secret", "metadata": {"name": "platform-jwt", "namespace": NAMESPACE},
              "type": "Opaque", "stringData": {"public-key": pem}}
    run(["kubectl", "--context", CONTEXT, "apply", "-f", "-"], input=json.dumps(secret), text=True)
    kubectl("rollout", "restart", "deployment/configuration-service", "deployment/discovery-service")
    wait_rollout(["configuration-service", "discovery-service"])
    # Bootstrap runs once its Job can reach configuration-service; then the projected session keys exist and the
    # application pods (which mount them) can start.
    apply(overlay)
    kubectl("wait", "--for=condition=complete", "job/platform-bootstrap", "--timeout=300s")
    run([str(ROOT / "scripts/cargo.sh"), "build", "--locked", "--bin", "bank-seed"])
    run([sys.executable, "scripts/seed.py"], env=env)
    wait_rollout(["provider-simulator", "api-router", *[f"{s}-service" for s in DOMAIN],
                  *[f"{s}-worker" for s in DOMAIN], "customer-bff", "workforce-bff", "notification-service",
                  "gateway", "customer-web", "staff-web"], timeout="900s")
    print("Piggybank runs in the kind cluster: customer http://127.0.0.1:4300 · staff http://127.0.0.1:4301 · "
          "API http://127.0.0.1:4180")


def get(url: str, headers: dict | None = None) -> tuple[int, dict, bytes]:
    request = urllib.request.Request(url, headers=headers or {})
    try:
        with urllib.request.urlopen(request, timeout=5) as response:
            return response.status, dict(response.headers), response.read()
    except urllib.error.HTTPError as error:
        return error.code, dict(error.headers), error.read()


def platform_token() -> str:
    body = urllib.parse.urlencode({"grant_type": "client_credentials", "client_id": "platform-agent",
                                   "client_secret": os.environ.get("BANK_PLATFORM_AGENT_SECRET",
                                                                   "synthetic-platform-agent-only")}).encode()
    with urllib.request.urlopen(f"{ISSUER}/realms/workforce/protocol/openid-connect/token", body, timeout=10) as r:
        return json.load(r)["access_token"]


def smoke() -> None:
    checks = []

    def ok(label: str, condition: bool, detail: str = "") -> None:
        checks.append(label)
        if not condition:
            raise SystemExit(f"FAILED: {label} {detail}")
        print(f"ok  {label}")

    status, headers, body = get("http://127.0.0.1:4180/health/ready")
    ok("gateway → router → services are ready", status == 200 and json.loads(body)["status"] == "ready", str(body[:200]))
    status, _, _ = get("http://127.0.0.1:4180/gateway/health")
    ok("gateway answers its own health", status == 200)
    for path, channel in [("/auth/customer/me", "customer"), ("/api/v1/consumer", "customer"),
                          ("/auth/workforce/me", "workforce"), ("/api/v1/staff/me", "workforce")]:
        status, headers, body = get("http://127.0.0.1:4180" + path, {"Accept-Language": "es-MX"})
        lowered = {k.lower(): v for k, v in headers.items()}
        ok(f"{path} is refused by the {channel} BFF without a session", status == 401 and lowered.get("x-bff") == channel,
           f"{status} {lowered.get('x-bff')}")
        if path.startswith("/api/"):
            ok(f"{path} explains the refusal in Spanish", lowered.get("content-language") == "es-MX"
               and "error" in json.loads(body or b"{}"), f"{lowered.get('content-language')} {body[:120]!r}")
    status, headers, body = get("http://127.0.0.1:4300/", {"Accept": "text/html", "Accept-Language": "es-MX"})
    ok("customer portal root is server-rendered", status == 200 and b'data-ssr="1"' in body and b"Creciendo contigo." in body)
    status, _, body = get("http://127.0.0.1:4301/", {"Accept": "text/html"})
    ok("staff portal root is server-rendered in pt-BR", status == 200 and "Ações responsáveis.".encode() in body)
    status, _, _ = get("http://127.0.0.1:4300/api/v1/staff/me")
    ok("customer portal refuses workforce routes", status == 403)
    status, _, body = get(f"{ISSUER}/realms/customers/.well-known/openid-configuration")
    ok("issuer discovery names the loopback issuer", status == 200 and json.loads(body)["issuer"] == f"{ISSUER}/realms/customers")
    token = platform_token()
    status, _, body = get("http://127.0.0.1:4180/api/v1/consumer", {"Authorization": f"Bearer {token}"})
    ok("a platform token cannot call banking APIs", status in (401, 403))
    lookup = subprocess.run(["kubectl", "--context", CONTEXT, "-n", NAMESPACE, "get", "endpointslice",
                             "provider-simulator-manual", "-o", "json"], capture_output=True, text=True)
    ok("provider-simulator is registered through discovery-service", lookup.returncode == 0
       and json.loads(lookup.stdout)["endpoints"], lookup.stderr)
    projected = subprocess.run(["kubectl", "--context", CONTEXT, "-n", NAMESPACE, "get", "secret",
                                f"pecai-{PLATFORM_TENANT.replace('-', '')}-session-keys", "-o", "json"],
                               capture_output=True, text=True)
    data = json.loads(projected.stdout)["data"] if projected.returncode == 0 else {}
    sealed = base64.b64decode(base64.b64decode(data.get("encryptedValue", "")) or b"").decode(errors="replace")
    ok("session keys are projected by configuration-service as ciphertext only",
       sealed.startswith("v1:") and "synthetic" not in sealed)
    print(f"Kubernetes smoke passed: {len(checks)} checks.")


def main() -> None:
    if len(sys.argv) < 2:
        raise SystemExit(__doc__)
    command = sys.argv[1]
    if command == "generate":
        generate()
    elif command == "check":
        check()
    elif command == "up":
        up(build="--no-build" not in sys.argv)
    elif command == "smoke":
        smoke()
    elif command == "status":
        kubectl("get", "pods", "-o", "wide")
    elif command == "down":
        if cluster_exists():
            try:
                kind("delete", "cluster", "--name", CLUSTER)
            except subprocess.CalledProcessError:
                # Rootless Podman can fail to stop the shared network namespace while other containers use it, after
                # the node itself is gone. Only a remaining node is a failure.
                left = subprocess.run(["podman", "container", "exists", f"{CLUSTER}-control-plane"])
                if left.returncode == 0:
                    raise
        print("kind cluster removed.")
    else:
        raise SystemExit(__doc__)


if __name__ == "__main__":
    main()
