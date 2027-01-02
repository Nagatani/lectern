import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { relaunch } from "@tauri-apps/plugin-process";
import { check, type Update } from "@tauri-apps/plugin-updater";
import "katex/dist/katex.min.css";
import "../src-tauri/assets/export/page-slide.css";
import exportPrintCss from "../src-tauri/assets/export/print.css?raw";
import { fitForPrint, pageBackgroundCss } from "../src-tauri/assets/export/print-fit.js";
import "../src-tauri/assets/export/slide-layouts.css";
import { highlightLectureMarkdown } from "./editor-highlight";
import { EditHistory, type EditSelection, type HistoryStep } from "./edit-history";
import { createEditorMarks } from "./editor-marks";
import { imageMarkdown } from "./image-markdown";
import { createLineGutter } from "./line-gutter";
import { type BatchExportController, type BatchKind, type BatchSourceFile, setupBatchExport } from "./batch-export";
import {
  buildHandoutBody,
  computeHandoutLayout,
  fitNote,
  HANDOUT_OPTIONS_STORAGE_KEY,
  type HandoutLayout,
  type HandoutOptions,
  type HandoutSlide,
  parseHandoutOptions,
  SLIDE_WIDTH_PX,
} from "./handout-layout";
import {
  createWorkspaceSearch,
  offsetForLineColumn,
  type WorkspaceSearchController,
  type WorkspaceSearchResponse,
} from "./workspace-search";
import {
  deleteSelectedLines,
  duplicateSelectedLines,
  type FindReplaceController,
  getCursorLineCol,
  handleSmartEnter,
  indentOrOutdentSelection,
  jumpToLine,
  moveSelectedLines,
  padBlockInsertion,
  revealEditorOffset,
  scrollEditorToOffset,
  insertionRange,
  frontmatterEnd,
  type ReplaceRangeFn,
  setupFindReplaceBar,
  wrapAfterComposition,
  wrapSelectionWithPair,
} from "./editor-features";
import {
  createEditorTabBar,
  isUntitledId,
  normalizeTabPath,
  renameCollisions,
  type EditorTabBarController,
  type EditorTabDocument,
  type EditorTabSnapshot,
} from "./editor-tabs";
import {
  createFileExplorer,
  type ExplorerFileEntry,
  type FileExplorerController,
} from "./file-explorer";
import {
  createEditorPreviewSync,
  createOutlineQuickJump,
  extractMarkdownHeadings,
  getSlideIndexAtCursor,
  getSlideRange,
  type EditorPreviewSyncController,
  type OutlineQuickJumpController,
} from "./outline-and-sync";
import {
  applySnippet,
  type InlineFormat,
  insertBlockAfter,
  isInCode,
  linkFromPaste,
  makeLink,
  SNIPPETS,
  tableFromPaste,
  type TextEdit,
  toggleInline,
} from "./writing-tools";
import {
  createSettingsController,
  DEFAULT_EDITOR_SETTINGS,
  getColorSchemePreference,
  setColorSchemePreference,
  handleClipboardImagePaste,
  type SettingsController,
} from "./settings-and-paste";
import {
  acceptedPrefixes,
  decodeText,
  encodeText,
  FileMtimeTracker,
  saveObstacle,
  type SaveObstacle,
  type TextFormat,
} from "./file-sync";
import { findTextOffset, matchHeadings, type ScrollAnchor } from "./preview-map";
import { renderMathAndDiagrams, type RenderError } from "./preview-render";
import { setLectureHtml } from "./sanitize";
import { restoreLectureStyles, scopeLectureStyles } from "./style-scope";
import { interceptLinkClicks, type LinkTarget } from "./link-navigation";
import { extractUpdaterNotes } from "./updater-notes";
import { SessionStore, type SessionState } from "./session-store";
import { frontmatterMode, frontmatterTheme, type RenderMode } from "./render-mode";
import {
  ExportHistory,
  exportKindLabel,
  type ExportKind,
  type ExportMode,
} from "./export-history";
import { openUserManualModal } from "./user-manual";
import { createQuickOpen, type QuickOpenFile } from "./quick-open";

// ============================================================================
// Types matching Rust Backend structs
// ============================================================================

interface DroppedPathInfo {
  is_dir: boolean;
  workspace_path: string;
  file_path: string | null;
  file_name: string | null;
}

interface CompileResult {
  html: string;
  slide_count: number;
  course: string;
  title: string;
  description: string;
  author: string;
  date: string;
  theme: string | null;
  mode: RenderMode | null;
  missing_images: string[];
  elapsed_ms: number;
}

interface ThemeInfo {
  id: string;
  name: string;
  css: string;
  is_builtin: boolean;
  file_path: string | null;
}

interface ExportResult {
  output_path: string;
  bytes_written: number;
  message: string;
  /** Web 上の画像・フォントの埋め込みで取得できなかった URL */
  remote_failed?: string[];
}

/** 環境設定「Web 上の画像を HTML に埋め込む」の現在値 */
function shouldEmbedRemoteResources(): boolean {
  return settingsController?.getSettings().embedRemoteResources ?? true;
}

/** 埋め込めなかった Web 上の画像・フォントの説明（なければ null） */
function describeRemoteFailures(res: ExportResult, kind: ExportKind): string | null {
  const failed = res.remote_failed ?? [];
  if (failed.length === 0) return null;
  const shown = failed.slice(0, 3).join(", ");
  const isPdf = kind === "pdf" || kind === "handout";
  const list = `${shown}${failed.length > 3 ? " ほか" : ""}`;
  return isPdf
    ? `Web 上の画像 ${failed.length} 件を読み込めなかったため、PDF には含まれていません（${list}）`
    : `Web 上の画像 ${failed.length} 件を埋め込めませんでした（URL のまま出力: ${list}）`;
}


// ============================================================================
// Application State
// ============================================================================

const state = {
  workspacePath: "",
  currentFilePath: "",
  currentFileName: "",
  isDirty: false,
  mode: "document" as RenderMode,
  currentSlideIndex: 0,
  totalSlides: 1,
  slideSingleView: true, // true: 1枚ずつ表示, false: 一覧表示
  lastCompileResult: null as CompileResult | null,
  themes: [] as ThemeInfo[],
  currentThemeId: "handout",
};

// ============================================================================
// DOM Elements
// ============================================================================

const elEditor = document.getElementById("markdown-editor") as HTMLTextAreaElement;
const elEditorTabsBar = document.getElementById("editor-tabs-bar") as HTMLDivElement;
const elEditorHighlight = document.getElementById("editor-highlight") as HTMLPreElement;
const elEditorMarks = document.getElementById("editor-marks") as HTMLPreElement;
const elLineNumbers = document.getElementById("line-numbers") as HTMLDivElement;
const elEditorCursorPos = document.getElementById("editor-cursor-pos") as HTMLElement;
const elEditorStats = document.getElementById("editor-stats") as HTMLSpanElement;
const elPreviewViewport = document.getElementById("preview-viewport") as HTMLDivElement;
const elPreviewContent = document.getElementById("preview-content") as HTMLElement;
const elCompileTime = document.getElementById("compile-time") as HTMLSpanElement;
const elFileTree = document.getElementById("file-tree") as HTMLUListElement;
const elWorkspacePathLabel = document.getElementById("workspace-path-label") as HTMLDivElement;
const elCurrentFileIndicator = document.getElementById("current-file-indicator") as HTMLSpanElement | null;
const elSaveStatusBadge = document.getElementById("save-status-badge") as HTMLButtonElement | null;
const elActiveThemeIndicator = document.getElementById("active-theme-indicator") as HTMLElement;
const btnClearInlineCss = document.getElementById("btn-clear-inline-css") as HTMLButtonElement;
const elPreviewThemeStyle = document.getElementById("preview-theme-style") as HTMLStyleElement;

const elWorkspaceGrid = document.getElementById("workspace-grid") as HTMLElement;
const elPaneSidebar = document.getElementById("pane-sidebar") as HTMLElement;
const elResizerSidebar = document.getElementById("resizer-sidebar") as HTMLDivElement;
const elResizerPreview = document.getElementById("resizer-preview") as HTMLDivElement;
const elPanePreview = document.getElementById("pane-preview") as HTMLElement;

const btnToggleSidebar = document.getElementById("btn-toggle-sidebar") as HTMLButtonElement;
const btnTogglePreview = document.getElementById("btn-toggle-preview") as HTMLButtonElement;
const btnToggleScrollSync = document.getElementById("btn-toggle-scroll-sync") as HTMLButtonElement | null;
const btnCloseSidebar = document.getElementById("btn-close-sidebar") as HTMLButtonElement;
const btnClosePreview = document.getElementById("btn-close-preview") as HTMLButtonElement | null;

const btnParentDir = document.getElementById("btn-parent-dir") as HTMLButtonElement;
const btnRevealExplorer = document.getElementById("btn-reveal-explorer") as HTMLButtonElement;
const btnOpenTerminal = document.getElementById("btn-open-terminal") as HTMLButtonElement | null;
const btnRefreshTree = document.getElementById("btn-refresh-tree") as HTMLButtonElement;
const btnModeDoc = document.getElementById("mode-document") as HTMLButtonElement;
const btnModeSlide = document.getElementById("mode-slide") as HTMLButtonElement;
const elSlideNav = document.getElementById("slide-nav") as HTMLDivElement;
const btnPrevSlide = document.getElementById("btn-prev-slide") as HTMLButtonElement;
const btnNextSlide = document.getElementById("btn-next-slide") as HTMLButtonElement;
const elSlideCounter = document.getElementById("slide-counter") as HTMLSpanElement;
const btnSlideViewMode = document.getElementById("btn-slide-view-mode") as HTMLButtonElement;

const selectLectureTheme = document.getElementById("select-lecture-theme") as HTMLSelectElement;

// Dialogs
const modalPrompt = document.getElementById("modal-prompt") as HTMLDialogElement;
const modalPromptTitle = document.getElementById("modal-prompt-title") as HTMLHeadingElement;
const modalPromptDesc = document.getElementById("modal-prompt-desc") as HTMLParagraphElement;
const modalPromptInput = document.getElementById("modal-prompt-input") as HTMLInputElement;
const modalPromptError = document.getElementById("modal-prompt-error") as HTMLParagraphElement;

const modalThemeEditor = document.getElementById("modal-theme-editor") as HTMLDialogElement;
const inputThemeId = document.getElementById("theme-id-input") as HTMLInputElement;
const checkboxSyncFrontmatter = document.getElementById("theme-sync-frontmatter") as HTMLInputElement;
const textareaThemeCss = document.getElementById("theme-css-textarea") as HTMLTextAreaElement;

const elToastRegion = document.getElementById("toast-region") as HTMLDivElement;
const modalRecover = document.getElementById("modal-recover") as HTMLDialogElement;
const elRecoverList = document.getElementById("modal-recover-list") as HTMLUListElement;
const elToastLiveRegion = document.getElementById("toast-live-region") as HTMLDivElement;

const modalHelp = document.getElementById("modal-help") as HTMLDialogElement;
const modalLogs = document.getElementById("modal-logs") as HTMLDialogElement;
const elActivityLogList = document.getElementById("activity-log-list") as HTMLDivElement;
const btnClearLogs = document.getElementById("btn-clear-logs") as HTMLButtonElement;
const modalUnsavedClose = document.getElementById("modal-unsaved-close") as HTMLDialogElement;
const modalUnsavedDesc = document.getElementById("modal-unsaved-desc") as HTMLParagraphElement;
const modalExternalChange = document.getElementById("modal-external-change") as HTMLDialogElement;
const modalExternalChangeDesc = document.getElementById(
  "modal-external-change-desc"
) as HTMLParagraphElement;

const modalUpdater = document.getElementById("modal-updater") as HTMLDialogElement;
const elUpdaterTitle = document.getElementById("updater-title") as HTMLHeadingElement;
const elUpdaterMessage = document.getElementById("updater-message") as HTMLParagraphElement;
const elUpdaterNotes = document.getElementById("updater-notes") as HTMLPreElement;
const elUpdaterProgressWrap = document.getElementById("updater-progress-wrap") as HTMLDivElement;
const elUpdaterProgressLabel = document.getElementById("updater-progress-label") as HTMLLabelElement;
const elUpdaterProgress = document.getElementById("updater-progress") as HTMLProgressElement;
const btnUpdaterInstall = document.getElementById("btn-updater-install") as HTMLButtonElement;
const btnUpdaterClose = document.getElementById("btn-updater-close") as HTMLButtonElement;

let findReplaceController: FindReplaceController | null = null;
let workspaceSearch: WorkspaceSearchController | null = null;
let fileExplorer: FileExplorerController | null = null;
let editorTabBar: EditorTabBarController | null = null;
let settingsController: SettingsController | null = null;
let outlineQuickJump: OutlineQuickJumpController | null = null;
let editorPreviewSync: EditorPreviewSyncController | null = null;
let pendingUpdate: Update | null = null;

// ============================================================================
// Modern Web Guidance: <dialog closedby="any"> Fallback & Dark Mode Toggle
// ============================================================================

/** ダイアログの表示中は、背後の文書やタブを操作しない */
function isModalOpen(): boolean {
  return document.querySelector("dialog:modal") !== null;
}

function setupDialogFallbacks(): void {
  // キャンセルを submit にすると、入力欄での Enter がキャンセル扱いになるため、ボタンとして閉じる
  document.addEventListener("click", (e) => {
    const btn = e.target instanceof Element ? e.target.closest("[data-dialog-cancel]") : null;
    btn?.closest("dialog")?.close("cancel");
  });
  if (!("closedBy" in HTMLDialogElement.prototype)) {
    const outside = (e: PointerEvent, dialog: HTMLDialogElement) => {
      const r = dialog.getBoundingClientRect();
      return (
        e.clientX < r.left ||
        e.clientX > r.right ||
        e.clientY < r.top ||
        e.clientY > r.bottom
      );
    };
    for (const dialog of document.querySelectorAll<HTMLDialogElement>('dialog[closedby="any"]')) {
      let pressedOutside = false;
      dialog.addEventListener("pointerdown", (e) => {
        pressedOutside = outside(e, dialog);
      });
      dialog.addEventListener("pointerup", (e) => {
        if (pressedOutside && outside(e, dialog) && dialog.getAttribute("closedby") === "any") {
          dialog.close();
        }
      });
    }
  }
}

/** 入力ダイアログ。`validate` がメッセージを返すあいだは閉じずに、その内容を表示する */
function promptModal(
  title: string,
  desc: string,
  defaultValue = "",
  validate: (value: string) => string | null = () => null
): Promise<string | null> {
  return new Promise((resolve) => {
    modalPromptTitle.textContent = title;
    modalPromptDesc.textContent = desc;
    modalPromptInput.value = defaultValue;
    modalPromptError.hidden = true;
    modalPrompt.returnValue = "";

    const onSubmit = (e: Event) => {
      const error = validate(modalPromptInput.value.trim());
      if (!error) return;
      e.preventDefault();
      modalPromptError.textContent = error;
      modalPromptError.hidden = false;
      modalPromptInput.select();
    };
    const onClose = () => {
      modalPrompt.removeEventListener("submit", onSubmit);
      const ret = modalPrompt.returnValue;
      modalPrompt.returnValue = "";
      resolve(ret === "ok" ? modalPromptInput.value.trim() || null : null);
    };

    modalPrompt.addEventListener("submit", onSubmit);
    modalPrompt.addEventListener("close", onClose, { once: true });
    modalPrompt.showModal();
    modalPromptInput.focus();
    modalPromptInput.select();
  });
}

function announceToastMessage(text: string): void {
  const docWithAriaNotify = document as Document & {
    ariaNotify?: (message: string, options?: { priority?: "normal" | "high" }) => void;
  };
  if (typeof docWithAriaNotify.ariaNotify === "function") {
    try {
      docWithAriaNotify.ariaNotify(text, { priority: "normal" });
      return;
    } catch {
      // Fallback to ARIA live region below
    }
  }
  elToastLiveRegion.textContent = "";
  window.setTimeout(() => {
    elToastLiveRegion.textContent = text;
  }, 20);
}

function openToastRegionPopover(): void {
  elToastRegion.classList.add("is-open");
  if (typeof elToastRegion.showPopover === "function") {
    try {
      if (!elToastRegion.matches(":popover-open")) {
        elToastRegion.showPopover();
      }
    } catch {
      // Ignore if already open or unsupported
    }
  }
}

function closeToastRegionPopoverIfEmpty(): void {
  if (elToastRegion.childElementCount > 0) return;
  elToastRegion.classList.remove("is-open");
  if (typeof elToastRegion.hidePopover === "function") {
    try {
      if (elToastRegion.matches(":popover-open")) {
        elToastRegion.hidePopover();
      }
    } catch {
      // Ignore if already closed
    }
  }
}

interface ToastAction {
  label: string;
  onClick: () => void;
  /** クリック後に通知を閉じる（既定 true） */
  dismiss?: boolean;
}

interface ActionToastOptions {
  path?: string;
  actions?: ToastAction[];
  /** エラー通知は自動で消さない */
  variant?: "info" | "error";
  /** 自動で消さずに、閉じるまで残す */
  sticky?: boolean;
}

function showExportToast(title: string, message: string, outputPath: string): void {
  showActionToast(title, message, {
    path: outputPath,
    actions: [
      { label: "開く", onClick: () => void openExportedFile(outputPath) },
      { label: "Finder / エクスプローラーで表示", onClick: () => void revealInExplorer(outputPath) },
    ],
  });
}

async function openExportedFile(path: string): Promise<void> {
  try {
    await invoke("open_exported_file", { path });
  } catch (err) {
    reportError("ファイルを開けませんでした", err);
  }
}

function showActionToast(title: string, message: string, opts: ActionToastOptions = {}): void {
  const priorFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;

  const isError = opts.variant === "error";
  const toastKey = `${title}\n${message}`;
  // 同じ通知が続いたときに、積み重ならないようにする
  for (const old of elToastRegion.querySelectorAll<HTMLElement>(".toast-item")) {
    if (old.dataset.key === toastKey) old.remove();
  }
  const toast = document.createElement("div");
  toast.dataset.key = toastKey;
  toast.className = isError ? "toast-item is-error" : "toast-item";
  toast.setAttribute("role", isError ? "alert" : "status");

  const header = document.createElement("div");
  header.className = "toast-header";

  const titleEl = document.createElement("div");
  titleEl.className = "toast-title";
  titleEl.textContent = title;

  const closeBtn = document.createElement("button");
  closeBtn.type = "button";
  closeBtn.className = "toast-close-btn";
  closeBtn.setAttribute("aria-label", "通知を閉じる");
  closeBtn.title = "閉じる";
  closeBtn.textContent = "✕";

  header.appendChild(titleEl);
  header.appendChild(closeBtn);
  toast.appendChild(header);

  if (message) {
    const msgEl = document.createElement("p");
    msgEl.className = "toast-message";
    msgEl.textContent = message;
    toast.appendChild(msgEl);
  }

  if (opts.path) {
    const pathEl = document.createElement("div");
    pathEl.className = "toast-path";
    pathEl.textContent = opts.path;
    pathEl.title = opts.path;
    toast.appendChild(pathEl);
  }

  const actionList = opts.actions ?? [];
  if (actionList.length > 0) {
    const actions = document.createElement("div");
    actions.className = "toast-actions";
    for (const action of actionList) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "toast-action-btn";
      btn.textContent = action.label;
      btn.addEventListener("click", () => {
        action.onClick();
        if (action.dismiss !== false) dismiss(true);
      });
      actions.appendChild(btn);
    }
    toast.appendChild(actions);
  }

  let dismissTimer: number | null = null;
  let isHovered = false;
  let isFocused = false;
  let dismissed = false;

  const clearTimer = (): void => {
    if (dismissTimer !== null) {
      window.clearTimeout(dismissTimer);
      dismissTimer = null;
    }
  };

  const dismiss = (manual: boolean): void => {
    if (dismissed) return;
    dismissed = true;
    clearTimer();

    const wasFocused = toast.contains(document.activeElement);
    const nextToast =
      (toast.nextElementSibling as HTMLElement | null) ??
      (toast.previousElementSibling as HTMLElement | null);

    toast.classList.add("is-closing");
    window.setTimeout(() => {
      toast.remove();
      closeToastRegionPopoverIfEmpty();
      if (manual && wasFocused) {
        const nextBtn = nextToast?.querySelector<HTMLElement>("button");
        if (nextBtn) {
          nextBtn.focus();
        } else if (priorFocus && priorFocus.isConnected) {
          priorFocus.focus();
        }
      }
    }, 160);
  };

  const scheduleDismiss = (delayMs = 6500): void => {
    clearTimer();
    if (isHovered || isFocused || dismissed || isError || opts.sticky) return;
    dismissTimer = window.setTimeout(() => {
      dismiss(false);
    }, delayMs);
  };

  closeBtn.addEventListener("click", () => dismiss(true));
  toast.addEventListener("pointerenter", () => {
    isHovered = true;
    clearTimer();
  });
  toast.addEventListener("pointerleave", () => {
    isHovered = false;
    scheduleDismiss(3000);
  });
  toast.addEventListener("focusin", () => {
    isFocused = true;
    clearTimer();
  });
  toast.addEventListener("focusout", () => {
    isFocused = toast.contains(document.activeElement);
    if (!isFocused) {
      scheduleDismiss(3000);
    }
  });

  elToastRegion.appendChild(toast);
  openToastRegionPopover();
  scheduleDismiss(6500);

  const announcement = actionList.length > 0
    ? `${title}。${message} 操作ボタンがあります。`
    : `${title}。${message}`;
  announceToastMessage(announcement);
}

function toggleColorScheme(): void {
  const systemDark = window.matchMedia("(prefers-color-scheme: dark)").matches;
  const pref = getColorSchemePreference();
  const rendered = pref === "system" ? (systemDark ? "dark" : "light") : pref;
  const target = rendered === "dark" ? "light" : "dark";
  // OS の設定と同じになる場合は「自動」に戻す
  setColorSchemePreference(target === (systemDark ? "dark" : "light") ? "system" : target);
  setStatus(`アプリUIを ${target === "dark" ? "ダーク" : "ライト"} モードに切り替えました`);
}

// ============================================================================
// Lecture CSS Theme Management (Presets + themes/*.css + Frontmatter Sync)
// ============================================================================

async function loadThemes(): Promise<void> {
  try {
    const themes = await invoke<ThemeInfo[]>("list_themes", {
      workspacePath: state.workspacePath,
    });
    state.themes = themes;
    renderThemeSelector();
    applyLectureThemeToPreview(themeForCurrentTab(elEditor.value));
  } catch (err) {
    console.warn("Failed to load themes:", err);
  }
}

function renderThemeSelector(): void {
  selectLectureTheme.innerHTML = "";
  for (const t of state.themes) {
    const opt = document.createElement("option");
    opt.value = t.id;
    opt.textContent = t.is_builtin ? t.name : `${t.name} (カスタム)`;
    if (t.id === state.currentThemeId) {
      opt.selected = true;
    }
    selectLectureTheme.appendChild(opt);
  }
}

const DEFAULT_THEME_ID = "handout";
/**
 * タブごとに選んだテーマと、そのときのフロントマターの `theme:`。
 * 指定が変わったとき（書き換え・取り消し・保存せずに閉じた場合など）は、フロントマターに従う
 */
const tabThemes = new Map<string, { theme: string; declared: string | null }>();
/** タブごとに「一時適用」したカスタム CSS */
const tabInlineCss = new Map<string, string>();
/** 編集中ファイルのフロントマター `theme:` */
let lastFrontmatterTheme: string | null = null;

function currentInlineCss(): string {
  return tabInlineCss.get(currentTabKey()) ?? "";
}

function findTheme(id: string | null | undefined): ThemeInfo | undefined {
  return id ? state.themes.find((t) => t.id.toLowerCase() === id.toLowerCase()) : undefined;
}

/** 表示・出力に使うテーマ: タブで選んだテーマ → フロントマター → 既定 */
function themeForCurrentTab(markdown: string): string {
  const key = currentTabKey();
  const declared = frontmatterTheme(markdown);
  if (declared !== lastFrontmatterTheme) {
    lastFrontmatterTheme = declared;
    tabInlineCss.delete(key);
  }
  const chosen = tabThemes.get(key);
  if (chosen && chosen.declared !== declared) tabThemes.delete(key);
  return (findTheme(tabThemes.get(key)?.theme) ?? findTheme(declared))?.id ?? DEFAULT_THEME_ID;
}

function applyLectureThemeToPreview(themeId: string): void {
  const cleanId = themeId.trim().replace(/\.css$/i, "") || "default";
  const found =
    state.themes.find((t) => t.id.toLowerCase() === cleanId.toLowerCase()) ??
    state.themes[0];

  const resolvedId = found ? found.id : "default";
  const baseCss = found ? found.css : "";

  state.currentThemeId = resolvedId;
  if (selectLectureTheme.value !== resolvedId) {
    selectLectureTheme.value = resolvedId;
  }

  const inlineCss = currentInlineCss();
  const combinedCss = inlineCss
    ? `${baseCss}\n/* Inline Custom CSS Override */\n${inlineCss}`
    : baseCss;

  elPreviewThemeStyle.textContent = combinedCss;
  elPreviewContent.setAttribute("data-lecture-theme", resolvedId);
  const declared = lastFrontmatterTheme;
  const unknown = declared !== null && state.themes.length > 0 && !findTheme(declared);
  elActiveThemeIndicator.textContent = unknown
    ? `Theme: ${resolvedId}（「${declared}」が見つかりません）`
    : `Theme: ${resolvedId}`;
  elActiveThemeIndicator.classList.toggle("status-warning", unknown);
  btnClearInlineCss.hidden = !inlineCss;
}

/**
 * Markdown先頭のフロントマター (`--- ... ---`) 内の `theme: xxx` を更新・追加する
 * (CRLF 改行およびファイル末尾の `---` にも対応)
 */
