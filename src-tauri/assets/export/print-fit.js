/**
 * 用紙やスライドからはみ出す内容を、印刷の前に収まる大きさへ調整する。
 * PDF 出力（pdf-prepare.html に埋め込む）と、アプリの「印刷ダイアログで代用」で共用する。
 * `root` は印刷時と同じ幅で配置しておくこと
 */
export function fitForPrint(root, isSlide) {
  const all = (selector) => Array.from(root.querySelectorAll(selector));
  // 折り返せない数式は全体を縮める（font-size では、ブラウザの最小文字サイズより小さくならない）
  function fitMath() {
    all(".math-display .katex-display").forEach((display) => {
      const html = display.querySelector(".katex-html");
      const tag = display.querySelector(".katex-html > .katex-tag");
      const bases = Array.from(html?.children ?? []).filter((el) => el !== tag);
      if (bases.length === 0) return;
      const available = display.getBoundingClientRect().width;
      const boxes = bases.map((base) => base.getBoundingClientRect());
      const left = Math.min(...boxes.map((b) => b.left));
      const right = Math.max(...boxes.map((b) => b.right));
      // 式の番号は右端に重ねて置かれるので、重ならないかを両側に番号の幅を空けて調べる
      const tagWidth = tag ? tag.getBoundingClientRect().width + 12 : 0;
      if (right - left + tagWidth * 2 <= available) return;
      const scale = Math.min(1, (available * 0.99) / (right - left + tagWidth));
      if (tag) {
        // 右端への絶対配置のままだと、縮める前の位置がページの幅に数えられる
        tag.style.setProperty("position", "static", "important");
        tag.style.setProperty("margin-left", "12px", "important");
      }
      const height = display.getBoundingClientRect().height;
      const style = (name, value) => display.style.setProperty(name, value, "important");
      style("width", available / scale + "px");
      style("transform", "scale(" + scale + ")");
      style("transform-origin", "left top");
      style("margin-bottom", height * (scale - 1) + "px");
      const holder = display.closest(".math-display");
      holder.style.setProperty("max-width", available + "px", "important");
      // 縮める前の幅がはみ出しとして数えられ、ページ全体が縮小されるのを防ぐ
      holder.style.setProperty("overflow", "hidden", "important");
      display.querySelector(".katex-mathml")?.style.setProperty("display", "none");
    });
  }

  // 列の多い表は縮め、それでも広ければ単語の途中でも折り返す
  function fitTables() {
    all("table").forEach((table) => {
      const available = table.parentElement.clientWidth;
      const shrink = (smallest) => {
        const width = table.offsetWidth;
        if (width > available + 1) table.style.zoom = Math.max(smallest, available / width);
      };
      shrink(0.45);
      if (table.getBoundingClientRect().width <= available + 2) return;
      table.style.zoom = "";
      table.querySelectorAll("th, td").forEach((c) => (c.style.overflowWrap = "anywhere"));
      shrink(0.3);
    });
  }

  function fitSlides() {
    all(".lecture-slide").forEach((slide) => {
      const overflows = () =>
        slide.scrollHeight > slide.clientHeight + 1 || slide.scrollWidth > slide.clientWidth + 1;
      for (let zoom = 0.95; zoom >= 0.3 && overflows(); zoom -= 0.05) {
        slide.style.setProperty("zoom", zoom.toFixed(2), "important");
        slide.style.setProperty("width", 1120 / zoom + "px", "important");
        slide.style.setProperty("height", 630 / zoom + "px", "important");
        // 左右分割の余白はスライドの幅に対する割合なので、広げた幅に合わせる
        slide.style.setProperty("--slide-width", 1120 / zoom + "px");
      }
    });
  }

  // 1 ページに収まらない囲みは途中で分け（次のページへ送ると、見出しだけのページができる）、
  // 分けられない画像と図は、前の見出しや説明と同じページに収まる高さにする（A4 の本文領域は 265mm）
  function splitLongBlocks() {
    const limit = 520;
    all(".code-block-wrapper, .callout, table").forEach((el) => {
      if (el.offsetHeight > limit) el.style.breakInside = "auto";
    });
    all(".mermaid-container svg, img").forEach((el) => {
      el.style.setProperty("max-height", "210mm", "important");
      if (el.tagName === "IMG") el.style.setProperty("object-fit", "contain");
    });
  }

  fitMath();
  fitTables();
  if (isSlide) fitSlides();
  else splitLongBlocks();
}

/** 背景のある資料を、用紙の余白まで塗って印刷するための CSS（白い背景なら空文字） */
export function pageBackgroundCss(root, selector) {
  const { backgroundColor, backgroundImage, background } = getComputedStyle(root);
  const isPlain = /^rgba\(.*, 0\)$/.test(backgroundColor) || backgroundColor === "rgb(255, 255, 255)";
  if (isPlain && backgroundImage === "none") return "";
  return (
    "@page { margin: 0; } html { background: " + background + " !important; }" +
    // 模様や階調が途中で途切れないよう、用紙 1 枚ごとに描く（固定配置の要素は全ページに出る）
    "body::before { content: ''; position: fixed; inset: 0; z-index: -1; background: " + background + "; }" +
    "body { background: transparent !important; }" +
    selector + " { width: auto; max-width: none !important; padding: 16mm 18mm !important; border: none !important;" +
    " background: transparent !important; border-radius: 0 !important;" +
    " -webkit-box-decoration-break: clone; box-decoration-break: clone; }"
  );
}
