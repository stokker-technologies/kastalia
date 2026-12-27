# ***
#
# Kastalia
#
# SPDX-License-Identifier: Apache-2.0
#
# ***

# The documentation site behind Caddy, as a non-root user. `mise run docs:image` lays out the build
# context in target/docs/image and builds it. Nothing runs during the build, so every platform
# builds without emulation.

FROM caddy:2-alpine@sha256:003a97808e781aa9f7e75cc2f43d34d461099031faf5e20faefb9f61126836f0
LABEL org.opencontainers.image.title="kastalia-docs" \
      org.opencontainers.image.description="Kastalia documentation site" \
      org.opencontainers.image.source="https://github.com/stokker-technologies/kastalia" \
      org.opencontainers.image.licenses="Apache-2.0"
# The path the site was built for; the address `/` leads there.
ARG DOCS_BASE=/
ENV DOCS_BASE=${DOCS_BASE}
COPY Caddyfile /etc/caddy/Caddyfile
COPY site /srv
EXPOSE 8080
USER 65532:65532
HEALTHCHECK --interval=30s --timeout=5s --start-period=5s CMD wget -q -O /dev/null "http://127.0.0.1:${PORT:-8080}/healthz"
