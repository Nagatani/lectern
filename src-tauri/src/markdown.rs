//! `pulldown-cmark` + `syntect` による Markdown → HTML 変換。
//! コールアウト・脚注・URL の自動リンク・大きさを指定した画像は、パーサーのイベントを組み替えて作る。

use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;
use std::sync::LazyLock;

use pulldown_cmark::{
    BrokenLink, CodeBlockKind, CowStr, Event, LinkType, Options, Parser, Tag, TagEnd,
};
use regex::Regex;
use syntect::html::highlighted_html_for_string;
use syntect::parsing::{SyntaxReference, SyntaxSet};

use crate::block_scan::{
    inline_code_end, math_blocks_to_fences, scan_blocks, LineKind, MATH_FENCE_LANG,
};
use crate::converter::{escape_html, resolve_image_src, ImageMode};
use crate::slide_layout::keyword_image_html;

pub(crate) struct RenderOptions<'a> {
    pub syntaxes: &'a SyntaxSet,
    pub code_theme: &'a syntect::highlighting::Theme,
    pub base_dir: Option<&'a Path>,
    pub code_copy: bool,
    pub image_mode: ImageMode,
    pub slide_mode: bool,
}

/// 1 つの文書を変換する間の状態。スライドや段組みごとに `render` を呼ぶ
pub(crate) struct MarkdownRenderer<'a> {
    opts: RenderOptions<'a>,
    code_blocks: usize,
    footnotes: usize,
    /// 文書全体のリンク定義（正規化したラベル → URL とタイトル）
    link_defs: HashMap<String, (String, String)>,
    /// 文書全体の脚注の定義（ラベル → 定義の Markdown）
    footnote_defs: Vec<(String, String)>,
    notes: Footnotes,
}

/// まとめて出力するまで集めておく脚注
#[derive(Default)]
struct Footnotes {
    /// 参照された順のラベル
    order: Vec<String>,
    definitions: Vec<(String, Vec<Event<'static>>)>,
}

type Events<'e> = Vec<(Event<'e>, Range<usize>)>;

fn parser_options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_MATH
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_GFM
}

