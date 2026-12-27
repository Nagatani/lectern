/**
 * Marks drawn behind the editor text: search matches and a short flash on the line jumped to.
 * The textarea only shows its selection while focused, so matches need a layer of their own.
 */

export interface MarkSpan {
  start: number;
  end: number;
}

export interface EditorMarksController {
  setMatches: (spans: readonly MarkSpan[], current: number) => void;
  /** Highlights a range for a moment. */
  flash: (start: number, end: number) => void;
  syncScroll: () => void;
}

function escapeHtml(text: string): string {
  return text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
}

/** `spans` must be sorted and must not overlap. */
export function buildMarksHtml(text: string, spans: readonly MarkSpan[], current: number, markClass: string): string {
  let html = "";
  let pos = 0;
  spans.forEach((span, i) => {
    const cls = i === current ? `${markClass} is-current` : markClass;
    html += `${escapeHtml(text.slice(pos, span.start))}<mark class="${cls}">${escapeHtml(text.slice(span.start, span.end))}</mark>`;
    pos = span.end;
  });
  return `${html}${escapeHtml(text.slice(pos))}\n`;
}

const FLASH_MS = 1200;

export function createEditorMarks(editor: HTMLTextAreaElement, layer: HTMLElement): EditorMarksController {
  let matches: readonly MarkSpan[] = [];
  let currentMatch = -1;
  let flashSpan: MarkSpan | null = null;
  let flashTimer: number | null = null;

  const syncScroll = (): void => {
    layer.scrollTop = editor.scrollTop;
    layer.scrollLeft = editor.scrollLeft;
  };

  const render = (): void => {
    if (matches.length > 0) {
      layer.innerHTML = buildMarksHtml(editor.value, matches, currentMatch, "editor-match");
    } else if (flashSpan) {
      layer.innerHTML = buildMarksHtml(editor.value, [flashSpan], -1, "editor-flash");
    } else {
      layer.textContent = "";
    }
    syncScroll();
  };

  return {
    setMatches(spans, current) {
      if (spans.length === 0 && matches.length === 0) return;
      matches = spans;
      currentMatch = current;
      render();
    },
    flash(start, end) {
      if (flashTimer !== null) window.clearTimeout(flashTimer);
      flashSpan = { start, end };
      render();
      const clear = (): void => {
        editor.removeEventListener("input", clear);
        if (flashTimer !== null) window.clearTimeout(flashTimer);
        flashTimer = null;
        flashSpan = null;
        render();
      };
      editor.addEventListener("input", clear);
      flashTimer = window.setTimeout(clear, FLASH_MS);
    },
    syncScroll,
  };
}
