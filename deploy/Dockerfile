# Self-hosted Lian Cloud Platform Web container.
# Build after packaging the NSH Web bundle (`cd app && nsh package --target web`):
#   docker build -f deploy/Dockerfile -t lian-cloud-web:latest .
# Run with runtime env vars (never bake Supabase credentials into the image):
#   docker run -p 8080:8080 \
#     -e LIAN_SUPABASE_URL=https://<project-ref>.supabase.co \
#     -e LIAN_SUPABASE_ANON_KEY=sb_publishable_... \
#     lian-cloud-web:latest

FROM nginx:1.27-alpine

ARG WEB_DIST=app/.nsh/out/Lian
ARG LIAN_APP_VERSION=0.1.0

ENV LIAN_WEB_MODE=cloud \
    LIAN_APP_VERSION=${LIAN_APP_VERSION} \
    LIAN_DEFAULT_LOCALE=en

# Static NSH Web bundle
COPY ${WEB_DIST}/ /usr/share/nginx/html/

# Guided installer scripts & AI Agent install doc
COPY scripts/install.sh /usr/share/nginx/html/install.sh
COPY scripts/install.ps1 /usr/share/nginx/html/install.ps1
COPY docs/agent-install.md /usr/share/nginx/html/install.md

# Nginx config + runtime config generator hook
COPY deploy/nginx.conf /etc/nginx/conf.d/default.conf
COPY deploy/40-lian-config.sh /docker-entrypoint.d/40-lian-config.sh
RUN chmod +x /docker-entrypoint.d/40-lian-config.sh

EXPOSE 8080

HEALTHCHECK --interval=30s --timeout=3s --start-period=5s --retries=3 \
  CMD wget -q -O - http://127.0.0.1:8080/healthz >/dev/null || exit 1
