import { resolve } from "node:path";
import { defineConfig, mergeConfig } from "vite";
import base from "./vite.config";

// Stránka aplikace pro Android (https://github.com/MindForgeSynaptix/Golem-Android).
// Skládá ji její scripts/build.py, který předá i vlastní verzi a výstupní složku.
const version = process.env.GOLEM_APP_VERSION;

export default mergeConfig(
  base,
  defineConfig({
    base: "./",
    publicDir: false,
    ...(version ? { define: { __APP_VERSION__: JSON.stringify(version) } } : {}),
    build: {
      outDir: resolve(__dirname, "../../target/mobile"),
      emptyOutDir: true,
      rollupOptions: { input: resolve(__dirname, "mobile.html") },
    },
  }),
);
