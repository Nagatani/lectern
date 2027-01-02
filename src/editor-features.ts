/**
 * Essential text editor features for Lectern's Markdown <textarea> editor:
 * - Multi-line & single-line Tab / Shift+Tab indent & outdent
 * - Smart Enter (auto-indent + Markdown list / task-list / numbered list / blockquote continuation)
 * - Duplicate line (Cmd/Ctrl+Shift+D), Delete line (Cmd/Ctrl+Shift+K), Move line up/down (Alt+Up/Down)
 * - Wrap selection with paired characters (`*`, `` ` ``, `"`, `(`, `[`, `{`, `「`, `（`, etc.)
 * - Cursor line/column tracking & Go to Line (Cmd/Ctrl+G)
 * - Inline Find & Replace bar (Cmd/Ctrl+F, Cmd/Ctrl+H) with case-sensitive & regex toggles
 *
 * Every text mutation delegates to `replaceRange`, which records it in the document's undo history.
 */

import { scanLineKinds } from "./block-scan.ts";
import type { EditorMarksController } from "./editor-marks";

export type ReplaceRangeFn = (
  text: string,
  start: number,
  end: number,
  nextSelStart?: number,
  nextSelEnd?: number
) => void;

export function lineBounds(value: string, start: number, end: number): { blockStart: number; blockEnd: number } {
  const blockStart = start === 0 ? 0 : value.lastIndexOf("\n", start - 1) + 1;
  // If selection ends right at the start of a new line (after a newline), don't include that extra line
  const effectiveEnd = end > start && value[end - 1] === "\n" ? end - 1 : end;
  const nextNewline = value.indexOf("\n", effectiveEnd);
  const blockEnd = nextNewline === -1 ? value.length : nextNewline;
  return { blockStart, blockEnd };
}

interface ListLine {
  /** 引用の記号（`> ` など）。なければ空文字 */
  quote: string;
  indent: number;
  /** `-` や `1.` と、その後ろの空白 */
  marker: string;
}

function parseListLine(line: string): ListLine | null {
  const m = /^((?: {0,3}>)+ ?|)( *)((?:[-*+]|\d{1,9}[.)])[ \t]+)/.exec(line);
  return m && { quote: m[1], indent: m[2].length, marker: m[3] };
}

/** 子の項目とみなされるために必要な字下げの幅（`1. ` なら 3 文字） */
function childIndent(item: ListLine, indentWidth: number): number {
  const marker = item.marker.trimEnd().length;
  const gap = item.marker.length - marker;
  return item.indent + Math.max(marker + (gap > 4 ? 1 : gap), indentWidth);
}

/** `index` より上で、`accept` を満たす最も近いリストの項目。リストの外に出たら null */
function listItemAbove(lines: string[], index: number, accept: (item: ListLine) => boolean): ListLine | null {
  const quote = parseListLine(lines[index])?.quote ?? "";
  for (let i = index - 1; i >= 0; i--) {
    const item = parseListLine(lines[i]);
    if (item) {
      if (item.quote.trimEnd() !== quote.trimEnd()) return null;
      if (accept(item)) return item;
    } else if (/^[^\s>]/.test(lines[i]) && !lines[i - 1]?.trim()) {
      // 空行の後に字下げなしの段落がある: 別のリスト
      return null;
    }
  }
  return null;
}

/**
 * リストの項目の段を変える。番号付きの項目は、移った先の段に合わせて番号を振り直す。
 * リストの行でなければ false
 */
