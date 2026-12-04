# syntax=docker/dockerfile:1
# hub-mailbox from the Yappers release, verified against the release's SHA256SUMS, itself checked with its Ed25519 signature. No source
# is needed. Build with the context deploy/docker and --build-arg VERSION=<release tag>.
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
RUN fetch-release.sh sums hub-mailbox /out/hub-mailbox

FROM ${DEBIAN_IMAGE}
ARG VERSION
LABEL org.opencontainers.image.title="yappers-mailbox" \
      org.opencontainers.image.version="${VERSION}"
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/*
RUN groupadd --system --gid 10001 yappers \
 && useradd --system --uid 10001 --gid yappers \
      --home-dir /var/lib/hub-mailbox --shell /usr/sbin/nologin yappers \
 && install -d -m 0700 -o yappers -g yappers /var/lib/hub-mailbox
COPY --from=fetch /out/hub-mailbox /usr/local/bin/hub-mailbox
COPY mailbox-entrypoint.sh /usr/local/bin/mailbox-entrypoint.sh
RUN chmod 0755 /usr/local/bin/mailbox-entrypoint.sh

USER 10001:10001
EXPOSE 7843/udp
ENTRYPOINT ["/usr/local/bin/mailbox-entrypoint.sh"]
