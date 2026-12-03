#!/usr/bin/env bash
# Runs the pinned, hash-verified kind (Kubernetes in containers) from .cache/kind, on the Podman provider (ADR 0003, P7).
# Podman is the only container runtime this project uses; kind's node is a rootless Podman container.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
version="v0.33.0"
sha256="aee6151561422756b764a4ae28e7f44cda5af5a9eead3cc9985112b1de8d8e0d"
binary="$root/.cache/kind/kind-$version"
command -v podman >/dev/null || { echo "Podman is required: https://podman.io/docs/installation" >&2; exit 1; }
if [ ! -x "$binary" ] || [ "$(sha256sum "$binary" | cut -d' ' -f1)" != "$sha256" ]; then
  mkdir -p "$root/.cache/kind"
  partial="$binary.partial"
  curl --fail --silent --show-error --location --proto '=https' --tlsv1.2 -o "$partial" \
    "https://github.com/kubernetes-sigs/kind/releases/download/$version/kind-linux-amd64"
  echo "$sha256  $partial" | sha256sum --check --quiet
  chmod 0755 "$partial"
  mv "$partial" "$binary"
fi
export KIND_EXPERIMENTAL_PROVIDER=podman
exec "$binary" "$@"
