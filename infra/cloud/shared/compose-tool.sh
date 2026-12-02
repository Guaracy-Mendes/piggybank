# Sourced by install-release.sh and ops.sh from the release's deployment directory. Podman is the only container
# runtime: the pinned, hash-verified podman-compose lives on the persistent disk, so a replacement boot disk keeps it.
compose_tool=/srv/piggybank/tools/podman-compose

ensure_compose_tool() {
  local want
  want=$(sha256sum compose-requirements.txt | cut -d' ' -f1)
  if [[ ! -x "$compose_tool/bin/podman-compose" || "$(cat "$compose_tool/.requirements.sha256" 2>/dev/null)" != "$want" ]]; then
    rm -rf "$compose_tool"
    python3 -m venv "$compose_tool"
    "$compose_tool/bin/python" -m pip install --quiet --disable-pip-version-check --no-cache-dir \
      --only-binary=:all: --require-hashes -r compose-requirements.txt
    printf '%s\n' "$want" > "$compose_tool/.requirements.sha256"
  fi
}

# podman-compose reads one env file; the release identifier comes from release.env through the environment.
compose() {
  RELEASE_ID="$(sed -n 's/^RELEASE_ID=//p' release.env)" \
    "$compose_tool/bin/podman-compose" --env-file /srv/piggybank/state/.env -f compose.yaml "$@"
}

# Replaces Compose's --wait for PostgreSQL: poll its own readiness check.
wait_postgres() {
  for _ in $(seq 1 120); do
    compose exec -T postgres pg_isready -h 127.0.0.1 -p 15432 -U bank_admin -d piggybank >/dev/null 2>&1 && return 0
    sleep 2
  done
  echo 'PostgreSQL did not become ready'; return 1
}

# The broker answers its own liveness check once its listeners are up.
wait_rabbitmq() {
  for _ in $(seq 1 120); do
    compose exec -T rabbitmq rabbitmq-diagnostics -q check_port_connectivity >/dev/null 2>&1 && return 0
    sleep 2
  done
  echo 'RabbitMQ did not become ready'; return 1
}
