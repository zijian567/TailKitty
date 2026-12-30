import path from "node:path";
import type { NextConfig } from "next";

const RELEASE_BASE =
  "https://github.com/zijian567/TailKitty/releases/download/v2.0.0";

const nextConfig: NextConfig = {
  output: "standalone",
  outputFileTracingRoot: path.join(__dirname),
  images: {
    unoptimized: true,
  },
  async headers() {
    return [
      {
        source: "/wasm/:path*",
        headers: [
          {
            key: "Content-Type",
            value: "application/wasm",
          },
        ],
      },
    ];
  },
  async rewrites() {
    return {
      // Only reached if a file is NOT present in `public/downloads/*` on disk!
      fallback: [
        {
          source: "/downloads/:file*",
          destination: `${RELEASE_BASE}/:file*`,
        },
      ],
    };
  },
};

export default nextConfig;
