# syntax=docker/dockerfile:1
# iroh-relay from the Yappers release (the version its workflow pins, as deploy/selfhost uses),
# verified against the release's SHA256SUMS, itself checked with its Ed25519 signature. No source is needed. Build with the context
# deploy/docker and --build-arg VERSION=<release tag>.
# The base is pinned by digest (debian:stable-slim's multi-arch index, looked up 2026-12-03);
# move it with --build-arg DEBIAN_IMAGE=debian:stable-slim@sha256:<digest> after a review.
ARG DEBIAN_IMAGE=debian:stable-slim@sha256:a64d9dbf633e2a2503afac76be521dc25d9b5765150b30d31a3914d4ae969cab

FROM ${DEBIAN_IMAGE} AS fetch
ARG TARGETARCH
ARG VERSION
ARG RELEASES_REPO
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl openssl \
 && rm -rf /var/lib/apt/lists/*
COPY fetch-release.sh /usr/local/bin/fetch-release.sh
RUN fetch-release.sh sums iroh-relay /out/iroh-relay

FROM ${DEBIAN_IMAGE}
ARG VERSION
LABEL org.opencontainers.image.title="yappers-relay" \
      org.opencontainers.image.version="${VERSION}"
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl libcap2-bin \
 && rm -rf /var/lib/apt/lists/*
RUN groupadd --system --gid 10001 yappers \
 && useradd --system --uid 10001 --gid yappers \
      --home-dir /var/lib/iroh-relay --shell /usr/sbin/nologin yappers \
 && install -d -m 0700 -o yappers -g yappers /var/lib/iroh-relay /etc/iroh-relay
COPY --from=fetch /out/iroh-relay /usr/local/bin/iroh-relay
COPY relay-entrypoint.sh /usr/local/bin/relay-entrypoint.sh
RUN chmod 0755 /usr/local/bin/relay-entrypoint.sh \
 && setcap cap_net_bind_service=+ep /usr/local/bin/iroh-relay

USER 10001:10001
EXPOSE 80/tcp 443/tcp 7842/udp
HEALTHCHECK --interval=30s --timeout=5s --start-period=5m --retries=3 \
  CMD curl -fsS -o /dev/null http://127.0.0.1/generate_204 || exit 1
ENTRYPOINT ["/usr/local/bin/relay-entrypoint.sh"]
