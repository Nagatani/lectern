import { test } from "node:test";
import assert from "node:assert/strict";
import {
  DEFAULT_HANDOUT_OPTIONS,
  buildHandoutBody,
  computeHandoutLayout,
  fitNote,
  parseHandoutOptions,
  type HandoutOptions,
} from "../src/handout-layout.ts";

const opts = (o: Partial<HandoutOptions>): HandoutOptions => ({ ...DEFAULT_HANDOUT_OPTIONS, ...o });

test("options parse with defaults for bad values", () => {
  assert.deepEqual(parseHandoutOptions(null), DEFAULT_HANDOUT_OPTIONS);
  assert.deepEqual(parseHandoutOptions("{oops"), DEFAULT_HANDOUT_OPTIONS);
  assert.deepEqual(
    parseHandoutOptions(JSON.stringify({ perPage: 6, notes: "speaker", paper: "b5", orientation: "landscape" })),
    { perPage: 6, notes: "speaker", paper: "b5", orientation: "landscape" }
  );
  assert.equal(parseHandoutOptions(JSON.stringify({ perPage: 3 })).perPage, 4);
});

test("grids and note placement follow slides per page and orientation", () => {
  const six = computeHandoutLayout(opts({ perPage: 6, notes: "none" }));
  assert.deepEqual([six.cols, six.rows], [2, 3]);
  const sixLand = computeHandoutLayout(opts({ perPage: 6, notes: "none", orientation: "landscape" }));
  assert.deepEqual([sixLand.cols, sixLand.rows, sixLand.pageWidthMm], [3, 2, 297]);

  const fourLines = computeHandoutLayout(opts({ perPage: 4, notes: "lines" }));
  assert.deepEqual([fourLines.cols, fourLines.rows, fourLines.notesBeside], [1, 4, true]);
  const oneLines = computeHandoutLayout(opts({ perPage: 1, notes: "lines" }));
  assert.equal(oneLines.notesBeside, false, "a single slide on portrait paper gets notes below");
});

test("slides always fit their cell and keep 16:9", () => {
  for (const perPage of [1, 2, 4, 6] as const) {
    for (const notes of ["lines", "speaker", "none"] as const) {
      for (const paper of ["a4", "b5", "letter"] as const) {
        for (const orientation of ["portrait", "landscape"] as const) {
          const l = computeHandoutLayout({ perPage, notes, paper, orientation });
          const cellW = (l.pageWidthMm - 2 * l.marginMm - l.gapMm * (l.cols - 1)) / l.cols;
          const cellH = (l.pageHeightMm - 2 * l.marginMm - l.headerHeightMm - l.gapMm * (l.rows - 1)) / l.rows;
          const label = JSON.stringify({ perPage, notes, paper, orientation });
          assert.ok(l.slideWidthMm <= cellW + 0.01 && l.slideHeightMm <= cellH + 0.01, label);
          assert.ok(Math.abs(l.slideWidthMm / l.slideHeightMm - 16 / 9) < 0.02, label);
          assert.equal(l.cols * l.rows, perPage, label);
        }
      }
    }
  }
});

test("body splits slides into pages and escapes notes", () => {
  const slides = Array.from({ length: 5 }, (_, i) => ({
    html: `<section class="lecture-slide">S${i + 1}</section>`,
    note: i === 0 ? "<b>話す</b> & 補足" : "",
  }));
  const html = buildHandoutBody(slides, opts({ perPage: 4, notes: "speaker" }), "第1回 <入門>");
  assert.equal(html.match(/class="handout-page"/g)?.length, 2);
  assert.ok(html.includes("1 / 2") && html.includes("2 / 2"));
  assert.ok(html.includes("&lt;b&gt;話す&lt;/b&gt; &amp; 補足"));
  assert.ok(html.includes("第1回 &lt;入門&gt;"));
  assert.equal(html.match(/class="lecture-slide"/g)?.length, 5);

  const none = buildHandoutBody(slides, opts({ perPage: 6, notes: "none" }), "t");
  assert.ok(!none.includes("handout-notes"));
  assert.equal(none.match(/class="handout-page"/g)?.length, 1);
});

test("notes shrink to fit, and are cut with an ellipsis only at the smallest size", () => {
  const fits = (text: string, pt: number) => text.length * pt <= 80;
  assert.deepEqual(fitNote("a".repeat(9), fits), { text: "a".repeat(9), fontPt: 8.5, truncated: false });
  assert.deepEqual(fitNote("a".repeat(12), fits), { text: "a".repeat(12), fontPt: 6.5, truncated: false });
  assert.deepEqual(fitNote("a".repeat(30), fits), { text: `${"a".repeat(13)}…`, fontPt: 5.5, truncated: true });
});

test("the notes box and the slide fill the cell exactly", () => {
  const beside = computeHandoutLayout({ perPage: 4, notes: "speaker", paper: "a4", orientation: "portrait" });
  assert.equal(beside.notesBeside, true);
  assert.ok(Math.abs(beside.notesWidthMm + beside.slideWidthMm + 0.6 + 4 - 190) < 0.001);
  assert.equal(computeHandoutLayout({ perPage: 4, notes: "none", paper: "a4", orientation: "portrait" }).notesWidthMm, 0);
});
