#!/usr/bin/env python3
"""Domain event catalog (API first, ADR 0003; P8).

contracts/events/catalog.json lists every event type each producer stages, with its payload fields. This script

    python3 scripts/event_catalog.py           # renders contracts/asyncapi/piggybank.asyncapi.yaml
    python3 scripts/event_catalog.py --check   # fails if the rendered document is stale, or the code and catalog differ

and checks the catalog against the code: every event a producer stages (an outbox insert or `stage_event` call in the
current definition of a SQL function, or an `EventEnvelope` built in Rust) is listed, every listed event is staged
somewhere, and every routing key a worker queue binds (apps/bank-worker/src/subscriptions.rs) is a listed event of
that producer (or `#`, all of them).
"""
from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[1]
CATALOG = ROOT / "contracts/events/catalog.json"
ASYNCAPI = ROOT / "contracts/asyncapi/piggybank.asyncapi.yaml"
SUBSCRIPTIONS = ROOT / "apps/bank-worker/src/subscriptions.rs"
PRODUCERS = ["platform", "identity", "core", "controls", "journeys", "payments", "finance", "documents", "data", "simulator"]
FUNCTION = re.compile(r"CREATE\s+(?:OR\s+REPLACE\s+)?FUNCTION\s+(\w+)\.(\w+)\s*\((.*?)\)\s*RETURNS.*?\$(\w*)\$(.*?)\$\4\$", re.S | re.I)
TYPE = r"[a-z][a-z-]*\.[a-z][a-z.-]*"


def staged() -> set[tuple[str, str]]:
    """(producer, event type) pairs the code stages."""
    found: set[tuple[str, str]] = set()
    latest: dict[tuple[str, str, str], str] = {}
    for path in sorted(ROOT.glob("migrations/[0-9][0-9][0-9][0-9]_*.sql")):
        for m in FUNCTION.finditer(path.read_text()):
            latest[(m[1], m[2], re.sub(r"\s+", "", m[3]))] = re.sub(r"--[^\n]*", "", m[5])
    for body in latest.values():
        outboxes = set(re.findall(r"INSERT INTO (\w+)\.outbox", body))
        types = set(re.findall(rf"'eventType',\s*'({TYPE})'", body))
        for case in re.findall(r"'eventType',\s*CASE(.*?)END", body, re.S):
            types |= set(re.findall(rf"'({TYPE})'", case))
        found |= {(o, t) for o in outboxes for t in types}
        found |= set(re.findall(rf"(\w+)\.stage_event\('({TYPE})'", body))
    for path in list(ROOT.glob("crates/*/src/**/*.rs")) + list(ROOT.glob("apps/*/src/**/*.rs")):
        source = path.read_text()
        for m in re.finditer(rf"event_type\s*:\s*\"({TYPE})\"\s*\.into\(\)", source):
            producer = re.search(r"producer\s*:\s*\"(\w+)\"", source[m.end():m.end() + 400])
            if producer:
                found.add((producer[1], m[1]))
            else:
                found.add(("?", m[1]))
    return found


def subscriptions() -> list[tuple[str, list[tuple[str, str]]]]:
    """[(queue, [(producer, routing key)])] the worker declares."""
    constants = {}
    for path in ROOT.glob("crates/*/src/**/*.rs"):
        crate = path.relative_to(ROOT).parts[1]
        module = "::".join(path.relative_to(ROOT / "crates" / crate / "src").with_suffix("").parts)
        module = re.sub(r"(^|::)(lib|mod)$", "", module)
        for name, value in re.findall(r"pub const ([A-Z_]+): &str = \"([^\"]+)\"", path.read_text()):
            constants["::".join(p for p in [f"bank_{crate}", module, name] if p)] = value
    result = []
    for m in re.finditer(r"consumer:\s*([^,]+),\s*bindings:\s*vec!\[(.*?)\]", SUBSCRIPTIONS.read_text(), re.S):
        queue = m[1].strip()
        queue = queue.strip('"') if queue.startswith('"') else constants[queue]
        result.append((queue, [(p.lower(), k) for p, k in re.findall(r"Module::(\w+),\s*\"([^\"]+)\"", m[2])]))
    return result


def key(producer: str, event: str) -> str:
    return f"{producer}.{event}"


