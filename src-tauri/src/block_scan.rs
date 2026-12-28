//! Markdown を行単位で走査し、各行がコード・HTML コメント・数式ブロックの内側かどうかを判定する。
//!
//! スライドの分割やディレクティブの取り出しなど、Markdown パーサーへ渡す前の処理で使う。
//! `src/block-scan.ts` にも同じ規則の実装があり、カーソル位置とスライド番号の対応に使っている。
//! 規則を変えるときは両方を直すこと。

use std::ops::Range;

/// 行が始まる時点での文脈
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LineKind {
    Text,
    /// コードフェンス（開始・終了行を含む）、字下げのコード、`<pre>` などの中
    Code,
    /// 前の行から続く HTML コメントの内側
    Comment,
    /// `$$` だけの行で囲まれた数式（開始・終了行を含む）
    Math,
}

/// 行頭の引用記号とリスト記号
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Container {
    quotes: usize,
    /// リスト項目の本文が始まる桁（リスト記号がなければ 0）
    indent: usize,
}

/// 字下げの幅（タブは 4 桁単位）と、字下げを除いた残り
fn split_indent(s: &str) -> (usize, &str) {
    let mut width = 0;
    for (i, c) in s.char_indices() {
        match c {
            ' ' => width += 1,
            '\t' => width += 4 - width % 4,
            _ => return (width, &s[i..]),
        }
    }
    (width, "")
}

/// `- ` / `1. ` などのリスト記号の長さ
fn list_marker_len(s: &str) -> Option<usize> {
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    let marker = match digits {
        0 if s.starts_with(['-', '*', '+']) => 1,
        1..=9 if s[digits..].starts_with(['.', ')']) => digits + 1,
        _ => return None,
    };
    s[marker..].starts_with([' ', '\t']).then_some(marker)
}

/// 行頭の引用記号・リスト記号を外し、その内容と残りを返す
fn strip_containers(line: &str) -> (Container, &str) {
    let mut container = Container::default();
    let mut column = 0;
    let mut rest = line;
    loop {
        let (width, body) = split_indent(rest);
        column += width;
        if let Some(after) = body.strip_prefix('>') {
            container = Container {
                quotes: container.quotes + 1,
                indent: 0,
            };
            rest = after.strip_prefix(' ').unwrap_or(after);
            column = 0;
        } else if let Some(len) = list_marker_len(body) {
            rest = &body[len..];
            column += len;
            container.indent = column + split_indent(rest).0;
        } else {
            return (container, body);
        }
    }
}

impl Container {
    /// 行がこの引用・リスト項目の続きなら、引用記号を外した残りを返す
    fn continue_line<'a>(&self, line: &'a str) -> Option<&'a str> {
        let mut rest = line;
        for _ in 0..self.quotes {
            let after = rest.trim_start().strip_prefix('>')?;
            rest = after.strip_prefix(' ').unwrap_or(after);
        }
        let (width, body) = split_indent(rest);
        (body.is_empty() || width >= self.indent).then_some(body)
    }
}

/// CommonMark 準拠のコードフェンス追跡ヘルパー。
/// 4 連バッククォートやチルダによるネスト、引用・リスト項目の先頭から始まるフェンスに対応する
#[derive(Default)]
pub(crate) struct FenceTracker {
    active: Option<(char, usize, Container)>,
}

impl FenceTracker {
    /// 1行を処理し、その行がコードフェンスの内側（開始・終了行を含む）であれば true を返す
    pub(crate) fn process_line(&mut self, line: &str) -> bool {
        if let Some((f_char, f_len, container)) = self.active {
            if let Some(body) = container.continue_line(line) {
                let count = body.chars().take_while(|&c| c == f_char).count();
                if count >= f_len && body[count..].trim().is_empty() {
                    self.active = None;
                }
                return true;
            }
            // 引用やリスト項目が終わると、中のフェンスも終わる
            self.active = None;
        }

        let (container, body) = strip_containers(line);
        let Some(first) = body.chars().next().filter(|c| matches!(c, '`' | '~')) else {
            return false;
        };
        let count = body.chars().take_while(|&c| c == first).count();
        // CommonMark: バッククォートフェンスの info 文字列にはバッククォートを含められない
        if count >= 3 && (first == '~' || !body[count..].contains('`')) {
            self.active = Some((first, count, container));
            return true;
        }
        false
    }
}

/// 中身を Markdown として解釈しない要素（`<pre>` など）
const RAW_TAGS: [&str; 4] = ["pre", "script", "style", "textarea"];
/// 段落の途中でも HTML ブロックを始める要素（CommonMark の type 6）
const HTML_BLOCK_TAGS: &str =
    " address article aside base basefont blockquote body caption center \
    col colgroup dd details dialog dir div dl dt fieldset figcaption figure footer form frame \
    frameset h1 h2 h3 h4 h5 h6 head header hr html iframe legend li link main menu menuitem nav \
    noframes ol optgroup option p param search section summary table tbody td tfoot th thead title \
    tr track ul ";

