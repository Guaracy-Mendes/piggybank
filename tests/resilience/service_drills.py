#!/usr/bin/env python3
"""Per-service resilience drills (P8, ADR 0003) on the split topology: api-router, the seven domain services and their
workers, each its own process with only its own database role, on an isolated database.

S1 each domain service killed in turn: the paths it owns answer the router's 503 envelope (never a hang, a 500 or
   another service's answer); every other service stays live; after restart its paths are served again by it.
S2 an owner a service depends on is down: documents (asking the ledger) and the ledger (asking controls) answer 503 from
   their own process, with the standard envelope, and recover with the owner.
S3 the ledger's worker (the core outbox relay) killed while Core keeps committing: events wait in core.outbox, the data
   projection does not advance; after restart they publish and are projected exactly once.
S4 the data worker (the consumer) killed: core publishes, the queue holds the events; after restart the projection
   catches up exactly once.
Invariants (balanced journals, booked equal to journal sums, no duplicate economic postings) hold after every drill.
Local single-host process drills, not multi-zone or regional recovery. No load is generated.
"""
import json
import os
import signal
import subprocess
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
sys.path.insert(0, str(ROOT / "tests/integration"))
sys.path.insert(0, str(ROOT / "tests/mobile"))
sys.path.insert(0, str(ROOT / "tests/resilience"))
import services  # noqa: E402
from database_fixture import Database  # noqa: E402
import native_api as n  # noqa: E402
from drills import fund, invariants, wait_for  # noqa: E402

ROUTER = 4190
PROVIDER = 4182
LOGS = ROOT / ".local/resilience-logs/services"


class Split:
    def __init__(self):
        self.db = Database()
        base = f"http://127.0.0.1:{ROUTER}"
        self.env = dict(self.db.env, BANK_RATE_LIMIT="100000", BANK_PUBLIC_BASE=base,
                        BANK_RAIL_PROVIDER_BASE=f"http://127.0.0.1:{PROVIDER}", BANK_FINANCE_PROVIDER_BASE=f"http://127.0.0.1:{PROVIDER}",
                        BANK_SIMULATOR_URL=f"http://127.0.0.1:{PROVIDER}")
        subprocess.run(["python3", str(ROOT / "scripts/seed.py")], cwd=ROOT, env=self.env, stdout=subprocess.DEVNULL, check=True)
        self.launches = {"provider-simulator": ([services.binary("provider-simulator")], dict(self.env, BANK_BIND=f"127.0.0.1:{PROVIDER}"))}
        for name, command, env in services.processes(ROUTER, self.env):
            self.launches[name] = (command, env)
        self.procs = {}
        LOGS.mkdir(parents=True, exist_ok=True)
        for old in LOGS.glob("*.log"):
            old.unlink()
        for name in self.launches:
            self.start(name)
        wait_for(lambda: status(f"{base}/router/health/ready")[0] == 200, 120)

    def start(self, name):
        command, env = self.launches[name]
        sink = open(LOGS / f"{name}.log", "a")
        self.procs[name] = subprocess.Popen(command, cwd=ROOT, env=env, stdout=sink, stderr=subprocess.STDOUT, start_new_session=True)

    def kill(self, name):
        p = self.procs.pop(name)
        os.killpg(p.pid, signal.SIGKILL)
        p.wait(timeout=20)

    def sql(self, statement):
        return self.db.sql(statement)

    def close(self):
        for name in list(self.procs):
            self.kill(name)
        self.db.close()


def status(url, token=None):
    """(status, x-served-by, body) without raising; a refused connection is status 0."""
    headers = {"Authorization": "Bearer " + token} if token else {}
    try:
        response = urllib.request.urlopen(urllib.request.Request(url, headers=headers), timeout=15)
    except urllib.error.HTTPError as error:
        response = error
    except OSError:
        return 0, None, None
    with response:
        raw = response.read()
        body = json.loads(raw) if raw[:1] in b"{[" else raw
        return response.status, response.headers.get("x-served-by"), body


def envelope(body):
    return isinstance(body, dict) and set(body.get("error", {}).keys()) <= {"code", "message", "requestId"} and "error" in body


