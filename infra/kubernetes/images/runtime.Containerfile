# Piggybank runtime image (ADR 0003, P7): every Rust deployable in one image; the Deployment chooses the command
# (bank-api with BANK_SERVICE=<domain>, bank-worker, api-router, bank-bff, provider-simulator, bank-migrate) and the
# platform-agent sidecar. Built with Podman from the repository root:
#   podman build -f infra/kubernetes/images/runtime.Containerfile -t localhost/piggybank-runtime:local .
# Cache mounts keep the Cargo registry and target directory between builds. Base images are pinned by digest.
FROM docker.io/library/rust:1.97.0-bookworm@sha256:b5a086f64ffecaa4e283063184770107915756739598173e1f5712d6b34b84d0 AS build
WORKDIR /build
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY crates ./crates
COPY apps/api-router ./apps/api-router
COPY apps/bank-api ./apps/bank-api
COPY apps/bank-bff ./apps/bank-bff
COPY apps/bank-worker ./apps/bank-worker
COPY apps/provider-simulator ./apps/provider-simulator
COPY apps/platform-agent ./apps/platform-agent
COPY migrations ./migrations
COPY contracts ./contracts
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/build/target \
    cargo build --release --locked \
      -p bank-api -p bank-worker -p api-router -p bank-bff -p provider-simulator -p platform-agent \
    && mkdir -p /out \
    && cp target/release/bank-api target/release/bank-migrate target/release/bank-worker target/release/api-router \
          target/release/bank-bff target/release/provider-simulator target/release/platform-agent /out/

FROM docker.io/library/debian:bookworm-slim@sha256:734a72b3d6142a71993b4bc580ca01d8ca687f77a2c422d96a961d3376b179bc
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --system --gid 10001 bank \
    && useradd --system --uid 10001 --gid bank --no-create-home bank
COPY --from=build /out/ /usr/local/bin/
USER 10001:10001
WORKDIR /tmp
CMD ["bank-api"]
