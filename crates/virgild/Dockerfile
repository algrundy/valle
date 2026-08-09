FROM rust:1.97-bookworm AS builder
WORKDIR /build
COPY core /build/core
COPY soopvirgild-patched/virgild /build/soopvirgild-patched/virgild
RUN cargo build --release --manifest-path /build/soopvirgild-patched/virgild/Cargo.toml

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/*
COPY --from=builder /build/soopvirgild-patched/virgild/target/release/virgild /usr/local/bin/virgild
ENTRYPOINT ["virgild"]
