# syntax=docker/dockerfile:1

FROM rust:1-bookworm AS builder

WORKDIR /build

# Copy workspace manifests and source
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates

RUN cargo build --release --locked --bin docler

FROM debian:bookworm-slim AS runtime

RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --create-home --uid 10001 docler

COPY --from=builder /build/target/release/docler /usr/local/bin/docler

USER docler
WORKDIR /home/docler

ENV PORT="8000"
ENV RUST_LOG="info"

EXPOSE 8000

CMD ["sh", "-c", "exec docler serve --host 0.0.0.0 --port ${PORT}"]