function updateMarkdownFrontmatterTheme(newThemeId: string, insertIfMissing: boolean): void {
  const raw = elEditor.value;
  const eol = raw.includes("\r\n") ? "\r\n" : "\n";
  const startMatch = /^---\r?\n/.exec(raw);
  if (!startMatch) {
    if (!insertIfMissing) return;
    const added = `---${eol}theme: ${newThemeId}${eol}---${eol}${eol}`;
    const { start, end } = currentSelection();
    replaceEditorRangeWithUndo(added, 0, 0, start + added.length, end + added.length, { reveal: false });
    return;
  }

  const yamlStart = startMatch[0].length;
  const rest = raw.slice(yamlStart);
  const endMatch = /(?:^|\r?\n)---(?:\r?\n|$)/.exec(rest);
  if (!endMatch) return;

  const yamlEnd = yamlStart + endMatch.index;
  const frontmatterEnd = yamlStart + endMatch.index + endMatch[0].length;
  const yamlPart = raw.slice(yamlStart, yamlEnd);
  const lines = yamlPart.length > 0 ? yamlPart.split(/\r?\n/) : [];

  let foundThemeLine = false;
  const updatedLines = lines.map((line) => {
    if (/^\s*theme\s*:/i.test(line)) {
      foundThemeLine = true;
      const comment = /\s#.*$/.exec(line)?.[0] ?? "";
      return `theme: ${newThemeId}${comment}`;
    }
    return line;
  });

  if (!foundThemeLine) {
    if (!insertIfMissing) return;
    updatedLines.push(`theme: ${newThemeId}`);
  }

  const hadTrailingNewline = /\r?\n$/.test(endMatch[0]);
  const nextFrontmatter = `---${eol}${updatedLines.join(eol)}${eol}---${hadTrailingNewline ? eol : ""}`;
  const currentFrontmatter = raw.slice(0, frontmatterEnd);
  if (nextFrontmatter !== currentFrontmatter) {
    const { start, end } = currentSelection();
    const move = (offset: number) =>
      offset >= frontmatterEnd
        ? offset + nextFrontmatter.length - frontmatterEnd
        : Math.min(offset, nextFrontmatter.length);
    replaceEditorRangeWithUndo(nextFrontmatter, 0, frontmatterEnd, move(start), move(end), { reveal: false });
  }
}

function openCustomThemeEditorModal(): void {
  const current =
    state.themes.find((t) => t.id === state.currentThemeId) ?? state.themes[0];
  if (current) {
    inputThemeId.value = current.is_builtin ? `${current.id}-custom` : current.id;
    textareaThemeCss.value = currentInlineCss() || current.css;
  }
  modalThemeEditor.returnValue = "";
  modalThemeEditor.showModal();
  textareaThemeCss.focus();
}

/** 同名のテーマがあるときのエラーの先頭（themes.rs の THEME_EXISTS_PREFIX と同じ） */
const THEME_EXISTS_PREFIX = "THEME_EXISTS:";

async function handleThemeEditorModalClose(): Promise<void> {
  const action = modalThemeEditor.returnValue;
  modalThemeEditor.returnValue = "";
  if (!action || action === "cancel") return;

  const customCssText = textareaThemeCss.value;
  const targetId = inputThemeId.value.trim().replace(/\.css$/i, "") || "custom-theme";

  if (action === "apply-only") {
    tabInlineCss.set(currentTabKey(), customCssText);
    applyLectureThemeToPreview(state.currentThemeId);
    setStatus("カスタム CSS をこの資料のプレビューと出力に一時適用しました");
    return;
  }

  if (action === "save-theme") {
    try {
      const save = (overwrite: boolean) =>
        invoke<ThemeInfo>("save_custom_theme", {
          workspacePath: state.workspacePath,
          themeId: targetId,
          cssContent: customCssText,
          overwrite,
        });
      const editing = findTheme(state.currentThemeId);
      let saved: ThemeInfo;
      try {
        saved = await save(editing?.is_builtin === false && editing.id === targetId);
      } catch (err) {
        if (!String(err).startsWith(THEME_EXISTS_PREFIX)) throw err;
        const fileName = String(err).slice(THEME_EXISTS_PREFIX.length);
        const confirmed = await confirmOverwrite(
          `themes/${fileName} は既にあります。編集中の CSS で上書きしますか？`,
          "同じ名前のテーマがあります",
          "上書き保存"
        );
        if (!confirmed) {
          // 編集した CSS を失わないよう、入力した内容のまま編集画面へ戻す
          modalThemeEditor.showModal();
          return;
        }
        saved = await save(true);
      }
      const key = currentTabKey();
      tabInlineCss.delete(key);
      await loadThemes();

      if (checkboxSyncFrontmatter.checked) {
        updateMarkdownFrontmatterTheme(saved.id, true);
      }
      lastFrontmatterTheme = frontmatterTheme(elEditor.value);
      tabThemes.set(key, { theme: saved.id, declared: lastFrontmatterTheme });
      void compileCurrentMarkdown();
      scheduleBackupAndSession();
      setStatus(`カスタムテーマ themes/${basenameFromPath(saved.file_path ?? `${saved.id}.css`)} を保存し適用しました`);
    } catch (err) {
      reportError("カスタムテーマを保存できませんでした", err);
    }
  }
}

// ============================================================================
// Editor & Preview Sync
// ============================================================================

function updateCursorPosIndicator(): void {
  const { line, col } = getCursorLineCol(elEditor);
  elEditorCursorPos.textContent = `行 ${line}, 列 ${col}`;
}

// 折り返し表示でも本文の各行と位置がそろうよう、行番号ごとに折り返し後の高さを与える
const lineGutter = createLineGutter(elEditor, elLineNumbers);
const editorMarks = createEditorMarks(elEditor, elEditorMarks);

function updateLineNumbersAndStats(): void {
  const text = elEditor.value;
  const lines = text.split("\n").length;
  const chars = text.length;

  lineGutter.update();
  elEditorStats.textContent = `${lines} 行 · ${chars} 文字`;
  elEditorHighlight.innerHTML = highlightLectureMarkdown(text);
  elEditorHighlight.scrollTop = elEditor.scrollTop;
  elEditorHighlight.scrollLeft = elEditor.scrollLeft;
  updateCursorPosIndicator();
  findReplaceController?.refreshMatches();
}

/** タブごとの自動保存タイマー（タブを切り替えても、切り替え前のタブの保存を取り消さない） */
const autoSaveTimers = new Map<string, number>();
/** 外部変更の確認で上書きを取りやめたファイル。手動で保存するまで自動保存しない */
const autoSavePaused = new Set<string>();

function clearAutoSaveTimer(tabId: string): void {
  const timer = autoSaveTimers.get(tabId);
  if (timer === undefined) return;
  window.clearTimeout(timer);
  autoSaveTimers.delete(tabId);
}

function clearAllAutoSaveTimers(): void {
  for (const tabId of [...autoSaveTimers.keys()]) clearAutoSaveTimer(tabId);
}

/** 自動保存を予約する（指定がなければ表示中のタブ） */
function scheduleAutoSave(id?: string): void {
  const tab = id ? editorTabBar?.getTab(id) : editorTabBar?.getActiveTab();
  if (!tab) return;
  clearAutoSaveTimer(tab.id);
  const settings = settingsController?.getSettings();
  if (!settings?.autoSave || !tab.filePath || !tab.isDirty) return;
  const tabId = tab.id;
  autoSaveTimers.set(
    tabId,
    window.setTimeout(() => {
      autoSaveTimers.delete(tabId);
      const latest = editorTabBar?.getTab(tabId);
      if (!settingsController?.getSettings().autoSave || !latest?.isDirty || !latest.filePath) return;
      if (autoSavePaused.has(latest.id) || quitting) return;
      // 保存するかどうかを確認している間は書き込まない（取りやめたら、あらためて保存する）
      if (modalUnsavedClose.open) {
        scheduleAutoSave(latest.id);
        return;
      }
      void saveTabToDisk(latest.id, { auto: true });
    }, settings.autoSaveDelayMs)
  );
}

/** 今の本文を「無題」のタブにする */
function adoptUntitledDocument(): EditorTabDocument {
  if (!editorTabBar) throw new Error("タブの準備ができていません");
  const tab = editorTabBar.adoptUntitledTab(captureEditorSnapshot());
  state.currentFilePath = "";
  state.currentFileName = tab.fileName;
  if (elCurrentFileIndicator) elCurrentFileIndicator.textContent = tab.fileName;
  return tab;
}

/**
 * 表示中の文書の未保存状態を更新する。ファイルを開いていないときの入力は「無題」のタブとして扱う。
 * `edited: false` はタブの表示だけで、編集はしていないことを示す（自動保存を始めない）
 */
function markDirty(dirty: boolean, opts: { edited?: boolean } = {}): void {
  if (dirty && editorTabBar && !editorTabBar.getActiveTab()) {
    if (elEditor.value === "") return;
    adoptUntitledDocument();
  }
  const activeTab = editorTabBar?.getActiveTab() ?? null;
  // 空に戻した無題の文書には、保存するものがない
  if (dirty && activeTab && isUntitledId(activeTab.id) && elEditor.value === "") {
    editorTabBar?.updateActiveSnapshot({ content: "" });
    dirty = false;
  }
  state.isDirty = dirty;
  if (dirty) {
    editorTabBar?.updateActiveSnapshot({ content: elEditor.value });
    if (elSaveStatusBadge) {
      elSaveStatusBadge.textContent = "Modified";
      elSaveStatusBadge.className = "status-badge dirty";
      elSaveStatusBadge.title = "未保存の変更があります（クリックで保存 Cmd+S / Ctrl+S）";
    }
  } else {
    if (!restoringSession && activeTab) sessionStore.clearBackup(activeTab.id);
    if (elSaveStatusBadge) {
      elSaveStatusBadge.textContent = "Saved";
      elSaveStatusBadge.className = "status-badge saved";
      elSaveStatusBadge.title = "保存済み（クリックで上書き保存 Cmd+S / Ctrl+S）";
    }
    if (activeTab) clearAutoSaveTimer(activeTab.id);
  }
  editorTabBar?.setTabDirty(dirty);
  if (dirty) {
    if (opts.edited !== false) scheduleAutoSave();
    scheduleBackupAndSession();
  }
  updateWindowTitle();
}

const APP_TITLE = "Lectern";
let lastWindowTitle = "";

/** ウィンドウタイトルに「● ファイル名 — フォルダ名」を表示する（● は未保存の変更あり） */
function updateWindowTitle(): void {
  const folder = basenameFromPath(state.workspacePath || "");
  const parts: string[] = [];
  if (state.currentFileName) {
    parts.push(`${state.isDirty ? "● " : ""}${state.currentFileName}`);
  }
  if (folder) parts.push(folder);
  parts.push(APP_TITLE);
  const title = parts.join(" — ");
  if (title === lastWindowTitle) return;
  lastWindowTitle = title;
  document.title = title;
  void getCurrentWindow()
    .setTitle(title)
    .catch(() => {});
}

interface ActivityLogEntry {
  time: string;
  message: string;
}

const MAX_ACTIVITY_LOGS = 200;
const activityLogs: ActivityLogEntry[] = [];

function formatCurrentTime(): string {
  const now = new Date();
  return now.toLocaleTimeString("ja-JP", { hour12: false });
}

function renderActivityLogs(): void {
  elActivityLogList.innerHTML = "";
  if (activityLogs.length === 0) {
    const empty = document.createElement("div");
    empty.className = "activity-log-empty";
    empty.textContent = "ログはまだありません";
    elActivityLogList.appendChild(empty);
    return;
  }

  for (const entry of activityLogs) {
    const row = document.createElement("div");
    row.className = "activity-log-entry";

    const timeSpan = document.createElement("span");
    timeSpan.className = "activity-log-time";
    timeSpan.textContent = entry.time;

    const msgSpan = document.createElement("span");
    msgSpan.className = "activity-log-msg";
    msgSpan.textContent = entry.message;

    row.appendChild(timeSpan);
    row.appendChild(msgSpan);
    elActivityLogList.appendChild(row);
  }
}

function openActivityLogsModal(): void {
  renderActivityLogs();
  modalLogs.returnValue = "";
  modalLogs.showModal();
}

function setStatus(msg: string): void {
  activityLogs.unshift({ time: formatCurrentTime(), message: msg });
  if (activityLogs.length > MAX_ACTIVITY_LOGS) {
    activityLogs.length = MAX_ACTIVITY_LOGS;
  }
  if (modalLogs.open) {
    renderActivityLogs();
  }
}

/** 失敗を画面の通知とアクティビティログの両方で知らせる */
function reportError(title: string, err: unknown, opts: { actions?: ToastAction[] } = {}): void {
  const detail = err instanceof Error ? err.message : String(err);
  setStatus(`${title}: ${detail}`);
  showActionToast(title, detail, { variant: "error", actions: opts.actions });
}

let compileTimer: number | null = null;
let compileGeneration = 0;
let activeCompilePromise: Promise<void> | null = null;

function scheduleCompile(): void {
  if (compileTimer !== null) {
    window.clearTimeout(compileTimer);
  }
  compileTimer = window.setTimeout(() => {
    compileTimer = null;
    void compileCurrentMarkdown();
  }, 120);
}

async function flushPendingCompile(): Promise<void> {
  if (compileTimer !== null) {
    window.clearTimeout(compileTimer);
    compileTimer = null;
    await compileCurrentMarkdown();
    return;
  }
  if (activeCompilePromise) {
    await activeCompilePromise;
  }
}

function getCurrentBaseDir(): string | null {
  if (state.currentFilePath) {
    const normalized = state.currentFilePath.replace(/\\/g, "/");
    const lastSlash = normalized.lastIndexOf("/");
    if (lastSlash > 0) {
      return state.currentFilePath.substring(0, lastSlash);
    }
  }
  return state.workspacePath || null;
}

async function compileCurrentMarkdown(): Promise<void> {
  const gen = ++compileGeneration;
  const markdown = elEditor.value;
  const themeId = themeForCurrentTab(markdown);
  const task = (async () => {
    try {
      const res = await invoke<CompileResult>("compile_markdown", {
        markdown,
        mode: state.mode,
        themeId,
        baseDir: getCurrentBaseDir(),
        workspacePath: state.workspacePath || null,
      });
      if (gen !== compileGeneration) return;

      state.lastCompileResult = res;
      state.totalSlides = Math.max(1, res.slide_count);
      if (state.currentSlideIndex >= state.totalSlides) {
        state.currentSlideIndex = state.totalSlides - 1;
      }

      applyLectureThemeToPreview(themeId);
      // 1 枚に収まらないスライドは内側でスクロールするので、作り直した後に位置を戻す
      const scrolled = Array.from(elPreviewContent.querySelectorAll(".lecture-slide"), (el) => el.scrollTop);
      const restoreSlideScroll = () => {
        elPreviewContent.querySelectorAll(".lecture-slide").forEach((el, i) => {
          if (scrolled[i]) el.scrollTop = scrolled[i];
        });
      };
      setLectureHtml(elPreviewContent, res.html);
      scopeLectureStyles(elPreviewContent);
      markMissingImages(elPreviewContent, res.missing_images ?? []);
      updateMissingImagesIndicator(res.missing_images ?? []);
      elCompileTime.textContent = `レンダリング: ${res.elapsed_ms} ms`;
      updateSlideVisibility({ scroll: false });
      restoreSlideScroll();

      const renderErrors = await renderMathAndDiagrams(elPreviewContent, () => gen !== compileGeneration);
      if (gen !== compileGeneration) return;
      updateRenderErrorsIndicator(renderErrors);

      updateSlideVisibility({ scroll: false });
      restoreSlideScroll();
    } catch (err) {
      if (gen !== compileGeneration) return;
      console.error("Compile error:", err);
      setStatus(`変換エラー: ${String(err)}`);
    }
  })();

  activeCompilePromise = task;
  try {
    await task;
  } finally {
    if (activeCompilePromise === task) {
      activeCompilePromise = null;
    }
  }
}

/** スライドは出力と同じ 1120px 幅で組み、プレビューの幅に合わせて縮小表示する */
function updateSlideScale(): void {
  const { paddingLeft, paddingRight } = getComputedStyle(elPreviewViewport);
  const width = elPreviewViewport.clientWidth - parseFloat(paddingLeft) - parseFloat(paddingRight);
  if (width <= 0) return;
  elPreviewContent.style.setProperty("--slide-scale", String(Math.min(1, width / SLIDE_WIDTH_PX)));
}
new ResizeObserver(updateSlideScale).observe(elPreviewViewport);

/** 選んでいるスライドを表示に反映する。一覧表示では、印を付けて見える位置までスクロールする */
function updateSlideVisibility(opts: { scroll?: boolean } = {}): void {
  if (state.mode !== "slide") {
    elSlideNav.hidden = true;
    return;
  }

  elSlideNav.hidden = false;
  elSlideCounter.textContent = `${state.currentSlideIndex + 1} / ${state.totalSlides}`;

  const slides = elPreviewContent.querySelectorAll<HTMLElement>(".lecture-slide");
  slides.forEach((slideEl, idx) => {
    const isCurrent = idx === state.currentSlideIndex;
    slideEl.classList.toggle("hidden-slide", state.slideSingleView && !isCurrent);
    slideEl.classList.toggle("is-current-slide", !state.slideSingleView && isCurrent);
  });
  if (!state.slideSingleView && opts.scroll !== false) {
    slides[state.currentSlideIndex]?.scrollIntoView({ block: "nearest" });
  }
}

/** 表示中のタブの識別子（保存済みなら正規化したパス）。タブがなければ空文字 */
function currentTabKey(): string {
  return editorTabBar?.getActiveTab()?.id ?? "";
}

/** タブごとに手動で選んだ表示モード（フロントマターの `mode:` より優先） */
const tabModes = new Map<string, RenderMode>();
/** 編集中ファイルのフロントマター `mode:`（書き換えられたら表示モードを追従させる） */
let lastFrontmatterMode: RenderMode | null = null;

/** ツールバー / メニューからの切り替え: このタブの表示モードとして記憶する */
function chooseRenderMode(mode: RenderMode): void {
  const key = currentTabKey();
  if (key) tabModes.set(key, mode);
  setRenderMode(mode);
  scheduleBackupAndSession();
}

/** 各タブを最後に表示したモード（指定のないファイルが、別タブのモードを引き継がないように） */
const tabShownModes = new Map<string, RenderMode>();

/** タブを表示するときのモード: 手動選択 → フロントマター → そのタブを最後に表示したモード → 現在のモード */
function preferredRenderMode(key: string, content: string): RenderMode {
  return tabModes.get(key) ?? frontmatterMode(content) ?? tabShownModes.get(key) ?? state.mode;
}

/** 入力でフロントマターの `mode:` が変わったら、その指定に切り替える */
function followFrontmatterModeEdit(): void {
  const declared = frontmatterMode(elEditor.value);
  if (declared === lastFrontmatterMode) return;
  lastFrontmatterMode = declared;
  if (!declared) return;
  tabModes.delete(currentTabKey());
  if (declared !== state.mode) {
    applyRenderModeUi(declared);
    setStatus(`フロントマターの指定により${declared === "slide" ? "スライド" : "ドキュメント"}表示に切り替えました`);
  }
}

function setRenderMode(mode: RenderMode): void {
  applyRenderModeUi(mode);
  void compileCurrentMarkdown();
}

function applyRenderModeUi(mode: RenderMode): void {
  state.mode = mode;
  const key = currentTabKey();
  if (key) tabShownModes.set(key, mode);
  if (mode === "document") {
    btnModeDoc.classList.add("active");
    btnModeSlide.classList.remove("active");
    elPreviewViewport.className = "preview-viewport mode-document";
  } else {
    btnModeSlide.classList.add("active");
    btnModeDoc.classList.remove("active");
    elPreviewViewport.className = "preview-viewport mode-slide";
  }
  btnModeDoc.setAttribute("aria-pressed", String(mode === "document"));
  btnModeSlide.setAttribute("aria-pressed", String(mode === "slide"));
}

// ============================================================================
// Workspace & File Browser Operations (VSCode-style File Explorer)
// ============================================================================

function normalizePathForCompare(p: string): string {
  return p.replace(/\\/g, "/").replace(/\/+$/, "");
}

function basenameFromPath(p: string): string {
  const norm = normalizePathForCompare(p);
  const idx = norm.lastIndexOf("/");
  return idx >= 0 ? norm.slice(idx + 1) : norm;
}

/** `baseDir` からの相対パスを、`..` を含まないパスにする */
function resolveRelativePath(baseDir: string, relative: string): string {
  const parts = normalizePathForCompare(baseDir).split("/");
  for (const part of relative.replace(/\\/g, "/").split("/")) {
    if (part === "..") parts.pop();
    else if (part && part !== ".") parts.push(part);
  }
  return parts.join("/");
}

function clearCurrentOpenFile(): void {
  state.currentFilePath = "";
  state.currentFileName = "";
  updateWindowTitle();
  setEditorBaseline("");
  if (elCurrentFileIndicator) elCurrentFileIndicator.textContent = "未選択";
  markDirty(false);
  updateLineNumbersAndStats();
  elPreviewContent.innerHTML = "";
  state.lastCompileResult = null;
  updateMissingImagesIndicator([]);
  updateRenderErrorsIndicator([]);
  state.totalSlides = 1;
  state.currentSlideIndex = 0;
  updateSlideVisibility();
}

function captureEditorSnapshot(): EditorTabSnapshot {
  return {
    content: elEditor.value,
    scrollTop: elEditor.scrollTop,
    scrollLeft: elEditor.scrollLeft,
    selectionStart: elEditor.selectionStart ?? 0,
    selectionEnd: elEditor.selectionEnd ?? 0,
    slideIndex: state.currentSlideIndex,
    previewScrollTop: elPreviewViewport.scrollTop,
  };
}

// ============================================================================
// Disk I/O with external-change detection
// ============================================================================

interface FileWithMeta {
  content: string;
  mtime_ms: number | null;
  has_bom: boolean;
}

const fileMtimes = new FileMtimeTracker();
const exportHistory = new ExportHistory(typeof localStorage === "undefined" ? null : localStorage);
const sessionStore = new SessionStore(
  typeof localStorage === "undefined" ? null : localStorage,
  {
    list: () => invoke<string[]>("list_unsaved_backups"),
    write: (key, json) => invoke("write_unsaved_backup", { key, json }),
    remove: (key) => invoke("remove_unsaved_backup", { key }),
  },
  (err) => reportError("未保存の変更をバックアップできませんでした", err)
);

async function readFileTracked(filePath: string): Promise<string> {
  const res = await invoke<FileWithMeta>("read_markdown_file_with_meta", { filePath });
  const { content, format } = decodeText(res.content, res.has_bom);
  fileMtimes.record(filePath, res.mtime_ms);
  fileMtimes.setFormat(filePath, format);
  return content;
}

/** 読み取り専用のファイルを上書きしてよいと答えたファイル（保存のたびに確認しない） */
const readonlyAccepted = new Set<string>();

/** ファイルごとの保存処理。保存中に次の保存が始まると、直前の自分の保存を外部変更と誤認するため順に行う */
const pendingWrites = new Map<string, Promise<unknown>>();

interface WriteOptions {
  /** 保存ダイアログで上書きを確認済み。外部での変更を確かめず、改行や BOM は `format` に従う */
  replace?: { format: TextFormat | undefined };
}

function pauseAutoSave(tabId: string, displayName: string): void {
  autoSavePaused.add(tabId);
  if (!settingsController?.getSettings().autoSave) return;
  showActionToast(
    `「${displayName}」の自動保存を止めています`,
    "手動で保存するか、タブを閉じて開き直すと再開します。"
  );
}

/**
 * 名前の変更と削除。書き込み中のファイルがあれば終わるのを待ち、済むまで次の保存を始めない
 * （変更前の場所に書き込んで、ファイルを作り直さないように）
 */
let entryOperation: Promise<unknown> = Promise.resolve();

function runEntryOperation<T>(path: string, run: () => Promise<T>): Promise<T> {
  const key = normalizeTabPath(path);
  const writes = [...pendingWrites].filter(([k]) => k === key || k.startsWith(key + "/")).map(([, p]) => p);
  const previous = entryOperation;
  const task = Promise.allSettled([previous, ...writes]).then(run);
  entryOperation = task.catch(() => {});
  return task;
}

/** 「別名で保存」で書き込み中のタブ。終わるまで、元のファイルへの保存を始めない */
const savingAs = new Map<string, Promise<unknown>>();

async function writeFileTracked(
  filePath: string,
  content: string,
  displayName: string,
  opts: WriteOptions = {}
): Promise<boolean> {
  const key = normalizeTabPath(filePath);
  const previous = pendingWrites.get(key) ?? Promise.resolve();
  const task = previous.catch(() => {}).then(() => writeFileChecked(filePath, content, displayName, opts));
  pendingWrites.set(key, task);
  try {
    return await task;
  } finally {
    if (pendingWrites.get(key) === task) pendingWrites.delete(key);
  }
}

/**
 * Saves `content`, refusing to silently overwrite a file that another application changed,
 * recreate one that was deleted or moved, or replace a read-only one: the user is asked first.
 * Returns false when the user cancels. Other I/O errors are thrown.
 */
async function writeFileChecked(
  filePath: string,
  content: string,
  displayName: string,
  { replace }: WriteOptions
): Promise<boolean> {
  const key = normalizeTabPath(filePath);
  const format = replace ? replace.format : fileMtimes.getFormat(filePath);
  const accepted = new Set<SaveObstacle>(readonlyAccepted.has(key) ? ["readonly"] : []);
  for (;;) {
    try {
      const mtime = await invoke<number | null>("save_markdown_file", {
        filePath,
        content: encodeText(content, format),
        expectedMtimeMs: replace ? null : fileMtimes.get(filePath),
        accepted: acceptedPrefixes(accepted),
      });
      fileMtimes.record(filePath, mtime);
      fileMtimes.setFormat(filePath, format);
      break;
    } catch (err) {
      const obstacle = saveObstacle(err);
      if (!obstacle || accepted.has(obstacle)) throw err;
      if (!(await confirmSaveObstacle(obstacle, displayName))) {
        if (!replace) pauseAutoSave(key, displayName);
        setStatus(`保存を中止しました: ${displayName}`);
        return false;
      }
      accepted.add(obstacle);
      if (obstacle === "readonly") readonlyAccepted.add(key);
    }
  }
  autoSavePaused.delete(key);
  const tab = editorTabBar?.findTabByPath(filePath);
  if (tab?.isMissing) {
    editorTabBar?.setTabMissing(false, tab.id);
    void refreshFileList();
  }
  workspaceSearch?.refresh();
  return true;
}

