//! 見出しへの `id` の自動割り振り（ページ内リンク `[..](#見出し)` の移動先）。
//!
//! 規則は GitHub の見出しアンカーに合わせる: 小文字化し、文字・数字・`_`・`-` 以外の記号を除き、
//! 空白を `-` に置き換える。同じ `id` になる 2 つ目以降には `-1`, `-2` … を付ける。

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::{Captures, Regex};

/// 引用符内の `>` をタグの終わりと誤認しない属性部分のパターン
const ATTRS: &str = r#"(?:[^>"']|"[^"]*"|'[^']*')*"#;

/// コメントや `<style>` などの中身は見出しとして扱わないよう、先に読み飛ばす
static HEADING_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?is)<!--.*?-->|<style\b.*?</style>|<script\b.*?</script>|<textarea\b.*?</textarea>|<h(?P<level>[1-6])(?P<attrs>\s{ATTRS})?>(?P<inner>.*?)</h[1-6]\s*>"
    ))
    .expect("valid heading regex")
});
static TAG_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"(?s)<!--.*?-->|</?[a-zA-Z]{ATTRS}>")).expect("valid tag regex")
});
static ID_ATTR_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)\sid\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'>]+))"#).expect("valid id regex")
});
static NAME_ATTR_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)^<a\s(?:.*\s)?name\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'>]+))"#)
        .expect("valid name regex")
});
/// 絵文字に付く異体字セレクターは結合文字 (`\p{M}`) だが、見えない文字が残るため除く
static REMOVED_CHARS_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[^\p{L}\p{M}\p{N}_\-\s]|[\x{FE00}-\x{FE0F}]").expect("valid slug regex")
});

/// 出力 HTML の UI 部品が使う `id`。見出しと重なると目次やスライド操作が誤動作する
fn is_reserved(id: &str) -> bool {
    matches!(id, "main-content" | "slide-live-region" | "app")
        || [
            "ss-",
            "presenter-",
            "doc-toc-",
            "doc-heading-",
            "lectern-code-",
        ]
        .iter()
        .any(|prefix| id.starts_with(prefix))
}

