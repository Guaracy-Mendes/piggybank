#!/usr/bin/env bash
# Runs cargo for the library-tools platform services (platform/library-tools submodule) with their own pinned
# toolchain and lockfile, e.g. `scripts/platform.sh build --locked -p gateway-service`.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
workspace="$root/platform/library-tools/rust"
[ -f "$workspace/Cargo.toml" ] || { echo "Missing submodule: run scripts/setup_git_remote.sh (git submodule update --init)." >&2; exit 1; }
toolchain="$(python3 -c 'import tomllib,sys; print(tomllib.load(open(sys.argv[1],"rb"))["toolchain"]["channel"])' "$workspace/rust-toolchain.toml")"
cd "$workspace"
if command -v rustup >/dev/null 2>&1; then exec rustup run "$toolchain" cargo "$@"; fi
exec "$HOME/.cargo/bin/rustup" run "$toolchain" cargo "$@"
