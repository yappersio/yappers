import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

export default defineConfig({
  // Dependencies are shared through a junction; generated files belong to this checkout.
  cacheDir: ".ui-local/vite-cache",
  plugins: [react()],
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
