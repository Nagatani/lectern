/// <reference types="vite/client" />

import { hasSlideContent, HTML_BLOCK_TAG_RE, scanLineKinds } from "./block-scan.ts";
import { mapScroll, type ScrollAnchor } from "./preview-map.ts";
import { yamlScalar } from "./render-mode.ts";

// Load component styles only in browser/Vite environments so pure helpers
// remain directly importable in Node's `node:test` runner without CSS loaders.
if (typeof window !== "undefined" && typeof document !== "undefined") {
  void import("./outline-and-sync.css").catch(() => {
    // Ignore when running under mocked DOM environments without CSS loader support
  });
}

// ============================================================================
// Public Types
// ============================================================================

export interface HeadingItem {
  level: 1 | 2 | 3;
  text: string;
  /** 1-based line number in the markdown document. */
  line: number;
  /** 0-based UTF-16 character offset of the start of the heading line. */
  offset: number;
}

export type SyncRenderMode = "document" | "slide";

export interface OutlineQuickJumpDeps {
  /** Return the current markdown document content. */
  getMarkdown: () => string;
  /** Whether the document is shown as slides (a `---` line then separates slides). */
  isSlideMode?: () => boolean;
  /** Called when the user selects a heading to jump to. */
  onSelectHeading: (heading: HeadingItem) => void;
  /** Optional: return current 1-based cursor line to pre-highlight the active heading. */
  getCurrentLine?: () => number;
  /** Optional: callback for status bar notifications. */
  onStatus?: (message: string) => void;
}

export interface OutlineQuickJumpController {
  open: () => void;
  close: () => void;
  isOpen: () => boolean;
  destroy: () => void;
  element: HTMLDialogElement;
}

export interface SyncPreviewToEditorOptions {
  /** Whether synchronization is enabled (defaults to true). */
  enabled?: boolean;
  /** Active preview mode ("document" | "slide"). */
  mode: SyncRenderMode;
  /** Markdown editor textarea (or minimal compatible object for testing). */
  editor: Pick<
    HTMLTextAreaElement,
    "value" | "selectionStart" | "scrollTop" | "scrollHeight" | "clientHeight"
  >;
  /** Preview scroll container (used in "document" mode). */
  previewViewport: Pick<HTMLElement, "scrollTop" | "scrollHeight" | "clientHeight"> & {
    scrollTo?: (options: ScrollToOptions) => void;
  };
  /** Current active slide index in "slide" mode (avoids redundant callbacks). */
  currentSlideIndex?: number;
  /** Positions of matching headings in "document" mode. Without them the scroll ratio is used. */
  anchors?: ScrollAnchor[];
  /** Callback invoked in "slide" mode when the cursor moves to a different slide. */
  onSlideChange?: (slideIndex: number) => void;
  /** Use smooth scroll behavior in "document" mode (defaults to false for responsive scroll tracking). */
  smooth?: boolean;
}

export interface SyncEditorToPreviewOptions {
  /** Whether synchronization is enabled (defaults to true). */
  enabled?: boolean;
  /** Active preview mode ("document" | "slide"). */
  mode: SyncRenderMode;
  /** Markdown editor textarea (or minimal compatible object for testing). */
  editor: Pick<HTMLTextAreaElement, "scrollTop" | "scrollHeight" | "clientHeight"> & {
    scrollTo?: (options: ScrollToOptions) => void;
  };
  /** Preview scroll container (used in "document" mode). */
  previewViewport: Pick<HTMLElement, "scrollTop" | "scrollHeight" | "clientHeight">;
  /** Positions of matching headings. Without them the scroll ratio is used. */
  anchors?: ScrollAnchor[];
  /** Use smooth scroll behavior in "document" mode (defaults to false for responsive scroll tracking). */
  smooth?: boolean;
}

export interface SyncPreviewResult {
  synced: boolean;
  mode: SyncRenderMode;
  scrollRatio?: number;
  targetScrollTop?: number;
  slideIndex?: number;
}

export interface EditorPreviewSyncDeps {
  editor: HTMLTextAreaElement;
  previewViewport: HTMLElement;
  getMode: () => SyncRenderMode;
  getCurrentSlideIndex: () => number;
  onSlideChange: (slideIndex: number) => void;
  /** Optional: positions of matching headings in the editor and the preview. */
  getAnchors?: () => ScrollAnchor[];
  /** Optional callback invoked immediately after preview-to-editor scroll updates `editor.scrollTop`. */
  onEditorScrolled?: () => void;
  /** Initial enabled state (defaults to true, or restored from storageKey if provided). */
  initialEnabled?: boolean;
  /** Optional localStorage key to persist the enabled toggle. */
  storageKey?: string;
  /** Optional callback when enabled state changes. */
  onEnabledChange?: (enabled: boolean) => void;
}

