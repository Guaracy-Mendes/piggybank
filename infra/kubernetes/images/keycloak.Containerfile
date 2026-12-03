# Keycloak with the Piggybank theme and realm imports baked in (ADR 0003, P7): a theme is a directory tree, which
# ConfigMaps cannot carry. Built from the repository root:
#   podman build -f infra/kubernetes/images/keycloak.Containerfile -t localhost/piggybank-keycloak:local .
FROM quay.io/keycloak/keycloak:26.5.0@sha256:24896bcb632fa37445c8ca979886f5b2370651335b92ed72724369f8e5f56b4f
COPY infra/identity/customers-realm.json infra/identity/workforce-realm.json /opt/keycloak/data/import/
COPY infra/identity/themes/piggybank /opt/keycloak/themes/piggybank
