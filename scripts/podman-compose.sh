#!/usr/bin/env bash
# Runs the pinned, hash-verified podman-compose from a project-local virtual environment (.cache/podman-compose).
# Podman is the only container runtime this project uses.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
requirements="$root/infra/podman/compose-requirements.txt"
venv="$root/.cache/podman-compose"
stamp="$venv/.requirements.sha256"
want="$(sha256sum "$requirements" | cut -d' ' -f1)"
command -v podman >/dev/null || { echo "Podman is required: https://podman.io/docs/installation" >&2; exit 1; }
if [ ! -x "$venv/bin/podman-compose" ] || [ "$(cat "$stamp" 2>/dev/null)" != "$want" ]; then
  rm -rf "$venv"
  python3 -m venv "$venv"
  "$venv/bin/python" -m pip install --quiet --disable-pip-version-check --no-cache-dir --only-binary=:all: \
    --require-hashes -r "$requirements"
  printf '%s\n' "$want" > "$stamp"
fi
exec "$venv/bin/podman-compose" "$@"
