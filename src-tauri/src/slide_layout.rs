//! スライドのレイアウト指定（Marp 準拠 + Lectern 方言）
//!
//! - ディレクティブ: `<!-- _class: lead -->` / `<!-- layout: cover -->` / `<!-- backgroundColor: #123 -->` など、
//!   `key: value` だけからなる HTML コメント。`_` 付きはそのスライドだけ、付かないものは以降のスライドにも引き継ぐ
//!   （Marp と同じ）。ただし `layout` と `columns` は Lectern 独自で、常にそのスライドだけに効く。
//! - 画像キーワード: `![bg right:40%](a.png)` で背景・左右分割、`![w:300](a.png)` で大きさ指定、
//!   `![grayscale](a.png)` などで CSS フィルター。
//! - カラム分割: `<!-- column -->` 行でスライド本文を段組みに分ける（Lectern 独自）。

use std::sync::LazyLock;

use regex::Regex;

use crate::block_scan::{inline_code_end, scan_blocks, LineKind};
use crate::converter::escape_html;

/// 以降のスライドに引き継がれるディレクティブ
#[derive(Debug, Clone, Default)]
pub(crate) struct DirectiveState {
    classes: Vec<String>,
    background_color: Option<String>,
    color: Option<String>,
    paginate: Option<bool>,
    footer: Option<String>,
}

/// 1 枚のスライドに適用するディレクティブ（引き継ぎ分 + そのスライドだけの分を合成したもの）
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct SlideDirectives {
    pub layout: Option<String>,
    pub classes: Vec<String>,
    pub background_color: Option<String>,
    pub color: Option<String>,
    /// ページ番号を表示するか（未指定なら表示）
    pub paginate: bool,
    /// フッターの文言の差し替え（空文字ならフッター文言を出さない）
    pub footer: Option<String>,
    /// カラムの幅の比（`columns: 1:2` → `[1, 2]`）
    pub columns: Vec<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum DirectiveKey {
    Layout,
    Columns,
    Class,
    BackgroundColor,
    Color,
    Paginate,
    Footer,
}

fn parse_directive_key(raw: &str) -> Option<(DirectiveKey, bool)> {
    let (local, name) = match raw.strip_prefix('_') {
        Some(rest) => (true, rest),
        None => (false, raw),
    };
    let key = match name {
        "layout" => DirectiveKey::Layout,
        "columns" => DirectiveKey::Columns,
        "class" => DirectiveKey::Class,
        "backgroundColor" => DirectiveKey::BackgroundColor,
        "color" => DirectiveKey::Color,
        "paginate" => DirectiveKey::Paginate,
        "footer" => DirectiveKey::Footer,
        _ => return None,
    };
    Some((key, local))
}

fn unquote(value: &str) -> &str {
    let v = value.trim();
    for q in ['"', '\''] {
        if v.len() >= 2 && v.starts_with(q) && v.ends_with(q) {
            return &v[1..v.len() - 1];
        }
    }
    v
}

/// CSS のクラス名として安全なトークンだけを残す
fn sanitize_classes(value: &str) -> Vec<String> {
    value
        .split_whitespace()
        .filter(|t| {
            t.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        })
        .map(str::to_string)
        .collect()
}

/// 色の値として安全な文字だけからなる場合に返す（`;` や引用符で style 属性を壊されないように）
fn sanitize_css_value(value: &str) -> Option<String> {
    let v = value.trim();
    // 画像などの読み込み（`url(...)`）は受け付けない
    if v.is_empty() || v.len() > 512 || v.to_ascii_lowercase().contains("url(") {
        return None;
    }
    v.chars()
        .all(|c| c.is_ascii_alphanumeric() || " #(),.%-/+*".contains(c))
        .then(|| v.to_string())
}

fn parse_bool(value: &str) -> bool {
    !matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "false" | "no" | "off" | "0"
    )
}

/// `1:2` / `40 60` / `3/7` をカラム幅の比に変換する
fn parse_column_ratio(value: &str) -> Vec<u32> {
    value
        .split(|c: char| c == ':' || c == '/' || c.is_whitespace())
        .filter(|t| !t.is_empty())
        .map_while(|t| t.trim_end_matches('%').parse::<u32>().ok())
        .filter(|n| *n > 0)
        .take(6)
        .collect()
}

impl DirectiveState {
    /// フロントマターのグローバル指定（`class` / `paginate` / `backgroundColor` / `color` / `footer`）で初期化する
    pub(crate) fn from_frontmatter(entries: &[(String, String)]) -> Self {
        let mut state = Self::default();
        let mut scratch = SlideDirectives::default();
        for (key, value) in entries {
            if let Some((key, false)) = parse_directive_key(key) {
                if !matches!(key, DirectiveKey::Layout | DirectiveKey::Columns) {
                    apply_directive(&mut state, &mut scratch, key, value);
                }
            }
        }
        state
    }

    /// 現在の引き継ぎ状態だけから作るディレクティブ（表紙スライドなどに使う）
    pub(crate) fn current(&self) -> SlideDirectives {
        SlideDirectives {
            layout: None,
            classes: self.classes.clone(),
            background_color: self.background_color.clone(),
            color: self.color.clone(),
            paginate: self.paginate.unwrap_or(true),
            footer: self.footer.clone(),
            columns: Vec::new(),
        }
    }
}

