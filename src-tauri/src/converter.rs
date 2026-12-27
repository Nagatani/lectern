use base64::Engine;
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Instant;
use syntect::highlighting::ThemeSet;
use syntect::html::highlighted_html_for_string;
use syntect::parsing::SyntaxSet;

use crate::heading_ids::assign_heading_ids;
use crate::slide_layout::{
    background_section_attrs, column_template, cover_background, cover_color_attrs, cover_variant,
    extract_background, extract_directives, render_background, render_cover_body,
    rewrite_image_keywords, split_columns, CoverOptions, CoverText, DirectiveState,
    SlideDirectives,
};
use crate::themes::{code_theme_for_theme, code_theme_from_css, CodeTheme};

/// ビルド時に `.woff2` フォントまで Base64 インライン化された完全自己完結の KaTeX CSS
const INLINED_KATEX_CSS: &str = include_str!(concat!(env!("OUT_DIR"), "/katex_standalone.css"));

/// syntect の構文定義・配色テーマは読み込みに数十 ms かかるため、プロセス内で 1 回だけ初期化して使い回す
/// （プレビューは入力のたびに再コンパイルされるので、毎回ロードすると体感速度に直結する）
static SYNTAX_SET: LazyLock<SyntaxSet> = LazyLock::new(SyntaxSet::load_defaults_newlines);
static THEME_SET: LazyLock<ThemeSet> = LazyLock::new(ThemeSet::load_defaults);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompileResult {
    pub html: String,
    pub slide_count: usize,
    pub course: String,
    pub title: String,
    pub description: String,
    pub author: String,
    pub date: String,
    pub theme: Option<String>,
    /// フロントマターの `mode:`（"document" / "slide"、未指定なら None）
    pub mode: Option<String>,
    /// 見つからなかったローカル画像の参照（`src` に書かれたままの値、重複なし）
    pub missing_images: Vec<String>,
    pub elapsed_ms: u128,
}

#[derive(Debug, Clone)]
pub struct FrontMatter {
    pub course: String,
    pub title: String,
    pub subtitle: String,
    pub description: String,
    pub author: String,
    pub date: String,
    pub lang: String,
    pub toc: bool,
    pub code_copy: bool,
    pub theme: Option<String>,
    pub mode: Option<String>,
    /// スライド形式の表紙デザイン（`coverImage` など）
    pub(crate) cover: CoverOptions,
}

impl Default for FrontMatter {
    fn default() -> Self {
        Self {
            course: String::new(),
            title: String::new(),
            subtitle: String::new(),
            description: String::new(),
            author: String::new(),
            date: String::new(),
            lang: String::new(),
            toc: true,
            code_copy: true,
            theme: None,
            mode: None,
            cover: CoverOptions::default(),
        }
    }
}

/// 見出しの比較用に、空白・区切り記号・Markdown の強調記号を取り除く
fn normalize_title_for_compare(text: &str) -> String {
    const IGNORED: &str = ":：・･-‐–—―|｜/／,，、.。「」『』()（）[]［］【】*_`~";
    text.chars()
        .filter(|c| !c.is_whitespace() && !IGNORED.contains(*c))
        .flat_map(char::to_lowercase)
        .collect()
}

/// 本文の最初のブロックが、フロントマターの `title` と同じ内容の H1 ならその行を取り除き、
/// 残りの本文と取り除いた行を返す。
/// 比較では空白・区切り記号（`：` `・` `-` など）の違いを無視する
fn strip_duplicate_title_heading(body: &str, title: &str) -> (String, Option<String>) {
    let wanted = normalize_title_for_compare(title);
    if wanted.is_empty() {
        return (body.to_string(), None);
    }
    let mut offset = 0;
    for line in body.split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            offset += line.len();
            continue;
        }
        let Some(rest) = trimmed.strip_prefix('#') else {
            break;
        };
        if !rest.starts_with([' ', '\t']) {
            break; // "##" 以下の見出しや "#tag" は対象外
        }
        let heading = rest.trim().trim_end_matches('#').trim();
        if normalize_title_for_compare(heading) == wanted {
            let mut out = String::with_capacity(body.len());
            out.push_str(&body[..offset]);
            out.push_str(&body[offset + line.len()..]);
            return (out, Some(line.to_string()));
        }
        break;
    }
    (body.to_string(), None)
}

/// `mode:` の値を "document" / "slide" に正規化する（不明な値は None）
fn normalize_frontmatter_mode(val: &str) -> Option<String> {
    match val.trim().to_ascii_lowercase().as_str() {
        "slide" | "slides" | "presentation" => Some("slide".to_string()),
        "document" | "doc" | "handout" => Some("document".to_string()),
        _ => None,
    }
}

/// フロントマターの `mode:`（"document" / "slide"）を返す
pub fn frontmatter_mode(markdown: &str) -> Option<String> {
    parse_frontmatter(markdown).0.mode
}

fn parse_frontmatter_bool(val: &str, default: bool) -> bool {
    match val.trim().to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => true,
        "false" | "no" | "off" | "0" => false,
        _ => default,
    }
}

fn build_doc_header_html(meta: &FrontMatter) -> String {
    if meta.course.is_empty()
        && meta.title.is_empty()
        && meta.subtitle.is_empty()
        && meta.description.is_empty()
        && meta.author.is_empty()
        && meta.date.is_empty()
    {
        return String::new();
    }
    let course_html = if !meta.course.is_empty() {
        format!(
            r#"<div class="lecture-doc-course"><span class="course-badge">{}</span></div>"#,
            escape_html(&meta.course)
        )
    } else {
        String::new()
    };
    let title_html = if !meta.title.is_empty() {
        format!(
            r#"<h1 class="lecture-doc-title title">{}</h1>"#,
            escape_html(&meta.title)
        )
    } else {
        String::new()
    };
    let subtitle_html = if !meta.subtitle.is_empty() {
        format!(
            r#"<h1 class="lecture-doc-subtitle subtitle">{}</h1>"#,
            escape_html(&meta.subtitle)
        )
    } else {
        String::new()
    };
    let author_html = if !meta.author.is_empty() {
        format!(
            r#"<span class="lecture-doc-author author">{}</span>"#,
            escape_html(&meta.author)
        )
    } else {
        String::new()
    };
    let date_html = if !meta.date.is_empty() {
        format!(
            r#"<span class="lecture-doc-date date">{}</span>"#,
            escape_html(&meta.date)
        )
    } else {
        String::new()
    };

    let meta_block = if !author_html.is_empty() || !date_html.is_empty() {
        format!(
            r#"<div class="lecture-doc-meta">{}{}</div>"#,
            author_html, date_html
        )
    } else {
        String::new()
    };

    let desc_html = if !meta.description.is_empty() {
        format!(
            r#"<div class="lecture-doc-description"><div class="description-label">資料概要</div><p class="description-text">{}</p></div>"#,
            escape_html(&meta.description)
        )
    } else {
        String::new()
    };

    format!(
        r#"<header class="lecture-doc-header">{}{}{}{}{}</header>"#,
        course_html, title_html, subtitle_html, meta_block, desc_html
    )
}

/// マークダウン文字列を解析し、指定されたモード ("document" | "slide") に応じたHTMLを生成する
pub fn compile_lecture_markdown(markdown: &str, mode: &str) -> CompileResult {
    compile_lecture_markdown_with_options(markdown, mode, None, None)
}

pub fn compile_lecture_markdown_with_theme(
    markdown: &str,
    mode: &str,
    active_theme: Option<&str>,
) -> CompileResult {
    compile_lecture_markdown_with_options(markdown, mode, active_theme, None)
}

pub fn compile_lecture_markdown_with_options(
    markdown: &str,
    mode: &str,
    active_theme: Option<&str>,
    base_dir: Option<&Path>,
) -> CompileResult {
    compile_lecture_markdown_with_image_mode(
        markdown,
        mode,
        active_theme,
        base_dir,
        ImageMode::DataUri,
        None,
    )
}

/// ライブプレビュー用: `base_dir` 配下のローカル画像を asset URL で参照する（Base64 化しない）
pub fn compile_lecture_markdown_for_preview(
    markdown: &str,
    mode: &str,
    active_theme: Option<&str>,
    base_dir: Option<&Path>,
    code_theme: Option<CodeTheme>,
) -> CompileResult {
    compile_lecture_markdown_with_image_mode(
        markdown,
        mode,
        active_theme,
        base_dir,
        ImageMode::AssetUrl,
        code_theme,
    )
}

/// フロントマターの `theme:` を返す（コンパイル前にテーマを判定したい場合用）
pub fn frontmatter_theme(markdown: &str) -> Option<String> {
    parse_frontmatter(markdown).0.theme
}

