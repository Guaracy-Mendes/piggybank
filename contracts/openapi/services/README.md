# Per-service OpenAPI contracts

API first (ADR 0003): each microservice's HTTP contract is authored here as `<service>.openapi.yaml` (OpenAPI 3.1) and changed before its code. TypeScript clients and Rust inter-service clients are generated from these files, and each service's router and responses are checked against its file in CI.

Until a service is extracted (P4 for the BFFs, P5 for domain services), its routes stay in the monolith contract [`../implemented.json`](../implemented.json), which remains the public contract at the gateway. Extraction moves the routes into the service's file without changing their public paths.

Conventions are shared with the monolith contract: [conventions](../conventions.md). Errors use RFC 9457 `application/problem+json`, with titles localized from `Accept-Language` (pt-BR by default, en, es-MX).

Internal service-to-service APIs are not part of this partition: see [`../internal/`](../internal/README.md).
