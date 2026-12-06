import { describe, it } from "node:test";
import assert from "node:assert/strict";
import {
  PREVIEW_ALLOWED_URI_REGEXP,
  resolveMathSource,
  resolveMermaidSource,
} from "../src/sanitize.ts";

describe("sanitize: PREVIEW_ALLOWED_URI_REGEXP", () => {
  it("allows safe and local-asset URIs", () => {
    for (const uri of [
      "https://example.com/a.png",
      "http://example.com",
      "mailto:teacher@example.com",
      "asset://localhost/%2FUsers%2Fme%2Fimg.png",
      "http://asset.localhost/C%3A%5Cimg.png",
      "images/diagram.png",
      "./images/diagram.png",
      "#section-1",
      "/absolute/path.png",
    ]) {
      assert.ok(PREVIEW_ALLOWED_URI_REGEXP.test(uri), `should allow ${uri}`);
    }
  });

  it("rejects script-capable schemes", () => {
    for (const uri of [
      "javascript:alert(1)",
      "JavaScript:alert(1)",
      "vbscript:msgbox(1)",
      "ipc://localhost/delete",
    ]) {
      assert.ok(!PREVIEW_ALLOWED_URI_REGEXP.test(uri), `should reject ${uri}`);
    }
  });
});

describe("sanitize: source recovery after attribute stripping", () => {
  it("prefers data-math and falls back to $-delimited text", () => {
    assert.equal(resolveMathSource("a]>b", "$a]>b$"), "a]>b");
    assert.equal(resolveMathSource(null, "$E = mc^2$"), "E = mc^2");
    assert.equal(resolveMathSource(null, "$$\n\\sum_i i\n$$"), "\n\\sum_i i\n");
    assert.equal(resolveMathSource(null, "x"), "x");
  });

  it("falls back to <pre class=mermaid> text when data-mermaid was removed", () => {
    assert.equal(resolveMermaidSource("graph LR; A-B", "ignored"), "graph LR; A-B");
    assert.equal(resolveMermaidSource(null, "flowchart TD\n A --> B"), "flowchart TD\n A --> B");
    assert.equal(resolveMermaidSource(null, null), "");
  });
});
