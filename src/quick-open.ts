/** ファイル名を入力して素早く開く画面（Cmd/Ctrl+Shift+P）。見出しアウトラインと同じ見た目と操作にそろえる */

export interface QuickOpenFile {
  path: string;
  /** 作業フォルダからの相対パス（区切りは `/`） */
  relPath: string;
}

/** macOS のファイル名は濁点が分かれていることがあるため、表記をそろえて比べる */
const fold = (text: string): string => text.normalize("NFKC").toLowerCase();

/**
 * 入力に合うファイルを、合い方のよい順に並べる。空白で区切った語をすべて含むものが対象。
 * 入力がなければ、最近開いた順（`recent` は新しいものが先頭）に続けて残りを並べる
 */
export function rankFiles(files: readonly QuickOpenFile[], query: string, recent: readonly string[]): QuickOpenFile[] {
  const terms = fold(query).split(/\s+/).filter(Boolean);
  const recency = new Map(recent.map((path, i) => [path, i]));
  const scored: Array<{ file: QuickOpenFile; score: number; recent: number }> = [];
  for (const file of files) {
    const path = fold(file.relPath);
    const name = path.slice(path.lastIndexOf("/") + 1);
    if (!terms.every((t) => path.includes(t))) continue;
    const score = terms.reduce((sum, t) => sum + (name.startsWith(t) ? 0 : name.includes(t) ? 1 : 3), 0);
    scored.push({ file, score, recent: recency.get(file.path) ?? Number.MAX_SAFE_INTEGER });
  }
  const depth = (f: QuickOpenFile): number => f.relPath.split("/").length;
  const collator = new Intl.Collator("ja", { numeric: true });
  return scored
    .sort((a, b) => a.score - b.score || a.recent - b.recent || depth(a.file) - depth(b.file) || collator.compare(a.file.relPath, b.file.relPath))
    .map((s) => s.file);
}

export interface QuickOpenDeps {
  listFiles: () => Promise<QuickOpenFile[]>;
  /** 最近開いたファイルのパス（新しいものが先頭） */
  getRecent: () => string[];
  onOpen: (file: QuickOpenFile) => void;
  onError: (err: unknown) => void;
}

const MAX_SHOWN = 100;

export function createQuickOpen(deps: QuickOpenDeps): { open: () => void } {
  const dialog = document.createElement("dialog");
  dialog.id = "modal-quick-open";
  dialog.className = "modal-dialog modal-outline";
  dialog.setAttribute("closedby", "any");
  dialog.setAttribute("aria-label", "ファイルを素早く開く");
  dialog.innerHTML = `
    <div class="outline-shell">
      <div class="outline-header">
        <input type="search" class="outline-filter-input" placeholder="ファイル名で開く (↑↓ で選択 / Enter で開く)"
          aria-label="ファイル名" role="combobox" aria-expanded="true" aria-autocomplete="list"
          aria-controls="quick-open-listbox" autocomplete="off" spellcheck="false" />
        <span class="outline-count" aria-live="polite"></span>
        <button type="button" class="outline-close-btn" title="閉じる (Esc)" aria-label="閉じる">✕</button>
      </div>
      <ul id="quick-open-listbox" class="outline-list" role="listbox" aria-label="ファイル"></ul>
      <div class="outline-empty" hidden></div>
    </div>`;
  document.body.append(dialog);
  const input = dialog.querySelector<HTMLInputElement>("input")!;
  const count = dialog.querySelector<HTMLElement>(".outline-count")!;
  const list = dialog.querySelector<HTMLElement>(".outline-list")!;
  const empty = dialog.querySelector<HTMLElement>(".outline-empty")!;

  let files: QuickOpenFile[] = [];
  let shown: QuickOpenFile[] = [];
  let selected = 0;
  let request = 0;

  const select = (index: number): void => {
    selected = index;
    [...list.children].forEach((li, i) => {
      li.classList.toggle("is-selected", i === index);
      li.setAttribute("aria-selected", String(i === index));
      if (i === index) li.scrollIntoView({ block: "nearest" });
    });
    if (shown.length > 0) input.setAttribute("aria-activedescendant", `quick-open-option-${index}`);
    else input.removeAttribute("aria-activedescendant");
  };

  const commit = (index: number): void => {
    const file = shown[index];
    if (!file) return;
    dialog.close();
    deps.onOpen(file);
  };

  const render = (): void => {
    const matches = rankFiles(files, input.value, deps.getRecent());
    shown = matches.slice(0, MAX_SHOWN);
    count.textContent = `${matches.length} 件`;
    list.replaceChildren(
      ...shown.map((file, i) => {
        const li = document.createElement("li");
        li.id = `quick-open-option-${i}`;
        li.className = "outline-item";
        li.setAttribute("role", "option");
        const cut = file.relPath.lastIndexOf("/") + 1;
        const name = document.createElement("span");
        name.className = "outline-item-text";
        name.textContent = file.relPath.slice(cut);
        const dir = document.createElement("span");
        dir.className = "outline-item-line";
        dir.textContent = file.relPath.slice(0, Math.max(0, cut - 1));
        li.append(name, dir);
        li.addEventListener("click", () => commit(i));
        return li;
      })
    );
    empty.hidden = shown.length > 0;
    empty.textContent = files.length === 0 ? "このフォルダに Markdown ファイルはありません" : "一致するファイルがありません";
    // 入力がないときの先頭は今のファイルなので、ひとつ前に開いていたファイルを選んでおく
    select(!input.value.trim() && shown.length > 1 && shown[0].path === deps.getRecent()[0] ? 1 : 0);
  };

  input.addEventListener("input", render);
  input.addEventListener("keydown", (e) => {
    if (e.isComposing || e.keyCode === 229) return;
    if ((e.key === "ArrowDown" || e.key === "ArrowUp") && shown.length > 0) {
      e.preventDefault();
      select((selected + (e.key === "ArrowDown" ? 1 : shown.length - 1)) % shown.length);
    } else if (e.key === "Enter") {
      e.preventDefault();
      commit(selected);
    }
  });
  dialog.querySelector(".outline-close-btn")!.addEventListener("click", () => dialog.close());

  return {
    open() {
      if (dialog.open) return;
      const current = ++request;
      files = [];
      shown = [];
      input.value = "";
      list.replaceChildren();
      count.textContent = "";
      empty.hidden = false;
      empty.textContent = "ファイルを探しています...";
      dialog.showModal();
      input.focus();
      deps.listFiles().then(
        (found) => {
          if (current !== request) return;
          files = found;
          render();
        },
        (err) => {
          if (current !== request) return;
          dialog.close();
          deps.onError(err);
        }
      );
    },
  };
}
