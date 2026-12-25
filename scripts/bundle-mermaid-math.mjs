/**
 * CLI 出力の HTML に埋め込む Mermaid の数式プラグインを、単体の <script> で動く 1 ファイルにまとめる。
 * npm パッケージは ES モジュールしか含まないため、src-tauri/build.rs から
 * `node scripts/bundle-mermaid-math.mjs <出力先フォルダ>` として呼ばれる。
 */
import { fileURLToPath } from "node:url";
import { build } from "vite";

const outDir = process.argv[2];
if (!outDir) {
  console.error("使い方: node scripts/bundle-mermaid-math.mjs <出力先フォルダ>");
  process.exit(1);
}

await build({
  configFile: false,
  root: fileURLToPath(new URL("..", import.meta.url)),
  publicDir: false,
  logLevel: "error",
  build: {
    outDir,
    emptyOutDir: false,
    lib: {
      entry: fileURLToPath(import.meta.resolve("@mermaid-js/plugin-math")),
      formats: ["iife"],
      name: "lecternMermaidMath",
      fileName: () => "mermaid-math.js",
    },
  },
});
