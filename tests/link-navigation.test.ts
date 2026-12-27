import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { classifyLinkHref } from "../src/link-navigation.ts";

describe("link-navigation: classifyLinkHref", () => {
  it("sends web, mail and phone links to the OS", () => {
    for (const url of [
      "https://example.com/a?b=1&c=2#d",
      "HTTP://example.com",
      "mailto:teacher@example.com",
      "tel:0312345678",
    ]) {
      assert.deepEqual(classifyLinkHref(url), { kind: "external", url });
    }
    assert.deepEqual(classifyLinkHref(" https://example.com "), {
      kind: "external",
      url: "https://example.com",
    });
  });

  it("decodes in-page anchors", () => {
    assert.deepEqual(classifyLinkHref("#section-1"), { kind: "anchor", id: "section-1" });
    assert.deepEqual(classifyLinkHref("#%E6%BC%94%E7%BF%92"), { kind: "anchor", id: "演習" });
    assert.deepEqual(classifyLinkHref("#100%"), { kind: "anchor", id: "100%" });
    assert.deepEqual(classifyLinkHref("#"), { kind: "anchor", id: "" });
  });

  it("does not open relative paths or other schemes", () => {
    for (const href of ["", "other.md", "./a.pdf", "/etc/hosts", "file:///etc/hosts", "javascript:alert(1)"]) {
      assert.deepEqual(classifyLinkHref(href), { kind: "unsupported", href });
    }
  });
});
