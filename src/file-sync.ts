/**
 * Tracks the on-disk modification time of every file opened in the editor, so that
 * saving can detect edits made by other applications (Git, another editor, sync tools)
 * instead of silently overwriting them.
 */

/** Prefix of the error string returned by `save_markdown_file` on a conflict (see fs_ops.rs). */
export const SAVE_CONFLICT_PREFIX = "LECTERN_SAVE_CONFLICT:";

export function isSaveConflictError(err: unknown): boolean {
  return String(err).includes(SAVE_CONFLICT_PREFIX);
}

function normalizePath(p: string): string {
  return p.replace(/\\/g, "/").replace(/\/+$/, "");
}

export class FileMtimeTracker {
  private readonly mtimes = new Map<string, number>();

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

  forget(path: string, isDir = false): void {
    const key = normalizePath(path);
    this.mtimes.delete(key);
    if (isDir) {
      for (const k of [...this.mtimes.keys()]) {
        if (k.startsWith(key + "/")) this.mtimes.delete(k);
      }
    }
  }

  /** Moves tracked entries after a rename (a directory rename moves every file below it). */
  rename(oldPath: string, newPath: string, isDir: boolean): void {
    const oldKey = normalizePath(oldPath);
    const newKey = normalizePath(newPath);
    const moved: Array<[string, number]> = [];
    for (const [k, v] of this.mtimes) {
      if (k === oldKey) {
        moved.push([k, v]);
      } else if (isDir && k.startsWith(oldKey + "/")) {
        moved.push([k, v]);
      }
    }
    for (const [k, v] of moved) {
      this.mtimes.delete(k);
      this.mtimes.set(newKey + k.slice(oldKey.length), v);
    }
  }

  /** True when the disk copy is known to differ from the version the editor loaded. */
  hasExternalChange(path: string, diskMtimeMs: number | null): boolean {
    const known = this.get(path);
    return known !== null && diskMtimeMs !== null && known !== diskMtimeMs;
  }
}
