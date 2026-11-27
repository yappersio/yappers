# syntax=docker/dockerfile:1
# hub-push-gateway from this workspace; APNs and FCM credentials are mounted as secrets.
FROM rust:1.91-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p hub-push-gateway

FROM debian:bookworm-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl \
 && rm -rf /var/lib/apt/lists/*
RUN groupadd --system --gid 10001 yappers \
 && useradd --system --uid 10001 --gid yappers \
      --home-dir /var/lib/hub-push-gateway --shell /usr/sbin/nologin yappers \
 && install -d -m 0700 -o yappers -g yappers /var/lib/hub-push-gateway \
 && install -d -m 0700 -o yappers -g yappers /etc/hub-push-gateway
COPY --from=build /src/target/release/hub-push-gateway /usr/local/bin/hub-push-gateway
COPY deploy/docker/push-gateway-entrypoint.sh /usr/local/bin/push-gateway-entrypoint.sh
RUN chmod 0755 /usr/local/bin/hub-push-gateway /usr/local/bin/push-gateway-entrypoint.sh

USER 10001:10001
EXPOSE 8450/tcp
HEALTHCHECK --interval=30s --timeout=5s --start-period=30s --retries=3 \
  CMD curl -fsS -o /dev/null http://127.0.0.1:8450/health || exit 1
ENTRYPOINT ["/usr/local/bin/push-gateway-entrypoint.sh"]
