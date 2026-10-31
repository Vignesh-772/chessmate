# syntax=docker/dockerfile:1
# Carrom's server image: the multi-app server built with carrom-core beside it,
# at the relative path its Cargo.toml names.
FROM rust:1.95-slim-bookworm AS builder
RUN apt-get update && apt-get install -y --no-install-recommends pkg-config && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY carrom-guys carrom-guys
COPY chessmate-platform chessmate-platform
WORKDIR /src/chessmate-platform
RUN cargo build --release --bin server

FROM debian:bookworm-slim AS runtime
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 carrom
COPY --from=builder /src/chessmate-platform/target/release/server /usr/local/bin/server
USER 10001
EXPOSE 8080
ENV BIND=0.0.0.0:8080
ENTRYPOINT ["/usr/local/bin/server"]
