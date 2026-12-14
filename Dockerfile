# syntax=docker/dockerfile:1

ARG RUST_VERSION=1.100

FROM rust:${RUST_VERSION}-trixie AS builder

WORKDIR /build

COPY Cargo.toml Cargo.lock ./
COPY crates ./crates

# Cache mounts keep the registry and compiled dependencies between builds, so a source change
# does not rebuild every dependency. The binary is copied out because the target dir is a mount.
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/usr/local/cargo/git,sharing=locked \
    --mount=type=cache,target=/build/target,sharing=locked \
    cargo build --release --locked --bin docler-rs \
    && cp target/release/docler-rs /usr/local/bin/docler-rs

FROM debian:trixie-slim AS runtime

RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --create-home --uid 10001 docler

COPY --from=builder /usr/local/bin/docler-rs /usr/local/bin/docler-rs

USER docler
WORKDIR /home/docler

ENV PORT="8000"
ENV RUST_LOG="info"

EXPOSE 8000

# `exec` makes docler-rs PID 1; it handles SIGTERM itself (graceful shutdown on `docker stop`).
CMD ["sh", "-c", "exec docler-rs serve --host 0.0.0.0 --port ${PORT}"]