/// そのスライドだけの指定。`None` は「引き継ぎ値を使う」
#[derive(Default)]
struct LocalOverrides {
    classes: Option<Vec<String>>,
    background_color: Option<Option<String>>,
    color: Option<Option<String>>,
    paginate: Option<bool>,
    footer: Option<String>,
}

fn apply_directive(
    state: &mut DirectiveState,
    slide: &mut SlideDirectives,
    key: DirectiveKey,
    value: &str,
) {
    let value = unquote(value);
    match key {
        DirectiveKey::Layout => {
            let name = value.trim().to_ascii_lowercase();
            if !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            {
                slide.layout = Some(name);
            }
        }
        DirectiveKey::Columns => slide.columns = parse_column_ratio(value),
        DirectiveKey::Class => state.classes = sanitize_classes(value),
        DirectiveKey::BackgroundColor => state.background_color = sanitize_css_value(value),
        DirectiveKey::Color => state.color = sanitize_css_value(value),
        DirectiveKey::Paginate => state.paginate = Some(parse_bool(value)),
        DirectiveKey::Footer => state.footer = Some(value.to_string()),
    }
}

fn apply_local(
    local: &mut LocalOverrides,
    slide: &mut SlideDirectives,
    key: DirectiveKey,
    value: &str,
) {
    let value = unquote(value);
    match key {
        DirectiveKey::Layout | DirectiveKey::Columns => {
            let mut dummy = DirectiveState::default();
            apply_directive(&mut dummy, slide, key, value);
        }
        DirectiveKey::Class => local.classes = Some(sanitize_classes(value)),
        DirectiveKey::BackgroundColor => local.background_color = Some(sanitize_css_value(value)),
        DirectiveKey::Color => local.color = Some(sanitize_css_value(value)),
        DirectiveKey::Paginate => local.paginate = Some(parse_bool(value)),
        DirectiveKey::Footer => local.footer = Some(value.to_string()),
    }
}

/// コメントの中身が「既知のディレクティブの `key: value` 行」だけからなる場合に、その一覧を返す
fn parse_directive_comment(body: &str) -> Option<Vec<(DirectiveKey, bool, String)>> {
    let mut items = Vec::new();
    for line in body.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let (k, v) = line.split_once(':')?;
        let (key, local) = parse_directive_key(k.trim())?;
        items.push((key, local, v.trim().to_string()));
    }
    (!items.is_empty()).then_some(items)
}

pub(crate) fn is_directive_comment(body: &str) -> bool {
    parse_directive_comment(body).is_some()
}

/// スライドの Markdown からディレクティブのコメント（コードフェンス外・行全体がコメントのもの）を取り除き、
/// そのスライドに適用するディレクティブを返す。引き継ぐ指定は `state` に反映する。
pub(crate) fn extract_directives(
    slide_md: &str,
    state: &mut DirectiveState,
) -> (String, SlideDirectives) {
    let mut slide = SlideDirectives::default();
    let mut local = LocalOverrides::default();
    let mut kept: Vec<&str> = Vec::new();
    let kinds = scan_blocks(slide_md).kinds;
    let lines: Vec<&str> = slide_md.lines().collect();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];
        if kinds[i] != LineKind::Text {
            kept.push(line);
            i += 1;
            continue;
        }
        let trimmed = line.trim();
        if let Some(after_open) = trimmed.strip_prefix("<!--") {
            // 閉じ `-->` まで（複数行可）を集める。閉じの後ろに文字があるものはディレクティブ扱いしない
            let mut body = String::new();
            let mut end = None;
            let mut rest = after_open;
            let mut j = i;
            loop {
                if let Some(pos) = rest.find("-->") {
                    if rest[pos + 3..].trim().is_empty() {
                        body.push_str(&rest[..pos]);
                        end = Some(j);
                    }
                    break;
                }
                body.push_str(rest);
                body.push('\n');
                j += 1;
                if j >= lines.len() {
                    break;
                }
                rest = lines[j].trim();
            }
            if let Some(end_line) = end {
                if let Some(items) = parse_directive_comment(&body) {
                    for (key, is_local, value) in items {
                        if is_local {
                            apply_local(&mut local, &mut slide, key, &value);
                        } else {
                            apply_directive(state, &mut slide, key, &value);
                        }
                    }
                    i = end_line + 1;
                    continue;
                }
            }
        }
        kept.push(line);
        i += 1;
    }

    slide.classes = local.classes.unwrap_or_else(|| state.classes.clone());
    slide.background_color = local
        .background_color
        .unwrap_or_else(|| state.background_color.clone());
    slide.color = local.color.unwrap_or_else(|| state.color.clone());
    slide.paginate = local.paginate.or(state.paginate).unwrap_or(true);
    slide.footer = local.footer.or_else(|| state.footer.clone());

    let mut cleaned = kept.join("\n");
    if slide_md.ends_with('\n') && !cleaned.is_empty() {
        cleaned.push('\n');
    }
    (cleaned, slide)
}

