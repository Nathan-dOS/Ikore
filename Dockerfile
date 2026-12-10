# syntax=docker/dockerfile:1
ARG RUST_IMAGE=rust:1.98.0-bookworm
FROM ${RUST_IMAGE} AS harness

LABEL org.opencontainers.image.title="ikore-headless"
LABEL org.opencontainers.image.description="Linux headless harness for Ikore contracts, terminal, core, editor and test-support"
LABEL org.opencontainers.image.source="https://github.com/Nathan-dOS/Ikore"

ENV DEBIAN_FRONTEND=noninteractive \
    CARGO_TERM_COLOR=always \
    RUST_BACKTRACE=1

# System build dependencies for the C libraries (SQLite3, tree-sitter, OpenSSL, D-Bus)
RUN apt-get update && apt-get install -y --no-install-recommends \
        build-essential pkg-config cmake libssl-dev libclang-dev libdbus-1-dev \
        curl ca-certificates \
    && rm -rf /var/lib/apt/lists/*

# Keep in step with rust-toolchain.toml
ARG RUST_TOOLCHAIN=1.98.0
RUN rustup default ${RUST_TOOLCHAIN} && rustup component add clippy rustfmt

WORKDIR /workspace
COPY Cargo.toml Cargo.lock rust-toolchain.toml clippy.toml ./
COPY .cargo ./.cargo
COPY third_party ./third_party
COPY crates ./crates

# Check the lockfile and fetch registry sources into BuildKit's cache. Cache
# mounts are not part of the image: containers get the registry from the
# compose volumes (or .ci-cache/ in CI).
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    cargo fetch --locked

CMD ["cargo", "test-headless"]

FROM harness AS ci
ARG IKORE_DOCKER_UID=1000
ARG IKORE_DOCKER_GID=1000
ARG TARGETARCH
ARG NEXTEST_VERSION=0.9.152
RUN set -eu; \
    case "$TARGETARCH" in \
        amd64) platform=linux-musl ;; \
        arm64) platform=linux-arm-musl ;; \
        *) echo "Unsupported Nextest platform: $TARGETARCH" >&2; exit 1 ;; \
    esac; \
    curl -fLsS "https://get.nexte.st/$NEXTEST_VERSION/$platform" -o /tmp/cargo-nextest.tar.gz; \
    tar -xzf /tmp/cargo-nextest.tar.gz -C /usr/local/cargo/bin; \
    rm /tmp/cargo-nextest.tar.gz; \
    groupadd --gid "$IKORE_DOCKER_GID" ikore-ci; \
    useradd --uid "$IKORE_DOCKER_UID" --gid "$IKORE_DOCKER_GID" --create-home ikore-ci; \
    chown -R ikore-ci:ikore-ci /usr/local/cargo
USER ikore-ci

FROM harness AS development
