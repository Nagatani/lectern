//! 出力 HTML に含まれる画像・フォントへの参照を Data URI として埋め込み、オフラインでも閲覧できるようにする。
//!
//! - ローカル: CSS（テーマ・カスタム CSS・`style` 属性）の `url(...)` が指すローカルファイルを埋め込む
//!   （`<img>` のローカル画像は `converter` 側で埋め込み済み）
//! - リモート: `<img src="https://...">` と CSS の `url(https://...)` を取得して埋め込む（設定でオン/オフ）
//!
//! 走査・書き換えはネットワークに依存しない純粋な関数として実装し、取得処理だけを `fetch_remote_resources` に分離する。

use crate::converter::percent_decode_path;
use base64::Engine;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// 1 リソースあたりの上限サイズ（これを超えるものは埋め込まず URL のまま残す）
const MAX_REMOTE_BYTES: usize = 20 * 1024 * 1024;
/// 同時に取得するリソース数
const FETCH_CONCURRENCY: usize = 6;

// ---------------------------------------------------------------------------
// 走査・書き換え
// ---------------------------------------------------------------------------

/// CSS テキスト中の `url(...)` の値を `f` で置き換える（`f` が `None` を返したものはそのまま）。
/// 引用符は元の種類（`"` / `'` / `&quot;` / なし）を保つので、`style` 属性の中でも安全に使える
pub fn rewrite_css_urls(css: &str, f: &mut dyn FnMut(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;

    while let Some(idx) = find_css_url_start(rest) {
        let open_end = idx + "url(".len();
        out.push_str(&rest[..open_end]);
        let after = &rest[open_end..];

        let leading_ws = after.len() - after.trim_start().len();
        let inner = &after[leading_ws..];
        let quote = ["&quot;", "\"", "'"]
            .into_iter()
            .find(|q| inner.starts_with(q))
            .unwrap_or("");
        let value_start = leading_ws + quote.len();
        let value_end_rel = if quote.is_empty() {
            after[value_start..].find(')')
        } else {
            after[value_start..].find(quote)
        };
        let Some(value_end_rel) = value_end_rel else {
            out.push_str(after);
            return out;
        };
        let value_end = value_start + value_end_rel;
        let value = &after[value_start..value_end];

        match f(value.trim()) {
            Some(new_value) => {
                out.push_str(quote);
                out.push_str(&new_value);
                out.push_str(quote);
            }
            None => out.push_str(&after[..value_end + quote.len()]),
        }
        rest = &after[value_end + quote.len()..];
    }

    out.push_str(rest);
    out
}

/// `url(` の開始位置（`myurl(` のような識別子の一部は除く）
fn find_css_url_start(s: &str) -> Option<usize> {
    let mut offset = 0;
    while let Some(rel) = s[offset..].find("url(") {
        let idx = offset + rel;
        let is_ident_part = s[..idx]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if !is_ident_part {
            return Some(idx);
        }
        offset = idx + "url(".len();
    }
    None
}

/// HTML 中の `style="..."` / `style='...'` 属性値に含まれる CSS `url(...)` を書き換える
pub fn rewrite_style_attr_urls(html: &str, f: &mut dyn FnMut(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;

    loop {
        let found = ["style=\"", "style='"]
            .into_iter()
            .filter_map(|p| find_attr(rest, p).map(|i| (i, p)))
            .min_by_key(|(i, _)| *i);
        let Some((idx, pattern)) = found else { break };
        let value_start = idx + pattern.len();
        let quote = &pattern[pattern.len() - 1..];
        let Some(value_len) = rest[value_start..].find(quote) else {
            break;
        };
        out.push_str(&rest[..value_start]);
        let value = &rest[value_start..value_start + value_len];
        if value.contains("url(") {
            out.push_str(&rewrite_css_urls(value, f));
        } else {
            out.push_str(value);
        }
        rest = &rest[value_start + value_len..];
    }

    out.push_str(rest);
    out
}

/// 属性名の前が空白であるものだけを属性として扱う（`data-src=` などを除外する）
fn find_attr(s: &str, pattern: &str) -> Option<usize> {
    let mut offset = 0;
    while let Some(rel) = s[offset..].find(pattern) {
        let idx = offset + rel;
        if s[..idx]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_ascii_whitespace())
        {
            return Some(idx);
        }
        offset = idx + pattern.len();
    }
    None
}

/// HTML 中の `<style>...</style>` の中身に含まれる CSS `url(...)` を書き換える
fn rewrite_style_block_urls(html: &str, f: &mut dyn FnMut(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;

    while let Some(idx) = rest.find("<style") {
        let Some(open_end_rel) = rest[idx..].find('>') else {
            break;
        };
        let content_start = idx + open_end_rel + 1;
        let Some(content_len) = rest[content_start..].find("</style>") else {
            break;
        };
        out.push_str(&rest[..content_start]);
        out.push_str(&rewrite_css_urls(
            &rest[content_start..content_start + content_len],
            f,
        ));
        rest = &rest[content_start + content_len..];
    }

    out.push_str(rest);
    out
}

/// HTML 中の `<img ... src="...">` の値を書き換える
fn rewrite_img_srcs(html: &str, f: &mut dyn FnMut(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;

    while let Some(idx) = rest.find("<img") {
        let tag_start = &rest[idx..];
        let Some(tag_end) = tag_start.find('>') else {
            break;
        };
        let tag = &tag_start[..=tag_end];
        out.push_str(&rest[..idx]);

        let replaced = ["src=\"", "src='"].into_iter().find_map(|p| {
            let attr = find_attr(tag, p)?;
            let value_start = attr + p.len();
            let value_len = tag[value_start..].find(&p[p.len() - 1..])?;
            let new_value = f(tag[value_start..value_start + value_len].trim())?;
            Some(format!(
                "{}{}{}",
                &tag[..value_start],
                new_value,
                &tag[value_start + value_len..]
            ))
        });
        out.push_str(replaced.as_deref().unwrap_or(tag));
        rest = &tag_start[tag_end + 1..];
    }

    out.push_str(rest);
    out
}

/// 出力 HTML 全体（`<img>`・`<style>`・`style` 属性）の画像・フォント参照を `f` で書き換える
fn rewrite_all_resource_refs(html: &str, f: &mut dyn FnMut(&str) -> Option<String>) -> String {
    let html = rewrite_img_srcs(html, f);
    let html = rewrite_style_block_urls(&html, f);
    rewrite_style_attr_urls(&html, f)
}

fn is_remote_url(value: &str) -> bool {
    let lower = value.get(..8).unwrap_or(value).to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

/// 出力 HTML から埋め込み対象の http(s) URL を出現順・重複なしで集める（値は HTML 上の表記のまま）
pub fn collect_remote_urls(html: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut urls = Vec::new();
    rewrite_all_resource_refs(html, &mut |value| {
        if is_remote_url(value) && seen.insert(value.to_string()) {
            urls.push(value.to_string());
        }
        None
    });
    urls
}

/// `collect_remote_urls` の URL → Data URI の対応表に従って出力 HTML を書き換える
pub fn apply_remote_data_uris(html: &str, data_uris: &HashMap<String, String>) -> String {
    if data_uris.is_empty() {
        return html.to_string();
    }
    rewrite_all_resource_refs(html, &mut |value| data_uris.get(value).cloned())
}

// ---------------------------------------------------------------------------
// ローカルファイルの埋め込み（CSS url()）
// ---------------------------------------------------------------------------

/// 拡張子から埋め込み可能な画像・フォントの MIME タイプを判定する
fn mime_from_extension(ext: &str) -> Option<&'static str> {
    Some(match ext.to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "avif" => "image/avif",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "eot" => "application/vnd.ms-fontobject",
        _ => return None,
    })
}

fn to_data_uri(mime: &str, bytes: &[u8]) -> String {
    format!(
        "data:{};base64,{}",
        mime,
        base64::engine::general_purpose::STANDARD.encode(bytes)
    )
}

/// CSS の `url()` 値をローカルの画像・フォントファイルに解決する
fn resolve_local_resource(value: &str, base_dir: Option<&Path>) -> Option<PathBuf> {
    let lower = value.to_ascii_lowercase();
    if value.is_empty()
        || value.starts_with('#')
        || value.starts_with("//")
        || lower.starts_with("data:")
        || lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("asset:")
    {
        return None;
    }
    let without_scheme = value.strip_prefix("file://").unwrap_or(value);
    // `font.woff2?v=1` / `font.eot?#iefix` などのクエリ・フラグメントは除く
    let path_part = without_scheme
        .split(['?', '#'])
        .next()
        .unwrap_or(without_scheme);
    let candidate = PathBuf::from(percent_decode_path(path_part));
    let resolved = if candidate.is_absolute() {
        candidate
    } else {
        base_dir?.join(candidate)
    };
    (resolved.is_file()).then_some(resolved)
}

fn local_resource_data_uri(value: &str, base_dir: Option<&Path>) -> Option<String> {
    let path = resolve_local_resource(value, base_dir)?;
    let mime = mime_from_extension(path.extension()?.to_str()?)?;
    let bytes = std::fs::read(&path).ok()?;
    Some(to_data_uri(mime, &bytes))
}

/// CSS テキスト中の `url()` が指すローカルの画像・フォントを Data URI に埋め込む
pub fn embed_local_css_urls(css: &str, base_dir: Option<&Path>) -> String {
    if !css.contains("url(") {
        return css.to_string();
    }
    rewrite_css_urls(css, &mut |value| local_resource_data_uri(value, base_dir))
}

/// HTML の `style` 属性中の `url()` が指すローカルの画像・フォントを Data URI に埋め込む
pub fn embed_local_style_attr_urls(html: &str, base_dir: Option<&Path>) -> String {
    if !html.contains("url(") {
        return html.to_string();
    }
    rewrite_style_attr_urls(html, &mut |value| {
        local_resource_data_uri(&html_unescape(value), base_dir)
    })
}

// ---------------------------------------------------------------------------
// リモートリソースの取得
// ---------------------------------------------------------------------------

/// 属性値のエスケープ（`&amp;` など）を戻して実際に取得する URL にする
fn html_unescape(value: &str) -> String {
    if !value.contains('&') {
        return value.to_string();
    }
    value
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// Content-Type（とURL・先頭バイト）から埋め込み可能な MIME タイプを決める。画像・フォント以外は `None`
fn embeddable_mime(content_type: Option<&str>, url: &str, bytes: &[u8]) -> Option<String> {
    let declared = content_type
        .and_then(|ct| ct.split(';').next())
        .map(|ct| ct.trim().to_ascii_lowercase())
        .unwrap_or_default();

    let normalized = match declared.as_str() {
        "application/font-woff" | "application/x-font-woff" => Some("font/woff".to_string()),
        "application/font-woff2" | "application/x-font-woff2" => Some("font/woff2".to_string()),
        "application/x-font-ttf" | "application/x-font-truetype" | "application/font-sfnt" => {
            Some("font/ttf".to_string())
        }
        "application/x-font-otf" | "application/x-font-opentype" => Some("font/otf".to_string()),
        "application/vnd.ms-fontobject" => Some(declared.clone()),
        ct if ct.starts_with("image/") || ct.starts_with("font/") => Some(declared.clone()),
        _ => None,
    };
    if normalized.is_some() {
        return normalized;
    }
    // text/html（エラーページ等）や CSS・スクリプトは埋め込まない
    if !(declared.is_empty()
        || declared == "application/octet-stream"
        || declared == "binary/octet-stream")
    {
        return None;
    }
    sniff_mime(bytes)
        .or_else(|| {
            let path = url.split(['?', '#']).next().unwrap_or(url);
            let ext = path.rsplit_once('.')?.1;
            mime_from_extension(ext)
        })
        .map(str::to_string)
}

/// 先頭バイトから代表的な画像・フォント形式を判定する
fn sniff_mime(bytes: &[u8]) -> Option<&'static str> {
    const SIGNATURES: [(&[u8], &str); 8] = [
        (b"\x89PNG\r\n\x1a\n", "image/png"),
        (b"\xff\xd8\xff", "image/jpeg"),
        (b"GIF87a", "image/gif"),
        (b"GIF89a", "image/gif"),
        (b"wOF2", "font/woff2"),
        (b"wOFF", "font/woff"),
        (b"OTTO", "font/otf"),
        (b"\x00\x01\x00\x00", "font/ttf"),
    ];
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    SIGNATURES
        .iter()
        .find(|(sig, _)| bytes.starts_with(sig))
        .map(|(_, mime)| *mime)
}

/// リモートリソースの取得結果
#[derive(Debug, Default)]
pub struct RemoteFetchOutcome {
    /// HTML 上の表記 → Data URI
    pub data_uris: HashMap<String, String>,
    /// 取得・埋め込みできなかった URL（取得先の表記）
    pub failed: Vec<String>,
}

async fn fetch_one(client: &reqwest::Client, url: &str) -> Result<String, String> {
    let response = client.get(url).send().await.map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status()));
    }
    if response
        .content_length()
        .is_some_and(|len| len as usize > MAX_REMOTE_BYTES)
    {
        return Err("サイズが大きすぎます".to_string());
    }
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let bytes = response.bytes().await.map_err(|e| e.to_string())?;
    if bytes.len() > MAX_REMOTE_BYTES {
        return Err("サイズが大きすぎます".to_string());
    }
    let mime = embeddable_mime(content_type.as_deref(), url, &bytes)
        .ok_or_else(|| "画像・フォントではありません".to_string())?;
    Ok(to_data_uri(&mime, &bytes))
}