/// 画像の参照方法とコード配色を指定してコンパイルする（他の compile_* はこの薄いラッパー）
pub fn compile_lecture_markdown_with_image_mode(
    markdown: &str,
    mode: &str,
    active_theme: Option<&str>,
    base_dir: Option<&Path>,
    image_mode: ImageMode,
    code_theme: Option<CodeTheme>,
) -> CompileResult {
    let start = Instant::now();
    let (meta, body_md) = parse_frontmatter(markdown);
    // ドキュメント形式では見出しブロックにタイトルを表示するので、本文先頭の同じ H1 は省く
    // （スライド形式では、見出しだけのスライドが空になりスライド番号がずれるため省かない）
    let (body_md, omitted_title_md) = if mode == "slide" {
        (body_md, None)
    } else {
        strip_duplicate_title_heading(&body_md, &meta.title)
    };
    let preprocessed = preprocess_pagebreaks(&preprocess_callouts(&body_md));

    let raw_slides = split_slides(&preprocessed);
    let title_header_html = build_doc_header_html(&meta);
    let has_title_slide = mode == "slide" && !title_header_html.is_empty();
    let body_slides: Vec<String> = if has_title_slide && preprocessed.trim().is_empty() {
        Vec::new()
    } else {
        raw_slides
    };
    let slide_count = ((if has_title_slide { 1 } else { 0 }) + body_slides.len()).max(1);

    let ss: &SyntaxSet = &SYNTAX_SET;
    let ts: &ThemeSet = &THEME_SET;
    let effective_theme = active_theme
        .filter(|s| !s.trim().is_empty())
        .or(meta.theme.as_deref())
        .unwrap_or("handout");
    let code_theme = code_theme.unwrap_or_else(|| code_theme_for_theme(None, effective_theme));
    let theme = if code_theme == CodeTheme::Light {
        &ts.themes["InspiredGitHub"]
    } else {
        &ts.themes["base16-ocean.dark"]
    };

    let mut final_html = String::new();
    let mut code_block_counter: usize = 0;

    if mode == "slide" {
        let footer_label = match (meta.course.is_empty(), meta.title.is_empty()) {
            (false, false) => format!("{} — {}", meta.course, meta.title),
            (false, true) => meta.course.clone(),
            (true, false) => meta.title.clone(),
            (true, true) => "Lectern".to_string(),
        };

        // フロントマターの Marp 互換グローバル指定（class / paginate / backgroundColor / color / footer）
        let mut directive_state = DirectiveState::from_frontmatter(&frontmatter_entries(
            split_frontmatter(&normalize_source(markdown))
                .map(|(yaml, _)| yaml)
                .unwrap_or(""),
        ));

        if has_title_slide {
            let cover_bg = cover_background(&meta.cover);
            let (bg_classes, bg_style) = background_section_attrs(&cover_bg);
            let (color_attrs, color_style) = cover_color_attrs(&meta.cover);
            let cover_style = format!("{}{color_style}", bg_style.unwrap_or_default());
            let mut classes = vec!["lecture-title-slide".to_string()];
            classes.extend(bg_classes);
            let background_html = if cover_bg.is_empty() {
                String::new()
            } else {
                render_background(&cover_bg)
            };
            let cover_body = render_cover_body(&CoverText {
                course: &meta.course,
                title: &meta.title,
                subtitle: &meta.subtitle,
                author: &meta.author,
                date: &meta.date,
                description: &meta.description,
            });
            final_html.push_str(&slide_section_html(&SlideSection {
                idx: 0,
                total: slide_count,
                extra_classes: &classes,
                extra_attrs: &format!(
                    r#" data-cover="{}"{color_attrs}"#,
                    cover_variant(&meta.cover)
                ),
                directives: &directive_state.current(),
                bg_style: (!cover_style.is_empty()).then_some(cover_style.as_str()),
                speaker_note: "",
                inner: &cover_body,
                background_html: &background_html,
                default_footer: &footer_label,
            }));
        }

        let offset = if has_title_slide { 1 } else { 0 };
        for (body_idx, slide_md) in body_slides.iter().enumerate() {
            let idx = body_idx + offset;
            let (clean_slide_md, speaker_note) = extract_speaker_notes(slide_md);
            let (clean_slide_md, directives) =
                extract_directives(&clean_slide_md, &mut directive_state);
            let (clean_slide_md, background) = extract_background(&clean_slide_md);

            let mut render = |md: &str| {
                render_markdown_chunk(
                    &rewrite_image_keywords(md, true),
                    ss,
                    theme,
                    base_dir,
                    &mut code_block_counter,
                    meta.code_copy,
                    image_mode,
                )
            };
            let slide_inner = match split_columns(&clean_slide_md) {
                Some((header_md, columns)) => {
                    let mut html = render(&header_md);
                    html.push_str(&format!(
                        r#"<div class="slide-columns" style="grid-template-columns:{}">"#,
                        column_template(columns.len(), &directives.columns)
                    ));
                    for column_md in &columns {
                        html.push_str(r#"<div class="slide-column">"#);
                        html.push_str(&render(column_md));
                        html.push_str("</div>");
                    }
                    html.push_str("</div>");
                    html
                }
                None => render(&clean_slide_md),
            };

            let (bg_classes, bg_style) = background_section_attrs(&background);
            let background_html = if background.is_empty() {
                String::new()
            } else {
                render_background(&background)
            };
            final_html.push_str(&slide_section_html(&SlideSection {
                idx,
                total: slide_count,
                extra_classes: &bg_classes,
                extra_attrs: "",
                directives: &directives,
                bg_style: bg_style.as_deref(),
                speaker_note: &speaker_note,
                inner: &slide_inner,
                background_html: &background_html,
                default_footer: &footer_label,
            }));
        }
    } else {
        // Document (A4 Handout) Mode
        final_html.push_str(&title_header_html);
        let doc_inner = render_markdown_chunk(
            &rewrite_image_keywords(&preprocessed, false),
            ss,
            theme,
            base_dir,
            &mut code_block_counter,
            meta.code_copy,
            image_mode,
        );
        final_html.push_str(&doc_inner);
    }

    // ページ内リンク用の見出し id（スライドや段組みをまたいで重複しないよう、全体に一括で付ける）
    let omitted_title_html = omitted_title_md
        .map(|md| render_markdown_chunk(&md, ss, theme, None, &mut 0, false, image_mode));
    let final_html = assign_heading_ids(&final_html, omitted_title_html.as_deref());

    // HTMLタグ `<img src="...">` で直書きされたローカル画像も Base64 Data URI に変換
    let final_html = rewrite_local_images_in_html(&final_html, base_dir, image_mode);
    let missing_images = if base_dir.is_some() {
        find_unresolved_local_images(&final_html)
    } else {
        Vec::new()
    };
    let elapsed_ms = start.elapsed().as_millis();

    CompileResult {
        html: final_html,
        slide_count,
        course: meta.course,
        title: meta.title,
        description: meta.description,
        author: meta.author,
        date: meta.date,
        theme: meta.theme,
        mode: meta.mode,
        missing_images,
        elapsed_ms,
    }
}

/// `<section class="lecture-slide">` 1 枚分の組み立てに使う値
struct SlideSection<'a> {
    idx: usize,
    total: usize,
    extra_classes: &'a [String],
    /// `data-cover` など、先頭に空白を付けた追加属性
    extra_attrs: &'a str,
    directives: &'a SlideDirectives,
    bg_style: Option<&'a str>,
    speaker_note: &'a str,
    inner: &'a str,
    background_html: &'a str,
    default_footer: &'a str,
}

