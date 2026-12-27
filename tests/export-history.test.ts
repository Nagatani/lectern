import { test } from "node:test";
import assert from "node:assert/strict";
import {
  EXPORT_HISTORY_LIMIT,
  EXPORT_HISTORY_STORAGE_KEY,
  ExportHistory,
  type KeyValueStore,
} from "../src/export-history.ts";

function memoryStore(initial: Record<string, string> = {}): KeyValueStore & { data: Record<string, string> } {
  const data = { ...initial };
  return {
    data,
    getItem: (k) => (k in data ? data[k] : null),
    setItem: (k, v) => {
      data[k] = v;
    },
  };
}

test("records and restores the last export per source file", () => {
  const store = memoryStore();
  const h = new ExportHistory(store);
  h.record("/w/a.md", { kind: "pdf", outputPath: "/out/a.pdf", mode: "slide" });
  h.record("/w/a.md", { kind: "html", outputPath: "/out/a.html", mode: "document" });

  const reloaded = new ExportHistory(store);
  assert.deepEqual(reloaded.get("/w/a.md"), { kind: "html", outputPath: "/out/a.html", mode: "document" });
  assert.equal(reloaded.get("/w/b.md"), null);
  assert.equal(reloaded.get(""), null);
});

test("normalizes Windows separators", () => {
  const h = new ExportHistory(memoryStore());
  h.record("C:\\w\\a.md", { kind: "pdf", outputPath: "C:\\o\\a.pdf", mode: "document" });
  assert.equal(h.get("C:/w/a.md")?.kind, "pdf");
});

test("ignores corrupt storage and invalid records", () => {
  const h = new ExportHistory(memoryStore({ [EXPORT_HISTORY_STORAGE_KEY]: "{not json" }));
  assert.equal(h.get("/w/a.md"), null);

  const h2 = new ExportHistory(
    memoryStore({
      [EXPORT_HISTORY_STORAGE_KEY]: JSON.stringify([
        ["/w/a.md", { kind: "exe", outputPath: "/x", mode: "document" }],
        ["/w/b.md", { kind: "pdf", outputPath: "/o/b.pdf", mode: "slide" }],
      ]),
    })
  );
  assert.equal(h2.get("/w/a.md"), null);
  assert.equal(h2.get("/w/b.md")?.mode, "slide");
});

test("drops the oldest entries beyond the limit", () => {
  const h = new ExportHistory(memoryStore());
  for (let i = 0; i <= EXPORT_HISTORY_LIMIT; i++) {
    h.record(`/w/${i}.md`, { kind: "pdf", outputPath: `/o/${i}.pdf`, mode: "document" });
  }
  assert.equal(h.get("/w/0.md"), null);
  assert.notEqual(h.get(`/w/${EXPORT_HISTORY_LIMIT}.md`), null);
});

test("follows file and folder renames", () => {
  const h = new ExportHistory(memoryStore());
  h.record("/w/sub/a.md", { kind: "pdf", outputPath: "/o/a.pdf", mode: "document" });
  h.record("/w/b.md", { kind: "html", outputPath: "/o/b.html", mode: "document" });
  h.rename("/w/sub", "/w/renamed", true);
  h.rename("/w/b.md", "/w/c.md", false);
  assert.equal(h.get("/w/sub/a.md"), null);
  assert.equal(h.get("/w/renamed/a.md")?.outputPath, "/o/a.pdf");
  assert.equal(h.get("/w/c.md")?.outputPath, "/o/b.html");
});

test("remembers the handout settings of each file", () => {
  const data = new Map<string, string>();
  const store = { getItem: (k: string) => data.get(k) ?? null, setItem: (k: string, v: string) => void data.set(k, v) };
  const handout = { perPage: 6, notes: "none", paper: "letter", orientation: "landscape" } as const;
  new ExportHistory(store).record("/a.md", { kind: "handout", outputPath: "/a.pdf", mode: "slide", handout });
  assert.deepEqual(new ExportHistory(store).get("/a.md")?.handout, handout);
});
