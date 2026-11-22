#!/usr/bin/env python3
"""AT-14 / NFR-09: measured revocation propagation during active access (objective: at most 60 s).

Against the real local issuer and the isolated browser fixture (API, worker, provider, disposable database), the
wall-clock time from each revocation to the first refused request is measured by polling every 0.5 s:

  customer-browser  customer disabled at the issuer while a BFF cookie session is active
  customer-bearer   the same disable, for an already issued native bearer access token
  staff-browser     a workforce identity disabled at the issuer while its BFF session is active
  privileged-grant  security revokes a staff role grant through the real API; the next guarded read must fail

Disabling does not also call the issuer's logout, so the measurement covers the worst case: a still-valid
30-second access token. The shared issuer users are re-enabled afterwards. Results go to stdout and to
.local/acceptance/revocation-timing.json. Tokens and credentials are never printed.
"""
import json
import os
import signal
import subprocess
import sys
import time
import uuid
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "tests/mobile"))
sys.path.insert(0, str(Path(__file__).resolve().parent))
import native_api as n  # noqa: E402
import security as s  # noqa: E402

OBJECTIVE_SECONDS = 60
POLL_SECONDS = 0.5
CEILING_SECONDS = 90


def fixture_sql(statement):
    database = json.loads((ROOT / ".local/customer-browser-fixture.json").read_text())["database"]
    return subprocess.check_output(["podman", "exec", "piggybank-postgres-1", "psql", "-U", "dev_admin", "-d", database,
                                    "-At", "-v", "ON_ERROR_STOP=1", "-c", statement], text=True).strip()


def issuer_user(realm, username):
    return s.admin(s.admin_token(), f"{realm}/users?exact=true&username={username}")[0]["id"]


def set_enabled(realm, user, enabled):
    s.admin(s.admin_token(), f"{realm}/users/{user}", "PUT", {"enabled": enabled})


def until_refused(probes):
    """probes: name -> zero-argument function returning an HTTP status. Returns name -> seconds to first refusal."""
    started = time.monotonic()
    result = {}
    while len(result) < len(probes) and time.monotonic() - started < CEILING_SECONDS:
        for name, probe in probes.items():
            if name not in result and probe() not in (200, 204):
                result[name] = round(time.monotonic() - started, 2)
        time.sleep(POLL_SECONDS)
    missing = sorted(set(probes) - set(result))
    assert not missing, f"still accepted after {CEILING_SECONDS} s: {missing}"
    return result


def bff_status(opener, path):
    return n.bff_call(opener, path)[0]


def main():
    env = dict(os.environ, BANK_BROWSER_RATE_LIMIT="5000")
    fixture = subprocess.Popen(["python3", str(ROOT / "tests/browser-customer/server.py")], cwd=ROOT, env=env,
                               start_new_session=True, stdout=subprocess.DEVNULL)
    disabled = []
    try:
        for _ in range(240):
            try:
                if n.http("GET", n.API + "/health/ready")[0] == 200 and n.http("GET", "http://127.0.0.1:4301")[0] == 200:
                    break
            except OSError:
                pass
            time.sleep(0.5)
        measurements = {}

        # 1. Privileged grant revocation: checked against current grants on every authorization decision.
        reviewer, reviewer_csrf = s.workforce_login("reviewer")
        security, security_csrf = s.workforce_login("security")
        assert s.staff(reviewer, reviewer_csrf, "GET", "/api/v1/staff/configuration")[0] == 200
        reviewer_subject = str(uuid.UUID(issuer_user("workforce", "reviewer")))
        grant = fixture_sql("SELECT g.id FROM controls.role_grants g JOIN controls.person_links l ON l.person_id=g.person_id "
                            f"WHERE l.subject='{reviewer_subject}' AND g.role='product_admin' AND g.revoked_at IS NULL")
        assert grant, "seeded product_admin grant expected"
        status, _ = s.staff(security, security_csrf, "POST", f"/api/v1/staff/roles/{uuid.UUID(grant)}/revocation")
        assert status == 204, status
        measurements.update({"privileged-grant": until_refused(
            {"privileged-grant": lambda: s.staff(reviewer, reviewer_csrf, "GET", "/api/v1/staff/configuration")[0]})["privileged-grant"]})
        assert s.staff(reviewer, reviewer_csrf, "GET", "/api/v1/staff/me")[0] == 200, "only the revoked grant is removed"

        # 2. Customer identity disabled at the issuer: browser session and native bearer token.
        web, _ = n.web_login("alice")
        native = n.Session("alice")
        bearer = native.tokens["access_token"]
        assert bff_status(web, "/auth/customer/me") == 200
        assert n.http("GET", n.API + "/auth/customer/me", headers={"Authorization": "Bearer " + bearer})[0] == 200
        alice = issuer_user("customers", "alice")
        remaining = round(n.claims(bearer)["exp"] - time.time(), 1)
        set_enabled("customers", alice, False)
        disabled.append(("customers", alice))
        customer = until_refused({
            "customer-browser": lambda: bff_status(web, "/auth/customer/me"),
            "customer-bearer": lambda: n.http("GET", n.API + "/auth/customer/me", headers={"Authorization": "Bearer " + bearer})[0],
        })
        assert n.http("POST", n.ISSUER + "/protocol/openid-connect/token", "grant_type=refresh_token&client_id=bank-mobile&refresh_token="
                      + native.tokens["refresh_token"], {"Content-Type": "application/x-www-form-urlencoded"})[0] != 200, \
            "a disabled identity must not refresh"
        measurements.update(customer)
        measurements["customer-bearer-remaining-lifetime-at-disable"] = remaining
        set_enabled("customers", alice, True)
        disabled.remove(("customers", alice))

        # 3. Staff identity disabled at the issuer while its browser session is active.
        approver, approver_csrf = s.workforce_login("approver")
        assert s.staff(approver, approver_csrf, "GET", "/api/v1/staff/me")[0] == 200
        approver_id = issuer_user("workforce", "approver")
        set_enabled("workforce", approver_id, False)
        disabled.append(("workforce", approver_id))
        measurements.update(until_refused({"staff-browser": lambda: s.staff(approver, approver_csrf, "GET", "/api/v1/staff/me")[0]}))
        set_enabled("workforce", approver_id, True)
        disabled.remove(("workforce", approver_id))

        paths = ["privileged-grant", "customer-browser", "customer-bearer", "staff-browser"]
        worst = max(measurements[p] for p in paths)
        assert worst <= OBJECTIVE_SECONDS, ("NFR-09 objective missed", measurements)
        report = {"result": "passed", "objectiveSeconds": OBJECTIVE_SECONDS, "pollSeconds": POLL_SECONDS,
                  "secondsToFirstRefusal": {p: measurements[p] for p in paths}, "worstSeconds": worst,
                  "customerBearerRemainingLifetimeAtDisable": measurements["customer-bearer-remaining-lifetime-at-disable"],
                  "measuredAt": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()), "issuerLogoutCalled": False}
        out = ROOT / ".local/acceptance"
        out.mkdir(parents=True, exist_ok=True)
        (out / "revocation-timing.json").write_text(json.dumps(report, indent=2) + "\n")
        print(json.dumps(report))
    finally:
        for realm, user in disabled:
            set_enabled(realm, user, True)
        os.killpg(fixture.pid, signal.SIGTERM)
        fixture.wait(timeout=60)


if __name__ == "__main__":
    main()
