#!/usr/bin/env python3
"""Manage only the isolated piggybank local development project."""
from __future__ import annotations
import argparse
import base64
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import time
import urllib.error
import urllib.request

import gateway
import notification
import services

ROOT = Path(__file__).resolve().parents[1]
# Podman is the only container runtime; scripts/podman-compose.sh runs the pinned, hash-verified podman-compose.
# --env-file /dev/null keeps the repository's secrets file (.env) out of Compose interpolation.
COMPOSE = [str(ROOT / "scripts/podman-compose.sh"), "--env-file", os.devnull, "-p", "piggybank", "-f", str(ROOT / "infra/compose/compose.yaml")]

def wait_url(url: str, seconds: int = 120, headers: dict | None = None) -> dict:
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        try:
            with urllib.request.urlopen(urllib.request.Request(url, headers=headers or {}), timeout=3) as response:
                return json.load(response)
        except (OSError, ValueError):
            time.sleep(0.5)
    raise SystemExit(f"Timed out waiting for {url}")

def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["up", "down", "status", "run", "smoke"])
    args = parser.parse_args()
    if args.action == "up":
        # --no-recreate: podman-compose would otherwise recreate running containers on every `up`.
        # After changing compose.yaml, run `make dev-down` first so the changed services are recreated.
        subprocess.run(COMPOSE + ["up", "-d", "--no-recreate", "postgres", "rabbitmq", "keycloak"], cwd=ROOT, check=True)
        # iam-service needs its own database and role before it starts (P3).
        for _ in range(60):
            if subprocess.run(["podman", "exec", "piggybank-postgres-1", "pg_isready", "-U", "dev_admin", "-d", "piggybank"], capture_output=True).returncode == 0:
                break
            time.sleep(1)
        subprocess.run([sys.executable, str(ROOT / "scripts/database.py")], cwd=ROOT, check=True)
        subprocess.run(COMPOSE + ["up", "-d", "--no-recreate", "iam"], cwd=ROOT, check=True)
        wait_url("http://127.0.0.1:18280/realms/customers/.well-known/openid-configuration")
        # Synthetic local management credentials (loopback only); the health check needs an authenticated user.
        auth = "Basic " + base64.b64encode(b"piggybank:synthetic-rabbitmq-only").decode()
        wait_url("http://127.0.0.1:14673/api/health/checks/virtual-hosts", headers={"Authorization": auth})
        print("Persistent local PostgreSQL, Keycloak and RabbitMQ are ready.")
    elif args.action == "down":
        subprocess.run(COMPOSE + ["down"], cwd=ROOT, check=True)
        print("Project stopped; persistent volumes retained.")
    elif args.action == "status":
        subprocess.run(COMPOSE + ["ps"], cwd=ROOT, check=True)
    elif args.action in {"run", "smoke"}:
        subprocess.run([str(ROOT / "scripts/cargo.sh"), "build", "--workspace", "--locked"], check=True, cwd=ROOT)
        runtime_env=dict(os.environ)
        if args.action=="run":
            runtime_env.setdefault("BANK_CUSTOMER_WEB_ORIGIN","http://127.0.0.1:4300")
            runtime_env.setdefault("BANK_WORKFORCE_WEB_ORIGIN","http://127.0.0.1:4301")
        subprocess.run(["make", "platform-build"], check=True, cwd=ROOT)
        # The gateway owns the public API port 4180; bank-api listens behind it on 4190 (ADR 0003, P2).
        api_internal = gateway.internal_port(4180)
        runtime_env.update(notification.api_env())
        # P5 (ADR 0003): api-router owns the internal port; one process per domain service, each with its own worker.
        processes=[subprocess.Popen(command,cwd=ROOT,env=env,start_new_session=True) for _,command,env in services.processes(api_internal,runtime_env)]
        command, notification_env = notification.launch(4182, runtime_env)
        processes.append(subprocess.Popen(command,cwd=ROOT,env=notification_env,start_new_session=True))
        processes.append(subprocess.Popen([str(ROOT/"target/debug/provider-simulator")],cwd=ROOT,env=runtime_env,start_new_session=True))
        for trust in ["customer", "workforce"]:
            command, renderer_env = gateway.renderer_command(trust, gateway.renderer_port(trust), runtime_env)
            processes.append(subprocess.Popen(command,cwd=ROOT,env=renderer_env,start_new_session=True))
        for trust, port in zip(["customer", "workforce"], gateway.bff_ports(4180)):
            command, bff_env = gateway.bff_command(trust, port, api_internal, runtime_env)
            processes.append(subprocess.Popen(command,cwd=ROOT,env=bff_env,start_new_session=True))
        command, gateway_env = gateway.launch(4180, api_internal, runtime_env)
        processes.append(subprocess.Popen(command,cwd=ROOT,env=gateway_env,start_new_session=True))
        try:
            if args.action == "run":
                def stop(*_):
                    raise KeyboardInterrupt
                signal.signal(signal.SIGTERM, stop)
                wait_url("http://127.0.0.1:4180/health/ready",15)
                processes.append(subprocess.Popen([str(ROOT/"scripts/npm.sh"),"run","dev","--workspace","@piggybank/customer-web"],cwd=ROOT,env=runtime_env,start_new_session=True))
                processes.append(subprocess.Popen([str(ROOT/"scripts/npm.sh"),"run","dev","--workspace","@piggybank/staff-web"],cwd=ROOT,env=runtime_env,start_new_session=True))
                print("Staff workbench: http://127.0.0.1:4301 · Customer portal: http://127.0.0.1:4300 · API: http://127.0.0.1:4180",flush=True)
                while all(p.poll() is None for p in processes):
                    time.sleep(0.5)
            else:
                wait_url("http://127.0.0.1:4190/router/health/ready", 30)
                for port in [4180, *services.ports()]:
                    live = wait_url(f"http://127.0.0.1:{port}/health/live", 10)
                    ready = wait_url(f"http://127.0.0.1:{port}/health/ready", 15)
                    assert live["status"] == "alive"
                    assert ready["status"] == "ready" and all(ready["dependencies"].values())
                # The public port is the gateway (ADR 0003): its own health answers, and API responses carry its header.
                wait_url("http://127.0.0.1:4180/gateway/health", 10)
                with urllib.request.urlopen("http://127.0.0.1:4180/health/live", timeout=3) as response:
                    assert response.headers.get("x-gateway-cache") == "MISS", "public port must be served by the gateway"
                # Browser channels are served by their BFFs (P4): sign-in and API paths carry the BFF marker.
                for path, channel in [("/auth/customer/me", "customer"), ("/api/v1/consumer", "customer"),
                                      ("/auth/workforce/me", "workforce"), ("/api/v1/staff/me", "workforce")]:
                    try:
                        urllib.request.urlopen("http://127.0.0.1:4180" + path, timeout=3)
                    except urllib.error.HTTPError as error:
                        assert error.code == 401 and error.headers.get("x-bff") == channel, (path, error.code)
                # P5: the internal router sends each contract path to the domain service that owns it.
                for path, owner in [("/api/v1/products", "onboarding-service"), ("/api/v1/consumer", "ledger-service"),
                                    ("/api/v1/staff/finance/reports", "finance-service")]:
                    try:
                        response = urllib.request.urlopen("http://127.0.0.1:4190" + path, timeout=3)
                        served = response.headers.get("x-served-by")
                    except urllib.error.HTTPError as error:
                        served = error.headers.get("x-served-by")
                    assert served == owner, (path, served)
                print("Gateway, BFFs, router, domain services and workers passed liveness/readiness with real local dependencies.")
        except KeyboardInterrupt:
            pass
        finally:
            for p in processes:
                try:os.killpg(p.pid,signal.SIGTERM)
                except ProcessLookupError:pass
            for p in processes:
                try:
                    p.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    try:os.killpg(p.pid,signal.SIGKILL)
                    except ProcessLookupError:pass
                    p.wait()

if __name__ == "__main__":
    main()
