/**
 * Pure text edits behind the 挿入 and 書式 menus and the smart paste.
 * Each function returns the replacement to apply, so that the caller can record it in the undo history.
 */

import { scanLineKinds } from "./block-scan.ts";
import { frontmatterEnd, insertionRange, lineBounds, padBlockInsertion } from "./editor-features.ts";

export interface TextEdit {
  text: string;
  start: number;
  end: number;
  selStart: number;
  selEnd: number;
}

// ============================================================================
// 挿入メニューの雛形
// ============================================================================

/** 雛形の「前・書き換える箇所・後」。書き換える箇所は、挿入した後に選択された状態になる */
type Parts = [before: string, focus: string, after: string];

interface Snippet {
  /** 選択範囲がないときの雛形 */
  empty: Parts;
  /** 選択範囲を囲む形。省略すると、選択範囲を残してその後ろに挿入する */
  wrap?: (selected: string) => Parts;
  /** 囲むときに、選択範囲を行全体に広げる */
  wholeLines?: boolean;
  /** 段落の中に、そのまま挿入する */
  inline?: boolean;
}

const quoteLines = (text: string): string => text.split("\n").map((l) => (l ? `> ${l}` : ">")).join("\n");

function callout(kind: string): Snippet {
  return {
    empty: [`> [!${kind}]\n> `, "ここに内容を書きます", ""],
    wrap: (s) => [`> [!${kind}]\n`, quoteLines(s), ""],
    wholeLines: true,
  };
}