// ---------------------------------------------------------------------------
// 画像キーワード
// ---------------------------------------------------------------------------

static IMAGE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"!\[([^\]\n]*)\](?:\(\s*(<[^>\n]*>|(?:[^\s()]|\([^\s()]*\))+)(?:\s+(?:"[^"\n]*"|'[^'\n]*'|\([^()\n]*\)))?\s*\)|\[([^\]\n]+)\])"#,
    )
    .unwrap()
});

#[derive(Debug, Clone, PartialEq)]
enum BgFit {
    Cover,
    Contain,
    Auto,
    Percent(String),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum SplitSide {
    Left,
    Right,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct BgImage {
    src: String,
    alt: String,
    fit: BgFit,
    filter: String,
    /// `object-position`（表紙画像の `coverPosition`）
    position: Option<String>,
}

/// 背景画像の集まりと、左右分割の指定
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Background {
    images: Vec<BgImage>,
    split: Option<(SplitSide, String)>,
    /// 画像の上に重ねる暗いグラデーションの濃さ（0〜1、表紙の全面画像用）
    overlay: Option<f32>,
}

impl Background {
    pub(crate) fn is_empty(&self) -> bool {
        self.images.is_empty()
    }
}

/// 画像の alt を解析した結果
#[derive(Debug, Default)]
struct ImageKeywords {
    bg: bool,
    split: Option<(SplitSide, String)>,
    fit: Option<BgFit>,
    width: Option<String>,
    height: Option<String>,
    filters: Vec<String>,
    alt: String,
}

impl ImageKeywords {
    fn has_inline_keywords(&self) -> bool {
        self.width.is_some() || self.height.is_some() || !self.filters.is_empty()
    }
}

/// `300` → `300px`、`50%` / `12em` などはそのまま（安全な文字だけ）
fn css_length(value: &str) -> Option<String> {
    let v = value.trim();
    let digits = v
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .count();
    if digits == 0 {
        return None;
    }
    let unit = &v[digits..];
    match unit {
        "" => Some(format!("{}px", &v[..digits])),
        "px" | "%" | "em" | "rem" | "vw" | "vh" => Some(v.to_string()),
        _ => None,
    }
}

fn css_filter(token: &str) -> Option<String> {
    let (name, value) = match token.split_once(':') {
        Some((n, v)) => (n, Some(v)),
        None => (token, None),
    };
    let default = match name {
        "blur" => "10px",
        "brightness" => "1.5",
        "contrast" => "2",
        "grayscale" | "invert" | "sepia" => "1",
        "hue-rotate" => "180deg",
        "opacity" => "0.5",
        "saturate" => "2",
        "drop-shadow" => "0 5px 10px rgba(0,0,0,0.4)",
        _ => return None,
    };
    let value = match value {
        Some(v) if !v.is_empty() => {
            if name == "drop-shadow"
                || !v
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '%' || c == '-')
            {
                return None;
            }
            v
        }
        Some(_) => return None,
        None => default,
    };
    Some(format!("{name}({value})"))
}

fn parse_image_keywords(alt: &str) -> ImageKeywords {
    let mut kw = ImageKeywords::default();
    let tokens: Vec<&str> = alt.split_whitespace().collect();
    kw.bg = tokens.iter().any(|t| t.eq_ignore_ascii_case("bg"));
    let mut rest = Vec::new();

    for token in tokens {
        let lower = token.to_ascii_lowercase();
        if lower == "bg" {
            continue;
        }
        if kw.bg {
            if lower == "left"
                || lower == "right"
                || lower.starts_with("left:")
                || lower.starts_with("right:")
            {
                let (side, size) = match lower.split_once(':') {
                    Some((s, size)) => (s.to_string(), size.to_string()),
                    None => (lower.clone(), "50%".to_string()),
                };
                if let Some(size) = css_length(&size).filter(|s| s.ends_with('%')) {
                    let side = if side == "left" {
                        SplitSide::Left
                    } else {
                        SplitSide::Right
                    };
                    kw.split = Some((side, size));
                    continue;
                }
            }
            match lower.as_str() {
                "cover" => {
                    kw.fit = Some(BgFit::Cover);
                    continue;
                }
                "contain" | "fit" => {
                    kw.fit = Some(BgFit::Contain);
                    continue;
                }
                "auto" => {
                    kw.fit = Some(BgFit::Auto);
                    continue;
                }
                _ => {}
            }
            if lower.ends_with('%') && lower[..lower.len() - 1].parse::<f32>().is_ok() {
                kw.fit = Some(BgFit::Percent(lower.clone()));
                continue;
            }
        } else if let Some((k, v)) = lower.split_once(':') {
            match k {
                "w" | "width" => {
                    if let Some(len) = css_length(v) {
                        kw.width = Some(len);
                        continue;
                    }
                }
                "h" | "height" => {
                    if let Some(len) = css_length(v) {
                        kw.height = Some(len);
                        continue;
                    }
                }
                _ => {}
            }
        }
        if let Some(filter) = css_filter(&lower) {
            kw.filters.push(filter);
            continue;
        }
        rest.push(token);
    }
    kw.alt = rest.join(" ");
    kw
}

fn strip_angle(src: &str) -> &str {
    src.strip_prefix('<')
        .and_then(|s| s.strip_suffix('>'))
        .unwrap_or(src)
}

/// インラインコードと、1 行に収まった HTML コメントの外側だけに `f` を適用する
fn map_outside_code_and_comments(line: &str, f: &mut dyn FnMut(&str) -> String) -> String {
    let bytes = line.as_bytes();
    let mut out = String::new();
    let mut seg_start = 0;
    let mut i = 0;
    while i < bytes.len() {
        let skip_to = if bytes[i] == b'`' {
            inline_code_end(line, i)
        } else if bytes[i..].starts_with(b"<!--") {
            line[i..].find("-->").map(|len| i + len + 3)
        } else {
            i += 1;
            continue;
        };
        match skip_to {
            Some(end) => {
                out.push_str(&f(&line[seg_start..i]));
                out.push_str(&line[i..end]);
                seg_start = end;
                i = end;
            }
            None => i += bytes[i..].iter().take_while(|&&b| b == bytes[i]).count(),
        }
    }
    out.push_str(&f(&line[seg_start..]));
    out
}

/// コード・コメント・数式の外の各行に `f` を適用する
fn map_markdown_text(md: &str, mut f: impl FnMut(&str) -> String) -> String {
    let mut out = String::with_capacity(md.len());
    for (idx, (line, kind)) in md.split('\n').zip(scan_blocks(md).kinds).enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        if kind == LineKind::Text {
            out.push_str(&map_outside_code_and_comments(line, &mut f));
        } else {
            out.push_str(line);
        }
    }
    out
}

