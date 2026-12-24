import { fileURLToPath } from "node:url";
import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vitest/config";
import { languages } from "./i18n/plugin.ts";

// Two windows, two pages: the main app and the status island (ADR-009).
export default defineConfig({
  // Tests read the source as it is written, in English.
  plugins: [...(process.env.VITEST ? [] : [languages()]), react(), tailwindcss()],
  clearScreen: false,
  server: { port: 1420, strictPort: true },
  resolve: { alias: { "@": fileURLToPath(new URL("src", import.meta.url)) } },
  build: {
    target: "es2022",
    rollupOptions: {
      input: {
        main: fileURLToPath(new URL("index.html", import.meta.url)),
        island: fileURLToPath(new URL("island.html", import.meta.url)),
      },
    },
  },
  test: { environment: "node" },
});
