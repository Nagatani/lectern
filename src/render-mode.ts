/**
 * Reads `mode:` from a Markdown file's YAML frontmatter, mirroring `normalize_frontmatter_mode`
 * in `src-tauri/src/converter.rs`, so a file can declare whether it opens as a document or slides.
 */

export type RenderMode = "document" | "slide";

/** A one-line YAML value without its quotes and trailing `# comment` (see `yaml_scalar` in converter.rs). */
export function yamlScalar(raw: string): string {
  const text = raw.trim();
  const quoted = /^(?:"((?:[^"\\]|\\.)*)"|'((?:[^']|\'\')*)')(?=\s*$|\s+#)/.exec(text);
  if (quoted) {
    return quoted[1] !== undefined
      ? quoted[1].replace(/\\(["\\])/g, "$1")
      : quoted[2].replace(/\'\'/g, "'");
  }
  const bare = /^["']/.test(text) ? text : text.replace(/\s#.*$/, "");
  return bare.trim().replace(/^["']+|["']+$/g, "");
}

export function normalizeModeValue(raw: string): RenderMode | null {
  const v = yamlScalar(raw).trim().toLowerCase();
  if (v === "slide" || v === "slides" || v === "presentation") return "slide";
  if (v === "document" || v === "doc" || v === "handout") return "document";
  return null;
}

/** The frontmatter `mode:` of `markdown`, or `null` when there is no (valid) declaration. */
export function frontmatterMode(markdown: string): RenderMode | null {
  const text = markdown.replace(/\r\n/g, "\n");
  if (!text.startsWith("---\n")) return null;
  const body = text.slice(4);
  const close = body.search(/^---$/m);
  if (close < 0) return null;
  for (const line of body.slice(0, close).split("\n")) {
    // top-level keys only (indented lines belong to nested values / block scalars)
    const m = /^mode\s*:(.*)$/i.exec(line);
    if (m) return normalizeModeValue(m[1]);
  }
  return null;
}