/// リンク定義のラベルは、大文字小文字と空白の違いを無視して照合する
fn normalize_label(label: &str) -> String {
    label
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

impl<'a> MarkdownRenderer<'a> {
    pub(crate) fn new(opts: RenderOptions<'a>) -> Self {
        Self {
            opts,
            code_blocks: 0,
            footnotes: 0,
            link_defs: HashMap::new(),
            footnote_defs: Vec::new(),
            notes: Footnotes::default(),
        }
    }

    /// 文書全体のリンクと脚注の定義を集める
    pub(crate) fn collect_definitions(&mut self, markdown: &str) {
        if !markdown.contains("]:") {
            return;
        }
        let source = math_blocks_to_fences(markdown, display_math_line);
        let parser = Parser::new_ext(&source, parser_options());
        for (label, def) in parser.reference_definitions().iter() {
            let title = def.title.as_deref().unwrap_or("").to_string();
            self.link_defs
                .insert(normalize_label(label), (def.dest.to_string(), title));
        }
        for (event, range) in parser.into_offset_iter() {
            if let Event::Start(Tag::FootnoteDefinition(label)) = event {
                let def = source[range].trim_end().to_string();
                self.footnote_defs.push((label.to_string(), def));
            }
        }
    }

    /// 参照している脚注の定義がほかのスライドにあれば、末尾に補う
    fn with_missing_footnotes(&self, markdown: String) -> String {
        let mut out = markdown;
        for (label, def) in &self.footnote_defs {
            if out.contains(&format!("[^{label}]")) && !out.contains(&format!("[^{label}]:")) {
                out.push_str("\n\n");
                out.push_str(def);
                out.push('\n');
            }
        }
        out
    }

    pub(crate) fn render(&mut self, markdown: &str) -> String {
        let mut html = self.render_part(markdown);
        html.push_str(&self.take_footnotes());
        html
    }

    /// 段組みなど、1 枚の一部を変換する。脚注の定義は `take_footnotes` でまとめて出力する
    pub(crate) fn render_part(&mut self, markdown: &str) -> String {
        let source = separate_callouts_from_html(markdown);
        let source = self.with_missing_footnotes(math_blocks_to_fences(&source, display_math_line));
        let source = fix_inline_marks(&source);

        let link_defs = &self.link_defs;
        let mut lookup = |link: BrokenLink| {
            link_defs
                .get(&normalize_label(&link.reference))
                .map(|(dest, title)| (dest.clone().into(), title.clone().into()))
        };
        let events: Events = merge_text(
            Parser::new_with_broken_link_callback(&source, parser_options(), Some(&mut lookup))
                .into_offset_iter(),
        );
        let events = convert_callouts(events, &source);
        let events = self.convert_blocks(events);
        let events = link_bare_urls(events);
        let events = self.collect_footnotes(events);

        let mut html = String::new();
        pulldown_cmark::html::push_html(&mut html, events.into_iter());
        add_scope_to_table_headers(&html)
    }

    /// 画像・コードブロック・数式・チェックボックスを、最終的な HTML に置き換える
    fn convert_blocks<'e>(&mut self, events: Events<'e>) -> Vec<Event<'e>> {
        let mut out = Vec::with_capacity(events.len());
        let mut events = events.into_iter().map(|(event, _)| event);
        while let Some(event) = events.next() {
            match event {
                Event::Start(Tag::Image {
                    link_type,
                    dest_url,
                    title,
                    id,
                }) => {
                    let mut inner = Vec::new();
                    let mut depth = 1;
                    for event in events.by_ref() {
                        match event {
                            Event::Start(Tag::Image { .. }) => depth += 1,
                            Event::End(TagEnd::Image) => depth -= 1,
                            _ => {}
                        }
                        if depth == 0 {
                            break;
                        }
                        inner.push(event);
                    }
                    // ローカル画像は、出力形式に応じて Data URI または asset URL にする
                    let dest_url =
                        resolve_image_src(&dest_url, self.opts.base_dir, self.opts.image_mode)
                            .map_or(dest_url, CowStr::from);
                    let keyword_html = keyword_image_html(
                        &plain_text(&inner),
                        &dest_url,
                        &title,
                        self.opts.slide_mode,
                    );
                    if let Some(html) = keyword_html {
                        out.push(Event::InlineHtml(html.into()));
                        continue;
                    }
                    out.push(Event::Start(Tag::Image {
                        link_type,
                        dest_url,
                        title,
                        id,
                    }));
                    out.append(&mut inner);
                    out.push(Event::End(TagEnd::Image));
                }
                Event::Start(Tag::CodeBlock(kind)) => {
                    let lang = match &kind {
                        CodeBlockKind::Fenced(info) => info.split_whitespace().next().unwrap_or(""),
                        CodeBlockKind::Indented => "",
                    };
                    let mut code = String::new();
                    for event in events.by_ref() {
                        match event {
                            Event::Text(text) => code.push_str(&text),
                            Event::End(TagEnd::CodeBlock) => break,
                            _ => {}
                        }
                    }
                    out.push(Event::Html(self.code_block_html(lang, &code).into()));
                }
                Event::InlineMath(tex) => {
                    let tex = escape_html(&tex);
                    let html =
                        format!(r#"<span class="math-inline" data-math="{tex}">${tex}$</span>"#);
                    out.push(Event::InlineHtml(html.into()));
                }
                Event::DisplayMath(tex) => {
                    out.push(Event::InlineHtml(display_math_html(&tex).into()));
                }
                Event::TaskListMarker(checked) => {
                    // HTML上でドキュメントを読みながら直接チェックを入れられるよう disabled を付けない
                    let html = if checked {
                        r#"<input type="checkbox" class="task-list-checkbox" aria-label="タスクの完了状態" checked /> "#
                    } else {
                        r#"<input type="checkbox" class="task-list-checkbox" aria-label="タスクの完了状態" /> "#
                    };
                    out.push(Event::InlineHtml(html.into()));
                }
                other => out.push(other),
            }
        }
        out
    }

    fn code_block_html(&mut self, lang: &str, code: &str) -> String {
        if lang == MATH_FENCE_LANG {
            return display_math_html(code);
        }
        if lang.eq_ignore_ascii_case("mermaid") {
            let source = escape_html(code);
            let label = escape_html(&extract_mermaid_accessible_label(code));
            return format!(
                r#"<figure class="mermaid-container" role="figure" aria-label="{label}" data-mermaid="{source}"><pre class="mermaid">{source}</pre></figure>"#
            );
        }

        let unescaped;
        let code = if lang.eq_ignore_ascii_case("markdown") || lang.eq_ignore_ascii_case("md") {
            unescaped = unescape_nested_markdown_fences(code);
            &unescaped
        } else {
            code
        };
        let syntaxes = self.opts.syntaxes;
        let syntax =
            find_syntax(syntaxes, lang).unwrap_or_else(|| syntaxes.find_syntax_plain_text());
        let highlighted = highlighted_html_for_string(code, syntaxes, syntax, self.opts.code_theme)
            .unwrap_or_else(|_| format!("<pre><code>{}</code></pre>", escape_html(code)));
        let label = if lang.is_empty() {
            "TEXT".to_string()
        } else {
            escape_html(&lang.to_uppercase())
        };
        let (copy_button, highlighted) = if self.opts.code_copy {
            self.code_blocks += 1;
            let id = format!("lectern-code-{}", self.code_blocks);
            (
                format!(
                    r#"<span class="code-copy-wrap"><span class="code-copy-status" role="status"></span><button type="button" class="code-copy-btn" command="--copy" commandfor="{id}" aria-label="{label} コードをコピー">コピー</button></span>"#
                ),
                highlighted.replacen("<pre", &format!(r#"<pre id="{id}""#), 1),
            )
        } else {
            (String::new(), highlighted)
        };
        format!(
            r#"<figure class="code-block-wrapper" role="figure" aria-label="コードブロック ({label})"><figcaption class="code-block-header"><span class="code-block-lang">{label}</span>{copy_button}</figcaption>{highlighted}</figure>"#
        )
    }

    /// 脚注の参照に番号を振り、定義を取り分ける
    fn collect_footnotes<'e>(&mut self, events: Vec<Event<'e>>) -> Vec<Event<'e>> {
        let first_id = self.footnotes + 1;
        let notes = &mut self.notes;
        let mut body = Vec::with_capacity(events.len());
        let mut open = false;
        for event in events {
            let event = match event {
                Event::Start(Tag::FootnoteDefinition(label)) => {
                    open = true;
                    notes.definitions.push((label.to_string(), Vec::new()));
                    continue;
                }
                Event::End(TagEnd::FootnoteDefinition) => {
                    open = false;
                    continue;
                }
                Event::FootnoteReference(label) => {
                    let known = notes.order.iter().position(|l| *l == *label);
                    let index = known.unwrap_or_else(|| {
                        notes.order.push(label.to_string());
                        notes.order.len() - 1
                    });
                    let id = first_id + index;
                    let anchor = match known {
                        None => format!(r#" id="footnote-ref-{id}""#),
                        Some(_) => String::new(),
                    };
                    let number = index + 1;
                    Event::InlineHtml(format!(
                        r##"<sup class="footnote-ref"><a href="#footnote-{id}"{anchor} aria-label="脚注 {number}">{number}</a></sup>"##
                    ).into())
                }
                other => other,
            };
            match notes.definitions.last_mut().filter(|_| open) {
                Some((_, definition)) => definition.push(event.into_static()),
                None => body.push(event),
            }
        }
        body
    }

    /// 集めた脚注の一覧の HTML（参照されていない定義は出力しない）
    pub(crate) fn take_footnotes(&mut self) -> String {
        let Footnotes {
            order,
            mut definitions,
        } = std::mem::take(&mut self.notes);
        if order.is_empty() {
            return String::new();
        }
        let first_id = self.footnotes + 1;
        self.footnotes += order.len();

        let mut body = vec![Event::Html(
            "\n<section class=\"footnotes\" role=\"doc-endnotes\" aria-label=\"脚注\"><ol>\n"
                .into(),
        )];
        for (index, label) in order.iter().enumerate() {
            let id = first_id + index;
            let mut note = definitions
                .iter_mut()
                .find(|(l, _)| l == label)
                .map(|(_, events)| std::mem::take(events))
                .unwrap_or_default();
            let back = Event::InlineHtml(
                format!(
                    r##" <a class="footnote-back" href="#footnote-ref-{id}" aria-label="本文に戻る">↩</a>"##
                )
                .into(),
            );
            let at = match note.last() {
                Some(Event::End(TagEnd::Paragraph)) => note.len() - 1,
                _ => note.len(),
            };
            note.insert(at, back);
            body.push(Event::Html(format!("<li id=\"footnote-{id}\">").into()));
            body.append(&mut note);
            body.push(Event::Html("</li>\n".into()));
        }
        body.push(Event::Html("</ol></section>\n".into()));
        let mut html = String::new();
        pulldown_cmark::html::push_html(&mut html, body.into_iter());
        add_scope_to_table_headers(&html)
    }

    /// 参照形式（`![図][label]`）のリンク先
    pub(crate) fn link_dest(&self, label: &str) -> Option<&str> {
        self.link_defs
            .get(&normalize_label(label))
            .map(|(dest, _)| dest.as_str())
    }
}

/// 言語名に対応する構文定義。定義にない別名は、よく使う書き方だけ対応付ける
pub(crate) fn find_syntax<'s>(syntaxes: &'s SyntaxSet, lang: &str) -> Option<&'s SyntaxReference> {
    let lower = lang.to_ascii_lowercase();
    let name = match lower.as_str() {
        "csharp" => "cs",
        "shell" | "zsh" | "console" => "bash",
        "jsx" => "js",
        "docker" => "dockerfile",
        "golang" => "go",
        "fortran" => "f90",
        "pwsh" => "powershell",
        "objective-c" | "objectivec" => "objc",
        _ => lang,
    };
    syntaxes.find_syntax_by_token(name)
}

