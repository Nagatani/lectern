import { test } from "node:test";
import assert from "node:assert/strict";
import { formatBatchProgress, formatBatchSummary, collidingFiles } from "../src/batch-export.ts";

test("batch progress and summary texts", () => {
  assert.equal(formatBatchProgress(2, 5, "week1/a.md"), "2 / 5 件完了 — 出力中: week1/a.md");
  assert.equal(formatBatchProgress(5, 5, null), "5 / 5 件完了");
  assert.equal(formatBatchSummary(5, 0, 0), "5 件を出力しました");
  assert.equal(formatBatchSummary(3, 1, 2), "3 件を出力しました / 1 件失敗 / 2 件は中止のため未出力");
});

test("finds files whose exports would overwrite each other", () => {
  const files = ["a.md", "a.markdown", "b.md", "x/a.md", "C.md", "c.markdown"].map((relPath) => ({ path: `/w/${relPath}`, relPath }));
  assert.deepEqual([...collidingFiles(files)], ["/w/a.md", "/w/a.markdown", "/w/C.md", "/w/c.markdown"]);
});
