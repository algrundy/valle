# # Local vworker container

# The build requires both the `valle` and `vact` repositories because `vworker`
# currently uses the sibling path dependency `vact/crates/vact-host-bindings`.
# Run the build from their common parent. The explicit archive keeps unrelated
# repositories, Git data, credentials, and generated `target` trees out of the
# Docker context:

# ```bash
# cd /home/smackman/flatfoot-intelligence
# tar -cf - \
#   valle/Cargo.toml valle/Cargo.lock valle/crates \
#   vact/Cargo.toml vact/Cargo.lock vact/crates \
#   vact/functions/csv-to-json vact/tools/vactl vact/wit \
#   | docker build \
#       --file valle/crates/vworker/Dockerfile \
#       --tag valle/vworker:dev \
#       -
# ```

# Smoke-test the command-line interface:

# ```bash
# docker run --rm valle/vworker:dev --help
# docker run --rm valle/vworker:dev health --help
# ```

# Verify that the configured container user is not root and that its state
# paths are writable:

# ```bash
# docker image inspect valle/vworker:dev --format '{{.Config.User}}'
# docker run --rm --entrypoint /usr/bin/id valle/vworker:dev
# docker run --rm --entrypoint /bin/sh valle/vworker:dev \
#   -c 'test -w "$VWORKER_CACHE_ROOT" && touch "$VWORKER_HEALTH_FILE"'
# ```

# Running the worker itself requires a published immutable plan plus the MinIO,
# NATS, descriptor-verification, deployment, and instance settings expected by
# `vworker run`. Those values must be injected when the container is created;
# they are intentionally absent from the image.

# The sibling-repository build context is a local-development limitation. A
# portable image build will require publishing, vendoring, or relocating
# `vact-host-bindings` so a standalone Valle checkout can resolve it.