fn slide_section_html(s: &SlideSection) -> String {
    let d = s.directives;
    let mut classes = vec!["lecture-slide".to_string()];
    classes.extend(s.extra_classes.iter().cloned());
    classes.extend(d.classes.iter().cloned());

    let mut attrs = s.extra_attrs.to_string();
    if let Some(layout) = &d.layout {
        attrs.push_str(&format!(r#" data-layout="{}""#, escape_html(layout)));
    }
    let mut style = String::new();
    if let Some(bg) = &d.background_color {
        style.push_str(&format!("background-color:{bg} !important;"));
    }
    if let Some(color) = &d.color {
        style.push_str(&format!("color:{color} !important;"));
    }
    if let Some(bg_style) = s.bg_style {
        style.push_str(bg_style);
    }
    if !style.is_empty() {
        attrs.push_str(&format!(r#" style="{}""#, escape_html(&style)));
    }
    if !s.speaker_note.is_empty() {
        attrs.push_str(&format!(
            r#" data-speaker-note="{}""#,
            escape_html(s.speaker_note)
        ));
    }

    let footer_label = d.footer.as_deref().unwrap_or(s.default_footer);
    let page = if d.paginate {
        format!("{} / {}", s.idx + 1, s.total)
    } else {
        String::new()
    };
    format!(
        r#"<section class="{classes}" data-slide-index="{idx}" aria-roledescription="スライド" aria-label="スライド {num} / {total}"{attrs}>{inner}<footer class="slide-footer"><span>{footer}</span><span>{page}</span></footer>{bg}</section>"#,
        classes = escape_html(&classes.join(" ")),
        idx = s.idx,
        num = s.idx + 1,
        total = s.total,
        attrs = attrs,
        inner = s.inner,
        footer = escape_html(footer_label),
        page = page,
        bg = s.background_html,
    )
}

/// 先頭の YAML フロントマター (`--- ... ---`) を抽出する
fn parse_frontmatter(input: &str) -> (FrontMatter, String) {
    let mut meta = FrontMatter::default();
    let normalized = normalize_source(input);

    let Some((yaml_block, remainder)) = split_frontmatter(&normalized) else {
        return (meta, normalized);
    };

    for (key, val) in frontmatter_entries(yaml_block) {
        let key = key.to_lowercase();
        match key.as_str() {
            "course" | "lecture" | "subject" => meta.course = val,
            "title" => meta.title = val,
            "subtitle" => meta.subtitle = val,
            "description" | "summary" | "abstract" => meta.description = val,
            "author" => meta.author = val,
            "date" => meta.date = val,
            "lang" | "language" => {
                let clean: String = val
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                    .collect();
                if !clean.is_empty() {
                    meta.lang = clean;
                }
            }
            "toc" => {
                meta.toc = parse_frontmatter_bool(&val, true);
            }
            "code_copy" | "code-copy" | "copy_code" | "copy-code" | "codecopy" => {
                meta.code_copy = parse_frontmatter_bool(&val, true);
            }
            "mode" => {
                meta.mode = normalize_frontmatter_mode(&val);
            }
            "theme" if !val.is_empty() => {
                meta.theme = Some(val);
            }
            "coverimage" | "cover_image" | "cover-image" if !val.is_empty() => {
                meta.cover.image = Some(val);
            }
            "coverlayout" | "cover_layout" | "cover-layout" if !val.is_empty() => {
                meta.cover.layout = Some(val);
            }
            "coveroverlay" | "cover_overlay" | "cover-overlay" if !val.is_empty() => {
                meta.cover.overlay = Some(val);
            }
            "coverposition" | "cover_position" | "cover-position" if !val.is_empty() => {
                meta.cover.position = Some(val);
            }
            "coveroverlaycolor" | "cover_overlay_color" | "cover-overlay-color"
                if !val.is_empty() =>
            {
                meta.cover.overlay_color = Some(val);
            }
            "covercolor" | "cover_color" | "cover-color" if !val.is_empty() => {
                meta.cover.color = Some(val);
            }
            "coveraccent" | "cover_accent" | "cover-accent" if !val.is_empty() => {
                meta.cover.accent = Some(val);
            }
            _ => {}
        }
    }
    (meta, remainder.to_string())
}

/// 先頭の `---` 〜 `---` を (YAML 部分, 本文) に分ける。
/// 閉じの `---` がファイル末尾（後ろに改行なし）でも、中身が空 (`---\n---`) でも認識する
/// 先頭の BOM を除き、改行を LF にそろえる
fn normalize_source(input: &str) -> String {
    input
        .strip_prefix('\u{FEFF}')
        .unwrap_or(input)
        .replace("\r\n", "\n")
}

fn split_frontmatter(normalized: &str) -> Option<(&str, &str)> {
    let after_open = normalized.strip_prefix("---\n")?;
    if let Some(rest) = after_open.strip_prefix("---\n") {
        return Some(("", rest));
    }
    if after_open == "---" {
        return Some(("", ""));
    }
    if let Some(end_idx) = after_open.find("\n---\n") {
        return Some((&after_open[..end_idx], &after_open[end_idx + 5..]));
    }
    after_open.strip_suffix("\n---").map(|yaml| (yaml, ""))
}

/// フロントマターの `key: value` を順に取り出す（値の前後の引用符は除去）。
/// YAML のブロックスカラーにも対応: `key: |`（改行を保持）/ `key: >`（改行を空白に畳む）の後に
/// インデントされた行が続く形式。インデントされた継続行・コメント行・空行は単独のキーとして扱わない
fn frontmatter_entries(yaml_block: &str) -> Vec<(String, String)> {
    let lines: Vec<&str> = yaml_block.lines().collect();
    let mut entries = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        i += 1;
        if line.starts_with([' ', '\t']) || line.trim_start().starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let key = k.trim().to_string();
        let raw = v.trim();

        let block_style = match raw {
            "|" | "|-" | "|+" => Some('|'),
            ">" | ">-" | ">+" => Some('>'),
            _ => None,
        };
        let value = if let Some(style) = block_style {
            let mut block_lines = Vec::new();
            while i < lines.len()
                && (lines[i].starts_with([' ', '\t']) || lines[i].trim().is_empty())
            {
                block_lines.push(lines[i].trim());
                i += 1;
            }
            while block_lines.last().is_some_and(|l| l.is_empty()) {
                block_lines.pop();
            }
            if style == '|' {
                block_lines.join("\n")
            } else {
                fold_block_lines(&block_lines)
            }
        } else {
            raw.trim_matches(['"', '\'']).to_string()
        };
        entries.push((key, value));
    }
    entries
}

/// `>` 形式: 連続する行は空白で連結し、空行は段落区切り（改行）として残す
fn fold_block_lines(lines: &[&str]) -> String {
    let mut out = String::new();
    let mut pending_space = false;
    for line in lines {
        if line.is_empty() {
            out.push('\n');
            pending_space = false;
        } else {
            if pending_space {
                out.push(' ');
            }
            out.push_str(line);
            pending_space = true;
        }
    }
    out
}

/// CommonMark 準拠のコードフェンス追跡ヘルパー（4連バッククォートやチルダによるネストに対応）
#[derive(Default)]
pub(crate) struct FenceTracker {
    active: Option<(char, usize)>,
}

impl FenceTracker {
    pub(crate) fn is_in_fence(&self) -> bool {
        self.active.is_some()
    }

    /// 1行を処理し、その行がコードフェンスの内側（開始・終了行を含む）であれば true を返す
    pub(crate) fn process_line(&mut self, line: &str) -> bool {
        let trimmed = line.trim_start();
        if let Some((f_char, f_len)) = self.active {
            let count = trimmed.chars().take_while(|&c| c == f_char).count();
            if count >= f_len && trimmed[count..].trim().is_empty() {
                self.active = None;
            }
            return true;
        }

        if let Some(first) = trimmed.chars().next() {
            if first == '`' || first == '~' {
                let count = trimmed.chars().take_while(|&c| c == first).count();
                let info = &trimmed[count..];
                // CommonMark: バッククォートフェンスの info 文字列にはバッククォートを含められない
                if count >= 3 && (first == '~' || !info.contains('`')) {
                    self.active = Some((first, count));
                    return true;
                }
            }
        }

        false
    }
}

/// コードフェンス外の独立した `---` 行でスライドを分割する
fn split_slides(markdown: &str) -> Vec<String> {
    let mut slides = Vec::new();
    let mut current = String::new();
    let mut fence = FenceTracker::default();

    for line in markdown.lines() {
        let was_in_fence = fence.is_in_fence();
        let is_fence_line = fence.process_line(line);

        if !was_in_fence && !is_fence_line && line.trim() == "---" {
            if !current.trim().is_empty() {
                slides.push(current.clone());
                current.clear();
            }
            continue;
        }

        current.push_str(line);
        current.push('\n');
    }

    if !current.trim().is_empty() || slides.is_empty() {
        slides.push(current);
    }

    slides
}

/// インラインコード外の `<!-- note: ...` または `<!-- notes: ...` (大文字小文字不問) の開始位置を探す。
/// 見つかった場合 `(comment_start_byte, body_start_byte)` を返す。
fn find_note_comment_start(line: &str) -> Option<(usize, usize)> {
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        // インラインコード (`...`, ``...``) 内はスキップする
        if bytes[i] == b'`' {
            let mut tick_count = 0;
            while i + tick_count < len && bytes[i + tick_count] == b'`' {
                tick_count += 1;
            }
            let mut j = i + tick_count;
            let mut closed = false;
            while j < len {
                if bytes[j] == b'`' {
                    let mut close_count = 0;
                    while j + close_count < len && bytes[j + close_count] == b'`' {
                        close_count += 1;
                    }
                    if close_count == tick_count {
                        i = j + close_count;
                        closed = true;
                        break;
                    }
                    j += close_count;
                } else {
                    j += 1;
                }
            }
            if !closed {
                i += tick_count;
            }
            continue;
        }

        if i + 4 <= len && &bytes[i..i + 4] == b"<!--" {
            let mut pos = i + 4;
            while pos < len && matches!(bytes[pos], b' ' | b'\t') {
                pos += 1;
            }
            // "notes" または "note" を大文字小文字不問でマッチ
            let after_kw = if pos + 5 <= len && bytes[pos..pos + 5].eq_ignore_ascii_case(b"notes") {
                Some(pos + 5)
            } else if pos + 4 <= len && bytes[pos..pos + 4].eq_ignore_ascii_case(b"note") {
                Some(pos + 4)
            } else {
                None
            };

            if let Some(mut colon_pos) = after_kw {
                while colon_pos < len && matches!(bytes[colon_pos], b' ' | b'\t') {
                    colon_pos += 1;
                }
                if colon_pos < len && bytes[colon_pos] == b':' {
                    return Some((i, colon_pos + 1));
                }
            }
            i += 4;
            continue;
        }

        i += 1;
    }

    None
}

/// スライド内のスピーカーノートコメント (`<!-- note: ... -->` / `<!-- notes: ... -->`) を
/// コードフェンス外からのみ抽出し、本文から取り除いた `(clean_markdown, speaker_notes)` を返す。
fn extract_speaker_notes(slide_md: &str) -> (String, String) {
    let mut cleaned_lines: Vec<String> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    let mut fence = FenceTracker::default();
    let mut in_note = false;
    let mut current_note = String::new();

    for line in slide_md.lines() {
        if in_note {
            if let Some(end_idx) = line.find("-->") {
                current_note.push_str(&line[..end_idx]);
                let trimmed_note = current_note.trim();
                if !trimmed_note.is_empty() {
                    notes.push(trimmed_note.to_string());
                }
                current_note.clear();
                in_note = false;

                let after = line[end_idx + 3..].trim();
                if !after.is_empty() {
                    cleaned_lines.push(after.to_string());
                }
            } else {
                current_note.push_str(line);
                current_note.push('\n');
            }
            continue;
        }

        if fence.process_line(line) {
            cleaned_lines.push(line.to_string());
            continue;
        }

        let mut remaining = line;
        let mut kept = String::new();
        let mut matched_any = false;

        while let Some((comment_start, body_start)) = find_note_comment_start(remaining) {
            matched_any = true;
            kept.push_str(&remaining[..comment_start]);
            let body_slice = &remaining[body_start..];
            if let Some(end_rel) = body_slice.find("-->") {
                let note_text = body_slice[..end_rel].trim();
                if !note_text.is_empty() {
                    notes.push(note_text.to_string());
                }
                remaining = &body_slice[end_rel + 3..];
            } else {
                in_note = true;
                let first_part = body_slice.trim_start();
                if !first_part.is_empty() {
                    current_note.push_str(first_part);
                    current_note.push('\n');
                }
                remaining = "";
                break;
            }
        }

        if matched_any {
            kept.push_str(remaining);
            if !kept.trim().is_empty() {
                cleaned_lines.push(kept.trim_end().to_string());
            }
        } else {
            cleaned_lines.push(line.to_string());
        }
    }

    if in_note {
        let trimmed_note = current_note.trim();
        if !trimmed_note.is_empty() {
            notes.push(trimmed_note.to_string());
        }
    }

    let mut cleaned = cleaned_lines.join("\n");
    if slide_md.ends_with('\n') && !cleaned.is_empty() {
        cleaned.push('\n');
    }

    (cleaned, notes.join("\n\n"))
}

/// GitHub スタイルのコールアウト (`> [!NOTE]`, `> [!TIP]`, `> [!IMPORTANT]`, `> [!WARNING]`) を HTML ブロックに変換する
/// コードフェンス内の `> [!NOTE]` は変換せずそのまま保持する
fn preprocess_callouts(markdown: &str) -> String {
    let mut out = String::new();
    let mut lines = markdown.lines().peekable();
    let mut fence = FenceTracker::default();

    while let Some(line) = lines.next() {
        if fence.process_line(line) {
            out.push_str(line);
            out.push('\n');
            continue;
        }

        let trimmed = line.trim_start();
        if let Some(after_gt) = trimmed.strip_prefix('>') {
            let tag_line = after_gt.trim();
            let callout_kind = if tag_line.starts_with("[!NOTE]") {
                Some(("note", "📘", "NOTE / 補足"))
            } else if tag_line.starts_with("[!TIP]") {
                Some(("tip", "💡", "TIP / ヒント"))
            } else if tag_line.starts_with("[!IMPORTANT]") {
                Some(("important", "🎓", "IMPORTANT / 重要・演習"))
            } else if tag_line.starts_with("[!WARNING]") {
                Some(("warning", "⚠️", "WARNING / 注意"))
            } else {
                None
            };

            if let Some((kind_cls, icon, label)) = callout_kind {
                let mut inner_md = String::new();
                while let Some(&next_line) = lines.peek() {
                    let next_trimmed = next_line.trim_start();
                    if let Some(stripped) = next_trimmed.strip_prefix('>') {
                        lines.next();
                        inner_md.push_str(stripped.strip_prefix(' ').unwrap_or(stripped));
                        inner_md.push('\n');
                    } else {
                        break;
                    }
                }
                out.push_str(&format!(
                    "\n<aside class=\"callout callout-{}\" aria-label=\"{}\"><div class=\"callout-title\"><span aria-hidden=\"true\">{}</span> {}</div>\n\n{}\n</aside>\n",
                    kind_cls, label, icon, label, inner_md
                ));
                continue;
            }
        }

        out.push_str(line);
        out.push('\n');
    }

    out
}

/// 独立した `<!-- pagebreak -->` または `<!-- page-break -->` (大文字小文字不問) 行かを判定する
fn is_pagebreak_comment(line: &str) -> bool {
    let trimmed = line.trim();
    if let Some(inner) = trimmed
        .strip_prefix("<!--")
        .and_then(|s| s.strip_suffix("-->"))
    {
        let kw = inner.trim();
        kw.eq_ignore_ascii_case("pagebreak") || kw.eq_ignore_ascii_case("page-break")
    } else {
        false
    }
}

/// コードフェンス外の独立した `<!-- pagebreak -->` / `<!-- page-break -->` 行を
/// 印刷時改ページ用 `<div class="lecture-page-break" aria-hidden="true"></div>` に変換する
fn preprocess_pagebreaks(markdown: &str) -> String {
    let mut out = String::with_capacity(markdown.len());
    let mut fence = FenceTracker::default();

    for line in markdown.lines() {
        if fence.process_line(line) {
            out.push_str(line);
            out.push('\n');
            continue;
        }

        if is_pagebreak_comment(line) {
            out.push_str("\n<div class=\"lecture-page-break\" aria-hidden=\"true\"></div>\n\n");
            continue;
        }

        out.push_str(line);
        out.push('\n');
    }

    out
}

/// 画像拡張子から MIME タイプを判定する
fn detect_image_mime(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" => Some("image/jpeg"),
        "png" => Some("image/png"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "svg" => Some("image/svg+xml"),
        "bmp" => Some("image/bmp"),
        "ico" => Some("image/x-icon"),
        "avif" => Some("image/avif"),
        _ => None,
    }
}

/// URL パーセントエンコード (`%20` 等) をデコードするヘルパー
pub(crate) fn percent_decode_path(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            ) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

/// ローカル画像の参照方法
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageMode {
    /// `data:<mime>;base64,...` として埋め込む（HTML / PDF 出力用。完全自己完結）
    DataUri,
    /// Tauri の asset プロトコル URL で参照する（ライブプレビュー用。毎回のファイル読み込みと Base64 化を避ける）
    /// ただし `base_dir` 配下にない画像は asset スコープ外なので Data URI にフォールバックする
    AssetUrl,
}

#[cfg(target_os = "windows")]
const ASSET_URL_PREFIX: &str = "http://asset.localhost/";
#[cfg(not(target_os = "windows"))]
const ASSET_URL_PREFIX: &str = "asset://localhost/";

/// どの OS で生成された asset URL でも復元できるよう、両方の形式を受け付ける
const ASSET_URL_PREFIXES: [&str; 2] = ["asset://localhost/", "http://asset.localhost/"];

/// `@tauri-apps/api` の `convertFileSrc` と同じ規則 (`encodeURIComponent`) でローカルパスを asset URL に変換する
pub fn path_to_asset_url(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let mut out = String::with_capacity(ASSET_URL_PREFIX.len() + raw.len() * 3);
    out.push_str(ASSET_URL_PREFIX);
    for byte in raw.bytes() {
        let keep = byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')'
            );
        if keep {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{:02X}", byte));
        }
    }
    out
}

/// 画像参照（相対パス・絶対パス・file://・asset URL）をローカルの既存画像ファイルに解決する
fn resolve_local_image_path(img_src: &str, base_dir: Option<&Path>) -> Option<PathBuf> {
    let trimmed = img_src.trim();
    if trimmed.is_empty() || trimmed.starts_with("data:") {
        return None;
    }

    if let Some(encoded) = ASSET_URL_PREFIXES
        .iter()
        .find_map(|prefix| trimmed.strip_prefix(prefix))
    {
        let path = PathBuf::from(percent_decode_path(encoded));
        return (path.is_absolute() && path.is_file() && detect_image_mime(&path).is_some())
            .then_some(path);
    }

    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return None;
    }

    let without_scheme = trimmed.strip_prefix("file://").unwrap_or(trimmed);
    let decoded = percent_decode_path(without_scheme);
    let candidate = PathBuf::from(&decoded);

    let resolved_path = if candidate.is_absolute() && candidate.exists() {
        candidate
    } else if let Some(base) = base_dir {
        let joined = base.join(&candidate);
        if joined.exists() {
            joined
        } else {
            return None;
        }
    } else if candidate.exists() {
        candidate
    } else {
        return None;
    };

    if !resolved_path.is_file() {
        return None;
    }
    detect_image_mime(&resolved_path)?;
    Some(resolved_path)
}

fn image_file_to_data_uri(path: &Path) -> Option<String> {
    let mime = detect_image_mime(path)?;
    let bytes = fs::read(path).ok()?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Some(format!("data:{};base64,{}", mime, b64))
}

fn is_within_dir(path: &Path, dir: &Path) -> bool {
    match (path.canonicalize(), dir.canonicalize()) {
        (Ok(p), Ok(d)) => p.starts_with(d),
        _ => false,
    }
}

/// 指定された画像パス（相対パス・絶対パス・file://・asset URL）を解決し、`data:<mime>;base64,...` 文字列に変換する
pub fn resolve_image_to_data_uri(img_src: &str, base_dir: Option<&Path>) -> Option<String> {
    resolve_image_src(img_src, base_dir, ImageMode::DataUri)
}

