# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Single-node ERPForAll server image. Secrets and server.toml are never baked in: the operator
# mounts them at /etc/erp (see docs/docker-image.md).
# Build from reviewed source: git archive HEAD | docker build -t erpforall:local -

# 1. Rust: the erp server and the UI compiler that the web build calls.
FROM rust:1.98.1-bookworm AS rust
WORKDIR /src
ARG CARGO_BUILD_JOBS=6
ARG SOURCE_REVISION
RUN apt-get update \
 && apt-get install -y --no-install-recommends lld \
 && rm -rf /var/lib/apt/lists/*
COPY . .
# poly1305_backend: the portable Poly1305 code. On x86-64 it is about four times faster than the
# AVX2 code picked at run time for the short values of encrypted fields
# (docs/benchmarks/field-encryption.md).
RUN if [ -n "$SOURCE_REVISION" ]; then \
      export ERP_BUILD_COMMIT="$SOURCE_REVISION" ERP_BUILD_DIRTY=0; \
    fi; \
    CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS="-C link-arg=-fuse-ld=lld --cfg poly1305_backend=\"soft\"" \
    cargo build --release --locked --jobs "$CARGO_BUILD_JOBS" \
      -p erp-cli --bin erp \
      -p erp-ui-compiler-cli --bin erp-ui-compile

# 2. Client assets: the human UI, built with the pinned Node and pnpm from scripts/web-toolchain.sh.
FROM node:24.22.0-bookworm-slim AS web
ENV PNPM_HOME=/pnpm PATH=/pnpm:$PATH
RUN npm install -g pnpm@10.34.7
WORKDIR /src
COPY --from=rust /src/target/release/erp-ui-compile /usr/local/bin/erp-ui-compile
COPY . .
RUN pnpm --dir web install --frozen-lockfile \
 && ERP_UI_COMPILER=/usr/local/bin/erp-ui-compile node web/scripts/build-human-ui.mjs \
      --addons all

# 3. Runtime: the binary, the addons and the assets, with no toolchains.
FROM debian:bookworm-slim AS runtime
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --home /srv/erp --shell /usr/sbin/nologin erp
COPY --from=rust /src/target/release/erp /usr/local/bin/erp
COPY --from=rust /src/addons /srv/erp/addons
COPY --from=web /src/web/dist/human-ui /srv/erp/assets
COPY --from=rust /src/LICENSE-MIT /src/LICENSE-APACHE /src/NOTICE /usr/share/doc/erpforall/
COPY --from=rust /src/LICENSES /usr/share/doc/erpforall/LICENSES
RUN find /srv/erp/addons -name node_modules -prune -exec rm -rf {} + \
 && find /srv/erp/addons -name target -prune -exec rm -rf {} +
# Writable by the runtime user only: the configuration directory and the state of one-time setup.
RUN install -d -o erp -g erp -m 0700 /etc/erp /var/lib/erp
USER erp
WORKDIR /srv/erp
EXPOSE 8069
# The config path is fixed; the file itself comes from a volume.
CMD ["erp", "server", "--config", "/etc/erp/server.toml"]
