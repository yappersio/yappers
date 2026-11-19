import { defineConfig } from "vite";

// Builds the window/tab frame-rate probe beside the product bundle. A product
// `build:web` never runs this config, so no probe code reaches a product build.
export default defineConfig({
  cacheDir: ".ui-local/vite-cache",
  build: {
    outDir: "dist/e2e",
    emptyOutDir: false,
    assetsInlineLimit: 0,
    lib: {
      entry: "e2e/screen-fps-probe/probe.mjs",
      formats: ["es"],
      fileName: () => "probe.js",
    },
    rollupOptions: {
      output: { inlineDynamicImports: true },
    },
  },
  worker: { format: "es" },
});