/// 画像参照を `mode` に応じた `src` 値（Data URI または asset URL）に変換する。ローカル画像でなければ `None`
pub fn resolve_image_src(
    img_src: &str,
    base_dir: Option<&Path>,
    mode: ImageMode,
) -> Option<String> {
    let path = resolve_local_image_path(img_src, base_dir)?;
    match mode {
        ImageMode::AssetUrl if base_dir.is_some_and(|base| is_within_dir(&path, base)) => {
            Some(path_to_asset_url(&path))
        }
        _ => image_file_to_data_uri(&path),
    }
}

/// HTML 文字列内の `<img ... src="..." ...>` タグに含まれるローカル画像パスをすべて Base64 Data URI に変換する
/// （プレビュー由来の asset URL も元のファイルに戻して埋め込む）
pub fn embed_local_images_in_html(html: &str, base_dir: Option<&Path>) -> String {
    rewrite_local_images_in_html(html, base_dir, ImageMode::DataUri)
}

/// HTML 文字列内の `<img ... src="...">` のローカル画像参照を `mode` に応じて書き換える
pub fn rewrite_local_images_in_html(
    html: &str,
    base_dir: Option<&Path>,
    mode: ImageMode,
) -> String {
    let Some(base) = base_dir else {
        return html.to_string();
    };

    let mut result = String::with_capacity(html.len());
    let mut rest = html;

    while let Some(img_idx) = rest.find("<img") {
        result.push_str(&rest[..img_idx]);
        let after_img = &rest[img_idx..];

        let Some(tag_end) = after_img.find('>') else {
            result.push_str(after_img);
            return result;
        };

        let img_tag = &after_img[..=tag_end];
        let replaced_tag = replace_img_tag_src(img_tag, Some(base), mode);
        result.push_str(&replaced_tag);
        rest = &after_img[tag_end + 1..];
    }

    result.push_str(rest);
    result
}

/// 画像の書き換え後も `src` がローカルパスのまま残っている `<img>`（= ファイルが見つからなかった画像）を集める。
/// `data:` / `http(s):` / asset URL などスキーム付きの参照と `//host/...` は対象外（`file:` は対象）
pub fn find_unresolved_local_images(html: &str) -> Vec<String> {
    let mut missing: Vec<String> = Vec::new();
    let mut rest = html;
    while let Some(idx) = rest.find("<img") {
        let after = &rest[idx..];
        let Some(end) = after.find('>') else { break };
        let tag = &after[..=end];
        rest = &after[end + 1..];
        let Some(src) = img_tag_src(tag) else {
            continue;
        };
        let src = src.trim();
        if src.is_empty() || src.starts_with("//") || src.starts_with('#') {
            continue;
        }
        let has_scheme = src.split_once(':').is_some_and(|(scheme, _)| {
            scheme.len() > 1
                && scheme
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        });
        if has_scheme && !src.to_ascii_lowercase().starts_with("file:") {
            continue;
        }
        let decoded = html_unescape_attr(src);
        if !missing.contains(&decoded) {
            missing.push(decoded);
        }
    }
    missing
}

fn img_tag_src(tag: &str) -> Option<&str> {
    for pattern in [" src=\"", " src='"] {
        if let Some(start) = tag.find(pattern) {
            let quote = pattern.chars().last()?;
            let val_start = start + pattern.len();
            let len = tag[val_start..].find(quote)?;
            return Some(&tag[val_start..val_start + len]);
        }
    }
    None
}

