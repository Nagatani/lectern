import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { FileMtimeTracker, isSaveConflictError } from "../src/file-sync.ts";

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

  it("recognizes conflict errors from the backend", () => {
    assert.equal(isSaveConflictError("LECTERN_SAVE_CONFLICT: /ws/a.md changed"), true);
    assert.equal(isSaveConflictError(new Error("disk full")), false);
  });
});
