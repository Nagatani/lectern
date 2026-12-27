/**
 * フォルダ内の Markdown ファイルをまとめて HTML / PDF / スライドショー HTML に出力するダイアログ。
 * 1 ファイル分の出力は呼び出し側（exportOne）が行い、ここでは対象の一覧・オプション・進捗・結果を扱う。
 */

import type { ExportKind } from "./export-history.ts";

export interface BatchSourceFile {
  path: string;
  relPath: string;
}

/** 一括出力で選べる形式（配布資料 PDF はファイルごとの設定が要るため対象外） */
export type BatchKind = Exclude<ExportKind, "handout">;

export interface BatchOptions {
  kind: BatchKind;
  /** 出力先フォルダ（null なら各ファイルと同じフォルダ） */
  outRoot: string | null;
  sourceRoot: string;
}

/**
 * 出力ファイル名が重なるファイル（同じフォルダの `a.md` と `a.markdown` など）。
 * 大文字小文字を区別しないファイルシステムでも重ならないよう、区別せずに比べる
 */
export function collidingFiles(files: BatchSourceFile[]): Set<string> {
  const byOutput = new Map<string, BatchSourceFile[]>();
  for (const file of files) {
    const key = file.relPath.replace(/\.[^./]+$/, "").normalize("NFC").toLowerCase();
    byOutput.set(key, [...(byOutput.get(key) ?? []), file]);
  }
  return new Set([...byOutput.values()].filter((g) => g.length > 1).flatMap((g) => g.map((f) => f.path)));
}

export interface BatchFileResult {
  outputPath: string;
  /** 出力はできたが注意が必要なこと（見つからない画像など） */
  warnings: string[];
}

export interface BatchExportDeps {
  listFiles: (dir: string, recursive: boolean) => Promise<BatchSourceFile[]>;
  pickOutputFolder: (current: string | null) => Promise<string | null>;
  exportOne: (file: BatchSourceFile, opts: BatchOptions, keepExtension: boolean) => Promise<BatchFileResult>;
  /** 未保存のタブがあるか（保存済みの内容で出力する旨を表示する） */
  hasUnsavedTabs: () => boolean;
  openFolder: (dir: string) => void;
  onFinished?: (summary: { ok: number; failed: number; kind: BatchKind }) => void;
}

export interface BatchExportController {
  open: (dir: string, displayName: string) => void;
}

/** 進捗表示の文言 */
export function formatBatchProgress(done: number, total: number, current: string | null): string {
  return current ? `${done} / ${total} 件完了 — 出力中: ${current}` : `${done} / ${total} 件完了`;
}

/** 完了時の要約 */
export function formatBatchSummary(ok: number, failed: number, cancelled: number): string {
  const parts = [`${ok} 件を出力しました`];
  if (failed > 0) parts.push(`${failed} 件失敗`);
  if (cancelled > 0) parts.push(`${cancelled} 件は中止のため未出力`);
  return parts.join(" / ");
}