function shiftListItem(editor: HTMLTextAreaElement, outdent: boolean, replaceRange: ReplaceRangeFn, indentWidth: number): boolean {
  const { value, selectionStart: cursor } = editor;
  const { blockStart, blockEnd } = lineBounds(value, cursor, cursor);
  const line = value.slice(blockStart, blockEnd);
  const item = parseListLine(line);
  if (!item) return false;
  const lines = value.split("\n");
  const index = value.slice(0, blockStart).split("\n").length - 1;
  const from = frontmatterEnd(value);
  const firstLine = value.slice(0, from).split("\n").length - 1;
  if (blockStart < from || scanLineKinds(lines.slice(firstLine))[index - firstLine] === "code") return false;

  let indent: number;
  if (outdent) {
    if (item.indent === 0) return true;
    indent = listItemAbove(lines, index, (i) => i.indent < item.indent)?.indent ?? Math.max(0, item.indent - indentWidth);
  } else {
    const parent = listItemAbove(lines, index, (i) => i.indent <= item.indent);
    indent = parent ? childIndent(parent, indentWidth) : 0;
    if (indent <= item.indent) indent = item.indent + indentWidth;
  }

  let marker = item.marker;
  const ordered = /^\d+([.)]\s+)$/.exec(marker);
  if (ordered) {
    const sibling = listItemAbove(lines, index, (i) => i.indent <= indent);
    const number = sibling?.indent === indent ? /^\d+/.exec(sibling.marker)?.[0] : undefined;
    marker = `${number ? Number(number) + 1 : 1}${ordered[1]}`;
  }
  const head = item.quote.length + item.indent + item.marker.length;
  const nextHead = `${item.quote}${" ".repeat(indent)}${marker}`;
  const nextCursor = blockStart + Math.max(0, cursor - blockStart + nextHead.length - head);
  replaceRange(nextHead, blockStart, blockStart + head, nextCursor, nextCursor);
  return true;
}

/**
 * Tab / Shift+Tab indent & outdent for both single-line and multi-line selections.
 */
export function indentOrOutdentSelection(
  editor: HTMLTextAreaElement,
  outdent: boolean,
  replaceRange: ReplaceRangeFn,
  indentWidth = 2
): void {
  const INDENT = " ".repeat(indentWidth);
  const value = editor.value;
  const start = editor.selectionStart;
  const end = editor.selectionEnd;
  const selected = value.slice(start, end);

  if (start === end && shiftListItem(editor, outdent, replaceRange, indentWidth)) return;

  // Simple single-cursor Tab -> insert one indent
  if (!outdent && start === end) {
    replaceRange(INDENT, start, end, start + INDENT.length, start + INDENT.length);
    return;
  }

  // Multi-line Tab or any Shift+Tab -> indent/outdent all touched lines
  const { blockStart, blockEnd } = lineBounds(value, start, end);
  const block = value.slice(blockStart, blockEnd);
  const lines = block.split("\n");

  let firstLineDelta = 0;
  let totalDelta = 0;

  const updatedLines = lines.map((line, idx) => {
    if (!outdent) {
      if (idx === 0) firstLineDelta = INDENT.length;
      totalDelta += INDENT.length;
      return INDENT + line;
    } else {
      let removed = 0;
      if (line.startsWith("\t")) {
        removed = 1;
      } else {
        while (removed < indentWidth && line[removed] === " ") removed++;
      }
      if (idx === 0) firstLineDelta = -removed;
      totalDelta -= removed;
      return line.slice(removed);
    }
  });

  if (totalDelta === 0 && outdent) {
    return;
  }

  const nextBlock = updatedLines.join("\n");
  const nextStart = Math.max(blockStart, start + firstLineDelta);
  const nextEnd = Math.max(nextStart, end + totalDelta);

  // If single-line selection had no newline on Tab, keep whole line selection or adjusted selection
  if (!outdent && !selected.includes("\n")) {
    replaceRange(nextBlock, blockStart, blockEnd, nextStart, nextEnd);
  } else {
    replaceRange(nextBlock, blockStart, blockEnd, nextStart, nextEnd);
  }
}

/**
 * Smart Enter: preserves indentation and continues Markdown lists / task lists / numbered lists / blockquotes.
 * Pressing Enter on an empty list marker clears the marker cleanly.
 * Returns true if handled (preventing default newline), false to let browser insert normal newline.
 */
