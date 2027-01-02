import { test } from "node:test";
import assert from "node:assert/strict";
import { rankFiles } from "../src/quick-open.ts";

const files = ["第10回.md", "第2回.md", "演習/第2回 解答.md", "か\u3099いた\u3099ンス.md", "week/notes.md"].map((relPath) => ({
  path: `/w/${relPath}`,
  relPath,
}));
const names = (query: string, recent: string[] = []) => rankFiles(files, query, recent).map((f) => f.relPath);

test("files are matched by every term, names before folders, numbers in order", () => {
  assert.deepEqual(names("第"), ["第2回.md", "第10回.md", "演習/第2回 解答.md"]);
  assert.deepEqual(names("演習 2"), ["演習/第2回 解答.md"]);
  assert.deepEqual(names("がいだ"), ["か\u3099いた\u3099ンス.md"]);
  assert.deepEqual(names("NOTES"), ["week/notes.md"]);
  assert.deepEqual(names("なし"), []);
});

test("recently opened files come first", () => {
  assert.deepEqual(names("", ["/w/week/notes.md", "/w/第10回.md"]).slice(0, 2), ["week/notes.md", "第10回.md"]);
});
