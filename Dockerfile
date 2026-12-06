# syntax=docker/dockerfile:1

ARG NODE_VERSION=24.22.2
ARG RUST_VERSION=1.99.1
ARG CARGO_CHEF_VERSION=0.1.78
ARG PNPM_VERSION=12.9.0

FROM node:${NODE_VERSION}-slim AS frontend
ARG PNPM_VERSION
ENV PNPM_HOME=/pnpm PATH=/pnpm:$PATH
RUN corepack enable && corepack prepare pnpm@${PNPM_VERSION} --activate
WORKDIR /src

COPY package.json pnpm-lock.yaml pnpm-workspace.yaml ./
COPY frontend/package.json frontend/
COPY migration/package.json migration/
COPY openapi/package.json openapi/
COPY proto/gen/typescript/package.json proto/gen/typescript/
RUN --mount=type=cache,id=pnpm,target=/pnpm/store \
    pnpm install --frozen-lockfile --filter frontend...

COPY proto/gen/typescript proto/gen/typescript
COPY frontend frontend
RUN pnpm --filter proto build && pnpm --filter frontend build

FROM rust:${RUST_VERSION}-slim-bookworm AS chef
ARG RUST_VERSION
ARG CARGO_CHEF_VERSION
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    cargo install cargo-chef --locked --version ${CARGO_CHEF_VERSION}
WORKDIR /src

FROM chef AS planner
COPY . .
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS core
COPY --from=planner /src/recipe.json recipe.json
ENV SQLX_OFFLINE=true
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo chef cook --release --locked -p web-app-template-core --recipe-path recipe.json

COPY . .
# The committed placeholder dist must not shadow the real build for rust-embed.
RUN rm -rf core/src/app/dist
COPY --from=frontend /src/frontend/dist core/src/app/dist

RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked -p web-app-template-core \
    && mkdir -p /out && cp target/release/main /out/main

FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=core /out/main /app/main

ENV LISTEN_ADDR=0.0.0.0:8080 \
    APP_ENV=production
EXPOSE 8080

HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD ["/app/main", "healthcheck"]

ENTRYPOINT ["/app/main"]
CMD ["serve"]
