# Piggybank web image (ADR 0003, P7). Two targets from one build of both portals:
#   --target portals : nginx serving the built customer and staff SPAs (each Deployment mounts its own nginx.conf)
#   --target ssr     : the Node SSR renderer (SSR_MODE=build) with the built client and server bundles; it runs as a
#                      pod-local container beside its BFF and listens on loopback only.
#   podman build -f infra/kubernetes/images/web.Containerfile --target portals -t localhost/piggybank-portals:local .
#   podman build -f infra/kubernetes/images/web.Containerfile --target ssr -t localhost/piggybank-ssr:local .
FROM docker.io/library/node:24.15.0-bookworm-slim@sha256:152aceace5c03e2597988763165ee33e3fd3633636db0fc983cd2e126b02cfde AS build
WORKDIR /build
COPY package.json package-lock.json ./
COPY apps/customer-web ./apps/customer-web
COPY apps/staff-web ./apps/staff-web
COPY apps/ssr-renderer ./apps/ssr-renderer
COPY packages ./packages
RUN npm ci --ignore-scripts --no-audit --no-fund \
    && npm run build --workspace @piggybank/customer-web \
    && npm run build --workspace @piggybank/staff-web

FROM docker.io/library/nginx:1.28-alpine@sha256:0dcc88822d45581e65ae329f8be769762bf628d3b2bb7d2a077d4aa5c98b30e3 AS portals
RUN rm -f /etc/nginx/conf.d/default.conf
COPY --from=build /build/apps/customer-web/dist /usr/share/nginx/customer
COPY --from=build /build/apps/staff-web/dist /usr/share/nginx/workforce
USER 101:101

FROM docker.io/library/node:24.15.0-bookworm-slim@sha256:152aceace5c03e2597988763165ee33e3fd3633636db0fc983cd2e126b02cfde AS ssr
WORKDIR /srv
COPY --from=build /build/node_modules ./node_modules
COPY --from=build /build/packages ./packages
COPY --from=build /build/apps/ssr-renderer ./apps/ssr-renderer
COPY --from=build /build/apps/customer-web/dist ./apps/customer-web/dist
COPY --from=build /build/apps/customer-web/dist-ssr ./apps/customer-web/dist-ssr
COPY --from=build /build/apps/staff-web/dist ./apps/staff-web/dist
COPY --from=build /build/apps/staff-web/dist-ssr ./apps/staff-web/dist-ssr
ENV SSR_MODE=build NODE_ENV=production
USER 1000:1000
CMD ["node", "apps/ssr-renderer/server.mjs"]
