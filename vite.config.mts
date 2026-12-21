import { defineConfig } from "vite";
import tailwind from "@tailwindcss/vite";
export default defineConfig({
  base: "./",
  plugins: [tailwind()],
  // Electron's Chromium supports modulepreload natively; no injected polyfill.
  build: { chunkSizeWarningLimit: 1100, modulePreload: { polyfill: false } },
});