fn display_math_html(tex: &str) -> String {
    let tex = escape_html(tex);
    format!(r#"<div class="math-display" data-math="{tex}">$${tex}$$</div>"#)
}

/// HTML ブロックを途切れさせないよう、空行を含む数式も 1 行にする
fn display_math_line(tex: &str) -> String {
    display_math_html(tex).replace('\n', "&#10;")
}

fn plain_text(events: &[Event]) -> String {
    let mut out = String::new();
    for event in events {
        match event {
            Event::Text(t) | Event::Code(t) | Event::InlineMath(t) => out.push_str(t),
            Event::SoftBreak | Event::HardBreak => out.push(' '),
            _ => {}
        }
    }
    out
}

/// パーサーが記号の前後で分けた文字列を 1 つにまとめる
fn merge_text<'e>(events: impl Iterator<Item = (Event<'e>, Range<usize>)>) -> Events<'e> {
    let mut out: Events = Vec::new();
    for (event, range) in events {
        if let (Event::Text(next), Some((Event::Text(prev), prev_range))) = (&event, out.last_mut())
        {
            let mut joined = prev.to_string();
            joined.push_str(next);
            *prev = joined.into();
            prev_range.end = range.end;
            continue;
        }
        out.push((event, range));
    }
    out
}

// ---------------------------------------------------------------------------
// コールアウト
// ---------------------------------------------------------------------------

static CALLOUT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\[!(NOTE|TIP|IMPORTANT|WARNING|CAUTION)\]").expect("valid regex")
});

/// 種類ごとの (クラス名, アイコン, 見出し)
fn callout_style(kind: &str) -> (&'static str, &'static str, &'static str) {
    match kind.to_ascii_uppercase().as_str() {
        "TIP" => ("tip", "💡", "TIP / ヒント"),
        "IMPORTANT" => ("important", "🎓", "IMPORTANT / 重要・演習"),
        "WARNING" => ("warning", "⚠️", "WARNING / 注意"),
        "CAUTION" => ("caution", "🛑", "CAUTION / 警告"),
        _ => ("note", "📘", "NOTE / 補足"),
    }
}

/// HTML タグのすぐ下の行から始まるコールアウトの前に空行を補う（HTML の続きとみなされるのを防ぐ）
fn separate_callouts_from_html(markdown: &str) -> String {
    static LINE_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^\s*>\s*\[!(NOTE|TIP|IMPORTANT|WARNING|CAUTION)\]").expect("valid regex")
    });
    if !markdown.contains("[!") {
        return markdown.to_string();
    }
    let mut out = String::with_capacity(markdown.len());
    let mut after_html = false;
    for (idx, (line, kind)) in markdown
        .split('\n')
        .zip(scan_blocks(markdown).kinds)
        .enumerate()
    {
        if idx > 0 {
            out.push('\n');
        }
        if after_html && kind == LineKind::Text && LINE_RE.is_match(line) {
            out.push('\n');
        }
        out.push_str(line);
        after_html = kind == LineKind::Text && line.trim_start().starts_with('<');
    }
    out
}

