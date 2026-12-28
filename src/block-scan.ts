/**
 * Line-level Markdown scanner mirroring `src-tauri/src/block_scan.rs`: tells whether each line is
 * inside code (fenced, indented or `<pre>`-like), an HTML comment or a `$$` block, so that the slide under the cursor and the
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

  get isOpen(): boolean {
    return this.active !== null;
  }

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

/** Elements whose content is not Markdown. */
const RAW_TAG_RE = /^\s*<(pre|script|style|textarea)(?=[ \t>/]|$)/i;
/** Elements that start an HTML block even in the middle of a paragraph (CommonMark type 6). */
export const HTML_BLOCK_TAG_RE =
  /^<\/?(?:address|article|aside|base|basefont|blockquote|body|caption|center|col|colgroup|dd|details|dialog|dir|div|dl|dt|fieldset|figcaption|figure|footer|form|frame|frameset|h[1-6]|head|header|hr|html|iframe|legend|li|link|main|menu|menuitem|nav|noframes|ol|optgroup|option|p|param|search|section|summary|table|tbody|td|tfoot|th|thead|title|tr|track|ul)(?=[ \t>/]|$)/i;
const LONE_TAG_RE = /^<\/?[a-z][a-z0-9]*(?=[ \t>/])[^<]*>$/i;

/** Recognizes indented code and HTML blocks from the flow of the preceding lines. */
class FlowTracker {
  /** Content columns of the open list items. */
  private listIndents: number[] = [];
  private inParagraph = false;
  private afterBlank = false;
  private inHtml = false;

  private closeListsBeyond(indent: number): void {
    while ((this.listIndents.at(-1) ?? 0) > indent) this.listIndents.pop();
  }

  /** Whether an ordinary line is indented code. Call before `next`. */
  isIndentedCode(line: string): boolean {
    const [indent, body] = splitIndent(line);
    if (body.trimEnd() === "" || this.inHtml) return false;
    if (this.afterBlank) this.closeListsBeyond(indent);
    return !this.inParagraph && indent >= (this.listIndents.at(-1) ?? 0) + 4;
  }

  next(line: string): void {
    const [indent, rest] = splitIndent(line);
    const body = rest.trimEnd();
    this.afterBlank = body === "";
    if (body === "") {
      this.inParagraph = false;
      this.inHtml = false;
      return;
    }
    if (this.inHtml) return;
    if (LIST_MARKER_RE.test(body)) {
      this.closeListsBeyond(indent);
      this.listIndents.push(stripContainers(line)[0].indent);
    }
    if (HTML_BLOCK_TAG_RE.test(body) || (!this.inParagraph && LONE_TAG_RE.test(body))) {
      this.inHtml = true;
      this.inParagraph = false;
      return;
    }
    this.inParagraph = !/^(?:#{1,6}(?:[ \t]|$)|([-*_=])(?:[ \t]*\1){2,}$|<!--)/.test(body);
  }

  /** Passes a line of code, math and so on, after which no paragraph continues. */
  skip(): void {
    this.inParagraph = false;
    this.afterBlank = false;
  }
}

/** Last line of the element starting at `start` whose content is raw text, or -1 while it is unclosed. */
function rawBlockEnd(lines: readonly string[], start: number): number {
  const tag = RAW_TAG_RE.exec(lines[start])?.[1].toLowerCase();
  if (!tag) return -1;
  for (let i = start; i < lines.length; i++) {
    if (lines[i].toLowerCase().includes(`</${tag}`)) return i;
  }
  return -1;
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
  const flow = new FlowTracker();
  let rawEnd = -1;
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
      flow.skip();
      const close = line.indexOf("-->");
      if (close < 0) return;
      inComment = false;
      from = close + 3;
    } else if (i <= mathEnd) {
      kinds.push("math");
      return;
    } else if (i <= rawEnd || (!fence.isOpen && flow.isIndentedCode(line)) || fence.processLine(line)) {
      flow.skip();
      kinds.push("code");
      return;
    } else if ((rawEnd = rawBlockEnd(lines, i)) >= 0) {
      flow.skip();
      kinds.push("code");
      return;
    } else if ((mathEnd = mathBlockEnd(lines, i)) >= 0) {
      flow.skip();
      kinds.push("math");
      return;
    } else {
      flow.next(line);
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

const DIRECTIVE_LINE_RE = /^_?(?:layout|columns|class|backgroundColor|color|paginate|footer)\s*:/;

/** Whether a comment is a note, a directive or a separator rather than hidden content. */
function isMeaningfulComment(body: string): boolean {
  if (/^\s*notes?\s*:/i.test(body) || /^\s*(?:column|col|pagebreak|page-break)\s*$/i.test(body)) return true;
  const lines = body.split("\n").map((l) => l.trim()).filter(Boolean);
  return lines.length > 0 && lines.every((l) => DIRECTIVE_LINE_RE.test(l));
}

/** Whether a slide shows anything, or was only commented out (`has_slide_content` in converter.rs). */
export function hasSlideContent(lines: readonly string[], kinds: readonly LineKind[]): boolean {
  if (kinds.some((kind) => kind === "code" || kind === "math")) return true;
  const text = lines.join("\n");
  let from = 0;
  for (;;) {
    const open = text.indexOf("<!--", from);
    const close = open < 0 ? -1 : text.indexOf("-->", open + 4);
    if (close < 0) return text.slice(from).trim() !== "";
    if (text.slice(from, open).trim() !== "" || isMeaningfulComment(text.slice(open + 4, close))) return true;
    from = close + 3;
  }
}
