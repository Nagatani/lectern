/**
 * 配布資料（ハンドアウト）PDF のレイアウト計算と本文 HTML の組み立て。
 * スライド（1120×630px）を縮小して 1 ページに 1/2/4/6 枚並べ、横または下にメモ欄（罫線 / スピーカーノート）を付ける。
 * 寸法はすべて mm で計算し、インラインスタイルとして書き出す（PDF はヘッドレス Chromium で印刷される）。
 */

export type HandoutPerPage = 1 | 2 | 4 | 6;
export type HandoutNotes = "lines" | "speaker" | "none";
export type HandoutPaper = "a4" | "b5" | "letter";
export type HandoutOrientation = "portrait" | "landscape";

export interface HandoutOptions {
  perPage: HandoutPerPage;
  notes: HandoutNotes;
  paper: HandoutPaper;
  orientation: HandoutOrientation;
}

export const DEFAULT_HANDOUT_OPTIONS: HandoutOptions = {
  perPage: 4,
  notes: "lines",
  paper: "a4",
  orientation: "portrait",
};

export const HANDOUT_OPTIONS_STORAGE_KEY = "lectern-handout-options";

/** 用紙サイズ（縦向きの幅 × 高さ, mm）。B5 は日本で一般的な JIS B5 */
export const PAPER_SIZES_MM: Record<HandoutPaper, [number, number]> = {
  a4: [210, 297],
  b5: [182, 257],
  letter: [215.9, 279.4],
};

export const PAPER_LABELS: Record<HandoutPaper, string> = {
  a4: "A4",
  b5: "B5 (JIS)",
  letter: "Letter",
};

/** スライド本来の大きさ（px） */
export const SLIDE_WIDTH_PX = 1120;
export const SLIDE_HEIGHT_PX = 630;
const PX_PER_MM = 96 / 25.4;

const PAGE_MARGIN_MM = 10;
const HEADER_HEIGHT_MM = 7;
const GAP_MM = 5;
/** スライドの枠線の太さと、スライドとメモ欄の間隔（page-handout.css と同じ値） */
const FRAME_BORDER_MM = 0.3;
const NOTES_GAP_MM = 4;

export function parseHandoutOptions(raw: string | null): HandoutOptions {
  const d = DEFAULT_HANDOUT_OPTIONS;
  try {
    const o = raw ? (JSON.parse(raw) as Record<string, unknown>) : {};
    return {
      perPage: [1, 2, 4, 6].includes(o.perPage as number) ? (o.perPage as HandoutPerPage) : d.perPage,
      notes: o.notes === "lines" || o.notes === "speaker" || o.notes === "none" ? o.notes : d.notes,
      paper: o.paper === "a4" || o.paper === "b5" || o.paper === "letter" ? o.paper : d.paper,
      orientation: o.orientation === "portrait" || o.orientation === "landscape" ? o.orientation : d.orientation,
    };
  } catch {
    return { ...d };
  }
}

export interface HandoutLayout {
  pageWidthMm: number;
  pageHeightMm: number;
  marginMm: number;
  headerHeightMm: number;
  gapMm: number;
  cols: number;
  rows: number;
  /** メモ欄をスライドの右に置くか（false なら下） */
  notesBeside: boolean;
  slideWidthMm: number;
  slideHeightMm: number;
  /** スライド（1120px 幅）に掛ける縮小率 */
  scale: number;
  /** メモ欄の大きさ（枠線と内側の余白を含む。メモ欄なしなら 0） */
  notesWidthMm: number;
  notesHeightMm: number;
}

function gridFor(opts: HandoutOptions): [number, number] {
  const landscape = opts.orientation === "landscape";
  if (opts.notes === "none") {
    switch (opts.perPage) {
      case 1:
        return [1, 1];
      case 2:
        return landscape ? [2, 1] : [1, 2];
      case 4:
        return [2, 2];
      case 6:
        return landscape ? [3, 2] : [2, 3];
    }
  }
  // メモ欄あり：各スライドの横（または下）にメモ欄を取るため、縦に並べる
  if (!landscape) return [1, opts.perPage];
  return opts.perPage >= 4 ? [2, opts.perPage / 2] : [1, opts.perPage];
}