/// スライドから `![bg ...](...)` を取り出して背景として返す（その画像だけの行は削除する）
/// 参照形式（`![bg][label]`）の画像は、`link_dest` でリンク先を調べる
pub(crate) fn extract_background(
    md: &str,
    link_dest: impl Fn(&str) -> Option<String>,
) -> (String, Background) {
    let mut bg = Background::default();
    let replaced = map_markdown_text(md, |text| {
        IMAGE_RE
            .replace_all(text, |caps: &regex::Captures| {
                let kw = parse_image_keywords(&caps[1]);
                let src = match (caps.get(2), caps.get(3)) {
                    (Some(src), _) => Some(strip_angle(src.as_str()).to_string()),
                    (_, Some(label)) => link_dest(label.as_str()),
                    _ => None,
                };
                let Some(src) = src.filter(|_| kw.bg) else {
                    return caps[0].to_string();
                };
                if kw.split.is_some() {
                    bg.split = kw.split.clone();
                }
                bg.images.push(BgImage {
                    src,
                    alt: kw.alt,
                    fit: kw.fit.unwrap_or(BgFit::Cover),
                    filter: kw.filters.join(" "),
                    position: None,
                });
                String::new()
            })
            .into_owned()
    });
    if bg.is_empty() {
        return (md.to_string(), bg);
    }
    // 背景画像を取り除いて空になった行は消す（空行の連続で段落が切れるのを防ぐ）
    let mut cleaned: Vec<&str> = Vec::new();
    for (orig, new) in md.split('\n').zip(replaced.split('\n')) {
        if new.trim().is_empty() && !orig.trim().is_empty() {
            continue;
        }
        cleaned.push(new);
    }
    (cleaned.join("\n"), bg)
}

