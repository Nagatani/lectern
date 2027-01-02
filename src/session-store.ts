/**
 * Persists the editing session across restarts:
 * - which files were open as tabs (with cursor / scroll / slide position) and which was active
 * - backups of unsaved edits, so they can be recovered after a crash or force quit
 *
 * Backups live in the app's data folder, one file per document, so their size is not limited.
 * They are written while a tab is dirty and removed when it is saved or explicitly
 * discarded, so after a normal quit nothing is left to recover.
 */

import type { KeyValueStore } from "./export-history";
import type { RenderMode } from "./render-mode";

export const SESSION_STORAGE_KEY = "lectern-session";
/** フォルダごとの作業状態（最近使った順） */
export const WORKSPACE_SESSIONS_STORAGE_KEY = "lectern-workspace-sessions";
const MAX_WORKSPACE_SESSIONS = 10;
export const BACKUP_STORAGE_KEY = "lectern-unsaved-backups";

export interface SessionTab {
  filePath: string;
  selectionStart: number;
  selectionEnd: number;
  scrollTop: number;
  slideIndex: number;
  /** 手動で選んだ表示モード（未選択なら省略） */
  mode?: RenderMode;
  /** 手動で選んだテーマ（未選択なら省略） */
  theme?: string;
  /** そのテーマを選んだときのフロントマターの `theme:`（指定がなければ省略） */
  themeFor?: string;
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
  /** Disk mtime of the version the edits were based on (absent when unknown). */
  baseMtime?: number;
  /** Where an untitled document used to be saved. */
  originalPath?: string;
}

/** Where backups are kept: one record per document, in the app's data folder. */
export interface BackupBackend {
  list(): Promise<string[]>;
  write(key: string, json: string): Promise<unknown>;
  remove(key: string): Promise<unknown>;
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
    return sessionFrom(JSON.parse(raw));
  } catch {
    return null;
  }
}

function sessionFrom(value: unknown): SessionState | null {
  const obj = value as Record<string, unknown> | null;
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
      ...(typeof r.theme === "string" && r.theme ? { theme: r.theme } : {}),
      ...(typeof r.themeFor === "string" && r.themeFor ? { themeFor: r.themeFor } : {}),
    });
  }
  return {
    workspacePath: obj.workspacePath,
    tabs,
    activePath: typeof obj.activePath === "string" ? obj.activePath : null,
  };
}

function parseBackup(value: unknown): BackupEntry | null {
  const e = value as Record<string, unknown> | null;
  if (!e || typeof e.content !== "string" || typeof e.savedAt !== "number") return null;
  return {
    content: e.content,
    savedAt: e.savedAt,
    ...(typeof e.baseMtime === "number" ? { baseMtime: e.baseMtime } : {}),
    ...(typeof e.originalPath === "string" && e.originalPath ? { originalPath: e.originalPath } : {}),
  };
}

export class SessionStore {
  private readonly store: KeyValueStore | null;
  private readonly backend: BackupBackend | null;
  private readonly onBackupError: (err: unknown) => void;
  private readonly backups = new Map<string, BackupEntry>();
  /** Backend calls run one at a time so that a removal can never overtake an earlier write. */
  private queue: Promise<unknown> = Promise.resolve();

  constructor(
    store: KeyValueStore | null,
    backend: BackupBackend | null = null,
    onBackupError: (err: unknown) => void = () => {}
  ) {
    this.store = store;
    this.backend = backend;
    this.onBackupError = onBackupError;
  }

  /** Reads the backups left by the previous run. Call once at startup, before any edit. */
  async loadBackups(): Promise<void> {
    for (const raw of (await this.backend?.list()) ?? []) {
      try {
        const obj = JSON.parse(raw) as Record<string, unknown>;
        const entry = parseBackup(obj);
        if (entry && typeof obj.key === "string") this.backups.set(obj.key, entry);
      } catch {
        // corrupt file: nothing to recover
      }
    }
    await this.migrateLegacyBackups();
  }

