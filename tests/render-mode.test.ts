import { test } from "node:test";
import assert from "node:assert/strict";
import { frontmatterMode, yamlScalar } from "../src/render-mode.ts";

test("reads mode from frontmatter", () => {
  assert.equal(frontmatterMode("---\ntitle: x\nmode: slide\n---\n# A"), "slide");
  assert.equal(frontmatterMode("---\r\nmode: \"Slides\"\r\n---\r\n"), "slide");
  assert.equal(frontmatterMode("---\nmode: document\n---"), "document");
});

test("ignores missing, unknown, nested or body declarations", () => {
  assert.equal(frontmatterMode("# no frontmatter\nmode: slide"), null);
  assert.equal(frontmatterMode("---\nmode: poster\n---\n"), null);
  assert.equal(frontmatterMode("---\nextra:\n  mode: slide\n---\n"), null);
  assert.equal(frontmatterMode("---\ntitle: x\n---\nmode: slide\n"), null);
  assert.equal(frontmatterMode("---\nmode: slide\n"), null, "unterminated frontmatter");
});

test("drops quotes and trailing comments", () => {
  assert.equal(frontmatterMode("---\nmode: slide # 投影用\n---\n"), "slide");
  assert.equal(yamlScalar(' "第1回 #1" # 仮題'), "第1回 #1");
  assert.equal(yamlScalar("C# 入門"), "C# 入門");
  assert.equal(yamlScalar("'It''s'"), "It's");
  assert.equal(yamlScalar("#fff # 白"), "#fff");
});