/** 開いているすべてのファイルについて、他のアプリによる変更・削除を確かめる（ウィンドウに戻ったとき） */
async function checkExternalChanges(): Promise<void> {
  const missing: string[] = [];
  for (const { id } of editorTabBar?.getTabs() ?? []) {
    if (await checkExternalChange(id)) missing.push(editorTabBar?.getTab(id)?.fileName ?? id);
  }
  if (missing.length === 0) return;
  reportError(
    missing.length === 1
      ? `「${missing[0]}」が見つかりません`
      : `${missing.length} 件のファイルが見つかりません`,
    `${missing.length === 1 ? "" : `${missing.join("、")}。`}他のアプリで削除または名前の変更・移動が行われた可能性があります。内容は未保存の状態で残しています`
  );
  void refreshFileList();
}

/** ファイルが見つからなくなったとき、編集していなかったタブの内容（戻ってきた内容に合わせてよいかの判定用） */
const cleanWhenMissing = new Map<string, string>();

/**
 * Reloads a tab whose file changed on disk, unless it has unsaved edits (saving those will prompt).
 * Returns true when the file has just been found missing; the tab is then kept as unsaved.
 */
async function checkExternalChange(tabId: string): Promise<boolean> {
  const filePath = editorTabBar?.getTab(tabId)?.filePath;
  if (!filePath || pendingWrites.has(normalizeTabPath(filePath))) return false;
  try {
    const diskMtime = await invoke<number | null>("get_file_mtime", { filePath });
    /** 確認中に入力・保存・改名・タブを閉じる操作があれば null */
    const current = (): EditorTabDocument | null => {
      const tab = editorTabBar?.getTab(tabId);
      return tab && tab.filePath === filePath && !pendingWrites.has(tab.id) ? tab : null;
    };
    const tab = current();
    if (!tab) return false;
    if (diskMtime === null) {
      if (tab.isMissing || fileMtimes.get(filePath) === null) return false;
      editorTabBar?.setTabMissing(true, tab.id);
      autoSavePaused.add(tab.id);
      clearAutoSaveTimer(tab.id);
      if (!tab.isDirty) cleanWhenMissing.set(tab.id, currentTabContent(tab));
      if (editorTabBar?.getActiveTab()?.id === tab.id) markDirty(true);
      else editorTabBar?.setTabDirty(true, tab.id);
      return true;
    }

    const reappeared = Boolean(tab.isMissing);
    if (!reappeared && (tab.isDirty || !fileMtimes.hasExternalChange(filePath, diskMtime))) return false;
    const { content: raw, mtime_ms, has_bom } = await invoke<FileWithMeta>(
      "read_markdown_file_with_meta",
      { filePath }
    );
    const { content, format } = decodeText(raw, has_bom);
    // 読み込み中に変わっていれば反映しない。更新時刻も記録せず、保存時の確認に任せる
    const latest = current();
    if (!latest) return false;
    if (reappeared) {
      editorTabBar?.setTabMissing(false, latest.id);
      autoSavePaused.delete(latest.id);
      const untouched = cleanWhenMissing.get(latest.id) === currentTabContent(latest);
      cleanWhenMissing.delete(latest.id);
      if (currentTabContent(latest) !== content && !untouched) return false;
      fileMtimes.record(filePath, mtime_ms);
      fileMtimes.setFormat(filePath, format);
      if (currentTabContent(latest) !== content) showReloadedContent(latest, content);
      markTabSaved(latest.id, content);
      return false;
    }
    if (latest.isDirty) return false;
    fileMtimes.record(filePath, mtime_ms);
    fileMtimes.setFormat(filePath, format);
    if (currentTabContent(latest) !== content) showReloadedContent(latest, content);
  } catch (err) {
    reportError("外部での変更を読み込めませんでした", err);
  }
  return false;
}

/** 外部で変更された内容をタブに反映する（カーソルとスクロールの位置は保ち、元に戻す操作もできる） */
function showReloadedContent(tab: EditorTabDocument, content: string): void {
  const isActive = editorTabBar?.getActiveTab()?.id === tab.id;
  if (isActive) {
    const { selectionStart, selectionEnd, scrollTop } = elEditor;
    recordEdit(content);
    setEditorBaseline(content);
    const max = content.length;
    elEditor.setSelectionRange(Math.min(selectionStart, max), Math.min(selectionEnd, max));
    elEditor.scrollTop = scrollTop;
    tab.content = content;
    tab.savedContent = content;
    markDirty(false);
    updateLineNumbersAndStats();
    scheduleCompile();
  } else {
    const at = { start: tab.selectionStart, end: tab.selectionEnd };
    tab.history?.record(tab.content, content, at, at);
    tab.content = content;
    tab.savedContent = content;
  }
  setStatus(`外部での変更を読み込みました: ${tab.fileName}`);
}

/** タブの現在の内容（表示中のタブはエディタの内容） */
function currentTabContent(tab: EditorTabDocument): string {
  return editorTabBar?.getActiveTab()?.id === tab.id ? elEditor.value : tab.content;
}

/** タブの識別子ごとに覚えている表示の状態 */
const perTabState = (): Map<string, unknown>[] => [tabModes, tabShownModes, tabThemes, tabInlineCss];

function copyTabState(fromId: string, toId: string): void {
  for (const map of perTabState()) {
    if (map.has(fromId)) map.set(toId, map.get(fromId));
  }
}

function forgetTabState(id: string, isDir = false): void {
  for (const map of perTabState()) {
    for (const k of [...map.keys()]) {
      if (k === id || (isDir && k.startsWith(id + "/"))) map.delete(k);
    }
  }
}

/** 同じ場所に別のファイルができるとき、そこを指していたタブの内容を「無題」のタブとして残す */
function detachTab(tabId: string): void {
  editorTabBar?.updateActiveSnapshot(captureEditorSnapshot());
  const detached = editorTabBar?.detachTab(tabId);
  if (!detached) return;
  const { oldId, tab } = detached;
  copyTabState(oldId, tab.id);
  forgetTabState(oldId);
  clearAutoSaveTimer(oldId);
  autoSavePaused.delete(oldId);
  cleanWhenMissing.delete(oldId);
  sessionStore.setBackup(tab.id, tab.content, null, Date.now(), tab.originalPath);
  sessionStore.clearBackup(oldId);
  if (editorTabBar?.getActiveTab()?.id === tab.id) {
    state.currentFilePath = "";
    markDirty(true, { edited: false });
  }
  setStatus(`「${tab.fileName}」の未保存の内容を、保存先のないタブとして残しました`);
}

/** 新しく作ったファイルと同じ場所を指すタブがあれば片付け、新しいファイルを開けるようにする */
async function releasePathForNewFile(filePath: string): Promise<void> {
  const tab = editorTabBar?.findTabByPath(filePath);
  fileMtimes.forget(filePath);
  if (!tab) forgetTabState(normalizeTabPath(filePath));
  else if (tab.isDirty || tab.isMissing) detachTab(tab.id);
  else {
    forgetTabState(tab.id);
    await editorTabBar?.closeTab(tab.id);
  }
}

/** 保存した内容から変わっていないタブだけを保存済みにする（保存中の入力を保存済みと扱わない） */
function markTabSaved(tabId: string, savedContent: string): void {
  const tab = editorTabBar?.getTab(tabId);
  if (!tab) return;
  tab.savedContent = savedContent;
  if (currentTabContent(tab) !== savedContent) return;
  tab.content = savedContent;
  if (editorTabBar?.getActiveTab()?.id === tab.id) {
    markDirty(false);
  } else {
    editorTabBar?.setTabDirty(false, tab.id);
    clearAutoSaveTimer(tab.id);
  }
  sessionStore.clearBackup(tab.id);
}

/** タブを保存する。無題の文書は保存先を選んでもらう。保存できなければ false */
async function saveTabToDisk(tabId: string, opts: { auto?: boolean } = {}): Promise<boolean> {
  // 名前の変更や「別名で保存」の途中なら、保存先が決まるのを待つ
  await entryOperation;
  await savingAs.get(editorTabBar?.getTab(tabId)?.id ?? tabId)?.catch(() => {});
  const tab = editorTabBar?.getTab(tabId);
  if (!tab) return false;
  if (!tab.filePath) return saveTabAs(tabId);
  const { fileName, filePath } = tab;
  const content = currentTabContent(tab);
  try {
    if (!(await writeFileTracked(filePath, content, fileName))) return false;
  } catch (err) {
    reportError(`「${fileName}」を${opts.auto ? "自動" : ""}保存できませんでした`, err);
    return false;
  }
  markTabSaved(tabId, content);
  setStatus(`${opts.auto ? "自動保存しました" : "保存しました"}: ${fileName}`);
  return true;
}

/** 保存先を選んで保存し、タブをそのファイルに切り替える（カーソルやスクロールの位置は保つ） */
async function saveTabAs(tabId: string): Promise<boolean> {
  const tab = editorTabBar?.getTab(tabId);
  if (!editorTabBar || !tab) return false;
  let moved: EditorTabDocument | null = null;
  try {
    const picked = await invoke<string | null>("pick_markdown_save_path", {
      currentPath: tab.filePath || tab.originalPath || null,
      workspacePath: state.workspacePath,
    });
    if (!picked) {
      setStatus("名前を付けて保存をキャンセルしました");
      return false;
    }
    const pickedKey = normalizeTabPath(picked);
    if (pickedKey === normalizeTabPath(tab.filePath)) return await saveTabToDisk(tabId);

    const newName = basenameFromPath(picked);
    const other = editorTabBar.findTabByPath(picked);
    if (other?.isDirty && !(await confirmReplaceDirtyTab(newName))) {
      setStatus("名前を付けて保存をキャンセルしました");
      return false;
    }
    const latest = editorTabBar.getTab(tabId);
    if (!latest) return false;
    const content = currentTabContent(latest);
    const { id: oldId, filePath: oldPath } = latest;
    // 上書きの確認は保存ダイアログで済んでいるので、既知の更新時刻による競合チェックは行わない
    const write = writeFileTracked(picked, content, newName, {
      replace: { format: fileMtimes.getFormat(oldPath) },
    }).then(async (written) => {
      if (!written) return false;
      // 保存先のファイルを別タブで開いていた場合、その内容は今書き込んだもので置き換わる
      if (other && editorTabBar?.getTab(other.id)) {
        editorTabBar.setTabDirty(false, other.id);
        await editorTabBar.closeTab(other.id);
      }
      sessionStore.clearBackup(oldId);
      clearAutoSaveTimer(oldId);
      autoSavePaused.delete(oldId);
      copyTabState(oldId, pickedKey);
      if (isUntitledId(oldId)) forgetTabState(oldId);
      moved = editorTabBar?.assignTabPath(oldId, picked, newName) ?? null;
      markTabSaved(pickedKey, content);
      return true;
    });
    savingAs.set(oldId, write);
    let saved: boolean;
    try {
      saved = await write;
    } finally {
      savingAs.delete(oldId);
    }
    if (!saved) return false;
    if (moved && editorTabBar.getActiveTab()?.id === pickedKey) {
      state.currentFilePath = picked;
      state.currentFileName = newName;
      if (elCurrentFileIndicator) elCurrentFileIndicator.textContent = newName;
      updateWindowTitle();
      // 画像の相対パスの基準が変わるため、プレビューを作り直す
      scheduleCompile();
    }
    if (state.workspacePath) await refreshFileList();
    else await loadWorkspace(dirnameOf(picked), { autoOpen: false });
    if (moved && editorTabBar.getActiveTab()?.id === pickedKey) {
      void fileExplorer?.setActiveFile(picked, { reveal: true });
    }
    setStatus(`名前を付けて保存しました: ${newName}`);
    return true;
  } catch (err) {
    reportError("保存できませんでした", err);
    return false;
  }
}

async function saveAllDirtyTabs(): Promise<boolean> {
  if (!editorTabBar) return true;
  editorTabBar.updateActiveSnapshot(captureEditorSnapshot());
  let allSaved = true;
  for (const { id } of editorTabBar.getDirtyTabs()) {
    if (!(await saveTabToDisk(id))) allSaved = false;
  }
  // 保存中に入力された分が残っていれば、保存しきれていない
  return allSaved && !editorTabBar.hasDirtyTabs();
}

/** 未保存のタブを代表する名前（確認ダイアログ用） */
function describeDirtyTabs(dirtyTabs: EditorTabDocument[]): string {
  const first = dirtyTabs[0]?.fileName ?? state.currentFileName;
  return dirtyTabs.length > 1 ? `「${first}」ほか ${dirtyTabs.length - 1} 件のタブ` : `「${first}」`;
}

/**
 * すべてのタブを閉じる操作の前に、未保存の変更を保存するか確認する。
 * 取りやめた場合と、保存できなかったファイルがある場合は false（呼び出し側は操作を中止する）
 */
async function resolveUnsavedTabs(action: keyof typeof UNSAVED_PROMPT_TEXT): Promise<boolean> {
  if (!editorTabBar) return true;
  editorTabBar.updateActiveSnapshot(captureEditorSnapshot());
  const dirtyTabs = editorTabBar.getDirtyTabs();
  if (dirtyTabs.length === 0) return true;
  if (action === "switch-folder" && settingsController?.getSettings().autoSave && dirtyTabs.every((t) => t.filePath)) {
    return saveAllDirtyTabs();
  }
  const choice = await confirmUnsavedBeforeClose({ label: describeDirtyTabs(dirtyTabs), action });
  if (choice === "cancel") return false;
  if (choice === "save") return saveAllDirtyTabs();
  for (const tab of dirtyTabs) sessionStore.clearBackup(tab.id);
  return true;
}

/** 最後にフォルダを開こうとした操作の番号（読み込みの遅いフォルダが、後から選んだフォルダに割り込まないように） */
let workspaceRequest = 0;

/**
 * 作業フォルダを切り替える。未保存の変更を処理できなかったときや、フォルダを読み込めないときは、
 * 今のフォルダとタブをそのまま残して false を返す
 */
/** 実際に始めた切り替えの番号。途中で別のフォルダへ切り替えられたら、古い方の復元をやめる */
let switchTurn = 0;

async function switchWorkspace(
  dirPath: string,
  opts: { autoOpen?: boolean; onUnavailable?: () => void } = {}
): Promise<boolean> {
  if (state.workspacePath && normalizeTabPath(dirPath) === normalizeTabPath(state.workspacePath)) {
    return loadWorkspace(dirPath, { autoOpen: opts.autoOpen });
  }
  const request = ++workspaceRequest;
  try {
    await invoke<ExplorerFileEntry[]>("list_workspace_files", { workspacePath: dirPath });
    if (request !== workspaceRequest) return false;
  } catch (err) {
    if (request !== workspaceRequest) return false;
    opts.onUnavailable?.();
    reportError("フォルダを開けませんでした", err);
    return false;
  }
  if (!(await resolveUnsavedTabs("switch-folder"))) {
    setStatus("フォルダの切り替えを中止しました");
    return false;
  }
  if (request !== workspaceRequest) return false;
  const turn = ++switchTurn;
  const isCurrent = (): boolean => turn === switchTurn;
  // 閉じる前のタブの並びを、次にこのフォルダを開くときのために残す
  const session = currentSession();
  if (session) sessionStore.saveSession(session);
  openRequest++;
  restoringSession = true;
  let ok = false;
  try {
    editorTabBar?.clearAllTabs();
    closedTabs.length = 0;
    clearAllAutoSaveTimers();
    clearCurrentOpenFile();
    ok = await loadWorkspace(dirPath, { autoOpen: false });
    if (ok && isCurrent()) await restoreTabs(sessionStore.loadWorkspaceSession(dirPath), isCurrent);
    if (ok && isCurrent() && !state.currentFilePath && opts.autoOpen !== false) await openFirstMarkdownInWorkspace();
  } finally {
    if (isCurrent()) restoringSession = false;
  }
  if (!isCurrent()) return false;
  if (ok) persistSession();
  workspaceSearch?.refresh();
  return ok;
}

async function applyActiveTab(tab: EditorTabDocument | null): Promise<void> {
  if (!tab) {
    clearCurrentOpenFile();
    void fileExplorer?.setActiveFile("", { reveal: false });
    return;
  }

  state.currentFilePath = tab.filePath;
  state.currentFileName = tab.fileName;
  updateWindowTitle();
  state.currentSlideIndex = tab.slideIndex;

  tab.history ??= new EditHistory();
  setEditorBaseline(tab.content);
  lastFrontmatterMode = frontmatterMode(tab.content);
  lastFrontmatterTheme = frontmatterTheme(tab.content);
  const tabMode = preferredRenderMode(tab.id, tab.content);
  applyRenderModeUi(tabMode);
  if (elCurrentFileIndicator) elCurrentFileIndicator.textContent = tab.fileName;
  markDirty(tab.isDirty, { edited: false });
  updateLineNumbersAndStats();

  // Restore cursor & scroll positions for this tab
  const maxPos = tab.content.length;
  const selStart = Math.min(tab.selectionStart, maxPos);
  const selEnd = Math.min(tab.selectionEnd, maxPos);
  try {
    elEditor.setSelectionRange(selStart, selEnd);
  } catch {
    // Ignore selection errors when textarea is hidden/unfocused
  }
  elEditor.scrollTop = tab.scrollTop;
  elEditor.scrollLeft = tab.scrollLeft;
  elLineNumbers.scrollTop = tab.scrollTop;
  elEditorHighlight.scrollTop = tab.scrollTop;
  elEditorHighlight.scrollLeft = tab.scrollLeft;
  updateCursorPosIndicator();

  // Sync active highlight in file explorer
  void fileExplorer?.setActiveFile(tab.filePath, { reveal: true });

  // Render ONLY the active tab in the preview pane
  await compileCurrentMarkdown();
  if (editorTabBar && editorTabBar.getActiveTab()?.id !== tab.id) return;

  if (state.mode === "document") {
    elPreviewViewport.scrollTop = tab.previewScrollTop;
  } else {
    state.currentSlideIndex = Math.max(
      0,
      Math.min(tab.slideIndex, Math.max(0, state.totalSlides - 1))
    );
    updateSlideVisibility();
  }
}

let reportedUnsaved = false;
/** メニュー以外から終了されたときに確認できるよう、未保存の変更の有無をアプリ本体に知らせる */
function reportUnsavedState(): void {
  const unsaved = !quitting && (editorTabBar?.hasDirtyTabs() ?? false);
  if (unsaved === reportedUnsaved) return;
  reportedUnsaved = unsaved;
  void invoke("set_unsaved_state", { unsaved }).catch(() => {});
}

/** 閉じたタブ（最後に閉じたものが末尾）。内容は開き直すときにディスクから読む */
const closedTabs: Array<Pick<EditorTabDocument, "filePath" | "fileName" | "selectionStart" | "selectionEnd" | "scrollTop" | "slideIndex">> = [];
const MAX_CLOSED_TABS = 20;

function rememberClosedTab(tab: EditorTabDocument): void {
  const { filePath, fileName, selectionStart, selectionEnd, scrollTop, slideIndex } = tab;
  closedTabs.push({ filePath, fileName, selectionStart, selectionEnd, scrollTop, slideIndex });
  if (closedTabs.length > MAX_CLOSED_TABS) closedTabs.shift();
}

async function reopenClosedTab(): Promise<void> {
  let closed = closedTabs.pop();
  while (closed && editorTabBar?.findTabByPath(closed.filePath)) closed = closedTabs.pop();
  if (!closed) {
    showActionToast("開き直せるタブはありません", "このフォルダで閉じたタブを、新しいものから順に開き直せます。");
    return;
  }
  const { filePath, fileName, ...position } = closed;
  if (!(await openFile(filePath, fileName))) return;
  const tab = editorTabBar?.findTabByPath(filePath);
  if (!tab || editorTabBar?.getActiveTab()?.id !== tab.id) return;
  Object.assign(tab, position);
  await applyActiveTab(tab);
  elEditor.focus({ preventScroll: true });
}

/** 最近開いたファイル（新しいものが先頭）。素早く開く画面の並び順に使う */
let recentFiles: string[] = [];

function rememberRecentFile(): void {
  const path = editorTabBar?.getActiveTab()?.filePath;
  if (!path || recentFiles[0] === path) return;
  recentFiles = [path, ...recentFiles.filter((p) => p !== path)].slice(0, 50);
}

const elPreviewEmpty = document.getElementById("preview-empty");

/** 開いている資料がないときは、次にできることをプレビューの場所に示す */
function updateEmptyState(): void {
  if (elPreviewEmpty) elPreviewEmpty.hidden = !state.workspacePath || (editorTabBar?.getTabs().length ?? 0) > 0;
}

/** 「フォルダを開く」と最近開いたフォルダのメニュー */
function setupOpenMenu(): void {
  const menu = document.getElementById("open-menu");
  const button = document.getElementById("btn-open-menu");
  if (!menu || !button) return;
  const addItem = (label: string, detail: string, run: () => void): void => {
    const item = document.createElement("button");
    item.type = "button";
    item.className = "export-menu-item";
    item.setAttribute("role", "menuitem");
    const text = document.createElement("span");
    text.className = "export-menu-label";
    text.textContent = label;
    if (detail) {
      const small = document.createElement("small");
      small.className = "export-menu-detail";
      small.textContent = detail;
      small.title = detail;
      text.append(small);
    }
    item.append(text);
    item.addEventListener("click", () => {
      (menu as HTMLElement).hidePopover();
      run();
    });
    menu.append(item);
  };
  menu.addEventListener("beforetoggle", (ev) => {
    if ((ev as ToggleEvent).newState !== "open") return;
    menu.replaceChildren();
    addItem("フォルダを開く...", "", () => void openFolderFlow());
    const others = recentWorkspaces.filter((p) => !samePath(p, state.workspacePath));
    if (others.length === 0) return;
    const separator = document.createElement("div");
    separator.className = "export-menu-separator";
    separator.setAttribute("role", "separator");
    menu.append(separator);
    for (const path of others) addItem(basenameFromPath(path), path, () => void openRecentWorkspacePath(path));
  });
  menu.addEventListener("toggle", (ev) => {
    if ((ev as ToggleEvent).newState !== "open") return;
    const rect = button.getBoundingClientRect();
    menu.style.top = `${Math.round(rect.bottom + 4)}px`;
    menu.style.left = `${Math.round(Math.max(8, rect.left))}px`;
    menu.querySelector("button")?.focus();
  });
  menu.addEventListener("keydown", moveMenuFocus);
  elPreviewEmpty?.addEventListener("click", (ev) => {
    const action = (ev.target as Element).closest<HTMLElement>("[data-empty-action]")?.dataset.emptyAction;
    if (action === "new") void createNewFileFlow();
    else if (action === "open") void openFolderFlow();
    else if (action === "manual") openUserManualModal();
  });
}

/** メニューの項目を ↑↓ で移動する */
function moveMenuFocus(ev: KeyboardEvent): void {
  if (ev.key !== "ArrowDown" && ev.key !== "ArrowUp") return;
  ev.preventDefault();
  const items = [...(ev.currentTarget as HTMLElement).querySelectorAll<HTMLButtonElement>(".export-menu-item:not(:disabled)")];
  const idx = items.indexOf(document.activeElement as HTMLButtonElement);
  items[(idx + (ev.key === "ArrowDown" ? 1 : items.length - 1)) % items.length]?.focus();
}

let quickOpen: ReturnType<typeof createQuickOpen> | null = null;

function openQuickOpen(): void {
  quickOpen ??= createQuickOpen({
    listFiles: async () =>
      state.workspacePath
        ? await invoke<QuickOpenFile[]>("list_markdown_files", { dir: state.workspacePath, recursive: true })
        : [],
    getRecent: () => recentFiles,
    onOpen: (file) => {
      void openFile(file.path, basenameFromPath(file.path)).then((ok) => {
        if (ok) elEditor.focus({ preventScroll: true });
      });
    },
    onError: (err) => reportError("ファイルの一覧を読み込めませんでした", err),
  });
  quickOpen.open();
}

function setupEditorTabBar(): EditorTabBarController {
  return createEditorTabBar({
    container: elEditorTabsBar,
    getActiveSnapshot: captureEditorSnapshot,
    onActivateTab: async (tab) => {
      await applyActiveTab(tab);
    },
    onConfirmCloseDirty: async (tab) => {
      const choice = await confirmUnsavedBeforeClose({
        label: `「${tab.fileName}」`,
        action: "close-tab",
      });
      if (choice === "discard") sessionStore.clearBackup(tab.id);
      return choice;
    },
    onSaveTab: async (tab) => {
      return await saveTabToDisk(tab.id);
    },
    onNewFile: () => {
      void createNewFileFlow();
    },
    onTabClosed: (tab) => {
      clearAutoSaveTimer(tab.id);
      autoSavePaused.delete(tab.id);
      cleanWhenMissing.delete(tab.id);
      if (isUntitledId(tab.id)) forgetTabState(tab.id);
      else rememberClosedTab(tab);
    },
    onChange: () => {
      updateEmptyState();
      rememberRecentFile();
      reportUnsavedState();
      scheduleBackupAndSession();
    },
  });
}

