# Self-contained build from a fresh checkout:
#   docker build -f deploy/Dockerfile -t lian-cloud-web:latest .
# Supply LIAN_SUPABASE_URL and LIAN_SUPABASE_ANON_KEY only at runtime.
FROM node:22-trixie-slim AS web-builder

ARG NSH_VERSION=v0.9.0
ARG LIAN_APP_VERSION=0.1.1
ENV NSH_INSTALL_DIR=/opt/nsh
ENV PATH="/opt/nsh/bin:${PATH}"

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && curl -fsSL https://nsh.dev/install.sh -o /tmp/nsh-install.sh \
    && NSH_VERSION="${NSH_VERSION}" sh /tmp/nsh-install.sh \
    && rm /tmp/nsh-install.sh

WORKDIR /src/app
COPY app/ ./
# Ignore any host-generated bundles; always package the source with the pinned CLI.
RUN rm -rf .nsh && nsh package --target web --out /out --app-version "${LIAN_APP_VERSION}"

FROM nginx:1.27-alpine

ARG LIAN_APP_VERSION=0.1.1
ENV LIAN_WEB_MODE=cloud \
    LIAN_APP_VERSION=${LIAN_APP_VERSION} \
    LIAN_DEFAULT_LOCALE=en

COPY --from=web-builder /out/Lian/ /usr/share/nginx/html/
COPY scripts/install.sh /usr/share/nginx/html/install.sh
COPY scripts/install.ps1 /usr/share/nginx/html/install.ps1
COPY docs/agent-install.md /usr/share/nginx/html/install.md
COPY deploy/nginx.conf /etc/nginx/conf.d/default.conf
COPY deploy/40-lian-config.sh /docker-entrypoint.d/40-lian-config.sh
COPY deploy/render-config.py /docker-entrypoint.d/render-config.py
# Standard-library validation/JSON encoding runs once, not as a background process.
RUN apk add --no-cache python3 && chmod +x /docker-entrypoint.d/40-lian-config.sh

EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=3s --start-period=5s --retries=3 \
  CMD wget -q -O - http://127.0.0.1:8080/healthz >/dev/null || exit 1
