.PHONY: dev dev-fast debug debug-fast check fmt lint lint-fast test release desktop-dist desktop-dist-fast bundle bundle-fast icons nightly version version-patch version-minor version-major check-web web-bundle web-release web-serve web-dist docker db-up db-down test-sql bridge cli helm-lint

# The desktop app.
dev:
	cargo run

dev-fast:
	cargo run --no-default-features --features gpui-fast

debug:
	RUST_LOG=debug cargo run

debug-fast:
	RUST_LOG=debug cargo run --no-default-features --features gpui-fast

check:
	cargo check

fmt:
	cargo fmt --all

# The desktop's gate: run it before calling any change done.
lint:
	cargo fmt --all --check
	cargo clippy --all-targets --all -- --deny=warnings

# The optional GPUI Fast desktop engine's gate (`gpui-fast` feature).
lint-fast:
	cargo clippy --all-targets --no-default-features --features gpui-fast -- --deny=warnings
	cargo test --no-default-features --features gpui-fast

test:
	cargo test --all

release:
	cargo build --release

# The desktop package for this host (cargo-bundle): a .dmg on macOS, a .deb
# and a tarball on Linux, a zip on Windows, in <target dir>/desktop-dist.
desktop-dist:
	scripts/desktop-dist.sh

# The GPUI Fast desktop package only (`cyberapi-<version>-<triple>-fast.*`).
desktop-dist-fast:
	CYBERAPI_VARIANT=fast scripts/desktop-dist.sh

# The macOS app only (cargo-bundle 0.11): CyberAPI.app in
# <target dir>/release/bundle/osx. Ad-hoc signed so this Mac can open it;
# CYBERAPI_SIGN_IDENTITY signs with a Developer ID instead. The .dmg is
# desktop-dist.
bundle:
	scripts/bundle.sh

bundle-fast:
	CYBERAPI_VARIANT=fast scripts/bundle.sh

# Every platform's icon (resources/icons, the page's) made again from
# icons/cyberapi.png. Run on macOS.
icons:
	scripts/icons.sh

# The nightly build, started now and built even if the branch has not moved
# (.github/workflows/nightly.yml): of main, or of the pushed branch NIGHTLY_REF
# names. Needs `gh`, signed in.
NIGHTLY_REF ?= main

nightly:
	gh workflow run nightly.yml --ref $(NIGHTLY_REF) -f force=true

# The version every crate and package carries: [workspace.package] in
# Cargo.toml.
VERSION := $(shell sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -1)

# CHANGELOG.md's section for the coming tag v$(VERSION): the commits since the
# last version tag, by type (git-cliff, cliff.toml). Cargo.toml must already
# hold that version — version-{patch,minor,major} bump it first. Run it last
# before committing (`chore: version X.Y.Z`) and tagging: it refuses a
# version CHANGELOG.md already has, so delete that section to make it again.
version:
	@if grep -q '^## \[$(VERSION)\]' CHANGELOG.md 2>/dev/null; then \
		echo "CHANGELOG.md already has $(VERSION)" >&2; exit 1; \
	fi
	@if [ -f CHANGELOG.md ]; then \
		git cliff --unreleased --tag v$(VERSION) --prepend CHANGELOG.md; \
	else \
		git cliff --unreleased --tag v$(VERSION) --output CHANGELOG.md; \
	fi

# Bump Cargo.toml (and Cargo.lock), then `version` in a new make: VERSION is
# read when this one starts, so only the recursive $(MAKE) sees the new one.
version-patch:
	scripts/bump-version.sh patch
	$(MAKE) version

version-minor:
	scripts/bump-version.sh minor
	$(MAKE) version

version-major:
	scripts/bump-version.sh major
	$(MAKE) version

# The SQL store against real databases: `make db-up` starts PostgreSQL and
# MySQL in local containers (Apple's `container`), `make test-sql` runs the
# shared suite and the access rules on both. Without the variables those
# tests skip, so `make test` needs no database.
PG_URL ?= postgres://cyberapi:cyberapi@127.0.0.1:55432/cyberapi
MYSQL_URL ?= mysql://cyberapi:cyberapi@127.0.0.1:53306/cyberapi

db-up:
	scripts/db.sh up

db-down:
	scripts/db.sh down

test-sql:
	CYBERAPI_TEST_POSTGRES=$(PG_URL) CYBERAPI_TEST_MYSQL=$(MYSQL_URL) cargo test -p cyberapi-store-sql -p cyberapi-bridge

# The bridge on the local PostgreSQL, serving the last `make web-bundle`:
# open http://127.0.0.1:7380/. The first visit makes the administrator with
# the setup token `dev`. Requests may go to this machine, for local APIs.
# G6: the Helm chart, rendered with a database named (it refuses to without).
helm-lint:
	helm lint deploy/helm/cyberapi --set store.url=postgres://user:password@db:5432/cyberapi
	helm template cyberapi deploy/helm/cyberapi --set store.url=postgres://user:password@db:5432/cyberapi > /dev/null

# A4: the command line, `cyberapi-cli run`, in the target directory's release/.
cli:
	cargo build --release -p cyberapi-cli

bridge:
	CYBERAPI_BRIDGE_STORE=$(PG_URL) CYBERAPI_BRIDGE_SETUP_TOKEN=dev cargo run -p cyberapi-bridge -- --insecure-cookie --allow-target 127.0.0.0/8,::1/128

# The browser's gate, which sees nothing of the desktop (and `lint` sees
# nothing of wasm). Runs from cyberapi-web/, whose rust-toolchain.toml selects
# the nightly GPUI's web backend needs. Every crate under `crates/` that the
# page links is listed: they all build for wasm.
check-web:
	cd cyberapi-web && cargo check --target wasm32-unknown-unknown -p cyberapi-core -p cyberapi-store -p cyberapi-store-bridge -p cyberapi-http -p cyberapi-service -p cyberapi-gui -p cyberapi-web
	cd cyberapi-web && cargo metadata --manifest-path ../crates/cyberapi-script-worker/Cargo.toml --format-version 1 --locked > /dev/null

# The browser bundle (`cargo install wasm-pack` once). `web-bundle` is the
# iteration build, `web-release` the shipped form (needs binaryen's wasm-opt).
# Both write cyberapi-web/www/, which `make bridge` serves with the API
# (`web-serve` serves the files alone, with no store behind them).
web-bundle:
	scripts/web-bundle.sh

web-release:
	scripts/web-bundle.sh --release

web-serve:
	python3 -m http.server 7381 --bind 127.0.0.1 --directory cyberapi-web/www

# The browser build's deployment: the release bridge with the release page
# compiled in, as one tarball in <target dir>/web-dist. Build on the platform
# it will run on.
web-dist:
	scripts/web-dist.sh

# The browser build as an image (Dockerfile), for this machine's architecture:
# the same bridge with the page compiled in, as vicanso/cyberapi-web:dev. CI
# pushes it to Docker Hub (.github/workflows/docker.yml). DOCKER=container
# builds with Apple's container; DOCKER_ARGS passes more, such as
# --build-arg CARGO_MIRROR=sparse+https://rsproxy.cn/index/.
DOCKER ?= docker

docker:
	$(DOCKER) build -t vicanso/cyberapi-web:dev $(DOCKER_ARGS) .
