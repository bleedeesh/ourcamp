import { readFileSync } from "node:fs";
import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// Tauri expects a fixed dev port and must not have the browser opened for it.
// https://v2.tauri.app/start/frontend/vite/
const host = process.env.TAURI_DEV_HOST;

// The app's version, shown small in its window. package.json says what tauri.conf.json says:
// `pnpm release:version` writes both, and CI checks them before a release (ADR-0083).
const version = (JSON.parse(readFileSync(new URL("package.json", import.meta.url), "utf8")) as { version: string }).version;

export default defineConfig({
  plugins: [react()],
  define: { __APP_VERSION__: JSON.stringify(version) },
  clearScreen: false,
  server: {
    port: 5175,
    strictPort: true,
    host: host ?? false,
    // Omitted (not `undefined`) without a host: `exactOptionalPropertyTypes` is on.
    ...(host ? { hmr: { protocol: "ws", host, port: 5176 } } : {}),
    watch: { ignored: ["**/src-tauri/**"] },
  },
  envPrefix: ["VITE_", "TAURI_ENV_"],
  build: {
    // WebView2 (Windows) and WKWebView (macOS 13+) both handle modern syntax.
    target: "es2022",
    sourcemap: Boolean(process.env.TAURI_ENV_DEBUG),
  },
});
