# syntax=docker/dockerfile:1
# The Tsundoku sync relay. Build from the repository root:
#   docker build -f packaging/docker/Dockerfile -t tsundoku-relay .

FROM rust:1-trixie AS build
RUN apt-get update \
    && apt-get install -y --no-install-recommends cmake clang \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked -p tsundoku-relay \
    && cp target/release/tsundoku-relay /usr/local/bin/

FROM debian:trixie-slim
COPY --from=build /usr/local/bin/tsundoku-relay /usr/local/bin/
# The relay's identity and database. Keep this volume: losing it means
# setting sync up again on every device.
RUN mkdir /data && chown 10001:10001 /data
VOLUME /data
ENV TSUNDOKU_RELAY_DATA=/data
USER 10001:10001
# The relay does its own TLS: publish this port directly, with no HTTPS proxy.
EXPOSE 7443
ENTRYPOINT ["tsundoku-relay"]
CMD ["serve"]