function setupFileExplorer(): FileExplorerController {
  return createFileExplorer({
    treeEl: elFileTree,
    getWorkspacePath: () => state.workspacePath,
    getActiveFilePath: () => state.currentFilePath,
    listDirectory: (dirPath) =>
      invoke<ExplorerFileEntry[]>("list_workspace_files", {
        workspacePath: dirPath,
      }),
    onOpenFile: async (filePath, fileName) => {
      await openFile(filePath, fileName);
    },
    onOpenWorkspace: async (dirPath) => {
      await switchWorkspace(dirPath);
    },
    onNavigateParent: async () => {
      await navigateToParentDirectory();
    },
    onCreateFile: async (parentDir, fileName) => {
      const created = await invoke<string | null>("create_markdown_file", {
        workspacePath: parentDir,
        fileName,
        initialContent: null,
        templateRoot: state.workspacePath,
      });
      if (created) await releasePathForNewFile(created);
      return created;
    },
    onCreateFolder: async (parentDir, folderName) => {
      return await invoke<string>("create_folder", {
        parentDir,
        name: folderName,
      });
    },
    onRenameEntry: async (oldPath, newName) => {
      return await runEntryOperation(oldPath, async () => {
        const newPath = await invoke<string>("rename_workspace_entry", { oldPath, newName });
        applyEntryRenamed(oldPath, newPath);
        return newPath;
      });
    },
    onDeleteEntry: async (targetPath, displayName, isDir) => {
      const kindLabel = isDir ? "フォルダ" : "ファイル";
      const key = normalizeTabPath(targetPath);
      const unsaved = (editorTabBar?.getDirtyTabs() ?? []).filter(
        (t) => t.id === key || (isDir && t.id.startsWith(key + "/"))
      );
      const unsavedNote =
        unsaved.length > 0
          ? `開いている ${unsaved.length} 件のファイルに未保存の変更があります。その変更は失われます。`
          : "";
      const confirmed = await confirmOverwrite(
        `「${displayName}」${isDir ? "とその中身" : ""}をゴミ箱へ移動しますか？${unsavedNote}`,
        `${kindLabel}をゴミ箱へ移動`,
        "ゴミ箱へ移動"
      );
      if (!confirmed) return false;
      return await runEntryOperation(targetPath, () => deleteEntry(targetPath, displayName, isDir));
    },
    onBatchExport: (dirPath) => openBatchExport(dirPath),
    onRevealInExplorer: async (targetPath) => {
      await revealInExplorer(targetPath);
    },
    onUnsupportedFile: (entry) =>
      showActionToast(`「${entry.name}」はエディタでは開けません`, "開けるのは Markdown（.md / .markdown）だけです。", {
        actions: [{ label: "Finder / エクスプローラーで表示", onClick: () => void revealInExplorer(entry.path) }],
      }),
    onStatus: (msg) => setStatus(msg),
    onError: reportError,
  });
}

/** ゴミ箱へ移す。使えなければ、完全に削除してよいか確認する */
async function deleteEntry(targetPath: string, displayName: string, isDir: boolean): Promise<boolean> {
  const remove = async (permanent: boolean): Promise<void> => {
    await invoke("delete_workspace_entry", { targetPath, permanent });
    applyEntryDeleted(targetPath, isDir);
    setStatus(`${permanent ? "削除しました" : "ゴミ箱へ移動しました"}: ${displayName}`);
  };
  try {
    await remove(false);
    return true;
  } catch (err) {
    if (!String(err).startsWith("ゴミ箱へ移動できませんでした")) {
      reportError(`「${displayName}」を削除できませんでした`, err);
      return false;
    }
    const permanent = await confirmOverwrite(
      `${String(err)}。ゴミ箱を使わずに完全に削除しますか？ この操作は元に戻せません。`,
      "ゴミ箱を使えません",
      "完全に削除"
    );
    if (!permanent) return false;
  }
  try {
    await remove(true);
    return true;
  } catch (err) {
    reportError(`「${displayName}」を削除できませんでした`, err);
    return false;
  }
}

/** 名前の変更を、開いているタブと、パスごとに覚えている情報に反映する（フォルダなら配下も） */
function applyEntryRenamed(oldPath: string, newPath: string): void {
  if (!editorTabBar) return;
  editorTabBar.updateActiveSnapshot(captureEditorSnapshot());
  const tabState = { tabs: editorTabBar.getTabs(), activeTabId: null };
  for (const id of renameCollisions(tabState, oldPath, newPath, true)) detachTab(id);

  fileMtimes.forget(newPath, true);
  fileMtimes.rename(oldPath, newPath, true);
  exportHistory.rename(oldPath, newPath, true);
  const oldKey = normalizeTabPath(oldPath);
  const newKey = normalizeTabPath(newPath);
  const renamed = (k: string): string | null =>
    k === oldKey || k.startsWith(oldKey + "/") ? newKey + k.slice(oldKey.length) : null;
  for (const map of [...perTabState(), cleanWhenMissing as Map<string, unknown>]) {
    for (const [k, v] of [...map]) {
      const next = renamed(k);
      if (next === null) continue;
      map.delete(k);
      map.set(next, v);
    }
  }
  for (const set of [autoSavePaused, readonlyAccepted]) {
    for (const k of [...set]) {
      const next = renamed(k);
      if (next === null) continue;
      set.delete(k);
      set.add(next);
    }
  }
  sessionStore.renameBackup(oldPath, newPath, true);
  for (const closed of closedTabs) {
    const next = renamed(normalizeTabPath(closed.filePath));
    if (next !== null) Object.assign(closed, { filePath: next, fileName: basenameFromPath(next) });
  }
  const active = editorTabBar.handleEntryRenamed(oldPath, newPath, true);
  if (!active) return;
  state.currentFilePath = active.filePath;
  state.currentFileName = active.fileName;
  updateWindowTitle();
  if (elCurrentFileIndicator) elCurrentFileIndicator.textContent = active.fileName;
}

function applyEntryDeleted(deletedPath: string, isDir: boolean): void {
  fileMtimes.forget(deletedPath, isDir);
  sessionStore.clearBackup(deletedPath, isDir);
  editorTabBar?.handleEntryDeleted(deletedPath, isDir);
  forgetTabState(normalizeTabPath(deletedPath), isDir);
  const key = normalizeTabPath(deletedPath);
  const gone = (p: string): boolean => normalizeTabPath(p) === key || normalizeTabPath(p).startsWith(key + "/");
  for (let i = closedTabs.length - 1; i >= 0; i--) if (gone(closedTabs[i].filePath)) closedTabs.splice(i, 1);
}

// ============================================================================
// Session restore & unsaved-change backups
// ============================================================================

/** セッション復元中は、タブを開く処理で未保存バックアップを消さない */
let restoringSession = false;
/** 終了が決まった後は、破棄した変更をバックアップし直さない */
let quitting = false;
let sessionSaveTimer: number | null = null;
let sessionSaveSince = 0;
const SESSION_SAVE_DELAY_MS = 1000;
const SESSION_SAVE_MAX_WAIT_MS = 5000;

function persistSession(): void {
  if (!editorTabBar || !state.workspacePath || restoringSession || quitting) return;
  const session = currentSession();
  for (const tab of editorTabBar.getTabs()) {
    if (tab.isDirty) {
      sessionStore.setBackup(tab.id, tab.content, fileMtimes.get(tab.id), Date.now(), tab.originalPath);
    }
  }
  if (session) sessionStore.saveSession(session);
}

/** 開いているタブと、それぞれの位置・表示の状態 */
function currentSession(): SessionState | null {
  if (!editorTabBar || !state.workspacePath || restoringSession) return null;
  editorTabBar.updateActiveSnapshot(captureEditorSnapshot());
  const tabs = editorTabBar.getTabs().filter((t) => t.filePath);
  return {
    workspacePath: state.workspacePath,
    tabs: tabs.map((t) => ({
      filePath: t.filePath,
      selectionStart: t.selectionStart,
      selectionEnd: t.selectionEnd,
      scrollTop: t.scrollTop,
      slideIndex: t.slideIndex,
      mode: tabModes.get(normalizeTabPath(t.filePath)),
      theme: tabThemes.get(normalizeTabPath(t.filePath))?.theme,
      themeFor: tabThemes.get(normalizeTabPath(t.filePath))?.declared ?? undefined,
    })),
    activePath: editorTabBar.getActiveTab()?.filePath ?? null,
  };
}

/** 編集が落ち着いたら、未保存内容のバックアップと開いているタブの一覧を保存する */
function scheduleBackupAndSession(): void {
  if (restoringSession) return;
  if (sessionSaveTimer !== null) window.clearTimeout(sessionSaveTimer);
  else sessionSaveSince = Date.now();
  // 入力が続いていても、一定の間隔ではバックアップする
  const delay = Math.min(SESSION_SAVE_DELAY_MS, sessionSaveSince + SESSION_SAVE_MAX_WAIT_MS - Date.now());
  sessionSaveTimer = window.setTimeout(() => {
    sessionSaveTimer = null;
    persistSession();
  }, Math.max(0, delay));
}

function samePath(a: string, b: string): boolean {
  return normalizeTabPath(a) === normalizeTabPath(b);
}

/** 保存した作業状態のタブを、カーソル・スクロール位置を含めて開き直す */
async function restoreTabs(session: SessionState | null, isCurrent: () => boolean = () => true): Promise<void> {
  if (!editorTabBar) return;
  if (session && samePath(session.workspacePath, state.workspacePath)) {
    const missing: string[] = [];
    for (const saved of session.tabs) {
      if (!isCurrent()) return;
      if (saved.mode) tabModes.set(normalizeTabPath(saved.filePath), saved.mode);
      if (saved.theme) {
        tabThemes.set(normalizeTabPath(saved.filePath), { theme: saved.theme, declared: saved.themeFor ?? null });
      }
      const name = basenameFromPath(saved.filePath);
      if (!(await openFile(saved.filePath, name, { silentError: true }))) missing.push(name);
    }
    if (!isCurrent()) return;
    if (missing.length > 0) {
      setStatus(`前回開いていたファイルを開けませんでした: ${missing.join(", ")}`);
      showActionToast("前回開いていたファイルが見つかりません", missing.join("\n"));
    }
    // タブを開くたびに直前のタブの位置が上書きされるため、すべて開いてからまとめて戻す
    for (const saved of session.tabs) {
      const tab = editorTabBar.findTabByPath(saved.filePath);
      if (!tab) continue;
      tab.selectionStart = saved.selectionStart;
      tab.selectionEnd = saved.selectionEnd;
      tab.scrollTop = saved.scrollTop;
      tab.slideIndex = saved.slideIndex;
    }
    const target =
      (session.activePath && editorTabBar.findTabByPath(session.activePath)) ||
      editorTabBar.getActiveTab();
    if (target) {
      const current = editorTabBar.getActiveTab();
      if (current && current.id !== target.id) {
        // 現在のタブの位置は復元した値のまま残す（ライブのエディタ状態で上書きしない）
        editorTabBar.activateTab(target.id, { ...current });
      } else {
        await applyActiveTab(target);
      }
    }
  }
}

/** 起動時に、前回のタブを開き直し、未保存の変更があれば復旧を提案する */
async function restoreSession(session: SessionState | null): Promise<void> {
  if (!editorTabBar) return;
  restoringSession = true;
  try {
    await restoreTabs(session);
    if (!state.currentFilePath) {
      await openFirstMarkdownInWorkspace();
    }
  } finally {
    restoringSession = false;
  }
  await offerUnsavedRecovery();
  persistSession();
}

async function openFirstMarkdownInWorkspace(): Promise<void> {
  if (!state.workspacePath) return;
  try {
    const entries = await invoke<ExplorerFileEntry[]>("list_workspace_files", {
      workspacePath: state.workspacePath,
    });
    const firstMd = entries.find((e) => !e.is_dir && e.can_open);
    if (firstMd) await openFile(firstMd.path, firstMd.name);
  } catch {
    // ignore
  }
}

interface RecoveryCandidate {
  key: string;
  content: string;
  baseMtime: number | null;
  /** 元のファイルを読めない（無題の文書、または削除・移動・取り外し） */
  detached: boolean;
  /** 無題になる前に保存していた場所 */
  originalPath?: string;
}

function recoveryName(c: RecoveryCandidate): string {
  const path = isUntitledId(c.key) ? c.originalPath : c.key;
  return path ? basenameFromPath(path) : "無題";
}

/** 前回、保存されないまま終了した変更があれば、復元するかどうかを確認する */
async function offerUnsavedRecovery(): Promise<void> {
  const candidates: RecoveryCandidate[] = [];
  for (const [key, entry] of sessionStore.listBackups()) {
    let disk: string | null = null;
    if (!isUntitledId(key)) {
      try {
        disk = decodeText(await invoke<string>("read_markdown_file", { filePath: key }), false).content;
      } catch {
        disk = null;
      }
    }
    if (disk === entry.content) {
      sessionStore.clearBackup(key);
      continue;
    }
    candidates.push({
      key,
      content: entry.content,
      baseMtime: entry.baseMtime ?? null,
      detached: disk === null,
      originalPath: entry.originalPath,
    });
  }
  if (candidates.length === 0) return;

  elRecoverList.replaceChildren(
    ...candidates.map((c) => {
      const li = document.createElement("li");
      const note = isUntitledId(c.key)
        ? "（まだ保存していない文書）"
        : c.detached
          ? "（元のファイルが見つかりません。無題の文書として復元します）"
          : "";
      li.textContent = `${recoveryName(c)}${note}`;
      if (!isUntitledId(c.key)) li.title = c.key;
      return li;
    })
  );
  const choice = await new Promise<string>((resolve) => {
    modalRecover.addEventListener("close", () => resolve(modalRecover.returnValue), { once: true });
    modalRecover.returnValue = "";
    modalRecover.showModal();
  });

  // Esc で閉じた場合も内容を失わないよう「復元」として扱う
  if (choice === "discard") {
    for (const c of candidates) sessionStore.clearBackup(c.key);
    setStatus("前回の未保存の変更を破棄しました");
    return;
  }

  const previousActive = editorTabBar?.getActiveTab()?.id ?? null;
  restoringSession = true;
  try {
    await restoreBackupsIntoTabs(candidates, previousActive);
  } finally {
    restoringSession = false;
  }
  persistSession();
  setStatus(`前回の未保存の変更を ${candidates.length} 件復元しました（保存するまでファイルには反映されません）`);
}

async function restoreBackupsIntoTabs(
  candidates: RecoveryCandidate[],
  previousActive: string | null
): Promise<void> {
  if (!editorTabBar) return;
  for (const c of candidates) {
    let tab: EditorTabDocument | null = null;
    if (!c.detached) {
      await openFile(c.key, basenameFromPath(c.key));
      tab = editorTabBar.findTabByPath(c.key);
      // 編集のもとになった版と今のファイルが違えば、保存時に上書きの確認を出す
      // （v0.7.1 以前のバックアップには版の記録がないので、必ず確認する）
      if (tab) fileMtimes.record(c.key, c.baseMtime ?? 0);
    }
    if (!tab) {
      editorTabBar.updateActiveSnapshot(captureEditorSnapshot());
      tab = editorTabBar.adoptUntitledTab(
        {
          content: c.content,
          scrollTop: 0,
          scrollLeft: 0,
          selectionStart: 0,
          selectionEnd: 0,
          slideIndex: 0,
          previewScrollTop: 0,
        },
        isUntitledId(c.key) && !c.originalPath ? undefined : recoveryName(c)
      );
      tab.originalPath = isUntitledId(c.key) ? c.originalPath : c.key;
      // 新しいタブの識別子で保存し直してから、元のバックアップを消す
      if (tab.id !== c.key) {
        sessionStore.setBackup(tab.id, c.content, null, Date.now(), tab.originalPath);
        sessionStore.clearBackup(c.key);
      }
    }
    tab.content = c.content;
    editorTabBar.setTabDirty(true, tab.id);
    if (editorTabBar.getActiveTab()?.id === tab.id) await applyActiveTab(tab);
  }
  if (previousActive && !candidates.some((c) => c.key === previousActive)) {
    if (editorTabBar.getTab(previousActive)) {
      editorTabBar.activateTab(previousActive, captureEditorSnapshot());
    }
  }
}

/** ファイル一覧を読み直す。フォルダが移動・削除されているなどで失敗したら知らせる */
async function refreshFileList(): Promise<void> {
  try {
    await fileExplorer?.refresh();
  } catch (err) {
    reportError("ファイル一覧を更新できませんでした", err);
  }
}

async function loadWorkspace(
  workspacePath: string,
  options?: { silentError?: boolean; autoOpen?: boolean }
): Promise<boolean> {
  try {
    const isSameWorkspace = state.workspacePath === workspacePath;
    if (!fileExplorer) {
      fileExplorer = setupFileExplorer();
    }

    const entries = await fileExplorer.loadRoot(workspacePath, {
      preserveExpanded: isSameWorkspace,
    });
    // 読み込んでいる間に、別のフォルダへ切り替えられた
    if (fileExplorer.getRootPath() !== workspacePath) return false;
    state.workspacePath = workspacePath;
    updateWindowTitle();
    updateEmptyState();
    elWorkspacePathLabel.textContent = workspacePath;
    elWorkspacePathLabel.title = `${workspacePath} (クリックでFinder / エクスプローラー表示)`;

    recordRecentWorkspace(workspacePath);

    await loadThemes();

    const openableCount = entries.filter((e) => !e.is_dir && e.can_open).length;
    setStatus(
      `ディレクトリを開きました: ${workspacePath} (${entries.length} 項目 / Markdown ${openableCount} 件)`
    );

    // Auto-open the first openable markdown file if none is open
    const firstMd = entries.find((e) => !e.is_dir && e.can_open);
    if (firstMd && !state.currentFilePath && options?.autoOpen !== false) {
      await openFile(firstMd.path, firstMd.name);
    } else if (state.currentFilePath) {
      await fileExplorer.setActiveFile(state.currentFilePath, { reveal: false });
    }
    return true;
  } catch (err) {
    if (!options?.silentError) {
      reportError("フォルダを読み込めませんでした", err);
    }
    return false;
  }
}

async function navigateToParentDirectory(): Promise<void> {
  if (!state.workspacePath) return;
  try {
    const parent = await invoke<string | null>("get_parent_directory", {
      path: state.workspacePath,
    });
    if (parent && parent !== state.workspacePath) {
      await loadWorkspace(parent);
    } else {
      setStatus("これ以上上の階層はありません");
    }
  } catch (err) {
    reportError("親フォルダへ移動できませんでした", err);
  }
}

async function revealInExplorer(targetPath: string): Promise<void> {
  if (!targetPath) return;
  try {
    await invoke("reveal_in_file_explorer", { path: targetPath });
    setStatus(`Finder / エクスプローラーで開きました: ${targetPath}`);
  } catch (err) {
    reportError("Finder / エクスプローラーで表示できませんでした", err);
  }
}

async function openInTerminal(targetPath: string): Promise<void> {
  if (!targetPath) return;
  try {
    await invoke("open_in_terminal", { path: targetPath });
    setStatus(`ターミナルでディレクトリを開きました: ${targetPath}`);
  } catch (err) {
    reportError("ターミナルを開けませんでした", err);
  }
}

/** 最後にファイルを開こうとした操作の番号。読み込みの遅いファイルが、後から開いたファイルに割り込まないように */
let openRequest = 0;

async function openFile(
  filePath: string,
  displayName: string,
  opts: { silentError?: boolean } = {}
): Promise<boolean> {
  if (!editorTabBar) return false;
  const request = ++openRequest;
  try {
    const existing = editorTabBar.findTabByPath(filePath);
    if (existing) {
      if (editorTabBar.getActiveTab()?.id !== existing.id) {
        editorTabBar.activateTab(existing.id, captureEditorSnapshot());
      }
      return true;
    }
    const before = editorTabBar.getActiveTab()?.id;
    const content = await readFileTracked(filePath);
    const after = editorTabBar.getActiveTab()?.id;
    const switched = before !== undefined && before !== after && editorTabBar.getTab(before) !== null;
    if (request !== openRequest || switched) return true;
    editorTabBar.openOrActivateTab(filePath, displayName, content, captureEditorSnapshot());
    setStatus(`ファイルを開きました: ${displayName}`);
    return true;
  } catch (err) {
    if (!opts.silentError && request === openRequest) reportError(`「${displayName}」を開けませんでした`, err);
    return false;
  }
}

/** 表示中の文書を保存する。保存できなければ false */
async function saveCurrentFile(): Promise<boolean> {
  const tab = editorTabBar?.getActiveTab();
  return tab ? saveTabToDisk(tab.id) : false;
}

async function saveCurrentFileAs(): Promise<void> {
  const tab = editorTabBar?.getActiveTab();
  if (tab) await saveTabAs(tab.id);
}

async function saveAllFlow(): Promise<void> {
  const dirtyCount = editorTabBar?.getDirtyTabs().length ?? (state.isDirty ? 1 : 0);
  if (dirtyCount === 0) {
    setStatus("未保存のファイルはありません");
    return;
  }
  const ok = await saveAllDirtyTabs();
  setStatus(ok ? `${dirtyCount} 件のファイルを保存しました` : "保存できなかったファイルがあります");
}

/** ファイルが今の作業フォルダの中にあるか */
function isInsideWorkspace(filePath: string): boolean {
  const root = normalizeTabPath(state.workspacePath);
  return root !== "" && normalizeTabPath(filePath).startsWith(root + "/");
}

async function createNewFileFlow(): Promise<void> {
  try {
    const createdPath = await invoke<string | null>("create_markdown_file", {
      workspacePath: state.workspacePath,
      fileName: null,
      initialContent: null,
      templateRoot: state.workspacePath,
    });
    if (!createdPath) {
      setStatus("新規ファイルの作成をキャンセルしました");
      return;
    }
    const displayName = basenameFromPath(createdPath);
    if (isInsideWorkspace(createdPath)) {
      // 開いているファイルと同じ場所に作った場合も、未保存の変更は無題のタブとして残す
      await releasePathForNewFile(createdPath);
      await refreshFileList();
    } else if (!(await switchWorkspace(dirnameOf(createdPath), { autoOpen: false }))) {
      return;
    }
    await openFile(createdPath, displayName);
    setStatus(`新規ファイルを作成しました: ${displayName}`);
  } catch (err) {
    reportError("ファイルを作成できませんでした", err);
  }
}

/** 作業フォルダのひな形を開く。まだなければ、内蔵のひな形をもとに作る */
async function editTemplateFlow(): Promise<void> {
  if (!state.workspacePath) {
    showActionToast("ひな形を編集できません", "先に、ひな形を使うフォルダを開いてください。");
    return;
  }
  try {
    const path = await invoke<string>("ensure_lecture_template", { workspacePath: state.workspacePath });
    await refreshFileList();
    if (await openFile(path, basenameFromPath(path))) {
      setStatus("このフォルダの新規作成のひな形を開きました（{{title}} は題名、{{date}} は作成日になります）");
    }
  } catch (err) {
    reportError("ひな形を開けませんでした", err);
  }
}

// ============================================================================
// Export to Standalone HTML & High-Quality PDF (with OS Native Save Dialogs)
// ============================================================================

/** 表示中のプレビューの複製。画面だけの表示（隠したスライドや注意書き）は取り除く */
function clonePreview(): HTMLElement {
  const clone = elPreviewContent.cloneNode(true) as HTMLElement;
  // プレビュー専用の「画像が見つかりません」表示は出力に含めない
  clone.querySelectorAll(".preview-missing-image-note").forEach((n) => n.remove());
  clone.querySelectorAll("img.preview-missing-image").forEach((img) => img.classList.remove("preview-missing-image"));
  clone.querySelectorAll(".lecture-slide").forEach((s) => s.classList.remove("hidden-slide", "is-current-slide"));
  return clone;
}

/** 出力する資料。保存や変換を待つ間にタブを切り替えても、開始したときの資料を出力する */
interface ExportSource {
  tabId: string;
  path: string | null;
  fileName: string;
  baseDir: string | null;
  workspacePath: string;
  markdown: string;
  themeId: string;
  customCss: string;
}

/** 表示中の資料を出力の対象にする。`retry` が別のタブの資料なら、そのタブの今の内容を使う */
function exportSource(retry?: ExportSource): ExportSource {
  if (retry && retry.tabId !== currentTabKey()) {
    return { ...retry, markdown: editorTabBar?.getTab(retry.tabId)?.content ?? retry.markdown };
  }
  const markdown = elEditor.value;
  return {
    tabId: currentTabKey(),
    path: state.currentFilePath || null,
    fileName: state.currentFileName,
    baseDir: getCurrentBaseDir(),
    workspacePath: state.workspacePath,
    markdown,
    themeId: themeForCurrentTab(markdown),
    customCss: currentInlineCss(),
  };
}

interface RenderedLecture {
  html: string;
  title: string;
  missingImages: string[];
  renderErrors: RenderError[];
}

/** 出力の前に保存し、数式と図まで描画した本文 HTML を作る */
async function renderForExport(source: ExportSource, mode: ExportMode): Promise<RenderedLecture> {
  const tab = editorTabBar?.getTab(source.tabId);
  if (tab?.isDirty && source.path) await saveTabToDisk(source.tabId);

  const isShown = () =>
    source.tabId === currentTabKey() && source.markdown === elEditor.value && mode === state.mode;
  if (isShown()) await flushPendingCompile();
  if (isShown()) {
    const clone = clonePreview();
    restoreLectureStyles(clone);
    return {
      html: clone.innerHTML,
      title: state.lastCompileResult?.title ?? "",
      missingImages: currentMissingImages,
      renderErrors: currentRenderErrors,
    };
  }
  const res = await invoke<CompileResult>("compile_markdown", {
    markdown: source.markdown,
    mode,
    themeId: source.themeId,
    baseDir: source.baseDir,
    workspacePath: source.workspacePath || null,
  });
  const offscreen = document.createElement("div");
  setLectureHtml(offscreen, res.html);
  const renderErrors = await renderMathAndDiagrams(offscreen);
  return { html: offscreen.innerHTML, title: res.title, missingImages: res.missing_images ?? [], renderErrors };
}

/** スライドショー HTML に入れるスピーカーノートを、設定に合わせて残すか取り除く。入っている枚数も返す */
function applyNotesSetting(html: string): { html: string; notes: number } {
  const template = document.createElement("template");
  template.innerHTML = html;
  const slides = template.content.querySelectorAll("[data-speaker-note]");
  if (slides.length === 0) return { html, notes: 0 };
  if (settingsController?.getSettings().includeSpeakerNotes ?? true) return { html, notes: slides.length };
  slides.forEach((slide) => slide.removeAttribute("data-speaker-note"));
  return { html: template.innerHTML, notes: 0 };
}