/// `collect_remote_urls` で集めた URL を取得し、Data URI の対応表を作る
pub async fn fetch_remote_resources(urls: Vec<String>) -> RemoteFetchOutcome {
    let mut outcome = RemoteFetchOutcome::default();
    if urls.is_empty() {
        return outcome;
    }

    // 自動更新と同じく ring を TLS の暗号プロバイダとして使う
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        // rustls 0.23.48 以降は耐量子暗号に未対応という理由で非推奨。自動更新も ring を使うため、
        // 暗号ライブラリを二重に同梱しないよう、自動更新側が移行するまで ring に揃える
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
    let client = match reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .user_agent(concat!("Lectern/", env!("CARGO_PKG_VERSION")))
        .build()
    {
        Ok(client) => client,
        Err(_) => {
            outcome.failed = urls;
            return outcome;
        }
    };

    for chunk in urls.chunks(FETCH_CONCURRENCY) {
        let handles: Vec<_> = chunk
            .iter()
            .map(|raw| {
                let client = client.clone();
                let raw = raw.clone();
                tauri::async_runtime::spawn(async move {
                    let result = fetch_one(&client, &html_unescape(&raw)).await;
                    (raw, result)
                })
            })
            .collect();
        for (handle, raw) in handles.into_iter().zip(chunk) {
            match handle.await {
                Ok((raw, Ok(data_uri))) => {
                    outcome.data_uris.insert(raw, data_uri);
                }
                Ok((raw, Err(_))) => outcome.failed.push(html_unescape(&raw)),
                Err(_) => outcome.failed.push(html_unescape(raw)),
            }
        }
    }
    outcome
}