export function handleSmartEnter(
  editor: HTMLTextAreaElement,
  replaceRange: ReplaceRangeFn
): boolean {
  const start = editor.selectionStart;
  const end = editor.selectionEnd;
  if (start !== end) return false;

  const value = editor.value;
  const lineStart = start === 0 ? 0 : value.lastIndexOf("\n", start - 1) + 1;
  const beforeCursor = value.slice(lineStart, start);
  const nextNewline = value.indexOf("\n", start);
  // カーソルより後ろに文字がある項目は、空の項目として扱わない
  const hasTextAfter = value.slice(start, nextNewline === -1 ? value.length : nextNewline).trim() !== "";

  // 引用の中のリストも続けられるよう、引用の記号を除いた残りで判定する
  const quote = /^\s*>(?:\s?>)*\s?/.exec(beforeCursor)?.[0] ?? "";
  const body = beforeCursor.slice(quote.length);
  const continueWith = (prefix: string): true => {
    const insertion = `\n${quote}${prefix}`;
    replaceRange(insertion, start, end, start + insertion.length, start + insertion.length);
    return true;
  };
  /** 空の項目では、記号を消してリストや引用を終える */
  const clearFrom = (offset: number): true => {
    replaceRange("", lineStart + offset, start, lineStart + offset, lineStart + offset);
    return true;
  };
  const isEmpty = (rest: string): boolean => rest.trim() === "" && !hasTextAfter;
  /** 空の項目では、入れ子なら 1 段上げ、そうでなければリストを終える */
  const leaveItem = (): true => {
    const lines = value.slice(0, start).split("\n");
    const indent = parseListLine(beforeCursor)?.indent ?? 0;
    const nested = indent > 0 && listItemAbove(lines, lines.length - 1, (i) => i.indent < indent) !== null;
    if (nested) shiftListItem(editor, true, replaceRange, 2);
    else clearFrom(quote.length);
    return true;
  };

  const task = /^(\s*[-*+]\s+\[[ xX]\]\s+)(.*)$/.exec(body);
  if (task) return isEmpty(task[2]) ? leaveItem() : continueWith(task[1].replace(/\[[xX]\]/, "[ ]"));

  const bullet = /^(\s*[-*+]\s+)(.*)$/.exec(body);
  if (bullet) return isEmpty(bullet[2]) ? leaveItem() : continueWith(bullet[1]);

  const ordered = /^(\s*)(\d+)([.)]\s+)(.*)$/.exec(body);
  if (ordered) {
    const [, indent, number, mark, rest] = ordered;
    return isEmpty(rest) ? leaveItem() : continueWith(`${indent}${parseInt(number, 10) + 1}${mark}`);
  }

  if (quote) return isEmpty(body) ? clearFrom(0) : continueWith("");

  // 通常の行では、行頭の字下げを引き継ぐ
  const indent = /^[ \t]+/.exec(body)?.[0];
  return indent ? continueWith(indent) : false;
}

/**
 * Duplicate current line or selected lines below (`Cmd/Ctrl+Shift+D`).
 */
export function duplicateSelectedLines(
  editor: HTMLTextAreaElement,
  replaceRange: ReplaceRangeFn
): void {
  const value = editor.value;
  const start = editor.selectionStart;
  const end = editor.selectionEnd;
  const { blockStart, blockEnd } = lineBounds(value, start, end);
  const block = value.slice(blockStart, blockEnd);
  const insertion = `\n${block}`;
  const shift = block.length + 1;
  replaceRange(insertion, blockEnd, blockEnd, start + shift, end + shift);
}

/**
 * Delete current line or selected lines (`Cmd/Ctrl+Shift+K`).
 */
export function deleteSelectedLines(
  editor: HTMLTextAreaElement,
  replaceRange: ReplaceRangeFn
): void {
  const value = editor.value;
  const start = editor.selectionStart;
  const end = editor.selectionEnd;
  const { blockStart, blockEnd } = lineBounds(value, start, end);

  let delStart = blockStart;
  let delEnd = blockEnd;
  if (delEnd < value.length && value[delEnd] === "\n") {
    delEnd += 1;
  } else if (delStart > 0 && value[delStart - 1] === "\n") {
    delStart -= 1;
  }

  replaceRange("", delStart, delEnd, delStart, delStart);
}

/**
 * Move current line or selected lines up (-1) or down (+1) (`Alt+ArrowUp` / `Alt+ArrowDown`).
 */
