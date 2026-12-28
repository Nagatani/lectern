/**
 * フォルダ内の Markdown ファイルを横断検索するサイドバーパネル（検索のみ。書き換えはしない）
 *
 * 検索自体は Rust 側（search_workspace コマンド）で行い、ここでは入力・結果表示・ジャンプを扱う。
 * 結果の位置は UTF-16 単位なので、テキストエリアの選択範囲にそのまま使える。
 */

export interface WorkspaceSearchHit {
  line: number;
  column: number;
  length: number;
  preview: string;
  preview_start: number;
  preview_length: number;
}

export interface WorkspaceSearchFile {
  path: string;
  rel_path: string;
  hits: WorkspaceSearchHit[];
}

export interface WorkspaceSearchResponse {
  files: WorkspaceSearchFile[];
  total_hits: number;
  truncated: boolean;
  /** 調べられなかったファイル（UTF-8 以外、4MB 超、読み取れない）の相対パス */
  skipped: string[];
}

export interface WorkspaceSearchQuery {
  query: string;
  caseSensitive: boolean;
  useRegex: boolean;
}

/** 1 始まりの行番号と行内の位置（UTF-16 単位）から、テキスト全体での位置を求める（範囲外は丸める） */
export function offsetForLineColumn(text: string, line: number, column: number): number {
  let offset = 0;
  let current = 1;
  while (current < line) {
    const nl = text.indexOf("\n", offset);
    if (nl === -1) break;
    offset = nl + 1;
    current++;
  }
  const lineEnd = text.indexOf("\n", offset);
  const lineLength = (lineEnd === -1 ? text.length : lineEnd) - offset;
  return offset + Math.min(Math.max(0, column), lineLength);
}

export interface WorkspaceSearchOptions {
  root: HTMLElement;
  input: HTMLInputElement;
  caseButton: HTMLButtonElement;
  regexButton: HTMLButtonElement;
  summary: HTMLElement;
  results: HTMLElement;
  /** 検索を実行する（ワークスペースが無いときは null を返す） */
  search: (q: WorkspaceSearchQuery) => Promise<WorkspaceSearchResponse | null>;
  /** 結果をクリックしたとき：ファイルを開いて該当箇所を選択する */
  openHit: (file: WorkspaceSearchFile, hit: WorkspaceSearchHit, q: WorkspaceSearchQuery) => void | Promise<void>;
  /** パネルが開閉したとき */
  onVisibilityChange?: (visible: boolean) => void;
  debounceMs?: number;
}

export interface WorkspaceSearchController {
  open: (initialQuery?: string) => void;
  close: () => void;
  isOpen: () => boolean;
  /** ファイルの保存などで結果が古くなったときに再検索する（開いているときだけ） */
  refresh: () => void;
}

