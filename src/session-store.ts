/**
 * Persists the editing session across restarts:
 * - which files were open as tabs (with cursor / scroll / slide position) and which was active
 * - backups of unsaved edits, so they can be recovered after a crash or force quit
 *
 * Backups are written while a tab is dirty and removed when it is saved or explicitly
 * discarded, so after a normal quit nothing is left to recover.
 */

import type { KeyValueStore } from "./export-history";
import type { RenderMode } from "./render-mode";

export const SESSION_STORAGE_KEY = "lectern-session";
export const BACKUP_STORAGE_KEY = "lectern-unsaved-backups";
/** Larger buffers are not backed up (localStorage is limited to a few MB). */
export const MAX_BACKUP_CHARS = 1_000_000;

export interface SessionTab {
  filePath: string;
  selectionStart: number;
  selectionEnd: number;
  scrollTop: number;
  slideIndex: number;
  /** 手動で選んだ表示モード（未選択なら省略） */
  mode?: RenderMode;
}

export interface SessionState {
  workspacePath: string;
  tabs: SessionTab[];
  activePath: string | null;
}

export interface BackupEntry {
  content: string;
  /** When the backup was written (ms since epoch). */
  savedAt: number;
}

function normalizePath(p: string): string {
  return p.replace(/\\/g, "/").replace(/\/+$/, "");
}

function toNonNegativeInt(v: unknown): number {
  const n = Number(v);
  return Number.isFinite(n) && n > 0 ? Math.floor(n) : 0;
}

export function parseSession(raw: string | null): SessionState | null {
  if (!raw) return null;
  try {
    const obj = JSON.parse(raw) as Record<string, unknown>;
    if (!obj || typeof obj.workspacePath !== "string" || !Array.isArray(obj.tabs)) return null;
    const tabs: SessionTab[] = [];
    for (const t of obj.tabs as unknown[]) {
      if (!t || typeof t !== "object") continue;
      const r = t as Record<string, unknown>;
      if (typeof r.filePath !== "string" || r.filePath === "") continue;
      tabs.push({
        filePath: r.filePath,
        selectionStart: toNonNegativeInt(r.selectionStart),
        selectionEnd: toNonNegativeInt(r.selectionEnd),
        scrollTop: toNonNegativeInt(r.scrollTop),
        slideIndex: toNonNegativeInt(r.slideIndex),
        ...(r.mode === "document" || r.mode === "slide" ? { mode: r.mode } : {}),
      });
    }
    return {
      workspacePath: obj.workspacePath,
      tabs,
      activePath: typeof obj.activePath === "string" ? obj.activePath : null,
    };
  } catch {
    return null;
  }
}

export class SessionStore {
  private readonly store: KeyValueStore | null;
  private backups: Record<string, BackupEntry>;

  constructor(store: KeyValueStore | null) {
    this.store = store;
    this.backups = this.readBackups();
  }

  private readBackups(): Record<string, BackupEntry> {
    const out: Record<string, BackupEntry> = {};
    try {
      const raw = JSON.parse(this.store?.getItem(BACKUP_STORAGE_KEY) ?? "{}") as Record<string, unknown>;
      for (const [path, v] of Object.entries(raw ?? {})) {
        const e = v as Record<string, unknown> | null;
        if (e && typeof e.content === "string" && typeof e.savedAt === "number") {
          out[path] = { content: e.content, savedAt: e.savedAt };
        }
      }
    } catch {
      // corrupt storage: nothing to recover
    }
    return out;
  }

  private writeBackups(): void {
    try {
      this.store?.setItem(BACKUP_STORAGE_KEY, JSON.stringify(this.backups));
    } catch {
      // quota exceeded: keep the in-memory copy, recovery is best-effort
    }
  }

  saveSession(session: SessionState): void {
    try {
      this.store?.setItem(SESSION_STORAGE_KEY, JSON.stringify(session));
    } catch {
      // ignore
    }
  }

  loadSession(): SessionState | null {
    return parseSession(this.store?.getItem(SESSION_STORAGE_KEY) ?? null);
  }

  setBackup(filePath: string, content: string, now = Date.now()): void {
    if (!filePath) return;
    const key = normalizePath(filePath);
    if (content.length > MAX_BACKUP_CHARS) {
      if (key in this.backups) {
        delete this.backups[key];
        this.writeBackups();
      }
      return;
    }
    const prev = this.backups[key];
    if (prev && prev.content === content) return;
    this.backups[key] = { content, savedAt: now };
    this.writeBackups();
  }

  clearBackup(filePath: string, isDir = false): void {
    if (!filePath) return;
    const key = normalizePath(filePath);
    let changed = false;
    for (const k of Object.keys(this.backups)) {
      if (k === key || (isDir && k.startsWith(key + "/"))) {
        delete this.backups[k];
        changed = true;
      }
    }
    if (changed) this.writeBackups();
  }

  renameBackup(oldPath: string, newPath: string, isDir: boolean): void {
    const oldKey = normalizePath(oldPath);
    const newKey = normalizePath(newPath);
    let changed = false;
    for (const [k, v] of Object.entries(this.backups)) {
      if (k === oldKey || (isDir && k.startsWith(oldKey + "/"))) {
        delete this.backups[k];
        this.backups[newKey + k.slice(oldKey.length)] = v;
        changed = true;
      }
    }
    if (changed) this.writeBackups();
  }

  clearAllBackups(): void {
    if (Object.keys(this.backups).length === 0) return;
    this.backups = {};
    this.writeBackups();
  }

  listBackups(): Array<[string, BackupEntry]> {
    return Object.entries(this.backups).sort((a, b) => a[1].savedAt - b[1].savedAt);
  }
}
