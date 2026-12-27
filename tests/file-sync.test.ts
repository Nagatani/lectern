import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { decodeText, encodeText, FileMtimeTracker, saveObstacle } from "../src/file-sync.ts";

describe("file-sync: FileMtimeTracker", () => {
  it("records, normalizes separators and forgets", () => {
    const t = new FileMtimeTracker();
    t.record("C:\\ws\\a.md", 100);
    assert.equal(t.get("C:/ws/a.md"), 100);
    t.record("C:/ws/a.md", null);
    assert.equal(t.get("C:/ws/a.md"), null);
  });

  it("detects external changes only when both mtimes are known", () => {
    const t = new FileMtimeTracker();
    assert.equal(t.hasExternalChange("/ws/a.md", 5), false);
    t.record("/ws/a.md", 5);
    assert.equal(t.hasExternalChange("/ws/a.md", 5), false);
    assert.equal(t.hasExternalChange("/ws/a.md", 9), true);
    assert.equal(t.hasExternalChange("/ws/a.md", null), false);
  });

  it("moves entries on file and directory renames", () => {
    const t = new FileMtimeTracker();
    t.record("/ws/old/x.md", 1);
    t.record("/ws/old/sub/y.md", 2);
    t.record("/ws/older.md", 3);
    t.rename("/ws/old", "/ws/new", true);
    assert.equal(t.get("/ws/new/x.md"), 1);
    assert.equal(t.get("/ws/new/sub/y.md"), 2);
    assert.equal(t.get("/ws/old/x.md"), null);
    assert.equal(t.get("/ws/older.md"), 3, "sibling with shared prefix must not move");

    t.rename("/ws/older.md", "/ws/renamed.md", false);
    assert.equal(t.get("/ws/renamed.md"), 3);

    t.forget("/ws/new", true);
    assert.equal(t.get("/ws/new/x.md"), null);
    assert.equal(t.get("/ws/renamed.md"), 3);
  });

  it("recognizes why the backend refused to save", () => {
    assert.equal(saveObstacle("LECTERN_SAVE_CONFLICT: /ws/a.md changed"), "conflict");
    assert.equal(saveObstacle("LECTERN_SAVE_MISSING: /ws/a.md"), "missing");
    assert.equal(saveObstacle("LECTERN_SAVE_READONLY: /ws/a.md"), "readonly");
    assert.equal(saveObstacle(new Error("disk full")), null);
  });

  it("restores the BOM and line endings a file was opened with", () => {
    for (const [raw, bom] of [["a\r\nb\r\n", true], ["a\nb\n", false], ["", false]] as const) {
      const { content, format } = decodeText(raw, bom);
      assert.equal(content.includes("\r"), false);
      assert.equal(encodeText(content, format), (bom ? "\uFEFF" : "") + raw);
    }
    assert.equal(decodeText("a\r\nb\nc\n", false).format.crlf, false);
    assert.equal(encodeText("a\nb", undefined), "a\nb");
  });

  it("keeps the text format through renames", () => {
    const t = new FileMtimeTracker();
    t.setFormat("/ws/d/a.md", { crlf: true, bom: false });
    t.rename("/ws/d", "/ws/e", true);
    assert.equal(t.getFormat("/ws/e/a.md")?.crlf, true);
    t.forget("/ws/e", true);
    assert.equal(t.getFormat("/ws/e/a.md"), undefined);
  });
});
