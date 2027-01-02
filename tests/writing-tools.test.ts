import { describe, it } from "node:test";
import assert from "node:assert/strict";
import {
  applySnippet,
  insertBlockAfter,
  isInCode,
  linkFromPaste,
  makeLink,
  SNIPPETS,
  tableFromPaste,
  type TextEdit,
  toggleInline,
} from "../src/writing-tools.ts";

const run = (value: string, edit: TextEdit | null) => {
  assert.ok(edit);
  const next = value.slice(0, edit.start) + edit.text + value.slice(edit.end);
  return { value: next, selected: next.slice(edit.selStart, edit.selEnd) };
};
/** `|` で囲んだ範囲を選択範囲とする（1 つだけならカーソル） */
const at = (marked: string): [string, number, number] => {
  const start = marked.indexOf("|");
  const close = marked.indexOf("|", start + 1);
  const before = marked.slice(0, start);
  if (close < 0) return [before + marked.slice(start + 1), start, start];
  return [before + marked.slice(start + 1, close) + marked.slice(close + 1), start, close - 1];
};
const snippet = (marked: string, key: string) => {
  const [value, s, e] = at(marked);
  return run(value, applySnippet(value, s, e, SNIPPETS[key]));
};

describe("writing-tools: snippets", () => {
  it("selects the part to rewrite", () => {
    assert.deepEqual(snippet("本文|", "callout-note"), {
      value: "本文\n\n> [!NOTE]\n> ここに内容を書きます\n",
      selected: "ここに内容を書きます",
    });
    assert.equal(snippet("|", "code-block").selected, "python");
    assert.equal(snippet("a|b", "math-inline").value, "a$x^2$b");
  });

  it("keeps the selected text inside the snippet", () => {
    assert.equal(snippet("前\n\n|段落1\n段落2|\n\n後", "callout-tip").value, "前\n\n> [!TIP]\n> 段落1\n> 段落2\n\n後");
    assert.equal(snippet("x |y+1| z", "math-inline").value, "x $y+1$ z");
    assert.equal(snippet("|let a;|", "code-block").value, "```\nlet a;\n```\n");
    assert.equal(snippet("|```\na\n```|", "code-block").value, "````\n```\na\n```\n````\n");
    assert.equal(snippet("|話す内容|", "speaker-note").value, "<!-- note: 話す内容 -->\n");
  });

  it("inserts after the selection when the snippet cannot hold it", () => {
    assert.equal(snippet("|本文|です", "slide-break").value, "本文です\n\n---\n\n# スライドのタイトル\n");
    assert.equal(snippet("|<!-- a -->|", "speaker-note").value.startsWith("<!-- a -->\n\n<!-- note: "), true);
  });

  it("never goes into the frontmatter", () => {
    const fm = "---\ntitle: a\n---\n";
    assert.equal(snippet(`|${fm}本文`, "page-break").value, `${fm}\n<!-- pagebreak -->\n\n本文`);
  });

  it("puts images after the selected text", () => {
    const [value, s, e] = at("|選択|した行\n次");
    assert.equal(run(value, insertBlockAfter(value, s, e, "![a](a.png)")).value, "選択した行\n\n![a](a.png)\n\n次");
  });
});

describe("writing-tools: inline formats", () => {
  const toggle = (marked: string, format: Parameters<typeof toggleInline>[3]) => {
    const [value, s, e] = at(marked);
    return run(value, toggleInline(value, s, e, format));
  };

  it("adds and removes the marks", () => {
    assert.deepEqual(toggle("a |重要| b", "bold"), { value: "a **重要** b", selected: "重要" });
    assert.deepEqual(toggle("a **|重要|** b", "bold"), { value: "a 重要 b", selected: "重要" });
    assert.equal(toggle("a |**重要**| b", "bold").value, "a 重要 b");
    assert.equal(toggle("|重要 |です", "bold").value, "**重要** です");
    assert.equal(toggle("|x|", "code").value, "`x`");
  });

  it("tells bold from italic", () => {
    assert.equal(toggle("**|a|**", "italic").value, "***a***");
    assert.equal(toggle("***|a|***", "italic").value, "**a**");
    assert.equal(toggle("***|a|***", "bold").value, "*a*");
    assert.equal(toggle("*|a|*", "bold").value, "***a***");
  });

  it("starts and cancels at an empty cursor", () => {
    assert.equal(toggle("a|", "bold").value, "a****");
    assert.equal(toggle("a**|**", "bold").value, "a");
  });

  it("makes links from text and from URLs", () => {
    let [value, s, e] = at("詳細は|こちら|へ");
    assert.deepEqual(run(value, makeLink(value, s, e)), { value: "詳細は[こちら](https://)へ", selected: "https://" });
    [value, s, e] = at("|https://a.jp/x|");
    assert.deepEqual(run(value, makeLink(value, s, e)), { value: "[リンクの文字](https://a.jp/x)", selected: "リンクの文字" });
  });
});

describe("writing-tools: paste", () => {
  const paste = (marked: string, url: string) => {
    const [value, s, e] = at(marked);
    const edit = linkFromPaste(value, s, e, url);
    return edit && run(value, edit).value;
  };

  it("links the selected text to a pasted URL", () => {
    assert.equal(paste("|資料|を見る", "https://a.jp/b_(c)\n"), "[資料](https://a.jp/b_%28c%29)を見る");
    assert.equal(paste("資料|", "https://a.jp"), null);
    assert.equal(paste("|資料|", "ただの文"), null);
    assert.equal(paste("[a](|old|)", "https://a.jp"), null);
    assert.equal(paste("|https://old.jp|", "https://a.jp"), null);
    assert.equal(paste("```\n|a|\n```", "https://a.jp"), null);
  });

  it("turns spreadsheet cells into a table", () => {
    const html = "<table><tr><td>";
    assert.equal(
      tableFromPaste('氏名\t点数\r\nA|B\t90\r\n"2\n行"\t\r\n', html),
      "| 氏名 | 点数 |\n| --- | --- |\n| A\\|B | 90 |\n| 2<br>行 |  |"
    );
    assert.equal(tableFromPaste("a\tb", html), null);
    assert.equal(tableFromPaste("a\nb", html), null);
    assert.equal(tableFromPaste("a\tb\nc\td", ""), null);
  });

  it("knows whether a position is inside code", () => {
    const text = "---\ntitle: a\n---\n本文\n```\nx\n```\n";
    assert.equal(isInCode(text, text.indexOf("x\n")), true);
    assert.equal(isInCode(text, text.indexOf("本文")), false);
  });
});
