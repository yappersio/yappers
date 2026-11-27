# syntax=docker/dockerfile:1
# yappers-server from this workspace, built with the repository's pinned toolchain.
FROM rust:1.91-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p yappers-server

FROM debian:bookworm-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/*
RUN groupadd --system --gid 10001 yappers \
 && useradd --system --uid 10001 --gid yappers \
      --home-dir /var/lib/yappers-server --shell /usr/sbin/nologin yappers \
 && install -d -m 0700 -o yappers -g yappers /var/lib/yappers-server
COPY --from=build /src/target/release/yappers-server /usr/local/bin/yappers-server
RUN chmod 0755 /usr/local/bin/yappers-server

ENV YAPPERS_SERVER_DATA=/var/lib/yappers-server \
    YAPPERS_SERVER_KEY_FILE=/run/secrets/yappers-server-key
VOLUME ["/var/lib/yappers-server"]
USER 10001:10001
ENTRYPOINT ["yappers-server", "run"]
