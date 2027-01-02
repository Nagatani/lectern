import { describe, it } from "node:test";
import assert from "node:assert/strict";
import {
  deleteSelectedLines,
  duplicateSelectedLines,
  buildSearchRegex,
  insertionRange,
  padBlockInsertion,
  replaceAllMatches,
  wrapAfterComposition,
  getCursorLineCol,
  handleSmartEnter,
  indentOrOutdentSelection,
  moveSelectedLines,
  type ReplaceRangeFn,
  wrapSelectionWithPair,
} from "../src/editor-features.ts";

/**
 * Lightweight mock of HTMLTextAreaElement + ReplaceRangeFn for pure logic testing.
 */
function createMockEditor(initialValue: string, selStart: number, selEnd = selStart) {
  const editor = {
    value: initialValue,
    selectionStart: selStart,
    selectionEnd: selEnd,
  } as HTMLTextAreaElement;

  const replaceRange: ReplaceRangeFn = (text, start, end, nextSelStart, nextSelEnd) => {
    editor.value = editor.value.slice(0, start) + text + editor.value.slice(end);
    const defaultPos = start + text.length;
    editor.selectionStart = nextSelStart ?? defaultPos;
    editor.selectionEnd = nextSelEnd ?? defaultPos;
  };

  return { editor, replaceRange };
}

describe("editor-features: indentOrOutdentSelection", () => {
  it("inserts 2 spaces at cursor on single-cursor Tab", () => {
    const { editor, replaceRange } = createMockEditor("hello", 2);
    indentOrOutdentSelection(editor, false, replaceRange);
    assert.equal(editor.value, "he  llo");
    assert.equal(editor.selectionStart, 4);
    assert.equal(editor.selectionEnd, 4);
  });

  it("indents all selected lines on multi-line Tab", () => {
    const { editor, replaceRange } = createMockEditor("line1\nline2\nline3", 2, 10);
    indentOrOutdentSelection(editor, false, replaceRange);
    assert.equal(editor.value, "  line1\n  line2\nline3");
    assert.equal(editor.selectionStart, 4);
    assert.equal(editor.selectionEnd, 14);
  });

  it("outdents 2 spaces, 1 space, or 1 tab on Shift+Tab", () => {
    const { editor, replaceRange } = createMockEditor("  a\n b\n\tc\nd", 0, 11);
    indentOrOutdentSelection(editor, true, replaceRange);
    assert.equal(editor.value, "a\nb\nc\nd");
    assert.equal(editor.selectionStart, 0);
    assert.equal(editor.selectionEnd, 7);
  });

  it("does nothing on Shift+Tab when no lines have leading whitespace", () => {
    const { editor, replaceRange } = createMockEditor("alpha\nbeta", 1, 8);
    indentOrOutdentSelection(editor, true, replaceRange);
    assert.equal(editor.value, "alpha\nbeta");
    assert.equal(editor.selectionStart, 1);
    assert.equal(editor.selectionEnd, 8);
  });
});

describe("editor-features: list nesting", () => {
  const tab = (value: string, at: number, outdent = false, width = 2) => {
    const { editor, replaceRange } = createMockEditor(value, at);
    indentOrOutdentSelection(editor, outdent, replaceRange, width);
    return { value: editor.value, cursor: editor.selectionStart };
  };

  it("nests an item wherever the cursor is, and lifts it back", () => {
    assert.deepEqual(tab("- a\n- ", 6), { value: "- a\n  - ", cursor: 8 });
    assert.equal(tab("- a\n- text", 9).value, "- a\n  - text");
    assert.deepEqual(tab("- a\n  - ", 8, true), { value: "- a\n- ", cursor: 6 });
    assert.equal(tab("- a", 3, true).value, "- a");
  });

  it("indents children of numbered items far enough and renumbers", () => {
    assert.equal(tab("1. a\n2. ", 8).value, "1. a\n   1. ");
    assert.equal(tab("1. a\n   1. b\n2. ", 16).value, "1. a\n   1. b\n   2. ");
    assert.equal(tab("1. a\n   1. b\n   2. c", 22, true).value, "1. a\n   1. b\n2. c");
    assert.equal(tab("10. a\n- b", 9).value, "10. a\n    - b");
  });

  it("honors a wider tab size and lists inside quotes", () => {
    assert.equal(tab("- a\n- b", 7, false, 4).value, "- a\n    - b");
    assert.equal(tab("> - a\n> - b", 11).value, "> - a\n>   - b");
  });

  it("leaves code alone", () => {
    assert.equal(tab("```\n- a\n- b\n```", 10).value, "```\n- a\n-   b\n```");
  });

  it("lifts an empty nested item on Enter, then ends the list", () => {
    const { editor, replaceRange } = createMockEditor("- a\n  - b\n  - ", 14);
    assert.equal(handleSmartEnter(editor, replaceRange), true);
    assert.equal(editor.value, "- a\n  - b\n- ");
    assert.equal(handleSmartEnter(editor, replaceRange), true);
    assert.equal(editor.value, "- a\n  - b\n");
  });
});

