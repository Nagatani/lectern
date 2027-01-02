import { test } from "node:test";
import assert from "node:assert/strict";
import {
  BACKUP_STORAGE_KEY,
  SESSION_STORAGE_KEY,
  SessionStore,
  parseSession,
} from "../src/session-store.ts";
import type { BackupBackend } from "../src/session-store.ts";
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

function memoryBackend(): BackupBackend {
  const files = new Map<string, string>();
  return {
    list: async () => [...files.values()],
    write: async (k, json) => files.set(k, json),
    remove: async (k) => files.delete(k),
  };
}

async function open(backend: BackupBackend, store: KeyValueStore = memoryStore()): Promise<SessionStore> {
  const s = new SessionStore(store, backend);
  await s.loadBackups();
  return s;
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

test("backups persist until cleared and follow renames", async () => {
  const files = memoryBackend();
  const s = await open(files);
  s.setBackup("/w/a.md", "draft A", 1000, 1);
  s.setBackup("/w/sub/b.md", "x".repeat(2_000_000), null, 2);
  s.setBackup("untitled:1", "memo", null, 3);
  await s.flush();

  const reloaded = await open(files);
  assert.deepEqual(
    reloaded.listBackups().map(([p, e]) => [p, e.content.length, e.baseMtime]),
    [
      ["/w/a.md", 7, 1000],
      ["/w/sub/b.md", 2_000_000, undefined],
      ["untitled:1", 4, undefined],
    ]
  );

  reloaded.renameBackup("/w/sub", "/w/moved", true);
  reloaded.clearBackup("/w/a.md");
  await reloaded.flush();
  assert.deepEqual(
    (await open(files)).listBackups().map(([p]) => p),
    ["/w/moved/b.md", "untitled:1"]
  );
});

test("backups from older versions move out of localStorage; corrupt data is ignored", async () => {
  const files = memoryBackend();
  const store = memoryStore({
    [BACKUP_STORAGE_KEY]: JSON.stringify({ "/w/a.md": { content: "old", savedAt: 1 } }),
  });
  await open(files, store);
  assert.equal(store.getItem(BACKUP_STORAGE_KEY), "{}");
  assert.deepEqual((await open(files)).listBackups().map(([p]) => p), ["/w/a.md"]);

  const s = await open(memoryBackend(), memoryStore({ [BACKUP_STORAGE_KEY]: "nope", [SESSION_STORAGE_KEY]: "[]" }));
  assert.deepEqual(s.listBackups(), []);
  assert.equal(s.loadSession(), null);
});

test("a failed backup is reported and does not block later ones", async () => {
  const errors: unknown[] = [];
  const written: string[] = [];
  const s = new SessionStore(
    null,
    {
      list: async () => [],
      write: async (k) => {
        if (k === "/w/a.md") throw new Error("disk full");
        written.push(k);
      },
      remove: async () => {},
    },
    (e) => errors.push(e)
  );
  s.setBackup("/w/a.md", "a");
  s.setBackup("/w/b.md", "b");
  await s.flush();
  assert.equal(errors.length, 1);
  assert.deepEqual(written, ["/w/b.md"]);
});

test("the original location of an untitled document and the reason for a theme choice survive a restart", async () => {
  const files = memoryBackend();
  const store = memoryStore();
  const s = await open(files, store);
  s.setBackup("untitled:1", "text", null, 1, "/w/a.md");
  s.saveSession({
    workspacePath: "/w",
    tabs: [
      { filePath: "/w/b.md", selectionStart: 0, selectionEnd: 0, scrollTop: 0, slideIndex: 0, theme: "midnight", themeFor: "handout" },
    ],
    activePath: null,
  });
  await s.flush();
  const next = await open(files, store);
  assert.equal(next.listBackups()[0][1].originalPath, "/w/a.md");
  assert.equal(next.loadSession()?.tabs[0].themeFor, "handout");
});

test("each folder keeps its own tabs, and the oldest folders are forgotten", () => {
  const store = memoryStore();
  const s = new SessionStore(store);
  const session = (dir: string, file: string) => ({
    workspacePath: dir,
    tabs: [{ filePath: `${dir}/${file}`, selectionStart: 5, selectionEnd: 5, scrollTop: 0, slideIndex: 0 }],
    activePath: `${dir}/${file}`,
  });
  s.saveSession(session("/a", "old.md"));
  s.saveSession(session("/b", "b.md"));
  s.saveSession(session("/a", "new.md"));
  const next = new SessionStore(store);
  assert.equal(next.loadWorkspaceSession("/a/")?.activePath, "/a/new.md");
  assert.equal(next.loadWorkspaceSession("/b")?.tabs[0].selectionStart, 5);
  assert.equal(next.loadWorkspaceSession("/c"), null);
  for (let i = 0; i < 9; i++) s.saveSession(session(`/x${i}`, "x.md"));
  assert.equal(s.loadWorkspaceSession("/b"), null);
  assert.notEqual(s.loadWorkspaceSession("/a"), null);
});
