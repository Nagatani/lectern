/**
 * Undo / redo history for one document.
 *
 * All tabs share a single <textarea>, whose native undo stack is lost every time its value is
 * replaced (switching tabs, programmatic edits), so each document keeps its own history instead.
 */

export interface EditSelection {
  start: number;
  end: number;
}

interface HistoryEntry {
  /** Offset of the change. */
  at: number;
  removed: string;
  inserted: string;
  before: EditSelection;
  after: EditSelection;
  /** Time of the last keystroke merged into this entry; null for edits that must stay separate. */
  typedAt: number | null;
}

export interface HistoryStep {
  /** Range of the current text to replace. */
  start: number;
  end: number;
  text: string;
  selection: EditSelection;
}

/** Keystrokes closer together than this are undone as one step. */
const MERGE_WINDOW_MS = 1000;
const MAX_ENTRIES = 1000;
const MAX_CHARS = 20_000_000;

/** The smallest single replacement that turns `prev` into `next`. */
export function diffText(prev: string, next: string): { at: number; removed: string; inserted: string } {
  const shorter = Math.min(prev.length, next.length);
  let at = 0;
  while (at < shorter && prev[at] === next[at]) at++;
  let tail = 0;
  while (tail < shorter - at && prev[prev.length - 1 - tail] === next[next.length - 1 - tail]) tail++;
  return { at, removed: prev.slice(at, prev.length - tail), inserted: next.slice(at, next.length - tail) };
}

export class EditHistory {
  private undoStack: HistoryEntry[] = [];
  private redoStack: HistoryEntry[] = [];
  private chars = 0;

  record(
    prev: string,
    next: string,
    before: EditSelection,
    after: EditSelection,
    opts: { typing?: boolean; now?: number } = {}
  ): void {
    if (prev === next) return;
    const now = opts.now ?? Date.now();
    const entry: HistoryEntry = { ...diffText(prev, next), before, after, typedAt: opts.typing ? now : null };
    this.redoStack = [];
    if (this.mergeTyping(entry)) return;
    this.undoStack.push(entry);
    this.chars += entry.removed.length + entry.inserted.length;
    while (this.undoStack.length > MAX_ENTRIES || (this.chars > MAX_CHARS && this.undoStack.length > 1)) {
      const dropped = this.undoStack.shift();
      if (dropped) this.chars -= dropped.removed.length + dropped.inserted.length;
    }
  }

  private mergeTyping(entry: HistoryEntry): boolean {
    const last = this.undoStack.at(-1);
    if (!last || last.typedAt === null || entry.typedAt === null) return false;
    if (entry.typedAt - last.typedAt > MERGE_WINDOW_MS) return false;
    // カーソルを動かした後の入力は、別の操作として扱う
    if (entry.before.start !== last.after.start || entry.before.end !== last.after.end) return false;
    const inserting = !last.removed && !entry.removed && !last.inserted.endsWith("\n");
    const deleting = !last.inserted && !entry.inserted;
    if (inserting) {
      if (entry.at !== last.at + last.inserted.length) return false;
      last.inserted += entry.inserted;
    } else if (deleting && entry.at + entry.removed.length === last.at) {
      last.removed = entry.removed + last.removed;
      last.at = entry.at;
    } else if (deleting && entry.at === last.at) {
      last.removed += entry.removed;
    } else {
      return false;
    }
    this.chars += entry.removed.length + entry.inserted.length;
    last.after = entry.after;
    last.typedAt = entry.typedAt;
    return true;
  }

  undo(): HistoryStep | null {
    const entry = this.undoStack.pop();
    if (!entry) return null;
    entry.typedAt = null;
    this.redoStack.push(entry);
    this.chars -= entry.removed.length + entry.inserted.length;
    return {
      start: entry.at,
      end: entry.at + entry.inserted.length,
      text: entry.removed,
      selection: entry.before,
    };
  }

  redo(): HistoryStep | null {
    const entry = this.redoStack.pop();
    if (!entry) return null;
    this.undoStack.push(entry);
    this.chars += entry.removed.length + entry.inserted.length;
    return {
      start: entry.at,
      end: entry.at + entry.removed.length,
      text: entry.inserted,
      selection: entry.after,
    };
  }
}
