"""Domain service deployables (ADR 0003, P5) for local launchers. Mirrors bank_platform::service::Service: the same
names, in the same order, with API ports 4201.. and worker health ports 4211.. (plus the browser fixture offset).
api-router owns the internal API port (public + 10) and forwards each contract path to its owning service.
"""
from __future__ import annotations
import os
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
DOMAIN = ["controls", "onboarding", "ledger", "documents", "data", "payments", "finance"]


def api_port(service: str, offset: int = 0) -> int:
    return 4201 + DOMAIN.index(service) + offset


def worker_port(service: str, offset: int = 0) -> int:
    return 4211 + DOMAIN.index(service) + offset


def _catalogue() -> tuple[list[str], dict[str, list[str]]]:
    """The decoupled services and each domain service's modules, read from the Rust catalogue so they cannot drift."""
    import re
    source = (ROOT / "crates/platform/src/service.rs").read_text()
    decoupled = [n.lower() for n in re.findall(r"Service::(\w+)", re.search(r"pub const DECOUPLED: [^=]+= \[(.*?)\];", source, re.S)[1])]
    body = re.search(r"pub fn modules\(self\) -> Vec<Module> \{(.*?)\n    \}\n", source, re.S)[1]
    owned = {name.lower(): [m.lower() for m in re.findall(r"Module::(\w+)", modules)]
             for name, modules in re.findall(r"Service::(\w+) => vec!\[(.*?)\]", body, re.S)}
    return decoupled, owned


DECOUPLED, OWNED = _catalogue()


def database_modules(service: str) -> list[str] | None:
    """The modules whose roles a domain service may hold (P5): its own plus the shared platform runtime once it is
    decoupled; None (all) before that."""
    return ["platform", *OWNED[service]] if service in DECOUPLED else None


def ports(offset: int = 0) -> list[int]:
    return [api_port(s, offset) for s in DOMAIN] + [worker_port(s, offset) for s in DOMAIN]


def binary(name: str) -> str:
    return str(ROOT / "target" / os.environ.get("BANK_FIXTURE_TARGET", "debug") / name)


def processes(router_port: int, base_env: dict, offset: int = 0) -> list[tuple[str, list[str], dict]]:
    """(label, command, env) for api-router, every domain service API and every domain service worker."""
    urls = {f"BANK_SERVICE_{s.upper()}_URL": f"http://127.0.0.1:{api_port(s, offset)}" for s in DOMAIN}
    # Fourteen processes share one PostgreSQL server: keep each per-role pool small (ADR 0002 connection budget).
    base_env = dict(base_env, BANK_DB_POOL_MAX=base_env.get("BANK_SERVICE_DB_POOL_MAX", "3"))
    result = [("api-router", [binary("api-router")], dict(base_env, BANK_BIND=f"127.0.0.1:{router_port}", **urls))]
    for service in DOMAIN:
        # Domain services reach each other's internal APIs (P5); a decoupled one gets only its own database URLs.
        env = dict(base_env, **urls)
        allowed = database_modules(service)
        if allowed is not None:
            env = {k: v for k, v in env.items()
                   if not (k.startswith("BANK_") and k.endswith("_DATABASE_URL") and k[5:-13].lower() not in allowed)}
        result.append((f"{service}-service", [binary("bank-api")],
                       dict(env, BANK_SERVICE=service, BANK_BIND=f"127.0.0.1:{api_port(service, offset)}")))
        result.append((f"{service}-worker", [binary("bank-worker")],
                       dict(env, BANK_SERVICE=service, BANK_BIND=f"127.0.0.1:{worker_port(service, offset)}")))
    return result