/** 選択範囲に含まれる ``` より長い囲みにする */
function fenceFor(text: string): string {
  const longest = Math.max(2, ...(text.match(/`{3,}/g) ?? []).map((m) => m.length));
  return "`".repeat(longest + 1);
}

const directive = (comment: string): Snippet => ({ empty: [`<!-- ${comment} -->`, "", ""] });

const COLUMNS_END = "\n\n</div>\n<div>\n\n右の内容\n\n</div>\n</div>";
const COLUMNS_START = '<div class="lecture-columns">\n<div>\n\n';

export const SNIPPETS: Readonly<Record<string, Snippet>> = {
  "slide-break": { empty: ["---\n\n# ", "スライドのタイトル", ""] },
  "math-block": { empty: ["$$\n", "E = mc^2", "\n$$"], wrap: (s) => ["$$\n", s, "\n$$"] },
  "math-inline": { empty: ["$", "x^2", "$"], wrap: (s) => ["$", s, "$"], inline: true },
  "code-block": {
    empty: ["```", "python", "\n\n```"],
    wrap: (s) => [fenceFor(s), "", `\n${s}\n${fenceFor(s)}`],
    wholeLines: true,
  },
  mermaid: { empty: ['```mermaid\nflowchart LR\n    A["', "開始", '"] --> B["終了"]\n```'] },
  table: { empty: ["| ", "項目", " | 内容 |\n| --- | --- |\n| 1 | 説明 |"] },
  "callout-note": callout("NOTE"),
  "callout-tip": callout("TIP"),
  "callout-important": callout("IMPORTANT"),
  "callout-warning": callout("WARNING"),
  "callout-caution": callout("CAUTION"),
  "two-column": {
    empty: [COLUMNS_START, "左の内容", COLUMNS_END],
    wrap: (s) => [COLUMNS_START, s, COLUMNS_END],
    wholeLines: true,
  },
  "speaker-note": {
    empty: ["<!-- note: ", "ここに話す内容を書きます", " -->"],
    wrap: (s) => ["<!-- note: ", s, " -->"],
    wholeLines: true,
  },
  "column-break": directive("column"),
  "page-break": directive("pagebreak"),
  "layout-cover": directive("layout: cover"),
  "layout-section": directive("layout: section"),
  "layout-center": directive("layout: center"),
  "layout-quote": directive("layout: quote"),
  "layout-fact": directive("layout: fact"),
};

/** 前後に空行を補って、選択範囲の後ろ（選択がなければカーソル位置）に挿入する */
export function insertBlockAfter(value: string, start: number, end: number, parts: Parts | string): TextEdit {
  const [before, focus, after] = typeof parts === "string" ? [parts, "", ""] : parts;
  // 選択範囲の途中で段落を分けないよう、選択した最後の行の後ろに入れる
  const at = start === end ? end : lineBounds(value, start, end).blockEnd;
  const range = insertionRange(value, at, at);
  return padded(value, range.start, range.end, [before, focus, after]);
}

function padded(value: string, start: number, end: number, [before, focus, after]: Parts): TextEdit {
  const text = padBlockInsertion(value, start, end, before + focus + after);
  const lead = /^\n*/.exec(text)![0].length;
  const selStart = focus || after ? start + lead + before.length : start + text.length;
  return { text, start, end, selStart, selEnd: selStart + focus.length };
}

/** 雛形を挿入する。文字を選択していれば、消さずに雛形の中へ入れる */
export function applySnippet(value: string, start: number, end: number, snippet: Snippet): TextEdit {
  const selected = value.slice(start, end);
  const isComment = snippet.empty[0].startsWith("<!--");
  const wraps = snippet.wrap && selected.trim() !== "" && !(isComment && /<!--|--!?>/.test(selected));
  if (!wraps) {
    if (snippet.inline) {
      const at = insertionRange(value, end, end).start;
      const gap = at > 0 && at === frontmatterEnd(value) && value[at - 1] !== "\n" ? "\n" : "";
      const [before, focus, after] = snippet.empty;
      const selStart = at + gap.length + before.length;
      return { text: gap + before + focus + after, start: at, end: at, selStart, selEnd: selStart + focus.length };
    }
    return insertBlockAfter(value, start, end, snippet.empty);
  }
  let from = start;
  let to = end;
  if (snippet.wholeLines) ({ blockStart: from, blockEnd: to } = lineBounds(value, start, end));
  ({ start: from, end: to } = insertionRange(value, from, to));
  const raw = value.slice(from, to);
  if (snippet.inline) {
    const lead = raw.length - raw.trimStart().length;
    const body = raw.trim();
    const [before, focus, after] = snippet.wrap!(body);
    const at = from + lead;
    const selStart = at + before.length;
    return { text: before + focus + after, start: at, end: at + body.length, selStart, selEnd: selStart + focus.length };
  }
  return padded(value, from, to, snippet.wrap!(raw.replace(/^(?:[ \t]*\n)+|\s+$/g, "")));
}

// ============================================================================
// 太字・斜体・コード・取り消し線・リンク
// ============================================================================

export type InlineFormat = "bold" | "italic" | "code" | "strike";

const MARKS: Record<InlineFormat, string> = { bold: "**", italic: "*", code: "`", strike: "~~" };

const runBefore = (s: string, ch: string): number => s.length - s.replace(new RegExp(`\\${ch}+$`), "").length;
const runAfter = (s: string, ch: string): number => s.length - s.replace(new RegExp(`^\\${ch}+`), "").length;

/** 両側に `left` / `right` 個の記号が並んでいるとき、その書式が付いているか（`***` は太字と斜体の両方） */
function hasFormat(format: InlineFormat, left: number, right: number): boolean {
  const n = Math.min(left, right);
  if (format === "italic") return n === 1 || n === 3;
  return n >= MARKS[format].length;
}

/** 書式を付ける。すでに付いていれば外す */
export function toggleInline(value: string, start: number, end: number, format: InlineFormat): TextEdit {
  const mark = MARKS[format];
  const ch = mark[0];
  const len = mark.length;
  const raw = value.slice(start, end);
  const text = raw.trim();
  const from = text ? start + raw.indexOf(text) : start;
  const to = text ? from + text.length : end;

  const inner = Math.min(runAfter(text, ch), runBefore(text, ch));
  if (text.length > inner * 2 && hasFormat(format, inner, inner)) {
    const plain = text.slice(len, -len);
    return { text: plain, start: from, end: to, selStart: from, selEnd: from + plain.length };
  }
  if (hasFormat(format, runBefore(value.slice(0, from), ch), runAfter(value.slice(to), ch))) {
    return { text, start: from - len, end: to + len, selStart: from - len, selEnd: from - len + text.length };
  }
  return { text: mark + text + mark, start: from, end: to, selStart: from + len, selEnd: from + len + text.length };
}

const URL_RE = /^https?:\/\/[^\s<>"]+$/i;

const linkTarget = (url: string): string => url.replace(/[()]/g, (c) => (c === "(" ? "%28" : "%29"));

/** 選択した文字をリンクにする。次に入力する箇所（リンク先か、リンクの文字）を選択する */
export function makeLink(value: string, start: number, end: number): TextEdit {
  const selected = value.slice(start, end).trim();
  const from = selected ? start + value.slice(start, end).indexOf(selected) : start;
  const to = from + selected.length;
  if (URL_RE.test(selected)) {
    const label = "リンクの文字";
    return { text: `[${label}](${linkTarget(selected)})`, start: from, end: to, selStart: from + 1, selEnd: from + 1 + label.length };
  }
  const label = selected || "リンクの文字";
  const url = "https://";
  const at = from + label.length + 3;
  return { text: `[${label}](${url})`, start: from, end: to, selStart: at, selEnd: at + url.length };
}

// ============================================================================
// 貼り付け
// ============================================================================

/** その位置がコードブロックの中か */
export function isInCode(value: string, offset: number): boolean {
  const from = frontmatterEnd(value);
  if (offset < from) return false;
  const lines = value.slice(from).split("\n");
  const line = value.slice(from, offset).split("\n").length - 1;
  return scanLineKinds(lines)[line] === "code";
}

/** 文字を選択して URL を貼り付けたときのリンク。対象でなければ null */
export function linkFromPaste(value: string, start: number, end: number, pasted: string): TextEdit | null {
  const url = pasted.trim();
  const selected = value.slice(start, end);
  if (!URL_RE.test(url) || !selected.trim() || /[\n[\]]/.test(selected) || URL_RE.test(selected.trim())) return null;
  // リンク先や属性の値を書き換えているときは、そのまま置き換える
  if (/[("'<=]$/.test(value.slice(0, start)) || isInCode(value, start) || start < frontmatterEnd(value)) return null;
  const text = `[${selected}](${linkTarget(url)})`;
  return { text, start, end, selStart: start + text.length, selEnd: start + text.length };
}

/** タブ区切りの文字を行とセルに分ける。改行やタブを含むセルは "..." で囲まれている */
function parseTsv(text: string): string[][] {
  const rows: string[][] = [];
  let row: string[] = [];
  let i = 0;
  const src = text.replace(/\r\n?/g, "\n").replace(/\n+$/, "");
  while (i <= src.length) {
    let cell = "";
    const quoted = /^"((?:[^"]|"")*)"(?=[\t\n]|$)/.exec(src.slice(i));
    if (quoted) {
      cell = quoted[1].replace(/""/g, '"');
      i += quoted[0].length;
    } else {
      const stop = src.slice(i).search(/[\t\n]/);
      cell = stop < 0 ? src.slice(i) : src.slice(i, i + stop);
      i += cell.length;
    }
    row.push(cell);
    if (src[i] !== "\t") {
      rows.push(row);
      row = [];
    }
    i += 1;
  }
  return rows;
}

/** 表計算ソフトなどからコピーした表を Markdown の表にする。2 行 2 列に満たなければ null */
export function tableFromPaste(plain: string, html: string): string | null {
  if (!/<table[\s>]/i.test(html) || !plain.includes("\t")) return null;
  const rows = parseTsv(plain);
  const width = Math.max(...rows.map((r) => r.length));
  if (rows.length < 2 || width < 2) return null;
  const line = (cells: string[]): string =>
    `| ${Array.from({ length: width }, (_, i) =>
      (cells[i] ?? "").trim().replace(/\\?\|/g, "\\|").replace(/\n/g, "<br>")
    ).join(" | ")} |`;
  return [line(rows[0]), `|${" --- |".repeat(width)}`, ...rows.slice(1).map(line)].join("\n");
}
