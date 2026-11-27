import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import { wgslVitePlugin } from "@vgpu/wgsl/loader-vite";

import { bootAppearancePlugin } from "./scripts/boot-appearance.mjs";
import { emojiGraphicsPlugin } from "./scripts/build-emoji-graphics.mjs";
import { LOOK_IDS } from "./src/shared/theme/experiences";

export default defineConfig({
  // Generated caches belong to this checkout, never to a shared node_modules.
  cacheDir: ".ui-local/vite-cache",
  plugins: [react(), wgslVitePlugin(), emojiGraphicsPlugin(), bootAppearancePlugin(LOOK_IDS)],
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