export function createWorkspaceSearch(opts: WorkspaceSearchOptions): WorkspaceSearchController {
  const debounceMs = opts.debounceMs ?? 250;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let generation = 0;
  let collapsed = new Set<string>();

  const currentQuery = (): WorkspaceSearchQuery => ({
    query: opts.input.value,
    caseSensitive: opts.caseButton.getAttribute("aria-pressed") === "true",
    useRegex: opts.regexButton.getAttribute("aria-pressed") === "true",
  });

  function renderHitPreview(hit: WorkspaceSearchHit): HTMLElement {
    const span = document.createElement("span");
    span.className = "ws-hit-preview";
    const p = hit.preview;
    const start = hit.preview_start;
    const end = start + hit.preview_length;
    span.append(document.createTextNode(p.slice(0, start)));
    const mark = document.createElement("mark");
    mark.textContent = p.slice(start, end);
    span.append(mark, document.createTextNode(p.slice(end)));
    return span;
  }

  function render(res: WorkspaceSearchResponse, q: WorkspaceSearchQuery): void {
    opts.results.replaceChildren();
    opts.summary.textContent =
      res.total_hits === 0
        ? "一致するものはありません"
        : `${res.files.length} ファイル・${res.total_hits} 件` +
          (res.truncated ? "（多すぎるため途中まで表示）" : "");
    if (res.skipped.length > 0) {
      const skipped = document.createElement("div");
      skipped.textContent = `調べられなかったファイル: ${res.skipped.length} 件（UTF-8 以外、4MB 超など）`;
      skipped.title = res.skipped.join("\n");
      opts.summary.append(skipped);
    }

    for (const file of res.files) {
      const group = document.createElement("li");
      group.className = "ws-file";
      group.setAttribute("role", "treeitem");
      const isCollapsed = collapsed.has(file.path);
      group.setAttribute("aria-expanded", String(!isCollapsed));

      const header = document.createElement("button");
      header.type = "button";
      header.className = "ws-file-header";
      header.title = file.rel_path;
      const name = document.createElement("span");
      name.className = "ws-file-name";
      name.textContent = file.rel_path;
      const count = document.createElement("span");
      count.className = "ws-file-count";
      count.textContent = String(file.hits.length);
      header.append(name, count);
      header.addEventListener("click", () => {
        if (collapsed.has(file.path)) collapsed.delete(file.path);
        else collapsed.add(file.path);
        const nowCollapsed = collapsed.has(file.path);
        group.setAttribute("aria-expanded", String(!nowCollapsed));
        list.hidden = nowCollapsed;
      });

      const list = document.createElement("ul");
      list.className = "ws-hits";
      list.setAttribute("role", "group");
      list.hidden = isCollapsed;
      for (const hit of file.hits) {
        const item = document.createElement("li");
        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = "ws-hit";
        btn.title = `${file.rel_path}:${hit.line}`;
        const lineNo = document.createElement("span");
        lineNo.className = "ws-hit-line";
        lineNo.textContent = String(hit.line);
        btn.append(lineNo, renderHitPreview(hit));
        btn.addEventListener("click", () => {
          opts.results.querySelectorAll(".ws-hit.is-current").forEach((el) => el.classList.remove("is-current"));
          btn.classList.add("is-current");
          void opts.openHit(file, hit, q);
        });
        item.append(btn);
        list.append(item);
      }

      group.append(header, list);
      opts.results.append(group);
    }
  }

  async function runSearch(): Promise<void> {
    const q = currentQuery();
    const gen = ++generation;
    if (q.query === "") {
      opts.results.replaceChildren();
      opts.summary.textContent = "";
      opts.input.removeAttribute("aria-invalid");
      return;
    }
    opts.summary.textContent = "検索中...";
    try {
      const res = await opts.search(q);
      if (gen !== generation) return; // 入力が変わった
      opts.input.removeAttribute("aria-invalid");
      if (!res) {
        opts.results.replaceChildren();
        opts.summary.textContent = "フォルダを開くと検索できます";
        return;
      }
      render(res, q);
    } catch (err) {
      if (gen !== generation) return;
      opts.results.replaceChildren();
      opts.input.setAttribute("aria-invalid", "true");
      opts.summary.textContent = String(err);
    }
  }

  function schedule(delay = debounceMs): void {
    if (timer) clearTimeout(timer);
    timer = setTimeout(() => {
      timer = null;
      void runSearch();
    }, delay);
  }

  opts.input.addEventListener("input", () => {
    collapsed = new Set();
    schedule();
  });
  opts.input.addEventListener("keydown", (e) => {
    if (e.isComposing || e.keyCode === 229) return; // 日本語入力の変換中
    if (e.key === "Enter") {
      e.preventDefault();
      schedule(0);
    } else if (e.key === "Escape") {
      e.preventDefault();
      controller.close();
    }
  });
  for (const btn of [opts.caseButton, opts.regexButton]) {
    btn.addEventListener("click", () => {
      btn.setAttribute("aria-pressed", String(btn.getAttribute("aria-pressed") !== "true"));
      schedule(0);
    });
  }

  const controller: WorkspaceSearchController = {
    open(initialQuery?: string) {
      const wasOpen = !opts.root.hidden;
      opts.root.hidden = false;
      if (!wasOpen) opts.onVisibilityChange?.(true);
      if (initialQuery && initialQuery.trim() !== "" && !initialQuery.includes("\n")) {
        opts.input.value = initialQuery;
      }
      opts.input.focus();
      opts.input.select();
      schedule(0);
    },
    close() {
      if (opts.root.hidden) return;
      opts.root.hidden = true;
      opts.onVisibilityChange?.(false);
    },
    isOpen: () => !opts.root.hidden,
    refresh() {
      if (!opts.root.hidden && opts.input.value !== "") schedule();
    },
  };
  return controller;
}
