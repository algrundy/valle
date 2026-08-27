FROM rust:1.97-bookworm AS builder
WORKDIR /build
COPY core /build/core
COPY soopvalled-patched/valled /build/soopvalled-patched/valled
RUN cargo build --release --manifest-path /build/soopvalled-patched/valled/Cargo.toml

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/*
COPY --from=builder /build/soopvalled-patched/valled/target/release/valled /usr/local/bin/valled
ENTRYPOINT ["valled"]
