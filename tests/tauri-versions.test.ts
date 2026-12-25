import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

/**
 * `tauri build` は npm 側と Rust 側の major.minor がずれているとエラーで止まる。
 * CI では `tauri build` を実行しないため、ここで lockfile 同士を比べて検出する。
 */
const root = new URL("../", import.meta.url);
const npmPackages: Record<string, { version?: string }> = JSON.parse(
  readFileSync(new URL("package-lock.json", root), "utf8")
).packages;
const cargoLock = readFileSync(new URL("src-tauri/Cargo.lock", root), "utf8");

function npmVersion(name: string): string {
  const version = npmPackages[`node_modules/${name}`]?.version;
  assert.ok(version, `${name} が package-lock.json にありません`);
  return version;
}

function crateVersion(name: string): string {
  const match = new RegExp(`^name = "${name}"\\r?\\nversion = "([^"]+)"`, "m").exec(cargoLock);
  assert.ok(match, `${name} が Cargo.lock にありません`);
  return match[1];
}

const majorMinor = (version: string) => version.split(".").slice(0, 2).join(".");

const pairs = [["@tauri-apps/api", "tauri"]];
for (const key of Object.keys(npmPackages)) {
  const plugin = /^node_modules\/@tauri-apps\/(plugin-.+)$/.exec(key);
  if (plugin) pairs.push([`@tauri-apps/${plugin[1]}`, `tauri-${plugin[1]}`]);
}

describe("Tauri npm / Rust versions", () => {
  for (const [npmName, crateName] of pairs) {
    it(`${npmName} and ${crateName} share major.minor`, () => {
      const npm = npmVersion(npmName);
      const crate = crateVersion(crateName);
      assert.equal(majorMinor(npm), majorMinor(crate), `${npmName} ${npm} / ${crateName} ${crate}`);
    });
  }
});
