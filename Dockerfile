# syntax=docker/dockerfile:1.7
#
# Stelly's server: the API, the crawl and the whole analysis pipeline, in one
# binary. The CLAP weights (~620MB) are not in the image; the server fetches
# them into /data/models the first time analyse, build-space or text steering
# needs them, or up front with `stelly-server models`.
#
# Build from the repo root; the context needs the workspace manifests, core/,
# app/, server/ and schema.sql.
#
#   docker build -t stelly-server .

ARG RUST_VERSION=1.96.0
ARG DEBIAN_SUITE=trixie

# --------------------------------------------------------------------- build

FROM rust:${RUST_VERSION}-${DEBIAN_SUITE} AS builder

# SQLite is `bundled` and tokenizers brings onig, so both want a C compiler;
# Signalsmith Stretch, stelly-mix's keylock, is C++ bound through libclang.
RUN apt-get update \
 && apt-get install -y --no-install-recommends build-essential pkg-config clang libclang-dev \
 && rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY core ./core
COPY app ./app
COPY server ./server
# `db.rs` embeds it with include_str!, so it is a build input, not data.
COPY schema.sql ./schema.sql

# No GTK, no webkit: the server depends on `stelly-core`, not the app, so
# nothing here wants a window. app/ is copied only because it is a workspace
# member and cargo wants its manifest.
#
# `ort` fetches an onnxruntime build during this step, so the build needs the
# network. Whatever it leaves behind gets carried into the runtime image; the
# cache mount means the target directory is gone by the time the layer lands,
# hence the copy into /out inside the same step.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/app/target \
    set -eu; \
    cargo build --release --locked -p stelly-server; \
    mkdir -p /out; \
    cp target/release/stelly-server /out/; \
    find target/release -name 'libonnxruntime*.so*' -exec cp {} /out/ \;

# -------------------------------------------------------------------- server

FROM debian:${DEBIAN_SUITE}-slim AS server

# libstdc++ for onnxruntime, curl for the healthcheck.
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl libstdc++6 \
 && rm -rf /var/lib/apt/lists/*

# Not --system: that expects a uid below SYS_UID_MAX, and a high fixed uid is
# what keeps a bind-mounted /data chownable to something predictable.
RUN useradd --uid 10001 --user-group --create-home --home-dir /home/stelly \
        --shell /usr/sbin/nologin stelly

COPY --from=builder /out/ /opt/stelly/
RUN set -eu; \
    mv /opt/stelly/stelly-server /usr/local/bin/stelly-server; \
    find /opt/stelly -name 'libonnxruntime*.so*' -exec mv {} /usr/local/lib/ \; ; \
    ldconfig; \
    rm -rf /opt/stelly

# The corpus, the space, the device tokens and the model weights all live in
# /data, it is the only thing here worth a backup. /cache holds fetched
# excerpts, evicted as analyse runs, rendered mixes, evicted past
# STELLY_MIX_CACHE_GB (4 by default), and DJ exports, a mix's whole tracks
# held until the app has fetched them, an hour at most. Catalogue credentials are the music
# provider's, in its own image.
ENV HOME=/home/stelly \
    STELLY_DATA_DIR=/data \
    STELLY_ENV_DIR=/data \
    STELLY_MODEL_DIR=/data/models \
    STELLY_CACHE_DIR=/cache/audio \
    STELLY_MIX_DIR=/cache/mixes \
    STELLY_EXPORT_DIR=/cache/exports

RUN set -eu; \
    mkdir -p /data/models /cache/audio /cache/mixes /cache/exports; \
    chown -R stelly:stelly /data /cache

WORKDIR /data
USER stelly
EXPOSE 7700

HEALTHCHECK --interval=30s --timeout=3s --start-period=15s --retries=3 \
    CMD curl -fsS http://127.0.0.1:7700/api/health || exit 1

# Subcommands pass straight through: `docker run … analyse`, `… pair --name phone`.
ENTRYPOINT ["stelly-server"]
CMD ["serve", "--bind", "0.0.0.0:7700"]