fn html_unescape_attr(value: &str) -> String {
    value
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

fn replace_img_tag_src(img_tag: &str, base_dir: Option<&Path>, mode: ImageMode) -> String {
    for pattern in ["src=\"", "src='"] {
        if let Some(src_start) = img_tag.find(pattern) {
            let quote = pattern.chars().last().unwrap();
            let val_start = src_start + pattern.len();
            if let Some(val_end_rel) = img_tag[val_start..].find(quote) {
                let val_end = val_start + val_end_rel;
                let src_val = &img_tag[val_start..val_end];
                if let Some(new_src) = resolve_image_src(src_val, base_dir, mode) {
                    let mut new_tag = String::with_capacity(img_tag.len() + new_src.len());
                    new_tag.push_str(&img_tag[..val_start]);
                    new_tag.push_str(&new_src);
                    new_tag.push_str(&img_tag[val_end..]);
                    return new_tag;
                }
            }
        }
    }
    img_tag.to_string()
}

fn is_cjk_or_ascii_punct(c: char) -> bool {
    c.is_ascii_punctuation()
        || matches!(
            c,
            '\u{2000}'..='\u{206F}'
                | '\u{3001}'..='\u{303F}'
                | '\u{FE30}'..='\u{FE6F}'
                | '\u{FF01}'..='\u{FF0F}'
                | '\u{FF1A}'..='\u{FF20}'
                | '\u{FF3B}'..='\u{FF40}'
                | '\u{FF5B}'..='\u{FF65}'
        )
}

/// CommonMark の flanking delimiter 規約により、日本語文中で前後にスペースがない
/// `**...**` / `~~...~~`（例: `これは**「重要」**です`, `**C++**の解説`, `配列の**サイズ(N)**を計算`）
/// が強調変換されない問題を解消する前処理。
/// コードブロック・インラインコード・数式・エスケープ文字には一切干渉しない。
fn preprocess_cjk_emphasis(markdown: &str) -> String {
    let mut out_lines = Vec::new();
    let mut fence = FenceTracker::default();
    let mut in_math_block = false;

    for line in markdown.split('\n') {
        let trimmed = line.trim_start();

        if !in_math_block && fence.process_line(line) {
            out_lines.push(line.to_string());
            continue;
        }

        if trimmed.trim_end() == "$$" {
            in_math_block = !in_math_block;
            out_lines.push(line.to_string());
            continue;
        }

        if in_math_block {
            out_lines.push(line.to_string());
            continue;
        }

        let step1 = fix_cjk_delim_in_line(line, '*', "strong");
        let step2 = fix_cjk_delim_in_line(&step1, '~', "del");
        out_lines.push(step2);
    }

    out_lines.join("\n")
}

fn fix_cjk_delim_in_line(line: &str, delim: char, html_tag: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let len = chars.len();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;

    while i < len {
        // バックスラッシュエスケープをそのまま通す
        if chars[i] == '\\' && i + 1 < len {
            out.push(chars[i]);
            out.push(chars[i + 1]);
            i += 2;
            continue;
        }

        // インラインコード (`...`, ``...``) をそのまま通す
        if chars[i] == '`' {
            let tick_count = chars[i..].iter().take_while(|&&c| c == '`').count();
            let mut j = i + tick_count;
            let mut closed = false;
            while j < len {
                if chars[j] == '`' {
                    let close_count = chars[j..].iter().take_while(|&&c| c == '`').count();
                    if close_count == tick_count {
                        for &c in &chars[i..j + close_count] {
                            out.push(c);
                        }
                        i = j + close_count;
                        closed = true;
                        break;
                    }
                    j += close_count;
                } else {
                    j += 1;
                }
            }
            if !closed {
                for &c in &chars[i..i + tick_count] {
                    out.push(c);
                }
                i += tick_count;
            }
            continue;
        }

        // インライン数式 ($...$) をそのまま通す
        if chars[i] == '$' {
            let dollar_count = chars[i..].iter().take_while(|&&c| c == '$').count();
            let mut j = i + dollar_count;
            let mut closed = false;
            while j < len {
                if chars[j] == '\\' && j + 1 < len {
                    j += 2;
                    continue;
                }
                if chars[j] == '$' {
                    let close_count = chars[j..].iter().take_while(|&&c| c == '$').count();
                    if close_count == dollar_count {
                        for &c in &chars[i..j + close_count] {
                            out.push(c);
                        }
                        i = j + close_count;
                        closed = true;
                        break;
                    }
                    j += close_count;
                } else {
                    j += 1;
                }
            }
            if !closed {
                for &c in &chars[i..i + dollar_count] {
                    out.push(c);
                }
                i += dollar_count;
            }
            continue;
        }

        // ちょうど2連続のデリミタ (`**` または `~~`) を検出
        if i + 1 < len
            && chars[i] == delim
            && chars[i + 1] == delim
            && (i == 0 || chars[i - 1] != delim)
            && (i + 2 >= len || chars[i + 2] != delim)
        {
            // 開き直後が空白なら強調ではない
            if i + 2 < len && !chars[i + 2].is_whitespace() {
                if let Some(close_idx) = find_matching_double_delim(&chars, i + 2, delim) {
                    let before_open = if i > 0 { Some(chars[i - 1]) } else { None };
                    let after_open = chars[i + 2];
                    let before_close = chars[close_idx - 1];
                    let after_close = if close_idx + 2 < len {
                        Some(chars[close_idx + 2])
                    } else {
                        None
                    };

                    let blocked_open = is_cjk_or_ascii_punct(after_open)
                        && before_open
                            .map(|c| !c.is_whitespace() && !is_cjk_or_ascii_punct(c))
                            .unwrap_or(false);
                    let blocked_close = is_cjk_or_ascii_punct(before_close)
                        && after_close
                            .map(|c| !c.is_whitespace() && !is_cjk_or_ascii_punct(c))
                            .unwrap_or(false);

                    if blocked_open || blocked_close {
                        let inner: String = chars[i + 2..close_idx].iter().collect();
                        out.push('<');
                        out.push_str(html_tag);
                        out.push('>');
                        out.push_str(&inner);
                        out.push_str("</");
                        out.push_str(html_tag);
                        out.push('>');
                        i = close_idx + 2;
                        continue;
                    }
                }
            }
        }

        out.push(chars[i]);
        i += 1;
    }

    out
}

fn find_matching_double_delim(chars: &[char], start: usize, delim: char) -> Option<usize> {
    let len = chars.len();
    let mut j = start;
    while j + 1 < len {
        if chars[j] == '\\' && j + 1 < len {
            j += 2;
            continue;
        }
        // インラインコード内のデリミタは無視
        if chars[j] == '`' {
            let tick_count = chars[j..].iter().take_while(|&&c| c == '`').count();
            let mut k = j + tick_count;
            let mut closed = false;
            while k < len {
                if chars[k] == '`' {
                    let cc = chars[k..].iter().take_while(|&&c| c == '`').count();
                    if cc == tick_count {
                        j = k + cc;
                        closed = true;
                        break;
                    }
                    k += cc;
                } else {
                    k += 1;
                }
            }
            if !closed {
                j += tick_count;
            }
            continue;
        }
        // インライン数式内のデリミタは無視
        if chars[j] == '$' {
            let dc = chars[j..].iter().take_while(|&&c| c == '$').count();
            let mut k = j + dc;
            let mut closed = false;
            while k < len {
                if chars[k] == '\\' && k + 1 < len {
                    k += 2;
                    continue;
                }
                if chars[k] == '$' {
                    let cc = chars[k..].iter().take_while(|&&c| c == '$').count();
                    if cc == dc {
                        j = k + cc;
                        closed = true;
                        break;
                    }
                    k += cc;
                } else {
                    k += 1;
                }
            }
            if !closed {
                j += dc;
            }
            continue;
        }

        if chars[j] == delim
            && chars[j + 1] == delim
            && (j == 0 || chars[j - 1] != delim)
            && (j + 2 >= len || chars[j + 2] != delim)
            && !chars[j - 1].is_whitespace()
        {
            return Some(j);
        }
        j += 1;
    }
    None
}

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

/// `pulldown-cmark` + `syntect` で Markdown チャンクを HTML に変換する
fn render_markdown_chunk(
    markdown: &str,
    ss: &SyntaxSet,
    theme: &syntect::highlighting::Theme,
    base_dir: Option<&Path>,
    code_block_counter: &mut usize,
    enable_code_copy: bool,
    image_mode: ImageMode,
) -> String {
    let preprocessed = preprocess_cjk_emphasis(markdown);

    let mut options = Options::empty();
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_TASKLISTS);
    options.insert(Options::ENABLE_MATH);

    let parser = Parser::new_ext(&preprocessed, options);
    let mut events = Vec::new();

    let mut in_code_block = false;
    let mut code_lang = String::new();
    let mut code_buffer = String::new();

    for event in parser {
        match event {
            Event::Start(Tag::Image {
                link_type,
                dest_url,
                title,
                id,
            }) => {
                // Markdown 画像記法 `![alt](path.jpg)` のローカル画像を Base64 Data URI に変換
                let new_url = resolve_image_src(&dest_url, base_dir, image_mode)
                    .map(Into::into)
                    .unwrap_or(dest_url);
                events.push(Event::Start(Tag::Image {
                    link_type,
                    dest_url: new_url,
                    title,
                    id,
                }));
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                in_code_block = true;
                code_buffer.clear();
                code_lang = match kind {
                    CodeBlockKind::Fenced(lang) => {
                        lang.split_whitespace().next().unwrap_or("").to_string()
                    }
                    CodeBlockKind::Indented => String::new(),
                };
            }
            Event::End(TagEnd::CodeBlock) => {
                in_code_block = false;
                if code_lang.eq_ignore_ascii_case("mermaid") {
                    let encoded = escape_html(&code_buffer);
                    let aria_label = escape_html(&extract_mermaid_accessible_label(&code_buffer));
                    let html = format!(
                        r#"<figure class="mermaid-container" role="figure" aria-label="{}" data-mermaid="{}"><pre class="mermaid">{}</pre></figure>"#,
                        aria_label, encoded, encoded
                    );
                    events.push(Event::Html(html.into()));
                } else {
                    let effective_code = if code_lang.eq_ignore_ascii_case("markdown")
                        || code_lang.eq_ignore_ascii_case("md")
                    {
                        unescape_nested_markdown_fences(&code_buffer)
                    } else {
                        code_buffer.clone()
                    };
                    let syntax = ss
                        .find_syntax_by_token(&code_lang)
                        .unwrap_or_else(|| ss.find_syntax_plain_text());
                    let highlighted =
                        highlighted_html_for_string(&effective_code, ss, syntax, theme)
                            .unwrap_or_else(|_| {
                                format!("<pre><code>{}</code></pre>", escape_html(&effective_code))
                            });
                    let lang_label = if code_lang.is_empty() {
                        "TEXT".to_string()
                    } else {
                        code_lang.to_uppercase()
                    };
                    let escaped_lang = escape_html(&lang_label);
                    let wrapped = if enable_code_copy {
                        *code_block_counter += 1;
                        let code_id = format!("lectern-code-{}", *code_block_counter);
                        let highlighted_with_id =
                            highlighted.replacen("<pre", &format!(r#"<pre id="{}""#, code_id), 1);
                        format!(
                            r#"<figure class="code-block-wrapper" role="figure" aria-label="コードブロック ({lang})"><figcaption class="code-block-header"><span class="code-block-lang">{lang}</span><span class="code-copy-wrap"><span class="code-copy-status" role="status"></span><button type="button" class="code-copy-btn" command="--copy" commandfor="{id}" aria-label="{lang} コードをコピー">コピー</button></span></figcaption>{code}</figure>"#,
                            lang = escaped_lang,
                            id = code_id,
                            code = highlighted_with_id
                        )
                    } else {
                        format!(
                            r#"<figure class="code-block-wrapper" role="figure" aria-label="コードブロック ({lang})"><figcaption class="code-block-header"><span class="code-block-lang">{lang}</span></figcaption>{code}</figure>"#,
                            lang = escaped_lang,
                            code = highlighted
                        )
                    };
                    events.push(Event::Html(wrapped.into()));
                }
            }
            Event::Text(text) if in_code_block => {
                code_buffer.push_str(&text);
            }
            Event::InlineMath(math_tex) => {
                let escaped = escape_html(&math_tex);
                let html = format!(
                    r#"<span class="math-inline" data-math="{}">${}$</span>"#,
                    escaped, escaped
                );
                events.push(Event::Html(html.into()));
            }
            Event::DisplayMath(math_tex) => {
                let escaped = escape_html(&math_tex);
                let html = format!(
                    r#"<div class="math-display" data-math="{}">$${}$$</div>"#,
                    escaped, escaped
                );
                events.push(Event::Html(html.into()));
            }
            Event::TaskListMarker(checked) => {
                // HTML上でドキュメントを読みながら直接チェックを入れられるよう disabled を付けない
                let html = if checked {
                    r#"<input type="checkbox" class="task-list-checkbox" aria-label="タスクの完了状態" checked /> "#
                } else {
                    r#"<input type="checkbox" class="task-list-checkbox" aria-label="タスクの完了状態" /> "#
                };
                events.push(Event::Html(html.into()));
            }
            other => events.push(other),
        }
    }

    let mut html_output = String::new();
    pulldown_cmark::html::push_html(&mut html_output, events.into_iter());
    add_scope_to_table_headers(&html_output)
}

pub fn escape_html(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// エクスポートおよびPDF印刷用の100%自己完結型スタンドアロンHTML（外部CSS・外部スクリプト一切なし）を生成する
/// HTML 出力用の埋め込み favicon（`data:image/svg+xml;base64,...`）を生成する。
/// ドキュメント出力とスライド／スライドショー出力で異なるアイコンを返す。
fn build_embedded_favicon_data_uri(mode: &str) -> String {
    let svg = if mode == "slide" {
        // スライド／プレゼン用: 紫グラデーション背景＋16:9スクリーン＋再生アイコン
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1"><stop offset="0%" stop-color="#7c3aed"/><stop offset="100%" stop-color="#4338ca"/></linearGradient></defs><rect width="64" height="64" rx="14" fill="url(#g)"/><rect x="10" y="14" width="44" height="30" rx="4" fill="#ffffff"/><polygon points="28,22 28,36 40,29" fill="#6d28d9"/><path d="M32 44v8M22 52h20" stroke="#ffffff" stroke-width="4" stroke-linecap="round"/></svg>"##
    } else {
        // ドキュメント（講義資料）用: 青グラデーション背景＋折り目付き文書シート＋本文ライン
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1"><stop offset="0%" stop-color="#2563eb"/><stop offset="100%" stop-color="#1d4ed8"/></linearGradient></defs><rect width="64" height="64" rx="14" fill="url(#g)"/><path d="M18 12h20l10 10v30a3 3 0 0 1-3 3H18a3 3 0 0 1-3-3V15a3 3 0 0 1 3-3z" fill="#ffffff"/><path d="M38 12v10h10z" fill="#bfdbfe"/><rect x="22" y="28" width="20" height="3.5" rx="1.75" fill="#2563eb"/><rect x="22" y="36" width="18" height="3.5" rx="1.75" fill="#60a5fa"/><rect x="22" y="44" width="13" height="3.5" rx="1.75" fill="#93c5fd"/></svg>"##
    };
    let encoded = base64::engine::general_purpose::STANDARD.encode(svg.as_bytes());
    format!("data:image/svg+xml;base64,{}", encoded)
}

/// スタンドアロン HTML のひな形。`@@name@@` を `render_template` で差し込む
const STANDALONE_TEMPLATE: &str = include_str!("../assets/export/standalone.html");

/// `@@name@@` 形式のプレースホルダーを 1 パスで置換する。
/// 差し込んだ値（本文やテーマ CSS）の中に偶然 `@@...@@` があっても再置換しない。
fn render_template(template: &str, vars: &[(&str, &str)]) -> String {
    let extra: usize = vars.iter().map(|(_, v)| v.len()).sum();
    let mut out = String::with_capacity(template.len() + extra);
    let mut rest = template;
    while let Some(start) = rest.find("@@") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let name_end = after.find("@@");
        let replaced = name_end.and_then(|end| {
            let name = &after[..end];
            let is_ident =
                !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_');
            if !is_ident {
                return None;
            }
            vars.iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| (*v, end))
        });
        match replaced {
            Some((value, end)) => {
                out.push_str(value);
                rest = &after[end + 2..];
            }
            None => {
                out.push_str("@@");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// CLI 出力用: KaTeX / Mermaid 本体（`build.rs` が `node_modules` から OUT_DIR に用意。無ければ空文字列）
const KATEX_JS: &str = include_str!(concat!(env!("OUT_DIR"), "/katex.min.js"));
const MERMAID_JS: &str = include_str!(concat!(env!("OUT_DIR"), "/mermaid.min.js"));
const MERMAID_MATH_JS: &str = include_str!(concat!(env!("OUT_DIR"), "/mermaid-math.js"));

/// 未描画の `.math-inline` / `.math-display` / `.mermaid-container` をブラウザ上で描画する初期化スクリプト。
/// GUI プレビューと同じ設定（KaTeX: throwOnError=false / Mermaid: 同一テーマ変数・strict）で描画し、
/// 完了時に `<html data-lectern-rendered="true">` を付ける（PDF 化やテストで完了を判定できるようにする）。
const CLIENT_RENDER_INIT_JS: &str = include_str!("../assets/export/client-render-init.html");

/// Mermaid 図のソースに数式（`$$...$$`）が含まれるか（数式エンジンは約 2 MB あるため必要時だけ埋め込む）
fn has_math_in_mermaid(body_html: &str) -> bool {
    body_html
        .split(r#"class="mermaid-container""#)
        .skip(1)
        .any(|rest| rest.split("</figure>").next().unwrap_or("").contains("$$"))
}

/// 本文に未描画の数式・Mermaid 図が含まれる場合に限り、必要なライブラリと初期化スクリプトを返す
fn build_client_render_scripts(body_html: &str) -> String {
    let needs_math = !KATEX_JS.is_empty()
        && (body_html.contains(r#"class="math-inline""#)
            || body_html.contains(r#"class="math-display""#));
    let needs_mermaid =
        !MERMAID_JS.is_empty() && body_html.contains(r#"class="mermaid-container""#);
    if !needs_math && !needs_mermaid {
        return String::new();
    }

    let mut out = String::new();
    if needs_math {
        out.push_str("\n  <script>");
        out.push_str(KATEX_JS);
        out.push_str("</script>");
    }
    if needs_mermaid {
        out.push_str("\n  <script>");
        out.push_str(MERMAID_JS);
        out.push_str("</script>");
        if !MERMAID_MATH_JS.is_empty() && has_math_in_mermaid(body_html) {
            out.push_str("\n  <script>");
            out.push_str(MERMAID_MATH_JS);
            out.push_str("</script>");
        }
    }
    out.push_str(CLIENT_RENDER_INIT_JS);
    out
}

pub fn build_standalone_html(
    markdown: &str,
    rendered_body_html: Option<&str>,
    mode: &str,
    theme_id: Option<&str>,
    theme_css: Option<&str>,
) -> String {
    build_standalone_html_with_base_dir(
        markdown,
        rendered_body_html,
        mode,
        theme_id,
        theme_css,
        None,
    )
}

pub fn build_standalone_html_with_base_dir(
    markdown: &str,
    rendered_body_html: Option<&str>,
    mode: &str,
    theme_id: Option<&str>,
    theme_css: Option<&str>,
    base_dir: Option<&Path>,
) -> String {
    let (html, client_render_scripts) = build_standalone_html_parts(
        markdown,
        rendered_body_html,
        mode,
        theme_id,
        theme_css,
        base_dir,
    );
    insert_before_closing_body(&html, &client_render_scripts)
}

/// `</body>` の直前（最後の出現位置）に `insertion` を差し込む
fn insert_before_closing_body(html: &str, insertion: &str) -> String {
    if insertion.is_empty() {
        return html.to_string();
    }
    match html.rfind("\n</body>") {
        Some(idx) => format!("{}{}{}", &html[..idx], insertion, &html[idx..]),
        None => format!("{}{}", html, insertion),
    }
}

/// スタンドアロン HTML 本体と、CLI 出力用の数式・図表描画スクリプト（不要なら空）を分けて返す。
/// スライドショー出力は末尾のスクリプトを差し替えるため、描画スクリプトは最後に別途差し込む
fn build_standalone_html_parts(
    markdown: &str,
    rendered_body_html: Option<&str>,
    mode: &str,
    theme_id: Option<&str>,
    theme_css: Option<&str>,
    base_dir: Option<&Path>,
) -> (String, String) {
    let compiled = compile_lecture_markdown_with_image_mode(
        markdown,
        mode,
        theme_id,
        base_dir,
        ImageMode::DataUri,
        theme_css.and_then(code_theme_from_css),
    );
    let raw_body = rendered_body_html
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&compiled.html);

    // 渡された HTML 内に残っているローカル画像パスもすべて Base64 Data URI に変換
    let body_content = embed_local_images_in_html(raw_body, base_dir);
    // `style="background-image:url(...)"` のようにインラインスタイルから参照されたローカル画像も埋め込む
    let body_content = crate::embed::embed_local_style_attr_urls(&body_content, base_dir);

    // GUI は KaTeX / Mermaid を描画済みの HTML を渡す。CLI など未描画の場合のみ描画スクリプトを埋め込む
    let is_prerendered = rendered_body_html.is_some_and(|s| !s.trim().is_empty());
    let client_render_scripts = if is_prerendered {
        String::new()
    } else {
        build_client_render_scripts(&body_content)
    };

    let effective_theme_id = theme_id
        .filter(|s| !s.trim().is_empty())
        .or(compiled.theme.as_deref())
        .unwrap_or("handout");

    // テーマ・カスタム CSS の `url(...)` が指すローカルの画像・フォントも埋め込む（Markdown ファイルの場所が基準）
    let custom_theme_style = crate::embed::embed_local_css_urls(theme_css.unwrap_or(""), base_dir);
    let custom_theme_style = custom_theme_style.as_str();

    let title = if compiled.title.is_empty() {
        "Lectern 講義資料"
    } else {
        &compiled.title
    };

    let page_css = if mode == "slide" {
        concat!(
            include_str!("../assets/export/page-slide.css"),
            "\n",
            include_str!("../assets/export/slide-layouts.css")
        )
    } else {
        include_str!("../assets/export/page-document.css")
    };

    let frontmatter = parse_frontmatter(markdown).0;
    let enable_doc_toc = mode == "document" && frontmatter.toc;
    let enable_code_copy = frontmatter.code_copy;

    let doc_toc_css = if enable_doc_toc {
        include_str!("../assets/export/doc-toc.css")
    } else {
        ""
    };

    let doc_toc_markup_and_script = if enable_doc_toc {
        include_str!("../assets/export/doc-toc.html")
    } else {
        ""
    };

    let favicon_data_uri = build_embedded_favicon_data_uri(mode);
    let doc_lang = if frontmatter.lang.is_empty() {
        "ja"
    } else {
        frontmatter.lang.as_str()
    };
    let slide_live_region = if mode == "slide" {
        r#"
  <div id="slide-live-region" class="visually-hidden" aria-live="polite" aria-atomic="true"></div>"#
    } else {
        ""
    };
    let code_copy_script = if enable_code_copy {
        include_str!("../assets/export/code-copy.html")
    } else {
        ""
    };

    let doc_lang = escape_html(doc_lang);
    let title = escape_html(title);
    let mode = escape_html(mode);
    let theme_id = escape_html(effective_theme_id);
    let html = render_template(
        STANDALONE_TEMPLATE,
        &[
            ("doc_lang", &doc_lang),
            ("title", &title),
            ("favicon_data_uri", &favicon_data_uri),
            ("katex_inlined_css", INLINED_KATEX_CSS),
            ("page_css", page_css),
            ("doc_toc_css", doc_toc_css),
            ("custom_theme_style", custom_theme_style),
            ("mode", &mode),
            ("theme_id", &theme_id),
            ("body_content", &body_content),
            ("slide_live_region", slide_live_region),
            ("doc_toc_markup_and_script", doc_toc_markup_and_script),
            ("code_copy_script", code_copy_script),
        ],
    );
    (html, client_render_scripts)
}

/// Web ブラウザ上で全画面・16:9 スケール対応のスライドショーとしてプレゼン再生できる
/// 100% 自己完結型スタンドアロン HTML を生成する
pub fn build_slideshow_html_with_base_dir(
    markdown: &str,
    rendered_body_html: Option<&str>,
    theme_id: Option<&str>,
    theme_css: Option<&str>,
    base_dir: Option<&Path>,
) -> String {
    let (base_html, client_render_scripts) = build_standalone_html_parts(
        markdown,
        rendered_body_html,
        "slide",
        theme_id,
        theme_css,
        base_dir,
    );

    let slideshow_css = include_str!("../assets/export/slideshow-head.html");

    let slideshow_hud_and_script = include_str!("../assets/export/slideshow-body.html");

    let with_body_cls = base_html.replacen(
        "<body class=\"mode-slide ",
        "<body class=\"mode-slide mode-slideshow ",
        1,
    );
    let with_css = with_body_cls.replacen("</head>", slideshow_css, 1);

    let with_hud = if let Some(script_idx) = with_css.rfind("  <script>") {
        format!(
            "{}{}\n</html>",
            &with_css[..script_idx],
            slideshow_hud_and_script
        )
    } else {
        with_css.replacen("</body>", slideshow_hud_and_script, 1)
    };
    insert_before_closing_body(&with_hud, &client_render_scripts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_speaker_notes_single_multiline_and_fences() {
        let slide = r#"# アルゴリズム入門

本文のテキストです。インラインコード `<!-- note: ignore inline -->` はそのまま残します。

<!-- note: ここで受講者に質問を投げかける -->

```markdown
<!-- note: コードブロック内のノートは抽出しない -->
```

<!-- NOTES:
1. 30秒考える時間を取る
2. 回答例を2つ紹介する
-->

<!-- 通常のHTMLコメントは無視する -->
"#;

        let (cleaned, notes) = extract_speaker_notes(slide);

        assert!(cleaned.contains("# アルゴリズム入門"));
        assert!(cleaned.contains("`<!-- note: ignore inline -->`"));
        assert!(cleaned.contains("<!-- note: コードブロック内のノートは抽出しない -->"));
        assert!(cleaned.contains("<!-- 通常のHTMLコメントは無視する -->"));
        assert!(!cleaned.contains("ここで受講者に質問を投げかける"));
        assert!(!cleaned.contains("30秒考える時間を取る"));

        assert_eq!(
            notes,
            "ここで受講者に質問を投げかける\n\n1. 30秒考える時間を取る\n2. 回答例を2つ紹介する"
        );
    }

    #[test]
    fn test_slide_mode_attaches_escaped_speaker_notes_without_rendering_on_slide() {
        let md = r#"---
title: スピーカーノートテスト
---

# スライド1

スライド本文です。

<!-- note: 重要ポイント: "A < B & C" を口頭補足 -->

---

# スライド2

ノートなしのスライド。
"#;

        let compiled = compile_lecture_markdown(md, "slide");
        // Frontmatter 表紙スライド (1ページ目) + 本文2スライド = 3スライド
        assert_eq!(compiled.slide_count, 3);
        assert!(compiled.html.contains(
            r#"<section class="lecture-slide lecture-title-slide" data-slide-index="0" aria-roledescription="スライド" aria-label="スライド 1 / 3" data-cover="plain"><div class="cover-body">"#
        ));
        assert!(
            compiled.html.contains(
                r#"data-slide-index="1" aria-roledescription="スライド" aria-label="スライド 2 / 3" data-speaker-note="重要ポイント: &quot;A &lt; B &amp; C&quot; を口頭補足""#
            ),
            "html={}",
            compiled.html
        );
        // ノート本文がスライドの可視要素として出力されていないこと
        assert!(!compiled.html.contains("<p>重要ポイント:"));
        // 3枚目（本文2スライド目）はノートなしのため data-speaker-note 属性を付けない
        assert!(compiled.html.contains(
            r#"data-slide-index="2" aria-roledescription="スライド" aria-label="スライド 3 / 3">"#
        ));

        // Frontmatter なしの Markdown では表紙スライドを追加しない
        let no_fm = compile_lecture_markdown("# 本文1\n---\n# 本文2\n", "slide");
        assert_eq!(no_fm.slide_count, 2);
        assert!(!no_fm.html.contains("lecture-title-slide"));
    }

    #[test]
    fn test_split_slides_respects_code_fences() {
        let md = r#"# Slide 1

```yaml
---
key: value
---
```

````markdown
---
nested: true
---
````

~~~
---
~~~

---

# Slide 2

Body 2

---

# Slide 3
"#;

        let slides = split_slides(md);
        assert_eq!(slides.len(), 3);
        assert!(slides[0].contains("# Slide 1"));
        assert!(slides[0].contains("key: value"));
        assert!(slides[0].contains("nested: true"));
        assert!(slides[1].contains("# Slide 2"));
        assert!(slides[2].contains("# Slide 3"));
    }

    #[test]
    fn test_slideshow_html_contains_notes_toc_help_overview_transitions_and_is_offline() {
        let md = r#"---
course: ソフトウェア工学
title: プレゼン最適化テスト
theme: midnight
---

# はじめに

- [ ] タスク1
- [x] タスク2

<!-- notes: 導入は2分以内で話す -->

---

# アーキテクチャ

```mermaid
flowchart LR
  A --> B
```
"#;

        let html = build_slideshow_html_with_base_dir(md, None, Some("midnight"), None, None);

        // スライドショー基本構造 & テーマ
        assert!(html.contains("mode-slideshow"));
        assert!(html.contains("data-lecture-theme=\"midnight\""));

        // スピーカーノート抽出 & ドロワー
        assert!(html.contains(r#"data-speaker-note="導入は2分以内で話す""#));
        assert!(html.contains(r#"id="ss-notes-drawer""#));
        assert!(html.contains(r#"id="ss-notes-toggle""#));

        // オーバービュー（タイトルプレビュー付き）& 目次/スライドジャンプ
        assert!(html.contains(r#"id="ss-overview""#));
        assert!(html.contains("slide-thumb-caption"));
        assert!(html.contains("slide-thumb-title"));
        assert!(html.contains(r#"id="ss-toc-menu""#));
        assert!(html.contains(r#"id="ss-toc-list""#));

        // キーボードショートカットヘルプオーバーレイ (?)
        assert!(html.contains(r#"id="ss-help-overlay""#));
        assert!(html.contains(r#"id="ss-help-toggle""#));

        // エッジホバーナビゲーション & prefers-reduced-motion 対応トランジション
        assert!(html.contains(r#"id="ss-edge-prev""#));
        assert!(html.contains(r#"id="ss-edge-next""#));
        assert!(html.contains("prefers-reduced-motion: no-preference"));
        assert!(html.contains("prefers-reduced-motion: reduce"));

        // 100% スタンドアロンオフライン（外部CDNなし・Base64 KaTeXフォント内包）
        assert!(html.contains("data:font/woff2;base64,"));
        assert!(!html.contains("https://cdn."));
        assert!(!html.contains("http://cdn."));
        assert!(!html.contains("<script src="));
        assert!(!html.contains(r#"<link rel="stylesheet""#));
    }

    #[test]
    fn test_pagebreak_conversion_and_code_fence_preservation() {
        let md = r#"# 第1章

最初のページの内容です。

<!-- pagebreak -->

# 第2章

<!-- PAGE-BREAK -->

```markdown
<!-- pagebreak -->
<!-- page-break -->
```

~~~html
<!-- PAGEBREAK -->
~~~

最後の段落です。
"#;

        let compiled = compile_lecture_markdown(md, "document");
        let break_div = r#"<div class="lecture-page-break" aria-hidden="true"></div>"#;
        // コードフェンス外の2か所のみ変換される
        assert_eq!(compiled.html.matches(break_div).count(), 2);
        // コードフェンス内はそのまま保持される（HTMLエスケープされた形でコードブロック内に存在）
        assert!(compiled.html.contains("pagebreak"));
        assert!(compiled.html.contains("PAGEBREAK"));

        // スタンドアロン HTML にスクリーン用ラベルと印刷用改ページ CSS が含まれる
        let standalone = build_standalone_html(md, None, "document", None, None);
        assert!(standalone.contains(".lecture-page-break"));
        assert!(standalone.contains("ページ区切り"));
        assert!(standalone.contains("page-break-after: always;"));
        assert!(standalone.contains("break-after: page;"));
    }

    #[test]
    fn test_document_auto_toc_markup_script_and_slide_mode_exclusion() {
        // デフォルト（toc 未指定）ではドキュメントモードで自動目次を出力する
        let md_default = r#"---
title: 自動目次デフォルトONテスト
---

# 第1章 基礎

# 第2章 応用
"#;
        let default_html = build_standalone_html(md_default, None, "document", None, None);
        assert!(default_html.contains(r#"id="doc-toc-toggle""#));
        assert!(default_html.contains(r#"id="doc-toc-drawer""#));

        // toc: false を明示した場合は出力しない
        let md_false = "---\ntitle: 目次OFF\ntoc: false\n---\n# A\n# B\n";
        let false_html = build_standalone_html(md_false, None, "document", None, None);
        assert!(!false_html.contains(r#"id="doc-toc-toggle""#));
        assert!(!false_html.contains(r#"id="doc-toc-drawer""#));

        // toc: true 明示指定でもドキュメントモードで自動目次を出力する
        let md = r#"---
title: 自動目次テスト
toc: true
---

# 第1章 データベース設計

## 1.1 正規化

### 1.1.1 第1正規形

# 第2章 インデックス
"#;

        let doc_html = build_standalone_html(md, None, "document", None, None);
        assert!(doc_html.contains(r#"id="doc-toc-toggle""#));
        assert!(doc_html.contains("☰ 目次"));
        assert!(doc_html.contains(r#"id="doc-toc-drawer""#));
        assert!(doc_html.contains(r#"id="doc-toc-list""#));
        assert!(doc_html.contains("var(--doc-toc-bg)"));
        assert!(doc_html.contains(r#"querySelectorAll("h1, h2, h3")"#));
        assert!(doc_html.contains("headings.length < 2"));
        assert!(doc_html.contains(r#"e.key === "Escape""#));
        assert!(doc_html.contains(r#"e.key.toLowerCase() === "m""#));
        assert!(doc_html.contains("scrollIntoView"));
        assert!(doc_html.contains(".doc-toc-toggle,\n          .doc-toc-drawer"));
        assert!(!doc_html.contains("<script src="));
        assert!(!doc_html.contains("https://cdn."));

        // slide モードでは toc: true でもドキュメント用自動目次を注入しない
        let slide_html = build_standalone_html(md, None, "slide", None, None);
        assert!(!slide_html.contains(r#"id="doc-toc-toggle""#));
        assert!(!slide_html.contains(r#"id="doc-toc-drawer""#));
    }

    #[test]
    fn test_standalone_html_embeds_distinct_base64_favicons_for_document_and_slide() {
        let md = "# Favicon Test\n\nContent\n\n---\n\n# Slide 2";
        let doc_html = build_standalone_html(md, None, "document", None, None);
        let slide_html = build_standalone_html(md, None, "slide", None, None);
        let slideshow_html = build_slideshow_html_with_base_dir(md, None, None, None, None);

        let doc_uri = build_embedded_favicon_data_uri("document");
        let slide_uri = build_embedded_favicon_data_uri("slide");

        assert!(doc_uri.starts_with("data:image/svg+xml;base64,"));
        assert!(slide_uri.starts_with("data:image/svg+xml;base64,"));
        assert_ne!(doc_uri, slide_uri);

        // Decode Base64 payloads to verify valid SVG markup
        let doc_b64 = doc_uri.strip_prefix("data:image/svg+xml;base64,").unwrap();
        let slide_b64 = slide_uri
            .strip_prefix("data:image/svg+xml;base64,")
            .unwrap();
        let doc_svg = String::from_utf8(
            base64::engine::general_purpose::STANDARD
                .decode(doc_b64)
                .unwrap(),
        )
        .unwrap();
        let slide_svg = String::from_utf8(
            base64::engine::general_purpose::STANDARD
                .decode(slide_b64)
                .unwrap(),
        )
        .unwrap();
        assert!(doc_svg.starts_with("<svg ") && doc_svg.ends_with("</svg>"));
        assert!(slide_svg.starts_with("<svg ") && slide_svg.ends_with("</svg>"));

        let expected_doc_tag = format!(
            r#"<link rel="icon" type="image/svg+xml" href="{}" />"#,
            doc_uri
        );
        let expected_slide_tag = format!(
            r#"<link rel="icon" type="image/svg+xml" href="{}" />"#,
            slide_uri
        );

        assert!(doc_html.contains(&expected_doc_tag));
        assert!(slide_html.contains(&expected_slide_tag));
        assert!(slideshow_html.contains(&expected_slide_tag));
    }

    #[test]
    fn test_standalone_html_semantic_accessibility_features() {
        let md = r#"---
title: アクセシビリティ講義
lang: en
toc: true
---

# 第1章 概要

> [!NOTE]
> スクリーンリーダー向けの補足です。

| 項目 | 値 |
| --- | --- |
| A | 1 |

- [x] 完了タスク

```rust
fn main() {}
```

```mermaid
graph LR
  accTitle: 処理フロー図
  A[入力] --> B[出力]
```

---

# 第2章 詳細
"#;

        let doc_html = build_standalone_html(md, None, "document", None, None);
        assert!(doc_html.contains(r#"<html lang="en">"#));
        assert!(doc_html.contains(
            r##"<a href="#main-content" class="skip-link visually-hidden">本文へスキップ</a>"##
        ));
        assert!(doc_html.contains(r#"<main id="main-content" tabindex="-1">"#));
        assert!(
            doc_html.contains(r#"<aside class="callout callout-note" aria-label="NOTE / 補足">"#)
        );
        assert!(doc_html.contains(r#"<span aria-hidden="true">📘</span> NOTE / 補足"#));
        assert!(doc_html.contains(r#"<th scope="col">項目</th>"#));
        assert!(doc_html.contains(r#"<th scope="col">値</th>"#));
        assert!(doc_html.contains(r#"aria-label="タスクの完了状態""#));
        assert!(doc_html.contains(r#"<figure class="code-block-wrapper" role="figure" aria-label="コードブロック (RUST)">"#));
        assert!(doc_html.contains(r#"<span class="code-block-lang">RUST</span>"#));
        assert!(doc_html
            .contains(r#"class="code-copy-btn" command="--copy" commandfor="lectern-code-1""#));
        assert!(doc_html.contains(r#"<pre id="lectern-code-1""#));
        assert!(doc_html.contains("navigator.clipboard.writeText"));
        assert!(doc_html.contains("document.execCommand"));
        assert!(doc_html.contains(
            r#"<figure class="mermaid-container" role="figure" aria-label="処理フロー図""#
        ));
        assert!(doc_html.contains(r#"aria-label="目次リンク""#));
        assert!(doc_html.contains("prefers-reduced-motion: reduce"));

        let slide_html = build_standalone_html(md, None, "slide", None, None);
        assert!(slide_html.contains(r#"aria-roledescription="スライド""#));
        assert!(slide_html.contains(r#"aria-label="スライド 1 / 3""#));
        assert!(slide_html.contains(r#"lecture-title-slide"#));
        assert!(slide_html.contains(r#"id="slide-live-region""#));
        assert!(slide_html.contains(r#"aria-live="polite""#));
    }

    #[test]
    fn test_slideshow_presenter_view_sync_timer_and_offline() {
        let md = r#"---
title: 発表者ビューテスト
---

# スライド1

内容1

<!-- note: ここではタイマーを確認しながら3分で話す -->

---

# スライド2

内容2
"#;

        let html = build_slideshow_html_with_base_dir(md, None, Some("handout"), None, None);

        // HUD ボタン & ショートカットヘルプ
        assert!(html.contains(r#"id="ss-presenter-toggle""#));
        assert!(html.contains("🎙 発表者"));
        assert!(html.contains("<kbd>P</kbd>"));

        // ?presenter=1 モード & 2ウィンドウ同期 (BroadcastChannel + localStorage フォールバック)
        assert!(html.contains("?presenter=1"));
        assert!(html.contains("BroadcastChannel"));
        assert!(html.contains("lectern-slideshow-sync"));
        assert!(html.contains("localStorage"));
        assert!(html.contains(r#"addEventListener("storage""#));

        // 発表者ダッシュボード要素（現在スライド・次スライド・ノート・タイマー・時計・前後操作）
        assert!(html.contains(r#"id="ss-presenter-dashboard""#));
        assert!(html.contains(r#"id="presenter-current-stage""#));
        assert!(html.contains(r#"id="presenter-next-stage""#));
        assert!(html.contains("最終スライド"));
        assert!(html.contains(r#"id="presenter-notes-body""#));
        assert!(html.contains(r#"id="presenter-timer""#));
        assert!(html.contains("00:00:00"));
        assert!(html.contains(r#"id="presenter-timer-toggle""#));
        assert!(html.contains(r#"id="presenter-timer-reset""#));
        assert!(html.contains(r#"id="presenter-clock""#));
        assert!(html.contains(r#"id="presenter-prev""#));
        assert!(html.contains(r#"id="presenter-next""#));

        // 100% オフライン
        assert!(!html.contains("https://cdn."));
        assert!(!html.contains("<script src="));
        assert!(!html.contains(r#"<link rel="stylesheet""#));
    }

    #[test]
    fn test_code_copy_frontmatter_default_on_and_opt_out() {
        let md_default = "---\ntitle: デフォルトON\n---\n\n```rust\nfn main() {}\n```\n";
        let default_html = build_standalone_html(md_default, None, "document", None, None);
        assert!(default_html.contains(r#"<span class="code-block-lang">RUST</span>"#));
        assert!(default_html
            .contains(r#"class="code-copy-btn" command="--copy" commandfor="lectern-code-1""#));
        assert!(default_html.contains(r#"<pre id="lectern-code-1""#));
        assert!(default_html.contains("navigator.clipboard.writeText"));

        let md_off = "---\ntitle: コピーOFF\ncode_copy: false\n---\n\n```rust\nfn main() {}\n```\n";
        let off_compiled = compile_lecture_markdown(md_off, "document");
        assert!(off_compiled
            .html
            .contains(r#"<span class="code-block-lang">RUST</span>"#));
        assert!(!off_compiled.html.contains("code-copy-btn"));
        assert!(!off_compiled.html.contains("lectern-code-1"));

        let off_html = build_standalone_html(md_off, None, "document", None, None);
        assert!(off_html.contains(r#"<span class="code-block-lang">RUST</span>"#));
        assert!(!off_html.contains(r#"class="code-copy-btn""#));
        assert!(!off_html.contains(r#"command="--copy""#));
        assert!(!off_html.contains("navigator.clipboard.writeText"));

        let md_alias_off = "---\ntitle: 別名OFF\ncode-copy: off\n---\n\n```python\nprint(1)\n```\n";
        let alias_off_html = build_standalone_html(md_alias_off, None, "slide", None, None);
        assert!(alias_off_html.contains(r#"<span class="code-block-lang">PYTHON</span>"#));
        assert!(!alias_off_html.contains(r#"class="code-copy-btn""#));
        assert!(!alias_off_html.contains(r#"command="--copy""#));
        assert!(!alias_off_html.contains("navigator.clipboard.writeText"));
    }

    #[test]
    fn test_preview_uses_asset_urls_and_export_restores_data_uris() {
        let tmp = std::env::temp_dir().join(format!("lectern_asset_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("images dir")).unwrap();
        let png = b"\x89PNG\r\n\x1a\nfake";
        fs::write(tmp.join("images dir").join("図 1.png"), png).unwrap();
        let outside =
            std::env::temp_dir().join(format!("lectern_asset_out_{}.png", std::process::id()));
        fs::write(&outside, png).unwrap();

        let md = format!(
            "![a](<images dir/図 1.png>)\n\n<img src=\"images dir/図 1.png\">\n\n![b]({})\n",
            outside.display()
        );

        // プレビュー: base_dir 配下は asset URL、配下外は Data URI にフォールバック
        let preview = compile_lecture_markdown_for_preview(&md, "document", None, Some(&tmp), None);
        assert_eq!(
            preview.html.matches(ASSET_URL_PREFIX).count(),
            2,
            "html={}",
            preview.html
        );
        assert_eq!(
            preview.html.matches("data:image/png;base64,").count(),
            1,
            "html={}",
            preview.html
        );

        // 出力: プレビュー HTML 内の asset URL を元ファイルの Data URI に戻す
        let exported = embed_local_images_in_html(&preview.html, Some(&tmp));
        assert!(!exported.contains(ASSET_URL_PREFIX), "html={}", exported);
        assert_eq!(
            exported.matches("data:image/png;base64,").count(),
            3,
            "html={}",
            exported
        );

        // 出力用コンパイルは従来どおり Data URI のみ
        let doc = compile_lecture_markdown_with_options(&md, "document", None, Some(&tmp));
        assert!(!doc.html.contains(ASSET_URL_PREFIX));

        let _ = fs::remove_dir_all(&tmp);
        let _ = fs::remove_file(&outside);
    }

    #[test]
    fn test_path_to_asset_url_matches_convert_file_src_encoding() {
        let url = path_to_asset_url(Path::new("/Users/me/講義 #1/a(1).png"));
        assert_eq!(
            url,
            format!(
                "{}%2FUsers%2Fme%2F%E8%AC%9B%E7%BE%A9%20%231%2Fa(1).png",
                ASSET_URL_PREFIX
            )
        );
        let back = resolve_local_image_path(&url, None);
        assert!(back.is_none(), "non-existent asset path must not resolve");
    }

    #[test]
    fn test_cli_output_embeds_client_renderers_only_when_needed() {
        let md = "# T\n\n数式 $E=mc^2$\n\n```mermaid\nflowchart LR\n  A --> B\n```\n";
        let html = build_standalone_html_with_base_dir(md, None, "document", None, None, None);
        if !KATEX_JS.is_empty() {
            assert!(
                html.contains("data-lectern-rendered"),
                "init script missing"
            );
            assert!(html.contains("katex.render"));
        }
        if !MERMAID_JS.is_empty() {
            assert!(html.contains("lectern-mermaid-"));
        }

        // GUI 出力（描画済み HTML あり）にはライブラリを埋め込まない
        let prerendered = build_standalone_html_with_base_dir(
            md,
            Some("<p><span class=\"math-inline\"><span class=\"katex\">E</span></span></p>"),
            "document",
            None,
            None,
            None,
        );
        assert!(!prerendered.contains("data-lectern-rendered"));
        assert!(prerendered.len() < html.len() || KATEX_JS.is_empty());

        // 数式も図もない文書には何も埋め込まない
        let plain = build_standalone_html_with_base_dir(
            "# Plain\n\ntext",
            None,
            "document",
            None,
            None,
            None,
        );
        assert!(!plain.contains("data-lectern-rendered"));
    }

    #[test]
    fn test_cli_output_embeds_mermaid_math_only_for_diagrams_with_math() {
        // node_modules があるのに空なら、build.rs でのまとめ処理が失敗している
        assert_eq!(MERMAID_MATH_JS.is_empty(), MERMAID_JS.is_empty());
        if MERMAID_MATH_JS.is_empty() {
            return;
        }
        let build =
            |md: &str| build_standalone_html_with_base_dir(md, None, "document", None, None, None);
        let bundle = "var lecternMermaidMath";
        assert!(MERMAID_MATH_JS.contains(bundle));
        let with_math = build("```mermaid\nflowchart LR\n  A[\"$$x^2$$\"] --> B\n```\n");
        assert!(with_math.contains(bundle));
        let outside = build("```mermaid\nflowchart LR\n  A --> B\n```\n\n$$x^2$$\n");
        assert!(!outside.contains(bundle));
    }

    #[test]
    fn test_slideshow_keeps_client_render_script_after_hud() {
        let md = "# A\n\n$x^2$\n\n---\n\n# B\n";
        let html = build_slideshow_html_with_base_dir(md, None, None, None, None);
        assert!(html.contains("slideshow-hud"));
        if !KATEX_JS.is_empty() {
            let init = html
                .find("data-lectern-rendered")
                .expect("init script must survive");
            let hud = html.find("slideshow-hud").unwrap();
            assert!(init > hud, "render script must come after the HUD");
        }
        assert!(html.trim_end().ends_with("</html>"));
    }

    #[test]
    fn test_frontmatter_eof_close_and_block_scalars() {
        // 閉じの --- がファイル末尾（改行なし）
        let (meta, body) = parse_frontmatter("---\ntitle: 末尾\ntheme: academic\n---");
        assert_eq!(meta.title, "末尾");
        assert_eq!(meta.theme.as_deref(), Some("academic"));
        assert_eq!(body, "");

        // 空のフロントマター
        let (meta, body) = parse_frontmatter("---\n---\n# 本文\n");
        assert!(meta.title.is_empty());
        assert_eq!(body, "# 本文\n");

        // ブロックスカラー（| は改行保持、> は空白で連結）と CRLF
        let md = "---\r\ntitle: \"引用: あり\"\r\ndescription: |\r\n  1行目\r\n  2行目\r\n\r\nsubtitle: >\r\n  折り畳み\r\n  される\r\n\r\n  段落2\r\n# comment: ignored\r\nauthor: 担当\r\n---\r\n本文\r\n";
        let (meta, body) = parse_frontmatter(md);
        assert_eq!(meta.title, "引用: あり");
        assert_eq!(meta.description, "1行目\n2行目");
        assert_eq!(meta.subtitle, "折り畳み される\n段落2");
        assert_eq!(meta.author, "担当");
        assert_eq!(body, "本文\n");

        // 入れ子のインデント行はトップレベルのキーとして扱わない
        let (meta, _) = parse_frontmatter("---\nextra:\n  title: nested\ntitle: top\n---\n");
        assert_eq!(meta.title, "top");

        // 閉じがない場合は全体を本文として扱う（従来どおり）
        let (meta, body) = parse_frontmatter("---\ntitle: x\n\n# 本文");
        assert!(meta.title.is_empty());
        assert!(body.starts_with("---\ntitle: x"));
    }

    #[test]
    fn test_frontmatter_mode() {
        assert_eq!(
            frontmatter_mode("---\nmode: slide\n---\n"),
            Some("slide".into())
        );
        assert_eq!(
            frontmatter_mode("---\nmode: Slides\n---\n"),
            Some("slide".into())
        );
        assert_eq!(
            frontmatter_mode("---\nmode: document\n---\n"),
            Some("document".into())
        );
        assert_eq!(frontmatter_mode("---\nmode: poster\n---\n"), None);
        assert_eq!(frontmatter_mode("# no frontmatter"), None);
        assert_eq!(
            compile_lecture_markdown("---\nmode: slide\n---\n# A", "document")
                .mode
                .as_deref(),
            Some("slide")
        );
    }

    #[test]
    fn test_duplicate_title_heading_is_omitted_in_document_mode() {
        let body = "\n# 第1回：分割統治法と漸化式の解析\n\n本文\n";
        assert_eq!(
            strip_duplicate_title_heading(body, "第1回 分割統治法と漸化式の解析"),
            (
                "\n\n本文\n".to_string(),
                Some("# 第1回：分割統治法と漸化式の解析\n".to_string())
            )
        );
        // 内容が違う / H2 / 本文の途中の H1 は残す
        let unchanged = |s: &str| (s.to_string(), None);
        assert_eq!(
            strip_duplicate_title_heading(body, "第2回 別の話"),
            unchanged(body)
        );
        let h2 = "## 第1回 分割統治法\n";
        assert_eq!(
            strip_duplicate_title_heading(h2, "第1回 分割統治法"),
            unchanged(h2)
        );
        let later = "前置き\n\n# 第1回 分割統治法\n";
        assert_eq!(
            strip_duplicate_title_heading(later, "第1回 分割統治法"),
            unchanged(later)
        );
        assert_eq!(strip_duplicate_title_heading(body, ""), unchanged(body));

        let md = "---\ntitle: Intro to *Rust*\n---\n# Intro to Rust\n\nText\n";
        let doc = compile_lecture_markdown(md, "document").html;
        assert_eq!(doc.matches("Intro to").count(), 1, "{doc}");
        let slide = compile_lecture_markdown(md, "slide").html;
        assert!(
            slide.matches("Intro to").count() >= 2,
            "slides keep the heading"
        );
    }

    #[test]
    fn heading_ids_are_unique_and_shared_between_modes() {
        let md = "---\ntitle: 第1回 導入\n---\n# 第1回：導入\n\n[移動](#演習-1)\n\n---\n\n## 演習\n\n---\n\n## 演習\n\n```html\n<h2>演習</h2>\n```\n";
        for mode in ["document", "slide"] {
            let html = compile_lecture_markdown(md, mode).html;
            for id in ["第1回導入", "演習", "演習-1"] {
                assert_eq!(
                    html.matches(&format!(r#" id="{id}""#)).count(),
                    1,
                    "{mode} {id}: {html}"
                );
            }
            assert!(!html.contains(r#"id="演習-2""#), "{html}");
        }
        // 本文にタイトルと同じ見出しがなければ、タイトル自身へリンクできる
        for mode in ["document", "slide"] {
            let html = compile_lecture_markdown("---\ntitle: 導入\n---\n## 本文\n", mode).html;
            assert!(html.contains(r#"<h1 id="導入""#), "{html}");
        }
    }

    #[test]
    fn test_missing_local_images_are_reported() {
        let tmp = std::env::temp_dir().join(format!("lectern_missing_img_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        fs::write(
            tmp.join("ok.png"),
            [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A],
        )
        .unwrap();
        let md = "![a](ok.png)\n\n![b](images/nope.png)\n\n![c](https://example.com/x.png)\n\n<img src=\"raw missing.jpg\">\n\n![d](images/nope.png)\n";
        let res = compile_lecture_markdown_with_options(md, "document", None, Some(&tmp));
        assert_eq!(
            res.missing_images,
            vec!["images/nope.png", "raw missing.jpg"]
        );

        // base_dir が無い（未保存の新規ファイルなど）場合は判定しない
        let res = compile_lecture_markdown(md, "document");
        assert!(res.missing_images.is_empty());
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn slide_layout_directives_backgrounds_and_columns_reach_the_html() {
        let md = "---\ntitle: T\npaginate: false\n---\n<!-- layout: cover -->\n<!-- _class: lead -->\n# 扉\n---\n![bg left:30%](https://example.com/a.png)\n# 分割\n---\n<!-- columns: 1:2 -->\n# 比較\nL\n<!-- column -->\nR\n";
        let html = compile_lecture_markdown(md, "slide").html;
        assert!(html.contains(r#"class="lecture-slide lead" data-slide-index="1""#));
        assert!(html.contains(r#"data-layout="cover""#));
        assert!(
            !html.contains("layout: cover"),
            "ディレクティブのコメントは出力しない"
        );
        assert!(html.contains(r#"class="lecture-slide has-bg bg-split bg-split-left""#));
        assert!(html.contains("--bg-split:30%;"));
        assert!(html.contains(r#"<img class="slide-bg-img" src="https://example.com/a.png""#));
        assert!(html.contains(r#"grid-template-columns:minmax(0, 1fr) minmax(0, 2fr)"#));
        assert!(html.contains(r#"<div class="slide-column"><p>R</p>"#));
        assert!(
            !html.contains(" / 4</span>"),
            "フロントマターの paginate: false でページ番号を隠す"
        );

        // ドキュメント形式ではレイアウト指定を無視し、bg 画像は通常の画像として出す
        let doc = compile_lecture_markdown(md, "document").html;
        assert!(!doc.contains("data-layout"));
        assert!(!doc.contains("slide-columns"));
        assert!(doc.contains(r#"<img src="https://example.com/a.png" alt="">"#));
    }

    #[test]
    fn title_slide_uses_cover_image_options_only_on_the_cover() {
        let md = "---\ntitle: 講義\ncoverImage: https://example.com/c.jpg\ncoverLayout: left:40%\ncoverPosition: center top\n---\n# 本文\n";
        let html = compile_lecture_markdown(md, "slide").html;
        assert!(html.contains(
            r#"class="lecture-slide lecture-title-slide has-bg bg-split bg-split-left" data-slide-index="0""#
        ));
        assert!(html.contains(r#"data-cover="left""#));
        assert!(html.contains("--bg-split:40%;"));
        assert_eq!(html.matches("slide-bg-img").count(), 1, "背景は表紙だけ");
        assert!(html.contains(r#"<h1 id="講義" class="cover-title">講義</h1>"#));

        // ドキュメント形式の見出しは従来どおり
        let doc = compile_lecture_markdown(md, "document").html;
        assert!(doc.contains(r#"<header class="lecture-doc-header">"#));
        assert!(!doc.contains("slide-bg"));
    }

    #[test]
    fn title_slide_carries_cover_colors() {
        let md = "---\ntitle: 講義\ncoverImage: c.jpg\ncoverOverlayColor: #102040\ncover_color: #ffffff\ncoverAccent: \"#fbbf24\"\n---\n# 本文\n";
        let html = compile_lecture_markdown(md, "slide").html;
        assert!(html.contains(r#"data-cover="full" data-cover-color data-cover-accent"#));
        assert!(
            html.contains("--cover-overlay:#102040;--cover-color:#ffffff;--cover-accent:#fbbf24;")
        );
    }
}