/** 実行中の出力。終わるまで次の出力を始めない */
let runningExport: string | null = null;

/** 出力中であることを「出力」ボタンに示し、同じ操作を重ねて実行しないようにする */
async function withExportGuard(label: string, run: () => Promise<void>): Promise<void> {
  if (runningExport) {
    showActionToast("出力中です", `${runningExport}の出力が終わってから、もう一度お試しください。`);
    return;
  }
  runningExport = label;
  const buttonText = btnExportMenu?.textContent ?? "";
  if (btnExportMenu) {
    btnExportMenu.textContent = "出力中…";
    btnExportMenu.setAttribute("aria-busy", "true");
  }
  try {
    await run();
  } finally {
    runningExport = null;
    if (btnExportMenu) {
      btnExportMenu.textContent = buttonText;
      btnExportMenu.removeAttribute("aria-busy");
    }
  }
}

// ============================================================================
// Handout PDF (several slides per page)
// ============================================================================

function loadHandoutOptions(): HandoutOptions {
  try {
    return parseHandoutOptions(localStorage.getItem(HANDOUT_OPTIONS_STORAGE_KEY));
  } catch {
    return parseHandoutOptions(null);
  }
}

function saveHandoutOptions(options: HandoutOptions): void {
  try {
    localStorage.setItem(HANDOUT_OPTIONS_STORAGE_KEY, JSON.stringify(options));
  } catch {
    // ignore
  }
}

const modalHandout = document.getElementById("modal-handout") as HTMLDialogElement | null;
const elHandoutPreview = document.getElementById("handout-preview");

function readHandoutDialog(): HandoutOptions {
  const value = (name: string) =>
    modalHandout?.querySelector<HTMLInputElement>(`input[name="${name}"]:checked`)?.value ?? null;
  return parseHandoutOptions(
    JSON.stringify({
      perPage: Number(value("handout-per-page")),
      notes: value("handout-notes"),
      paper: value("handout-paper"),
      orientation: value("handout-orientation"),
    })
  );
}

/** ダイアログ内の縮小図：用紙・スライド・メモ欄の配置を描く */
function renderHandoutPreview(options: HandoutOptions): void {
  if (!elHandoutPreview) return;
  const layout = computeHandoutLayout(options);
  const pxPerMm = 150 / Math.max(layout.pageWidthMm, layout.pageHeightMm);
  const px = (v: number) => `${(v * pxPerMm).toFixed(1)}px`;
  const page = document.createElement("div");
  page.className = "handout-preview-page";
  Object.assign(page.style, {
    width: px(layout.pageWidthMm),
    height: px(layout.pageHeightMm),
    padding: px(layout.marginMm),
    paddingTop: px(layout.marginMm + layout.headerHeightMm),
    gridTemplateColumns: `repeat(${layout.cols}, minmax(0, 1fr))`,
    gridTemplateRows: `repeat(${layout.rows}, minmax(0, 1fr))`,
    gap: px(layout.gapMm),
  });
  for (let i = 0; i < layout.cols * layout.rows; i++) {
    const item = document.createElement("div");
    item.className = `handout-preview-item${options.notes === "none" ? "" : layout.notesBeside ? " is-beside" : " is-below"}`;
    const slide = document.createElement("div");
    slide.className = "handout-preview-slide";
    slide.style.width = px(layout.slideWidthMm);
    slide.style.height = px(layout.slideHeightMm);
    item.append(slide);
    if (options.notes !== "none") {
      const notes = document.createElement("div");
      notes.className = `handout-preview-notes is-${options.notes}`;
      item.append(notes);
    }
    page.append(item);
  }
  elHandoutPreview.replaceChildren(page);
}

function openHandoutDialog(): void {
  if (!modalHandout) return;
  const options = loadHandoutOptions();
  const check = (name: string, value: string) => {
    const input = modalHandout.querySelector<HTMLInputElement>(`input[name="${name}"][value="${value}"]`);
    if (input) input.checked = true;
  };
  check("handout-per-page", String(options.perPage));
  check("handout-notes", options.notes);
  check("handout-paper", options.paper);
  check("handout-orientation", options.orientation);
  renderHandoutPreview(options);
  modalHandout.returnValue = "";
  modalHandout.showModal();
}

function setupHandoutDialog(): void {
  if (!modalHandout) return;
  modalHandout.addEventListener("change", () => renderHandoutPreview(readHandoutDialog()));
  modalHandout.addEventListener("close", () => {
    if (modalHandout.returnValue !== "export") return;
    const options = readHandoutDialog();
    saveHandoutOptions(options);
    void runHandoutExport(options);
  });
}

/** ノートを枠に合わせて縮める。入りきらず末尾を省いたスライドの番号を返す */
function fitHandoutNotes(slides: HandoutSlide[], layout: HandoutLayout): number[] {
  const box = document.createElement("div");
  // 寸法と余白は page-handout.css の .handout-notes.is-speaker と同じ。
  // PDF を作るブラウザとの字幅の差を見込んで、少し狭い枠で測る
  box.style.cssText =
    `position:fixed;left:-9999px;top:0;visibility:hidden;box-sizing:border-box;padding:1mm 2mm;` +
    `width:${layout.notesWidthMm * 0.97}mm;height:${layout.notesHeightMm * 0.97}mm;overflow:hidden;` +
    `border:0.6mm solid;line-height:1.5;white-space:pre-wrap;word-break:break-word;` +
    `font-family:-apple-system,BlinkMacSystemFont,"Hiragino Sans","Noto Sans JP","Segoe UI",sans-serif;`;
  document.body.append(box);
  const truncated: number[] = [];
  slides.forEach((slide, i) => {
    if (!slide.note) return;
    const fitted = fitNote(slide.note, (text, fontPt) => {
      box.style.fontSize = `${fontPt}pt`;
      box.textContent = text;
      return box.scrollHeight <= box.clientHeight;
    });
    slide.note = fitted.text;
    slide.noteFontPt = fitted.fontPt;
    if (fitted.truncated) truncated.push(i + 1);
  });
  box.remove();
  return truncated;
}

/** 配布資料 PDF を出力する（outputPath を指定するとダイアログを出さずに上書き） */
function runHandoutExport(options: HandoutOptions, outputPath?: string, retry?: ExportSource): Promise<void> {
  const label = exportKindLabel("handout");
  return withExportGuard(label, () => exportHandout(label, options, outputPath, retry));
}

async function exportHandout(
  label: string,
  options: HandoutOptions,
  outputPath?: string,
  retry?: ExportSource
): Promise<void> {
  const source = exportSource(retry);
  const sourcePath = source.path;
  const previous = sourcePath ? exportHistory.get(sourcePath) : null;
  setStatus(outputPath ? `${label}を再出力しています...` : `${label}の保存先を選択してください...`);
  try {
    const rendered = await renderForExport(source, "slide");
    const container = document.createElement("div");
    container.innerHTML = rendered.html;
    const slides: HandoutSlide[] = [...container.querySelectorAll<HTMLElement>("section.lecture-slide")].map(
      (section) => ({ html: section.outerHTML, note: section.getAttribute("data-speaker-note") ?? "" })
    );
    if (slides.length === 0) throw new Error("スライドがありません");

    const layout = computeHandoutLayout(options);
    const perPage = layout.cols * layout.rows;
    const truncatedNotes = options.notes === "speaker" ? fitHandoutNotes(slides, layout) : [];
    const title = rendered.title || source.fileName;
    let suggestedPath: string | null = previous?.kind === "handout" ? previous.outputPath : null;
    if (!suggestedPath && sourcePath) {
      suggestedPath = sourcePath.replace(/\.(md|markdown)$/i, "") + "-handout.pdf";
    }
    const res = await invoke<ExportResult | null>("export_lecture_handout_pdf", {
      sourcePath,
      workspacePath: source.workspacePath,
      markdown: source.markdown,
      handoutBodyHtml: buildHandoutBody(slides, options, title),
      themeId: source.themeId,
      customCss: source.customCss || null,
      pageWidthMm: layout.pageWidthMm,
      pageHeightMm: layout.pageHeightMm,
      pageCount: Math.ceil(slides.length / perPage),
      target: { outputPath: outputPath ?? null, suggestedPath },
    });
    if (!res) {
      setStatus(`${label}出力をキャンセルしました`);
      return;
    }
    if (sourcePath) {
      exportHistory.record(sourcePath, {
        kind: "handout",
        outputPath: res.output_path,
        mode: "slide",
        handout: options,
      });
      updateExportMenuState();
    }
    setStatus(res.message);
    showExportToast(`${label}出力完了`, res.message, res.output_path);
    if (truncatedNotes.length > 0) {
      showActionToast(
        "入りきらないスピーカーノートがあります",
        `スライド ${truncatedNotes.join("、")} のノートは、末尾を省略しました。1 ページの枚数を減らすと、すべて載せられます。`,
        { variant: "error" }
      );
    }
    showMissingInExport(rendered.missingImages);
    showRenderErrorsInExport(rendered.renderErrors);
    showRemoteFailures(res, "handout");
  } catch (err) {
    const detail = String(err);
    setStatus(`${label}出力エラー: ${detail}`);
    showActionToast(`${label}出力に失敗しました`, describePdfError(detail), {
      variant: "error",
      actions: [{ label: "再試行", onClick: () => void runHandoutExport(options, outputPath, source) }],
    });
  }
}

// ============================================================================
// Batch export (folder)
// ============================================================================

let batchExport: BatchExportController | null = null;

function dirnameOf(p: string): string {
  const normalized = p.replace(/\\/g, "/");
  const i = normalized.lastIndexOf("/");
  return i > 0 ? p.substring(0, i) : p;
}

/** 一括出力の 1 ファイル分：保存済みの内容を読み、プレビューと同じ手順でレンダリングして出力する */
async function exportFileForBatch(
  file: BatchSourceFile,
  opts: { kind: BatchKind; outRoot: string | null; sourceRoot: string },
  keepExtension: boolean
): Promise<{ outputPath: string; warnings: string[] }> {
  const markdown = await invoke<string>("read_markdown_file", { filePath: file.path });
  const mode: ExportMode = opts.kind === "slideshow" ? "slide" : (frontmatterMode(markdown) ?? "document");
  const compiled = await invoke<CompileResult>("compile_markdown", {
    markdown,
    mode,
    themeId: null,
    baseDir: dirnameOf(file.path),
    workspacePath: state.workspacePath || null,
  });
  const offscreen = document.createElement("div");
  setLectureHtml(offscreen, compiled.html);
  const renderErrors = await renderMathAndDiagrams(offscreen);
  const body =
    opts.kind === "slideshow" ? applyNotesSetting(offscreen.innerHTML) : { html: offscreen.innerHTML, notes: 0 };

  const outputPath = await invoke<string>("prepare_batch_output", {
    sourcePath: file.path,
    sourceRoot: opts.sourceRoot,
    outRoot: opts.outRoot,
    kind: opts.kind,
    keepExtension,
  });
  const res = await invoke<ExportResult | null>(EXPORT_COMMANDS[opts.kind].command, {
    sourcePath: file.path,
    workspacePath: state.workspacePath,
    markdown,
    renderedBodyHtml: body.html,
    mode,
    themeId: null,
    customCss: null,
    target: { outputPath, suggestedPath: null },
    embedRemote: shouldEmbedRemoteResources(),
  });
  if (!res) throw new Error("出力されませんでした");
  exportHistory.record(file.path, { kind: opts.kind, outputPath: res.output_path, mode });

  const warnings: string[] = [];
  const declaredTheme = frontmatterTheme(markdown);
  if (declaredTheme && !findTheme(declaredTheme)) {
    warnings.push(`テーマ「${declaredTheme}」が見つからないため、${DEFAULT_THEME_ID} で出力しました`);
  }
  const missing = compiled.missing_images ?? [];
  if (missing.length > 0) {
    warnings.push(`見つからない画像 ${missing.length} 件（${missing.slice(0, 3).map(readablePath).join(", ")}${missing.length > 3 ? " ほか" : ""}）`);
  }
  if (renderErrors.length > 0) warnings.push(`描画できない数式・図 ${summarizeRenderErrors(renderErrors)}`);
  if (body.notes > 0) warnings.push(`スピーカーノートを含んでいます（${body.notes} 枚分）`);
  const remoteFailure = describeRemoteFailures(res, opts.kind);
  if (remoteFailure) warnings.push(remoteFailure);
  return { outputPath: res.output_path, warnings };
}

/** 新規作成のひな形の置き場所（作業フォルダからの相対パス。`fs_ops.rs` と同じ） */
const LECTURE_TEMPLATE_PATH = "templates/new_lecture.md";

function openBatchExport(dirPath: string): void {
  if (!batchExport) {
    const dialog = document.getElementById("modal-batch-export") as HTMLDialogElement | null;
    if (!dialog) return;
    batchExport = setupBatchExport(dialog, {
      listFiles: async (dir, recursive) =>
        (await invoke<Array<{ path: string; relPath: string }>>("list_markdown_files", { dir, recursive }))
          // 新規作成のひな形は資料ではない
          .filter((f) => !samePath(f.path, `${state.workspacePath}/${LECTURE_TEMPLATE_PATH}`))
          .map((f) => ({ path: f.path, relPath: f.relPath })),
      pickOutputFolder: async (current) => invoke<string | null>("pick_output_folder", { currentPath: current }),
      exportOne: exportFileForBatch,
      hasUnsavedTabs: () => state.isDirty || (editorTabBar?.getTabs().some((t) => t.isDirty) ?? false),
      openFolder: (dir) => void invoke("reveal_in_file_explorer", { path: dir }),
      onFinished: ({ ok, failed, kind }) => {
        updateExportMenuState();
        setStatus(`一括出力（${exportKindLabel(kind)}）: ${ok} 件成功${failed > 0 ? ` / ${failed} 件失敗` : ""}`);
      },
    });
  }
  const root = state.workspacePath ? normalizeTabPath(state.workspacePath) : "";
  const target = normalizeTabPath(dirPath);
  const folderName = target.split("/").pop() || target;
  const rel = root && target.startsWith(root + "/") ? target.slice(root.length + 1) : folderName;
  batchExport.open(dirPath, rel);
}

// ============================================================================
// Workspace search (search only)
// ============================================================================

function setupWorkspaceSearch(): void {
  const root = document.getElementById("workspace-search");
  const input = document.getElementById("ws-search-input") as HTMLInputElement | null;
  const caseButton = document.getElementById("btn-ws-search-case") as HTMLButtonElement | null;
  const regexButton = document.getElementById("btn-ws-search-regex") as HTMLButtonElement | null;
  const summary = document.getElementById("ws-search-summary");
  const results = document.getElementById("ws-search-results");
  if (!root || !input || !caseButton || !regexButton || !summary || !results) return;
  const fileTree = document.getElementById("file-tree");
  const sidebarTitle = document.querySelector<HTMLElement>("#pane-sidebar .sidebar-title");

  workspaceSearch = createWorkspaceSearch({
    root,
    input,
    caseButton,
    regexButton,
    summary,
    results,
    search: async (q) => {
      if (!state.workspacePath) return null;
      return invoke<WorkspaceSearchResponse>("search_workspace", {
        workspacePath: state.workspacePath,
        query: q.query,
        caseSensitive: q.caseSensitive,
        useRegex: q.useRegex,
      });
    },
    openHit: async (file, hit) => {
      const name = file.rel_path.split("/").pop() || file.rel_path;
      await openFile(file.path, name);
      if (normalizeTabPath(state.currentFilePath) !== normalizeTabPath(file.path)) return;
      const start = offsetForLineColumn(elEditor.value, hit.line, hit.column);
      const end = Math.min(elEditor.value.length, start + hit.length);
      elEditor.focus({ preventScroll: true });
      elEditor.setSelectionRange(start, end);
      scrollEditorToOffset(elEditor, start);
      updateCursorPosIndicator();
      if (state.isDirty) {
        setStatus("未保存の変更があるファイルです。検索結果は保存済みの内容に基づいています");
      }
    },
    onVisibilityChange: (visible) => {
      if (fileTree) fileTree.hidden = visible;
      // ファイル名の絞り込み欄は検索中は紛らわしいので隠す
      document.querySelectorAll<HTMLElement>("#pane-sidebar .fe-toolbar").forEach((el) => (el.hidden = visible));
      if (sidebarTitle) sidebarTitle.textContent = visible ? "検索" : "ファイル";
      if (!visible) elEditor.focus({ preventScroll: true });
    },
  });
  document.getElementById("btn-ws-search-close")?.addEventListener("click", () => workspaceSearch?.close());
}

/** サイドバーに横断検索を開く（選択中の 1 行のテキストがあれば検索語にする） */
function openWorkspaceSearch(): void {
  if (!layoutState.sidebarVisible) toggleSidebarVisibility(true);
  const selected = elEditor.value.slice(elEditor.selectionStart, elEditor.selectionEnd);
  workspaceSearch?.open(selected);
}

// ============================================================================
// Missing local images
// ============================================================================

const elMissingImagesIndicator = document.getElementById("missing-images-indicator") as HTMLButtonElement | null;
let currentMissingImages: string[] = [];

/** `%E5%9B%B3.png` のように符号化されたパスを、表示用に元の文字へ戻す */
function readablePath(src: string): string {
  try {
    return decodeURI(src);
  } catch {
    return src;
  }
}

/** 見つからなかった画像の直後に、プレビュー専用の注意書きを挿入する（出力時は取り除く） */
function markMissingImages(root: HTMLElement, missing: string[]): void {
  if (missing.length === 0) return;
  const wanted = new Set(missing);
  root.querySelectorAll<HTMLImageElement>("img").forEach((img) => {
    const src = img.getAttribute("src") ?? "";
    if (!wanted.has(src)) return;
    img.classList.add("preview-missing-image");
    const note = document.createElement("span");
    note.className = "preview-missing-image-note";
    note.setAttribute("role", "note");
    note.textContent = `画像が見つかりません: ${readablePath(src)}`;
    img.insertAdjacentElement("afterend", note);
  });
}

function updateMissingImagesIndicator(missing: string[]): void {
  currentMissingImages = missing;
  if (!elMissingImagesIndicator) return;
  elMissingImagesIndicator.hidden = missing.length === 0;
  elMissingImagesIndicator.textContent = `画像が見つかりません: ${missing.length} 件`;
}

function showMissingInExport(missing: string[]): void {
  showMissingImagesToast(`見つからない画像が ${missing.length} 件あります（出力には含まれていません）`, missing);
}

function showRemoteFailures(res: ExportResult, kind: ExportKind): void {
  const detail = describeRemoteFailures(res, kind);
  if (detail) showActionToast("一部の Web 画像を出力に含められませんでした", detail, { variant: "error" });
}

function showMissingImagesToast(title: string, missing = currentMissingImages): void {
  if (missing.length === 0) return;
  const shown = missing.slice(0, 5).map(readablePath).join("\n");
  const more = missing.length > 5 ? `\nほか ${missing.length - 5} 件` : "";
  showActionToast(title, `${shown}${more}\n（Markdown ファイルの場所からの相対パスで指定してください）`, {
    variant: "error",
  });
}

// ============================================================================
// Preview ⇔ source positions
// ============================================================================

const elRenderErrorsIndicator = document.getElementById("render-errors-indicator") as HTMLButtonElement | null;
let currentRenderErrors: RenderError[] = [];
/** ステータスバーを押すたびに、次の誤りへ移る */
let nextRenderError = 0;

function summarizeRenderErrors(errors: RenderError[]): string {
  const math = errors.filter((e) => e.kind === "math").length;
  const parts = [];
  if (math > 0) parts.push(`数式 ${math} 件`);
  if (errors.length > math) parts.push(`図 ${errors.length - math} 件`);
  return parts.join("・");
}

function updateRenderErrorsIndicator(errors: RenderError[]): void {
  currentRenderErrors = errors;
  if (nextRenderError >= errors.length) nextRenderError = 0;
  if (!elRenderErrorsIndicator) return;
  elRenderErrorsIndicator.hidden = errors.length === 0;
  elRenderErrorsIndicator.textContent = `描画エラー: ${summarizeRenderErrors(errors)}`;
}

function goToNextRenderError(): void {
  const error = currentRenderErrors[nextRenderError];
  if (!error) return;
  const total = currentRenderErrors.length;
  showActionToast(`${error.kind === "math" ? "数式" : "図"}のエラー (${nextRenderError + 1}/${total})`, error.message);
  nextRenderError = (nextRenderError + 1) % total;
  const { from, to } = sourceRangeOf(error.element);
  const at = elEditor.value.indexOf(error.source.trim(), from);
  goToLine(lineAtOffset(at >= 0 && at <= to ? at : from));
  const slide = error.element.closest(".lecture-slide");
  if (slide) {
    state.currentSlideIndex = Array.from(elPreviewContent.querySelectorAll(".lecture-slide")).indexOf(slide);
    updateSlideVisibility();
  }
  error.element.scrollIntoView({ block: "center" });
}

function showRenderErrorsInExport(errors: RenderError[]): void {
  if (errors.length === 0) return;
  const shown = errors.slice(0, 3).map((e) => `${e.source.trim().split("\n")[0].slice(0, 60)}: ${e.message}`);
  if (errors.length > 3) shown.push(`ほか ${errors.length - 3} 件`);
  showActionToast(`描画できない数式・図があります（${summarizeRenderErrors(errors)}）`, shown.join("\n"), {
    variant: "error",
  });
}

function lineAtOffset(offset: number): number {
  return elEditor.value.slice(0, offset).split("\n").length;
}

function previewHeadingText(heading: HTMLElement): string {
  const copy = heading.cloneNode(true) as HTMLElement;
  copy.querySelectorAll(".math-inline").forEach((math) => {
    math.textContent = math.getAttribute("data-math") ?? "";
  });
  return copy.textContent ?? "";
}

interface HeadingPair {
  /** 原稿での見出しの行（1 始まり）と位置 */
  line: number;
  offset: number;
  element: HTMLElement;
}

let headingPairsCache: { markdown: string; compiled: CompileResult | null; pairs: HeadingPair[] } | null = null;

/** 原稿の見出しと、プレビューの見出しの対応（ドキュメント表示用） */
function headingPairs(): HeadingPair[] {
  const markdown = elEditor.value;
  const compiled = state.lastCompileResult;
  if (headingPairsCache?.markdown === markdown && headingPairsCache.compiled === compiled) {
    return headingPairsCache.pairs;
  }
  const headings = extractMarkdownHeadings(markdown);
  const elements = Array.from(elPreviewContent.querySelectorAll<HTMLElement>("h1, h2, h3"));
  const pairs = matchHeadings(headings.map((h) => h.text), elements.map(previewHeadingText)).map(([i, j]) => ({
    line: headings[i].line,
    offset: headings[i].offset,
    element: elements[j],
  }));
  headingPairsCache = { markdown, compiled, pairs };
  return pairs;
}

/** スクロールをそろえる手がかりになる、見出しの位置 */
function headingAnchors(): ScrollAnchor[] {
  const firstLine = elLineNumbers.firstElementChild?.getBoundingClientRect().top;
  if (firstLine === undefined) return [];
  const previewTop = elPreviewViewport.getBoundingClientRect().top - elPreviewViewport.scrollTop;
  return headingPairs().flatMap(({ line, element }) => {
    const row = elLineNumbers.children[line - 1];
    if (!row || !element.isConnected) return [];
    return [
      {
        editor: row.getBoundingClientRect().top - firstLine,
        preview: element.getBoundingClientRect().top - previewTop,
      },
    ];
  });
}

/** プレビューの要素が書かれている原稿の範囲（同じスライド、または前後の見出しの間） */
function sourceRangeOf(element: Element): { from: number; to: number } {
  const slide = element.closest(".lecture-slide");
  if (slide) {
    const index = Array.from(elPreviewContent.querySelectorAll(".lecture-slide")).indexOf(slide);
    return getSlideRange(elEditor.value, index) ?? { from: 0, to: elEditor.value.length };
  }
  const pairs = headingPairs();
  const next = pairs.findIndex(
    (p) =>
      p.element !== element &&
      !p.element.contains(element) &&
      !(p.element.compareDocumentPosition(element) & Node.DOCUMENT_POSITION_FOLLOWING)
  );
  return {
    from: pairs[(next < 0 ? pairs.length : next) - 1]?.offset ?? 0,
    to: pairs[next]?.offset ?? elEditor.value.length,
  };
}

/** プレビューで指した場所の原稿へ、カーソルを移す */
function goToSourceOf(element: Element): void {
  const { from, to } = sourceRangeOf(element);
  const math = element.closest("[data-math]")?.getAttribute("data-math")?.trim();
  const mathAt = math ? elEditor.value.indexOf(math, from) : -1;
  const block = element.closest("h1, h2, h3, h4, h5, h6, p, li, td, th, pre, dt, dd, figcaption, summary");
  const at =
    mathAt >= 0 && mathAt <= to
      ? mathAt
      : block && elPreviewContent.contains(block)
        ? findTextOffset(elEditor.value, previewHeadingText(block as HTMLElement), from, to)
        : null;
  goToLine(lineAtOffset(at ?? from));
}

/** スライドを選び、スクロール同期がオンならエディタもそのスライドの原稿へ移す */
function selectSlide(index: number): void {
  state.currentSlideIndex = index;
  updateSlideVisibility();
  if (!editorPreviewSync?.isEnabled()) return;
  const range = getSlideRange(elEditor.value, index);
  if (!range) return;
  elEditor.setSelectionRange(range.from, range.from);
  scrollEditorToOffset(elEditor, range.from);
  updateCursorPosIndicator();
}

const EXPORT_COMMANDS: Record<BatchKind, { command: string }> = {
  html: { command: "export_lecture_html" },
  pdf: { command: "export_lecture_pdf" },
  slideshow: { command: "export_lecture_slideshow_html" },
};

interface ExportRunOptions {
  /** 出力時のモード（省略時は現在の表示モード。スライドショーは常に slide） */
  mode?: ExportMode;
  /** 指定するとダイアログを出さずにこのパスへ上書き出力する */
  outputPath?: string;
  /** 再試行のとき、最初に出力しようとした資料 */
  source?: ExportSource;
}

