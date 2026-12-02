#!/usr/bin/env python3
"""Check implemented router/OpenAPI provenance and generated TypeScript drift."""
import argparse
import json
from pathlib import Path
import re
import subprocess
import tempfile

ROOT=Path(__file__).resolve().parents[1]
SPEC=ROOT/"contracts/openapi/implemented.json"
OUTPUT=ROOT/"packages/api-client/src/schema.d.ts"
parser=argparse.ArgumentParser(description=__doc__)
parser.add_argument("--check",action="store_true")
args=parser.parse_args()
spec=json.loads(SPEC.read_text())
paths=set()
actual_methods={}
for source in [ROOT/"crates/platform/src/health.rs",ROOT/"crates/identity/src/sessions.rs",ROOT/"apps/bank-api/src/main.rs",ROOT/"apps/bank-api/src/approvals.rs",ROOT/"apps/bank-api/src/operations.rs",ROOT/"apps/bank-api/src/providers.rs",ROOT/"apps/bank-api/src/cases.rs",ROOT/"apps/bank-api/src/journeys.rs",ROOT/"apps/bank-api/src/servicing.rs",ROOT/"apps/bank-api/src/administration.rs",ROOT/"apps/bank-api/src/payments.rs",ROOT/"apps/bank-api/src/finance.rs",ROOT/"apps/bank-api/src/periodic_offers.rs",ROOT/"apps/bank-api/src/consumer.rs",ROOT/"apps/bank-api/src/documents.rs",ROOT/"apps/bank-api/src/monitoring.rs",ROOT/"apps/bank-api/src/security.rs",ROOT/"apps/bank-api/src/metrics.rs",ROOT/"apps/bank-api/src/partners.rs",ROOT/"apps/bank-api/src/assisted.rs",ROOT/"apps/bank-api/src/atm.rs",ROOT/"apps/bank-api/src/batch.rs",ROOT/"apps/bank-api/src/analytics.rs",ROOT/"apps/bank-api/src/audiences.rs",ROOT/"apps/bank-api/src/routing.rs",ROOT/"apps/bank-api/src/liquidity.rs"]:
    content=source.read_text()
    paths.update(re.findall(r'\.route\(\s*"([^"\n]+)"',content))
    for match in re.finditer(r'\.route\(\s*"([^"\n]+)"\s*,',content):
        depth=1;end=match.end()
        while end<len(content) and depth:
            if content[end]=="(":depth+=1
            elif content[end]==")":depth-=1
            end+=1
        actual_methods.setdefault(match[1],set()).update(re.findall(r'\b(get|post|put|patch|delete|head|options)\s*\(',content[match.end():end]))

if paths!=set(spec["paths"]):raise SystemExit(f"Actual router/OpenAPI path mismatch: {paths ^ set(spec['paths'])}")
for path,methods in actual_methods.items():
    declared=set(spec["paths"][path])&{"get","post","put","patch","delete","head","options"}
    if declared!=methods:raise SystemExit(f"Router/OpenAPI method mismatch at {path}: {methods ^ declared}")
subprocess.run([str(ROOT/"scripts/npm.sh"),"exec","--","node","scripts/validate_openapi.mjs"],cwd=ROOT,check=True)
# P5 (ADR 0003): every implemented path belongs to exactly one domain service, through the route module that defines
# it. The partition is generated (contracts/openapi/services/) and checked, and api-router routes by index.json.
SERVICE_OF_MODULE={"health":"controls","sessions":"controls","main":"controls","domain":"controls","approvals":"controls",
    "providers":"controls","cases":"controls","administration":"controls","monitoring":"controls","security":"controls",
    "metrics":"controls","partners":"controls","assisted":"controls","operations":"onboarding","journeys":"onboarding",
    "servicing":"onboarding","consumer":"ledger","periodic_offers":"ledger","documents":"documents","analytics":"data",
    "audiences":"data","payments":"payments","atm":"payments","batch":"payments","routing":"payments","finance":"finance",
    "liquidity":"finance"}