export interface EditorPreviewSyncController {
  isEnabled: () => boolean;
  setEnabled: (enabled: boolean) => void;
  toggle: () => boolean;
  syncNow: (opts?: { smooth?: boolean }) => SyncPreviewResult;
  destroy: () => void;
}

// ============================================================================
// Internal Line & Fence Helpers (matching src-tauri/src/converter.rs)
// ============================================================================

interface IndexedLine {
  text: string;
  startOffset: number;
  endOffset: number;
  line: number;
}

function splitLinesWithOffsets(markdown: string): IndexedLine[] {
  const lines: IndexedLine[] = [];
  let start = 0;
  let lineNum = 1;

  while (start <= markdown.length) {
    const nlIdx = markdown.indexOf("\n", start);
    if (nlIdx === -1) {
      const raw = markdown.slice(start);
      const text = raw.endsWith("\r") ? raw.slice(0, -1) : raw;
      lines.push({
        text,
        startOffset: start,
        endOffset: markdown.length,
        line: lineNum,
      });
      break;
    }

    const raw = markdown.slice(start, nlIdx);
    const text = raw.endsWith("\r") ? raw.slice(0, -1) : raw;
    lines.push({
      text,
      startOffset: start,
      endOffset: nlIdx,
      line: lineNum,
    });
    start = nlIdx + 1;
    lineNum += 1;
  }

  return lines;
}

/**
 * Returns the 0-based line index of the closing `---` of a leading YAML frontmatter block,
 * or -1 if the document does not start with a closed YAML frontmatter block.
 */
function findFrontmatterEndLineIndex(lines: IndexedLine[]): number {
  if (lines.length < 2 || lines[0].text !== "---") {
    return -1;
  }
  for (let i = 1; i < lines.length; i += 1) {
    if (lines[i].text === "---") {
      return i;
    }
  }
  return -1;
}

// ============================================================================
// 1. Pure Helpers: Heading Extraction, Filtering & Cursor Slide Index
// ============================================================================