fn unescape(text: &str) -> String {
    text.replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// 見出しの中身（HTML）から `id` の元になる文字列を作る。文字も数字も残らなければ `section`
fn slugify(inner_html: &str) -> String {
    let text = unescape(&TAG_RE.replace_all(inner_html, ""));
    let lowered = text.trim().to_lowercase();
    let slug: String = REMOVED_CHARS_RE
        .replace_all(&lowered, "")
        .chars()
        .map(|c| if c.is_whitespace() { '-' } else { c })
        .collect();
    if slug.chars().all(|c| matches!(c, '-' | '_')) {
        "section".to_string()
    } else {
        slug
    }
}

#[derive(Default)]
struct IdAllocator {
    used: HashSet<String>,
    next_suffix: HashMap<String, usize>,
}

impl IdAllocator {
    fn is_free(&self, id: &str) -> bool {
        !self.used.contains(id) && !is_reserved(id)
    }

    fn allocate(&mut self, slug: String) -> String {
        let mut id = slug.clone();
        if !self.is_free(&id) {
            // `app` のように接尾辞で避けられるものと、接頭辞ごと予約済みのものがある
            let base = if is_reserved(&format!("{slug}-1")) {
                format!("section-{slug}")
            } else {
                slug.clone()
            };
            let n = self.next_suffix.entry(slug).or_insert(1);
            loop {
                id = format!("{base}-{n}");
                *n += 1;
                if !self.used.contains(&id) {
                    break;
                }
            }
        }
        self.used.insert(id.clone());
        id
    }
}

fn attr_value(re: &Regex, tag: &str) -> Option<String> {
    let caps = re.captures(tag)?;
    let value = caps.iter().skip(1).flatten().next()?;
    Some(unescape(value.as_str()))
}

/// フロントマターの `title` から作った見出し（本文の見出しではない）
fn is_generated_title(attrs: &str) -> bool {
    attrs.contains("lecture-doc-title") || attrs.contains("cover-title")
}

/// `id` のない見出しに、文書内で重複しない `id` を付ける。手書きの `id` はそのまま優先する。
///
/// `omitted_title` は、タイトルと同じ内容のため本文から省いた見出しの HTML。
/// タイトルがその見出しの `id` を引き継ぎ、ドキュメント形式とスライド形式で同じリンクが使える。
pub fn assign_heading_ids(html: &str, omitted_title: Option<&str>) -> String {
    let mut ids = IdAllocator::default();
    for tag in TAG_RE.find_iter(html) {
        ids.used.extend(attr_value(&ID_ATTR_RE, tag.as_str()));
        ids.used.extend(attr_value(&NAME_ATTR_RE, tag.as_str()));
    }
    let mut title_id = omitted_title.map(|h| ids.allocate(slugify(h)));

    // 本文の見出しを先に確定し、自動生成のタイトルは空いている場合だけ `id` を取る
    let mut body_ids = Vec::new();
    let mut title_slug = None;
    for caps in HEADING_RE.captures_iter(html) {
        let Some(inner) = caps.name("inner") else {
            continue;
        };
        let attrs = caps.name("attrs").map_or("", |m| m.as_str());
        if ID_ATTR_RE.is_match(attrs) {
            continue;
        }
        if is_generated_title(attrs) {
            title_slug = Some(slugify(inner.as_str()));
        } else if !attrs.contains("lecture-doc-subtitle") {
            body_ids.push(ids.allocate(slugify(inner.as_str())));
        }
    }
    if title_id.is_none() {
        title_id = title_slug.filter(|slug| ids.is_free(slug));
    }

    let mut body_ids = body_ids.into_iter();
    HEADING_RE
        .replace_all(html, |caps: &Captures| {
            let whole = &caps[0];
            let Some(level) = caps.name("level") else {
                return whole.to_string();
            };
            let attrs = caps.name("attrs").map_or("", |m| m.as_str());
            let id = if ID_ATTR_RE.is_match(attrs) || attrs.contains("lecture-doc-subtitle") {
                None
            } else if is_generated_title(attrs) {
                title_id.take()
            } else {
                body_ids.next()
            };
            match id {
                // `id` は文字・数字・`_`・`-` だけなのでエスケープは不要
                Some(id) => format!(r#"<h{} id="{id}"{}"#, level.as_str(), &whole["<h1".len()..]),
                None => whole.to_string(),
            }
        })
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(html: &str) -> Vec<String> {
        HEADING_RE
            .captures_iter(html)
            .filter_map(|c| attr_value(&ID_ATTR_RE, c.name("attrs")?.as_str()))
            .collect()
    }

    #[test]
    fn slugs_keep_japanese_and_drop_symbols() {
        for (inner, want) in [
            ("演習", "演習"),
            ("第1回：分割統治法（基礎）", "第1回分割統治法基礎"),
            ("1. マスター定理", "1-マスター定理"),
            ("全角　スペース", "全角-スペース"),
            ("Q&amp;A &lt;T&gt; &quot;x&quot;", "qa-t-x"),
            (
                "<code>Vec&lt;T&gt;</code> と <strong>強調</strong>",
                "vect-と-強調",
            ),
            (
                r#"計算量 <span class="math-inline" data-math="O(n)">$O(n)$</span>"#,
                "計算量-on",
            ),
            ("C++ / C#", "c--c"),
            ("snake_case-name", "snake_case-name"),
            ("⚠️ 注意", "-注意"),
            ("か\u{3099}", "か\u{3099}"),
            ("！？…", "section"),
            ("🎉 🎉", "section"),
            ("", "section"),
            (r#"<img src="a.png" alt="a > b">"#, "section"),
        ] {
            assert_eq!(slugify(inner), want, "{inner}");
        }
    }

    #[test]
    fn duplicates_and_existing_ids_never_collide() {
        let out = assign_heading_ids(
            r#"<h2>演習</h2><h2>演習</h2><h2>演習 1</h2><h2>演習</h2><h3>！</h3><h3>？</h3>"#,
            None,
        );
        assert_eq!(
            ids(&out),
            [
                "演習",
                "演習-1",
                "演習-1-1",
                "演習-2",
                "section",
                "section-1"
            ]
        );

        // 手書きの id / name は後ろにあっても優先される
        let out = assign_heading_ids(
            r#"<h2>まとめ</h2><h2 class="x">参考</h2><h2 id="まとめ">別</h2><a name="参考"></a>"#,
            None,
        );
        assert_eq!(ids(&out), ["まとめ-1", "参考-1", "まとめ"]);
        assert!(
            out.contains(r#"<h2 id="参考-1" class="x">参考</h2>"#),
            "{out}"
        );
    }

    #[test]
    fn ids_used_by_the_exported_ui_are_avoided() {
        let out = assign_heading_ids(
            "<h2>Main Content</h2><h2>SS Prev</h2><h2>SS Prev</h2><h2>App</h2>",
            None,
        );
        assert_eq!(
            ids(&out),
            [
                "main-content-1",
                "section-ss-prev-1",
                "section-ss-prev-2",
                "app-1"
            ]
        );
    }

    #[test]
    fn comments_and_style_blocks_are_left_alone() {
        let html = "<!-- <h2>A</h2> --><style>/* <h2>A</h2> */</style><h2>A</h2>";
        assert_eq!(
            assign_heading_ids(html, None),
            r#"<!-- <h2>A</h2> --><style>/* <h2>A</h2> */</style><h2 id="a">A</h2>"#
        );
    }
}
