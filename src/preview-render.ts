import katex from "katex";
import mermaid from "mermaid";
import { math } from "@mermaid-js/plugin-math";
import { resolveMathSource, resolveMermaidSource } from "./sanitize";

/**
 * Post-processes compiled lecture HTML in the DOM: renders KaTeX math and Mermaid
 * diagrams in place. Shared by the live preview and the offscreen slideshow export.
 */

// ============================================================================
// Mermaid & KaTeX Post-Processing
// ============================================================================

mermaid.initialize({
  startOnLoad: false,
  theme: "base",
  securityLevel: "strict",
  flowchart: {
    useMaxWidth: true,
    padding: 14,
  },
  themeVariables: {
    background: "#ffffff",
    primaryColor: "#eff6ff",
    primaryTextColor: "#1e293b",
    primaryBorderColor: "#3b82f6",
    lineColor: "#334155",
    secondaryColor: "#f0fdf4",
    secondaryTextColor: "#1e293b",
    secondaryBorderColor: "#10b981",
    tertiaryColor: "#faf5ff",
    tertiaryTextColor: "#1e293b",
    tertiaryBorderColor: "#8b5cf6",
    nodeTextColor: "#1e293b",
    textColor: "#1e293b",
    mainBkg: "#eff6ff",
    nodeBorder: "#3b82f6",
    clusterBkg: "#f8fafc",
    clusterBorder: "#94a3b8",
    edgeLabelBackground: "#ffffff",
    fontFamily: '-apple-system, BlinkMacSystemFont, "Hiragino Sans", "Noto Sans JP", sans-serif',
    fontSize: "14px",
  },
});

// Typesets `$$...$$` in diagram labels. MathJax itself is only loaded once a diagram contains math.
const mermaidPluginsReady = mermaid.registerPlugins([math]);

let mermaidCounter = 0;

/**
 * Rendered Mermaid SVGs keyed by diagram source. The preview recompiles on every
 * keystroke, so re-running mermaid.render() for unchanged diagrams is the main
 * per-keystroke cost in diagram-heavy lectures. Oldest entries are evicted first.
 */
const MERMAID_SVG_CACHE_LIMIT = 64;
const mermaidSvgCache = new Map<string, string>();

function rememberMermaidSvg(code: string, svg: string): void {
  mermaidSvgCache.delete(code);
  mermaidSvgCache.set(code, svg);
  if (mermaidSvgCache.size > MERMAID_SVG_CACHE_LIMIT) {
    const oldest = mermaidSvgCache.keys().next().value;
    if (oldest !== undefined) mermaidSvgCache.delete(oldest);
  }
}

function getOrCreateMermaidSandbox(): HTMLDivElement {
  let sb = document.getElementById("mermaid-render-sandbox") as HTMLDivElement | null;
  if (!sb) {
    sb = document.createElement("div");
    sb.id = "mermaid-render-sandbox";
    sb.style.cssText =
      "position:fixed;top:-9999px;left:-9999px;width:960px;visibility:hidden;pointer-events:none;background:#ffffff;color:#1e293b;font-size:14px;line-height:1.25;letter-spacing:normal;font-family:-apple-system,BlinkMacSystemFont,'Hiragino Sans','Noto Sans JP',sans-serif;";
    document.body.appendChild(sb);
  }
  return sb;
}

export async function renderMathAndDiagrams(
  container: HTMLElement,
  isStale?: () => boolean
): Promise<void> {
  // 1. Render Inline Math
  const inlineMaths = container.querySelectorAll<HTMLElement>(".math-inline");
  inlineMaths.forEach((el) => {
    const tex = resolveMathSource(el.getAttribute("data-math"), el.textContent);
    try {
      katex.render(tex, el, { displayMode: false, throwOnError: false });
    } catch (err) {
      console.warn("KaTeX inline error:", err);
    }
  });

  // 2. Render Display Math
  const displayMaths = container.querySelectorAll<HTMLElement>(".math-display");
  displayMaths.forEach((el) => {
    const tex = resolveMathSource(el.getAttribute("data-math"), el.textContent);
    try {
      katex.render(tex, el, { displayMode: true, throwOnError: false });
    } catch (err) {
      console.warn("KaTeX display error:", err);
    }
  });

  // 3. Render Mermaid Diagrams in an isolated sandbox container so parent 14pt/serif rules don't distort BBox
  const mermaidBlocks = container.querySelectorAll<HTMLElement>(".mermaid-container");
  if (mermaidBlocks.length > 0) {
    const sandbox = getOrCreateMermaidSandbox();
    for (const block of mermaidBlocks) {
      if (isStale?.()) return;
      const code = resolveMermaidSource(
        block.getAttribute("data-mermaid"),
        block.querySelector("pre.mermaid")?.textContent ?? null
      );
      if (!code) continue;
      const cachedSvg = mermaidSvgCache.get(code);
      if (cachedSvg !== undefined) {
        block.innerHTML = cachedSvg;
        continue;
      }
      try {
        mermaidCounter += 1;
        const id = `mermaid-svg-${Date.now()}-${mermaidCounter}`;
        await mermaidPluginsReady;
        const { svg } = await mermaid.render(id, code, sandbox);
        rememberMermaidSvg(code, svg);
        if (isStale?.()) return;
        block.innerHTML = svg;
      } catch (err) {
        if (isStale?.()) return;
        block.innerHTML = `<pre style="color:#ef4444;font-size:12px;">Mermaid Syntax Error:\n${escapeHtml(
          String(err)
        )}</pre>`;
      } finally {
        sandbox.innerHTML = "";
      }
    }
  }
}

function escapeHtml(str: string): string {
  return str
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;");
}