export function computeHandoutLayout(opts: HandoutOptions): HandoutLayout {
  const [w, h] = PAPER_SIZES_MM[opts.paper];
  const pageWidthMm = opts.orientation === "landscape" ? h : w;
  const pageHeightMm = opts.orientation === "landscape" ? w : h;
  const [cols, rows] = gridFor(opts);

  const contentW = pageWidthMm - PAGE_MARGIN_MM * 2;
  const contentH = pageHeightMm - PAGE_MARGIN_MM * 2 - HEADER_HEIGHT_MM;
  const cellW = (contentW - GAP_MM * (cols - 1)) / cols;
  const cellH = (contentH - GAP_MM * (rows - 1)) / rows;
  const ratio = SLIDE_WIDTH_PX / SLIDE_HEIGHT_PX;

  let notesBeside = false;
  let slideWidthMm: number;
  if (opts.notes === "none") {
    slideWidthMm = Math.min(cellW, cellH * ratio);
  } else {
    notesBeside = cellW / cellH >= 1.5;
    slideWidthMm = notesBeside
      ? Math.min(cellW * 0.55, cellH * ratio) // 右に 45% 以上のメモ欄
      : Math.min(cellW, cellH * 0.6 * ratio); // 下に 40% 以上のメモ欄
  }
  slideWidthMm = Math.floor(slideWidthMm * 10) / 10;
  const slideHeightMm = Math.floor((slideWidthMm / ratio) * 10) / 10;

  const frameBorder = FRAME_BORDER_MM * 2;
  const hasNotes = opts.notes !== "none";
  return {
    notesWidthMm: !hasNotes ? 0 : notesBeside ? cellW - slideWidthMm - frameBorder - NOTES_GAP_MM : cellW,
    notesHeightMm: !hasNotes ? 0 : notesBeside ? cellH : cellH - slideHeightMm - frameBorder - NOTES_GAP_MM,
    pageWidthMm,
    pageHeightMm,
    marginMm: PAGE_MARGIN_MM,
    headerHeightMm: HEADER_HEIGHT_MM,
    gapMm: GAP_MM,
    cols,
    rows,
    notesBeside,
    slideWidthMm,
    slideHeightMm,
    scale: Math.round(((slideWidthMm * PX_PER_MM) / SLIDE_WIDTH_PX) * 10000) / 10000,
  };
}

export interface HandoutSlide {
  /** `<section class="lecture-slide">` の outerHTML（描画済み） */
  html: string;
  /** スピーカーノート（無ければ空） */
  note: string;
  /** ノートの文字の大きさ（pt）。省略時は page-handout.css の既定 */
  noteFontPt?: number;
}

export const NOTE_FONT_PT = 8.5;
export const NOTE_MIN_FONT_PT = 5.5;

/**
 * ノートが枠に収まる文字の大きさを決める。最小の大きさでも入らなければ、末尾を「…」で省く。
 * `fits` は、その大きさの文章が枠に収まるかを実際に測る関数。
 */
export function fitNote(
  note: string,
  fits: (text: string, fontPt: number) => boolean
): { text: string; fontPt: number; truncated: boolean } {
  for (let fontPt = NOTE_FONT_PT; fontPt >= NOTE_MIN_FONT_PT; fontPt -= 0.5) {
    if (fits(note, fontPt)) return { text: note, fontPt, truncated: false };
  }
  const chars = Array.from(note);
  let low = 0;
  let high = chars.length;
  while (low < high) {
    const mid = Math.ceil((low + high) / 2);
    if (fits(`${chars.slice(0, mid).join("")}…`, NOTE_MIN_FONT_PT)) low = mid;
    else high = mid - 1;
  }
  return { text: `${chars.slice(0, low).join("").trimEnd()}…`, fontPt: NOTE_MIN_FONT_PT, truncated: true };
}

function escapeHtml(s: string): string {
  return s
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

const mm = (n: number) => `${Math.round(n * 100) / 100}mm`;

/** 配布資料の本文 HTML（ページごとの `.handout-page`）を組み立てる */
export function buildHandoutBody(slides: HandoutSlide[], opts: HandoutOptions, title: string): string {
  const layout = computeHandoutLayout(opts);
  const perPage = layout.cols * layout.rows;
  const pageCount = Math.max(1, Math.ceil(slides.length / perPage));
  const pages: string[] = [];

  for (let p = 0; p < pageCount; p++) {
    const items = slides.slice(p * perPage, (p + 1) * perPage).map((slide) => {
      const frame =
        `<div class="handout-slide-frame" style="width:${mm(layout.slideWidthMm)};height:${mm(layout.slideHeightMm)}">` +
        `<div class="handout-slide-scale" style="transform:scale(${layout.scale})">${slide.html}</div></div>`;
      let notes = "";
      if (opts.notes === "lines") {
        notes = `<div class="handout-notes is-lines" aria-label="メモ欄"></div>`;
      } else if (opts.notes === "speaker") {
        notes = `<div class="handout-notes is-speaker"${slide.noteFontPt ? ` style="font-size:${slide.noteFontPt}pt"` : ""}>${escapeHtml(slide.note)}</div>`;
      }
      const placement = opts.notes === "none" ? "" : layout.notesBeside ? " is-beside" : " is-below";
      return `<div class="handout-item${placement}">${frame}${notes}</div>`;
    });

    pages.push(
      `<div class="handout-page" style="width:${mm(layout.pageWidthMm)};height:${mm(layout.pageHeightMm)};padding:${mm(layout.marginMm)}">` +
        `<div class="handout-header" style="height:${mm(layout.headerHeightMm)}"><span class="handout-title">${escapeHtml(title)}</span><span class="handout-page-number">${p + 1} / ${pageCount}</span></div>` +
        `<div class="handout-grid" style="grid-template-columns:repeat(${layout.cols},minmax(0,1fr));grid-template-rows:repeat(${layout.rows},minmax(0,1fr));gap:${mm(layout.gapMm)}">` +
        items.join("") +
        `</div></div>`
    );
  }
  return pages.join("");
}
