import { test } from "node:test";
import assert from "node:assert/strict";
import { buildGutterHtml, resolveLineHeights } from "../src/line-gutter.ts";

test("only lines not measured before are measured", () => {
  const cache = new Map<string, number>();
  const calls: string[][] = [];
  const measure = (lines: string[]) => {
    calls.push(lines);
    return lines.map((l) => (l.length > 5 ? 40 : 20));
  };
  assert.deepEqual(resolveLineHeights(["short", "a long line", "", "short"], cache, measure), [20, 40, 20, 20]);
  assert.deepEqual(calls, [["short", "a long line", ""]], "duplicates are measured once");

  // 1 行だけ編集した場合は、その行だけ測る
  assert.deepEqual(resolveLineHeights(["short", "a long line!", "", "short"], cache, measure), [20, 40, 20, 20]);
  assert.deepEqual(calls[1], ["a long line!"]);
  resolveLineHeights(["short", ""], cache, measure);
  assert.equal(calls.length, 2, "nothing new to measure");
});

test("gutter rows carry line numbers and heights", () => {
  assert.equal(
    buildGutterHtml([21.6, 43.2]),
    '<div class="line-number" style="height:21.6px">1</div><div class="line-number" style="height:43.2px">2</div>'
  );
  assert.equal(buildGutterHtml([]), "");
});
