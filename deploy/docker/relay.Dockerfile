# syntax=docker/dockerfile:1
# iroh-relay server, pinned to the version deploy/selfhost/relay-node.sh uses.
FROM rust:1.91-bookworm AS build
RUN cargo install --locked --version =1.3.0 iroh-relay --features server --root /out

FROM debian:bookworm-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl libcap2-bin \
 && rm -rf /var/lib/apt/lists/*
RUN groupadd --system --gid 10001 yappers \
 && useradd --system --uid 10001 --gid yappers \
      --home-dir /var/lib/iroh-relay --shell /usr/sbin/nologin yappers \
 && install -d -m 0700 -o yappers -g yappers /var/lib/iroh-relay /etc/iroh-relay
COPY --from=build /out/bin/iroh-relay /usr/local/bin/iroh-relay
COPY relay-entrypoint.sh /usr/local/bin/relay-entrypoint.sh
RUN chmod 0755 /usr/local/bin/iroh-relay /usr/local/bin/relay-entrypoint.sh \
 && setcap cap_net_bind_service=+ep /usr/local/bin/iroh-relay

USER 10001:10001
EXPOSE 80/tcp 443/tcp 7842/udp
HEALTHCHECK --interval=30s --timeout=5s --start-period=5m --retries=3 \
  CMD curl -fsS -o /dev/null http://127.0.0.1/generate_204 || exit 1
ENTRYPOINT ["/usr/local/bin/relay-entrypoint.sh"]