describe("editor-features: handleSmartEnter", () => {
  it("returns false when text is selected", () => {
    const { editor, replaceRange } = createMockEditor("- item", 2, 6);
    const handled = handleSmartEnter(editor, replaceRange);
    assert.equal(handled, false);
    assert.equal(editor.value, "- item");
  });

  it("continues unordered lists and clears empty bullet on Enter", () => {
    const { editor, replaceRange } = createMockEditor("  - first", 9);
    assert.equal(handleSmartEnter(editor, replaceRange), true);
    assert.equal(editor.value, "  - first\n  - ");

    // Pressing Enter again on the empty bullet clears the marker
    assert.equal(handleSmartEnter(editor, replaceRange), true);
    assert.equal(editor.value, "  - first\n");
  });

  it("continues task lists as unchecked [ ] even after [x]", () => {
    const { editor, replaceRange } = createMockEditor("- [x] done", 10);
    assert.equal(handleSmartEnter(editor, replaceRange), true);
    assert.equal(editor.value, "- [x] done\n- [ ] ");

    // Empty task marker clears on Enter
    assert.equal(handleSmartEnter(editor, replaceRange), true);
    assert.equal(editor.value, "- [x] done\n");
  });

  it("increments ordered list numbers and clears empty item", () => {
    const { editor, replaceRange } = createMockEditor("  1. step one", 13);
    assert.equal(handleSmartEnter(editor, replaceRange), true);
    assert.equal(editor.value, "  1. step one\n  2. ");

    assert.equal(handleSmartEnter(editor, replaceRange), true);
    assert.equal(editor.value, "  1. step one\n");
  });

  it("continues blockquotes and clears empty blockquote", () => {
    const { editor, replaceRange } = createMockEditor("> quote text", 12);
    assert.equal(handleSmartEnter(editor, replaceRange), true);
    assert.equal(editor.value, "> quote text\n> ");

    assert.equal(handleSmartEnter(editor, replaceRange), true);
    assert.equal(editor.value, "> quote text\n");
  });

  it("preserves plain indentation and returns false for unindented plain text", () => {
    const indented = createMockEditor("    code()", 10);
    assert.equal(handleSmartEnter(indented.editor, indented.replaceRange), true);
    assert.equal(indented.editor.value, "    code()\n    ");

    const plain = createMockEditor("plain line", 10);
    assert.equal(handleSmartEnter(plain.editor, plain.replaceRange), false);
  });
});

describe("editor-features: duplicateSelectedLines / deleteSelectedLines / moveSelectedLines", () => {
  it("duplicates current line and shifts cursor to duplicated line", () => {
    const { editor, replaceRange } = createMockEditor("one\ntwo\nthree", 5);
    duplicateSelectedLines(editor, replaceRange);
    assert.equal(editor.value, "one\ntwo\ntwo\nthree");
    assert.equal(editor.selectionStart, 9);
    assert.equal(editor.selectionEnd, 9);
  });

  it("duplicates multi-line selection", () => {
    const { editor, replaceRange } = createMockEditor("a\nb\nc", 0, 3);
    duplicateSelectedLines(editor, replaceRange);
    assert.equal(editor.value, "a\nb\na\nb\nc");
  });

  it("deletes middle, first, and last lines cleanly", () => {
    // Middle line
    const mid = createMockEditor("one\ntwo\nthree", 5);
    deleteSelectedLines(mid.editor, mid.replaceRange);
    assert.equal(mid.editor.value, "one\nthree");
    assert.equal(mid.editor.selectionStart, 4);

    // Last line (removes preceding newline)
    const last = createMockEditor("one\ntwo", 5);
    deleteSelectedLines(last.editor, last.replaceRange);
    assert.equal(last.editor.value, "one");
    assert.equal(last.editor.selectionStart, 3);

    // Single line
    const only = createMockEditor("solo", 2);
    deleteSelectedLines(only.editor, only.replaceRange);
    assert.equal(only.editor.value, "");
    assert.equal(only.editor.selectionStart, 0);
  });

  it("moves lines up and down and respects document boundaries", () => {
    const { editor, replaceRange } = createMockEditor("first\nsecond\nthird", 8);
    // Move "second" up -> "second\nfirst\nthird"
    moveSelectedLines(editor, -1, replaceRange);
    assert.equal(editor.value, "second\nfirst\nthird");
    assert.equal(editor.selectionStart, 2);

    // Moving up at top line is a no-op
    moveSelectedLines(editor, -1, replaceRange);
    assert.equal(editor.value, "second\nfirst\nthird");

    // Move "second" down twice -> bottom
    moveSelectedLines(editor, 1, replaceRange);
    assert.equal(editor.value, "first\nsecond\nthird");
    moveSelectedLines(editor, 1, replaceRange);
    assert.equal(editor.value, "first\nthird\nsecond");

    // Moving down at bottom line is a no-op
    moveSelectedLines(editor, 1, replaceRange);
    assert.equal(editor.value, "first\nthird\nsecond");
  });
});

