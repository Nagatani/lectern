/**
 * Keeps `<style>` blocks written in a lecture from restyling the application itself: in the
 * preview their rules are wrapped in `@scope (.lecture-render-root)`. Exported HTML gets the
 * original CSS back, because there the lecture is the whole page.
 */

const SCOPE = ".lecture-render-root";
const ORIGINAL_ATTR = "data-lecture-css";

/** Rules that `@scope` may contain; others (`@font-face`, `@keyframes`, ...) stay at the top level. */
function isScopable(rule: CSSRule): boolean {
  return rule instanceof CSSStyleRule || (rule instanceof CSSGroupingRule && !/^@scope\b/.test(rule.cssText));
}

export function scopeLectureCss(css: string): string {
  const sheet = new CSSStyleSheet();
  sheet.replaceSync(css);
  return Array.from(sheet.cssRules, (rule) =>
    isScopable(rule) ? `@scope (${SCOPE}) {\n${rule.cssText}\n}` : rule.cssText
  ).join("\n");
}

export function scopeLectureStyles(container: HTMLElement): void {
  // Older WebKit has no `@scope` and would drop the rules altogether
  if (typeof (window as { CSSScopeRule?: unknown }).CSSScopeRule === "undefined") return;
  for (const style of container.querySelectorAll("style")) {
    const css = style.textContent ?? "";
    style.setAttribute(ORIGINAL_ATTR, css);
    style.textContent = scopeLectureCss(css);
  }
}

export function restoreLectureStyles(container: HTMLElement): void {
  for (const style of container.querySelectorAll(`style[${ORIGINAL_ATTR}]`)) {
    style.textContent = style.getAttribute(ORIGINAL_ATTR);
    style.removeAttribute(ORIGINAL_ATTR);
  }
}
