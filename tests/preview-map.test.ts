import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { getSlideIndexAtCursor, getSlideRange } from "../src/outline-and-sync.ts";
import { findTextOffset, mapScroll, matchHeadings } from "../src/preview-map.ts";

describe("preview-map", () => {
  it("matches headings in order, skipping ones that exist on only one side", () => {
    assert.deepEqual(matchHeadings(["題名", "概要", "まとめ"], ["概要", "囲みの中", "まとめ"]), [
      [1, 0],
      [2, 2],
    ]);
    assert.deepEqual(matchHeadings(["例", "A", "例"], ["A", "例"]), [
      [1, 0],
      [2, 1],
    ]);
    assert.deepEqual(matchHeadings(["***"], ["!!!"]), []);
  });

  it("aligns matching headings and keeps both ends", () => {
    const max = { editor: 1000, preview: 2000 };
    const anchors = [
      { editor: 100, preview: 800 },
      { editor: 600, preview: 1000 },
      { editor: 990, preview: 2500 },
    ];
    assert.equal(mapScroll("editor", 100, max, anchors), 800);
    assert.equal(mapScroll("editor", 350, max, anchors), 900);
    assert.equal(mapScroll("preview", 1000, max, anchors), 600);
    assert.equal(mapScroll("editor", 0, max, anchors), 0);
    assert.equal(mapScroll("editor", 1000, max, anchors), 2000);
    assert.equal(mapScroll("editor", 500, max), 1000);
    assert.equal(mapScroll("editor", 500, { editor: 0, preview: 10 }), 0);
  });

  it("finds the source line of a rendered paragraph", () => {
    const md = "# 題\n\n最初の段落です。\n\n- **強調** した[項目](https://example.com)\n- 次\n";
    assert.equal(findTextOffset(md, "強調 した項目", 0, md.length), md.indexOf("- **強調"));
    assert.equal(findTextOffset(md, "題", 0, md.length), 0);
    assert.equal(findTextOffset(md, "ない文字", 0, md.length), null);
  });

  it("returns the source range of each slide", () => {
    const md = "---\ntitle: 表紙\n---\n\n# A\n\n本文\n\n---\n\n---\n\n# B\n";
    assert.deepEqual(getSlideRange(md, 0), { from: 0, to: md.indexOf("\n\n# A") });
    for (const [index, text] of [[1, "# A"], [2, "# B"]] as const) {
      const range = getSlideRange(md, index);
      assert.equal(range?.from, md.indexOf(text));
      assert.equal(getSlideIndexAtCursor(md, range!.from), index);
    }
    assert.equal(getSlideRange(md, 3), null);
  });
});