/// GitHub スタイルのコールアウト (`> [!NOTE]` など) を枠付きのブロックにする。
/// 種類と同じ行に続けて書いた文は、見出しとして使う
fn convert_callouts<'e>(events: Events<'e>, source: &str) -> Events<'e> {
    let mut out: Events = Vec::with_capacity(events.len());
    let mut callout_stack = Vec::new();
    let mut events = events.into_iter().peekable();
    while let Some((event, range)) = events.next() {
        match event {
            Event::End(TagEnd::BlockQuote(kind)) => {
                let event = if callout_stack.pop().unwrap_or(false) {
                    Event::Html("</aside>\n".into())
                } else {
                    Event::End(TagEnd::BlockQuote(kind))
                };
                out.push((event, range));
            }
            Event::Start(Tag::BlockQuote(Some(kind))) => {
                // 種類だけの行は、パーサーが認識して取り除いている
                callout_stack.push(true);
                let name = format!("{kind:?}");
                push_callout_start(&mut out, &name, Vec::new(), &range);
            }
            Event::Start(Tag::BlockQuote(None)) => {
                let tag = match events.peek() {
                    Some((Event::Start(Tag::Paragraph), p)) => {
                        CALLOUT_RE.captures(&source[p.start..])
                    }
                    _ => None,
                };
                let Some(tag) = tag else {
                    callout_stack.push(false);
                    out.push((Event::Start(Tag::BlockQuote(None)), range));
                    continue;
                };
                callout_stack.push(true);
                let paragraph = events.next().expect("peeked");
                let tag_end = paragraph.1.start + tag[0].len();

                let mut title: Events = Vec::new();
                let mut paragraph_continues = false;
                for (event, range) in events.by_ref() {
                    match event {
                        Event::End(TagEnd::Paragraph) => break,
                        Event::SoftBreak | Event::HardBreak => {
                            paragraph_continues = true;
                            break;
                        }
                        _ if range.end <= tag_end => {}
                        Event::Text(text) if range.start < tag_end => {
                            let rest = text.get(tag_end - range.start..).unwrap_or("").trim_start();
                            title.push((Event::Text(rest.to_string().into()), range));
                        }
                        event => title.push((event, range)),
                    }
                }
                push_callout_start(&mut out, &tag[1], title, &range);
                if paragraph_continues {
                    out.push(paragraph);
                }
            }
            event => out.push((event, range)),
        }
    }
    out
}

fn push_callout_start<'e>(out: &mut Events<'e>, kind: &str, title: Events<'e>, at: &Range<usize>) {
    let (class, icon, label) = callout_style(kind);
    let html = |s: String| (Event::Html(s.into()), at.clone());
    out.push(html(format!(
        "<aside class=\"callout callout-{class}\" aria-label=\"{label}\"><div class=\"callout-title\"><span aria-hidden=\"true\">{icon}</span> "
    )));
    let is_blank = title
        .iter()
        .all(|(event, _)| matches!(event, Event::Text(t) if t.trim().is_empty()));
    if is_blank {
        out.push(html(label.to_string()));
    } else {
        out.push(html("<span>".to_string()));
        out.extend(title);
        out.push(html("</span>".to_string()));
    }
    out.push(html("</div>\n".to_string()));
}

// ---------------------------------------------------------------------------
// URL の自動リンク
// ---------------------------------------------------------------------------

