import path from "node:path";
import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vitest/config";

// The service serves the built files at `/`, with the hashed files under
// `/assets/`. `pnpm dev` proxies the HTTP interface to a local service.
export default defineConfig({
  plugins: [react(), tailwindcss()],
  resolve: { alias: { "@": path.resolve(import.meta.dirname, "src") } },
  build: {
    outDir: "dist",
    assetsDir: "assets",
    // The service's content security policy allows no data: scripts or fonts.
    assetsInlineLimit: 0,
  },
  server: {
    proxy: { "/api": process.env.KYNES_URL ?? "http://127.0.0.1:8080" },
  },
});