export function moveSelectedLines(
  editor: HTMLTextAreaElement,
  direction: -1 | 1,
  replaceRange: ReplaceRangeFn
): void {
  const value = editor.value;
  const start = editor.selectionStart;
  const end = editor.selectionEnd;
  const { blockStart, blockEnd } = lineBounds(value, start, end);
  const block = value.slice(blockStart, blockEnd);

  if (direction === -1) {
    if (blockStart === 0) return;
    const prevLineEnd = blockStart - 1;
    const prevLineStart = prevLineEnd === 0 ? 0 : value.lastIndexOf("\n", prevLineEnd - 1) + 1;
    const prevLine = value.slice(prevLineStart, prevLineEnd);
    const swapped = `${block}\n${prevLine}`;
    const delta = -(prevLine.length + 1);
    replaceRange(swapped, prevLineStart, blockEnd, start + delta, end + delta);
  } else {
    if (blockEnd >= value.length) return;
    const nextLineStart = blockEnd + 1;
    const nextNewline = value.indexOf("\n", nextLineStart);
    const nextLineEnd = nextNewline === -1 ? value.length : nextNewline;
    const nextLine = value.slice(nextLineStart, nextLineEnd);
    const swapped = `${nextLine}\n${block}`;
    const delta = nextLine.length + 1;
    replaceRange(swapped, blockStart, nextLineEnd, start + delta, end + delta);
  }
}

const WRAP_PAIRS: Record<string, string> = {
  "`": "`",
  "*": "*",
  "_": "_",
  "~": "~",
  '"': '"',
  "'": "'",
  "(": ")",
  "[": "]",
  "{": "}",
  "「": "」",
  "（": "）",
  "『": "』",
  "【": "】",
  "$": "$",
};

/**
 * If text is currently selected and the user types an opening pair character,
 * wrap the selected text instead of overwriting it.
 */
export function wrapSelectionWithPair(
  editor: HTMLTextAreaElement,
  key: string,
  replaceRange: ReplaceRangeFn
): boolean {
  const close = WRAP_PAIRS[key];
  if (!close) return false;
  const start = editor.selectionStart;
  const end = editor.selectionEnd;
  if (start === end) return false;

  const selected = editor.value.slice(start, end);
  const wrapped = `${key}${selected}${close}`;
  replaceRange(wrapped, start, end, start + key.length, end + key.length);
  return true;
}

/**
 * 日本語入力の全角括弧は、変換を経て選択範囲を置き換えた後に届く。
 * 置き換わった直後の本文に対して、元の選択文字列を括弧の中に戻す。
 * `start` は選択範囲の先頭、`data` は確定した文字列
 */
export function wrapAfterComposition(
  editor: HTMLTextAreaElement,
  start: number,
  selected: string,
  data: string,
  replaceRange: ReplaceRangeFn
): boolean {
  const open = data.charAt(0);
  const close = WRAP_PAIRS[open];
  if (!selected || !close || (data !== open && data !== open + close)) return false;
  if (editor.value.slice(start, start + data.length) !== data) return false;
  const innerStart = start + open.length;
  replaceRange(`${open}${selected}${close}`, start, start + data.length, innerStart, innerStart + selected.length);
  return true;
}

/**
 * 見出し・コールアウトなどのブロックを挿入するときに、前後の本文と混ざらないよう空行を補う。
 * `block` の前後の改行は取り除いて数え直す
 */
export function padBlockInsertion(value: string, start: number, end: number, block: string): string {
  const before = value.slice(0, start);
  const after = value.slice(end);
  const lead = before.trim() === "" ? (before === "" || before.endsWith("\n") ? "" : "\n") : "\n".repeat(2 - countNewlines(/(?:\n[ \t]*)*$/, before));
  const trail = after.trim() === "" ? (after.startsWith("\n") ? "" : "\n") : "\n".repeat(2 - countNewlines(/^(?:[ \t]*\n)*/, after));
  return `${lead}${block.replace(/^\n+|\n+$/g, "")}${trail}`;
}

/** フロントマターの直後の位置。フロントマターがなければ 0 */
export function frontmatterEnd(value: string): number {
  return /^---\r?\n(?:[^]*?\r?\n)??---[ \t]*(?:\r?\n|$)/.exec(value)?.[0].length ?? 0;
}

/** 挿入する範囲をフロントマターより後ろへずらす（前や中に入ると、講義情報やテーマが無効になるため） */
export function insertionRange(value: string, start: number, end: number): { start: number; end: number } {
  const min = frontmatterEnd(value);
  return { start: Math.max(start, min), end: Math.max(end, min) };
}

function countNewlines(edge: RegExp, text: string): number {
  return Math.min(2, (edge.exec(text)?.[0].match(/\n/g) ?? []).length);
}