/// 行頭の HTML タグの (閉じタグか, 小文字の要素名)
fn leading_tag(body: &str) -> Option<(bool, String)> {
    let rest = body.strip_prefix('<')?;
    let (closing, rest) = rest.strip_prefix('/').map_or((false, rest), |r| (true, r));
    let len = rest.bytes().take_while(u8::is_ascii_alphanumeric).count();
    let ends = rest[len..].is_empty() || rest[len..].starts_with([' ', '\t', '>', '/']);
    (len > 0 && ends && rest.as_bytes()[0].is_ascii_alphabetic())
        .then(|| (closing, rest[..len].to_ascii_lowercase()))
}

/// 字下げのコードと HTML ブロックを、前の行までの流れから判定する
#[derive(Default)]
struct FlowTracker {
    /// 開いているリスト項目の、本文が始まる桁
    list_indents: Vec<usize>,
    in_paragraph: bool,
    after_blank: bool,
    in_html: bool,
}

impl FlowTracker {
    /// 字下げのコードの行か。`next` より先に、通常の文の行に対して呼ぶ
    fn is_indented_code(&mut self, line: &str) -> bool {
        let (indent, body) = split_indent(line);
        if body.trim_end().is_empty() || self.in_html {
            return false;
        }
        if self.after_blank {
            while self.list_indents.last().is_some_and(|&i| i > indent) {
                self.list_indents.pop();
            }
        }
        let base = self.list_indents.last().copied().unwrap_or(0);
        !self.in_paragraph && indent >= base + 4
    }

    /// 通常の文の行を読み進める
    fn next(&mut self, line: &str) {
        let (indent, body) = split_indent(line);
        let body = body.trim_end();
        self.after_blank = body.is_empty();
        if body.is_empty() {
            self.in_paragraph = false;
            self.in_html = false;
            return;
        }
        if self.in_html {
            return;
        }
        if list_marker_len(body).is_some() {
            while self.list_indents.last().is_some_and(|&i| i > indent) {
                self.list_indents.pop();
            }
            self.list_indents.push(strip_containers(line).0.indent);
        }
        if let Some((_, tag)) = leading_tag(body) {
            let is_block = HTML_BLOCK_TAGS.contains(&format!(" {tag} "));
            let is_lone_tag =
                body.ends_with('>') && body.matches('<').count() == 1 && !self.in_paragraph;
            if is_block || is_lone_tag {
                self.in_html = true;
                self.in_paragraph = false;
                return;
            }
        }
        let hashes = body.bytes().take_while(|&b| b == b'#').count();
        let is_heading = (1..=6).contains(&hashes)
            && (body.len() == hashes || body[hashes..].starts_with([' ', '\t']));
        let is_rule = body.len() >= 3
            && ["-", "*", "_", "="]
                .iter()
                .any(|c| body.replace([' ', '\t'], "").replace(c, "").is_empty());
        self.in_paragraph = !(is_heading || is_rule || body.starts_with("<!--"));
    }

    /// コードや数式など、段落の続かない行を読み飛ばす
    fn skip(&mut self) {
        self.in_paragraph = false;
        self.after_blank = false;
    }
}

/// HTML コメント 1 つ分の範囲（バイト位置）
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CommentSpan {
    /// `<!--` から `-->` まで
    pub range: Range<usize>,
    /// 中身
    pub body: Range<usize>,
}

pub(crate) struct BlockScan {
    /// `markdown.split('\n')` の各行に対応する
    pub kinds: Vec<LineKind>,
    /// 各行が HTML ブロックの中にあるか（中の Markdown は解釈されない）
    pub in_html: Vec<bool>,
    /// コード・数式の外にある HTML コメント。閉じていないものは文書の終わりまでとする
    pub comments: Vec<CommentSpan>,
}

/// インラインコード（`` `...` ``）の終わりの位置。閉じていなければ `None`
pub(crate) fn inline_code_end(s: &str, start: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let run_at = |at: usize| bytes[at..].iter().take_while(|&&b| b == b'`').count();
    let run = run_at(start);
    let mut i = start + run;
    while i < bytes.len() {
        if bytes[i] != b'`' {
            i += 1;
            continue;
        }
        let close = run_at(i);
        if close == run {
            return Some(i + close);
        }
        i += close;
    }
    None
}