/** HTML / PDF / スライドショー HTML の出力（保存 → レンダリング確定 → 出力先選択 → 書き出し） */
async function runExport(kind: ExportKind, opts: ExportRunOptions = {}): Promise<void> {
  if (kind === "handout") {
    if (opts.outputPath) {
      const previousOptions = exportHistory.get(state.currentFilePath)?.handout;
      await runHandoutExport(previousOptions ?? loadHandoutOptions(), opts.outputPath);
    } else {
      openHandoutDialog();
    }
    return;
  }
  const label = exportKindLabel(kind);
  await withExportGuard(label, () => exportLecture(kind, label, opts));
}

async function exportLecture(kind: BatchKind, label: string, opts: ExportRunOptions): Promise<void> {
  const source = exportSource(opts.source);
  const mode: ExportMode = kind === "slideshow" ? "slide" : (opts.mode ?? state.mode);
  const sourcePath = source.path;
  const previous = sourcePath ? exportHistory.get(sourcePath) : null;
  setStatus(
    opts.outputPath
      ? `${label}を再出力しています...`
      : `${label}の保存先を選択してください (テーマ: ${source.themeId})...`
  );
  try {
    const rendered = await renderForExport(source, mode);
    const body = kind === "slideshow" ? applyNotesSetting(rendered.html) : { html: rendered.html, notes: 0 };
    const res = await invoke<ExportResult | null>(EXPORT_COMMANDS[kind].command, {
      sourcePath,
      workspacePath: source.workspacePath,
      markdown: source.markdown,
      renderedBodyHtml: body.html,
      mode,
      themeId: source.themeId,
      customCss: source.customCss || null,
      target: {
        outputPath: opts.outputPath ?? null,
        suggestedPath: previous?.kind === kind ? previous.outputPath : null,
      },
      embedRemote: shouldEmbedRemoteResources(),
    });
    if (!res) {
      setStatus(`${label}出力をキャンセルしました`);
      return;
    }
    if (sourcePath) {
      exportHistory.record(sourcePath, { kind, outputPath: res.output_path, mode });
      updateExportMenuState();
    }
    setStatus(res.message);
    const notesMessage =
      body.notes > 0
        ? `\nスピーカーノートを含んでいます（${body.notes} 枚分）。受講者に配るときは、設定で外してください。`
        : "";
    showExportToast(`${label}出力完了`, res.message + notesMessage, res.output_path);
    showMissingInExport(rendered.missingImages);
    showRenderErrorsInExport(rendered.renderErrors);
    showRemoteFailures(res, kind);
  } catch (err) {
    const detail = String(err);
    setStatus(`${label}出力エラー: ${detail}`);
    const actions: ToastAction[] = [{ label: "再試行", onClick: () => void runExport(kind, { ...opts, mode, source }) }];
    if (opts.outputPath) {
      actions.push({ label: "保存先を選び直す", onClick: () => void runExport(kind, { mode, source }) });
    }
    if (kind === "pdf") {
      actions.push({ label: "印刷ダイアログで代用", onClick: () => void printLecture(source.tabId) });
    }
    showActionToast(
      `${label}出力に失敗しました`,
      kind === "pdf" ? describePdfError(detail) : detail,
      { variant: "error", actions }
    );
  }
}

/** 資料を OS の印刷ダイアログで印刷する。プレビューの複製を、PDF 出力と同じように調整して使う */
async function printLecture(tabId: string): Promise<void> {
  if (tabId !== currentTabKey() && editorTabBar?.getTab(tabId)) editorTabBar.activateTab(tabId);
  await flushPendingCompile();
  document.getElementById("print-root")?.remove();

  const isSlide = state.mode === "slide";
  const lecture = clonePreview();
  lecture.removeAttribute("id");
  const printRoot = document.createElement("div");
  printRoot.id = "print-root";
  printRoot.className = `mode-${state.mode}`;
  printRoot.setAttribute("aria-hidden", "true");
  printRoot.inert = true;
  const style = document.createElement("style");
  style.media = "print";
  const page = isSlide ? "size: 1120px 630px; margin: 0;" : "size: A4 portrait; margin: 16mm 18mm;";
  style.textContent = `@page { ${page} }\n${exportPrintCss}`;
  printRoot.append(style, lecture);
  // 図の中の参照（url(#id)）が、印刷で隠すプレビューではなくこちらを指すよう、先頭に置く
  document.body.prepend(printRoot);

  await Promise.all(Array.from(lecture.querySelectorAll("img"), (img) => img.decode().catch(() => {})));
  fitForPrint(lecture, isSlide);
  if (!isSlide) {
    const root = ".lecture-render-root".repeat(4);
    style.textContent += pageBackgroundCss(lecture, `#print-root ${root}`);
  }
  // 印刷パネルは内容を何度か描き直すので、afterprint ではなく、次にアプリを操作したときに片付ける
  const cleanup = (): void => {
    printRoot.remove();
    window.removeEventListener("pointerdown", cleanup, true);
    window.removeEventListener("keydown", cleanup, true);
  };
  window.addEventListener("pointerdown", cleanup, true);
  window.addEventListener("keydown", cleanup, true);
  window.print();
}

const IS_MAC = /Mac|iPhone|iPad/.test(navigator.userAgent);

/** ショートカットの修飾キー。macOS の Ctrl は OS 標準のカーソル移動（Ctrl+F など）に使われるため含めない */
function isModKey(e: KeyboardEvent): boolean {
  return IS_MAC ? e.metaKey && !e.ctrlKey : e.ctrlKey;
}

/** "Mod+Shift+E" を OS に合わせた表記（⌘⇧E / Ctrl+Shift+E）にする */
function formatShortcut(spec: string): string {
  const parts = spec.split("+");
  if (IS_MAC) {
    const map: Record<string, string> = { Mod: "⌘", Shift: "⇧", Alt: "⌥" };
    return parts.map((p) => map[p] ?? p).join("");
  }
  const map: Record<string, string> = { Mod: "Ctrl" };
  return parts.map((p) => map[p] ?? p).join("+");
}

const exportMenu = document.getElementById("export-menu") as HTMLDivElement | null;
const btnExportMenu = document.getElementById("btn-export-menu") as HTMLButtonElement | null;
const btnReexport = document.getElementById("btn-reexport") as HTMLButtonElement | null;
const elReexportDetail = document.getElementById("reexport-detail");

function openExportMenu(): void {
  if (!exportMenu) return;
  updateExportMenuState();
  if (!exportMenu.matches(":popover-open")) exportMenu.showPopover();
}

/** 再出力項目に、前回の形式と出力先ファイル名を表示する */
function updateExportMenuState(): void {
  if (!btnReexport || !elReexportDetail) return;
  const previous = state.currentFilePath ? exportHistory.get(state.currentFilePath) : null;
  btnReexport.disabled = !previous;
  if (previous) {
    const modeText = previous.kind === "slideshow" || previous.kind === "handout" ? "" : previous.mode === "slide" ? " · スライド" : " · ドキュメント";
    elReexportDetail.textContent = `${exportKindLabel(previous.kind)}${modeText} → ${basenameFromPath(previous.outputPath)}`;
    btnReexport.title = previous.outputPath;
  } else {
    elReexportDetail.textContent = state.currentFilePath ? "まだ出力していません" : "ファイルを保存すると使えます";
    btnReexport.title = "";
  }
}

function setupExportMenu(): void {
  if (!exportMenu || !btnExportMenu) return;
  exportMenu.querySelectorAll<HTMLElement>("kbd[data-shortcut]").forEach((el) => {
    el.textContent = formatShortcut(el.dataset.shortcut ?? "");
  });
  exportMenu.addEventListener("toggle", (ev) => {
    if ((ev as ToggleEvent).newState !== "open") return;
    updateExportMenuState();
    const rect = btnExportMenu.getBoundingClientRect();
    const width = exportMenu.offsetWidth;
    exportMenu.style.top = `${Math.round(rect.bottom + 4)}px`;
    exportMenu.style.left = `${Math.round(Math.max(8, Math.min(rect.left, window.innerWidth - width - 8)))}px`;
    exportMenu.querySelector<HTMLButtonElement>(".export-menu-item:not(:disabled)")?.focus();
  });
  exportMenu.addEventListener("click", (ev) => {
    const item = (ev.target as HTMLElement).closest<HTMLButtonElement>(".export-menu-item");
    if (!item || item.disabled) return;
    exportMenu.hidePopover();
    if (item === btnReexport) {
      reexportCurrentFile();
      return;
    }
    const kind = item.dataset.export as ExportKind | undefined;
    if (kind) void runExport(kind);
  });
  exportMenu.addEventListener("keydown", moveMenuFocus);
}

let startingSlideshow = false;

/** 現在のスライド（ドキュメント表示中はカーソル位置のスライド）から、既定のブラウザでスライドショーを開始する */
async function startSlideshowFlow(): Promise<void> {
  if (startingSlideshow) return;
  startingSlideshow = true;
  try {
    await startSlideshow();
  } finally {
    startingSlideshow = false;
  }
}

async function startSlideshow(): Promise<void> {
  const source = exportSource();
  const startIndex =
    state.mode === "slide"
      ? state.currentSlideIndex
      : getSlideIndexAtCursor(elEditor.value, elEditor.selectionStart ?? 0);
  setStatus("スライドショーを準備しています...");
  try {
    const rendered = await renderForExport(source, "slide");
    await invoke<string>("start_slideshow", {
      sourcePath: source.path,
      workspacePath: source.workspacePath,
      markdown: source.markdown,
      renderedBodyHtml: rendered.html,
      themeId: source.themeId,
      customCss: source.customCss || null,
      startSlide: startIndex + 1,
    });
    setStatus(`スライド ${startIndex + 1} からスライドショーをブラウザで開きました（F キーで全画面、P キーで発表者ビュー）`);
  } catch (err) {
    setStatus(`スライドショーを開始できませんでした: ${String(err)}`);
    showActionToast("スライドショーを開始できませんでした", String(err), { variant: "error" });
  }
}

/** 現在のファイルを前回と同じ形式・出力先・モードで出力する（初回は出力メニューを開く） */
function reexportCurrentFile(): void {
  const previous = state.currentFilePath ? exportHistory.get(state.currentFilePath) : null;
  if (!previous) {
    setStatus("このファイルはまだ出力していません。出力形式を選んでください");
    openExportMenu();
    return;
  }
  void runExport(previous.kind, { mode: previous.mode, outputPath: previous.outputPath });
}

/** PDF 生成エラーを、ユーザーが次に取れる行動がわかる説明に変換する */
function describePdfError(detail: string): string {
  if (detail.includes("ブラウザ") && (detail.includes("見つかりません") || detail.includes("起動に失敗"))) {
    return "PDF の生成には Google Chrome / Microsoft Edge / Chromium のいずれかが必要です。インストール後に再試行してください。";
  }
  if (detail.includes("秒以内に完了しなかった")) {
    return "ブラウザが応答しませんでした。ほかの Chrome ウィンドウを閉じるなどしてから再試行してください。";
  }
  return detail;
}

// --- 編集履歴（元に戻す・やり直す） ---

/** 履歴に記録済みの本文。次の変更との差分を取る基準になる */
let recordedValue = "";
/** 直前の選択範囲（変更前のカーソル位置として履歴に残す） */
let lastSelection: EditSelection = { start: 0, end: 0 };

function currentSelection(): EditSelection {
  return { start: elEditor.selectionStart, end: elEditor.selectionEnd };
}

/** 履歴に残さずに本文を差し替える（タブの切り替えなど） */
function setEditorBaseline(content: string): void {
  elEditor.value = content;
  recordedValue = elEditor.value;
  lastSelection = currentSelection();
}

/** 前回の記録から `next` への変更を、表示中のタブの履歴に残す */
function recordEdit(next: string, opts: { typing?: boolean } = {}): void {
  editorTabBar?.getActiveTab()?.history?.record(recordedValue, next, lastSelection, currentSelection(), opts);
  recordedValue = next;
}

/** 本文が変わった後の共通処理 */
function afterEditorChange(): void {
  followFrontmatterModeEdit();
  markDirty(true);
  updateLineNumbersAndStats();
  scheduleCompile();
}

/** エディタの指定範囲を置き換え、1 回の操作として履歴に残す */
function replaceEditorRangeWithUndo(
  text: string,
  start: number,
  end: number,
  nextSelStart?: number,
  nextSelEnd?: number,
  opts: { reveal?: boolean; sinceLastRecord?: boolean } = {}
): void {
  // 検索バーからの置換は、フォーカスを移さず、スクロールも検索側に任せる
  const fromFindBar = document.getElementById("find-replace-bar")?.contains(document.activeElement) ?? false;
  if (!fromFindBar) elEditor.focus({ preventScroll: true });
  ensureActiveHistory();
  if (!opts.sinceLastRecord) lastSelection = currentSelection();
  elEditor.setRangeText(text, start, end, "end");
  if (nextSelStart !== undefined && nextSelEnd !== undefined) {
    elEditor.setSelectionRange(nextSelStart, nextSelEnd);
  }
  recordEdit(elEditor.value);
  if (!fromFindBar && opts.reveal !== false) {
    const forward = elEditor.selectionDirection !== "backward";
    revealEditorOffset(elEditor, forward ? elEditor.selectionEnd : elEditor.selectionStart, { nearest: true });
  }
  afterEditorChange();
}

/** 日本語入力の括弧で選択範囲を囲む。置き換わった途中の状態を残さず、1 回の操作として履歴に残す */
const replaceComposedText: ReplaceRangeFn = (text, start, end, selStart, selEnd) =>
  replaceEditorRangeWithUndo(text, start, end, selStart, selEnd, { sinceLastRecord: true });

/** ファイルを開いていないときの最初の入力でも、取り消せるように無題のタブを先に用意する */
function ensureActiveHistory(): void {
  if (!editorTabBar) return;
  let tab = editorTabBar.getActiveTab();
  if (!tab) tab = adoptUntitledDocument();
  tab.history ??= new EditHistory();
}

function applyHistory(direction: "undo" | "redo"): void {
  const step: HistoryStep | null = editorTabBar?.getActiveTab()?.history?.[direction]() ?? null;
  if (!step) return;
  elEditor.setRangeText(step.text, step.start, step.end, "end");
  elEditor.setSelectionRange(step.selection.start, step.selection.end);
  recordedValue = elEditor.value;
  lastSelection = currentSelection();
  revealEditorOffset(elEditor, step.selection.end);
  afterEditorChange();
  const tab = editorTabBar?.getActiveTab();
  if (tab?.filePath && !tab.isMissing && tab.savedContent === elEditor.value) markDirty(false);
}

/** メニューの「元に戻す」「やり直す」: 本文以外の入力欄では、その欄の履歴を使う */
function undoOrRedoFromMenu(direction: "undo" | "redo"): void {
  const focused = document.activeElement;
  const isOtherField =
    focused !== elEditor && (focused instanceof HTMLInputElement || focused instanceof HTMLTextAreaElement);
  if (isOtherField) document.execCommand(direction);
  else if (!isModalOpen()) applyHistory(direction);
}

/** 表示中でないタブにも挿入できるようにする（画像の保存を待つ間にタブを切り替えた場合など） */
function insertBlockIntoTab(tabId: string, block: string, position: number): void {
  const tab = editorTabBar?.getTab(tabId);
  if (!tab || !editorTabBar) return;
  if (editorTabBar.getActiveTab()?.id === tab.id) {
    insertBlockAtCursor(block);
    return;
  }
  const at = insertionRange(tab.content, Math.min(position, tab.content.length), 0).start;
  const text = padBlockInsertion(tab.content, at, at, block);
  const next = tab.content.slice(0, at) + text + tab.content.slice(at);
  const cursor = { start: at + text.length, end: at + text.length };
  (tab.history ??= new EditHistory()).record(tab.content, next, { start: at, end: at }, cursor);
  tab.content = next;
  tab.selectionStart = tab.selectionEnd = cursor.start;
  editorTabBar.setTabDirty(true, tab.id);
  scheduleBackupAndSession();
}

function toHalfWidth(text: string): string {
  return text.normalize("NFKC").trim();
}

/** 行の先頭へ移動し、移動先がわかるように行を一時的に強調する */
function goToLine(line: number): void {
  const { start, end } = jumpToLine(elEditor, line);
  editorMarks.flash(start, end);
  updateCursorPosIndicator();
}

async function gotoLineFlow(): Promise<void> {
  const totalLines = elEditor.value.split("\n").length;
  const { line } = getCursorLineCol(elEditor);
  const input = await promptModal(
    "指定行へ移動",
    `移動先の行番号を入力してください (1 〜 ${totalLines}):`,
    String(line),
    (value) => (/^[1-9]\d*$/.test(toHalfWidth(value)) ? null : `1 〜 ${totalLines} の数字を入力してください`)
  );
  if (input) goToLine(Number(toHalfWidth(input)));
}

function applyTextEdit(edit: TextEdit | null): void {
  if (edit) replaceEditorRangeWithUndo(edit.text, edit.start, edit.end, edit.selStart, edit.selEnd);
}

function insertSnippetAtCursor(snippetKey: string): void {
  const snippet = SNIPPETS[snippetKey];
  if (snippet) applyTextEdit(applySnippet(elEditor.value, elEditor.selectionStart, elEditor.selectionEnd, snippet));
}

/** 画像などを、選択した文字を消さずにその後ろへ挿入する */
function insertBlockAfterSelection(block: string): void {
  applyTextEdit(insertBlockAfter(elEditor.value, elEditor.selectionStart, elEditor.selectionEnd, block));
}

function formatSelection(format: string): void {
  const { value, selectionStart: start, selectionEnd: end } = elEditor;
  if (format === "link") applyTextEdit(makeLink(value, start, end));
  else applyTextEdit(toggleInline(value, start, end, format as InlineFormat));
}

/** 表と URL の貼り付けを Markdown に直す。対象でなければ false（標準の貼り付けに任せる） */
function pasteAsMarkdown(ev: ClipboardEvent): boolean {
  const plain = ev.clipboardData?.getData("text/plain") ?? "";
  const { value, selectionStart: start, selectionEnd: end } = elEditor;
  const link = linkFromPaste(value, start, end, plain);
  if (link) {
    ev.preventDefault();
    applyTextEdit(link);
    return true;
  }
  const table = tableFromPaste(plain, ev.clipboardData?.getData("text/html") ?? "");
  if (!table || start < frontmatterEnd(value) || isInCode(value, start)) return false;
  ev.preventDefault();
  // 先に元の文字を貼り付けておき、1 回の「元に戻す」で表にする前へ戻れるようにする
  const raw = plain.replace(/\r\n?/g, "\n");
  replaceEditorRangeWithUndo(raw, start, end);
  const pastedEnd = start + raw.length;
  replaceEditorRangeWithUndo(padBlockInsertion(elEditor.value, start, pastedEnd, table), start, pastedEnd);
  setStatus("貼り付けた表を Markdown の表にしました（元に戻すと、元の文字に戻ります）");
  return true;
}

const EDITOR_FONT_STEP_PX = 1;

/** エディタの文字の大きさを変える。0 で標準に戻す */
function zoomEditor(direction: 1 | -1 | 0): void {
  if (!settingsController) return;
  const current = settingsController.getSettings().fontSizePx;
  const next = settingsController.updateSettings({
    fontSizePx: direction === 0 ? DEFAULT_EDITOR_SETTINGS.fontSizePx : current + direction * EDITOR_FONT_STEP_PX,
  });
  setStatus(`エディタの文字の大きさ: ${next.fontSizePx}px`);
}

/** 前後の本文と混ざらないよう、空行を補って挿入する */
function insertBlockAtCursor(block: string): void {
  const { value } = elEditor;
  const { start, end } = insertionRange(value, elEditor.selectionStart, elEditor.selectionEnd);
  replaceEditorRangeWithUndo(padBlockInsertion(value, start, end, block), start, end);
}

// ============================================================================
// Event Listeners & Initialization
// ============================================================================

