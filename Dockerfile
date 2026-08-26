# Build once, run anywhere: the same image runs on a single EC2 instance today
# and on ECS the day the server can scale horizontally. Nothing in here is
# specific to how it is being hosted.
#
# syntax=docker/dockerfile:1

FROM rust:1.95-slim-bookworm AS builder
WORKDIR /build

RUN apt-get update \
 && apt-get install -y --no-install-recommends pkg-config \
 && rm -rf /var/lib/apt/lists/*

# Dependencies first, so a source-only change does not rebuild the world.
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY crates/chess-core/Cargo.toml crates/chess-core/
COPY crates/protocol/Cargo.toml crates/protocol/
COPY crates/server/Cargo.toml crates/server/
RUN mkdir -p crates/chess-core/src crates/protocol/src crates/server/src \
 && echo 'fn main() {}' > crates/server/src/main.rs \
 && touch crates/server/src/lib.rs crates/chess-core/src/lib.rs crates/protocol/src/lib.rs \
 && cargo build --release --bin server 2>/dev/null || true

COPY crates crates
COPY conformance conformance
# Touch the real sources so cargo does not reuse the stub build above.
RUN touch crates/*/src/lib.rs crates/server/src/main.rs \
 && cargo build --release --bin server

# Distroless would be smaller, but the server opens TLS connections to Postgres
# and needs CA certificates; debian-slim keeps that boring.
FROM debian:bookworm-slim AS runtime
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 chessmate

COPY --from=builder /build/target/release/server /usr/local/bin/server

USER 10001
EXPOSE 8080
ENV BIND=0.0.0.0:8080
# Migrations are embedded in the binary by sqlx::migrate!, so there is nothing
# else to ship and no ordering problem between image and schema.
ENTRYPOINT ["/usr/local/bin/server"]
