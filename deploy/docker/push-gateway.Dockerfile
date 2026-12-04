# syntax=docker/dockerfile:1
# hub-push-gateway from the Yappers release, verified against the release's SHA256SUMS, itself checked with its Ed25519 signature; APNs
# and FCM credentials are mounted as secrets. No source is needed. Build with the context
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
RUN fetch-release.sh sums hub-push-gateway /out/hub-push-gateway

FROM ${DEBIAN_IMAGE}
ARG VERSION
LABEL org.opencontainers.image.title="yappers-push-gateway" \
      org.opencontainers.image.version="${VERSION}"
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl \
 && rm -rf /var/lib/apt/lists/*
RUN groupadd --system --gid 10001 yappers \
 && useradd --system --uid 10001 --gid yappers \
      --home-dir /var/lib/hub-push-gateway --shell /usr/sbin/nologin yappers \
 && install -d -m 0700 -o yappers -g yappers /var/lib/hub-push-gateway \
 && install -d -m 0700 -o yappers -g yappers /etc/hub-push-gateway
COPY --from=fetch /out/hub-push-gateway /usr/local/bin/hub-push-gateway
COPY push-gateway-entrypoint.sh /usr/local/bin/push-gateway-entrypoint.sh
RUN chmod 0755 /usr/local/bin/push-gateway-entrypoint.sh

USER 10001:10001
EXPOSE 8450/tcp
HEALTHCHECK --interval=30s --timeout=5s --start-period=30s --retries=3 \
  CMD curl -fsS -o /dev/null http://127.0.0.1:8450/health || exit 1
ENTRYPOINT ["/usr/local/bin/push-gateway-entrypoint.sh"]
