# syntax=docker/dockerfile:1

# The server; with the docling converter and its models (OCR on this machine):
#   docker build --target server-docling --build-arg FEATURES=docling .

ARG RUST_VERSION=1.100

FROM rust:${RUST_VERSION}-trixie AS builder

WORKDIR /build

COPY Cargo.toml Cargo.lock ./
COPY crates ./crates

ARG FEATURES=""

# Cache mounts keep the registry and compiled dependencies between builds, so a source change
# does not rebuild every dependency. The binary is copied out because the target dir is a mount.
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/usr/local/cargo/git,sharing=locked \
    --mount=type=cache,target=/build/target,sharing=locked \
    cargo build --release --locked -p docler-cli --features "${FEATURES}" \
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

FROM builder AS models

# With a fixed time, so that the layer is the same one in each release with the same models.
RUN docler-rs models download --dir /docling-models \
    && find /docling-models -exec touch --date=@0 {} +

FROM runtime AS server-docling

COPY --from=models /docling-models /docling-models

ENV DOCLING_RS_MODELS_DIR="/docling-models"
ENV DOCLER_API_CONVERTERS="default,docling"

# Last, so that a build without `--target` makes this one.
FROM runtime AS server
