import { defineConfig, mergeConfig } from "vitest/config";
import viteConfig from "./vite.config";

export default mergeConfig(viteConfig, defineConfig({
  cacheDir: ".ui-local/vitest-cache",
  test: {
    include: ["src/**/*.{test,spec}.{ts,tsx}", "src/mobile/mobilePresentationBoundary.test.mjs"],
    setupFiles: ["src/test/loadCatalogs.ts"],
  },
}));
