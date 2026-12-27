/** 画像の Markdown 記法を組み立てる。空白・括弧などを含むファイル名でも画像として認識される形にする */
export function imageMarkdown(path: string, alt?: string): string {
  const name = path.split("/").pop() ?? path;
  const text = (alt ?? name.replace(/\.[^.]+$/, "")).replace(/[\\[\]]|&(?=#?\w+;)/g, "\\$&");
  // 表示するときに別の文字へ戻されないよう、%20 や &amp; のような並びを符号化する
  const encoded = path.replace(/%(?=[0-9a-f]{2})/gi, "%25").replace(/&(?=#?\w+;)/g, "&amp;");
  const target = /[\s()<>\\]/.test(encoded) ? `<${encoded.replace(/[<>\\]/g, "\\$&")}>` : encoded;
  return `![${text}](${target})`;
}