/// 日本語の文に続けて書いた URL を正しく切り出せるよう、ASCII の文字だけを対象にする
static BARE_URL_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"https?://[!-~&&[^<>"`|\\^{}]]+"#).expect("valid regex"));

/// 文末の句読点と、対応する開き括弧のない閉じ括弧を URL から除いた長さ
fn trimmed_url_len(url: &str) -> usize {
    let mut len = url.len();
    while let Some(last) = url[..len].chars().next_back() {
        let head = &url[..len];
        let unbalanced = |open: char, close: char| {
            last == close && head.matches(close).count() > head.matches(open).count()
        };
        if ".,:;!?'*_~".contains(last) || unbalanced('(', ')') || unbalanced('[', ']') {
            len -= last.len_utf8();
        } else {
            break;
        }
    }
    len
}

fn link_bare_urls(events: Vec<Event>) -> Vec<Event> {
    let mut out = Vec::with_capacity(events.len());
    let mut link_depth = 0_usize;
    for event in events {
        match &event {
            Event::Start(Tag::Link { .. } | Tag::Image { .. }) => link_depth += 1,
            Event::End(TagEnd::Link | TagEnd::Image) => link_depth = link_depth.saturating_sub(1),
            Event::InlineHtml(html) | Event::Html(html) => {
                let tag = html.trim_start().to_ascii_lowercase();
                if tag.starts_with("<a ") && !tag.contains("</a>") {
                    link_depth += 1;
                } else if tag.starts_with("</a>") {
                    link_depth = link_depth.saturating_sub(1);
                }
            }
            Event::Text(text) if link_depth == 0 && text.contains("://") => {
                push_linked_text(&mut out, text);
                continue;
            }
            _ => {}
        }
        out.push(event);
    }
    out
}

fn push_linked_text(out: &mut Vec<Event>, text: &str) {
    let mut copied = 0;
    for found in BARE_URL_RE.find_iter(text) {
        let glued = text[..found.start()].ends_with(|c: char| c.is_ascii_alphanumeric());
        let url = &found.as_str()[..trimmed_url_len(found.as_str())];
        if glued || url.ends_with('/') && url.ends_with("://") {
            continue;
        }
        if copied < found.start() {
            out.push(Event::Text(text[copied..found.start()].to_string().into()));
        }
        out.push(Event::Start(Tag::Link {
            link_type: LinkType::Autolink,
            dest_url: url.to_string().into(),
            title: "".into(),
            id: "".into(),
        }));
        out.push(Event::Text(url.to_string().into()));
        out.push(Event::End(TagEnd::Link));
        copied = found.start() + url.len();
    }
    if copied < text.len() {
        out.push(Event::Text(text[copied..].to_string().into()));
    }
}

// ---------------------------------------------------------------------------
// 強調と金額の表記の補正
// ---------------------------------------------------------------------------

/// パーサーが句読点・記号として扱う文字か（Unicode の P / S 分類の近似）
fn is_punct_or_symbol(c: char) -> bool {
    c.is_ascii_punctuation()
        || !(c.is_ascii()
            || c.is_alphanumeric()
            || c.is_whitespace()
            || c.is_control()
            // 結合文字・異体字セレクターなどの、前の文字に付くもの
            || matches!(
                c,
                '\u{0300}'..='\u{036F}'
                    | '\u{3099}'..='\u{309A}'
                    | '\u{20D0}'..='\u{20FF}'
                    | '\u{FE00}'..='\u{FE0F}'
                    | '\u{E0100}'..='\u{E01EF}'
            ))
}

/// パーサーに渡す前に、行の中の記法を補正する。コードブロックには干渉しない。
///
/// - `$100と$200` のような金額の `$` は、数式とみなさない
/// - CommonMark の flanking delimiter 規約により、日本語文中で前後にスペースがない
///   `**...**` / `*...*` / `~~...~~`（例: `これは**「重要」**です`, `**C++**の解説`）が
///   強調にならない問題を解消する
fn fix_inline_marks(markdown: &str) -> String {
    if !markdown.contains(['*', '~', '$']) {
        return markdown.to_string();
    }
    let (code_ranges, protected) = unfixable_ranges(markdown);

    let mut out = String::with_capacity(markdown.len());
    let mut offset = 0;
    let mut next_code = 0;
    let mut next_protected = 0;
    for line in markdown.split_inclusive('\n') {
        let (body, newline) = match line.strip_suffix('\n') {
            Some(body) => (body, "\n"),
            None => (line, ""),
        };
        let end = offset + body.len();
        while code_ranges.get(next_code).is_some_and(|r| r.end <= offset) {
            next_code += 1;
        }
        let in_code = code_ranges
            .get(next_code)
            .is_some_and(|r| r.start < end.max(offset + 1));
        if in_code {
            out.push_str(body);
        } else {
            // 書き換えてはいけない部分を 1 文字の目印に置き換えておき、補正の後で戻す
            let mut masked = String::with_capacity(body.len());
            let mut kept: Vec<&str> = Vec::new();
            let mut copied = offset;
            while let Some(range) = protected.get(next_protected).filter(|r| r.start < end) {
                let (from, to) = (range.start.max(copied), range.end.min(end));
                if from < to {
                    masked.push_str(&markdown[copied..from]);
                    masked.push(PROTECTED_MARK);
                    kept.push(&markdown[from..to]);
                    copied = to;
                }
                if range.end > end {
                    break;
                }
                next_protected += 1;
            }
            masked.push_str(&markdown[copied..end]);

            let mut fixed = escape_currency_dollars(&masked);
            for (delim, run, open, close) in [
                ('*', 3, "<strong><em>", "</em></strong>"),
                ('*', 2, "<strong>", "</strong>"),
                ('*', 1, "<em>", "</em>"),
                ('~', 2, "<del>", "</del>"),
            ] {
                fixed = fix_cjk_delim_in_line(&fixed, delim, run, open, close);
            }
            let mut parts = fixed.split(PROTECTED_MARK);
            out.push_str(parts.next().unwrap_or(""));
            for (part, original) in parts.zip(kept) {
                out.push_str(original);
                out.push_str(part);
            }
        }
        out.push_str(newline);
        offset += line.len();
    }
    out
}

/// 書き換えない部分の目印。私用領域の文字なので、強調の判定では記号として扱われる
const PROTECTED_MARK: char = '\u{F8F0}';

/// コードブロックの範囲と、行の中で書き換えてはいけない範囲（画像・リンク先・HTML タグ）
fn unfixable_ranges(markdown: &str) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    let mut code = Vec::new();
    let mut protected: Vec<Range<usize>> = Vec::new();
    let has_mark = markdown.contains(PROTECTED_MARK);
    // 開いているリンクの、文字列が終わる位置
    let mut link_text_ends: Vec<usize> = Vec::new();
    for (event, range) in Parser::new_ext(markdown, parser_options()).into_offset_iter() {
        match event {
            Event::Start(Tag::CodeBlock(_)) => code.push(range),
            Event::Start(Tag::Link { link_type, .. }) => {
                let is_autolink = matches!(link_type, LinkType::Autolink | LinkType::Email);
                link_text_ends.push(if is_autolink {
                    range.start
                } else {
                    range.start + 1
                });
            }
            Event::End(TagEnd::Link) => {
                if let Some(text_end) = link_text_ends.pop() {
                    protected.push(text_end..range.end);
                    if let Some(outer) = link_text_ends.last_mut() {
                        *outer = range.end;
                    }
                }
            }
            Event::Start(Tag::Image { .. }) | Event::InlineHtml(_) => {
                if let Some(text_end) = link_text_ends.last_mut() {
                    *text_end = range.end;
                }
                protected.push(range);
            }
            Event::Html(html) => {
                for tag in HTML_TAG_RE.find_iter(&html) {
                    protected.push(range.start + tag.start()..range.start + tag.end());
                }
            }
            _ => {
                if let Some(text_end) = link_text_ends.last_mut() {
                    if markdown.as_bytes().get(*text_end.max(&mut 1) - 1) != Some(&b'<') {
                        *text_end = (*text_end).max(range.end);
                    }
                }
            }
        }
    }
    if has_mark {
        protected.clear();
    }
    protected.sort_by_key(|r| r.start);
    (code, protected)
}

static HTML_TAG_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"</?[A-Za-z][^<>]*>").expect("valid regex"));

/// `start` から始まるインラインコードまたは数式の終わりの位置
fn protected_span_end(line: &str, start: usize) -> Option<usize> {
    match line.as_bytes()[start] {
        b'`' => inline_code_end(line, start),
        b'$' => math_span_end(line, start),
        _ => None,
    }
}

