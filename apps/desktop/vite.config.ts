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
  resolve: {
    alias: [
      { find: "@", replacement: fileURLToPath(new URL("src", import.meta.url)) },
      // What it offers browsers wants an editor that is a global.
      {
        find: /^monaco-vim$/,
        replacement: fileURLToPath(new URL("node_modules/monaco-vim/dist/index.mjs", import.meta.url)),
      },
      // The Vim keys ask for parts of the editor by their older names.
      { find: /^monaco-editor\/esm\/vs\/(.*)$/, replacement: "monaco-editor/$1" },
    ],
  },
  // Found at the first press otherwise, and the page begins anew.
  optimizeDeps: {
    exclude: ["monaco-vim"],
    include: ["monaco-editor/editor/editor.api", "monaco-editor/editor/common/commands/shiftCommand"],
  },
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
