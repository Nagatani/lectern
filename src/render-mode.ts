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

/** The value of a top-level frontmatter key of `markdown`, or `null` when it is absent. */
function frontmatterValue(markdown: string, key: string): string | null {
  const text = markdown.replace(/\r\n/g, "\n");
  if (!text.startsWith("---\n")) return null;
  const body = text.slice(4);
  const close = body.search(/^---$/m);
  if (close < 0) return null;
  for (const line of body.slice(0, close).split("\n")) {
    // top-level keys only (indented lines belong to nested values / block scalars)
    const m = /^(\w+)\s*:(.*)$/.exec(line);
    if (m && m[1].toLowerCase() === key) return m[2];
  }
  return null;
}

/** The frontmatter `theme:` of `markdown` (a theme id), or `null` when there is no declaration. */
export function frontmatterTheme(markdown: string): string | null {
  const value = frontmatterValue(markdown, "theme");
  return (value !== null && yamlScalar(value).replace(/\.css$/i, "").trim()) || null;
}

/** The frontmatter `mode:` of `markdown`, or `null` when there is no (valid) declaration. */
export function frontmatterMode(markdown: string): RenderMode | null {
  const value = frontmatterValue(markdown, "mode");
  return value === null ? null : normalizeModeValue(value);
}
