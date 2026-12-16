import path from "node:path";
import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import type { ProxyOptions } from "vite";
import { defineConfig } from "vitest/config";

// `pnpm dev` serves the interface with hot reload and sends every request for the service to a local Kynes at KYNES_URL.
// The service accepts a changing request only from its own origin, so the proxy presents the browser's requests as coming from
// that origin. This is for development only: the built interface is served by the service itself, from one origin.
const service = process.env.KYNES_URL ?? "http://127.0.0.1:8080";
const toService: ProxyOptions = {
  target: service,
  configure: (proxy) => {
    proxy.on("proxyReq", (request) => {
      if (request.getHeader("origin")) request.setHeader("origin", new URL(service).origin);
    });
  },
};

// The service serves the built files at `/`, with the hashed files under `/assets/`.
export default defineConfig({
  plugins: [react(), tailwindcss()],
  resolve: { alias: { "@": path.resolve(import.meta.dirname, "src") } },
  build: {
    outDir: "dist",
    assetsDir: "assets",
    // The service's content security policy allows no data: scripts or fonts.
    assetsInlineLimit: 0,
  },
  // The browser test in e2e/ runs with Playwright, not Vitest.
  test: { include: ["src/**/*.test.{ts,tsx}"] },
  server: {
    // The same host as the service's, so a session cookie it sets reaches both.
    host: "127.0.0.1",
    proxy: { "/api": toService, "/auth": toService, "/dev": toService, "/healthz": toService },
  },
});
