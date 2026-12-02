import { fileURLToPath } from "node:url";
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
    port: 5173,
    strictPort: true,
    host: host ?? false,
    // Omitted (not `undefined`) without a host: `exactOptionalPropertyTypes` is on.
    ...(host ? { hmr: { protocol: "ws", host, port: 5174 } } : {}),
    watch: { ignored: ["**/src-tauri/**"] },
  },
  envPrefix: ["VITE_", "TAURI_ENV_"],
  build: {
    // WebView2 (Windows) and WKWebView (macOS 13+) both handle modern syntax.
    target: "es2022",
    sourcemap: Boolean(process.env.TAURI_ENV_DEBUG),
    // The main window, the chat (ADR-0046), the viewer of a stream (ADR-0053), the start of one (ADR-0054),
    // the settings (ADR-0057) and the overlay (ADR-0101).
    rollupOptions: {
      input: {
        main: fileURLToPath(new URL("index.html", import.meta.url)),
        chat: fileURLToPath(new URL("chat.html", import.meta.url)),
        stream: fileURLToPath(new URL("stream.html", import.meta.url)),
        "stream-start": fileURLToPath(new URL("stream-start.html", import.meta.url)),
        settings: fileURLToPath(new URL("settings.html", import.meta.url)),
        overlay: fileURLToPath(new URL("overlay.html", import.meta.url)),
      },
    },
  },
});