fn run_len(bytes: &[u8], at: usize) -> usize {
    bytes[at..].iter().take_while(|&&b| b == bytes[at]).count()
}

/// `$...$` / `$$...$$` の終わりの位置
fn math_span_end(line: &str, start: usize) -> Option<usize> {
    let bytes = line.as_bytes();
    let run = run_len(bytes, start);
    let mut i = start + run;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'$' => {
                let close = run_len(bytes, i);
                if close == run {
                    return Some(i + close);
                }
                i += close;
            }
            _ => i += 1,
        }
    }
    None
}

/// `$` の直後が数字で、次の `$` までが式に見えなければ金額とみなす
fn is_currency(line: &str, start: usize) -> bool {
    let rest = &line[start + 1..];
    if !rest.starts_with(|c: char| c.is_ascii_digit()) {
        return false;
    }
    let Some(end) = math_span_end(line, start) else {
        return false;
    };
    let tex = &line[start + 1..end - 1];
    let has_prose = !tex.contains("\\text")
        && tex
            .chars()
            .any(|c| !c.is_ascii() && (c.is_alphabetic() || is_punct_or_symbol(c)));
    has_prose || tex.ends_with([' ', '\t']) || line[end..].starts_with(|c: char| c.is_ascii_digit())
}

fn escape_currency_dollars(line: &str) -> String {
    if !line.contains('$') {
        return line.to_string();
    }
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len() + 4);
    let mut copied = 0;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'`' => i = inline_code_end(line, i).unwrap_or_else(|| i + run_len(bytes, i)),
            b'$' => {
                let run = run_len(bytes, i);
                if run == 1 && is_currency(line, i) {
                    out.push_str(&line[copied..i]);
                    out.push('\\');
                    copied = i;
                    i += 1;
                } else {
                    i = math_span_end(line, i).unwrap_or(i + run);
                }
            }
            _ => i += 1,
        }
    }
    out.push_str(&line[copied..]);
    out
}

/// `delim` がちょうど `run` 個続く強調のうち、前後の記号のためにパーサーが認識しないものを HTML タグにする
fn fix_cjk_delim_in_line(line: &str, delim: char, run: usize, open: &str, close: &str) -> String {
    let marker = delim.to_string().repeat(run);
    if !line.contains(&marker) {
        return line.to_string();
    }
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut copied = 0;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'`' | b'$' => {
                i = protected_span_end(line, i).unwrap_or_else(|| i + run_len(bytes, i));
            }
            b if b == delim as u8 => {
                let count = run_len(bytes, i);
                let inner_start = i + count;
                if count != run {
                    i = inner_start;
                    continue;
                }
                let Some(inner_end) = find_closing_delim(line, inner_start, delim, run) else {
                    i = inner_start;
                    continue;
                };
                let after_end = inner_end + run;
                let inner = &line[inner_start..inner_end];
                let before = line[..i].chars().next_back();
                let after = line[after_end..].chars().next();
                let blocked = |inside: Option<char>, outside: Option<char>| {
                    inside.is_some_and(is_punct_or_symbol)
                        && outside.is_some_and(|c| {
                            !c.is_whitespace()
                                && !is_punct_or_symbol(c)
                                // `5*(3)*2` のような式を斜体にしない
                                && (run > 1 || !c.is_ascii())
                        })
                };
                if blocked(inner.chars().next(), before)
                    || blocked(inner.chars().next_back(), after)
                {
                    out.push_str(&line[copied..i]);
                    out.push_str(open);
                    out.push_str(inner);
                    out.push_str(close);
                    copied = after_end;
                }
                i = after_end;
            }
            _ => i += 1,
        }
    }
    out.push_str(&line[copied..]);
    out
}

fn find_closing_delim(line: &str, start: usize, delim: char, run: usize) -> Option<usize> {
    let bytes = line.as_bytes();
    // 開き直後が空白なら強調ではない
    if line[start..].chars().next().is_none_or(char::is_whitespace) {
        return None;
    }
    let mut i = start;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'`' | b'$' => {
                i = protected_span_end(line, i).unwrap_or_else(|| i + run_len(bytes, i));
            }
            b if b == delim as u8 => {
                let count = run_len(bytes, i);
                if count == run && !line[..i].ends_with(char::is_whitespace) {
                    return Some(i);
                }
                i += count;
            }
            _ => i += 1,
        }
    }
    None
}

// ---------------------------------------------------------------------------
// そのほかの補助
// ---------------------------------------------------------------------------

