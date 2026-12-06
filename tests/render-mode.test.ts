import { test } from "node:test";
import assert from "node:assert/strict";
import { frontmatterMode } from "../src/render-mode.ts";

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
