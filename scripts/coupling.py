#!/usr/bin/env python3
"""P5 (ADR 0003) data-coupling ratchet: cross-service SQL inside database functions may shrink, never grow.

A decoupled service holds only its own roles (Service::DECOUPLED), but its SQL functions run with their owner's
rights and may still read other services' schemas. This script finds those references in the current definition of
every function (the last CREATE [OR REPLACE] wins) and compares them with the committed baseline
`contracts/coupling.json`:

    python3 scripts/coupling.py            # report
    python3 scripts/coupling.py --check    # fail on a reference the baseline does not hold, or on a stale baseline
    python3 scripts/coupling.py --update   # rewrite the baseline after removing references

The platform runtime (jobs, operations, rate limits) is shared by design and is not counted.
"""
from __future__ import annotations

import argparse
import collections
import json
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import services  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
BASELINE = ROOT / "contracts/coupling.json"
SHARED = {"platform"}
OWNER = {module: service for service, modules in services.OWNED.items() if service != "all" for module in modules}
# Schemas that are not modules of their own but belong to one: data's warehouse lives in `analytics`.
OWNER["analytics"] = OWNER["data"]
SCHEMAS = "|".join(sorted(OWNER))
FUNCTION = re.compile(
    r"CREATE\s+(?:OR\s+REPLACE\s+)?FUNCTION\s+(%s)\.(\w+)\s*\((.*?)\)\s*RETURNS.*?\$(\w*)\$(.*?)\$\4\$" % SCHEMAS,
    re.S | re.I)
REFERENCE = re.compile(r"\b(%s)(?:_read)?\.(\w+)" % SCHEMAS)


def current() -> dict[str, dict[str, list[str]]]:
    """{service: {"schema.function": ["foreign_schema.object", ...]}} for the latest definition of each function."""
    latest: dict[str, tuple[str, str]] = {}
    for path in sorted(ROOT.glob("migrations/[0-9][0-9][0-9][0-9]_*.sql")):
        for m in FUNCTION.finditer(path.read_text()):
            signature = re.sub(r"\s+", " ", m[3]).strip()
            # Line comments name other schemas freely; only code counts.
            body = re.sub(r"--[^\n]*", "", m[5])
            latest[f"{m[1]}.{m[2]}({signature})"] = (m[1], body)
    result: dict[str, dict[str, set[str]]] = collections.defaultdict(lambda: collections.defaultdict(set))
    for key, (schema, body) in latest.items():
        service = OWNER[schema]
        for foreign, name in REFERENCE.findall(body):
            if foreign in SHARED or OWNER[foreign] == service:
                continue
            result[service][key.split("(")[0]].add(f"{foreign}.{name}")
    return {s: {f: sorted(r) for f, r in sorted(fs.items())} for s, fs in sorted(result.items())}


def pairs(data: dict) -> set[tuple[str, str, str]]:
    return {(s, f, r) for s, fs in data.items() for f, rs in fs.items() for r in rs}


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--update", action="store_true")
    args = parser.parse_args()
    now = current()
    if args.update:
        BASELINE.write_text(json.dumps({"description": "Cross-service references inside SQL functions (P5 ratchet; "
                                        "see scripts/coupling.py). Shrink only.", "services": now}, indent=2) + "\n")
        print(f"Baseline written: {len(pairs(now))} references.")
        return
    for service in services.DOMAIN:
        functions = now.get(service, {})
        foreign = collections.Counter(OWNER[r.split(".")[0]] for rs in functions.values() for r in rs)
        state = "decoupled" if service in services.DECOUPLED else "shared"
        print(f"{service:<11} {state:<9} {len(functions):>3} functions read other services' schemas: "
              + (", ".join(f"{k}:{v}" for k, v in sorted(foreign.items())) or "none"))
    if args.check:
        base = pairs(json.loads(BASELINE.read_text())["services"])
        grown = sorted(pairs(now) - base)
        if grown:
            raise SystemExit("New cross-service SQL (use the owner's internal API or an event-fed read model):\n"
                             + "\n".join(f"  {s}: {f} -> {r}" for s, f, r in grown))
        if base - pairs(now):
            raise SystemExit(f"{len(base - pairs(now))} references were removed; run "
                             "`python3 scripts/coupling.py --update` to lower the baseline.")
        print(f"Coupling ratchet passed: {len(base)} references, none new.")


if __name__ == "__main__":
    main()