describe("editor-features: wrapSelectionWithPair", () => {
  it("wraps selected text with matching pair and preserves inner selection", () => {
    const cases: Array<[string, string, string]> = [
      ["*", "hello", "*hello*"],
      ["`", "code", "`code`"],
      ["(", "expr", "(expr)"],
      ["[", "link", "[link]"],
      ["「", "重要", "「重要」"],
      ["（", "補足", "（補足）"],
      ["$", "x+1", "$x+1$"],
    ];

    for (const [open, word, expected] of cases) {
      const { editor, replaceRange } = createMockEditor(`a ${word} b`, 2, 2 + word.length);
      const handled = wrapSelectionWithPair(editor, open, replaceRange);
      assert.equal(handled, true);
      assert.equal(editor.value, `a ${expected} b`);
      assert.equal(editor.value.slice(editor.selectionStart, editor.selectionEnd), word);
    }
  });

  it("returns false when no text is selected or key is not a pair", () => {
    const noSel = createMockEditor("hello", 2, 2);
    assert.equal(wrapSelectionWithPair(noSel.editor, "*", noSel.replaceRange), false);

    const nonPair = createMockEditor("hello", 1, 4);
    assert.equal(wrapSelectionWithPair(nonPair.editor, "a", nonPair.replaceRange), false);
  });
});

describe("editor-features: getCursorLineCol", () => {
  it("computes 1-based line and column accurately across lines and CJK characters", () => {
    const text = "一行目\nsecond line\n三行目";
    assert.deepEqual(getCursorLineCol({ value: text, selectionStart: 0 } as HTMLTextAreaElement), {
      line: 1,
      col: 1,
    });
    assert.deepEqual(getCursorLineCol({ value: text, selectionStart: 3 } as HTMLTextAreaElement), {
      line: 1,
      col: 4,
    });
    assert.deepEqual(getCursorLineCol({ value: text, selectionStart: 4 } as HTMLTextAreaElement), {
      line: 2,
      col: 1,
    });
    assert.deepEqual(getCursorLineCol({ value: text, selectionStart: 16 } as HTMLTextAreaElement), {
      line: 3,
      col: 1,
    });
    assert.deepEqual(getCursorLineCol({ value: text, selectionStart: text.length } as HTMLTextAreaElement), {
      line: 3,
      col: 4,
    });
  });
});