  /** v0.7.1 and earlier kept every backup in one localStorage item. */
  private async migrateLegacyBackups(): Promise<void> {
    const raw = this.store?.getItem(BACKUP_STORAGE_KEY);
    if (!raw || raw === "{}") return;
    try {
      for (const [key, value] of Object.entries(JSON.parse(raw) as Record<string, unknown>)) {
        const entry = parseBackup(value);
        if (entry && !this.backups.has(key)) {
          this.backups.set(key, entry);
          await this.backend?.write(key, JSON.stringify({ key, ...entry }));
        }
      }
    } catch (err) {
      if (!(err instanceof SyntaxError)) return;
    }
    this.store?.setItem(BACKUP_STORAGE_KEY, "{}");
  }

  private enqueue(run: (backend: BackupBackend) => Promise<unknown>): void {
    const { backend } = this;
    if (!backend) return;
    this.queue = this.queue.then(() => run(backend)).catch((err) => this.onBackupError(err));
  }

  private put(key: string, entry: BackupEntry): void {
    this.backups.set(key, entry);
    this.enqueue((b) => b.write(key, JSON.stringify({ key, ...entry })));
  }

  private drop(key: string): void {
    this.backups.delete(key);
    this.enqueue((b) => b.remove(key));
  }

  /** Resolves once every pending backup write and removal has finished. */
  async flush(): Promise<void> {
    await this.queue;
  }

  saveSession(session: SessionState): void {
    try {
      this.store?.setItem(SESSION_STORAGE_KEY, JSON.stringify(session));
      const key = normalizePath(session.workspacePath);
      const others = this.workspaceSessions().filter((s) => normalizePath(s.workspacePath) !== key);
      const kept = [session, ...others].slice(0, MAX_WORKSPACE_SESSIONS);
      this.store?.setItem(WORKSPACE_SESSIONS_STORAGE_KEY, JSON.stringify(kept));
    } catch {
      // ignore
    }
  }

  private workspaceSessions(): SessionState[] {
    try {
      const list: unknown = JSON.parse(this.store?.getItem(WORKSPACE_SESSIONS_STORAGE_KEY) ?? "[]");
      return Array.isArray(list) ? list.map(sessionFrom).filter((s) => s !== null) : [];
    } catch {
      return [];
    }
  }

  /** 以前そのフォルダを開いていたときの作業状態 */
  loadWorkspaceSession(workspacePath: string): SessionState | null {
    const key = normalizePath(workspacePath);
    return this.workspaceSessions().find((s) => normalizePath(s.workspacePath) === key) ?? null;
  }

  loadSession(): SessionState | null {
    return parseSession(this.store?.getItem(SESSION_STORAGE_KEY) ?? null);
  }

  setBackup(
    filePath: string,
    content: string,
    baseMtime: number | null = null,
    now = Date.now(),
    originalPath?: string
  ): void {
    if (!filePath) return;
    const key = normalizePath(filePath);
    if (this.backups.get(key)?.content === content) return;
    this.put(key, { content, savedAt: now, ...(baseMtime !== null ? { baseMtime } : {}), ...(originalPath ? { originalPath } : {}) });
  }

  clearBackup(filePath: string, isDir = false): void {
    if (!filePath) return;
    const key = normalizePath(filePath);
    for (const k of [...this.backups.keys()]) {
      if (k === key || (isDir && k.startsWith(key + "/"))) this.drop(k);
    }
  }

  renameBackup(oldPath: string, newPath: string, isDir: boolean): void {
    const oldKey = normalizePath(oldPath);
    const newKey = normalizePath(newPath);
    for (const [k, entry] of [...this.backups]) {
      if (k === oldKey || (isDir && k.startsWith(oldKey + "/"))) {
        this.drop(k);
        this.put(newKey + k.slice(oldKey.length), entry);
      }
    }
  }

  listBackups(): Array<[string, BackupEntry]> {
    return [...this.backups].sort((a, b) => a[1].savedAt - b[1].savedAt);
  }
}
