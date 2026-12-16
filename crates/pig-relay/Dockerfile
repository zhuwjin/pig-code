# syntax=docker/dockerfile:1
#
# Lightweight container image for `pig-relay` that downloads the prebuilt
# static Linux binary from GitHub Releases (no Rust toolchain required on VPS).
# For building directly from local source, see `Dockerfile.source`.

FROM debian:bookworm-slim AS downloader
ARG TARGETARCH
ARG PIG_RELAY_REPO=zhuwjin/pig-code
ARG PIG_RELAY_VERSION=latest

RUN apt-get update \
    && apt-get install --yes --no-install-recommends ca-certificates curl tar \
    && rm -rf /var/lib/apt/lists/*

RUN set -eux; \
    case "${TARGETARCH}" in \
      amd64) ASSET="pig-relay-linux-x64-musl.tar.gz" ;; \
      arm64) ASSET="pig-relay-linux-arm64-musl.tar.gz" ;; \
      *) echo "Unsupported TARGETARCH: ${TARGETARCH}" >&2; exit 1 ;; \
    esac; \
    if [ "${PIG_RELAY_VERSION}" = "latest" ]; then \
      BASE_URL="https://github.com/${PIG_RELAY_REPO}/releases/latest/download"; \
    else \
      BASE_URL="https://github.com/${PIG_RELAY_REPO}/releases/download/${PIG_RELAY_VERSION}"; \
    fi; \
    curl -fsSL "${BASE_URL}/${ASSET}" -o "/tmp/${ASSET}"; \
    if curl -fsSL "${BASE_URL}/SHA256SUMS-pig-relay.txt" -o /tmp/SHA256SUMS.txt; then \
      grep "  ${ASSET}$" /tmp/SHA256SUMS.txt | (cd /tmp && sha256sum -c -); \
    fi; \
    tar -xzf "/tmp/${ASSET}" -C /usr/local/bin pig-relay; \
    chmod 0755 /usr/local/bin/pig-relay; \
    /usr/local/bin/pig-relay --version

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install --yes --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --create-home --home-dir /data pigrelay \
    && mkdir -p /data \
    && chown pigrelay:pigrelay /data

COPY --from=downloader /usr/local/bin/pig-relay /usr/local/bin/pig-relay

USER pigrelay
WORKDIR /data
VOLUME ["/data"]
EXPOSE 8787

ENV PIG_RELAY_BIND=0.0.0.0:8787 \
    PIG_RELAY_DATA_DIR=/data

HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD curl -fsS http://127.0.0.1:8787/health || exit 1

ENTRYPOINT ["/usr/local/bin/pig-relay"]
