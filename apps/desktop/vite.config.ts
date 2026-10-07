import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

export default defineConfig({
  // node_modules is shared with the main worktree; caches belong to this checkout.
  cacheDir: "../../target/mobile-vite-cache",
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
      ignored: ["**/src-tauri/**"],
    },
  },
});
