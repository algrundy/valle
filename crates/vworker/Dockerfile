# syntax=docker/dockerfile:1

FROM rust:1.97-bookworm AS builder
WORKDIR /build

# The build context is a curated archive containing the sibling `valle` and
# `vact` Cargo sources. See Dockerfile.md for the reproducible build command.
COPY valle /build/valle
COPY vact /build/vact

WORKDIR /build/valle
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    cargo build --locked --release -p vworker

FROM debian:bookworm-slim AS runtime
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates libgcc-s1 \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --system --gid 10001 vworker \
    && useradd --system --uid 10001 --gid 10001 \
        --home-dir /var/lib/vworker --create-home \
        --shell /usr/sbin/nologin vworker \
    && install -d -o vworker -g vworker /var/lib/vworker/cache

COPY --from=builder /build/valle/target/release/vworker /usr/local/bin/vworker

ENV VWORKER_CACHE_ROOT=/var/lib/vworker/cache \
    VWORKER_HEALTH_FILE=/var/lib/vworker/health

WORKDIR /var/lib/vworker
USER 10001:10001

HEALTHCHECK --interval=10s --timeout=3s --start-period=10s --retries=3 \
    CMD ["vworker", "health"]

ENTRYPOINT ["vworker"]
