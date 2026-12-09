import { defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";

// Development/preview only: forward API calls to a local rasterveil-api
// (run it with PUBLIC_APP_URL set to the dev or preview origin).
const proxy = {
  "/api": { target: process.env.RV_API_URL ?? "http://127.0.0.1:8080", changeOrigin: false },
};

// Cross-origin isolation, as in production (infra/docker/nginx): shared
// memory, and with it the multithreaded engine, needs it.
const headers = {
  "Cross-Origin-Opener-Policy": "same-origin",
  "Cross-Origin-Embedder-Policy": "require-corp",
};

export default defineConfig({
  plugins: [react(), tailwindcss()],
  worker: { format: "es" },
  build: {
    target: "es2022",
    sourcemap: true,
    assetsInlineLimit: 0,
    chunkSizeWarningLimit: 1200,
    rollupOptions: { input: { main: "index.html", bench: "bench.html" } },
  },
  server: { port: 5173, strictPort: true, proxy, headers },
  preview: { port: 4173, strictPort: true, proxy, headers },
  test: {
    environment: "jsdom",
    include: ["src/**/*.test.ts", "src/**/*.test.tsx"],
    setupFiles: ["src/test/setup.ts"],
  },
});