def render(catalog: dict, queues: list) -> str:
    events = catalog["events"]
    by_producer: dict[str, list[dict]] = {}
    for e in events:
        by_producer.setdefault(e["producer"], []).append(e)
    channels, operations, messages = {}, {}, {}
    for producer in [p for p in PRODUCERS if p in by_producer]:
        channels[producer] = {
            "address": f"piggybank.{producer}",
            "description": f"{producer}'s topic exchange; routing key = eventType.",
            "messages": {key(producer, e["type"]): {"$ref": f"#/components/messages/{key(producer, e['type'])}"}
                         for e in by_producer[producer]},
        }
        operations[f"{producer}.publish"] = {
            "action": "send",
            "channel": {"$ref": f"#/channels/{producer}"},
            "summary": f"{producer} relays its outbox after commit; a row is marked published only after the broker confirms.",
            "messages": [{"$ref": f"#/channels/{producer}/messages/{key(producer, e['type'])}"} for e in by_producer[producer]],
        }
    for queue, bindings in queues:
        for producer in sorted({p for p, _ in bindings}):
            keys = [k for p, k in bindings if p == producer]
            chosen = by_producer[producer] if "#" in keys else [e for e in by_producer[producer] if e["type"] in keys]
            operations[f"{queue}.{producer}"] = {
                "action": "receive",
                "channel": {"$ref": f"#/channels/{producer}"},
                "summary": f"Durable quorum queue {queue} bound to {', '.join(keys)}; inbox receipt, aggregate-version check, dead letter on rejection.",
                "bindings": {"amqp": {"queue": {"name": queue, "durable": True, "exclusive": False, "autoDelete": False}, "bindingVersion": "0.3.0"}},
                "messages": [{"$ref": f"#/channels/{producer}/messages/{key(producer, e['type'])}"} for e in chosen],
            }
    messages["DomainEvent"] = {
        "name": "DomainEvent",
        "title": "Bank event envelope v1",
        "contentType": "application/json",
        "payload": {"$ref": "../events/envelope.schema.json"},
    }
    for e in events:
        messages[key(e["producer"], e["type"])] = {
            "name": e["type"],
            "title": f"{e['type']} ({e['producer']})",
            "summary": e["summary"],
            "contentType": "application/json",
            "payload": {"allOf": [
                {"$ref": "../events/envelope.schema.json"},
                {"type": "object", "properties": {
                    "eventType": {"const": e["type"]},
                    "producer": {"const": e["producer"]},
                    "data": {"type": "object", "properties": {f: {} for f in e["data"]}},
                }},
            ]},
        }
    document = {
        "asyncapi": "3.0.0",
        "info": {
            "title": "Piggybank domain events",
            "version": "1.1.0",
            "description": (
                "Every service publishes through its transactional outbox to its own RabbitMQ topic exchange "
                "(piggybank.<producer>), with the event type as the routing key and publisher confirms before the outbox "
                "row is marked published. Each consumer owns a durable quorum queue bound to the routing keys it handles, "
                "with a dead-letter exchange. Delivery is at least once and may be out of order; consumers enforce inbox "
                "receipts and aggregate versions. The database outbox, inbox, dead letters and audited replay remain the "
                "source of truth. Payload fields are listed per event; their values are minimized opaque references. "
                "Synthetic local profile only."),
        },
        "defaultContentType": "application/json",
        "servers": {"local": {"host": "127.0.0.1:14672", "protocol": "amqp", "protocolVersion": "0.9.1",
                              "description": "Local RabbitMQ, loopback only."}},
        "channels": channels,
        "operations": operations,
        "components": {"messages": messages},
    }
    header = ("# Generated by scripts/event_catalog.py from contracts/events/catalog.json and the worker's subscriptions.\n"
              "# Do not edit by hand: change the catalog (API first, ADR 0003) and run `python3 scripts/event_catalog.py`.\n")
    return header + yaml.safe_dump(document, sort_keys=False, allow_unicode=True, width=120)


def dangling(document: dict) -> list[str]:
    """Local `#/...` references that do not resolve, and file references that do not exist."""
    missing = []

    def walk(node):
        if isinstance(node, dict):
            for k, v in node.items():
                if k == "$ref" and isinstance(v, str):
                    if v.startswith("#/"):
                        target = document
                        for part in v[2:].split("/"):
                            target = target.get(part) if isinstance(target, dict) else None
                        if target is None:
                            missing.append(v)
                    elif not (ASYNCAPI.parent / v).exists():
                        missing.append(v)
                else:
                    walk(v)
        elif isinstance(node, list):
            for v in node:
                walk(v)

    walk(document)
    return missing


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    catalog = json.loads(CATALOG.read_text())
    listed = {(e["producer"], e["type"]) for e in catalog["events"]}
    if len(listed) != len(catalog["events"]):
        raise SystemExit("Event catalog lists an event twice")
    if not {p for p, _ in listed} <= set(PRODUCERS):
        raise SystemExit(f"Unknown producer in the event catalog: {sorted({p for p, _ in listed} - set(PRODUCERS))}")
    code = staged()
    unlisted = sorted(e for e in code if e not in listed and not (e[0] == "?" and any(t == e[1] for _, t in listed)))
    if unlisted:
        raise SystemExit(f"Events staged in code but missing from contracts/events/catalog.json: {unlisted}")
    stale = sorted(e for e in listed if e not in code and ("?", e[1]) not in code)
    if stale:
        raise SystemExit(f"Events in contracts/events/catalog.json that no producer stages: {stale}")
    queues = subscriptions()
    for queue, bindings in queues:
        for producer, routing in bindings:
            if routing != "#" and (producer, routing) not in listed:
                raise SystemExit(f"Queue {queue} binds {producer}:{routing}, which the event catalog does not list")
    text = render(catalog, queues)
    unresolved = dangling(yaml.safe_load(text))
    if unresolved:
        raise SystemExit(f"Unresolved AsyncAPI references: {unresolved}")
    if args.check:
        if ASYNCAPI.read_text() != text:
            raise SystemExit("contracts/asyncapi/piggybank.asyncapi.yaml is stale; run python3 scripts/event_catalog.py")
        print(f"Event catalog: {len(listed)} events from {len({p for p, _ in listed})} producers, {len(queues)} queues; AsyncAPI current.")
    else:
        ASYNCAPI.write_text(text)
        print(f"Wrote {ASYNCAPI.relative_to(ROOT)}: {len(listed)} events, {len(queues)} queues.")


if __name__ == "__main__":
    sys.exit(main())