const ATX_HEADING_RE = /^[ \t]{0,3}(#{1,3})(?:[ \t]+(.*?))?$/;
const SETEXT_UNDERLINE_RE = /^ {0,3}(=+|-+)[ \t]*$/;
/** Lines that cannot be part of the paragraph above a Setext underline. */
const NOT_PARAGRAPH_RE = /^\s*$|^ {0,3}(?:#{1,6}(?:\s|$)|>|[-*+]\s|\d{1,9}[.)]\s|<|(?:[-*_][ \t]*){3,}$)|^(?: {4}|\t)|^\s*\|/;

/** Lines that end the paragraph above them. */
const INTERRUPTS_PARAGRAPH_RE = /^ {0,3}(?:>|[-*+][ \t]+\S|1[.)][ \t]+\S|<!--|<(?:pre|script|style|textarea)\b)/i;

function interruptsParagraph(line: string): boolean {
  return INTERRUPTS_PARAGRAPH_RE.test(line) || HTML_BLOCK_TAG_RE.test(line.replace(/^ {0,3}/, ""));
}

/** Removes comments and tags, repeating so that the remains cannot join into a new tag. */
function removeHtmlTags(text: string): string {
  let current = text;
  let previous: string;
  do {
    previous = current;
    current = current.replace(/<!--[\s\S]*?-->|<\/?[a-zA-Z][^>]*>/g, "");
  } while (current !== previous);
  return current;
}

/** Removes inline Markdown markup so the outline reads like the rendered heading. */
export function stripInlineMarkup(text: string): string {
  const codes: string[] = [];
  const withoutCode = text.replace(
    /(`+)(.+?)\1(?!`)/g,
    (_m, _ticks: string, code: string) => `\u0000${codes.push(code.trim()) - 1}\u0000`
  );
  return removeHtmlTags(withoutCode)
    .replace(/!?\[([^\]]*)\]\((?:[^()]|\([^()]*\))*\)/g, "$1")
    .replace(/\[([^\]]+)\]\[[^\]]*\]/g, "$1")
    .replace(/(\*{1,3}|~~)(?=\S)(.+?)(?<=\S)\1/g, "$2")
    .replace(/(?<![\p{L}\p{N}_])(_{1,3})(?=\S)(.+?)(?<=\S)\1(?![\p{L}\p{N}_])/gu, "$2")
    .replace(/\\([!-/:-@[-`{-~])/g, "$1")
    .replace(/\u0000(\d+)\u0000/g, (_m, i: string) => codes[Number(i)])
    .trim();
}

/**
 * Extracts H1-H3 headings (ATX and Setext) that are visible in the preview, skipping the
 * YAML frontmatter, code blocks, HTML comments and display math. In slide mode a `---` line
 * separates slides instead of underlining a heading.
 */
export function extractMarkdownHeadings(
  markdown: string,
  opts: { slideMode?: boolean } = {}
): HeadingItem[] {
  if (!markdown) return [];

  const lines = splitLinesWithOffsets(markdown);
  const fmEnd = findFrontmatterEndLineIndex(lines);
  const body = lines.slice(fmEnd + 1);
  const kinds = scanLineKinds(body.map((l) => l.text));
  const headings: HeadingItem[] = [];
  /** 今の段落が始まる行（段落の外なら -1） */
  let paragraphStart = -1;

  body.forEach((entry, i) => {
    if (kinds[i] !== "text") {
      paragraphStart = -1;
      return;
    }
    const push = (level: number, raw: string, at: IndexedLine): void => {
      const text = stripInlineMarkup(raw);
      if (text) headings.push({ level: level as 1 | 2 | 3, text, line: at.line, offset: at.startOffset });
    };

    const underline = SETEXT_UNDERLINE_RE.exec(entry.text);
    if (underline && paragraphStart >= 0) {
      const isSeparator = opts.slideMode === true && entry.text.trim() === "---";
      if (!isSeparator) {
        const text = body.slice(paragraphStart, i).map((l) => l.text.trim()).join(" ");
        push(underline[1][0] === "=" ? 1 : 2, text, body[paragraphStart]);
      }
      paragraphStart = -1;
      return;
    }

    const atx = ATX_HEADING_RE.exec(entry.text);
    if (atx) {
      // Strip optional CommonMark closing `#` sequence preceded by space/tab
      push(atx[1].length, (atx[2] ?? "").replace(/(^|[ \t]+)#+[ \t]*$/, ""), entry);
    }
    const endsParagraph = paragraphStart < 0 ? NOT_PARAGRAPH_RE.test(entry.text) : interruptsParagraph(entry.text);
    if (atx || endsParagraph || !entry.text.trim()) {
      paragraphStart = -1;
    } else if (paragraphStart < 0) {
      paragraphStart = i;
    }
  });

  return headings;
}

/**
 * Filters headings by case-insensitive, whitespace-separated query tokens.
 */
export function filterHeadings(headings: HeadingItem[], query: string): HeadingItem[] {
  const terms = query
    .trim()
    .toLowerCase()
    .split(/\s+/)
    .filter((t) => t.length > 0);
  if (terms.length === 0) return headings;

  return headings.filter((h) => {
    const haystack = `${h.text} h${h.level} l${h.line}`.toLowerCase();
    return terms.every((term) => haystack.includes(term));
  });
}

const FRONTMATTER_HEADER_KEYS = new Set([
  "course",
  "lecture",
  "subject",
  "title",
  "subtitle",
  "description",
  "summary",
  "abstract",
  "author",
  "date",
]);

/**
 * Returns true when the leading YAML frontmatter contains at least one visible
 * cover-slide field (matching `build_doc_header_html` in `converter.rs`).
 */
function frontmatterHasVisibleHeader(lines: Array<{ text: string }>, fmEnd: number): boolean {
  for (let i = 1; i < fmEnd; i += 1) {
    const line = lines[i].text;
    const colonIdx = line.indexOf(":");
    // Indented lines belong to nested values, which are not shown on the cover
    if (colonIdx < 0 || /^[ \t]/.test(line)) continue;
    if (!FRONTMATTER_HEADER_KEYS.has(line.slice(0, colonIdx).trim().toLowerCase())) continue;
    const raw = line.slice(colonIdx + 1).trim();
    if (!/^[|>][-+]?$/.test(raw)) {
      if (yamlScalar(raw).length > 0) return true;
      continue;
    }
    // Block scalar: the value is the indented text that follows
    for (let j = i + 1; j < fmEnd && /^(?:[ \t]|\s*$)/.test(lines[j].text); j += 1) {
      if (lines[j].text.trim()) return true;
    }
  }
  return false;
}

/**
 * Assigns each line its 0-based slide index, skipping leading YAML frontmatter, code blocks,
 * HTML comments and display math, and splitting on standalone `---` lines
 * (matching `split_slides` and cover-slide generation in `src-tauri/src/converter.rs`).
 */
function slideLines(markdown: string): Array<IndexedLine & { slide: number; isSeparator: boolean }> {
  const lines = splitLinesWithOffsets(markdown);
  const fmEnd = findFrontmatterEndLineIndex(lines);
  const hasCoverSlide = fmEnd >= 0 && frontmatterHasVisibleHeader(lines, fmEnd);
  const baseOffset = hasCoverSlide ? 1 : 0;
  const startIdx = fmEnd >= 0 ? fmEnd + 1 : 0;
  const kinds = scanLineKinds(lines.slice(startIdx).map((l) => l.text));

  let currentSlideIndex = baseOffset;
  let slideStart = startIdx;
  const hasContentUntil = (end: number): boolean =>
    hasSlideContent(
      lines.slice(slideStart, end).map((l) => l.text),
      kinds.slice(slideStart - startIdx, end - startIdx)
    );

  const assigned = lines.map((entry, i) => {
    if (i < startIdx) return { ...entry, slide: 0, isSeparator: false };
    const isSeparator = kinds[i - startIdx] === "text" && entry.text.trim() === "---";
    const slide = currentSlideIndex;
    if (isSeparator) {
      if (hasContentUntil(i)) currentSlideIndex += 1;
      slideStart = i + 1;
    }
    return { ...entry, slide, isSeparator };
  });

  const lastSlide =
    hasContentUntil(lines.length) || currentSlideIndex === baseOffset ? currentSlideIndex : currentSlideIndex - 1;
  return assigned.map((l) => ({ ...l, slide: Math.max(0, Math.min(l.slide, lastSlide)) }));
}

/** Computes the 0-based slide index at `cursorOffset`. */
export function getSlideIndexAtCursor(markdown: string, cursorOffset: number): number {
  if (!markdown) return 0;
  const offset = Math.max(0, Math.min(cursorOffset, markdown.length));
  const lines = slideLines(markdown);
  return (lines.find((l) => offset <= l.endOffset) ?? lines[lines.length - 1]).slide;
}

/** Source range of a slide, starting at its first non-blank line. Returns null if there is no such slide. */
export function getSlideRange(markdown: string, slideIndex: number): { from: number; to: number } | null {
  const lines = slideLines(markdown).filter((l) => l.slide === slideIndex && !l.isSeparator);
  const first = lines.find((l) => l.text.trim()) ?? lines[0];
  return first ? { from: first.startOffset, to: lines[lines.length - 1].endOffset } : null;
}

// ============================================================================
// 2. Editor-to-Preview Synchronization
// ============================================================================

/**
 * Synchronizes the preview pane with the editor's scroll or cursor position:
 * - In `"document"` mode: maps `editor.scrollTop` to `previewViewport.scrollTop`, aligning matching headings.
 * - In `"slide"` mode: computes the 0-based slide index at `editor.selectionStart` and calls
 *   `onSlideChange(idx)` when the cursor enters a different slide.
 */
export function syncPreviewToEditor(opts: SyncPreviewToEditorOptions): SyncPreviewResult {
  if (opts.enabled === false) {
    return { synced: false, mode: opts.mode };
  }

  if (opts.mode === "document") {
    const editorMaxScroll = Math.max(0, opts.editor.scrollHeight - opts.editor.clientHeight);
    const previewMaxScroll = Math.max(
      0,
      opts.previewViewport.scrollHeight - opts.previewViewport.clientHeight
    );

    const scrollRatio =
      editorMaxScroll > 0 ? Math.min(1, Math.max(0, opts.editor.scrollTop / editorMaxScroll)) : 0;
    const max = { editor: editorMaxScroll, preview: previewMaxScroll };
    const targetScrollTop = mapScroll("editor", opts.editor.scrollTop, max, opts.anchors);

    if (opts.smooth && typeof opts.previewViewport.scrollTo === "function") {
      opts.previewViewport.scrollTo({ top: targetScrollTop, behavior: "smooth" });
    } else {
      opts.previewViewport.scrollTop = targetScrollTop;
    }

    return {
      synced: true,
      mode: "document",
      scrollRatio,
      targetScrollTop,
    };
  }

  // Slide mode
  const slideIndex = getSlideIndexAtCursor(opts.editor.value, opts.editor.selectionStart ?? 0);
  if (
    opts.onSlideChange &&
    (opts.currentSlideIndex === undefined || slideIndex !== opts.currentSlideIndex)
  ) {
    opts.onSlideChange(slideIndex);
    return {
      synced: true,
      mode: "slide",
      slideIndex,
    };
  }

  return {
    synced: false,
    mode: "slide",
    slideIndex,
  };
}

/**
 * Synchronizes the editor scroll position with the preview viewport in `"document"` mode:
 * maps `previewViewport.scrollTop` to `editor.scrollTop`, aligning matching headings.
 */
export function syncEditorToPreview(opts: SyncEditorToPreviewOptions): SyncPreviewResult {
  if (opts.enabled === false || opts.mode !== "document") {
    return { synced: false, mode: opts.mode };
  }

  const previewMaxScroll = Math.max(
    0,
    opts.previewViewport.scrollHeight - opts.previewViewport.clientHeight
  );
  const editorMaxScroll = Math.max(0, opts.editor.scrollHeight - opts.editor.clientHeight);

  const scrollRatio =
    previewMaxScroll > 0
      ? Math.min(1, Math.max(0, opts.previewViewport.scrollTop / previewMaxScroll))
      : 0;
  const max = { editor: editorMaxScroll, preview: previewMaxScroll };
  const targetScrollTop = mapScroll("preview", opts.previewViewport.scrollTop, max, opts.anchors);

  if (opts.smooth && typeof opts.editor.scrollTo === "function") {
    opts.editor.scrollTo({ top: targetScrollTop, behavior: "smooth" });
  } else {
    opts.editor.scrollTop = targetScrollTop;
  }

  return {
    synced: true,
    mode: "document",
    scrollRatio,
    targetScrollTop,
  };
}

/**
 * Wires live editor & preview scroll and cursor events for bidirectional synchronization
 * with rAF throttling, feedback-loop locking, and a toggleable `enabled` flag.
 */
export function createEditorPreviewSync(deps: EditorPreviewSyncDeps): EditorPreviewSyncController {
  let enabled = deps.initialEnabled ?? true;
  if (deps.storageKey && typeof localStorage !== "undefined") {
    try {
      const saved = localStorage.getItem(deps.storageKey);
      if (saved === "true") enabled = true;
      else if (saved === "false") enabled = false;
    } catch {
      // Ignore storage access errors
    }
  }

  let editorScrollRafId: number | null = null;
  let previewScrollRafId: number | null = null;
  let slideRafId: number | null = null;

  // Direction lock prevents programmatic scrollTop updates from triggering a feedback loop.
  let activeScrollSource: "editor" | "preview" | null = null;
  let scrollLockTimer: ReturnType<typeof setTimeout> | null = null;

  const lockScrollSource = (source: "editor" | "preview", durationMs = 120): void => {
    activeScrollSource = source;
    if (scrollLockTimer !== null) {
      clearTimeout(scrollLockTimer);
    }
    scrollLockTimer = setTimeout(() => {
      activeScrollSource = null;
      scrollLockTimer = null;
    }, durationMs);
  };

  const runSync = (smooth = false): SyncPreviewResult => {
    if (enabled && deps.getMode() === "document") {
      lockScrollSource("editor", smooth ? 350 : 120);
    }
    return syncPreviewToEditor({
      enabled,
      mode: deps.getMode(),
      editor: deps.editor,
      previewViewport: deps.previewViewport,
      currentSlideIndex: deps.getCurrentSlideIndex(),
      onSlideChange: deps.onSlideChange,
      anchors: enabled && deps.getMode() === "document" ? deps.getAnchors?.() : undefined,
      smooth,
    });
  };

  const runReverseSync = (smooth = false): SyncPreviewResult => {
    if (enabled && deps.getMode() === "document") {
      lockScrollSource("preview", smooth ? 350 : 120);
    }
    const res = syncEditorToPreview({
      enabled,
      mode: deps.getMode(),
      editor: deps.editor,
      previewViewport: deps.previewViewport,
      anchors: enabled && deps.getMode() === "document" ? deps.getAnchors?.() : undefined,
      smooth,
    });
    if (res.synced) {
      deps.onEditorScrolled?.();
    }
    return res;
  };

  const handleEditorScroll = (): void => {
    if (!enabled || deps.getMode() !== "document") return;
    if (activeScrollSource === "preview") return;
    lockScrollSource("editor", 120);
    if (editorScrollRafId !== null) return;
    if (typeof requestAnimationFrame === "function") {
      editorScrollRafId = requestAnimationFrame(() => {
        editorScrollRafId = null;
        runSync(false);
      });
    } else {
      runSync(false);
    }
  };

  const handlePreviewScroll = (): void => {
    if (!enabled || deps.getMode() !== "document") return;
    if (activeScrollSource === "editor") return;
    lockScrollSource("preview", 120);
    if (previewScrollRafId !== null) return;
    if (typeof requestAnimationFrame === "function") {
      previewScrollRafId = requestAnimationFrame(() => {
        previewScrollRafId = null;
        runReverseSync(false);
      });
    } else {
      runReverseSync(false);
    }
  };

  const handleCursorMove = (): void => {
    if (!enabled || deps.getMode() !== "slide") return;
    if (slideRafId !== null) return;
    if (typeof requestAnimationFrame === "function") {
      slideRafId = requestAnimationFrame(() => {
        slideRafId = null;
        runSync(false);
      });
    } else {
      runSync(false);
    }
  };

  deps.editor.addEventListener("scroll", handleEditorScroll, { passive: true });
  deps.previewViewport.addEventListener("scroll", handlePreviewScroll, { passive: true });
  deps.editor.addEventListener("keyup", handleCursorMove);
  deps.editor.addEventListener("click", handleCursorMove);
  deps.editor.addEventListener("input", handleCursorMove);

  const persistEnabled = (): void => {
    if (deps.storageKey && typeof localStorage !== "undefined") {
      try {
        localStorage.setItem(deps.storageKey, String(enabled));
      } catch {
        // Ignore storage write errors
      }
    }
    deps.onEnabledChange?.(enabled);
  };

  return {
    isEnabled: () => enabled,
    setEnabled(next: boolean) {
      enabled = next;
      persistEnabled();
      if (enabled) {
        runSync(deps.getMode() === "document");
      }
    },
    toggle() {
      enabled = !enabled;
      persistEnabled();
      if (enabled) {
        runSync(deps.getMode() === "document");
      }
      return enabled;
    },
    syncNow(opts?: { smooth?: boolean }) {
      return runSync(opts?.smooth ?? false);
    },
    destroy() {
      deps.editor.removeEventListener("scroll", handleEditorScroll);
      deps.previewViewport.removeEventListener("scroll", handlePreviewScroll);
      deps.editor.removeEventListener("keyup", handleCursorMove);
      deps.editor.removeEventListener("click", handleCursorMove);
      deps.editor.removeEventListener("input", handleCursorMove);
      if (editorScrollRafId !== null && typeof cancelAnimationFrame === "function") {
        cancelAnimationFrame(editorScrollRafId);
        editorScrollRafId = null;
      }
      if (previewScrollRafId !== null && typeof cancelAnimationFrame === "function") {
        cancelAnimationFrame(previewScrollRafId);
        previewScrollRafId = null;
      }
      if (slideRafId !== null && typeof cancelAnimationFrame === "function") {
        cancelAnimationFrame(slideRafId);
        slideRafId = null;
      }
      if (scrollLockTimer !== null) {
        clearTimeout(scrollLockTimer);
        scrollLockTimer = null;
      }
      activeScrollSource = null;
    },
  };
}

// ============================================================================
// 3. Outline Quick-Jump Modal UI (VSCode-style Cmd/Ctrl+Shift+O)
// ============================================================================

function buildHighlightedTextFragment(text: string, query: string): DocumentFragment {
  const frag = document.createDocumentFragment();
  const terms = query
    .trim()
    .split(/\s+/)
    .filter((t) => t.length > 0);

  if (terms.length === 0) {
    frag.appendChild(document.createTextNode(text));
    return frag;
  }

  const escaped = terms.map((t) => t.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  const regex = new RegExp(`(${escaped.join("|")})`, "gi");
  let lastIndex = 0;
  let match: RegExpExecArray | null;

  while ((match = regex.exec(text)) !== null) {
    if (match[0].length === 0) {
      regex.lastIndex += 1;
      continue;
    }
    if (match.index > lastIndex) {
      frag.appendChild(document.createTextNode(text.slice(lastIndex, match.index)));
    }
    const mark = document.createElement("mark");
    mark.className = "outline-match";
    mark.textContent = match[0];
    frag.appendChild(mark);
    lastIndex = match.index + match[0].length;
  }

  if (lastIndex < text.length) {
    frag.appendChild(document.createTextNode(text.slice(lastIndex)));
  }

  return frag;
}

function attachClosedByAnyFallback(dialog: HTMLDialogElement): void {
  if (typeof HTMLDialogElement !== "undefined" && "closedBy" in HTMLDialogElement.prototype) {
    return;
  }
  const isOutside = (e: PointerEvent): boolean => {
    const r = dialog.getBoundingClientRect();
    return (
      e.clientX < r.left ||
      e.clientX > r.right ||
      e.clientY < r.top ||
      e.clientY > r.bottom
    );
  };
  let pressedOutside = false;
  dialog.addEventListener("pointerdown", (e) => {
    pressedOutside = isOutside(e);
  });
  dialog.addEventListener("pointerup", (e) => {
    if (pressedOutside && isOutside(e)) {
      dialog.close();
    }
  });
}

/**
 * Creates a VSCode-style Outline Quick-Jump modal (`<dialog id="modal-outline">`)
 * displaying H1-H3 headings with indentation, line numbers, IME-safe filtering,
 * and ArrowUp / ArrowDown / Enter / Esc keyboard navigation.
 */
export function createOutlineQuickJump(deps: OutlineQuickJumpDeps): OutlineQuickJumpController {
  let dialog = document.getElementById("modal-outline") as HTMLDialogElement | null;
  let createdByUs = false;

  if (!dialog) {
    dialog = document.createElement("dialog");
    dialog.id = "modal-outline";
    dialog.className = "modal-dialog modal-outline";
    dialog.setAttribute("closedby", "any");
    dialog.setAttribute("aria-label", "アウトライン クイックジャンプ");
    document.body.appendChild(dialog);
    createdByUs = true;
  } else {
    dialog.classList.add("modal-dialog", "modal-outline");
    dialog.setAttribute("closedby", "any");
  }

  dialog.innerHTML = `
    <div class="outline-shell">
      <div class="outline-header">
        <span class="outline-symbol" aria-hidden="true">#</span>
        <input
          type="search"
          class="outline-filter-input"
          placeholder="見出しを検索... (↑↓ で選択 / Enter でジャンプ)"
          aria-label="見出しを検索"
          role="combobox"
          aria-expanded="true"
          aria-autocomplete="list"
          aria-controls="outline-listbox"
          autocomplete="off"
          spellcheck="false"
        />
        <span class="outline-count" aria-live="polite">0</span>
        <button type="button" class="outline-close-btn" title="閉じる (Esc)" aria-label="閉じる">✕</button>
      </div>
      <ul id="outline-listbox" class="outline-list" role="listbox" aria-label="ドキュメント見出し一覧"></ul>
      <div class="outline-empty" hidden>見出しが見つかりません</div>
      <div class="outline-footer">
        <div class="outline-hints">
          <span><kbd>↑</kbd><kbd>↓</kbd> 選択</span>
          <span><kbd>Enter</kbd> ジャンプ</span>
          <span><kbd>Esc</kbd> 閉じる</span>
        </div>
        <span>H1–H3 アウトライン</span>
      </div>
    </div>
  `;

  attachClosedByAnyFallback(dialog);

  const elFilter = dialog.querySelector<HTMLInputElement>(".outline-filter-input")!;
  const elCount = dialog.querySelector<HTMLSpanElement>(".outline-count")!;
  const elCloseBtn = dialog.querySelector<HTMLButtonElement>(".outline-close-btn")!;
  const elList = dialog.querySelector<HTMLUListElement>(".outline-list")!;
  const elEmpty = dialog.querySelector<HTMLDivElement>(".outline-empty")!;

  let allHeadings: HeadingItem[] = [];
  let filteredHeadings: HeadingItem[] = [];
  let selectedIndex = 0;

  const updateSelectionClasses = (scrollIntoView = true): void => {
    if (selectedIndex >= 0) elFilter.setAttribute("aria-activedescendant", `outline-option-${selectedIndex}`);
    else elFilter.removeAttribute("aria-activedescendant");
    const items = elList.querySelectorAll<HTMLLIElement>(".outline-item");
    items.forEach((li, idx) => {
      const isSelected = idx === selectedIndex;
      li.classList.toggle("is-selected", isSelected);
      li.setAttribute("aria-selected", String(isSelected));
      if (isSelected && scrollIntoView && typeof li.scrollIntoView === "function") {
        li.scrollIntoView({ block: "nearest" });
      }
    });
  };

  const commitSelection = (index: number): void => {
    const target = filteredHeadings[index];
    if (!target) return;
    if (dialog && dialog.open) {
      dialog.close();
    }
    deps.onSelectHeading(target);
    deps.onStatus?.(`見出しへジャンプしました (L${target.line}): ${target.text}`);
  };

  const renderList = (query: string, preferredLine?: number): void => {
    filteredHeadings = filterHeadings(allHeadings, query);

    if (allHeadings.length === 0) {
      elCount.textContent = "0";
      elEmpty.textContent = "このドキュメントには見出し (H1–H3) がありません";
      elEmpty.hidden = false;
      elList.innerHTML = "";
      selectedIndex = -1;
      updateSelectionClasses(false);
      return;
    }

    elCount.textContent =
      query.trim().length > 0
        ? `${filteredHeadings.length} / ${allHeadings.length}`
        : `${allHeadings.length}`;

    if (filteredHeadings.length === 0) {
      elEmpty.textContent = `「${query.trim()}」に一致する見出しがありません`;
      elEmpty.hidden = false;
      elList.innerHTML = "";
      selectedIndex = -1;
      updateSelectionClasses(false);
      return;
    }

    elEmpty.hidden = true;

    if (preferredLine !== undefined) {
      let bestIdx = 0;
      for (let i = 0; i < filteredHeadings.length; i += 1) {
        if (filteredHeadings[i].line <= preferredLine) {
          bestIdx = i;
        } else {
          break;
        }
      }
      selectedIndex = bestIdx;
    } else {
      selectedIndex = 0;
    }

    const frag = document.createDocumentFragment();
    filteredHeadings.forEach((heading, idx) => {
      const li = document.createElement("li");
      li.className = `outline-item outline-level-${heading.level}`;
      if (idx === selectedIndex) {
        li.classList.add("is-selected");
      }
      li.setAttribute("role", "option");
      li.setAttribute("aria-selected", String(idx === selectedIndex));
      li.dataset.index = String(idx);
      li.id = `outline-option-${idx}`;

      const badge = document.createElement("span");
      badge.className = "outline-level-badge";
      badge.textContent = `H${heading.level}`;

      const textSpan = document.createElement("span");
      textSpan.className = "outline-item-text";
      textSpan.appendChild(buildHighlightedTextFragment(heading.text, query));

      const lineSpan = document.createElement("span");
      lineSpan.className = "outline-item-line";
      lineSpan.textContent = `L${heading.line}`;

      li.appendChild(badge);
      li.appendChild(textSpan);
      li.appendChild(lineSpan);

      li.addEventListener("click", () => {
        commitSelection(idx);
      });

      frag.appendChild(li);
    });

    elList.innerHTML = "";
    elList.appendChild(frag);
    updateSelectionClasses(true);
  };

  const handleFilterInput = (): void => {
    renderList(elFilter.value);
  };

  const handleFilterKeydown = (e: KeyboardEvent): void => {
    // IME safety: never intercept keys while Japanese/CJK composition is active
    if (e.isComposing || e.keyCode === 229) {
      return;
    }

    if (e.key === "ArrowDown") {
      e.preventDefault();
      if (filteredHeadings.length > 0) {
        selectedIndex = (selectedIndex + 1 + filteredHeadings.length) % filteredHeadings.length;
        updateSelectionClasses(true);
      }
      return;
    }

    if (e.key === "ArrowUp") {
      e.preventDefault();
      if (filteredHeadings.length > 0) {
        selectedIndex = (selectedIndex - 1 + filteredHeadings.length) % filteredHeadings.length;
        updateSelectionClasses(true);
      }
      return;
    }

    if (e.key === "Enter") {
      e.preventDefault();
      if (selectedIndex >= 0 && selectedIndex < filteredHeadings.length) {
        commitSelection(selectedIndex);
      }
      return;
    }

    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      if (dialog && dialog.open) {
        dialog.close();
      }
    }
  };

  const handleCloseClick = (): void => {
    if (dialog && dialog.open) {
      dialog.close();
    }
  };

  elFilter.addEventListener("input", handleFilterInput);
  elFilter.addEventListener("keydown", handleFilterKeydown);
  elCloseBtn.addEventListener("click", handleCloseClick);

  return {
    open() {
      allHeadings = extractMarkdownHeadings(deps.getMarkdown(), {
        slideMode: deps.isSlideMode?.() ?? false,
      });
      elFilter.value = "";
      const currentLine = deps.getCurrentLine?.();
      renderList("", currentLine);

      if (!dialog!.open) {
        dialog!.returnValue = "";
        dialog!.showModal();
      }
      elFilter.focus({ preventScroll: true });
      updateSelectionClasses(true);
    },
    close() {
      if (dialog!.open) {
        dialog!.close();
      }
    },
    isOpen() {
      return dialog!.open;
    },
    destroy() {
      elFilter.removeEventListener("input", handleFilterInput);
      elFilter.removeEventListener("keydown", handleFilterKeydown);
      elCloseBtn.removeEventListener("click", handleCloseClick);
      if (dialog!.open) {
        dialog!.close();
      }
      if (createdByUs && dialog!.parentNode) {
        dialog!.parentNode.removeChild(dialog!);
      }
    },
    element: dialog,
  };
}
