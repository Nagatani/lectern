import { test } from "node:test";
import assert from "node:assert/strict";
import {
  BACKUP_STORAGE_KEY,
  MAX_BACKUP_CHARS,
  SESSION_STORAGE_KEY,
  SessionStore,
  parseSession,
} from "../src/session-store.ts";
import type { KeyValueStore } from "../src/export-history.ts";

function memoryStore(initial: Record<string, string> = {}): KeyValueStore {
  const data = { ...initial };
  return {
    getItem: (k) => (k in data ? data[k] : null),
    setItem: (k, v) => {
      data[k] = v;
    },
  };
}

test("session round-trips and sanitizes positions", () => {
  const store = memoryStore();
  const s = new SessionStore(store);
  s.saveSession({
    workspacePath: "/w",
    tabs: [{ filePath: "/w/a.md", selectionStart: 5, selectionEnd: 9, scrollTop: 120, slideIndex: 2 }],
    activePath: "/w/a.md",
  });
  assert.deepEqual(new SessionStore(store).loadSession(), {
    workspacePath: "/w",
    tabs: [{ filePath: "/w/a.md", selectionStart: 5, selectionEnd: 9, scrollTop: 120, slideIndex: 2 }],
    activePath: "/w/a.md",
  });

  const parsed = parseSession(
    JSON.stringify({
      workspacePath: "/w",
      tabs: [{ filePath: "/w/b.md", selectionStart: -3, scrollTop: "x" }, { filePath: "" }, null],
      activePath: 4,
    })
  );
  assert.deepEqual(parsed, {
    workspacePath: "/w",
    tabs: [{ filePath: "/w/b.md", selectionStart: 0, selectionEnd: 0, scrollTop: 0, slideIndex: 0 }],
    activePath: null,
  });
  assert.deepEqual(
    parseSession(
      JSON.stringify({
        workspacePath: "/w",
        tabs: [
          { filePath: "/w/c.md", mode: "slide" },
          { filePath: "/w/d.md", mode: "x" },
        ],
      })
    )
      ?.tabs.map((t) => t.mode),
    ["slide", undefined]
  );
  assert.equal(parseSession("{broken"), null);
  assert.equal(parseSession(null), null);
});

test("backups persist until cleared and follow renames", () => {
  const store = memoryStore();
  const s = new SessionStore(store);
  s.setBackup("/w/a.md", "draft A", 1);
  s.setBackup("/w/sub/b.md", "draft B", 2);

  const reloaded = new SessionStore(store);
  assert.deepEqual(
    reloaded.listBackups().map(([p, e]) => [p, e.content]),
    [
      ["/w/a.md", "draft A"],
      ["/w/sub/b.md", "draft B"],
    ]
  );

  reloaded.renameBackup("/w/sub", "/w/moved", true);
  reloaded.clearBackup("/w/a.md");
  assert.deepEqual(
    new SessionStore(store).listBackups().map(([p]) => p),
    ["/w/moved/b.md"]
  );

  reloaded.clearAllBackups();
  assert.deepEqual(new SessionStore(store).listBackups(), []);
});

test("oversized buffers are not backed up and corrupt storage is ignored", () => {
  const s = new SessionStore(memoryStore({ [BACKUP_STORAGE_KEY]: "nope", [SESSION_STORAGE_KEY]: "[]" }));
  assert.deepEqual(s.listBackups(), []);
  assert.equal(s.loadSession(), null);

  s.setBackup("/w/a.md", "small");
  s.setBackup("/w/a.md", "x".repeat(MAX_BACKUP_CHARS + 1));
  assert.deepEqual(s.listBackups(), [], "an older small backup is dropped too");
});