/// 背景レイヤーの HTML（`rewrite_local_images_in_html` がローカル画像の `src` を後で解決する）
pub(crate) fn render_background(bg: &Background) -> String {
    let mut html = String::from(r#"<div class="slide-bg" aria-hidden="true">"#);
    for img in &bg.images {
        let mut style = String::new();
        match &img.fit {
            BgFit::Cover => style.push_str("object-fit:cover;"),
            BgFit::Contain => style.push_str("object-fit:contain;"),
            BgFit::Auto => style.push_str("object-fit:none;"),
            BgFit::Percent(p) => style.push_str(&format!(
                "object-fit:contain;width:{p} !important;height:{p} !important;"
            )),
        }
        if !img.filter.is_empty() {
            style.push_str(&format!("filter:{};", img.filter));
        }
        if let Some(pos) = &img.position {
            style.push_str(&format!("object-position:{pos};"));
        }
        html.push_str(&format!(
            r#"<div class="slide-bg-cell"><img class="slide-bg-img" src="{}" alt="{}" style="{}"></div>"#,
            escape_html(&img.src),
            escape_html(&img.alt),
            style
        ));
    }
    if let Some(alpha) = bg.overlay {
        html.push_str(&format!(
            r#"<div class="cover-overlay" style="opacity:{alpha:.2}"></div>"#
        ));
    }
    html.push_str("</div>");
    html
}

/// 背景の有無・左右分割に応じて `<section>` に付けるクラスと CSS 変数
pub(crate) fn background_section_attrs(bg: &Background) -> (Vec<String>, Option<String>) {
    if bg.is_empty() {
        return (Vec::new(), None);
    }
    let mut classes = vec!["has-bg".to_string()];
    let mut style = None;
    if let Some((side, size)) = &bg.split {
        classes.push("bg-split".to_string());
        classes.push(match side {
            SplitSide::Left => "bg-split-left".to_string(),
            SplitSide::Right => "bg-split-right".to_string(),
        });
        // 余白の計算に使う `%` は親要素の幅が基準になるため、割合は単位のない数でも渡す
        let ratio = size.trim_end_matches('%').parse::<f64>().unwrap_or(50.0) / 100.0;
        style = Some(format!("--bg-split:{size};--bg-split-ratio:{ratio};"));
    }
    (classes, style)
}

/// 大きさ・フィルターのキーワード付き画像 (`![w:300 図](a.png)`) の `<img>` タグを作る。
/// キーワードがなければ `None`（通常の画像として扱う）。
/// `slide_mode` が false（ドキュメント形式）のときは `bg` 画像も通常の画像に戻す。
pub(crate) fn keyword_image_html(
    alt: &str,
    src: &str,
    title: &str,
    slide_mode: bool,
) -> Option<String> {
    let kw = parse_image_keywords(alt);
    if if kw.bg {
        slide_mode
    } else {
        !kw.has_inline_keywords()
    } {
        return None;
    }
    let title = if title.is_empty() {
        String::new()
    } else {
        format!(r#" title="{}""#, escape_html(title))
    };
    let mut style = String::new();
    match (&kw.width, &kw.height) {
        (Some(w), Some(h)) => style.push_str(&format!(
            "width:{w} !important;height:{h} !important;max-width:100% !important;max-height:none !important;"
        )),
        (Some(w), None) => style.push_str(&format!(
            "width:{w} !important;height:auto !important;max-width:100% !important;max-height:none !important;"
        )),
        (None, Some(h)) => style.push_str(&format!(
            "height:{h} !important;width:auto !important;max-width:100% !important;max-height:none !important;"
        )),
        (None, None) => {}
    }
    if !kw.filters.is_empty() {
        style.push_str(&format!("filter:{};", kw.filters.join(" ")));
    }
    let style_attr = if style.is_empty() {
        String::new()
    } else {
        format!(r#" style="{style}""#)
    };
    Some(format!(
        r#"<img src="{}" alt="{}"{}{}>"#,
        escape_html(src),
        escape_html(&kw.alt),
        title,
        style_attr
    ))
}

// ---------------------------------------------------------------------------
// カラム分割
// ---------------------------------------------------------------------------

fn is_column_separator(line: &str) -> bool {
    let t = line.trim();
    let Some(inner) = t.strip_prefix("<!--").and_then(|s| s.strip_suffix("-->")) else {
        return false;
    };
    matches!(inner.trim().to_ascii_lowercase().as_str(), "column" | "col")
}

fn is_atx_heading(line: &str) -> bool {
    let t = line.trim_start();
    let hashes = t.chars().take_while(|&c| c == '#').count();
    (1..=6).contains(&hashes) && t[hashes..].starts_with([' ', '\t'])
}

/// `<!-- column -->` でスライドを分ける。区切りが無ければ `None`。
/// 最初のカラムの先頭行が見出しなら、その 1 行を全幅の見出し（戻り値の 1 つ目）として取り出す。
pub(crate) fn split_columns(md: &str) -> Option<(String, Vec<String>)> {
    let mut parts: Vec<Vec<&str>> = vec![Vec::new()];
    for (line, kind) in md.lines().zip(scan_blocks(md).kinds) {
        if kind == LineKind::Text && is_column_separator(line) {
            parts.push(Vec::new());
            continue;
        }
        parts.last_mut().unwrap().push(line);
    }
    if parts.len() < 2 {
        return None;
    }

    // 最初の空でない行が見出しなら、その 1 行だけを全幅の見出しにする
    // （`## 左` のようなカラム内の小見出しはカラム側に残す）
    let first = &parts[0];
    let header_end = first
        .iter()
        .position(|l| !l.trim().is_empty())
        .filter(|&idx| is_atx_heading(first[idx]))
        .map_or(0, |idx| idx + 1);
    let header = first[..header_end].join("\n");
    let mut columns: Vec<String> = parts.iter().map(|p| p.join("\n")).collect();
    columns[0] = first[header_end..].join("\n");
    Some((header, columns))
}

/// カラムの `grid-template-columns` の値
pub(crate) fn column_template(count: usize, ratio: &[u32]) -> String {
    (0..count)
        .map(|i| format!("minmax(0, {}fr)", ratio.get(i).copied().unwrap_or(1)))
        .collect::<Vec<_>>()
        .join(" ")
}

// ---------------------------------------------------------------------------
// 表紙スライド（フロントマターから自動生成）
// ---------------------------------------------------------------------------

/// 表紙に載せる文字情報
pub(crate) struct CoverText<'a> {
    pub course: &'a str,
    pub title: &'a str,
    pub subtitle: &'a str,
    pub author: &'a str,
    pub date: &'a str,
    pub description: &'a str,
}

/// 表紙のデザイン指定（フロントマターの `coverImage` / `coverLayout` / `coverOverlay` / `coverPosition`
/// / `coverOverlayColor` / `coverColor` / `coverAccent`）
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct CoverOptions {
    pub image: Option<String>,
    pub layout: Option<String>,
    pub overlay: Option<String>,
    pub position: Option<String>,
    /// 全面画像に重ねるベールの色（CSS の色・グラデーション）
    pub overlay_color: Option<String>,
    /// 表紙の文字色
    pub color: Option<String>,
    /// 講義名・区切り線の差し色
    pub accent: Option<String>,
}

/// 表紙の配置: 全面画像 / 左右分割（画像側と幅）/ 画像なし
#[derive(Debug, Clone, PartialEq)]
enum CoverLayout {
    Plain,
    Full,
    Split(SplitSide, String),
}

const DEFAULT_COVER_OVERLAY: f32 = 0.65;
const DEFAULT_COVER_SPLIT: &str = "45%";

fn parse_cover_layout(opts: &CoverOptions) -> CoverLayout {
    if opts.image.as_deref().is_none_or(|s| s.trim().is_empty()) {
        return CoverLayout::Plain;
    }
    let raw = opts
        .layout
        .as_deref()
        .unwrap_or("full")
        .trim()
        .to_ascii_lowercase();
    let (side, size) = match raw.split_once(':') {
        Some((side, size)) => (side.trim(), Some(size.trim())),
        None => (raw.as_str(), None),
    };
    let side = match side {
        "left" => SplitSide::Left,
        "right" => SplitSide::Right,
        _ => return CoverLayout::Full,
    };
    let size = size
        .and_then(css_length)
        .filter(|s| s.ends_with('%'))
        .unwrap_or_else(|| DEFAULT_COVER_SPLIT.to_string());
    CoverLayout::Split(side, size)
}

/// `center top` / `50% 30%` のような `object-position` の値だけを通す
fn sanitize_position(value: &str) -> Option<String> {
    let v = value.trim();
    (!v.is_empty()
        && v.len() <= 32
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || " %.-".contains(c)))
    .then(|| v.to_string())
}

/// 表紙の背景（画像が無ければ空）
pub(crate) fn cover_background(opts: &CoverOptions) -> Background {
    let layout = parse_cover_layout(opts);
    let Some(src) = opts
        .image
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Background::default();
    };
    let overlay = match layout {
        CoverLayout::Full => Some(
            opts.overlay
                .as_deref()
                .and_then(|v| v.trim().parse::<f32>().ok())
                .map(|v| v.clamp(0.0, 1.0))
                .unwrap_or(DEFAULT_COVER_OVERLAY),
        )
        .filter(|v| *v > 0.0),
        _ => None,
    };
    Background {
        images: vec![BgImage {
            src: strip_angle(src).to_string(),
            alt: String::new(),
            fit: BgFit::Cover,
            filter: String::new(),
            position: opts.position.as_deref().and_then(sanitize_position),
        }],
        split: match layout {
            CoverLayout::Split(side, size) => Some((side, size)),
            _ => None,
        },
        overlay,
    }
}

