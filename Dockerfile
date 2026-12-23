# syntax=docker/dockerfile:1
# PNeX Flow in a container (docs/architecture/packaging.md §3.4).
#
#     docker build -t pnex-flow .
#     docker run -d --name pnex-flow -p 127.0.0.1:1888:1888 -v pnex-flow:/data pnex-flow

FROM oven/bun:1.4.0-slim@sha256:e0ee68d16ccb9927bf02aa7dd8fd4bf3369ee6d46da04faa72b05ce8bfd135f6 AS bun

# The Node-RED editor.
FROM node:22-trixie-slim@sha256:45721e27b64d8e502e2f73c1662ecc4ec1e21da6c750402cbff7b508b4e42298 AS editor
WORKDIR /src/3rd-party/node-red
COPY 3rd-party/node-red/package.json 3rd-party/node-red/package-lock.json ./
RUN npm ci --ignore-scripts --no-audit --no-fund
COPY 3rd-party/node-red .
RUN npm run build

FROM rust:1.99.0-trixie@sha256:81015672d6939b0265f09adf96d5de125482bb1330106076956b0518e74edc90 AS rust
# The files of one toolchain build the runtime and the App.
ENV RUSTUP_TOOLCHAIN=1.99.0 CARGO_INCREMENTAL=0
# 0: one job for each processor.
ARG JOBS=0

# The App, in WebAssembly.
FROM rust AS app
ARG TARGETARCH
RUN rustup target add wasm32-unknown-unknown
RUN case "$TARGETARCH" in \
      amd64) arch=x86_64 sum=e65f1985faa9b707bed40daab41ec4f12a842901350b033eaf0c27b8d8aa0566 ;; \
      arm64) arch=aarch64 sum=f471ae1f16f73e4c9cf54063b50b1ced65f9a424dd1bb36436ab6a46cf1cb1a2 ;; \
      *) echo "no dx for $TARGETARCH"; exit 1 ;; \
    esac \
 && curl -fsSL -o /tmp/dx.tar.gz \
      "https://github.com/DioxusLabs/dioxus/releases/download/v0.8.0-alpha.4/dx-$arch-unknown-linux-gnu.tar.gz" \
 && echo "$sum  /tmp/dx.tar.gz" | sha256sum -c \
 && tar -xzf /tmp/dx.tar.gz -C /usr/local/bin dx \
 && rm /tmp/dx.tar.gz
COPY --from=bun /usr/local/bin/bun /usr/local/bin/bun
WORKDIR /src/ui
COPY ui/package.json ui/bun.lock ./
RUN bun install --frozen-lockfile
COPY ui .
RUN [ "$JOBS" = 0 ] || export CARGO_BUILD_JOBS="$JOBS"; \
    bun run css:build && dx bundle --platform web --release --out-dir dist

FROM rust AS runtime
WORKDIR /src
COPY . .
COPY --from=editor /src/3rd-party/node-red/packages/node_modules/@node-red/editor-client/public \
     3rd-party/node-red/packages/node_modules/@node-red/editor-client/public
COPY --from=app /src/ui/dist ui/dist
# `--version` shows them. The context has no git directory.
ARG GIT_HASH=unknown
ARG PNEX_FLOW_VERSION
RUN [ "$JOBS" = 0 ] || export CARGO_BUILD_JOBS="$JOBS"; \
    export PNEX_FLOW_NODE_RED_PREBUILT=1 PNEX_FLOW_BUILD_GIT_HASH="$GIT_HASH"; \
    [ -n "$PNEX_FLOW_VERSION" ] || unset PNEX_FLOW_VERSION; \
    cargo build --release --locked --features full --bin pnex-flow \
 && python3 scripts/stage-package.py target/release/pnex-flow /opt/pnex-flow

FROM debian:trixie-slim@sha256:faa19aad47c2bab02ff384beff2e98af8a452d6a089015a639b502e123d48979
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --uid 1000 --home-dir /data --no-create-home --shell /usr/sbin/nologin pnex \
 && install -d -o pnex -g pnex /data
COPY --from=runtime /opt/pnex-flow /opt/pnex-flow
ENV PNEX_FLOW_HOME=/data
WORKDIR /data
USER pnex
VOLUME /data
EXPOSE 1888
# Each HTTP answer is good: `httpAdminRoot` and `adminAuth` change what is at `/`.
HEALTHCHECK --interval=30s --timeout=5s --start-period=15s --start-interval=1s \
  CMD ["bash", "-c", "exec 3<>/dev/tcp/127.0.0.1/1888 && printf 'GET /api/health HTTP/1.0\\r\\n\\r\\n' >&3 && grep -q ^HTTP/ <&3"]
ENTRYPOINT ["/opt/pnex-flow/bin/pnex-flow"]
CMD ["run", "--bind", "0.0.0.0:1888"]
