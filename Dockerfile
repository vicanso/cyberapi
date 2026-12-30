# syntax=docker/dockerfile:1
#
# The browser build of CyberAPI as one image: `cyberapi-bridge` in release
# form with the release page compiled in, as `make web-dist` builds it. Not
# the desktop app, which needs a window. The projects and accounts live in
# PostgreSQL or MySQL, so the image keeps nothing of its own:
#
#   docker run -p 7380:7380 -e CYBERAPI_BRIDGE_STORE=postgres://user:password@host/db vicanso/cyberapi-web
#
# and make the administrator on the page with the setup token it logs.
#
# Self-contained on purpose: `docker build .` on a fresh clone produces the
# image, with no page built beforehand. The price is that each architecture
# compiles the (architecture-independent) wasm for itself.

# Bookworm, for the glibc of the distroless image below.
FROM rust:1-bookworm AS builder

# Pinned, rather than whatever is newest when the image builds: an unpinned
# install resolves afresh and lets a bad upstream release break ours.
ARG WASM_PACK_VERSION=0.15.0
# From GitHub, not apt: Debian's binaryen is older than the wasm a current
# rustc emits, and `wasm-opt` refuses what it cannot parse.
ARG BINARYEN_VERSION=version_132
# Pinned WASI SDK for compiling `cyberapi-script-worker` (QuickJS C sources
# via `rquickjs-sys`) to `wasm32-wasip1`.
ARG WASI_SDK_VERSION=35.0

# clang/libclang: build scripts that run bindgen and wasm tooling.
# perl/make/pkg-config: vendored OpenSSL and libgit2 for the bridge.
# gcc (from rust:1-bookworm): native QuickJS C compilation via `rquickjs-sys`.
# python3: scripts/web-bundle.sh. curl: binaryen and wasi-sdk.
RUN apt-get update \
    && apt-get install -y --no-install-recommends clang libclang-dev python3 curl ca-certificates brotli perl make pkg-config \
    && rm -rf /var/lib/apt/lists/*

RUN arch="$(uname -m)" \
    && curl -fsSL "https://github.com/WebAssembly/binaryen/releases/download/${BINARYEN_VERSION}/binaryen-${BINARYEN_VERSION}-${arch}-linux.tar.gz" \
        | tar -xz -C /opt \
    && ln -s "/opt/binaryen-${BINARYEN_VERSION}/bin/wasm-opt" /usr/local/bin/wasm-opt \
    && wasm-opt --version \
    && case "$arch" in \
        x86_64) wasi_arch="x86_64" ;; \
        aarch64) wasi_arch="arm64" ;; \
        *) echo "unsupported architecture for wasi-sdk: $arch" >&2; exit 1 ;; \
    esac \
    && wasi_tag="wasi-sdk-${WASI_SDK_VERSION%%.*}" \
    && mkdir -p /opt/wasi-sdk \
    && curl -fsSL "https://github.com/WebAssembly/wasi-sdk/releases/download/${wasi_tag}/wasi-sdk-${WASI_SDK_VERSION}-${wasi_arch}-linux.tar.gz" \
        | tar -xz -C /opt/wasi-sdk --strip-components=1 \
    && /opt/wasi-sdk/bin/clang --version

ENV WASI_SDK=/opt/wasi-sdk \
    WASI_SDK_PATH=/opt/wasi-sdk

# A download that stalls is retried rather than fatal, and HTTP/2
# multiplexing is off: behind a flaky NAT it is what turns one slow stream
# into "transferred 0 bytes in 30s" for all of them. Harmless on a good line.
ENV CARGO_NET_RETRY=10 \
    CARGO_HTTP_TIMEOUT=120 \
    CARGO_HTTP_MULTIPLEXING=false

# Optional, for a network where crates.io and static.rust-lang.org crawl:
#   --build-arg CARGO_MIRROR=sparse+https://rsproxy.cn/index/
#   --build-arg RUSTUP_DIST_SERVER=https://mirrors.ustc.edu.cn/rust-static
# Unset, as CI builds, nothing changes. A mirror changes where crates come
# from, not what `Cargo.lock` pins: `--locked` means the same versions and
# checksums.
ARG CARGO_MIRROR=""
RUN if [ -n "$CARGO_MIRROR" ]; then \
        printf '[source.crates-io]\nreplace-with = "mirror"\n\n[source.mirror]\nregistry = "%s"\n' "$CARGO_MIRROR" \
            > "$CARGO_HOME/config.toml"; \
    fi

RUN cargo install --locked "wasm-pack@${WASM_PACK_VERSION}"

WORKDIR /src

# The two toolchains, before the sources, so that a source change does not
# download them again: the pinned stable for the bridge, and the nightly the
# browser backend needs, which `cyberapi-web/` selects for itself.
COPY rust-toolchain.toml ./
COPY cyberapi-web/rust-toolchain.toml cyberapi-web/
# Declared here and not with `CARGO_MIRROR` above: an ARG is part of the cache
# key of every step after it, and this one has no business invalidating the
# wasm-pack install. Exported only when given: an empty value is not "the
# default".
ARG RUSTUP_DIST_SERVER=""
RUN if [ -n "$RUSTUP_DIST_SERVER" ]; then export RUSTUP_DIST_SERVER; else unset RUSTUP_DIST_SERVER; fi \
    && rustup toolchain install "$(sed -n 's/^channel = "\(.*\)"/\1/p' rust-toolchain.toml)" \
        --profile minimal --no-self-update \
    && rustup toolchain install "$(sed -n 's/^channel = "\(.*\)"/\1/p' cyberapi-web/rust-toolchain.toml)" \
        --profile minimal --no-self-update --target wasm32-unknown-unknown,wasm32-wasip1

COPY . .

# What the bridge reports as its version (#54): a nightly's own and the
# commit, given by docker.yml; empty, Cargo.toml's version alone.
ARG CYBERAPI_VERSION=""
ARG CYBERAPI_COMMIT=""

ENV CARGO_TARGET_DIR=/src/target

# The page first (main UI wasm + lazy WASI QuickJS worker wasm), in its
# release form, because the bridge embeds whatever `cyberapi-web/www/` holds
# when it is compiled, and its `build.rs` refuses a release build that would
# embed no module. Cargo's downloads and target directory are cache mounts,
# kept between local builds and out of the layers: the binary is copied out
# of them.
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/src/target,sharing=locked \
    scripts/web-bundle.sh --release \
    && cargo build --release --locked -p cyberapi-bridge \
    && cp target/release/cyberapi-bridge /cyberapi-bridge

# glibc and libgcc and nothing else: no shell, no package manager, not root.
# Requests are checked against its certificate store (the binary's own
# Mozilla roots when there is none).
FROM gcr.io/distroless/cc-debian12:nonroot

COPY --from=builder /cyberapi-bridge /usr/local/bin/cyberapi-bridge

# Every interface, because inside a container loopback reaches nobody; what
# is published, and to whom, is `docker run -p`'s decision. An environment
# variable rather than an argument: arguments to `docker run` (such as
# `--insecure-cookie` behind plain http, where the Secure login cookie is
# dropped, or `--allow-target 10.0.0.0/8` for a private range: requests go
# to public addresses only)
# are passed to the bridge and would replace it.
ENV CYBERAPI_BRIDGE_LISTEN=0.0.0.0:7380
EXPOSE 7380

ENTRYPOINT ["/usr/local/bin/cyberapi-bridge"]