/** プレビュー内のリンク: 外部 URL は既定のブラウザで開き、ページ内リンクはプレビュー内で移動する */
async function followLink(target: LinkTarget): Promise<void> {
  if (target.kind === "external") {
    try {
      await invoke("open_external_url", { url: target.url });
      setStatus(`既定のアプリでリンクを開きました: ${target.url}`);
    } catch (err) {
      reportError("リンクを開けませんでした", err);
    }
    return;
  }
  if (target.kind === "unsupported") {
    // 隣の資料へのリンクは、エディタのタブで開く
    const file = /^(?![a-z][a-z0-9+.-]*:|\/)([^?#]+\.(?:md|markdown))(?:#.*)?$/i.exec(target.href)?.[1];
    const baseDir = getCurrentBaseDir();
    if (file && baseDir) {
      const path = resolveRelativePath(baseDir, readablePath(file));
      await openFile(path, basenameFromPath(path));
      return;
    }
    showActionToast("このリンクはプレビューでは開けません", target.href || "リンク先が指定されていません");
    return;
  }
  if (target.id === "") {
    elPreviewViewport.scrollTo({ top: 0 });
    return;
  }
  // アプリ本体の UI 要素と id が重なっても誤って移動しないよう、プレビュー内だけを探す
  const id = CSS.escape(target.id);
  const dest = elPreviewContent.querySelector<HTMLElement>(`[id="${id}"], a[name="${id}"]`);
  if (!dest) {
    showActionToast("リンク先の見出しが見つかりません", `#${target.id}`);
    return;
  }
  const slide = dest.closest<HTMLElement>(".lecture-slide");
  if (state.mode === "slide" && slide) {
    const slides = Array.from(elPreviewContent.querySelectorAll<HTMLElement>(".lecture-slide"));
    state.currentSlideIndex = Math.max(0, slides.indexOf(slide));
    updateSlideVisibility();
  }
  dest.scrollIntoView({ block: "start" });
}

function bindEvents(): void {
  setupDialogFallbacks();
  interceptLinkClicks((target) => void followLink(target));

  elPreviewContent.addEventListener("click", (event) => {
    const targetEl = event.target instanceof Element ? event.target : null;
    const btn = targetEl?.closest<HTMLButtonElement>('button.code-copy-btn[command="--copy"]');
    if (!btn) return;
    const targetId = btn.getAttribute("commandfor");
    const pre = targetId ? document.getElementById(targetId) : null;
    if (!pre) return;
    const text = (pre.innerText || pre.textContent || "").replace(/\n$/, "");
    if (!text) return;
    void (async () => {
      try {
        await navigator.clipboard.writeText(text);
        btn.setAttribute("data-copied", "");
        btn.textContent = "✓ コピー済";
        setStatus("コードブロックをクリップボードにコピーしました");
        window.setTimeout(() => {
          btn.removeAttribute("data-copied");
          btn.textContent = "コピー";
        }, 1800);
      } catch (err) {
        reportError("コードをコピーできませんでした", err);
      }
    })();
  });

  elPreviewContent.addEventListener("dblclick", (event) => {
    const target = event.target instanceof Element ? event.target : null;
    if (!target || target === elPreviewContent || target.closest("a, button, input, summary")) return;
    goToSourceOf(target);
  });

  // Editor typing & scroll sync
  /** 変換を始める前の選択文字列（全角括弧で囲むため） */
  let replacedSelection = { start: 0, text: "" };
  const captureSelectedText = () => {
    const { start, end } = currentSelection();
    replacedSelection = { start, text: elEditor.value.slice(start, end) };
  };
  /** Esc の直後の Tab は、インデントではなく次の要素への移動に使う */
  let tabLeavesEditor = false;
  elEditor.addEventListener("pointerdown", () => {
    tabLeavesEditor = false;
  });

  elEditor.addEventListener("beforeinput", (e) => {
    if (e.inputType === "historyUndo" || e.inputType === "historyRedo") {
      e.preventDefault();
      applyHistory(e.inputType === "historyUndo" ? "undo" : "redo");
      return;
    }
    if (e.isComposing) return;
    ensureActiveHistory();
    lastSelection = currentSelection();
    captureSelectedText();
  });
  elEditor.addEventListener("compositionstart", () => {
    ensureActiveHistory();
    lastSelection = currentSelection();
    captureSelectedText();
  });
  elEditor.addEventListener("compositionend", (e) => {
    const { start, text } = replacedSelection;
    if (wrapAfterComposition(elEditor, start, text, e.data, replaceComposedText)) return;
    // 変換の途中経過は履歴に残さず、確定した時点でまとめて 1 回の変更にする
    recordEdit(elEditor.value, { typing: true });
  });
  elEditor.addEventListener("input", (ev) => {
    const e = ev as InputEvent;
    tabLeavesEditor = false;
    if (!e.isComposing) {
      if (e.inputType === "insertText" && e.data) {
        const { start, text } = replacedSelection;
        if (wrapAfterComposition(elEditor, start, text, e.data, replaceComposedText)) return;
      }
      recordEdit(elEditor.value, { typing: e.inputType?.startsWith("insertText") || e.inputType?.startsWith("deleteContent") });
    }
    afterEditorChange();
  });

  elEditor.addEventListener("paste", (ev) => {
    if (pasteAsMarkdown(ev)) return;
    const tabId = editorTabBar?.getActiveTab()?.id ?? null;
    const position = elEditor.selectionEnd;
    void handleClipboardImagePaste(ev, {
      savePastedImage: async (bytes, ext) => {
        const baseDir = getCurrentBaseDir();
        if (!baseDir) {
          throw new Error("保存先のフォルダが開かれていません");
        }
        const relPath = await invoke<string>("save_pasted_image", {
          baseDir,
          imageBytes: Array.from(bytes),
          ext,
        });
        if (fileExplorer) {
          void refreshFileList();
        }
        return relPath;
      },
      insertText: (text) => {
        if (tabId) insertBlockIntoTab(tabId, text, position);
        else insertBlockAtCursor(text);
      },
      onLog: setStatus,
      onError: (err) => reportError("画像を貼り付けられませんでした", err),
    });
  });

  elEditor.addEventListener("scroll", () => {
    elLineNumbers.scrollTop = elEditor.scrollTop;
    elEditorHighlight.scrollTop = elEditor.scrollTop;
    elEditorHighlight.scrollLeft = elEditor.scrollLeft;
    editorMarks.syncScroll();
    scheduleBackupAndSession();
  });
  // 編集せずに終了しても、最後に見ていた位置を次の起動で復元できるように残す
  elEditor.addEventListener("keyup", scheduleBackupAndSession);
  elEditor.addEventListener("click", scheduleBackupAndSession);

  elEditor.addEventListener("keyup", updateCursorPosIndicator);
  elEditor.addEventListener("click", updateCursorPosIndicator);
  elEditor.addEventListener("select", updateCursorPosIndicator);

  elEditor.addEventListener("keydown", (e) => {
    // 変換中のキーは日本語入力に任せる
    if (e.isComposing || e.keyCode === 229) return;
    const mod = isModKey(e);
    const leavesEditor = tabLeavesEditor;
    if (e.key !== "Shift") tabLeavesEditor = e.key === "Escape";

    if (mod && !e.altKey) {
      const k = e.key.toLowerCase();
      if (k === "z" || (k === "y" && !IS_MAC && !e.shiftKey)) {
        e.preventDefault();
        applyHistory(k === "y" || e.shiftKey ? "redo" : "undo");
        return;
      }
    }

    if (mod && !e.shiftKey && !e.altKey) {
      const k = e.key.toLowerCase();
      if (k === "s") {
        e.preventDefault();
        void saveCurrentFile();
        return;
      }
      if (k === "f") {
        e.preventDefault();
        findReplaceController?.openFind(false);
        return;
      }
      if (k === "h") {
        e.preventDefault();
        findReplaceController?.openFind(true);
        return;
      }
      if (k === "g") {
        e.preventDefault();
        void gotoLineFlow();
        return;
      }
    }

    if (mod && e.altKey && e.code === "KeyF") {
      e.preventDefault();
      findReplaceController?.openFind(true);
      return;
    }

    if (mod && e.shiftKey && !e.altKey) {
      const k = e.key.toLowerCase();
      if (k === "d") {
        e.preventDefault();
        duplicateSelectedLines(elEditor, replaceEditorRangeWithUndo);
        return;
      }
      if (k === "k") {
        e.preventDefault();
        deleteSelectedLines(elEditor, replaceEditorRangeWithUndo);
        return;
      }
    }

    if (e.altKey && !mod && !e.shiftKey) {
      if (e.key === "ArrowUp") {
        e.preventDefault();
        moveSelectedLines(elEditor, -1, replaceEditorRangeWithUndo);
        return;
      }
      if (e.key === "ArrowDown") {
        e.preventDefault();
        moveSelectedLines(elEditor, 1, replaceEditorRangeWithUndo);
        return;
      }
    }

    // Tab / Shift+Tab: single-line & multi-line indent/outdent
    if (e.key === "Tab" && !mod && !e.altKey && !e.ctrlKey) {
      if (leavesEditor) return;
      e.preventDefault();
      indentOrOutdentSelection(
        elEditor,
        e.shiftKey,
        replaceEditorRangeWithUndo,
        settingsController?.getSettings().tabSize
      );
      return;
    }

    // Smart Enter
    if (e.key === "Enter" && !e.shiftKey && !mod && !e.altKey) {
      if (handleSmartEnter(elEditor, replaceEditorRangeWithUndo)) {
        e.preventDefault();
      }
      return;
    }

    // Wrap selected text with paired punctuation/brackets (`*`, `` ` ``, `(`, `[`, `「`, etc.)
    if (!mod && !e.altKey && !e.ctrlKey) {
      if (wrapSelectionWithPair(elEditor, e.key, replaceEditorRangeWithUndo)) {
        e.preventDefault();
      }
    }
  });

  // Mode buttons
  btnModeDoc.addEventListener("click", () => chooseRenderMode("document"));
  btnModeSlide.addEventListener("click", () => chooseRenderMode("slide"));

  // Slide navigation
  btnPrevSlide.addEventListener("click", () => {
    if (state.currentSlideIndex > 0) selectSlide(state.currentSlideIndex - 1);
  });

  btnNextSlide.addEventListener("click", () => {
    if (state.currentSlideIndex + 1 < state.totalSlides) selectSlide(state.currentSlideIndex + 1);
  });

  btnSlideViewMode.addEventListener("click", () => {
    state.slideSingleView = !state.slideSingleView;
    btnSlideViewMode.textContent = state.slideSingleView ? "一覧表示" : "単一表示";
    updateSlideVisibility();
  });

  // Lecture CSS Theme selector & custom CSS editor
  selectLectureTheme.addEventListener("change", () => {
    const selectedId = selectLectureTheme.value;
    // フロントマターに既に `theme:` がある場合は自動で書き換え同期する
    updateMarkdownFrontmatterTheme(selectedId, false);
    lastFrontmatterTheme = frontmatterTheme(elEditor.value);
    tabInlineCss.delete(currentTabKey());
    tabThemes.set(currentTabKey(), { theme: selectedId, declared: lastFrontmatterTheme });
    applyLectureThemeToPreview(selectedId);
    void compileCurrentMarkdown();
    scheduleBackupAndSession();
    setStatus(`資料テーマを「${selectedId}」に切り替えました`);
  });

  btnClearInlineCss.addEventListener("click", () => {
    tabInlineCss.delete(currentTabKey());
    applyLectureThemeToPreview(state.currentThemeId);
    elActiveThemeIndicator.focus();
    setStatus("一時適用していたカスタム CSS を解除しました");
  });

  // テーマ ID の欄での Enter で、意図せず適用・保存されないようにする
  inputThemeId.addEventListener("keydown", (e) => {
    if (e.key === "Enter") e.preventDefault();
  });
  modalThemeEditor.addEventListener("close", () => {
    void handleThemeEditorModalClose();
  });

  btnParentDir.addEventListener("click", () => void navigateToParentDirectory());
  btnRevealExplorer.addEventListener("click", () =>
    void revealInExplorer(state.currentFilePath || state.workspacePath)
  );
  btnOpenTerminal?.addEventListener("click", () =>
    void openInTerminal(state.currentFilePath || state.workspacePath)
  );
  elWorkspacePathLabel.addEventListener("click", () =>
    void revealInExplorer(state.workspacePath)
  );
  btnRefreshTree.addEventListener("click", () => {
    if (fileExplorer) {
      void refreshFileList();
    } else {
      void loadWorkspace(state.workspacePath);
    }
  });

  btnClearLogs.addEventListener("click", () => {
    activityLogs.length = 0;
    renderActivityLogs();
  });

  document.getElementById("btn-quick-find")?.addEventListener("click", () => {
    findReplaceController?.openFind(false);
  });
  document.getElementById("btn-quick-outline")?.addEventListener("click", () => {
    outlineQuickJump?.open();
  });
  document.getElementById("btn-quick-settings")?.addEventListener("click", () => {
    settingsController?.openModal();
  });

  elSaveStatusBadge?.addEventListener("click", () => {
    void saveCurrentFile();
  });
  elEditorCursorPos.addEventListener("click", () => {
    void gotoLineFlow();
  });
  elActiveThemeIndicator.addEventListener("click", () => {
    openCustomThemeEditorModal();
  });

  if (btnToggleScrollSync) {
    btnToggleScrollSync.addEventListener("click", () => {
      const current = settingsController
        ? settingsController.getSettings().syncScroll
        : (editorPreviewSync?.isEnabled() ?? true);
      const next = !current;
      if (settingsController) {
        settingsController.updateSettings({ syncScroll: next });
      } else {
        editorPreviewSync?.setEnabled(next);
        updateScrollSyncToggleUI(next);
      }
      if (next) {
        editorPreviewSync?.syncNow({ smooth: true });
      }
      setStatus(`プレビューのスクロール追従を ${next ? "ON" : "OFF"} にしました`);
    });
  }
}

function updateScrollSyncToggleUI(enabled: boolean): void {
  if (!btnToggleScrollSync) return;
  btnToggleScrollSync.classList.toggle("active", enabled);
  btnToggleScrollSync.setAttribute("aria-pressed", String(enabled));
  const state = btnToggleScrollSync.querySelector(".scroll-sync-state");
  if (state) state.textContent = enabled ? ": ON" : ": OFF";
  btnToggleScrollSync.title = enabled
    ? "プレビューのスクロール追従: ON（クリックでOFF）"
    : "プレビューのスクロール追従: OFF（クリックでON）";
}

async function openFolderFlow(): Promise<void> {
  let selectedPath: string | null;
  try {
    selectedPath = await invoke<string | null>("pick_workspace_folder", {
      currentPath: state.workspacePath || null,
    });
  } catch {
    // Fallback to text prompt if native dialog fails
    selectedPath = await promptModal(
      "講義フォルダ（ワークスペース）の変更",
      "開きたいディレクトリの絶対パスを入力してください:",
      state.workspacePath
    );
  }
  if (selectedPath) await switchWorkspace(selectedPath);
}

async function insertImageFlow(): Promise<void> {
  try {
    const imagePath = await invoke<string | null>("pick_image_file", {
      workspacePath: state.workspacePath,
      currentFilePath: state.currentFilePath || null,
    });
    if (imagePath) await insertImageFiles([imagePath]);
  } catch (err) {
    reportError("画像を挿入できませんでした", err);
  }
}

/** 画像ファイルを相対パスで挿入する。作業フォルダの外の画像は、資料の隣の images フォルダへコピーする */
async function insertImageFiles(paths: string[]): Promise<void> {
  const tabId = editorTabBar?.getActiveTab()?.id ?? null;
  const position = elEditor.selectionEnd;
  const baseDir = getCurrentBaseDir();
  const tags: string[] = [];
  const copied: string[] = [];
  for (const path of paths) {
    try {
      if (!baseDir) throw new Error("保存先のフォルダが開かれていません");
      const linked = await invoke<{ path: string; copied: boolean }>("link_image", {
        baseDir,
        workspacePath: state.workspacePath,
        imagePath: path,
      });
      tags.push(imageMarkdown(linked.path));
      if (linked.copied) copied.push(linked.path);
    } catch (err) {
      reportError(`画像「${basenameFromPath(path)}」を挿入できませんでした`, err);
    }
  }
  if (tags.length === 0) return;
  const block = tags.join("\n\n");
  // コピーしている間に別のタブへ切り替えても、元の文書に入れる
  if (tabId && editorTabBar?.getActiveTab()?.id !== tabId) insertBlockIntoTab(tabId, block, position);
  else insertBlockAfterSelection(block);
  setStatus(`画像を挿入しました: ${tags.length} 件`);
  if (copied.length > 0) {
    showActionToast("フォルダの外の画像をコピーしました", `元の画像を片付けても表示されるよう、資料の隣に置きました。\n${copied.join("\n")}`);
    await refreshFileList();
  }
}

function isImagePath(p: string): boolean {
  return /\.(png|jpe?g|gif|webp|svg|bmp|ico|avif)$/i.test(p);
}

async function handleDroppedPaths(paths: string[]): Promise<void> {
  const images = paths.filter(isImagePath);
  if (images.length > 0) await insertImageFiles(images);
  await openPaths(paths.filter((p) => !isImagePath(p)));
}

/** 渡された Markdown ファイル・フォルダを開く */
async function openPaths(others: string[]): Promise<void> {
  // 作業フォルダを切り替えると開いているタブが閉じるので、切り替えるのは多くても 1 回、
  // 今のフォルダのファイルが混じっていなければ、にする
  let canSwitch = !others.some(isInsideWorkspace);
  for (const path of others) {
    try {
      const info = await invoke<DroppedPathInfo>("inspect_dropped_path", { path });
      if (info.is_dir) {
        // 作業フォルダは 1 つなので、フォルダを開いたら残りは扱わない
        await switchWorkspace(info.workspace_path);
        return;
      }
      if (!info.file_path || !info.file_name) continue;
      if (!/\.(md|markdown)$/i.test(info.file_name)) {
        throw new Error(
          `「${info.file_name}」には対応していません。開けるのは Markdown（.md / .markdown）とフォルダです。画像は、文書を開いてからドロップすると挿入できます`
        );
      }
      if (canSwitch && !editorTabBar?.findTabByPath(info.file_path)) {
        if (!(await switchWorkspace(info.workspace_path, { autoOpen: false }))) return;
        canSwitch = false;
      }
      await openFile(info.file_path, info.file_name);
    } catch (err) {
      reportError("ファイルを開けませんでした", err);
    }
  }
}

let openingRequested = false;
let openRequestedAgain = false;

/**
 * Finder / エクスプローラーで Lectern を選んで開いたファイルを開く。
 * 確認の画面が出ている間は、それが閉じるのを待つ
 */
async function openRequestedPaths(): Promise<void> {
  openRequestedAgain = true;
  if (openingRequested) return;
  openingRequested = true;
  try {
    // 開いている間に届いた分も、続けて開く
    while (openRequestedAgain) {
      openRequestedAgain = false;
      while (isModalOpen()) await new Promise((resolve) => window.setTimeout(resolve, 200));
      const paths = await invoke<string[]>("take_pending_open_paths");
      if (paths.length > 0) await openPaths(paths);
    }
  } catch (err) {
    reportError("ファイルを開けませんでした", err);
  } finally {
    openingRequested = false;
  }
}

/** 起動が終わってから呼ぶ。それまでに届いたファイルもここで開く */
async function setupOpenRequests(): Promise<void> {
  try {
    await listen("open-paths", () => void openRequestedPaths());
  } catch {
    return; // Tauri の外で動いている
  }
  await openRequestedPaths();
}

async function setupNativeDragDrop(): Promise<void> {
  try {
    await getCurrentWebview().onDragDropEvent((event) => {
      if (event.payload.type !== "drop" || isModalOpen()) return;
      void handleDroppedPaths(event.payload.paths);
    });
  } catch (_) {
    // Ignore if running outside Tauri webview
  }
}

// ============================================================================
// Resizable Split Panes & Pane Visibility Toggles (with localStorage persistence)
// ============================================================================

const LAYOUT_STORAGE_KEY = "lectern-pane-layout-v1";

interface PaneLayoutState {
  sidebarVisible: boolean;
  previewVisible: boolean;
  sidebarWidthPx: number;
  previewWidthPct: number;
}

const DEFAULT_LAYOUT: PaneLayoutState = {
  sidebarVisible: true,
  previewVisible: true,
  sidebarWidthPx: 240,
  previewWidthPct: 48,
};

const layoutState: PaneLayoutState = loadLayoutState();

function loadLayoutState(): PaneLayoutState {
  try {
    const raw = localStorage.getItem(LAYOUT_STORAGE_KEY);
    if (raw) {
      const parsed = JSON.parse(raw) as Partial<PaneLayoutState>;
      return {
        sidebarVisible: parsed.sidebarVisible ?? DEFAULT_LAYOUT.sidebarVisible,
        previewVisible: parsed.previewVisible ?? DEFAULT_LAYOUT.previewVisible,
        sidebarWidthPx:
          typeof parsed.sidebarWidthPx === "number"
            ? Math.min(520, Math.max(160, parsed.sidebarWidthPx))
            : DEFAULT_LAYOUT.sidebarWidthPx,
        previewWidthPct:
          typeof parsed.previewWidthPct === "number"
            ? Math.min(78, Math.max(20, parsed.previewWidthPct))
            : DEFAULT_LAYOUT.previewWidthPct,
      };
    }
  } catch (_) {}
  return { ...DEFAULT_LAYOUT };
}

function saveLayoutState(): void {
  try {
    localStorage.setItem(LAYOUT_STORAGE_KEY, JSON.stringify(layoutState));
  } catch (_) {}
}

const MIN_SIDEBAR_PX = 160;
const MIN_PREVIEW_PX = 260;
const MIN_EDITOR_PX = 260;
const RESIZER_PX = 6;

/** 保存した幅を、エディタの最小幅が残るように今のウィンドウへ収めた値にする */
function effectivePaneWidths(): { sidebar: number; preview: number; total: number } {
  const total = elWorkspaceGrid.clientWidth || window.innerWidth;
  const { sidebarVisible, previewVisible } = layoutState;
  const room =
    total - MIN_EDITOR_PX - (sidebarVisible ? RESIZER_PX : 0) - (previewVisible ? RESIZER_PX : 0);
  const sidebarMax = room - (previewVisible ? MIN_PREVIEW_PX : 0);
  const sidebar = sidebarVisible
    ? Math.max(MIN_SIDEBAR_PX, Math.min(layoutState.sidebarWidthPx, sidebarMax))
    : 0;
  const preview = previewVisible
    ? Math.max(MIN_PREVIEW_PX, Math.min((layoutState.previewWidthPct / 100) * total, room - sidebar))
    : 0;
  return { sidebar, preview, total };
}

function applyPaneWidths(): void {
  const { sidebar, preview, total } = effectivePaneWidths();
  if (sidebar > 0) {
    elWorkspaceGrid.style.setProperty("--sidebar-width", `${Math.round(sidebar)}px`);
    elResizerSidebar.setAttribute("aria-valuemin", String(MIN_SIDEBAR_PX));
    elResizerSidebar.setAttribute("aria-valuemax", "520");
    elResizerSidebar.setAttribute("aria-valuenow", String(Math.round(sidebar)));
    elResizerSidebar.setAttribute("aria-valuetext", `${Math.round(sidebar)} ピクセル`);
  }
  if (preview > 0) {
    const pct = Math.round((preview / total) * 100);
    elWorkspaceGrid.style.setProperty("--preview-width", `${Math.floor(preview)}px`);
    elResizerPreview.setAttribute("aria-valuemin", "20");
    elResizerPreview.setAttribute("aria-valuemax", "78");
    elResizerPreview.setAttribute("aria-valuenow", String(pct));
    elResizerPreview.setAttribute("aria-valuetext", `画面幅の ${pct}%`);
  }
}

/** 境界線の操作で幅を変える。今のウィンドウに収まらない分は保存しない */
function setPaneWidth(change: { sidebarPx?: number; previewPct?: number }): void {
  const saved = { ...layoutState };
  const before = effectivePaneWidths();
  if (change.sidebarPx !== undefined) {
    layoutState.sidebarWidthPx = Math.min(520, Math.max(MIN_SIDEBAR_PX, change.sidebarPx));
    // もう一方のペインは、今見えている幅より縮めない
    const { total } = effectivePaneWidths();
    const previewNow = layoutState.previewVisible ? elPanePreview.getBoundingClientRect().width : 0;
    const max = total - previewNow - MIN_EDITOR_PX - RESIZER_PX * 2;
    layoutState.sidebarWidthPx = Math.max(MIN_SIDEBAR_PX, Math.min(layoutState.sidebarWidthPx, max));
  }
  if (change.previewPct !== undefined) {
    layoutState.previewWidthPct = Math.min(78, Math.max(20, change.previewPct));
    const { preview, total } = effectivePaneWidths();
    layoutState.previewWidthPct = Math.min(78, Math.max(20, (preview / total) * 100));
  }
  // これ以上動かせないときは、広いウィンドウで使う幅の設定をそのまま残す
  const after = effectivePaneWidths();
  if (Math.abs(after.sidebar - before.sidebar) < 1 && Math.abs(after.preview - before.preview) < 1) {
    layoutState.sidebarWidthPx = saved.sidebarWidthPx;
    layoutState.previewWidthPct = saved.previewWidthPct;
  }
  applyPaneWidths();
}

function applyLayoutState(): void {
  elPaneSidebar.hidden = !layoutState.sidebarVisible;
  elResizerSidebar.hidden = !layoutState.sidebarVisible;

  elPanePreview.hidden = !layoutState.previewVisible;
  elResizerPreview.hidden = !layoutState.previewVisible;

  applyPaneWidths();

  btnToggleSidebar.classList.toggle("active", layoutState.sidebarVisible);
  btnToggleSidebar.setAttribute("aria-pressed", String(layoutState.sidebarVisible));

  btnTogglePreview.classList.toggle("active", layoutState.previewVisible);
  btnTogglePreview.setAttribute("aria-pressed", String(layoutState.previewVisible));
}

function toggleSidebarVisibility(force?: boolean): void {
  layoutState.sidebarVisible = force ?? !layoutState.sidebarVisible;
  applyLayoutState();
  saveLayoutState();
  setStatus(
    layoutState.sidebarVisible
      ? "ファイルエクスプローラーを表示しました"
      : "ファイルエクスプローラーを非表示にしました"
  );
}

function togglePreviewVisibility(force?: boolean): void {
  const wasHidden = !layoutState.previewVisible;
  layoutState.previewVisible = force ?? !layoutState.previewVisible;
  applyLayoutState();
  saveLayoutState();
  if (wasHidden && layoutState.previewVisible) {
    void compileCurrentMarkdown();
  }
  setStatus(
    layoutState.previewVisible
      ? "プレビューウィンドウを表示しました"
      : "プレビューウィンドウを非表示にしました"
  );
}

function setupPaneLayoutAndResizers(): void {
  applyLayoutState();

  // Toggle & Close buttons
  btnToggleSidebar.addEventListener("click", () => toggleSidebarVisibility());
  btnCloseSidebar.addEventListener("click", () => toggleSidebarVisibility(false));

  btnTogglePreview.addEventListener("click", () => togglePreviewVisibility());
  btnClosePreview?.addEventListener("click", () => togglePreviewVisibility(false));

  // Global keyboard shortcuts:
  // Cmd/Ctrl + B (Sidebar), Cmd/Ctrl + \ (Preview), Cmd/Ctrl + , (Settings),
  // Cmd/Ctrl + Shift + O (Outline), Cmd/Ctrl + W (Close Active Tab),
  // Ctrl + Tab / Ctrl + Shift + Tab / Cmd+Alt+Arrow / Ctrl+PageUp/Down (Switch Tabs)
  window.addEventListener("keydown", (e) => {
    if (isModalOpen() || e.isComposing || e.keyCode === 229) return;
    if (e.ctrlKey && !e.metaKey && !e.altKey && e.key === "Tab") {
      if (editorTabBar && editorTabBar.getTabs().length > 1) {
        e.preventDefault();
        editorTabBar.cycleTab(e.shiftKey ? -1 : 1, captureEditorSnapshot());
        return;
      }
    }
    if (e.ctrlKey && !e.metaKey && !e.altKey && !e.shiftKey) {
      if (e.key === "PageDown") {
        e.preventDefault();
        editorTabBar?.cycleTab(1, captureEditorSnapshot());
        return;
      }
      if (e.key === "PageUp") {
        e.preventDefault();
        editorTabBar?.cycleTab(-1, captureEditorSnapshot());
        return;
      }
    }
    if (e.metaKey && e.altKey && !e.ctrlKey && !e.shiftKey) {
      if (e.key === "ArrowRight") {
        e.preventDefault();
        editorTabBar?.cycleTab(1, captureEditorSnapshot());
        return;
      }
      if (e.key === "ArrowLeft") {
        e.preventDefault();
        editorTabBar?.cycleTab(-1, captureEditorSnapshot());
        return;
      }
    }
    if (isModKey(e) && e.shiftKey && !e.altKey) {
      if (e.key.toLowerCase() === "o") {
        e.preventDefault();
        outlineQuickJump?.open();
        return;
      }
    }
    if (isModKey(e) && !e.shiftKey && !e.altKey) {
      const key = e.key.toLowerCase();
      if (key === "b") {
        e.preventDefault();
        toggleSidebarVisibility();
      } else if (e.key === "\\" || e.key === "¥" || e.code === "IntlYen") {
        e.preventDefault();
        togglePreviewVisibility();
      } else if (e.key === ",") {
        e.preventDefault();
        settingsController?.openModal();
      } else if (key === "w") {
        const activeTab = editorTabBar?.getActiveTab();
        if (activeTab) {
          e.preventDefault();
          void editorTabBar?.closeTab(activeTab.id, captureEditorSnapshot());
        }
      } else if (key === "n") {
        e.preventDefault();
        void createNewFileFlow();
      }
    }
    if (isModKey(e) && !e.altKey) {
      // 配列によって「+」の入力に Shift が要るかどうかが違うので、文字で判定する
      const direction = ["+", "="].includes(e.key) ? 1 : e.key === "-" && !e.shiftKey ? -1 : e.key === "0" ? 0 : null;
      if (direction !== null) {
        e.preventDefault();
        zoomEditor(direction);
      }
    }
  });

  new ResizeObserver(() => applyPaneWidths()).observe(elWorkspaceGrid);

  // 1. Left Resizer (Sidebar width in px)
  let draggingSidebar = false;
  elResizerSidebar.addEventListener("pointerdown", (e) => {
    draggingSidebar = true;
    elResizerSidebar.classList.add("dragging");
    document.body.classList.add("is-resizing");
    elResizerSidebar.setPointerCapture(e.pointerId);
  });

  elResizerSidebar.addEventListener("pointermove", (e) => {
    if (!draggingSidebar) return;
    const gridRect = elWorkspaceGrid.getBoundingClientRect();
    setPaneWidth({ sidebarPx: e.clientX - gridRect.left });
  });

  const endSidebarDrag = () => {
    if (!draggingSidebar) return;
    draggingSidebar = false;
    elResizerSidebar.classList.remove("dragging");
    document.body.classList.remove("is-resizing");
    saveLayoutState();
  };
  elResizerSidebar.addEventListener("pointerup", endSidebarDrag);
  elResizerSidebar.addEventListener("pointercancel", endSidebarDrag);

  elResizerSidebar.addEventListener("dblclick", () => {
    layoutState.sidebarWidthPx = DEFAULT_LAYOUT.sidebarWidthPx;
    applyLayoutState();
    saveLayoutState();
    setStatus("ファイル一覧の幅をデフォルトにリセットしました");
  });

  elResizerSidebar.addEventListener("keydown", (e) => {
    if (e.key === "ArrowLeft") {
      e.preventDefault();
      setPaneWidth({ sidebarPx: effectivePaneWidths().sidebar - 20 });
      saveLayoutState();
    } else if (e.key === "ArrowRight") {
      e.preventDefault();
      setPaneWidth({ sidebarPx: effectivePaneWidths().sidebar + 20 });
      saveLayoutState();
    }
  });

  // 2. Right Resizer (Preview width in %)
  let draggingPreview = false;
  elResizerPreview.addEventListener("pointerdown", (e) => {
    draggingPreview = true;
    elResizerPreview.classList.add("dragging");
    document.body.classList.add("is-resizing");
    elResizerPreview.setPointerCapture(e.pointerId);
  });

  elResizerPreview.addEventListener("pointermove", (e) => {
    if (!draggingPreview) return;
    const gridRect = elWorkspaceGrid.getBoundingClientRect();
    if (gridRect.width <= 0) return;

    setPaneWidth({ previewPct: ((gridRect.right - e.clientX) / gridRect.width) * 100 });
  });

  const endPreviewDrag = () => {
    if (!draggingPreview) return;
    draggingPreview = false;
    elResizerPreview.classList.remove("dragging");
    document.body.classList.remove("is-resizing");
    saveLayoutState();
  };
  elResizerPreview.addEventListener("pointerup", endPreviewDrag);
  elResizerPreview.addEventListener("pointercancel", endPreviewDrag);

  elResizerPreview.addEventListener("dblclick", () => {
    layoutState.previewWidthPct = DEFAULT_LAYOUT.previewWidthPct;
    applyLayoutState();
    saveLayoutState();
    setStatus("プレビューの幅をデフォルトにリセットしました");
  });

  elResizerPreview.addEventListener("keydown", (e) => {
    if (e.key === "ArrowLeft") {
      e.preventDefault();
      const { preview, total } = effectivePaneWidths();
      setPaneWidth({ previewPct: (preview / total) * 100 + 3 });
      saveLayoutState();
    } else if (e.key === "ArrowRight") {
      e.preventDefault();
      const { preview, total } = effectivePaneWidths();
      setPaneWidth({ previewPct: (preview / total) * 100 - 3 });
      saveLayoutState();
    }
  });
}

// ============================================================================
// Recent Workspaces History (Latest 10) & Auto-Restore on Launch
// ============================================================================

const RECENT_WORKSPACES_STORAGE_KEY = "lectern-recent-workspaces-v1";
const MAX_RECENT_WORKSPACES = 10;

let recentWorkspaces: string[] = loadRecentWorkspaces();

function loadRecentWorkspaces(): string[] {
  try {
    const raw = localStorage.getItem(RECENT_WORKSPACES_STORAGE_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed
      .filter((item): item is string => typeof item === "string" && item.trim().length > 0)
      .slice(0, MAX_RECENT_WORKSPACES);
  } catch (_) {
    return [];
  }
}

function saveRecentWorkspaces(): void {
  try {
    localStorage.setItem(
      RECENT_WORKSPACES_STORAGE_KEY,
      JSON.stringify(recentWorkspaces.slice(0, MAX_RECENT_WORKSPACES))
    );
  } catch (_) {}
}

interface MenuActionPayload {
  action: string;
  path: string | null;
}

async function syncRecentWorkspacesToNativeMenu(): Promise<void> {
  try {
    await invoke("update_recent_workspaces_menu", {
      recentPaths: recentWorkspaces.slice(0, MAX_RECENT_WORKSPACES),
    });
  } catch (_) {
    // Ignore when running outside Tauri
  }
}

function recordRecentWorkspace(workspacePath: string): void {
  const normalized = workspacePath.trim();
  if (!normalized) return;
  recentWorkspaces = [
    normalized,
    ...recentWorkspaces.filter((p) => p !== normalized),
  ].slice(0, MAX_RECENT_WORKSPACES);
  saveRecentWorkspaces();
  void syncRecentWorkspacesToNativeMenu();
}

function removeRecentWorkspace(workspacePath: string): void {
  recentWorkspaces = recentWorkspaces.filter((p) => p !== workspacePath);
  saveRecentWorkspaces();
  void syncRecentWorkspacesToNativeMenu();
}

async function openRecentWorkspacePath(dirPath: string): Promise<void> {
  await switchWorkspace(dirPath, { onUnavailable: () => removeRecentWorkspace(dirPath) });
}

async function setupNativeMenuListener(): Promise<void> {
  try {
    await listen<MenuActionPayload>("menu-action", (event) => {
      const { action, path } = event.payload;
      if (action === "edit:undo" || action === "edit:redo") {
        undoOrRedoFromMenu(action === "edit:undo" ? "undo" : "redo");
        return;
      }
      if (isModalOpen()) return;
      // ネイティブメニューの操作ではページ内クリックが起きず、ポップオーバーが自動で閉じないため
      if (exportMenu?.matches(":popover-open")) exportMenu.hidePopover();
      if (action.startsWith("insert:")) return insertSnippetAtCursor(action.slice("insert:".length));
      if (action.startsWith("format:")) return formatSelection(action.slice("format:".length));
      switch (action) {
        case "file:new":
          void createNewFileFlow();
          break;
        case "file:edit-template":
          void editTemplateFlow();
          break;
        case "file:open-folder":
          void openFolderFlow();
          break;
        case "file:open-recent":
          if (path) {
            void openRecentWorkspacePath(path);
          }
          break;
        case "file:clear-recent":
          recentWorkspaces = state.workspacePath ? [state.workspacePath] : [];
          saveRecentWorkspaces();
          void syncRecentWorkspacesToNativeMenu();
          setStatus("過去のフォルダ履歴をクリアしました");
          break;
        case "file:quick-open":
          openQuickOpen();
          break;
        case "file:reopen-tab":
          void reopenClosedTab();
          break;
        case "file:save":
          void saveCurrentFile();
          break;
        case "file:save-as":
          void saveCurrentFileAs();
          break;
        case "file:save-all":
          void saveAllFlow();
          break;
        case "file:reexport":
          reexportCurrentFile();
          break;
        case "view:start-slideshow":
          void startSlideshowFlow();
          break;
        case "file:export-html":
          void runExport("html");
          break;
        case "file:export-slideshow":
          void runExport("slideshow");
          break;
        case "file:export-pdf":
          void runExport("pdf");
          break;
        case "file:reveal-explorer":
          void revealInExplorer(state.currentFilePath || state.workspacePath);
          break;
        case "file:open-terminal":
          void openInTerminal(state.currentFilePath || state.workspacePath);
          break;
        case "edit:find":
          findReplaceController?.openFind(false);
          break;
        case "edit:replace":
          findReplaceController?.openFind(true);
          break;
        case "edit:goto-line":
          void gotoLineFlow();
          break;
        case "file:export-handout":
          openHandoutDialog();
          break;
        case "file:batch-export":
          if (state.workspacePath) openBatchExport(state.workspacePath);
          break;
        case "edit:find-in-folder":
          openWorkspaceSearch();
          break;
        case "edit:open-outline":
          outlineQuickJump?.open();
          break;
        case "edit:duplicate-line":
          duplicateSelectedLines(elEditor, replaceEditorRangeWithUndo);
          break;
        case "edit:delete-line":
          deleteSelectedLines(elEditor, replaceEditorRangeWithUndo);
          break;
        case "edit:insert-image":
          void insertImageFlow();
          break;
        case "view:zoom-in":
          zoomEditor(1);
          break;
        case "view:zoom-out":
          zoomEditor(-1);
          break;
        case "view:zoom-reset":
          zoomEditor(0);
          break;
        case "view:mode-document":
          chooseRenderMode("document");
          break;
        case "view:mode-slide":
          chooseRenderMode("slide");
          break;
        case "view:toggle-sidebar":
          toggleSidebarVisibility();
          break;
        case "view:toggle-preview":
          togglePreviewVisibility();
          break;
        case "view:edit-theme":
          openCustomThemeEditorModal();
          break;
        case "view:toggle-color-scheme":
          toggleColorScheme();
          break;
        case "view:open-logs":
          openActivityLogsModal();
          break;
        case "help:open-manual":
          openUserManualModal();
          break;
        case "help:shortcuts":
          openUserManualModal("4.6 キーボードショートカット一覧");
          break;
        case "help:open-guide":
          modalHelp.returnValue = "";
          modalHelp.showModal();
          break;
        case "app:open-settings":
          settingsController?.openModal();
          break;
        case "app:check-update":
          void checkForUpdatesFlow(true);
          break;
      }
    });
  } catch (_) {
    // Ignore when running outside Tauri
  }
}

/** Asks whether to overwrite a file that another application changed. Defaults to cancel. */
function confirmSaveObstacle(obstacle: SaveObstacle, fileName: string): Promise<boolean> {
  switch (obstacle) {
    case "conflict":
      return confirmOverwrite(
        `「${fileName}」は開いた後に他のアプリで変更されています。Lectern の内容で上書き保存しますか？（外部での変更は失われます）`,
        "⚠️ ファイルが外部で変更されています"
      );
    case "missing":
      return confirmOverwrite(
        `「${fileName}」は他のアプリで削除されたか、名前の変更・移動が行われています。元の場所に作り直して保存しますか？（別の場所に保存するには、キャンセルして「名前を付けて保存」を選んでください）`,
        "⚠️ ファイルが見つかりません",
        "作り直して保存"
      );
    case "readonly":
      return confirmOverwrite(
        `「${fileName}」は読み取り専用です。上書き保存しますか？`,
        "⚠️ 読み取り専用のファイルです"
      );
  }
}

let overwritePromptQueue: Promise<unknown> = Promise.resolve();

/** 上書きの確認。続けて呼ばれたときは、前の確認が終わってから表示する */
function confirmOverwrite(
  message: string,
  title: string,
  confirmLabel = "上書き保存"
): Promise<boolean> {
  const ask = overwritePromptQueue.then(
    () =>
      new Promise<boolean>((resolve) => {
        const titleEl = modalExternalChange.querySelector<HTMLElement>(".dialog-title");
        if (titleEl) titleEl.textContent = title;
        modalExternalChangeDesc.textContent = message;
        const okEl = modalExternalChange.querySelector<HTMLElement>('button[value="overwrite"]');
        if (okEl) okEl.textContent = confirmLabel;
        modalExternalChange.returnValue = "";
        modalExternalChange.addEventListener(
          "close",
          () => {
            const ret = modalExternalChange.returnValue;
            modalExternalChange.returnValue = "";
            resolve(ret === "overwrite");
          },
          { once: true }
        );
        modalExternalChange.showModal();
      })
  );
  overwritePromptQueue = ask;
  return ask;
}

const UNSAVED_PROMPT_TEXT = {
  "close-tab": { before: "タブを閉じる", verb: "閉じる" },
  "switch-folder": { before: "フォルダを切り替える", verb: "切り替え" },
  quit: { before: "終了する", verb: "終了" },
} as const;

/** 保存先のファイルを、未保存の変更があるまま別のタブで開いているときの確認 */
function confirmReplaceDirtyTab(fileName: string): Promise<boolean> {
  return confirmOverwrite(
    `「${fileName}」は別のタブで編集中です。上書きすると、そのタブの未保存の変更は失われます。上書き保存しますか？`,
    "⚠️ 保存先のファイルを編集中です"
  );
}

/** 表示中の「保存しますか？」。別の操作で確認が必要になったら、先の確認は取りやめたものとして扱う */
let unsavedPrompt: Promise<unknown> = Promise.resolve();

/** `label` の例: `「a.md」ほか 2 件のタブ` */
async function confirmUnsavedBeforeClose(opts: {
  label: string;
  action: keyof typeof UNSAVED_PROMPT_TEXT;
}): Promise<"save" | "discard" | "cancel"> {
  if (modalUnsavedClose.open) {
    modalUnsavedClose.close("cancel");
    await unsavedPrompt;
  }
  const prompt = new Promise<"save" | "discard" | "cancel">((resolve) => {
    const text = UNSAVED_PROMPT_TEXT[opts.action];
    modalUnsavedDesc.textContent = `${opts.label}に未保存の変更があります。${text.before}前に保存しますか？`;
    const btnDiscard = modalUnsavedClose.querySelector<HTMLButtonElement>('button[value="discard"]');
    const btnSave = modalUnsavedClose.querySelector<HTMLButtonElement>('button[value="save"]');
    if (btnDiscard) btnDiscard.textContent = `保存せずに${text.verb}`;
    if (btnSave) btnSave.textContent = `保存して${text.verb}`;
    modalUnsavedClose.returnValue = "";

    const onClose = () => {
      modalUnsavedClose.removeEventListener("close", onClose);
      const ret = modalUnsavedClose.returnValue;
      modalUnsavedClose.returnValue = "";
      if (ret === "save" || ret === "discard") {
        resolve(ret);
      } else {
        resolve("cancel");
      }
    };

    modalUnsavedClose.addEventListener("close", onClose);
    modalUnsavedClose.showModal();
  });
  unsavedPrompt = prompt;
  return prompt;
}

async function setupExternalChangeReload(): Promise<void> {
  try {
    await getCurrentWindow().onFocusChanged(({ payload: focused }) => {
      if (!focused) return;
      void checkExternalChanges();
      void fileExplorer?.refreshIfIdle();
    });
  } catch (_) {
    // Ignore when running outside Tauri
  }
}

async function setupUnsavedCloseGuard(): Promise<void> {
  const hasAnyUnsaved = (): boolean =>
    !quitting && (state.isDirty || (editorTabBar?.hasDirtyTabs() ?? false));

  // Browser fallback
  window.addEventListener("beforeunload", (e) => {
    if (hasAnyUnsaved()) {
      e.preventDefault();
      e.returnValue = "";
    }
  });

  // Tauri native window close interception
  try {
    const appWindow = getCurrentWindow();
    let handlingClose = false;
    await appWindow.onCloseRequested(async (event) => {
      persistSession();
      if (!hasAnyUnsaved()) {
        await sessionStore.flush();
        return;
      }
      event.preventDefault();
      if (handlingClose) return;
      handlingClose = true;
      try {
        if (await resolveUnsavedTabs("quit")) {
          quitting = true;
          reportUnsavedState();
          await sessionStore.flush();
          await appWindow.destroy();
        }
      } finally {
        handlingClose = false;
      }
    });
  } catch (_) {
    // Ignore when running outside Tauri
  }
}

// ============================================================================
// Self-Updater (GitHub Releases: https://github.com/Nagatani/lectern)
// ============================================================================

const SKIPPED_UPDATE_STORAGE_KEY = "lectern-skipped-update-v1";

function openUpdaterModal(): void {
  if (modalUpdater.open) return;
  modalUpdater.returnValue = "";
  modalUpdater.showModal();
}

/** 自動確認で見つかった更新は、入力や操作を止めない通知で知らせる */
function notifyUpdateAvailable(version: string): void {
  if (modalUpdater.open || localStorage.getItem(SKIPPED_UPDATE_STORAGE_KEY) === version) return;
  showActionToast(
    `新しいバージョン v${version} があります`,
    "都合のよいときに更新できます。「ヘルプ」→「アップデートを確認...」からも開けます。",
    {
      sticky: true,
      actions: [
        { label: "内容を見る", onClick: openUpdaterModal },
        {
          label: "このバージョンは通知しない",
          onClick: () => localStorage.setItem(SKIPPED_UPDATE_STORAGE_KEY, version),
        },
      ],
    }
  );
}

async function checkForUpdatesFlow(manual: boolean): Promise<void> {
  // 開発版で更新すると、ビルドの出力先がリリース版で置き換わってしまう
  const supported = await invoke<boolean>("updates_supported").catch(() => false);
  if (!supported && !manual) return;
  // 手動の確認や適用が始まっていたら、自動の確認で割り込まない
  if (!manual && (pendingUpdate || modalUpdater.open)) return;

  if (manual) {
    pendingUpdate = null;
    elUpdaterTitle.textContent = supported ? "アップデートの確認" : "開発版では更新を確認しません";
    elUpdaterMessage.textContent = supported
      ? "GitHub Releases (Nagatani/lectern) の最新バージョンを確認しています..."
      : "ソースコードからビルドした開発版のため、アプリ内の更新は使えません。";
    elUpdaterNotes.hidden = true;
    elUpdaterNotes.textContent = "";
    elUpdaterProgressWrap.hidden = true;
    btnUpdaterInstall.hidden = true;
    btnUpdaterInstall.disabled = true;
    btnUpdaterClose.textContent = "閉じる";
    openUpdaterModal();
    if (!supported) return;
  }

  try {
    const update = await check();
    if (!manual && (pendingUpdate || modalUpdater.open)) return;
    if (update) {
      pendingUpdate = update;
      elUpdaterTitle.textContent = `新しいバージョン v${update.version} が利用可能です`;
      elUpdaterMessage.textContent = `現在のバージョン v${update.currentVersion} から v${update.version} へアップデートできます。`;
      const extractedNotes = extractUpdaterNotes(update.body);
      if (extractedNotes) {
        elUpdaterNotes.textContent = extractedNotes;
        elUpdaterNotes.hidden = false;
      } else {
        elUpdaterNotes.hidden = true;
      }
      elUpdaterProgressWrap.hidden = true;
      btnUpdaterInstall.hidden = false;
      btnUpdaterInstall.disabled = false;
      btnUpdaterClose.textContent = "あとで";
      setStatus(`新しいバージョン v${update.version} が見つかりました`);
      if (!manual) notifyUpdateAvailable(update.version);
    } else {
      pendingUpdate = null;
      btnUpdaterInstall.hidden = true;
      btnUpdaterInstall.disabled = true;
      if (manual) {
        elUpdaterTitle.textContent = "最新バージョンです";
        elUpdaterMessage.textContent = "現在お使いの Lectern は最新バージョンです。";
        btnUpdaterClose.textContent = "閉じる";
        setStatus("アップデート確認完了: 最新バージョンです");
      }
    }
  } catch (err) {
    if (!manual && (pendingUpdate || modalUpdater.open)) return;
    pendingUpdate = null;
    btnUpdaterInstall.hidden = true;
    btnUpdaterInstall.disabled = true;
    const errText = String(err);
    setStatus(`アップデート確認スキップ / エラー: ${errText}`);
    if (manual) {
      elUpdaterTitle.textContent = "⚠️ アップデートを確認できませんでした";
      elUpdaterMessage.textContent =
        `GitHub Releases からの確認に失敗しました。オフライン環境、または署名公開鍵 (pubkey) / latest.json が未設定の可能性があります。\n詳細: ${errText}`;
      btnUpdaterClose.textContent = "閉じる";
    }
  }
}

/** ダウンロードから再起動までの間は、Esc や外側のクリックで画面を閉じて編集を再開できないようにする */
let updaterLocked = false;

function setUpdaterLocked(locked: boolean): void {
  updaterLocked = locked;
  modalUpdater.setAttribute("closedby", locked ? "none" : "any");
  btnUpdaterClose.disabled = locked;
}

async function installPendingUpdate(): Promise<void> {
  const update = pendingUpdate;
  if (!update) return;
  btnUpdaterInstall.disabled = true;
  if (!(await saveAllDirtyTabs())) {
    btnUpdaterInstall.disabled = false;
    elUpdaterMessage.textContent =
      "保存できなかった変更があるため、アップデートを中止しました。保存してから、もう一度お試しください。";
    return;
  }
  setUpdaterLocked(true);
  elUpdaterProgressWrap.hidden = false;
  elUpdaterProgress.value = 0;
  elUpdaterProgressLabel.textContent = "アップデートをダウンロード中...";

  try {
    let totalBytes = 0;
    let downloadedBytes = 0;

    await update.download((event) => {
      if (event.event === "Started") {
        totalBytes = event.data.contentLength ?? 0;
        downloadedBytes = 0;
        elUpdaterProgressLabel.textContent =
          totalBytes > 0
            ? `ダウンロード開始 (0% / ${(totalBytes / 1048576).toFixed(1)} MB)`
            : "ダウンロード開始...";
      } else if (event.event === "Progress") {
        downloadedBytes += event.data.chunkLength;
        if (totalBytes > 0) {
          const pct = Math.min(100, Math.round((downloadedBytes / totalBytes) * 100));
          elUpdaterProgress.value = pct;
          elUpdaterProgressLabel.textContent = `ダウンロード中... ${pct}% (${(
            downloadedBytes / 1048576
          ).toFixed(1)} / ${(totalBytes / 1048576).toFixed(1)} MB)`;
        } else {
          elUpdaterProgressLabel.textContent = `ダウンロード中... ${(
            downloadedBytes / 1048576
          ).toFixed(1)} MB`;
        }
      } else if (event.event === "Finished") {
        elUpdaterProgress.value = 100;
        elUpdaterProgressLabel.textContent = "ダウンロード完了。インストールしています...";
      }
    });

    // Windows ではインストールの開始と同時にアプリが終了するため、その前に保存を確定する
    if (!(await saveAllDirtyTabs())) throw new Error("保存できなかった変更があります");
    persistSession();
    await sessionStore.flush();
    await update.install();
    elUpdaterProgressLabel.textContent = "インストール完了。アプリを再起動します...";
    await relaunch();
  } catch (err) {
    setUpdaterLocked(false);
    btnUpdaterInstall.disabled = false;
    elUpdaterMessage.textContent = `アップデートの適用に失敗しました: ${String(err)}`;
    setStatus(`アップデート適用エラー: ${String(err)}`);
  }
}

/** 既定のフォルダを開く。先頭のファイルを開くことで、その復旧用バックアップを消さないようにする */
async function openDefaultWorkspace(): Promise<void> {
  const defaultWs = await invoke<string>("get_default_workspace");
  restoringSession = true;
  try {
    await loadWorkspace(defaultWs);
  } finally {
    restoringSession = false;
  }
  scheduleBackupAndSession();
}

async function initApp(): Promise<void> {
  let autoSaveEnabled = false;
  settingsController = createSettingsController({
    onChange: (settings) => {
      // フォント・サイズ・行間・折り返しの変更で各行の高さが変わる
      lineGutter.update();
      editorPreviewSync?.setEnabled(settings.syncScroll);
      updateScrollSyncToggleUI(settings.syncScroll);
      if (settings.autoSave && !autoSaveEnabled) {
        for (const tab of editorTabBar?.getDirtyTabs() ?? []) scheduleAutoSave(tab.id);
      } else if (!settings.autoSave) {
        clearAllAutoSaveTimers();
      }
      autoSaveEnabled = settings.autoSave;
    },
    onLog: setStatus,
  });
  autoSaveEnabled = settingsController.getSettings().autoSave;
  updateScrollSyncToggleUI(settingsController.getSettings().syncScroll);
  outlineQuickJump = createOutlineQuickJump({
    getMarkdown: () => elEditor.value,
    isSlideMode: () => state.mode === "slide",
    getCurrentLine: () => getCursorLineCol(elEditor).line,
    onSelectHeading: (heading) => {
      goToLine(heading.line);
      editorPreviewSync?.syncNow({ smooth: true });
    },
    onStatus: setStatus,
  });
  editorPreviewSync = createEditorPreviewSync({
    editor: elEditor,
    previewViewport: elPreviewViewport,
    getMode: () => state.mode,
    getCurrentSlideIndex: () => state.currentSlideIndex,
    onSlideChange: (slideIndex) => {
      if (state.mode !== "slide") return;
      const clamped = Math.max(0, Math.min(slideIndex, Math.max(0, state.totalSlides - 1)));
      if (clamped !== state.currentSlideIndex) {
        state.currentSlideIndex = clamped;
        updateSlideVisibility();
      }
    },
    getAnchors: headingAnchors,
    onEditorScrolled: () => {
      elLineNumbers.scrollTop = elEditor.scrollTop;
      elEditorHighlight.scrollTop = elEditor.scrollTop;
    },
    initialEnabled: settingsController.getSettings().syncScroll,
  });
  bindEvents();
  editorTabBar = setupEditorTabBar();
  fileExplorer = setupFileExplorer();
  btnUpdaterInstall.addEventListener("click", () => void installPendingUpdate());
  modalUpdater.addEventListener("cancel", (e) => {
    if (updaterLocked) e.preventDefault();
  });
  findReplaceController = setupFindReplaceBar(
    elEditor,
    replaceEditorRangeWithUndo,
    setStatus,
    editorMarks
  );
  setupPaneLayoutAndResizers();
  setupExportMenu();
  setupOpenMenu();
  setupWorkspaceSearch();
  setupHandoutDialog();
  document.getElementById("btn-start-slideshow")?.addEventListener("click", () => void startSlideshowFlow());
  elRenderErrorsIndicator?.addEventListener("click", goToNextRenderError);
  elMissingImagesIndicator?.addEventListener("click", () => showMissingImagesToast("見つからない画像"));
  void setupNativeMenuListener();
  void setupUnsavedCloseGuard();
  void setupExternalChangeReload();
  void setupNativeDragDrop();
  // 起動後しばらくしてからバックグラウンドで静かにアップデート確認（オフライン時は無視）
  window.setTimeout(() => {
    void checkForUpdatesFlow(false);
  }, 4000);
  try {
    await syncRecentWorkspacesToNativeMenu();
    try {
      await sessionStore.loadBackups();
    } catch (err) {
      reportError("前回の未保存の変更を確認できませんでした", err);
    }

    // 前回最後に開いていたディレクトリがあれば優先して開く
    const lastDir = recentWorkspaces[0];
    if (lastDir) {
      const session = sessionStore.loadSession();
      const restored = await loadWorkspace(lastDir, { silentError: true, autoOpen: false });
      if (restored) {
        await restoreSession(session);
        return;
      }
      // 見つからない場合は履歴から取り除き、サンプルディレクトリへフォールバック
      removeRecentWorkspace(lastDir);
      await openDefaultWorkspace();
      setStatus(`前回開いていたフォルダ (${lastDir}) が見つからなかったため、サンプルフォルダを開きました`);
      showActionToast(
        "前回のフォルダが見つかりません",
        "移動または削除された可能性があるため、サンプルフォルダを開きました。",
        { path: lastDir, sticky: true, actions: [{ label: "フォルダを開く...", onClick: () => void openFolderFlow() }] }
      );
      await offerUnsavedRecovery();
      return;
    }

    await openDefaultWorkspace();
    await offerUnsavedRecovery();
  } catch (err) {
    console.warn("Running outside Tauri or init error:", err);
    setStatus("Tauriバックエンドに接続待機中...");
  } finally {
    void setupOpenRequests();
  }
}

void initApp();