/// `markdown` / `md` コードブロック内で、ネスト表現のためにバックスラッシュで
/// エスケープされたフェンス記号（例: `\`\`\`rust`, `\`\`\``, `\```rust`, `\~~~`）を
/// 通常のフェンス記号（```` ```rust ````, ```` ``` ````, `~~~`）に復元する
fn unescape_nested_markdown_fences(code: &str) -> String {
    let mut out = String::with_capacity(code.len());
    for chunk in code.split_inclusive('\n') {
        let (line_body, newline) = if let Some(stripped) = chunk.strip_suffix('\n') {
            (stripped, "\n")
        } else {
            (chunk, "")
        };
        let indent_len = line_body.len() - line_body.trim_start().len();
        let indent = &line_body[..indent_len];
        let rest = &line_body[indent_len..];

        if let Some(after) = rest.strip_prefix(r"\`\`\`") {
            out.push_str(indent);
            out.push_str("```");
            out.push_str(after);
        } else if let Some(after) = rest.strip_prefix(r"\```") {
            out.push_str(indent);
            out.push_str("```");
            out.push_str(after);
        } else if let Some(after) = rest.strip_prefix(r"\~\~\~") {
            out.push_str(indent);
            out.push_str("~~~");
            out.push_str(after);
        } else if let Some(after) = rest.strip_prefix(r"\~~~") {
            out.push_str(indent);
            out.push_str("~~~");
            out.push_str(after);
        } else {
            out.push_str(line_body);
        }
        out.push_str(newline);
    }
    out
}

/// Mermaid コード内のアクセシビリティ用タイトル (`accTitle: ...` または `%% title: ...`) を抽出する
fn extract_mermaid_accessible_label(mermaid_src: &str) -> String {
    for line in mermaid_src.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("accTitle:") {
            let title = rest.trim();
            if !title.is_empty() {
                return title.to_string();
            }
        }
        if let Some(rest) = trimmed.strip_prefix("%%") {
            let inner = rest.trim();
            if let Some(title) = inner
                .strip_prefix("title:")
                .or_else(|| inner.strip_prefix("Title:"))
                .or_else(|| inner.strip_prefix("alt:"))
                .or_else(|| inner.strip_prefix("Alt:"))
            {
                let clean = title.trim();
                if !clean.is_empty() {
                    return clean.to_string();
                }
            }
        }
    }
    "Mermaid図表".to_string()
}

