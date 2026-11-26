import { defineConfig } from "vite";

export default defineConfig({
  clearScreen: false,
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