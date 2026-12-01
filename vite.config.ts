import { readFileSync } from "node:fs";
import { defineConfig } from "vite";

const pkg = JSON.parse(
  readFileSync(new URL("./package.json", import.meta.url), "utf8"),
) as { version: string };

export default defineConfig({
  clearScreen: false,
  define: {
    __APP_VERSION__: JSON.stringify(pkg.version),
  },
  server: {
    port: 5173,
    strictPort: true,
    watch: {
      ignored: [
        "**/src-tauri/target/**",
        "**/target/**",
        "**/node_modules/**",
        "**/dist/**",
      ],
    },
  },
  build: {
    target: "es2022",
    minify: "esbuild",
    sourcemap: false,
  },
  css: {
    transformer: "lightningcss",
    lightningcss: {
      minify: true,
    },
  },
});