/// 出力 HTML 内の http(s) の画像・フォントを取得して埋め込む。戻り値は（書き換え後の HTML, 失敗した URL）
pub async fn embed_remote_resources(html: String) -> (String, Vec<String>) {
    let urls = collect_remote_urls(&html);
    if urls.is_empty() {
        return (html, Vec::new());
    }
    let outcome = fetch_remote_resources(urls).await;
    (
        apply_remote_data_uris(&html, &outcome.data_uris),
        outcome.failed,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn css_url_rewrite_keeps_quote_style_and_skips_identifiers() {
        let css = r#"a{background:url("a.png")} b{background:url( 'b.png' )} c{background:url(c.png)} d{x:myurl(d.png)}"#;
        let out = rewrite_css_urls(css, &mut |v| Some(format!("X-{v}")));
        assert_eq!(
            out,
            r#"a{background:url("X-a.png")} b{background:url('X-b.png' )} c{background:url(X-c.png)} d{x:myurl(d.png)}"#
        );
    }

    #[test]
    fn css_url_rewrite_leaves_unmatched_values_untouched() {
        let css = "a{background:url( \"keep.png\" )}";
        assert_eq!(rewrite_css_urls(css, &mut |_| None), css);
    }

    #[test]
    fn collects_remote_urls_from_img_style_blocks_and_style_attrs_only() {
        let html = concat!(
            r#"<style>.cover{background-image:url("https://example.com/bg.jpg")}</style>"#,
            r#"<img class="slide-bg-img" src="https://example.com/a.png?x=1&amp;y=2" alt="">"#,
            r#"<img src="https://example.com/a.png?x=1&amp;y=2">"#,
            r#"<img data-src="https://example.com/lazy.png" src="local.png">"#,
            r#"<div style="background:url(&quot;https://example.com/c.webp&quot;)"></div>"#,
            r#"<pre><code>background: url(https://example.com/in-code.png)</code></pre>"#,
            r#"<a href="https://example.com/page">link</a>"#,
        );
        assert_eq!(
            collect_remote_urls(html),
            vec![
                "https://example.com/a.png?x=1&amp;y=2",
                "https://example.com/bg.jpg",
                "https://example.com/c.webp",
            ]
        );
    }

    #[test]
    fn applies_data_uris_without_touching_other_content() {
        let html = concat!(
            r#"<img src="https://example.com/a.png" alt="a">"#,
            r#"<img src="https://example.com/missing.png">"#,
            r#"<div style="background:url(&quot;https://example.com/a.png&quot;)"></div>"#,
            r#"<p>https://example.com/a.png</p>"#,
        );
        let mut map = HashMap::new();
        map.insert(
            "https://example.com/a.png".to_string(),
            "data:image/png;base64,AAAA".to_string(),
        );
        assert_eq!(
            apply_remote_data_uris(html, &map),
            concat!(
                r#"<img src="data:image/png;base64,AAAA" alt="a">"#,
                r#"<img src="https://example.com/missing.png">"#,
                r#"<div style="background:url(&quot;data:image/png;base64,AAAA&quot;)"></div>"#,
                r#"<p>https://example.com/a.png</p>"#,
            )
        );
    }

    #[test]
    fn embeds_local_css_resources_relative_to_base_dir() {
        let tmp = std::env::temp_dir().join(format!("lectern_embed_css_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("img")).unwrap();
        std::fs::write(tmp.join("img/bg.png"), b"\x89PNG\r\n\x1a\nxx").unwrap();
        std::fs::write(tmp.join("font.woff2"), b"wOF2xx").unwrap();
        std::fs::write(tmp.join("notes.txt"), b"secret").unwrap();

        let css = r#".a{background:url("img/bg.png")} @font-face{src:url(font.woff2?v=1)} .b{background:url(notes.txt)} .c{background:url(missing.png)}"#;
        let out = embed_local_css_urls(css, Some(&tmp));
        assert!(out.contains(r#"url("data:image/png;base64,"#));
        assert!(out.contains("url(data:font/woff2;base64,"));
        assert!(
            out.contains("url(notes.txt)"),
            "画像・フォント以外は埋め込まない"
        );
        assert!(out.contains("url(missing.png)"));

        let html = r#"<div style="background-image:url(&quot;img/bg.png&quot;)"></div>"#;
        let out = embed_local_style_attr_urls(html, Some(&tmp));
        assert!(out.contains("url(&quot;data:image/png;base64,"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn embeddable_mime_accepts_images_and_fonts_only() {
        assert_eq!(
            embeddable_mime(Some("image/png; charset=binary"), "x", b"").as_deref(),
            Some("image/png")
        );
        assert_eq!(
            embeddable_mime(Some("application/font-woff"), "x", b"").as_deref(),
            Some("font/woff")
        );
        assert_eq!(embeddable_mime(Some("text/html"), "a.png", b"<html>"), None);
        assert_eq!(
            embeddable_mime(
                Some("application/octet-stream"),
                "https://x/a.bin",
                b"\x89PNG\r\n\x1a\n"
            )
            .as_deref(),
            Some("image/png")
        );
        assert_eq!(
            embeddable_mime(None, "https://x/photo.JPG?w=100", b"????").as_deref(),
            Some("image/jpeg")
        );
        assert_eq!(
            embeddable_mime(None, "https://x/style.css", b"body{}"),
            None
        );
    }
}
