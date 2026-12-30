# syntax=docker/dockerfile:1
ARG NODE_IMAGE=node:22.22.0-bookworm-slim

FROM --platform=$BUILDPLATFORM ${NODE_IMAGE} AS base
WORKDIR /app
ENV NEXT_TELEMETRY_DISABLED=1

FROM base AS deps
ARG NPM_REGISTRY=https://registry.npmjs.org
RUN npm install --global pnpm@10.33.0 --registry=${NPM_REGISTRY}
COPY package.json pnpm-lock.yaml ./
RUN --mount=type=cache,id=tailkitty-website-pnpm,target=/pnpm/store,sharing=locked \
    pnpm install --frozen-lockfile --store-dir=/pnpm/store --registry=${NPM_REGISTRY}

FROM deps AS builder
COPY . .
RUN pnpm build && rm -rf .next/standalone/node_modules

FROM ${NODE_IMAGE} AS runtime-deps
WORKDIR /app
ARG NPM_REGISTRY=https://registry.npmjs.org
RUN npm install --global pnpm@10.33.0 --registry=${NPM_REGISTRY}
COPY package.json pnpm-lock.yaml ./
RUN --mount=type=cache,id=tailkitty-website-pnpm,target=/pnpm/store,sharing=locked \
    pnpm install --prod --frozen-lockfile --store-dir=/pnpm/store --registry=${NPM_REGISTRY}

FROM ${NODE_IMAGE} AS runner
WORKDIR /app
ENV NEXT_TELEMETRY_DISABLED=1 \
    NODE_ENV=production \
    HOSTNAME=0.0.0.0 \
    PORT=3000
COPY --from=builder --chown=node:node /app/.next/standalone ./
COPY --from=runtime-deps --chown=node:node /app/node_modules ./node_modules
COPY --from=builder --chown=node:node /app/.next/static ./.next/static
COPY --from=builder --chown=node:node /app/public ./public
RUN mkdir -p .next/cache && chown -R node:node .next/cache
USER node
EXPOSE 3000
HEALTHCHECK --interval=30s --timeout=5s --start-period=20s --retries=3 \
    CMD node -e "fetch('http://127.0.0.1:' + (process.env.PORT || '3000') + '/', {signal: AbortSignal.timeout(3000)}).then(async r => {await r.body?.cancel(); process.exit(r.status === 200 ? 0 : 1)}).catch(() => process.exit(1))"
CMD ["node", "server.js"]
