import DOMPurify from "dompurify";

/**
 * URI schemes permitted in `href` / `src` attributes of rendered lecture HTML.
 *
 * Extends DOMPurify's default allow-list with Tauri's asset protocol
 * (`asset://localhost/...` on macOS / Linux, `http://asset.localhost/...` on Windows)
 * so local images keep working in the live preview, while `javascript:` and
 * other script-capable schemes stay blocked.
 */
export const PREVIEW_ALLOWED_URI_REGEXP =
  /^(?:(?:(?:f|ht)tps?|mailto|tel|asset):|[^a-z]|[a-z+.-]+(?:[^a-z+.\-:]|$))/i;

/**
 * Attributes emitted by the Rust converter that DOMPurify does not allow by default.
 * - `command` / `commandfor`: Invoker Commands used by the code-block copy button.
 */
const EXTRA_ALLOWED_ATTRS = ["command", "commandfor"];

/** Shape of the ids that can be the target of an in-page link (letters, digits, `_`, `-`). */
export const LINK_TARGET_ID_REGEXP = /^[\p{L}\p{M}\p{N}_-]+$/u;

/** Elements whose id or name can shadow a property of `document` or of a form. */
const CLOBBERING_TAG_REGEXP =
  /^(?:FORM|IMG|EMBED|OBJECT|IFRAME|INPUT|BUTTON|SELECT|TEXTAREA|OUTPUT|FIELDSET|META|MAP)$/;

// DOMPurify drops ids that name a `document` / `<form>` property (DOM clobbering), which would
// remove the link target of headings such as "Title" or of `<div id="method">`. Only the elements
// above can clobber those properties, so other ids are kept.
// (`isSupported` is false in the DOM-less unit tests.)
if (DOMPurify.isSupported) {
  DOMPurify.addHook("uponSanitizeAttribute", (node, data) => {
    const isTarget = data.attrName === "id" || (data.attrName === "name" && node.nodeName === "A");
    if (
      isTarget &&
      !CLOBBERING_TAG_REGEXP.test(node.nodeName.toUpperCase()) &&
      LINK_TARGET_ID_REGEXP.test(data.attrValue)
    ) {
      data.forceKeepAttr = true;
    }
  });
}

/** Attributes holding text of the lecture, which may legitimately contain `]>` or `</script>`. */
const TEXT_ATTRS = ["data-speaker-note", "alt", "title"];
/** Private-use characters standing for `<` and `>` while DOMPurify inspects those attributes. */
const MASKED: Record<string, string> = { "<": "\uF8F1", ">": "\uF8F2" };
const UNMASKED: Record<string, string> = { "\uF8F1": "<", "\uF8F2": ">" };

if (DOMPurify.isSupported) {
  DOMPurify.addHook("uponSanitizeAttribute", (_node, data) => {
    if (TEXT_ATTRS.includes(data.attrName)) data.attrValue = data.attrValue.replace(/[<>]/g, (c) => MASKED[c]);
  });
}

/**
 * Puts compiled lecture HTML into `container`, sanitized. Text attributes that DOMPurify would drop
 * because of their characters are restored through the DOM, where they cannot turn into markup.
 */
export function setLectureHtml(container: HTMLElement, html: string): void {
  container.innerHTML = sanitizePreviewHtml(html);
  for (const attr of TEXT_ATTRS) {
    for (const el of container.querySelectorAll(`[${attr}]`)) {
      const value = el.getAttribute(attr) ?? "";
      if (/[\uF8F1\uF8F2]/.test(value)) el.setAttribute(attr, value.replace(/[\uF8F1\uF8F2]/g, (c) => UNMASKED[c]));
    }
  }
}

/**
 * Sanitizes compiled lecture HTML before it is inserted into the preview DOM.
 *
 * Markdown may contain raw HTML (e.g. `<img onerror=...>` or `<script>`), and the
 * preview runs inside the Tauri webview where scripts could reach the IPC bridge.
 * Everything script-capable (event handlers, `<script>`, `javascript:` URLs,
 * `<iframe>` / `<object>` / `<embed>`) is stripped; layout markup, inline styles,
 * `data-*` attributes (math / mermaid sources, speaker notes) and ARIA are kept.
 */
export function sanitizePreviewHtml(html: string): string {
  return DOMPurify.sanitize(html, {
    ADD_ATTR: EXTRA_ALLOWED_ATTRS,
    ALLOWED_URI_REGEXP: PREVIEW_ALLOWED_URI_REGEXP,
    // Keep a leading `<style>` block written in the Markdown (per-lecture CSS tweaks)
    FORCE_BODY: true,
  });
}

/**
 * Recovers the TeX source of a `.math-inline` / `.math-display` element.
 *
 * DOMPurify drops attribute values that contain `-->`, `]>` or `</style` (mXSS hardening),
 * so `data-math` may be missing after sanitization. The element's text content is the same
 * TeX wrapped in `$...$` / `$$...$$`, which survives as a plain text node.
 */
export function resolveMathSource(dataMath: string | null, textContent: string | null): string {
  if (dataMath !== null) return dataMath;
  const text = (textContent ?? "").trim();
  const m = /^\$\$([\s\S]*)\$\$$/.exec(text) ?? /^\$([\s\S]*)\$$/.exec(text);
  return m ? m[1] : text;
}

/**
 * Recovers the Mermaid source of a `.mermaid-container` figure.
 *
 * Flowchart edges (`A --> B`) always trip DOMPurify's attribute check, so `data-mermaid`
 * is usually removed; fall back to the `<pre class="mermaid">` text node.
 */
export function resolveMermaidSource(dataMermaid: string | null, preText: string | null): string {
  if (dataMermaid !== null && dataMermaid.trim() !== "") return dataMermaid;
  return preText ?? "";
}
