import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

import { bootAppearancePlugin } from "./scripts/boot-appearance.mjs";
import { emojiGraphicsPlugin } from "./scripts/build-emoji-graphics.mjs";
import { LOOK_IDS } from "./src/shared/theme/experiences";

// The config runs in Node, but the app's tsconfig has no Node types; read the
// one build switch through a narrow cast instead of adding a types package.
const webxdcSpikeBuild =
  (globalThis as { process?: { env?: Record<string, string | undefined> } })
    .process?.env?.VITE_HUB_WEBXDC_SPIKE === "1";

export default defineConfig({
  // Generated caches belong to this checkout, never to a shared node_modules.
  cacheDir: ".ui-local/vite-cache",
  plugins: [react(), emojiGraphicsPlugin(), bootAppearancePlugin(LOOK_IDS)],
  clearScreen: false,
  build: {
    assetsInlineLimit: 0,
    // The sandbox spike is a second, test-only page. A normal build leaves the
    // default single-page input, so the spike never ships.
    rollupOptions: webxdcSpikeBuild
      ? {
          input: {
            main: "index.html",
            "webxdc-spike": "webxdc-spike.html",
          },
        }
      : undefined,
  },
  optimizeDeps: {
    include: ["@floating-ui/react"],
  },
  worker: {
    format: "es",
  },
  server: {
    strictPort: true,
    watch: {
      ignored: ["**/src-tauri/**", "**/.ui-local/**", "**/e2e/preview/out/**",
        "**/e2e/perf/out/**"],
    },
  },
});
