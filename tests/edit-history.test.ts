import { test } from "node:test";
import assert from "node:assert/strict";
import { diffText, EditHistory, type HistoryStep } from "../src/edit-history.ts";
import { buildMarksHtml } from "../src/editor-marks.ts";
import { imageMarkdown } from "../src/image-markdown.ts";

function apply(text: string, step: HistoryStep | null): string {
  assert.ok(step);
  return text.slice(0, step.start) + step.text + text.slice(step.end);
}

const caret = (n: number) => ({ start: n, end: n });

test("diffText finds the smallest replacement, including repeated characters", () => {
  assert.deepEqual(diffText("aa", "aaa"), { at: 2, removed: "", inserted: "a" });
  assert.deepEqual(diffText("第1章", "第2章"), { at: 1, removed: "1", inserted: "2" });
  assert.deepEqual(diffText("abc", ""), { at: 0, removed: "abc", inserted: "" });
});

test("continuous typing is one step; other edits and pauses are separate", () => {
  const h = new EditHistory();
  h.record("", "a", caret(0), caret(1), { typing: true, now: 0 });
  h.record("a", "ab", caret(1), caret(2), { typing: true, now: 100 });
  h.record("ab", "abc", caret(2), caret(3), { typing: true, now: 5000 });
  h.record("abc", "X", { start: 0, end: 3 }, caret(1));

  let text = apply("X", h.undo());
  assert.equal(text, "abc");
  text = apply(text, h.undo());
  assert.equal(text, "ab");
  text = apply(text, h.undo());
  assert.equal(text, "");
  assert.equal(h.undo(), null);

  text = apply(text, h.redo());
  text = apply(text, h.redo());
  text = apply(text, h.redo());
  assert.equal(text, "X");
  assert.equal(h.redo(), null);

  h.undo();
  h.record("abc", "abcd", caret(3), caret(4), { typing: true });
  assert.equal(h.redo(), null, "a new edit clears the redo stack");
});

test("backspacing merges, and moving the caret starts a new step", () => {
  const h = new EditHistory();
  h.record("abcd", "abc", caret(4), caret(3), { typing: true, now: 0 });
  h.record("abc", "ab", caret(3), caret(2), { typing: true, now: 10 });
  h.record("ab", "b", caret(1), caret(0), { typing: true, now: 20 });
  const text = apply("b", h.undo());
  assert.equal(text, "ab");
  assert.equal(apply(text, h.undo()), "abcd");
});

test("search marks escape the text and flag the current match", () => {
  const html = buildMarksHtml("a<b>a", [{ start: 0, end: 1 }, { start: 4, end: 5 }], 1, "m");
  assert.equal(html, '<mark class="m">a</mark>&lt;b&gt;<mark class="m is-current">a</mark>\n');
});

test("image markdown survives spaces, brackets and parentheses in file names", () => {
  assert.equal(imageMarkdown("images/a.png"), "![a](images/a.png)");
  assert.equal(imageMarkdown("images/図 (1).png"), "![図 (1)](<images/図 (1).png>)");
  assert.equal(imageMarkdown("a]b.png"), "![a\\]b](a]b.png)");
  assert.equal(imageMarkdown("a%20b.png"), "![a%20b](a%2520b.png)");
  assert.equal(imageMarkdown("a&amp;b 100%.png"), "![a\\&amp;b 100%](<a&amp;amp;b 100%.png>)");
  assert.equal(imageMarkdown("R&D.png"), "![R&D](R&D.png)");
});