export function setupBatchExport(dialog: HTMLDialogElement, deps: BatchExportDeps): BatchExportController {
  const q = <T extends HTMLElement>(sel: string) => dialog.querySelector<T>(sel)!;
  const elFolder = q<HTMLElement>("#batch-folder");
  const elOptions = q<HTMLElement>("#batch-options");
  const elRecursive = q<HTMLInputElement>("#batch-recursive");
  const elCount = q<HTMLElement>("#batch-count");
  const elUnsaved = q<HTMLElement>("#batch-unsaved");
  const elOutSame = q<HTMLInputElement>("#batch-out-same");
  const elOutOther = q<HTMLInputElement>("#batch-out-other");
  const elOutPick = q<HTMLButtonElement>("#batch-out-pick");
  const elOutPath = q<HTMLElement>("#batch-out-path");
  const elProgressWrap = q<HTMLElement>("#batch-progress");
  const elProgressBar = q<HTMLProgressElement>("#batch-progress-bar");
  const elProgressText = q<HTMLElement>("#batch-progress-text");
  const elResults = q<HTMLUListElement>("#batch-results");
  const btnCancel = q<HTMLButtonElement>("#batch-cancel");
  const btnStart = q<HTMLButtonElement>("#batch-start");
  const btnOpenOut = q<HTMLButtonElement>("#batch-open-output");

  let sourceDir = "";
  let files: BatchSourceFile[] = [];
  let outRoot: string | null = null;
  let running = false;
  let cancelRequested = false;
  let listGeneration = 0;

  const selectedKind = (): BatchKind =>
    (dialog.querySelector<HTMLInputElement>('input[name="batch-kind"]:checked')?.value as BatchKind) ?? "html";

  function updateStartEnabled(): void {
    const needsFolder = elOutOther.checked && !outRoot;
    btnStart.disabled = running || files.length === 0 || needsFolder;
  }

  async function refreshFileList(): Promise<void> {
    const gen = ++listGeneration;
    elCount.textContent = "対象を確認しています...";
    try {
      const list = await deps.listFiles(sourceDir, elRecursive.checked);
      if (gen !== listGeneration) return;
      files = list;
      elCount.textContent =
        files.length === 0 ? "このフォルダには Markdown ファイルがありません" : `対象: ${files.length} ファイル`;
    } catch (err) {
      if (gen !== listGeneration) return;
      files = [];
      elCount.textContent = String(err);
    }
    updateStartEnabled();
  }

  function setRunningUi(isRunning: boolean): void {
    running = isRunning;
    elOptions.querySelectorAll<HTMLInputElement | HTMLButtonElement>("input, button").forEach((el) => {
      el.disabled = isRunning;
    });
    btnCancel.textContent = isRunning ? "中止" : "閉じる";
    btnCancel.disabled = false;
    if (!isRunning) elOutPick.disabled = !elOutOther.checked;
    updateStartEnabled();
  }

  function addResult(text: string, variant: "error" | "warning"): void {
    const li = document.createElement("li");
    li.className = `batch-result is-${variant}`;
    li.textContent = text;
    elResults.append(li);
  }

  async function run(): Promise<void> {
    const kind = selectedKind();
    const opts: BatchOptions = { kind, outRoot: elOutOther.checked ? outRoot : null, sourceRoot: sourceDir };
    const targets = [...files];
    const colliding = collidingFiles(targets);
    cancelRequested = false;
    elResults.replaceChildren();
    btnOpenOut.hidden = true;
    elProgressWrap.hidden = false;
    elProgressBar.max = targets.length;
    elProgressBar.value = 0;
    setRunningUi(true);

    let ok = 0;
    let failed = 0;
    for (let i = 0; i < targets.length; i++) {
      if (cancelRequested) break;
      const file = targets[i];
      elProgressText.textContent = formatBatchProgress(i, targets.length, file.relPath);
      try {
        const keepExtension = colliding.has(file.path);
        const res = await deps.exportOne(file, opts, keepExtension);
        ok++;
        if (keepExtension) {
          const name = res.outputPath.replace(/\\/g, "/").split("/").pop() ?? res.outputPath;
          addResult(`${file.relPath}: 同じ名前のファイルがあるため ${name} として出力しました`, "warning");
        }
        for (const w of res.warnings) addResult(`${file.relPath}: ${w}`, "warning");
      } catch (err) {
        failed++;
        addResult(`${file.relPath}: ${String(err)}`, "error");
      }
      elProgressBar.value = i + 1;
    }

    const cancelled = targets.length - ok - failed;
    elProgressText.textContent = formatBatchSummary(ok, failed, cancelled);
    setRunningUi(false);
    btnOpenOut.hidden = ok === 0;
    btnStart.textContent = "もう一度出力";
    deps.onFinished?.({ ok, failed, kind });
  }

  elRecursive.addEventListener("change", () => void refreshFileList());
  for (const radio of [elOutSame, elOutOther]) {
    radio.addEventListener("change", () => {
      elOutPick.disabled = !elOutOther.checked;
      if (elOutOther.checked && !outRoot) void pickFolder();
      updateStartEnabled();
    });
  }

  async function pickFolder(): Promise<void> {
    const picked = await deps.pickOutputFolder(outRoot ?? sourceDir);
    if (picked) {
      outRoot = picked;
      elOutPath.textContent = picked;
      elOutPath.title = picked;
      elOutOther.checked = true;
      elOutPick.disabled = false;
    } else if (!outRoot) {
      elOutSame.checked = true;
      elOutPick.disabled = true;
    }
    updateStartEnabled();
  }
  elOutPick.addEventListener("click", () => void pickFolder());

  btnStart.addEventListener("click", () => {
    if (!running) void run();
  });
  btnCancel.addEventListener("click", () => {
    if (running) {
      cancelRequested = true;
      btnCancel.disabled = true;
      elProgressText.textContent += "（現在のファイルの後で中止します）";
    } else {
      dialog.close();
    }
  });
  btnOpenOut.addEventListener("click", () => deps.openFolder(outRoot && elOutOther.checked ? outRoot : sourceDir));
  dialog.addEventListener("cancel", (e) => {
    // 実行中は Esc で閉じない（中止ボタンを使う）
    if (running) e.preventDefault();
  });

  return {
    open(dir: string, displayName: string) {
      if (running) {
        if (!dialog.open) dialog.showModal();
        return;
      }
      sourceDir = dir;
      elFolder.textContent = displayName;
      elFolder.title = dir;
      elUnsaved.hidden = !deps.hasUnsavedTabs();
      elResults.replaceChildren();
      elProgressWrap.hidden = true;
      btnOpenOut.hidden = true;
      btnStart.textContent = "出力";
      btnCancel.disabled = false;
      elOutPick.disabled = !elOutOther.checked;
      files = [];
      updateStartEnabled();
      dialog.showModal();
      void refreshFileList();
    },
  };
}
