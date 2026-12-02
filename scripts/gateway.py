"""Gateway launch helper (ADR 0003, P2): the library-tools gateway-service is the public entry point on the API's
public port, and bank-api listens on an internal port behind it.

    from gateway import internal_port, launch
    api_internal = internal_port(public_port)          # public + 10, e.g. 4180 -> 4190
    command, env = launch(public_port, api_internal, base_env)
"""
from __future__ import annotations
import os
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
BINARY = ROOT / "platform/library-tools/rust/target/debug/gateway-service"
TEMPLATE = ROOT / "infra/gateway/routes.yaml"
# Synthetic local administration key for the gateway's /gateway/routes and /gateway/cache endpoints.
ADMIN_KEY = "synthetic-gateway-admin-only"


def internal_port(public_port: int) -> int:
    return public_port + 10


def bff_ports(public_port: int) -> tuple[int, int]:
    """Customer and workforce BFF ports: public + 11 and + 12, e.g. 4180 -> 4191, 4192."""
    return public_port + 11, public_port + 12


def renderer_port(trust: str, offset: int = 0) -> int:
    """SSR renderer ports: customer 4310, workforce 4311 (plus the fixture offset)."""
    return (4310 if trust == "customer" else 4311) + offset


def renderer_command(trust: str, port: int, base_env: dict) -> tuple[list[str], dict]:
    """The Node SSR renderer (P4) for one portal; only that portal's BFF calls it."""
    env = dict(base_env, SSR_PORTAL=trust, SSR_PORT=str(port))
    return [str(ROOT / "scripts/npm.sh"), "exec", "--", "node", str(ROOT / "apps/ssr-renderer/server.mjs")], env


def bff_command(trust: str, port: int, api_port: int, base_env: dict, renderer: int | None = None) -> tuple[list[str], dict]:
    """A backend-for-frontend process (P4) for `customer` or `workforce`, forwarding to bank-api on api_port."""
    target = os.environ.get("BANK_FIXTURE_TARGET", "debug")
    env = dict(base_env, BANK_BFF_TRUST=trust, BANK_BIND=f"127.0.0.1:{port}", BANK_API_UPSTREAM=f"http://127.0.0.1:{api_port}",
               BANK_SSR_RENDERER=f"http://127.0.0.1:{renderer if renderer is not None else renderer_port(trust)}")
    return [str(ROOT / "target" / target / "bank-bff")], env


def launch(public_port: int, api_port: int, base_env: dict | None = None) -> tuple[list[str], dict]:
    if not BINARY.exists():
        raise SystemExit("gateway-service is not built: run `make platform-build`.")
    customer, workforce = bff_ports(public_port)
    routes = ROOT / ".local/gateway" / f"routes-{public_port}.yaml"
    routes.parent.mkdir(parents=True, exist_ok=True)
    routes.write_text(TEMPLATE.read_text()
                      .replace("{{API_UPSTREAM}}", f"http://127.0.0.1:{api_port}")
                      .replace("{{CUSTOMER_BFF}}", f"http://127.0.0.1:{customer}")
                      .replace("{{WORKFORCE_BFF}}", f"http://127.0.0.1:{workforce}"))
    env = dict(base_env if base_env is not None else os.environ)
    env.update({
        "SERVICE_HOST": "127.0.0.1",
        "SERVICE_PORT": str(public_port),
        "ROUTES_CONFIG_PATH": str(routes),
        "OPERATIONAL_PATH_PREFIX": "/gateway",
        "ADMIN_API_KEY": env.get("BANK_GATEWAY_ADMIN_KEY", ADMIN_KEY),
        # Functional suites share one loopback address across many synthetic people; bank-api enforces the
        # authoritative quota (BANK_RATE_LIMIT), and tests/integration/ingress.py tests it directly.
        "RATE_LIMIT_REQUESTS": env.get("BANK_GATEWAY_RATE_LIMIT", "5000"),
        "RATE_LIMIT_WINDOW_SECONDS": "60",
        "UPSTREAM_TIMEOUT_SECONDS": "15",
        "REQUEST_TIMEOUT_SECONDS": "20",
        "RUST_LOG": env.get("GATEWAY_LOG", "gateway_service=warn"),
    })
    return [str(BINARY)], env
