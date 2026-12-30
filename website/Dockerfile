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
# Pre-populate `public/downloads/*` from verified GitHub Release v2.0.0 on the Build Server
# so domestic users on `tailkitty.xmqinghe.com` get high-speed same-origin direct downloads
# while keeping Git history 100% free of binary installers!
RUN node - <<'JS'
const fs = require("node:fs");
const path = require("node:path");
const crypto = require("node:crypto");

const BASE = "https://github.com/zijian567/TailKitty/releases/download/v2.0.0";
const ASSETS = [
  ["TailKitty-macos-universal.dmg", "ea6a77abf2392e4379a4aba1febb4a86839e4484867008bd4fe64b0a9e1db677"],
  ["TailKitty-macos-universal.zip", "da4a5e94e03ffdc36b77c0fcd9cb9197e136d78c03d6963278e5d5a230e66c4a"],
  ["TailKitty-macos-universal.sha256", null],
  ["TailKitty-windows-x64.zip", "ce39c5e453d3665325d34c68430d0cb9b45b3ac26e85769b57e38dcb338120c1"],
  ["TailKitty.exe", "9901629706ee98636e6b656a4e0e6ec2d0d4affe1becf95bf197eba7eab3576a"],
  ["TailKitty-windows-x64.sha256", null],
];

(async () => {
  const outDir = path.join(process.cwd(), "public", "downloads");
  fs.mkdirSync(outDir, { recursive: true });
  for (const [name, expectedSha] of ASSETS) {
    const target = path.join(outDir, name);
    if (fs.existsSync(target) && fs.statSync(target).size > 0) continue;
    try {
      const res = await fetch(`${BASE}/${name}`, {
        redirect: "follow",
        signal: AbortSignal.timeout(90000),
      });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const buf = Buffer.from(await res.arrayBuffer());
      if (expectedSha) {
        const actual = crypto.createHash("sha256").update(buf).digest("hex");
        if (actual !== expectedSha) {
          throw new Error(`SHA-256 mismatch for ${name}: ${actual} !== ${expectedSha}`);
        }
      }
      fs.writeFileSync(target, buf);
      console.log(`Bundled verified release asset: ${name} (${buf.length} bytes)`);
    } catch (err) {
      console.warn(`Skipped build-time prefetch for ${name} (will use Next.js fallback):`, err.message);
    }
  }
})();
JS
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