/// `from` 以降で、インラインコードの外にある `<!--` の位置
fn find_comment_open(line: &str, from: usize) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut i = from;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            i = inline_code_end(line, i)
                .unwrap_or_else(|| i + bytes[i..].iter().take_while(|&&b| b == b'`').count());
        } else if bytes[i..].starts_with(b"<!--") {
            return Some(i);
        } else {
            i += 1;
        }
    }
    None
}

/// `$$` で始まる数式ブロックの終わりの行。スライドの区切りや引用・リストの終わりはまたがない
fn math_block_end(lines: &[&str], start: usize) -> Option<usize> {
    let (container, body) = strip_containers(lines[start]);
    if body.trim_end() != "$$" {
        return None;
    }
    for (offset, line) in lines[start + 1..].iter().enumerate() {
        let body = container.continue_line(line)?.trim_end();
        if body == "$$" {
            return Some(start + 1 + offset);
        }
        if body == "---" {
            return None;
        }
    }
    None
}

/// `<pre>` などで始まる行から、閉じタグのある行まで。閉じていなければ（入力の途中など）`None`
fn raw_block_end(lines: &[&str], start: usize) -> Option<usize> {
    let (closing, tag) = leading_tag(lines[start].trim_start())?;
    if closing || !RAW_TAGS.contains(&tag.as_str()) {
        return None;
    }
    let close = format!("</{tag}");
    (start..lines.len()).find(|&i| lines[i].to_ascii_lowercase().contains(&close))
}

pub(crate) fn scan_blocks(markdown: &str) -> BlockScan {
    let lines: Vec<&str> = markdown.split('\n').collect();
    let mut kinds = Vec::with_capacity(lines.len());
    let mut comments = Vec::new();
    let mut in_html = Vec::with_capacity(lines.len());
    let mut fence = FenceTracker::default();
    let mut flow = FlowTracker::default();
    let mut raw_end: Option<usize> = None;
    let mut math_end: Option<usize> = None;
    let mut comment_start: Option<usize> = None;
    let mut unclosed_seen = false;
    let mut line_start = 0;

    for (idx, line) in lines.iter().enumerate() {
        let mut from = 0;
        in_html.push(flow.in_html);
        if let Some(start) = comment_start {
            flow.skip();
            kinds.push(LineKind::Comment);
            let Some(close) = line.find("-->") else {
                line_start += line.len() + 1;
                continue;
            };
            comments.push(CommentSpan {
                range: start..line_start + close + 3,
                body: start + 4..line_start + close,
            });
            comment_start = None;
            from = close + 3;
        } else if math_end.is_some_and(|end| idx <= end) {
            kinds.push(LineKind::Math);
            line_start += line.len() + 1;
            continue;
        } else if raw_end.is_some_and(|end| idx <= end)
            || (fence.active.is_none() && flow.is_indented_code(line))
            || fence.process_line(line)
        {
            flow.skip();
            kinds.push(LineKind::Code);
            line_start += line.len() + 1;
            continue;
        } else if let Some(end) = raw_block_end(&lines, idx) {
            raw_end = Some(end);
            flow.skip();
            kinds.push(LineKind::Code);
            line_start += line.len() + 1;
            continue;
        } else if let Some(end) = math_block_end(&lines, idx) {
            math_end = Some(end);
            flow.skip();
            kinds.push(LineKind::Math);
            line_start += line.len() + 1;
            continue;
        } else {
            flow.next(line);
            kinds.push(LineKind::Text);
        }

        while let Some(open) = find_comment_open(line, from) {
            let start = line_start + open;
            if let Some(len) = line[open + 4..].find("-->") {
                let close = open + 4 + len;
                comments.push(CommentSpan {
                    range: start..line_start + close + 3,
                    body: start + 4..line_start + close,
                });
                from = close + 3;
                continue;
            }
            if markdown[start + 4..].contains("-->") {
                comment_start = Some(start);
            } else if !unclosed_seen {
                // 入力の途中など、閉じていないコメント。以降の行の判定には影響させない
                unclosed_seen = true;
                comments.push(CommentSpan {
                    range: start..markdown.len(),
                    body: start + 4..markdown.len(),
                });
            }
            break;
        }
        line_start += line.len() + 1;
    }

    BlockScan {
        kinds,
        in_html,
        comments,
    }
}

/// 数式ブロックを置き換えたコードフェンスの言語名
pub(crate) const MATH_FENCE_LANG: &str = "lectern-math-display";