owner={}
for source in [p for p in re.findall(r'ROOT/"([^"]+\.rs)"',Path(__file__).read_text())]:
    module=Path(source).stem
    for path in re.findall(r'\.route\(\s*"([^"\n]+)"',(ROOT/source).read_text()):
        if module not in SERVICE_OF_MODULE:raise SystemExit(f"No service assigned to route module {module}")
        if path in owner:raise SystemExit(f"{path} is defined by more than one module")
        owner[path]=SERVICE_OF_MODULE[module]
if set(owner)!=set(spec["paths"]):raise SystemExit(f"Service partition does not cover the contract: {set(owner) ^ set(spec['paths'])}")
rust_order=re.findall(r"Service::(\w+),",re.search(r"pub const DOMAIN: \[Service; 7\] = \[(.*?)\];",(ROOT/"crates/platform/src/service.rs").read_text(),re.S)[1])
import importlib.util as _u
_spec=_u.spec_from_file_location("services",ROOT/"scripts/services.py");_svc=_u.module_from_spec(_spec);_spec.loader.exec_module(_svc)
if [n.lower() for n in rust_order]!=_svc.DOMAIN:raise SystemExit(f"scripts/services.py DOMAIN differs from the Rust catalogue: {rust_order}")
SERVICES=ROOT/"contracts/openapi/services"
outputs={"index.json":json.dumps({"services":sorted(set(owner.values())),"paths":dict(sorted(owner.items()))},indent=2)+"\n"}
for service in sorted(set(owner.values())):
    part=dict(spec);part["info"]=dict(spec["info"],title=f"Piggybank {service} service",description=f"Routes owned by the {service} domain service (generated from the implemented contract; see ADR 0003).")
    part["paths"]={k:v for k,v in spec["paths"].items() if owner[k]==service}
    outputs[f"{service}.openapi.json"]=json.dumps(part,indent=2)+"\n"
for name,content in outputs.items():
    target=SERVICES/name
    if args.check:
        if not target.exists() or target.read_text()!=content:raise SystemExit(f"Per-service contract {name} is stale; run make contracts.")
    else:target.write_text(content)
# API first for events (ADR 0003): the envelope schema and the Rust EventEnvelope must describe the same fields.
envelope=json.loads((ROOT/"contracts/events/envelope.schema.json").read_text())
struct=re.search(r"pub struct EventEnvelope \{(.*?)\n\}",(ROOT/"crates/platform/src/domain.rs").read_text(),re.S)
camel=lambda name:re.sub(r"_([a-z])",lambda m:m[1].upper(),name)
fields={camel(f) for f in re.findall(r"pub (\w+):",struct[1])}
if fields!=set(envelope["required"]) or fields!=set(envelope["properties"]):
    raise SystemExit(f"Event envelope schema/Rust mismatch: {fields ^ set(envelope['required'])}")
asyncapi=(ROOT/"contracts/asyncapi/piggybank.asyncapi.yaml").read_text()
if "asyncapi: 3.0.0" not in asyncapi or "../events/envelope.schema.json" not in asyncapi:
    raise SystemExit("AsyncAPI document must be 3.0.0 and reference the event envelope schema")
with tempfile.TemporaryDirectory() as temporary:
    target=Path(temporary)/"schema.d.ts"
    subprocess.run([str(ROOT/"scripts/npm.sh"),"exec","--","openapi-typescript",str(SPEC),"--output",str(target)],cwd=ROOT,check=True)
    if args.check:
        if not OUTPUT.exists() or OUTPUT.read_text()!=target.read_text():raise SystemExit("Generated client types are stale; run make contracts.")
    else:
        OUTPUT.write_text(target.read_text())
print(f"Implemented contract and generated client {'checked' if args.check else 'updated'}: {len(paths)} actual route patterns.")
