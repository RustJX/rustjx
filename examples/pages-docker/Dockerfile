# Build from the repository root:
#   docker build -f examples/pages-docker/Dockerfile -t rustjx-pages-docker .
# Optional deployment origin (must match at build and runtime for embedded static HTML):
#   docker build --build-arg RUSTJX_PUBLIC_URL=https://example.com \
#     -f examples/pages-docker/Dockerfile -t rustjx-pages-docker .
FROM rust:1.100-bookworm AS build

ARG RUSTJX_PUBLIC_URL=http://127.0.0.1:3000
ENV RUSTJX_PUBLIC_URL=$RUSTJX_PUBLIC_URL

WORKDIR /src
COPY . .

RUN cargo build --release --locked --manifest-path cli/Cargo.toml \
 && install -m 755 cli/target/release/cargo-rustjx /usr/local/cargo/bin/cargo-rustjx

WORKDIR /src/examples/pages-docker
RUN cargo rustjx build \
 && cargo build --release --locked

FROM debian:bookworm-slim
ARG RUSTJX_PUBLIC_URL=http://127.0.0.1:3000
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/*

COPY --from=build /src/examples/pages-docker/target/release/pages-docker /usr/local/bin/pages-docker

ENV RUSTJX_ADDR=0.0.0.0:3000
ENV RUSTJX_PUBLIC_URL=$RUSTJX_PUBLIC_URL
EXPOSE 3000
CMD ["pages-docker"]
