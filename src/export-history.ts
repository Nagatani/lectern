/**
 * Remembers, per source Markdown file, the last export (format, destination, mode),
 * so "前回と同じ設定で再出力" can re-run it without a save dialog and the save dialog can
 * default to the previous destination.
 */

import { parseHandoutOptions, type HandoutOptions } from "./handout-layout.ts";

export type ExportKind = "html" | "pdf" | "slideshow" | "handout";
export type ExportMode = "document" | "slide";

export interface ExportRecord {
  kind: ExportKind;
  outputPath: string;
  mode: ExportMode;
  /** 配布資料 PDF の設定（枚数・用紙など） */
  handout?: HandoutOptions;
}

export const EXPORT_HISTORY_STORAGE_KEY = "lectern-export-history";
/** Oldest entries are dropped beyond this many source files. */
export const EXPORT_HISTORY_LIMIT = 200;

export interface KeyValueStore {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

function normalizePath(p: string): string {
  return p.replace(/\\/g, "/");
}

function isExportRecord(v: unknown): v is ExportRecord {
  if (!v || typeof v !== "object") return false;
  const r = v as Record<string, unknown>;
  return (
    (r.kind === "html" || r.kind === "pdf" || r.kind === "slideshow" || r.kind === "handout") &&
    typeof r.outputPath === "string" &&
    r.outputPath !== "" &&
    (r.mode === "document" || r.mode === "slide")
  );
}

export class ExportHistory {
  /** Insertion order = recency (most recent last). */
  private entries = new Map<string, ExportRecord>();

  private readonly store: KeyValueStore | null;

  constructor(store: KeyValueStore | null) {
    this.store = store;
    this.load();
  }

  private load(): void {
    if (!this.store) return;
    try {
      const raw = JSON.parse(this.store.getItem(EXPORT_HISTORY_STORAGE_KEY) ?? "[]");
      if (!Array.isArray(raw)) return;
      for (const item of raw) {
        if (Array.isArray(item) && typeof item[0] === "string" && isExportRecord(item[1])) {
          const { handout, ...rec } = item[1];
          this.entries.set(
            item[0],
            handout ? { ...rec, handout: parseHandoutOptions(JSON.stringify(handout)) } : rec
          );
        }
      }
    } catch {
      // corrupt storage: start empty
    }
  }

  private persist(): void {
    if (!this.store) return;
    try {
      this.store.setItem(EXPORT_HISTORY_STORAGE_KEY, JSON.stringify([...this.entries]));
    } catch {
      // storage full / unavailable: history is a convenience only
    }
  }

  get(sourcePath: string): ExportRecord | null {
    if (!sourcePath) return null;
    return this.entries.get(normalizePath(sourcePath)) ?? null;
  }

  record(sourcePath: string, rec: ExportRecord): void {
    if (!sourcePath || !isExportRecord(rec)) return;
    const key = normalizePath(sourcePath);
    this.entries.delete(key);
    this.entries.set(key, {
      kind: rec.kind,
      outputPath: rec.outputPath,
      mode: rec.mode,
      ...(rec.handout ? { handout: { ...rec.handout } } : {}),
    });
    while (this.entries.size > EXPORT_HISTORY_LIMIT) {
      const oldest = this.entries.keys().next().value;
      if (oldest === undefined) break;
      this.entries.delete(oldest);
    }
    this.persist();
  }

  /** Moves the history when a source file (or a folder containing it) is renamed. */
  rename(oldPath: string, newPath: string, isDir: boolean): void {
    const oldKey = normalizePath(oldPath).replace(/\/+$/, "");
    const newKey = normalizePath(newPath).replace(/\/+$/, "");
    let changed = false;
    for (const [k, v] of [...this.entries]) {
      if (k === oldKey || (isDir && k.startsWith(oldKey + "/"))) {
        this.entries.delete(k);
        this.entries.set(newKey + k.slice(oldKey.length), v);
        changed = true;
      }
    }
    if (changed) this.persist();
  }
}

export function exportKindLabel(kind: ExportKind): string {
  switch (kind) {
    case "html":
      return "HTML";
    case "pdf":
      return "PDF";
    case "slideshow":
      return "スライドショー HTML";
    case "handout":
      return "配布資料 PDF";
  }
}
