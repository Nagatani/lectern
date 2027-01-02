/** プレビューの要素と、原稿の位置の対応づけ（見出し・スライドの区切り・本文の文字を手がかりにする） */

export interface ScrollAnchor {
  /** エディタの中での位置（px） */
  editor: number;
  /** 対応するプレビューの中での位置（px） */
  preview: number;
}

/** 記号や空白の違いを無視して比べるための文字列 */
export function comparableText(text: string): string {
  return text.normalize("NFKC").toLowerCase().replace(/[^\p{L}\p{N}]/gu, "");
}

/** 原稿の見出しとプレビューの見出しを、順番を保って対応させる。[原稿の番号, プレビューの番号] の組を返す */
export function matchHeadings(source: string[], rendered: string[]): Array<[number, number]> {
  const a = source.map(comparableText);
  const b = rendered.map(comparableText);
  // lengths[i][j]: a[i..] と b[j..] で対応できる最大の組数
  const lengths = Array.from({ length: a.length + 1 }, () => new Uint32Array(b.length + 1));
  for (let i = a.length - 1; i >= 0; i--) {
    for (let j = b.length - 1; j >= 0; j--) {
      lengths[i][j] =
        a[i] && a[i] === b[j] ? lengths[i + 1][j + 1] + 1 : Math.max(lengths[i + 1][j], lengths[i][j + 1]);
    }
  }
  const pairs: Array<[number, number]> = [];
  for (let i = 0, j = 0; i < a.length && j < b.length; ) {
    if (a[i] && a[i] === b[j]) pairs.push([i++, j++]);
    else if (lengths[i + 1][j] >= lengths[i][j + 1]) i++;
    else j++;
  }
  return pairs;
}

/** 対応する位置の間を比例で補って、一方のスクロール位置をもう一方の位置に直す */
export function mapScroll(
  from: "editor" | "preview",
  top: number,
  max: { editor: number; preview: number },
  anchors: ScrollAnchor[] = []
): number {
  const to = from === "editor" ? "preview" : "editor";
  if (max[from] <= 0 || max[to] <= 0) return 0;
  let low: ScrollAnchor = { editor: 0, preview: 0 };
  let high: ScrollAnchor = max;
  for (const anchor of anchors) {
    // 端まで送っても上端に来ない見出しは、手がかりにできない
    if (anchor.editor <= low.editor || anchor.preview <= low.preview) continue;
    if (anchor.editor >= max.editor || anchor.preview >= max.preview) break;
    if (anchor[from] > top) {
      high = anchor;
      break;
    }
    low = anchor;
  }
  const ratio = Math.min(1, Math.max(0, (top - low[from]) / (high[from] - low[from])));
  return Math.round(low[to] + ratio * (high[to] - low[to]));
}

/** プレビューのある段落の文字が書かれている原稿の行の先頭を、`from`〜`to` の範囲から探す */
export function findTextOffset(markdown: string, text: string, from: number, to: number): number | null {
  const wanted = comparableText(text);
  if (!wanted) return null;
  let partial: number | null = null;
  for (let start = from; start < to; ) {
    const newline = markdown.indexOf("\n", start);
    const end = newline < 0 ? markdown.length : newline;
    // リンク先の URL は画面に出ないので除く
    const line = comparableText(markdown.slice(start, end).replace(/\]\([^)]*\)/g, "]"));
    if (line) {
      if (line === wanted || (line.length >= 4 && wanted.startsWith(line))) return start;
      if (partial === null && line.includes(wanted.slice(0, 12))) partial = start;
    }
    start = end + 1;
  }
  return partial;
}
