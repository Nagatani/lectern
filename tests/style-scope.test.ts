import { test } from "node:test";
import assert from "node:assert/strict";
import { scopeSelector } from "../src/style-scope.ts";

test("selectors naming the page or the lecture itself refer to the scope", () => {
  for (const [selector, expected] of [
    [":root", ":scope"],
    ["body", ":scope"],
    ["html body .lecture-render-root p", ":scope p"],
    ["body.dark > .lecture-render-root h2", ":scope h2"],
    [".lecture-render-root[data-lecture-theme=\"body x\"] p", ":scope[data-lecture-theme=\"body x\"] p"],
    ["h1, body h2", "h1, :scope h2"],
    [".body, #html, .card-body, .lecture-render-root-x, tbody", ".body, #html, .card-body, .lecture-render-root-x, tbody"],
  ]) {
    assert.equal(scopeSelector(selector), expected);
  }
});
