# syntax=docker/dockerfile:1.7
# RasterVeil web app: WebAssembly engine + Vite build, served by unprivileged NGINX.

FROM rust:1.97-slim-trixie AS wasm
ARG WASM_BINDGEN_VERSION=0.2.130
RUN apt-get update \
 && apt-get install -y --no-install-recommends binaryen \
 && rm -rf /var/lib/apt/lists/* \
 && rustup target add wasm32-unknown-unknown
RUN --mount=type=cache,id=rv-cargo-registry,target=/usr/local/cargo/registry \
    cargo install wasm-bindgen-cli --version "${WASM_BINDGEN_VERSION}" --locked
WORKDIR /src
# The multithreaded engine rebuilds std with atomics: pinned nightly + rust-src.
COPY scripts/wasm-threads-toolchain scripts/wasm-threads-toolchain
RUN rustup toolchain install "$(cat scripts/wasm-threads-toolchain)" \
      --profile minimal --component rust-src --target wasm32-unknown-unknown
COPY Cargo.toml Cargo.lock ./
COPY .cargo .cargo
COPY crates crates
COPY apps/api/Cargo.toml apps/api/Cargo.toml
COPY apps/api/src apps/api/src
COPY apps/api/migrations apps/api/migrations
COPY scripts/build-wasm.sh scripts/build-wasm.sh
RUN --mount=type=cache,id=rv-cargo-registry,target=/usr/local/cargo/registry \
    --mount=type=cache,id=rv-wasm-target,target=/src/target \
    scripts/build-wasm.sh release

FROM node:24-alpine AS web
ENV COREPACK_ENABLE_DOWNLOAD_PROMPT=0
RUN corepack enable
WORKDIR /src
COPY package.json pnpm-lock.yaml pnpm-workspace.yaml ./
COPY apps/web/package.json apps/web/package.json
COPY packages/wasm-bridge/package.json packages/wasm-bridge/package.json
RUN --mount=type=cache,id=rv-pnpm-store,target=/root/.local/share/pnpm/store \
    pnpm install --frozen-lockfile
COPY apps/web apps/web
COPY packages/wasm-bridge packages/wasm-bridge
COPY scripts/precompress-wasm.mjs scripts/precompress-wasm.mjs
COPY --from=wasm /src/packages/wasm-bridge/pkg packages/wasm-bridge/pkg
COPY --from=wasm /src/packages/wasm-bridge/pkg-mt packages/wasm-bridge/pkg-mt
RUN pnpm --filter @rasterveil/web build \
 && find apps/web/dist -name '*.map' -delete \
 && node scripts/precompress-wasm.mjs apps/web/dist

FROM nginx:1.31-alpine
LABEL org.opencontainers.image.title="rasterveil-web" \
      org.opencontainers.image.source="https://github.com/Alexandru2984/RasterVeil" \
      org.opencontainers.image.licenses="UNLICENSED"
RUN rm -f /etc/nginx/conf.d/default.conf
COPY infra/docker/nginx/nginx.conf /etc/nginx/nginx.conf
COPY infra/docker/nginx/security-headers.conf /etc/nginx/security-headers.conf
COPY infra/docker/nginx/proxy.conf /etc/nginx/proxy.conf
COPY --from=web /src/apps/web/dist /usr/share/nginx/html
USER nginx
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
  CMD ["wget", "-q", "-O", "/dev/null", "http://127.0.0.1:8080/healthz"]
# Skip the stock entrypoint scripts (they expect root and rewrite config).
ENTRYPOINT []
CMD ["nginx", "-g", "daemon off;"]
