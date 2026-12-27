/**
 * Tracks the on-disk modification time of every file opened in the editor, so that
 * saving can detect edits made by other applications (Git, another editor, sync tools)
 * instead of silently overwriting them.
 */

/** Prefixes of the error strings returned by `save_markdown_file` (see fs_ops.rs). */
const SAVE_ERROR_PREFIXES = {
  conflict: "LECTERN_SAVE_CONFLICT:",
  missing: "LECTERN_SAVE_MISSING:",
  readonly: "LECTERN_SAVE_READONLY:",
} as const;

/** The user agreed to go ahead: `save_markdown_file` skips the checks listed here. */
export function acceptedPrefixes(accepted: Iterable<SaveObstacle>): string[] {
  return [...accepted].map((kind) => SAVE_ERROR_PREFIXES[kind]);
}

export type SaveObstacle = keyof typeof SAVE_ERROR_PREFIXES;

/** Which question to ask before saving again, or null for an ordinary I/O error. */
export function saveObstacle(err: unknown): SaveObstacle | null {
  const text = String(err);
  for (const [kind, prefix] of Object.entries(SAVE_ERROR_PREFIXES)) {
    if (text.includes(prefix)) return kind as SaveObstacle;
  }
  return null;
}

/** How a file was encoded on disk. The editor works with LF and no BOM; saving restores both. */
export interface TextFormat {
  crlf: boolean;
  bom: boolean;
}

export function decodeText(raw: string, bom: boolean): { content: string; format: TextFormat } {
  const crlfCount = raw.split("\r\n").length - 1;
  const lfCount = raw.split("\n").length - 1;
  const content = crlfCount > 0 || raw.includes("\r") ? raw.replace(/\r\n?/g, "\n") : raw;
  return { content, format: { crlf: crlfCount > lfCount / 2, bom } };
}

export function encodeText(content: string, format: TextFormat | undefined): string {
  const body = format?.crlf ? content.replace(/\r?\n/g, "\r\n") : content;
  return format?.bom ? `\uFEFF${body}` : body;
}

function normalizePath(p: string): string {
  return p.replace(/\\/g, "/").replace(/\/+$/, "");
}

function forgetIn<V>(map: Map<string, V>, key: string, isDir: boolean): void {
  map.delete(key);
  if (!isDir) return;
  for (const k of [...map.keys()]) {
    if (k.startsWith(key + "/")) map.delete(k);
  }
}

function renameIn<V>(map: Map<string, V>, oldKey: string, newKey: string, isDir: boolean): void {
  const moved = [...map].filter(([k]) => k === oldKey || (isDir && k.startsWith(oldKey + "/")));
  for (const [k, v] of moved) {
    map.delete(k);
    map.set(newKey + k.slice(oldKey.length), v);
  }
}

export class FileMtimeTracker {
  private readonly mtimes = new Map<string, number>();
  private readonly formats = new Map<string, TextFormat>();

  /** Records the mtime observed when a file was read or written; `null` forgets it. */
  record(path: string, mtimeMs: number | null | undefined): void {
    const key = normalizePath(path);
    if (typeof mtimeMs === "number" && Number.isFinite(mtimeMs)) {
      this.mtimes.set(key, mtimeMs);
    } else {
      this.mtimes.delete(key);
    }
  }

  /** The mtime the editor's copy is based on, or `null` when unknown (no conflict check). */
  get(path: string): number | null {
    return this.mtimes.get(normalizePath(path)) ?? null;
  }

  setFormat(path: string, format: TextFormat | undefined): void {
    if (format) this.formats.set(normalizePath(path), format);
    else this.formats.delete(normalizePath(path));
  }

  getFormat(path: string): TextFormat | undefined {
    return this.formats.get(normalizePath(path));
  }

  forget(path: string, isDir = false): void {
    forgetIn(this.mtimes, normalizePath(path), isDir);
    forgetIn(this.formats, normalizePath(path), isDir);
  }

  /** Moves tracked entries after a rename (a directory rename moves every file below it). */
  rename(oldPath: string, newPath: string, isDir: boolean): void {
    renameIn(this.mtimes, normalizePath(oldPath), normalizePath(newPath), isDir);
    renameIn(this.formats, normalizePath(oldPath), normalizePath(newPath), isDir);
  }

  /** True when the disk copy is known to differ from the version the editor loaded. */
  hasExternalChange(path: string, diskMtimeMs: number | null): boolean {
    const known = this.get(path);
    return known !== null && diskMtimeMs !== null && known !== diskMtimeMs;
  }
}
