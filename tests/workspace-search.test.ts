import { test } from "node:test";
import assert from "node:assert/strict";
import { offsetForLineColumn } from "../src/workspace-search.ts";

test("line and UTF-16 column map to a textarea offset", () => {
  const text = "first\n# 😀 マージ\nlast";
  const at = offsetForLineColumn(text, 2, 5);
  assert.equal(text.slice(at, at + 3), "マージ");
  assert.equal(offsetForLineColumn(text, 1, 0), 0);
  assert.equal(offsetForLineColumn(text, 3, 2), text.indexOf("last") + 2);
});

test("out-of-range positions are clamped", () => {
  const text = "ab\ncd";
  assert.equal(offsetForLineColumn(text, 1, 99), 2, "column past the end of line 1");
  assert.equal(offsetForLineColumn(text, 9, 1), 4, "line past the end stays on the last line");
  assert.equal(offsetForLineColumn(text, 0, -3), 0);
});
