/**
 * Link handling for rendered HTML (live preview, user manual).
 *
 * The preview lives in the same webview as the app UI, so letting the browser follow a
 * link would replace the whole application with the link target.
 */

export type LinkTarget =
  /** Opened with the OS default browser / mail client. */
  | { kind: "external"; url: string }
  /** In-page anchor; an empty `id` means the top of the document. */
  | { kind: "anchor"; id: string }
  /** Relative paths and other schemes, which have no destination inside the app. */
  | { kind: "unsupported"; href: string };

export function classifyLinkHref(rawHref: string): LinkTarget {
  const href = rawHref.trim();
  if (href.startsWith("#")) {
    const fragment = href.slice(1);
    try {
      return { kind: "anchor", id: decodeURIComponent(fragment) };
    } catch {
      // Malformed percent-encoding: use the fragment as written
      return { kind: "anchor", id: fragment };
    }
  }
  if (/^(?:https?:\/\/|mailto:|tel:)/i.test(href)) {
    return { kind: "external", url: href };
  }
  return { kind: "unsupported", href };
}

/**
 * Intercepts every link activation in the document, including keyboard activation,
 * middle clicks and links inside Mermaid SVGs. Links already handled by a more specific
 * listener (`preventDefault()` called) are left alone.
 */
export function interceptLinkClicks(onLink: (target: LinkTarget) => void): void {
  const handle = (event: MouseEvent): void => {
    if (event.defaultPrevented) return;
    const el = event.target instanceof Element ? event.target.closest("a, area") : null;
    const href = el?.getAttribute("href") ?? el?.getAttribute("xlink:href");
    if (href === null || href === undefined) return;
    event.preventDefault();
    // auxclick also fires for the right button, which only opens the context menu
    if (event.button > 1) return;
    onLink(classifyLinkHref(href));
  };
  document.addEventListener("click", handle);
  document.addEventListener("auxclick", handle);
}
