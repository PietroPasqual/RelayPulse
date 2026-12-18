FROM rust:1-slim-bookworm AS builder

WORKDIR /app

RUN apt-get update && apt-get install -y --no-install-recommends pkg-config libssl-dev \
    && rm -rf /var/lib/apt/lists/*

COPY Cargo.toml Cargo.lock ./
COPY apps/api/Cargo.toml apps/api/Cargo.toml
COPY apps/api/build.rs apps/api/build.rs
COPY migrations migrations

# Pre-build dependencies for faster incremental rebuilds
RUN mkdir -p apps/api/src && touch apps/api/src/lib.rs && echo "fn main() {}" > apps/api/src/main.rs \
    && cargo build --release --bin relaypulse-api \
    && rm -rf apps/api/src

COPY apps/api/src apps/api/src
RUN touch apps/api/src/lib.rs apps/api/src/main.rs && cargo build --release --bin relaypulse-api

FROM debian:bookworm-slim AS runtime

RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --create-home --uid 10001 relaypulse

COPY --from=builder /app/target/release/relaypulse-api /usr/local/bin/relaypulse-api

USER relaypulse
EXPOSE 8080

CMD ["/usr/local/bin/relaypulse-api"]
