FROM node:24-bookworm-slim AS web
WORKDIR /work/frontend
COPY frontend/package.json frontend/package-lock.json ./
RUN npm ci --ignore-scripts --no-audit --no-fund
COPY frontend ./
RUN npm run build

FROM rust:1.93-bookworm AS build
WORKDIR /work
COPY Cargo.toml Cargo.lock ./
COPY frontend/public/manifest.webmanifest frontend/public/manifest.webmanifest

COPY vendor ./vendor

COPY migrations ./migrations
COPY src ./src
RUN --mount=type=cache,id=lotus-topup-registry,target=/usr/local/cargo/registry \
    --mount=type=cache,id=lotus-topup-target,target=/work/target \
    cargo build --release --locked && cp target/release/lotus-topup /work/lotus-topup

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl openssl \
    && rm -rf /var/lib/apt/lists/* \
    && mkdir -p /state /app/assets && chown 10001:10001 /state
COPY --from=build /work/lotus-topup /usr/local/bin/lotus-topup
COPY --from=web /work/frontend/dist /app/assets
COPY --chmod=0755 docker-entrypoint.sh /usr/local/bin/topup-entrypoint
ENV ASSET_DIR=/app/assets
USER 10001:10001
EXPOSE 4173
ENTRYPOINT ["/usr/local/bin/topup-entrypoint"]