/// 表紙の `<section>` に付ける `data-cover` の値
pub(crate) fn cover_variant(opts: &CoverOptions) -> &'static str {
    match parse_cover_layout(opts) {
        CoverLayout::Plain => "plain",
        CoverLayout::Full => "full",
        CoverLayout::Split(SplitSide::Left, _) => "left",
        CoverLayout::Split(SplitSide::Right, _) => "right",
    }
}

/// 表紙の色指定を `<section>` に付ける属性（`data-cover-*` と CSS 変数の style）にする。
/// 戻り値は (先頭に空白を付けた属性, style に足す宣言)。不正な値は捨てる
pub(crate) fn cover_color_attrs(opts: &CoverOptions) -> (String, String) {
    let mut attrs = String::new();
    let mut style = String::new();
    for (value, attr, var) in [
        (&opts.overlay_color, "", "--cover-overlay"),
        (&opts.color, " data-cover-color", "--cover-color"),
        (&opts.accent, " data-cover-accent", "--cover-accent"),
    ] {
        if let Some(v) = value.as_deref().and_then(sanitize_css_value) {
            attrs.push_str(attr);
            style.push_str(&format!("{var}:{v};"));
        }
    }
    (attrs, style)
}

/// 表紙の本文（講義名・タイトル・副題・著者・日付・概要）
pub(crate) fn render_cover_body(t: &CoverText) -> String {
    let mut html = String::from(r#"<div class="cover-body">"#);
    if !t.course.is_empty() {
        html.push_str(&format!(
            r#"<p class="cover-course">{}</p>"#,
            escape_html(t.course)
        ));
    }
    if !t.title.is_empty() {
        html.push_str(&format!(
            r#"<h1 class="cover-title">{}</h1>"#,
            escape_html(t.title)
        ));
    }
    if !t.subtitle.is_empty() {
        html.push_str(&format!(
            r#"<p class="cover-subtitle">{}</p>"#,
            escape_html(t.subtitle)
        ));
    }
    if !t.author.is_empty() || !t.date.is_empty() {
        html.push_str(r#"<div class="cover-rule" aria-hidden="true"></div><p class="cover-meta">"#);
        if !t.author.is_empty() {
            html.push_str(&format!(
                r#"<span class="cover-author">{}</span>"#,
                escape_html(t.author)
            ));
        }
        if !t.date.is_empty() {
            html.push_str(&format!(
                r#"<span class="cover-date">{}</span>"#,
                escape_html(t.date)
            ));
        }
        html.push_str("</p>");
    }
    if !t.description.is_empty() {
        html.push_str(&format!(
            r#"<p class="cover-description">{}</p>"#,
            escape_html(t.description)
        ));
    }
    html.push_str("</div>");
    html
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_and_persistent_directives() {
        let mut state = DirectiveState::default();
        let (md, d) = extract_directives(
            "<!-- class: invert -->\n<!-- _backgroundColor: #123456 -->\n# A\n",
            &mut state,
        );
        assert_eq!(md, "# A\n");
        assert_eq!(d.classes, vec!["invert"]);
        assert_eq!(d.background_color.as_deref(), Some("#123456"));

        let (_, d2) = extract_directives("# B\n", &mut state);
        assert_eq!(d2.classes, vec!["invert"], "class は引き継ぐ");
        assert_eq!(d2.background_color, None, "_backgroundColor は引き継がない");

        let (_, d3) = extract_directives("<!-- _class: lead -->\n# C\n", &mut state);
        assert_eq!(d3.classes, vec!["lead"]);
        let (_, d4) = extract_directives("# D\n", &mut state);
        assert_eq!(d4.classes, vec!["invert"]);
    }

    #[test]
    fn layout_is_always_local_and_multiline_comment_works() {
        let mut state = DirectiveState::default();
        let (md, d) = extract_directives(
            "<!--\nlayout: cover\npaginate: false\n-->\n# T\n",
            &mut state,
        );
        assert_eq!(md, "# T\n");
        assert_eq!(d.layout.as_deref(), Some("cover"));
        assert!(!d.paginate);
        let (_, d2) = extract_directives("# U\n", &mut state);
        assert_eq!(d2.layout, None);
        assert!(!d2.paginate, "paginate は引き継ぐ");
    }

    #[test]
    fn non_directive_comments_and_fenced_code_are_kept() {
        let mut state = DirectiveState::default();
        let src = "<!-- just a comment -->\n<!-- column -->\n```\n<!-- layout: cover -->\n```\n<!-- layout: x --> tail\n";
        let (md, d) = extract_directives(src, &mut state);
        assert_eq!(md, src);
        assert_eq!(d.layout, None);
    }

    #[test]
    fn unsafe_values_are_rejected() {
        let mut state = DirectiveState::default();
        let (_, d) = extract_directives(
            "<!-- _backgroundColor: red;background:url(x) -->\n<!-- _class: a\"b ok -->\n",
            &mut state,
        );
        assert_eq!(d.background_color, None);
        assert_eq!(d.classes, vec!["ok"]);
    }

    #[test]
    fn background_images_are_extracted_with_split() {
        let (md, bg) = extract_background(
            "# 見出し\n\n![bg right:40% contain](img/a.png)\n\n本文 ![図](b.png)\n",
            |_| None,
        );
        assert_eq!(md, "# 見出し\n\n\n本文 ![図](b.png)\n");
        assert_eq!(bg.images.len(), 1);
        assert_eq!(bg.images[0].src, "img/a.png");
        assert_eq!(bg.images[0].fit, BgFit::Contain);
        assert_eq!(bg.split, Some((SplitSide::Right, "40%".to_string())));
        let (classes, style) = background_section_attrs(&bg);
        assert_eq!(classes, vec!["has-bg", "bg-split", "bg-split-right"]);
        assert_eq!(
            style.as_deref(),
            Some("--bg-split:40%;--bg-split-ratio:0.4;")
        );
        assert!(render_background(&bg).contains(r#"src="img/a.png""#));
    }

    #[test]
    fn background_in_code_is_ignored() {
        let src = "`![bg](a.png)`\n```\n![bg](b.png)\n```\n";
        let (md, bg) = extract_background(src, |_| None);
        assert!(bg.is_empty());
        assert_eq!(md, src);
    }

    #[test]
    fn inline_size_and_filter_keywords() {
        let out = keyword_image_html("w:300 構成図", "my img.png", "t", true).unwrap();
        assert_eq!(
            out,
            r#"<img src="my img.png" alt="構成図" title="t" style="width:300px !important;height:auto !important;max-width:100% !important;max-height:none !important;">"#
        );
        let out = keyword_image_html("grayscale blur:2px 写真", "a.jpg", "", true).unwrap();
        assert!(out.contains("filter:grayscale(1) blur(2px);"));
        assert!(out.contains(r#"alt="写真""#));
        assert_eq!(keyword_image_html("普通の図", "a.png", "", true), None);
    }

    #[test]
    fn document_mode_turns_bg_into_plain_image() {
        let out = keyword_image_html("bg left:30% 校舎", "a.jpg", "", false).unwrap();
        assert_eq!(out, r#"<img src="a.jpg" alt="校舎">"#);
        assert_eq!(keyword_image_html("bg", "a.jpg", "", true), None);
    }

    #[test]
    fn background_path_may_contain_parentheses() {
        let (md, bg) =
            extract_background("![bg](img/x(1).png)\n<!-- ![bg](old.png) -->\n", |_| None);
        assert_eq!(md, "<!-- ![bg](old.png) -->\n");
        assert_eq!(bg.images.len(), 1);
        assert_eq!(bg.images[0].src, "img/x(1).png");
    }

    #[test]
    fn css_values_allow_gradients_but_not_resources() {
        let gradient = "linear-gradient(90deg, rgba(15,23,42,0.95) 0%, rgba(15,23,42,0.2) 100%)";
        assert_eq!(sanitize_css_value(gradient).as_deref(), Some(gradient));
        assert!(sanitize_css_value("rgb(30 41 59 / 50%)").is_some());
        assert_eq!(sanitize_css_value("url(//example.com/a.png)"), None);
        assert_eq!(sanitize_css_value("red; color: blue"), None);
    }

    #[test]
    fn columns_split_and_heading_is_lifted() {
        let (header, cols) =
            split_columns("# 比較\n\n左の内容\n<!-- column -->\n右の内容\n").unwrap();
        assert_eq!(header, "# 比較");
        assert_eq!(cols.len(), 2);
        assert_eq!(cols[0].trim(), "左の内容");
        assert_eq!(cols[1].trim(), "右の内容");
        let (header, cols) = split_columns("# 比較\n## 左\n- A\n<!-- column -->\n## 右\n").unwrap();
        assert_eq!(header, "# 比較");
        assert_eq!(cols[0].trim(), "## 左\n- A");
        assert!(split_columns("# 単独\n本文\n").is_none());
        assert!(split_columns("```\n<!-- column -->\n```\n").is_none());
        assert_eq!(
            column_template(3, &[1, 2]),
            "minmax(0, 1fr) minmax(0, 2fr) minmax(0, 1fr)"
        );
    }

    #[test]
    fn column_ratio_parsing() {
        assert_eq!(parse_column_ratio("1:2"), vec![1, 2]);
        assert_eq!(parse_column_ratio("40 60"), vec![40, 60]);
        assert_eq!(parse_column_ratio("40% / 60%"), vec![40, 60]);
    }

    #[test]
    fn frontmatter_globals_seed_state() {
        let entries = vec![
            ("paginate".to_string(), "false".to_string()),
            ("class".to_string(), "lead".to_string()),
            ("layout".to_string(), "cover".to_string()),
            ("title".to_string(), "x".to_string()),
        ];
        let state = DirectiveState::from_frontmatter(&entries);
        let d = state.current();
        assert!(!d.paginate);
        assert_eq!(d.classes, vec!["lead"]);
        assert_eq!(d.layout, None);
    }

    #[test]
    fn cover_variants_and_background() {
        let none = CoverOptions::default();
        assert_eq!(cover_variant(&none), "plain");
        assert!(cover_background(&none).is_empty());

        let full = CoverOptions {
            image: Some("img/campus.jpg".into()),
            overlay: Some("0.7".into()),
            position: Some("center top".into()),
            ..Default::default()
        };
        assert_eq!(cover_variant(&full), "full");
        let html = render_background(&cover_background(&full));
        assert!(html.contains(r#"src="img/campus.jpg""#));
        assert!(html.contains("object-position:center top;"));
        assert!(html.contains(r#"<div class="cover-overlay" style="opacity:0.70"></div>"#));

        let split = CoverOptions {
            image: Some("a.png".into()),
            layout: Some("right:40%".into()),
            position: Some("x;y".into()),
            ..Default::default()
        };
        assert_eq!(cover_variant(&split), "right");
        let bg = cover_background(&split);
        assert_eq!(bg.split, Some((SplitSide::Right, "40%".into())));
        let html = render_background(&bg);
        assert!(!html.contains("cover-overlay"), "分割では暗くしない");
        assert!(!html.contains("object-position"), "不正な値は捨てる");

        let colored = CoverOptions {
            overlay_color: Some("rgba(10, 20, 40, 0.9)".into()),
            color: Some("#fff".into()),
            accent: Some("x;color:red".into()),
            ..Default::default()
        };
        let (attrs, style) = cover_color_attrs(&colored);
        assert_eq!(attrs, " data-cover-color", "不正な差し色は捨てる");
        assert_eq!(
            style,
            "--cover-overlay:rgba(10, 20, 40, 0.9);--cover-color:#fff;"
        );
        assert_eq!(cover_color_attrs(&none), (String::new(), String::new()));

        let left_default = CoverOptions {
            image: Some("a.png".into()),
            layout: Some("left".into()),
            ..Default::default()
        };
        assert_eq!(
            cover_background(&left_default).split,
            Some((SplitSide::Left, "45%".into()))
        );
    }

    #[test]
    fn cover_body_escapes_and_skips_empty_fields() {
        let html = render_cover_body(&CoverText {
            course: "特論",
            title: "A<B>",
            subtitle: "",
            author: "担当",
            date: "",
            description: "",
        });
        assert_eq!(
            html,
            r#"<div class="cover-body"><p class="cover-course">特論</p><h1 class="cover-title">A&lt;B&gt;</h1><div class="cover-rule" aria-hidden="true"></div><p class="cover-meta"><span class="cover-author">担当</span></p></div>"#
        );
    }
}
