/**
 * エディタの行番号（ガター）。
 * 右端で折り返す設定では 1 行が複数の表示行になるため、行番号ごとにその行の折り返し後の高さを与えて
 * 本文と位置をそろえる。高さはテキストエリアと同じ幅・書式の非表示要素で測り、行の内容ごとにキャッシュする
 * （入力中は変わった行だけを測る）。
 */

export interface LineGutterController {
  /** 本文・幅・書式の変更を反映する */
  update(): void;
}

/** まだ測っていない行だけを `measure` で測り、各行の高さを返す（キャッシュを更新する） */
export function resolveLineHeights(
  lines: string[],
  cache: Map<string, number>,
  measure: (uncached: string[]) => number[]
): number[] {
  const missing: string[] = [];
  const seen = new Set<string>();
  for (const line of lines) {
    if (!cache.has(line) && !seen.has(line)) {
      seen.add(line);
      missing.push(line);
    }
  }
  if (missing.length > 0) {
    const measured = measure(missing);
    missing.forEach((line, i) => cache.set(line, measured[i]));
  }
  return lines.map((line) => cache.get(line) ?? 0);
}

/** 行番号の HTML。各行の高さ（px）を指定する */
export function buildGutterHtml(heights: number[]): string {
  let html = "";
  for (let i = 0; i < heights.length; i++) {
    html += `<div class="line-number" style="height:${Math.round(heights[i] * 1000) / 1000}px">${i + 1}</div>`;
  }
  return html;
}

const MIRROR_PROPS = [
  "fontFamily",
  "fontSize",
  "fontWeight",
  "fontStyle",
  "fontVariantLigatures",
  "fontFeatureSettings",
  "lineHeight",
  "letterSpacing",
  "wordSpacing",
  "tabSize",
  "textIndent",
  "textTransform",
  "whiteSpace",
  "overflowWrap",
  "wordBreak",
  "lineBreak",
] as const;

/** キャッシュが大きくなりすぎたら捨てる（長時間の編集で古い行が溜まるため） */
const MAX_CACHE_ENTRIES = 20000;

export function createLineGutter(editor: HTMLTextAreaElement, gutter: HTMLElement): LineGutterController {
  const cache = new Map<string, number>();
  let cacheSignature = "";
  let renderedKey = "";
  let mirror: HTMLDivElement | null = null;

  function ensureMirror(cs: CSSStyleDeclaration, width: number): HTMLDivElement {
    if (!mirror) {
      mirror = document.createElement("div");
      mirror.setAttribute("aria-hidden", "true");
      Object.assign(mirror.style, {
        position: "absolute",
        top: "0",
        left: "-99999px",
        visibility: "hidden",
        pointerEvents: "none",
        boxSizing: "content-box",
        padding: "0",
        border: "0",
        margin: "0",
        overflow: "hidden",
      });
      document.body.append(mirror);
    }
    for (const prop of MIRROR_PROPS) {
      mirror.style[prop] = cs[prop];
    }
    mirror.style.width = `${width}px`;
    return mirror;
  }

  function measureLines(cs: CSSStyleDeclaration, width: number, lines: string[]): number[] {
    const box = ensureMirror(cs, width);
    const fragment = document.createDocumentFragment();
    const rows = lines.map((line) => {
      const row = document.createElement("div");
      // 空行も 1 行分の高さを持たせる（ゼロ幅スペースは折り返しに影響しない）
      row.textContent = line === "" ? "​" : line;
      fragment.append(row);
      return row;
    });
    box.replaceChildren(fragment);
    const heights = rows.map((row) => row.getBoundingClientRect().height);
    box.replaceChildren();
    return heights;
  }

  function update(): void {
    const lines = editor.value.split("\n");
    const cs = window.getComputedStyle(editor);
    const width = editor.clientWidth - parseFloat(cs.paddingLeft) - parseFloat(cs.paddingRight);
    const wraps = cs.whiteSpace !== "pre" && cs.whiteSpace !== "nowrap";

    let heights: number[];
    if (!wraps || !(width > 0)) {
      // 折り返さない（または非表示で幅が測れない）ときは全行 1 行分
      const lineHeight = parseFloat(cs.lineHeight) || parseFloat(cs.fontSize) * 1.6 || 21.6;
      heights = lines.map(() => lineHeight);
    } else {
      const signature = [width, ...MIRROR_PROPS.map((p) => cs[p])].join("|");
      if (signature !== cacheSignature || cache.size > MAX_CACHE_ENTRIES) {
        cache.clear();
        cacheSignature = signature;
      }
      heights = resolveLineHeights(lines, cache, (missing) => measureLines(cs, width, missing));
    }

    const key = heights.join(",");
    if (key === renderedKey) return;
    renderedKey = key;
    const scrollTop = editor.scrollTop;
    gutter.innerHTML = buildGutterHtml(heights);
    gutter.scrollTop = scrollTop;
  }

  // 幅が変わる（ウィンドウやペインのリサイズ、スクロールバーの出入り）と折り返し位置が変わる
  let lastWidth = editor.clientWidth;
  let frame = 0;
  const scheduleUpdate = () => {
    if (frame) return;
    frame = requestAnimationFrame(() => {
      frame = 0;
      update();
    });
  };
  new ResizeObserver(() => {
    if (editor.clientWidth !== lastWidth) {
      lastWidth = editor.clientWidth;
      scheduleUpdate();
    }
  }).observe(editor);
  // Web フォントの読み込み完了で文字幅が変わる
  void document.fonts?.ready.then(scheduleUpdate);

  return { update };
}