/// `<thead>` 内の `<th>` に `scope="col"` を自動付与して、スクリーンリーダーの表読み上げを改善する
fn add_scope_to_table_headers(html: &str) -> String {
    if !html.contains("<thead>") {
        return html.to_string();
    }
    let mut out = String::with_capacity(html.len() + 64);
    let mut rest = html;
    while let Some(head_start) = rest.find("<thead>") {
        out.push_str(&rest[..head_start]);
        let after_start = &rest[head_start..];
        if let Some(head_end_rel) = after_start.find("</thead>") {
            let thead_block = &after_start[..head_end_rel + "</thead>".len()];
            let enhanced = thead_block
                .replace("<th ", r#"<th scope="col" "#)
                .replace("<th>", r#"<th scope="col">"#);
            out.push_str(&enhanced);
            rest = &after_start[head_end_rel + "</thead>".len()..];
        } else {
            out.push_str(after_start);
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use crate::converter::compile_lecture_markdown;

    fn doc(md: &str) -> String {
        compile_lecture_markdown(md, "document").html
    }

    #[test]
    fn callout_text_on_the_tag_line_becomes_the_title() {
        let html = doc("> [!NOTE] 一行だけの`補足`\n\n> [!TIP] 見出しの文\n> **本文**\n");
        assert!(
            html.contains("<span>一行だけの<code>補足</code></span></div>\n</aside>"),
            "{html}"
        );
        assert!(
            html.contains("<span>見出しの文</span></div>\n<p><strong>本文</strong></p>\n</aside>"),
            "{html}"
        );
    }

    #[test]
    fn callouts_accept_any_case_nesting_and_lists() {
        let html = doc("> [!caution]\n> 注意\n\n> [!note]\n> 外\n>\n> > [!TIP]\n> > 内\n\n1. 手順\n\n   > [!TIP]\n   > ヒント\n\n2. 次\n");
        assert!(html.contains("callout-caution"));
        assert_eq!(html.matches("callout-tip").count(), 2);
        assert_eq!(html.matches("<ol").count(), 1, "{html}");
        assert!(!html.contains("[!"), "{html}");
        assert!(
            html.contains("<p>外</p>\n<aside class=\"callout callout-tip\""),
            "{html}"
        );
        // 通常の引用と、HTML のすぐ下のコールアウト
        assert!(doc("> 引用\n").contains("<blockquote>"));
        assert!(doc("<div>\n> [!NOTE]\n> x\n</div>\n").contains("callout-note"));
    }

    #[test]
    fn display_math_survives_markdown_syntax_inside() {
        let html =
            doc("$$\nf(x) = a\n- b\n+ c\n$$\n\n$$\na\n=\n\nb < c\n$$\n\n- 項目\n  $$\n  x\n  $$\n");
        assert_eq!(html.matches(r#"class="math-display""#).count(), 3, "{html}");
        assert!(html.contains("$$f(x) = a\n- b\n+ c\n$$"), "{html}");
        assert!(html.contains("b &lt; c"));
        assert!(!html.contains("<h1") && !html.contains("<h2"));
    }

    #[test]
    fn prices_are_not_math() {
        assert!(doc("価格は$100と$200です。").contains("価格は$100と$200です。"));
        assert!(doc("**$100**と**$200**").contains("<strong>$100</strong>と<strong>$200</strong>"));
        assert!(doc("$x^2$ と $100と$200").contains("math-inline"));
        assert!(doc("`$1と$2`").contains("<code>$1と$2</code>"));
    }

    #[test]
    fn emphasis_next_to_symbols_and_cjk_brackets() {
        let html = doc("**100℃**です\n\n値は**→増加**です\n\n**★重要★**です\n\n***「強調」***です\n\nこれは*「斜体」*です\n\n5*(3)*2\n");
        for expected in [
            "<strong>100℃</strong>です",
            "<strong>→増加</strong>",
            "<strong>★重要★</strong>",
            "<strong><em>「強調」</em></strong>",
            "<em>「斜体」</em>",
            "5*(3)*2",
        ] {
            assert!(html.contains(expected), "{expected}: {html}");
        }
        let code = doc("> ```\n> x = a**(b)**c\n> ```\n\n説明\n\n    x = a**(b)**c\n");
        assert!(!code.contains("strong"), "{code}");
    }

    #[test]
    fn sized_images_do_not_swallow_the_next_line() {
        let html = doc("![w:400 構成図](images/x(1).png)\n*図1*\n\n![w:400](a.png)\n- 項目\n");
        assert!(
            html.contains(r#"<img src="images/x(1).png" alt="構成図" style="width:400px"#),
            "{html}"
        );
        assert!(html.contains("<em>図1</em>"), "{html}");
        assert!(html.contains("<li>項目</li>"), "{html}");
    }

    #[test]
    fn footnotes_and_bare_urls() {
        let html = doc("本文[^1]と[^b]、再び[^1]。https://example.com/a_b(c)を参照（https://example.com/x.）\n\n[^b]: 二\n[^1]: 一\n[^z]: 未使用\n");
        assert!(
            html.contains(r##"<a href="#footnote-1" id="footnote-ref-1""##),
            "{html}"
        );
        assert!(html.contains("<li id=\"footnote-1\">\n<p>一 "), "{html}");
        assert!(html.contains("<li id=\"footnote-2\">\n<p>二 "), "{html}");
        assert!(!html.contains("未使用"));
        assert!(
            html.contains(r#"<a href="https://example.com/a_b(c)">"#),
            "{html}"
        );
        assert!(
            html.contains(r#"<a href="https://example.com/x">"#),
            "{html}"
        );
        let linked = doc("[https://a.example](https://b.example) <a href=\"x\">https://c.example</a> `https://d.example`");
        assert_eq!(linked.matches("<a ").count(), 2, "{linked}");
    }

    #[test]
    fn slides_share_definitions_and_ignore_separators_in_blocks() {
        let html = compile_lecture_markdown(
            "# A\n\n[公式][o] 注[^1]\n\n<!--\n---\n# 使わない\n---\n-->\n\n> [!NOTE]\n> 上\n>\n> ---\n>\n> 下\n\n---\n\n# B\n\n注[^2]\n\n<!--\nnote:\n前半\n---\n後半\n-->\n\n[o]: https://example.com\n[^1]: 一\n[^2]: 二\n",
            "slide",
        );
        assert_eq!(html.slide_count, 2);
        let html = html.html;
        assert!(
            html.contains(r#"<a href="https://example.com">公式</a>"#),
            "{html}"
        );
        assert!(html.contains("<li id=\"footnote-1\">\n<p>一"), "{html}");
        assert!(html.contains("<li id=\"footnote-2\">\n<p>二"), "{html}");
        assert!(
            html.contains("data-speaker-note=\"前半\n---\n後半\""),
            "{html}"
        );
        assert!(html.contains("<hr"), "{html}");
    }

    #[test]
    fn document_html_has_no_speaker_notes() {
        assert!(!doc("# 演習\n\n<!-- note: 解答は42 -->\n本文").contains("42"));
    }

    #[test]
    fn frontmatter_values_drop_trailing_comments() {
        let r = compile_lecture_markdown(
            "---\ntitle: \"第1回 #1\" # 仮題\ntheme: midnight  # 暗い\nmode: slide # 投影用\nauthor: C# 入門\ncourse: 'It''s'\n---\n\nx",
            "document",
        );
        assert_eq!(r.title, "第1回 #1");
        assert_eq!(r.theme.as_deref(), Some("midnight"));
        assert_eq!(r.mode.as_deref(), Some("slide"));
        assert_eq!(r.author, "C# 入門");
        assert_eq!(r.course, "It's");
    }

    #[test]
    fn currency_and_math_can_share_a_paragraph() {
        let count = |md: &str| doc(md).matches("math-inline").count();
        assert_eq!(count("入力は$10、出力は$30で、変数$x$を使う。"), 1);
        assert_eq!(count("$x$1と$y$を足す。"), 2);
        assert_eq!(count("$100と$200"), 0);
        assert_eq!(count("$5$ と $2x + 3$ と $30\\text{度}$"), 3);
    }

    #[test]
    fn emphasis_repair_leaves_urls_and_attributes_alone() {
        let html =
            doc("![これは**「図」**です](a.png) [資料**「z」**よ](https://e.com/**「x」**y)");
        assert!(html.contains("alt=\"これは**「図」**です\""), "{html}");
        assert!(html.contains("資料<strong>「z」</strong>よ</a>"), "{html}");
        assert_eq!(html.matches("<strong>").count(), 1);
        let html = doc("<span title=\"a**「x」**y\">a**「b」**c</span> **[「l」](u)**です");
        assert_eq!(html.matches("<strong>").count(), 2, "{html}");
        assert!(html.contains("title=\"a**「x」**y\""), "{html}");
    }
}
