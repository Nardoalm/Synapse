# syntax=docker/dockerfile:1.7
# Builds the Discord gateway application and its runtime dependencies.
FROM rust:1.89-bookworm AS builder
WORKDIR /src
RUN apt-get update && apt-get install -y --no-install-recommends build-essential cmake pkg-config libssl-dev && rm -rf /var/lib/apt/lists/*
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY config ./config
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/src/target \
    cargo build --workspace --release --locked \
    && install -D /src/target/release/synapse-cli /src/out/synapse-cli

FROM debian:bookworm-slim AS runtime
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates libssl3 libgit2-1.5 \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 --create-home --shell /usr/sbin/nologin synapse
COPY --from=builder /src/out/synapse-cli /usr/local/bin/synapse-cli
COPY --chown=10001:10001 config/models.nvidia.json /etc/synapse/models.nvidia.json
ENV SYNAPSE_MODEL_CATALOG=/etc/synapse/models.nvidia.json
WORKDIR /var/lib/synapse
STOPSIGNAL SIGTERM
USER 10001:10001
ENTRYPOINT ["/usr/local/bin/synapse-cli"]
