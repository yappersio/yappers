import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

import { bootAppearancePlugin } from "./scripts/boot-appearance.mjs";
import { emojiGraphicsPlugin } from "./scripts/build-emoji-graphics.mjs";
import { LOOK_IDS } from "./src/shared/theme/experiences";

export default defineConfig({
  // Generated caches belong to this checkout, never to a shared node_modules.
  cacheDir: ".ui-local/vite-cache",
  plugins: [react(), emojiGraphicsPlugin(), bootAppearancePlugin(LOOK_IDS)],
  // The GIPHY key is read only at build time from the process environment and
  // inlined here; a build without it has no key and the GIF tab stays off.
  define: {
    __GIPHY_KEY__: JSON.stringify(
      (globalThis as { process?: { env?: Record<string, string | undefined> } }).process?.env
        ?.GIPHY_KEY1 ?? "",
    ),
  },
  clearScreen: false,
  build: {
    assetsInlineLimit: 0,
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
