/**
 * Line-level Markdown scanner mirroring `src-tauri/src/block_scan.rs`: tells whether each line is
 * inside a code fence, an HTML comment or a `$$` block, so that the slide under the cursor and the
 * outline agree with the converter. Keep both implementations in step.
 */

export type LineKind = "text" | "code" | "comment" | "math";

interface Container {
  quotes: number;
  /** Column where the list item's content starts (0 when there is no list marker). */
  indent: number;
}

function splitIndent(s: string): [number, string] {
  let width = 0;
  for (let i = 0; i < s.length; i++) {
    if (s[i] === " ") width += 1;
    else if (s[i] === "\t") width += 4 - (width % 4);
    else return [width, s.slice(i)];
  }
  return [width, ""];
}

const LIST_MARKER_RE = /^(?:[-*+]|\d{1,9}[.)])(?=[ \t])/;

function afterQuoteMark(s: string): string {
  const rest = s.slice(1);
  return rest.startsWith(" ") ? rest.slice(1) : rest;
}

function stripContainers(line: string): [Container, string] {
  let container: Container = { quotes: 0, indent: 0 };
  let column = 0;
  let rest = line;
  for (;;) {
    const [width, body] = splitIndent(rest);
    column += width;
    const marker = LIST_MARKER_RE.exec(body);
    if (body.startsWith(">")) {
      container = { quotes: container.quotes + 1, indent: 0 };
      rest = afterQuoteMark(body);
      column = 0;
    } else if (marker) {
      rest = body.slice(marker[0].length);
      column += marker[0].length;
      container.indent = column + splitIndent(rest)[0];
    } else {
      return [container, body];
    }
  }
}

/** The line without its quote marks when it continues the container, otherwise null. */
function continueLine(container: Container, line: string): string | null {
  let rest = line;
  for (let i = 0; i < container.quotes; i++) {
    const trimmed = rest.trimStart();
    if (!trimmed.startsWith(">")) return null;
    rest = afterQuoteMark(trimmed);
  }
  const [width, body] = splitIndent(rest);
  return body === "" || width >= container.indent ? body : null;
}

function runLength(s: string, at: number): number {
  let end = at;
  while (end < s.length && s[end] === s[at]) end += 1;
  return end - at;
}

class FenceTracker {
  private active: { char: string; len: number; container: Container } | null = null;

  /** Returns true when the line belongs to a fenced code block (opening and closing lines included). */
  processLine(line: string): boolean {
    if (this.active) {
      const { char, len, container } = this.active;
      const body = continueLine(container, line);
      if (body !== null) {
        const count = body[0] === char ? runLength(body, 0) : 0;
        if (count >= len && body.slice(count).trim() === "") this.active = null;
        return true;
      }
      this.active = null;
    }
    const [container, body] = stripContainers(line);
    const char = body[0];
    if (char !== "`" && char !== "~") return false;
    const len = runLength(body, 0);
    if (len < 3 || (char === "`" && body.slice(len).includes("`"))) return false;
    this.active = { char, len, container };
    return true;
  }
}

/** Index of the first `<!--` at or after `from` that is not inside inline code, or -1. */
function findCommentOpen(line: string, from: number): number {
  let i = from;
  while (i < line.length) {
    if (line[i] === "`") {
      const run = runLength(line, i);
      let next = i + run;
      for (let j = next; j < line.length; ) {
        if (line[j] !== "`") {
          j += 1;
          continue;
        }
        const close = runLength(line, j);
        j += close;
        if (close === run) {
          next = j;
          break;
        }
      }
      i = next;
    } else if (line.startsWith("<!--", i)) {
      return i;
    } else {
      i += 1;
    }
  }
  return -1;
}

function mathBlockEnd(lines: readonly string[], start: number): number {
  if (!lines[start].includes("$$")) return -1;
  const [container, body] = stripContainers(lines[start]);
  if (body.trimEnd() !== "$$") return -1;
  for (let i = start + 1; i < lines.length; i++) {
    const inner = continueLine(container, lines[i])?.trimEnd();
    if (inner === undefined || inner === "---") return -1;
    if (inner === "$$") return i;
  }
  return -1;
}

export function scanLineKinds(lines: readonly string[]): LineKind[] {
  const kinds: LineKind[] = [];
  const fence = new FenceTracker();
  let lastCommentClose = -1;
  lines.forEach((line, i) => {
    if (line.includes("-->")) lastCommentClose = i;
  });
  let mathEnd = -1;
  let inComment = false;

  lines.forEach((line, i) => {
    let from = 0;
    if (inComment) {
      kinds.push("comment");
      const close = line.indexOf("-->");
      if (close < 0) return;
      inComment = false;
      from = close + 3;
    } else if (i <= mathEnd) {
      kinds.push("math");
      return;
    } else if (fence.processLine(line)) {
      kinds.push("code");
      return;
    } else if ((mathEnd = mathBlockEnd(lines, i)) >= 0) {
      kinds.push("math");
      return;
    } else {
      kinds.push("text");
    }

    for (;;) {
      const open = findCommentOpen(line, from);
      if (open < 0) return;
      const close = line.indexOf("-->", open + 4);
      if (close < 0) {
        // An unclosed comment (still being typed) does not affect the following lines
        inComment = lastCommentClose > i;
        return;
      }
      from = close + 3;
    }
  });
  return kinds;
}