export function getCursorLineCol(editor: HTMLTextAreaElement): { line: number; col: number } {
  const before = editor.value.slice(0, editor.selectionStart);
  const lastNl = before.lastIndexOf("\n");
  const line = before.split("\n").length;
  const col = lastNl === -1 ? before.length + 1 : before.length - lastNl;
  return { line, col };
}

const MIRROR_STYLE_PROPS = [
  "fontFamily",
  "fontSize",
  "fontWeight",
  "fontStyle",
  "lineHeight",
  "letterSpacing",
  "wordSpacing",
  "tabSize",
  "textIndent",
  "whiteSpace",
  "overflowWrap",
  "wordBreak",
  "paddingTop",
] as const;

/**
 * テキストエリア内で `offset` の位置が、内容の左上から何 px のところにあるかを測る。
 * 折り返し表示では論理行と表示行がずれるため、同じ幅・書式の非表示要素に前方のテキストを流し込んで測る
 */
function measureOffset(editor: HTMLTextAreaElement, offset: number): { top: number; left: number } | null {
  const cs = window.getComputedStyle(editor);
  const width = editor.clientWidth - parseFloat(cs.paddingLeft) - parseFloat(cs.paddingRight);
  if (!(width > 0)) return null;
  const mirror = document.createElement("div");
  for (const prop of MIRROR_STYLE_PROPS) {
    mirror.style[prop] = cs[prop];
  }
  Object.assign(mirror.style, {
    position: "absolute",
    visibility: "hidden",
    top: "0",
    left: "-99999px",
    boxSizing: "content-box",
    width: `${width}px`,
    paddingLeft: "0",
    paddingRight: "0",
    border: "0",
    overflow: "hidden",
  });
  mirror.textContent = editor.value.slice(0, offset);
  const marker = document.createElement("span");
  marker.textContent = "​";
  mirror.append(marker);
  document.body.append(mirror);
  const position = { top: marker.offsetTop, left: marker.offsetLeft + parseFloat(cs.paddingLeft) };
  mirror.remove();
  return position;
}

function locateOffset(editor: HTMLTextAreaElement, offset: number): { top: number; left: number; lineHeight: number } {
  const lineHeight = parseFloat(window.getComputedStyle(editor).lineHeight) || 21.6;
  const measured = measureOffset(editor, offset);
  if (measured) return { ...measured, lineHeight };
  const line = editor.value.slice(0, offset).split("\n").length - 1;
  return { top: line * lineHeight, left: 0, lineHeight };
}

/** 折り返さない設定では、横方向にも見える位置までスクロールする */
function scrollHorizontallyTo(editor: HTMLTextAreaElement, left: number, lineHeight: number): void {
  if (editor.scrollWidth <= editor.clientWidth) return;
  if (left < editor.scrollLeft + lineHeight || left > editor.scrollLeft + editor.clientWidth - lineHeight * 2) {
    editor.scrollLeft = Math.max(0, left - editor.clientWidth * 0.5);
  }
}

export function scrollEditorToOffset(editor: HTMLTextAreaElement, offset: number): void {
  const { top, left, lineHeight } = locateOffset(editor, offset);
  editor.scrollTop = Math.max(0, top - editor.clientHeight * 0.35);
  scrollHorizontallyTo(editor, left, lineHeight);
  editor.dispatchEvent(new Event("scroll"));
}

/**
 * `offset` の行が表示範囲の外にあるときだけスクロールする。
 * `nearest` は見える位置までの最小限の移動、既定は前後の行も見える位置への移動
 */
export function revealEditorOffset(editor: HTMLTextAreaElement, offset: number, opts: { nearest?: boolean } = {}): void {
  const { top, left, lineHeight } = locateOffset(editor, offset);
  const above = top < editor.scrollTop;
  const below = top + lineHeight > editor.scrollTop + editor.clientHeight;
  if (above || below) {
    if (!opts.nearest) return scrollEditorToOffset(editor, offset);
    editor.scrollTop = above ? top - lineHeight : top + lineHeight * 2 - editor.clientHeight;
  }
  scrollHorizontallyTo(editor, left, lineHeight);
  editor.dispatchEvent(new Event("scroll"));
}