describe("editor-features: regression tests (empty first line & regex replacement)", () => {
  it("handles empty first line at offset 0 without corrupting text", () => {
    // Duplicate empty first line
    const dup = createMockEditor("\nhello", 0);
    duplicateSelectedLines(dup.editor, dup.replaceRange);
    assert.equal(dup.editor.value, "\n\nhello");
    assert.equal(dup.editor.selectionStart, 1);

    // Delete empty first line
    const del = createMockEditor("\nhello", 0);
    deleteSelectedLines(del.editor, del.replaceRange);
    assert.equal(del.editor.value, "hello");
    assert.equal(del.editor.selectionStart, 0);

    // Move line 2 up into empty line 1
    const mov = createMockEditor("\nhello", 3);
    moveSelectedLines(mov.editor, -1, mov.replaceRange);
    assert.equal(mov.editor.value, "hello\n");
    assert.equal(mov.editor.selectionStart, 2);

    // Smart Enter at offset 0 on empty first line returns false cleanly
    const ent = createMockEditor("\nhello", 0);
    assert.equal(handleSmartEnter(ent.editor, ent.replaceRange), false);
    assert.equal(ent.editor.value, "\nhello");

    // Shift+Tab at offset 0 on empty first line is a clean no-op
    const out = createMockEditor("\nhello", 0);
    indentOrOutdentSelection(out.editor, true, out.replaceRange);
    assert.equal(out.editor.value, "\nhello");
  });

  it("replaces with capture groups, anchors and lookarounds; plain text stays literal", () => {
    const run = (text: string, query: string, template: string, useRegex = true) => {
      const regex = buildSearchRegex(query, { useRegex, caseSensitive: false });
      assert.ok(regex);
      return replaceAllMatches(text, regex, template, useRegex);
    };
    assert.equal(run("item-42 FOO-7", "(\\w+)-(\\d+)", "$2:$1").text, "42:item 7:FOO");
    assert.equal(run("item-42", "item-42", "$2:$1", false).text, "$2:$1");
    assert.deepEqual(run("第1章\n第2章", "(?<=第)\\d", "X"), { text: "第X章\n第X章", count: 2 });
    assert.deepEqual(run("a\nb", "^", "> "), { text: "> a\n> b", count: 2 });
    assert.equal(run("2026-12", "(?<y>\\d+)-(?<m>\\d+)", "$<m>/$<y> $& $$ $3").text, "12/2026 2026-12 $ $3");
    assert.equal(buildSearchRegex("(", { useRegex: true, caseSensitive: true }), null);
  });

  it("treats emoji as one character and supports \\p{…}, falling back for legacy patterns", () => {
    const run = (text: string, query: string, template: string) => {
      const regex = buildSearchRegex(query, { useRegex: true, caseSensitive: false });
      assert.ok(regex);
      return replaceAllMatches(text, regex, template, true);
    };
    assert.equal(run("😀😀 a", "^.", "X").text, "X😀 a");
    assert.equal(run("漢字kana", "\\p{Script=Han}+", "X").text, "Xkana");
    assert.deepEqual(run("😀a", "(?:)", "-"), { text: "-😀-a-", count: 3 });
    assert.equal(run("a-b", "\\-", "+").text, "a+b");
  });

  it("keeps insertions out of the frontmatter", () => {
    const text = "---\ntitle: a\n---\n# A";
    assert.deepEqual(insertionRange(text, 0, 0), { start: 17, end: 17 });
    assert.deepEqual(insertionRange(text, 6, 19), { start: 17, end: 19 });
    assert.deepEqual(insertionRange(text, 20, 20), { start: 20, end: 20 });
    assert.deepEqual(insertionRange("# A\n---\n", 0, 0), { start: 0, end: 0 });
    assert.deepEqual(insertionRange("---\n---", 0, 0), { start: 7, end: 7 });
  });

  it("continues `1)` lists and lists inside quotes, and ends them on an empty item", () => {
    for (const [text, expected] of [
      ["1) a", "1) a\n2) "],
      ["> - a", "> - a\n> - "],
      ["> > 3. a", "> > 3. a\n> > 4. "],
      ["> - [x] a", "> - [x] a\n> - [ ] "],
      ["> - ", "> "],
      ["> ", ""],
      ["  1) ", ""],
    ]) {
      const { editor, replaceRange } = createMockEditor(text, text.length);
      assert.ok(handleSmartEnter(editor, replaceRange));
      assert.equal(editor.value, expected);
    }
  });

  it("wraps the selection after a full-width bracket arrives through the IME", () => {
    const { editor, replaceRange } = createMockEditor("前「後", 2);
    assert.ok(wrapAfterComposition(editor, 1, "語句", "「", replaceRange));
    assert.equal(editor.value, "前「語句」後");
    assert.equal(editor.value.slice(editor.selectionStart, editor.selectionEnd), "語句");
    assert.ok(!wrapAfterComposition(editor, 1, "", "「", replaceRange));
    assert.ok(!wrapAfterComposition(editor, 1, "x", "語", replaceRange));
  });

  it("keeps the item when Enter is pressed right after its marker", () => {
    for (const [marker, next] of [["- ", "- "], ["1. ", "2. "], ["> ", "> "], ["- [ ] ", "- [ ] "]]) {
      const { editor, replaceRange } = createMockEditor(`${marker}abc`, marker.length);
      assert.ok(handleSmartEnter(editor, replaceRange));
      assert.equal(editor.value, `${marker}\n${next}abc`);
    }
  });

  it("indents and outdents by the configured width", () => {
    const { editor, replaceRange } = createMockEditor("a\nb", 0, 3);
    indentOrOutdentSelection(editor, false, replaceRange, 4);
    assert.equal(editor.value, "    a\n    b");
    indentOrOutdentSelection(editor, true, replaceRange, 4);
    assert.equal(editor.value, "a\nb");
  });

  it("separates inserted blocks from the surrounding text with blank lines", () => {
    const insert = (value: string, at: number) => {
      const text = padBlockInsertion(value, at, at, "\nBLOCK\n");
      return value.slice(0, at) + text + value.slice(at);
    };
    assert.equal(insert("前の文\n次の段落", 4), "前の文\n\nBLOCK\n\n次の段落");
    assert.equal(insert("前\n\n\n\n次", 3), "前\n\nBLOCK\n\n次");
    assert.equal(insert("", 0), "BLOCK\n");
    assert.equal(insert("前", 1), "前\n\nBLOCK\n");
  });
});

