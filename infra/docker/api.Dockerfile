# syntax=docker/dockerfile:1.7
# RasterVeil API: static-ish Rust binary on a distroless, non-root base.

FROM rust:1.97-slim-trixie AS build
WORKDIR /src
# Only what the Rust workspace needs; frontend changes do not invalidate this stage.
COPY Cargo.toml Cargo.lock ./
COPY .cargo .cargo
COPY crates crates
COPY apps/api apps/api
RUN --mount=type=cache,id=rv-cargo-registry,target=/usr/local/cargo/registry \
    --mount=type=cache,id=rv-api-target,target=/src/target \
    cargo build --release --locked -p rasterveil-api \
 && install -D -m 0755 target/release/rasterveil-api /out/rasterveil-api \
 && install -d -o 65532 -g 65532 /out/data/storage

FROM gcr.io/distroless/cc-debian13:nonroot
LABEL org.opencontainers.image.title="rasterveil-api" \
      org.opencontainers.image.source="https://github.com/Alexandru2984/RasterVeil" \
      org.opencontainers.image.licenses="UNLICENSED"
COPY --from=build /out/rasterveil-api /usr/local/bin/rasterveil-api
COPY --from=build --chown=65532:65532 /out/data /data
USER 65532:65532
ENV APP_ENV=production BIND_ADDR=0.0.0.0:8080 STORAGE_DIR=/data/storage
EXPOSE 8080
VOLUME ["/data/storage"]
HEALTHCHECK --interval=30s --timeout=5s --start-period=20s --retries=3 \
  CMD ["/usr/local/bin/rasterveil-api", "healthcheck"]
ENTRYPOINT ["/usr/local/bin/rasterveil-api"]
