/** 画像の Markdown 記法を組み立てる。空白・括弧などを含むファイル名でも画像として認識される形にする */
export function imageMarkdown(path: string, alt?: string): string {
  const name = path.split("/").pop() ?? path;
  const text = (alt ?? name.replace(/\.[^.]+$/, "")).replace(/[\\[\]]/g, "\\$&");
  const target = /[\s()<>\\]/.test(path) ? `<${path.replace(/[<>\\]/g, "\\$&")}>` : path;
  return `![${text}](${target})`;
}