/// `$$` だけの行で囲まれた数式をコードフェンスに置き換える。
/// 数式の中の `- b` や `=` だけの行、空行が、リスト・見出し・段落の区切りと解釈されるのを防ぐ。
/// Markdown として解釈されない HTML ブロックの中では、`html` で数式の HTML にする
pub(crate) fn math_blocks_to_fences(markdown: &str, html: impl Fn(&str) -> String) -> String {
    if !markdown.contains("$$") {
        return markdown.to_string();
    }
    const FENCE: &str = "~~~~~~~~~~~~";
    let scan = scan_blocks(markdown);
    let mut opened = false;
    let mut html_math: Option<Vec<&str>> = None;
    let mut out: Vec<String> = Vec::with_capacity(scan.kinds.len());
    for (idx, line) in markdown.split('\n').enumerate() {
        let prefix = (scan.kinds[idx] == LineKind::Math)
            .then(|| line.trim_end().strip_suffix("$$"))
            .flatten()
            .filter(|_| strip_containers(line).1.trim_end() == "$$");
        if let Some(mut tex) = html_math.take() {
            if prefix.is_some() {
                out.push(html(&tex.join("\n")));
            } else {
                tex.push(line);
                html_math = Some(tex);
            }
            continue;
        }
        match prefix {
            Some(_) if !opened && scan.in_html[idx] => {
                html_math = Some(Vec::new());
                continue;
            }
            Some(prefix) if opened => out.push(format!("{prefix}{FENCE}")),
            Some(prefix) => out.push(format!("{prefix}{FENCE} {MATH_FENCE_LANG}")),
            None => {
                out.push(line.to_string());
                continue;
            }
        }
        opened = !opened;
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(md: &str) -> String {
        scan_blocks(md)
            .kinds
            .iter()
            .map(|k| match k {
                LineKind::Text => 'T',
                LineKind::Code => 'C',
                LineKind::Comment => 'H',
                LineKind::Math => 'M',
            })
            .collect()
    }

    #[test]
    fn fences_inside_lists_and_quotes_end_with_their_container() {
        assert_eq!(kinds("1. ```bash\n   ls\n   ```\n2. 次\n---"), "CCCTT");
        assert_eq!(kinds("> ```\n> a\n> ```\n本文"), "CCCT");
        assert_eq!(kinds("> ```\n> a\n本文\n---"), "CCTT");
        assert_eq!(kinds("- ~~~\n  a\n\n  b\n終わり"), "CCCCT");
        assert_eq!(kinds("````md\n```\n---\n````\nx"), "CCCCT");
    }

    #[test]
    fn comments_span_lines_unless_unclosed() {
        assert_eq!(kinds("<!--\n---\n-->\n---"), "THHT");
        assert_eq!(kinds("a <!-- x --> b <!-- y\n--> c\nd"), "THT");
        assert_eq!(kinds("`<!--` コード\n---\n-->"), "TTT");
        assert_eq!(kinds("<!-- 書きかけ\n---\nx"), "TTT");
        let md = "a <!-- x -->\n<!--\ny\n-->";
        let bodies: Vec<&str> = scan_blocks(md)
            .comments
            .iter()
            .map(|c| &md[c.body.clone()])
            .collect();
        assert_eq!(bodies, [" x ", "\ny\n"]);
    }

    #[test]
    fn math_blocks_need_a_closing_line_in_the_same_slide() {
        assert_eq!(kinds("$$\na\n- b\n\n$$\nx"), "MMMMMT");
        assert_eq!(kinds("$$\na\n---\nb\n$$"), "TTTTT");
        assert_eq!(
            math_blocks_to_fences("1. $$\n   a\n   $$\n", str::to_string),
            "1. ~~~~~~~~~~~~ lectern-math-display\n   a\n   ~~~~~~~~~~~~\n"
        );
    }

    #[test]
    fn math_inside_html_becomes_one_line_and_code_is_left_alone() {
        let html = |tex: &str| format!("[{}]", tex.replace('\n', "|"));
        assert_eq!(
            math_blocks_to_fences("<div>\n$$\na\n\nb\n$$\n</div>", html),
            "<div>\n[a||b]\n</div>"
        );
        let code = "x\n\n    $$\n    a\n    $$";
        assert_eq!(math_blocks_to_fences(code, html), code);
    }

    #[test]
    fn indented_code_and_raw_html_are_code() {
        assert_eq!(kinds("a\n\n    b\n    ---\n\n    c\nd"), "TTCCTCT");
        assert_eq!(kinds("a\n    ---"), "TT");
        assert_eq!(kinds("# a\n    b"), "TC");
        assert_eq!(kinds("- a\n\n    b\n\n      c\n\nd\n\n    e"), "TTTTCTTTC");
        assert_eq!(kinds("- a\n    - b\n        - c\n\n          d"), "TTTTT");
        assert_eq!(kinds("<div>\n    <p>\n    ---\n</div>"), "TTTT");
        assert_eq!(kinds("<pre>\na\n\n---\n</pre>\n---"), "CCCCCT");
        assert_eq!(kinds("<pre>\n---\nx"), "TTT");
        assert_eq!(kinds("<presenter>\n---\n</pre>"), "TTT");
    }
}