def main():
    split = Split()
    n.API = f"http://127.0.0.1:{ROUTER}"
    results = {}
    try:
        alice = n.Session("alice")
        account = n.open_account(alice, "Resilienceservices")
        fund(split, account, 100000)

        def token():
            if n.claims(alice.tokens["access_token"])["exp"] - time.time() < 8:
                alice.refresh()
            return alice.tokens["access_token"]
        # One path each service owns; finance's are workforce routes, so its owned answer is 401 without a staff token.
        owned = {
            "controls": ("/api/v1/consents", True, 200),
            "onboarding": ("/api/v1/applications", True, 200),
            "ledger": (f"/api/v1/accounts/{account}/balance", True, 200),
            "documents": ("/api/v1/documents", True, 200),
            "data": ("/api/v1/notifications", True, 200),
            "payments": ("/api/v1/beneficiaries", True, 200),
            "finance": ("/api/v1/staff/finance/breaks", False, 401),
        }
        assert sorted(owned) == sorted(services.DOMAIN)

        def served(service):
            path, authenticated, expected = owned[service]
            code, by, _ = status(n.API + path, token() if authenticated else None)
            return code == expected and by == f"{service}-service"
        for service in services.DOMAIN:
            assert served(service), (service, status(n.API + owned[service][0], token() if owned[service][1] else None)[:2])
        # S1: each domain service down in turn.
        outages = {}
        for service in services.DOMAIN:
            split.kill(f"{service}-service")
            path, authenticated, _ = owned[service]
            began = time.time()
            code, by, body = status(n.API + path, token() if authenticated else None)
            answered = round(time.time() - began, 2)
            assert code == 503 and by is None and envelope(body), (service, code, by, body)
            others = {s: status(f"http://127.0.0.1:{services.api_port(s)}/health/live")[0] for s in services.DOMAIN if s != service}
            assert set(others.values()) == {200}, (service, others)
            restarted = time.time()
            split.start(f"{service}-service")
            recovered = wait_for(lambda: served(service), 60)
            outages[service] = {"outageStatus": code, "answeredSeconds": answered, "othersLive": True,
                                "recoveredSeconds": round(recovered - restarted, 1)}
        results["S1_service_outage_isolation"] = {**outages, "invariants": invariants(split)}
        # S2: a service whose owner is down answers 503 itself and recovers with the owner.
        dependencies = {}
        for owner, caller, path in [("ledger", "documents", f"/api/v1/accounts/{account}/periodic-offers"),
                                    ("controls", "ledger", f"/api/v1/accounts/{account}/balance")]:
            assert status(n.API + path, token())[:2] == (200, f"{caller}-service"), (caller, path)
            split.kill(f"{owner}-service")
            code, by, body = status(n.API + path, token())
            assert code == 503 and by == f"{caller}-service" and envelope(body), (owner, caller, code, by, body)
            restarted = time.time()
            split.start(f"{owner}-service")
            recovered = wait_for(lambda: status(n.API + path, token())[:2] == (200, f"{caller}-service"), 60)
            dependencies[f"{caller}->{owner}"] = {"statusWhileOwnerDown": code, "servedBy": by,
                                                  "recoveredSeconds": round(recovered - restarted, 1)}
        results["S2_owner_outage_degrades_caller"] = {**dependencies, "invariants": invariants(split)}
        projected = lambda: int(split.sql("SELECT count(DISTINCT batch_id) FROM data.transaction_views"))  # noqa: E731
        batches = lambda: int(split.sql("SELECT count(*) FROM core.journal_batches j WHERE EXISTS(SELECT 1 FROM core.journal_entries e JOIN core.account_registry a ON a.id=e.account_id WHERE e.batch_id=j.id)"))  # noqa: E731
        undelivered = lambda: int(split.sql("SELECT count(*) FROM core.outbox WHERE delivered_at IS NULL"))  # noqa: E731
        duplicates = lambda: int(split.sql("SELECT count(*) FROM (SELECT batch_id,account_id FROM data.transaction_views GROUP BY 1,2 HAVING count(*)>1) d"))  # noqa: E731
        wait_for(lambda: projected() == batches() and undelivered() == 0, 90)
        # S3: the producer's relay down; the outbox holds the events.
        split.kill("ledger-worker")
        for _ in range(3):
            fund(split, account, 100)
        time.sleep(2)
        held = undelivered()
        assert held >= 3 and projected() < batches(), (held, projected(), batches())
        restarted = time.time()
        split.start("ledger-worker")
        drained = wait_for(lambda: projected() == batches() and undelivered() == 0, 90)
        assert duplicates() == 0
        results["S3_producer_worker_outage"] = {"heldEvents": held, "drainSeconds": round(drained - restarted, 1),
                                               "duplicateProjections": 0, "invariants": invariants(split)}
        # S4: the consumer down; the relay still publishes, the queue holds the events.
        split.kill("data-worker")
        for _ in range(3):
            fund(split, account, 100)
        wait_for(lambda: undelivered() == 0, 60)
        time.sleep(2)
        behind = batches() - projected()
        assert behind >= 3, behind
        restarted = time.time()
        split.start("data-worker")
        caught_up = wait_for(lambda: projected() == batches(), 90)
        assert duplicates() == 0
        results["S4_consumer_worker_outage"] = {"queuedEvents": behind, "catchUpSeconds": round(caught_up - restarted, 1),
                                               "duplicateProjections": 0, "invariants": invariants(split)}
        print(json.dumps({"result": "passed", "scope": "local single-host split-topology process drills (not multi-zone/regional)", **results}))
    finally:
        split.close()


if __name__ == "__main__":
    main()
