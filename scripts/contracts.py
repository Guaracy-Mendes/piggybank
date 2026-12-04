#!/usr/bin/env python3
"""Check implemented router/OpenAPI provenance and generated TypeScript drift."""
import argparse
import json
from pathlib import Path
import re
import subprocess
import sys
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
for source in [ROOT/"crates/platform/src/health.rs",ROOT/"crates/identity/src/sessions.rs",ROOT/"apps/bank-api/src/main.rs",ROOT/"apps/bank-api/src/approvals.rs",ROOT/"apps/bank-api/src/operations.rs",ROOT/"apps/bank-api/src/providers.rs",ROOT/"apps/bank-api/src/cases.rs",ROOT/"apps/bank-api/src/journeys.rs",ROOT/"apps/bank-api/src/servicing.rs",ROOT/"apps/bank-api/src/accounts.rs",ROOT/"apps/bank-api/src/terms.rs",ROOT/"apps/bank-api/src/administration.rs",ROOT/"apps/bank-api/src/payments.rs",ROOT/"apps/bank-api/src/finance.rs",ROOT/"apps/bank-api/src/periodic_offers.rs",ROOT/"apps/bank-api/src/consumer.rs",ROOT/"apps/bank-api/src/documents.rs",ROOT/"apps/bank-api/src/monitoring.rs",ROOT/"apps/bank-api/src/security.rs",ROOT/"apps/bank-api/src/metrics.rs",ROOT/"apps/bank-api/src/partners.rs",ROOT/"apps/bank-api/src/assisted.rs",ROOT/"apps/bank-api/src/atm.rs",ROOT/"apps/bank-api/src/batch.rs",ROOT/"apps/bank-api/src/analytics.rs",ROOT/"apps/bank-api/src/audiences.rs",ROOT/"apps/bank-api/src/routing.rs",ROOT/"apps/bank-api/src/liquidity.rs",ROOT/"apps/bank-api/src/delegations.rs",ROOT/"apps/bank-api/src/notifications.rs"]:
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
    "servicing":"onboarding","accounts":"ledger","terms":"documents","consumer":"ledger","periodic_offers":"documents","documents":"documents","analytics":"data",
    "audiences":"data","payments":"payments","atm":"payments","batch":"payments","routing":"payments","finance":"finance",
    "liquidity":"finance","delegations":"ledger","notifications":"data"}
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
# Internal APIs (ADR 0003, P5 later steps): authored per owner in contracts/openapi/internal/ and implemented in
# internal.rs. Every internal route is declared by its owner with the same methods, and none is public.
INTERNAL=ROOT/"contracts/openapi/internal"
internal_source=(ROOT/"apps/bank-api/src"/"internal.rs").read_text()  # not a public route module
internal_routes={}
for match in re.finditer(r'\.route\(\s*"([^"\n]+)"\s*,\s*(\w+)\(',internal_source):
    internal_routes.setdefault(match[1],set()).add(match[2])
declared_internal={}
# Why an internal call is synchronous rather than an event and a read model (ADR 0004 rule 2):
#  command           changes the owner's state and the caller needs the outcome;
#  decision          an authorization or current-state answer the caller acts on at once (re-checked in SQL; a copy would be stale);
#  receipt           the owner's record of a command's outcome by business key, read to recover a lost response;
#  fact-cut          authoritative facts at a recorded cut or cursor (reports, reconciliation, jobs, KPIs, exports, traces);
#  projection-source the owner's record read by a worker after an event, since events carry only minimized references;
#  query             a user's read served from the owner's record without keeping a copy (the event and read-model candidates).
SYNCHRONOUS={"command","decision","receipt","fact-cut","projection-source","query"}
for file in sorted(INTERNAL.glob("*.openapi.json")):
    owner_name=file.name.split(".")[0]
    if owner_name not in _svc.DOMAIN:raise SystemExit(f"Internal contract {file.name} names no domain service")
    for path,item in json.loads(file.read_text())["paths"].items():
        if not path.startswith(f"/internal/v1/{owner_name}/"):raise SystemExit(f"{file.name}: {path} is outside /internal/v1/{owner_name}/")
        declared_internal[path]=set(item)&{"get","post","put","patch","delete"}
        # ADR 0004 rule 2, events before synchronous calls: every internal operation says why it is synchronous.
        for method in declared_internal[path]:
            reason=item[method].get("x-synchronous")
            if reason not in SYNCHRONOUS:raise SystemExit(f"{file.name}: {method.upper()} {path} needs x-synchronous, one of {sorted(SYNCHRONOUS)} (ADR 0004)")
            if method=="get" and reason=="command":raise SystemExit(f"{file.name}: GET {path} cannot be a command (ADR 0004)")
if internal_routes!=declared_internal:
    differing=sorted(set(internal_routes)^set(declared_internal)) or sorted(p for p in internal_routes if internal_routes[p]!=declared_internal[p])
    raise SystemExit(f"Internal router/contract mismatch: {differing}")
if any(p.startswith("/internal/") for p in spec["paths"]):raise SystemExit("Internal paths must not appear in the public contract")
subprocess.run([str(ROOT/"scripts/npm.sh"),"exec","--","node","scripts/validate_openapi.mjs",*[str(f) for f in sorted(INTERNAL.glob("*.openapi.json"))]],cwd=ROOT,check=True)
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
# ADR 0004: one contract format per boundary. OpenAPI for HTTP and AsyncAPI for events; no GraphQL; protobuf only in
# contracts/proto/ for internal gRPC calls that met the measurement criteria, and then with buf lint and breaking in CI.
if re.search(r'name = "(async-graphql|juniper)[^"]*"',(ROOT/"Cargo.lock").read_text()) or '"node_modules/graphql"' in (ROOT/"package-lock.json").read_text():
    raise SystemExit("GraphQL is not adopted (ADR 0004)")
contract_files=[p for p in (ROOT/"contracts").rglob("*") if p.is_file()]
if any(p.suffix in (".graphql",".gql") for p in contract_files):raise SystemExit("GraphQL schemas are not adopted (ADR 0004)")
protos=[p for p in contract_files if p.suffix==".proto"]
if any(ROOT/"contracts/proto" not in p.parents for p in protos):raise SystemExit("Protobuf contracts belong in contracts/proto/ (ADR 0004)")
if protos:
    ci=(ROOT/"scripts/ci.py").read_text()
    if not (ROOT/"contracts/proto/buf.yaml").exists() or '"buf", "lint"' not in ci or '"buf", "breaking"' not in ci:
        raise SystemExit("Protobuf contracts need contracts/proto/buf.yaml and buf lint and buf breaking in CI (ADR 0004)")
# The event catalog (P8): every staged event listed, every queue binding listed, the AsyncAPI document current.
subprocess.run([sys.executable,str(ROOT/"scripts/event_catalog.py"),"--check"],cwd=ROOT,check=True)
with tempfile.TemporaryDirectory() as temporary:
    target=Path(temporary)/"schema.d.ts"
    subprocess.run([str(ROOT/"scripts/npm.sh"),"exec","--","openapi-typescript",str(SPEC),"--output",str(target)],cwd=ROOT,check=True)
    if args.check:
        if not OUTPUT.exists() or OUTPUT.read_text()!=target.read_text():raise SystemExit("Generated client types are stale; run make contracts.")
    else:
        OUTPUT.write_text(target.read_text())
print(f"Implemented contract and generated client {'checked' if args.check else 'updated'}: {len(paths)} actual route patterns.")