/** 指定行の先頭へカーソルを移す。移動した行の範囲を返す（そのまま入力しても行が消えないよう、選択はしない） */
export function jumpToLine(editor: HTMLTextAreaElement, targetLine: number): { start: number; end: number } {
  const lines = editor.value.split("\n");
  const clamped = Math.min(lines.length, Math.max(1, targetLine));
  let offset = 0;
  for (let i = 0; i < clamped - 1; i++) {
    offset += lines[i].length + 1;
  }
  const lineEnd = offset + lines[clamped - 1].length;
  editor.focus({ preventScroll: true });
  editor.setSelectionRange(offset, offset);
  scrollEditorToOffset(editor, offset);
  return { start: offset, end: lineEnd };
}

// ============================================================================
// Inline Find & Replace Controller
// ============================================================================

export interface FindReplaceController {
  openFind: (showReplace?: boolean) => void;
  close: () => void;
  refreshMatches: () => void;
}

interface MatchSpan {
  start: number;
  end: number;
  match: RegExpExecArray;
}

const MAX_SHOWN_MATCHES = 5000;

/** Expands `$1`, `$&`, `$<name>` and so on, the way `String.prototype.replace` does. */
export function expandReplacement(match: RegExpExecArray, template: string): string {
  return template.replace(/\$(?:([$&`'])|(\d{1,2})|<([^>]*)>)/g, (whole, symbol, digits, name) => {
    if (symbol === "$") return "$";
    if (symbol === "&") return match[0];
    if (symbol === "`") return match.input.slice(0, match.index);
    if (symbol === "'") return match.input.slice(match.index + match[0].length);
    if (name !== undefined) return match.groups ? (match.groups[name] ?? "") : whole;
    const two = Number(digits);
    if (two >= 1 && two < match.length) return match[two] ?? "";
    const one = Number(String(digits)[0]);
    if (String(digits).length === 2 && one >= 1 && one < match.length) return (match[one] ?? "") + digits[1];
    return whole;
  });
}

/** Builds the search pattern, or null when `query` is empty or not a valid expression. */
export function buildSearchRegex(query: string, opts: { useRegex: boolean; caseSensitive: boolean }): RegExp | null {
  if (!query) return null;
  const flags = `g${opts.caseSensitive ? "" : "i"}${opts.useRegex ? "m" : ""}`;
  const source = opts.useRegex ? query : query.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  // `\p{…}` や絵文字を正しく扱えるよう u フラグを優先し、使えない書き方の式だけ従来の解釈にする
  for (const mode of ["u", ""]) {
    try {
      return new RegExp(source, flags + mode);
    } catch {
      // 次の解釈を試す
    }
  }
  return null;
}

/** Every match in `text`. Zero-length matches (`^`, `$`, lookarounds) count too. */
export function* iterateMatches(regex: RegExp, text: string): Generator<RegExpExecArray> {
  regex.lastIndex = 0;
  let m: RegExpExecArray | null;
  while ((m = regex.exec(text)) !== null) {
    yield m;
    // 絵文字などのサロゲートペアの途中から探し直すと、同じ位置に一致し続ける
    if (m[0].length === 0) regex.lastIndex += (text.codePointAt(m.index) ?? 0) > 0xffff ? 2 : 1;
  }
}

/** Replaces every match, evaluating the pattern against the whole text so that `^` and lookarounds work. */
export function replaceAllMatches(
  text: string,
  regex: RegExp,
  template: string,
  useRegex: boolean
): { text: string; count: number } {
  let out = "";
  let pos = 0;
  let count = 0;
  for (const m of iterateMatches(regex, text)) {
    out += text.slice(pos, m.index) + (useRegex ? expandReplacement(m, template) : template);
    pos = m.index + m[0].length;
    count += 1;
  }
  return { text: out + text.slice(pos), count };
}

export function setupFindReplaceBar(
  editor: HTMLTextAreaElement,
  replaceRange: ReplaceRangeFn,
  onStatus: (msg: string) => void,
  marks: EditorMarksController
): FindReplaceController {
  const elBar = document.getElementById("find-replace-bar") as HTMLElement;
  const elFindInput = document.getElementById("find-input") as HTMLInputElement;
  const elReplaceRow = document.getElementById("replace-row") as HTMLDivElement;
  const elReplaceInput = document.getElementById("replace-input") as HTMLInputElement;
  const elMatchCount = document.getElementById("find-match-count") as HTMLSpanElement;
  const btnCase = document.getElementById("btn-find-case") as HTMLButtonElement;
  const btnRegex = document.getElementById("btn-find-regex") as HTMLButtonElement;
  const btnPrev = document.getElementById("btn-find-prev") as HTMLButtonElement;
  const btnNext = document.getElementById("btn-find-next") as HTMLButtonElement;
  const btnToggleReplace = document.getElementById("btn-toggle-replace") as HTMLButtonElement;
  const btnClose = document.getElementById("btn-find-close") as HTMLButtonElement;
  const btnReplaceOne = document.getElementById("btn-replace-one") as HTMLButtonElement;
  const btnReplaceAll = document.getElementById("btn-replace-all") as HTMLButtonElement;

  let caseSensitive = false;
  let useRegex = false;
  let matches: MatchSpan[] = [];
  let currentMatchIdx = -1;

  const isBusyWithIme = (e: KeyboardEvent): boolean => e.isComposing || e.keyCode === 229;

  /** 件数の表示と、本文上の一致箇所の強調を更新する */
  function showMatches(): void {
    const total = matches.length >= MAX_SHOWN_MATCHES ? `${matches.length}+` : String(matches.length);
    elMatchCount.textContent = matches.length === 0 ? "0 / 0" : `${currentMatchIdx + 1} / ${total}`;
    marks.setMatches(elBar.hidden ? [] : matches, currentMatchIdx);
  }

  function computeMatches(): void {
    const query = elFindInput.value;
    matches = [];
    elFindInput.classList.remove("invalid");

    const regex = buildSearchRegex(query, { useRegex, caseSensitive });
    if (!regex) {
      currentMatchIdx = -1;
      showMatches();
      if (query) {
        elFindInput.classList.add("invalid");
        elMatchCount.textContent = "正規表現エラー";
      }
      return;
    }

    for (const match of iterateMatches(regex, editor.value)) {
      matches.push({ start: match.index, end: match.index + match[0].length, match });
      if (matches.length >= MAX_SHOWN_MATCHES) break;
    }

    if (matches.length === 0) {
      currentMatchIdx = -1;
    } else if (currentMatchIdx < 0 || currentMatchIdx >= matches.length) {
      const cursor = editor.selectionStart;
      const nextIdx = matches.findIndex((s) => s.start >= cursor);
      currentMatchIdx = nextIdx === -1 ? 0 : nextIdx;
    }
    showMatches();
  }

  function selectMatch(idx: number): void {
    if (matches.length === 0) return;
    currentMatchIdx = ((idx % matches.length) + matches.length) % matches.length;
    const span = matches[currentMatchIdx];
    editor.setSelectionRange(span.start, span.end);
    scrollEditorToOffset(editor, span.start);
    showMatches();
  }

  function findNext(): void {
    computeMatches();
    if (matches.length === 0) return;
    const { selectionStart, selectionEnd } = editor;
    const nextIdx = matches.findIndex(
      (s) => s.start >= selectionEnd && !(s.start === selectionStart && s.end === selectionEnd)
    );
    selectMatch(nextIdx === -1 ? 0 : nextIdx);
  }

  function findPrev(): void {
    computeMatches();
    if (matches.length === 0) return;
    const cursor = editor.selectionStart;
    let prevIdx = -1;
    for (let i = matches.length - 1; i >= 0; i--) {
      if (matches[i].start < cursor) {
        prevIdx = i;
        break;
      }
    }
    selectMatch(prevIdx === -1 ? matches.length - 1 : prevIdx);
  }

  function replaceCurrent(): void {
    computeMatches();
    if (matches.length === 0) return;

    // Check if current editor selection already matches one of the spans
    const selStart = editor.selectionStart;
    const selEnd = editor.selectionEnd;
    const targetIdx = matches.findIndex((s) => s.start === selStart && s.end === selEnd);
    if (targetIdx === -1) {
      selectMatch(currentMatchIdx >= 0 ? currentMatchIdx : 0);
      return;
    }

    const span = matches[targetIdx];
    const replacement = useRegex ? expandReplacement(span.match, elReplaceInput.value) : elReplaceInput.value;
    const next = span.start + replacement.length;
    replaceRange(replacement, span.start, span.end, next, next);
    computeMatches();
    // 置換後の文字列の中にある一致を選び直さないよう、その後ろから探す
    const nextIdx = matches.findIndex((s) => s.start >= next && !(s.start === s.end && s.start === next));
    selectMatch(nextIdx === -1 ? 0 : nextIdx);
  }

  function replaceAll(): void {
    const regex = buildSearchRegex(elFindInput.value, { useRegex, caseSensitive });
    if (!regex) return;

    const original = editor.value;
    const { text: replaced, count } = replaceAllMatches(original, regex, elReplaceInput.value, useRegex);

    if (count === 0) {
      onStatus("置換対象が見つかりませんでした");
      return;
    }

    const cursor = Math.min(editor.selectionStart, replaced.length);
    replaceRange(replaced, 0, original.length, cursor, cursor);
    computeMatches();
    onStatus(`${count} 件を置換しました (Cmd+Z / Ctrl+Z で元に戻せます)`);
    elFindInput.focus();
  }

  function openFind(showReplace = false): void {
    elBar.hidden = false;
    elReplaceRow.hidden = !showReplace;
    btnToggleReplace.setAttribute("aria-expanded", String(showReplace));

    // Pre-fill with current single-line selection if available
    // （選択範囲が今の検索語に一致した箇所なら、入力済みの検索語や正規表現を残す）
    const { selectionStart, selectionEnd } = editor;
    const selected = editor.value.slice(selectionStart, selectionEnd);
    computeMatches();
    const isOwnMatch = matches.some((s) => s.start === selectionStart && s.end === selectionEnd);
    if (selected && !isOwnMatch && !selected.includes("\n") && selected.length <= 120) {
      elFindInput.value = selected;
    }

    currentMatchIdx = -1;
    computeMatches();
    if (showReplace && elFindInput.value) {
      elReplaceInput.focus();
      elReplaceInput.select();
    } else {
      elFindInput.focus();
      elFindInput.select();
    }
  }

  function close(): void {
    elBar.hidden = true;
    marks.setMatches([], -1);
    editor.focus({ preventScroll: true });
  }

  // Event bindings
  elFindInput.addEventListener("input", () => {
    currentMatchIdx = -1;
    computeMatches();
    if (matches.length > 0) {
      selectMatch(currentMatchIdx);
    }
  });

  // IME-safe Enter handling in Find input (`isComposing || keyCode === 229`)
  elFindInput.addEventListener("keydown", (e) => {
    if (isBusyWithIme(e)) return;
    if (e.key === "Escape") {
      e.preventDefault();
      close();
      return;
    }
    if (e.key === "Enter") {
      e.preventDefault();
      if (e.shiftKey) {
        findPrev();
      } else {
        findNext();
      }
    }
  });

  elReplaceInput.addEventListener("keydown", (e) => {
    if (isBusyWithIme(e)) return;
    if (e.key === "Escape") {
      e.preventDefault();
      close();
      return;
    }
    if (e.key === "Enter") {
      e.preventDefault();
      replaceCurrent();
    }
  });

  btnCase.addEventListener("click", () => {
    caseSensitive = !caseSensitive;
    btnCase.setAttribute("aria-pressed", String(caseSensitive));
    currentMatchIdx = -1;
    computeMatches();
  });

  btnRegex.addEventListener("click", () => {
    useRegex = !useRegex;
    btnRegex.setAttribute("aria-pressed", String(useRegex));
    currentMatchIdx = -1;
    computeMatches();
  });

  btnNext.addEventListener("click", () => findNext());
  btnPrev.addEventListener("click", () => findPrev());
  btnToggleReplace.addEventListener("click", () => {
    const nextShow = elReplaceRow.hidden;
    elReplaceRow.hidden = !nextShow;
    btnToggleReplace.setAttribute("aria-expanded", String(nextShow));
    if (nextShow) {
      elReplaceInput.focus();
    }
  });
  btnClose.addEventListener("click", () => close());
  btnReplaceOne.addEventListener("click", () => replaceCurrent());
  btnReplaceAll.addEventListener("click", () => replaceAll());

  return {
    openFind,
    close,
    refreshMatches: () => {
      if (!elBar.hidden) computeMatches();
    },
  };
}
