//! 出力 HTML に含まれる画像・フォントへの参照を Data URI として埋め込み、オフラインでも閲覧できるようにする。
//!
//! - ローカル: CSS（テーマ・カスタム CSS・`style` 属性）の `url(...)` が指すローカルファイルを埋め込む
//!   （`<img>` のローカル画像は `converter` 側で埋め込み済み）
//! - リモート: 画像（`<img>`・`<picture>`・`poster` など）と CSS の `url(https://...)`・`@import` を取得して
//!   埋め込む（設定でオン/オフ）。動画・音声は大きいため埋め込まず、外部参照が残ることを知らせる
//!
//! 走査・書き換えはネットワークに依存しない純粋な関数として実装し、取得処理だけを `fetch_remote_resources` に分離する。

use crate::converter::percent_decode_path;
use crate::html_tags::{rewrite_attrs, rewrite_srcset};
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

/// 出力 HTML からの参照の種類
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RefKind {
    /// 画像・フォント
    Asset,
    /// CSS の `@import`
    Stylesheet,
    /// 動画・音声・字幕（埋め込まない）
    Media,
}

type RefRewriter<'a> = &'a mut dyn FnMut(RefKind, &str) -> Option<String>;

/// CSS テキスト中の `url(...)` と `@import` の値を `f` で置き換える（`f` が `None` を返したものはそのまま）。
/// 引用符は元の種類（`"` / `'` / `&quot;` / なし）を保つので、`style` 属性の中でも安全に使える。
/// コメントと、`@import`・`image-set()` 以外の文字列の中は対象外
pub fn rewrite_css_refs(css: &str, f: RefRewriter) -> String {
    let bytes = css.as_bytes();
    let starts_with = |at: usize, word: &str| {
        bytes
            .get(at..at + word.len())
            .is_some_and(|b| b.eq_ignore_ascii_case(word.as_bytes()))
    };
    let mut out = String::with_capacity(css.len());
    let mut copied = 0;
    let mut in_import = false;
    // `image-set(` の中にいる間の、開いた括弧の数
    let mut image_set_depth = 0;
    let mut i = 0;
    while i < bytes.len() {
        let kind = if in_import {
            RefKind::Stylesheet
        } else {
            RefKind::Asset
        };
        let after_ident = i > 0
            && (bytes[i - 1].is_ascii_alphanumeric()
                || matches!(bytes[i - 1], b'-' | b'_')
                || !bytes[i - 1].is_ascii());
        // 値の範囲と、その後に読み進める位置
        let found = match bytes[i] {
            b'/' if starts_with(i, "/*") => {
                i = css[i + 2..].find("*/").map_or(css.len(), |n| i + 2 + n + 2);
                continue;
            }
            b';' | b'{' | b'}' => {
                in_import = false;
                image_set_depth = 0;
                None
            }
            b'i' | b'I' if starts_with(i, "image-set(") => {
                image_set_depth = 1;
                i += "image-set(".len();
                continue;
            }
            b'(' if image_set_depth > 0 => {
                image_set_depth += 1;
                None
            }
            b')' if image_set_depth > 0 => {
                image_set_depth -= 1;
                None
            }
            b'@' if starts_with(i, "@import") => {
                in_import = true;
                i += "@import".len();
                continue;
            }
            quote @ (b'"' | b'\'') => {
                let end = string_end(bytes, i + 1, quote);
                // `type("image/avif")` の中は画像の指定ではない
                if in_import || image_set_depth == 1 {
                    Some((i + 1..end, end + 1))
                } else {
                    i = end + 1;
                    continue;
                }
            }
            b'u' | b'U' if !after_ident && starts_with(i, "url(") => {
                let open_end = i + "url(".len();
                let inner = css[open_end..].trim_start();
                let start = css.len() - inner.len();
                let quote = ["&quot;", "\"", "'"]
                    .into_iter()
                    .find(|q| inner.starts_with(q))
                    .unwrap_or("");
                let start = start + quote.len();
                let terminator = if quote.is_empty() { ")" } else { quote };
                let Some(len) = css[start..].find(terminator) else {
                    break;
                };
                let next = start + len + terminator.len();
                let closes_later = image_set_depth > 0 && !quote.is_empty();
                image_set_depth += usize::from(closes_later);
                Some((start..start + len, next))
            }
            _ => None,
        };
        let Some((value, next)) = found else {
            i += 1;
            continue;
        };
        if let Some(new_value) = f(kind, css[value.clone()].trim()) {
            out.push_str(&css[copied..value.start]);
            out.push_str(&new_value);
            copied = value.end;
        }
        // 1 つの @import が参照するのは最初の値だけ（後ろは layer() や supports()）
        in_import = false;
        i = next;
    }
    out.push_str(&css[copied..]);
    out
}

/// CSS の文字列の終わり（閉じる引用符か、閉じていないときは改行）の位置
fn string_end(bytes: &[u8], from: usize, quote: u8) -> usize {
    let mut i = from;
    while i < bytes.len() && bytes[i] != quote && bytes[i] != b'\n' {
        i += if bytes[i] == b'\\' { 2 } else { 1 };
    }
    i.min(bytes.len())
}

/// HTML 中の `style="..."` / `style='...'` 属性値に含まれる CSS `url(...)` を書き換える
pub fn rewrite_style_attr_urls(html: &str, f: RefRewriter) -> String {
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
        out.push_str(&rewrite_css_refs(value, f));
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
fn rewrite_style_block_urls(html: &str, f: RefRewriter) -> String {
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
        out.push_str(&rewrite_css_refs(
            &rest[content_start..content_start + content_len],
            f,
        ));
        rest = &rest[content_start + content_len..];
    }

    out.push_str(rest);
    out
}

/// 画像・動画などを参照する属性
const RESOURCE_ATTRS: [(&str, &str); 14] = [
    ("img", "src"),
    ("img", "srcset"),
    ("source", "srcset"),
    ("source", "src"),
    ("image", "href"),
    ("image", "xlink:href"),
    ("feimage", "href"),
    ("feimage", "xlink:href"),
    ("input", "src"),
    ("video", "poster"),
    ("video", "src"),
    ("audio", "src"),
    ("track", "src"),
    ("table", "background"),
];

/// HTML の属性からの参照を `f` で書き換える
fn rewrite_attr_refs(html: &str, f: RefRewriter) -> String {
    rewrite_attrs(html, &RESOURCE_ATTRS, &mut |tag, attr, value| {
        if attr == "srcset" {
            let new_value = rewrite_srcset(value, &mut |url| f(RefKind::Asset, url));
            return (new_value != value).then_some(new_value);
        }
        let is_media = attr == "src" && matches!(tag, "source" | "video" | "audio" | "track");
        f(
            if is_media {
                RefKind::Media
            } else {
                RefKind::Asset
            },
            value,
        )
    })
}

/// 出力 HTML 全体（属性・`<style>`・`style` 属性）の外部ファイルへの参照を `f` で書き換える
fn rewrite_all_resource_refs(html: &str, f: RefRewriter) -> String {
    let html = rewrite_attr_refs(html, f);
    let html = rewrite_style_block_urls(&html, f);
    rewrite_style_attr_urls(&html, f)
}

fn is_remote_url(value: &str) -> bool {
    let lower = value.get(..8).unwrap_or(value).to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

/// 参照の種類と、HTML 上の表記のままの URL
pub type RemoteRef = (RefKind, String);

/// 出力 HTML から http(s) の参照を出現順・重複なしで集める
pub fn collect_remote_refs(html: &str) -> Vec<RemoteRef> {
    let mut seen = HashSet::new();
    let mut refs = Vec::new();
    rewrite_all_resource_refs(html, &mut |kind, value| {
        let found = (kind, value.to_string());
        if is_remote_url(value) && seen.insert(found.clone()) {
            refs.push(found);
        }
        None
    });
    refs
}

/// `collect_remote_refs` の参照 → Data URI の対応表に従って出力 HTML を書き換える
pub fn apply_remote_data_uris(html: &str, data_uris: &HashMap<RemoteRef, String>) -> String {
    if data_uris.is_empty() {
        return html.to_string();
    }
    rewrite_all_resource_refs(html, &mut |kind, value| {
        data_uris.get(&(kind, value.to_string())).cloned()
    })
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
    rewrite_css_refs(css, &mut |kind, value| {
        (kind == RefKind::Asset)
            .then(|| local_resource_data_uri(value, base_dir))
            .flatten()
    })
}

/// HTML の `<style>`・`style` 属性中の `url()` や `srcset` などが指すローカルの画像・フォントを Data URI に埋め込む
/// （`<img src>` は `converter` 側で埋め込み済み）
pub fn embed_local_html_refs(html: &str, base_dir: Option<&Path>) -> String {
    let mut embed = |kind: RefKind, value: &str| {
        (kind == RefKind::Asset)
            .then(|| local_resource_data_uri(&html_unescape(value), base_dir))
            .flatten()
    };
    rewrite_all_resource_refs(html, &mut embed)
}

/// `<style>`・`style` 属性の `url()` のうち、見つからないローカルファイルを指すもの
pub fn find_missing_css_refs(html: &str, base_dir: Option<&Path>) -> Vec<String> {
    let mut missing = Vec::new();
    let mut check = |kind: RefKind, value: &str| {
        let value = html_unescape(value);
        let has_scheme = value
            .split_once(':')
            .is_some_and(|(scheme, _)| scheme.len() > 1 && !scheme.contains(['/', '.']));
        let is_local = kind == RefKind::Asset
            && !value.is_empty()
            && !value.starts_with(['#', '/'])
            && !has_scheme;
        if is_local && resolve_local_resource(&value, base_dir).is_none() {
            missing.push(value);
        }
        None
    };
    let html = rewrite_style_block_urls(html, &mut check);
    rewrite_style_attr_urls(&html, &mut check);
    missing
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
    /// HTML 上の参照 → Data URI
    pub data_uris: HashMap<RemoteRef, String>,
    /// 取得・埋め込みできなかった URL（取得先の表記）
    pub failed: Vec<String>,
}

/// `@import` した CSS の中の `@import` をたどる深さの上限
const MAX_IMPORT_DEPTH: usize = 3;

/// 取得した CSS の中の参照を、CSS の場所を基準にした絶対 URL に直す
fn absolutize_css_refs(css: &str, css_url: &str) -> String {
    let Ok(base) = reqwest::Url::parse(css_url) else {
        return css.to_string();
    };
    rewrite_css_refs(css, &mut |_, value| {
        let is_local_ref = value.is_empty()
            || value.starts_with('#')
            || value
                .get(..5)
                .is_some_and(|s| s.eq_ignore_ascii_case("data:"));
        (!is_local_ref)
            .then(|| base.join(value).ok().map(|url| url.to_string()))
            .flatten()
    })
}

/// （Data URI, その中で埋め込めなかった URL）を返す取得処理。CSS は `@import` で再帰するため `Box` に入れる
type FetchFuture<'a> = std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<(String, Vec<String>), String>> + Send + 'a>,
>;

/// CSS を取得し、その中の画像・フォント・`@import` も埋め込んだ Data URI にする
fn fetch_stylesheet<'a>(
    client: &'a reqwest::Client,
    url: &'a str,
    depth: usize,
) -> FetchFuture<'a> {
    Box::pin(async move {
        let (content_type, bytes, final_url) = fetch_bytes(client, url).await?;
        if !content_type.is_some_and(|ct| ct.to_ascii_lowercase().starts_with("text/css")) {
            return Err("CSS ではありません".to_string());
        }
        let css = absolutize_css_refs(&String::from_utf8_lossy(&bytes), &final_url);
        let mut seen = HashSet::new();
        let mut refs = Vec::new();
        rewrite_css_refs(&css, &mut |kind, value| {
            let found = (kind, value.to_string());
            if is_remote_url(value) && seen.insert(found.clone()) {
                refs.push(found);
            }
            None
        });
        let outcome = fetch_refs(client, refs, depth + 1).await;
        let css = rewrite_css_refs(&css, &mut |kind, value| {
            outcome.data_uris.get(&(kind, value.to_string())).cloned()
        });
        Ok((to_data_uri("text/css", css.as_bytes()), outcome.failed))
    })
}

/// (Content-Type, 本体, リダイレクト後の URL)
async fn fetch_bytes(
    client: &reqwest::Client,
    url: &str,
) -> Result<(Option<String>, Vec<u8>, String), String> {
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
    let final_url = response.url().to_string();
    let bytes = response.bytes().await.map_err(|e| e.to_string())?;
    if bytes.len() > MAX_REMOTE_BYTES {
        return Err("サイズが大きすぎます".to_string());
    }
    Ok((content_type, bytes.to_vec(), final_url))
}

/// 1 つの参照を取得する。戻り値は（Data URI, その中で埋め込めなかった URL）
async fn fetch_one(
    client: &reqwest::Client,
    kind: RefKind,
    url: &str,
    depth: usize,
) -> Result<(String, Vec<String>), String> {
    match kind {
        RefKind::Media => Err("動画・音声は埋め込みません".to_string()),
        RefKind::Stylesheet if depth >= MAX_IMPORT_DEPTH => {
            Err("@import の入れ子が深すぎます".to_string())
        }
        RefKind::Stylesheet => fetch_stylesheet(client, url, depth).await,
        RefKind::Asset => {
            let (content_type, bytes, _) = fetch_bytes(client, url).await?;
            let mime = embeddable_mime(content_type.as_deref(), url, &bytes)
                .ok_or_else(|| "画像・フォントではありません".to_string())?;
            Ok((to_data_uri(&mime, &bytes), Vec::new()))
        }
    }
}

/// `collect_remote_refs` で集めた参照を取得し、Data URI の対応表を作る
pub async fn fetch_remote_resources(refs: Vec<RemoteRef>) -> RemoteFetchOutcome {
    let mut outcome = RemoteFetchOutcome::default();
    if refs.is_empty() {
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
            outcome.failed = refs
                .into_iter()
                .map(|(_, url)| html_unescape(&url))
                .collect();
            return outcome;
        }
    };
    fetch_refs(&client, refs, 0).await
}

async fn fetch_refs(
    client: &reqwest::Client,
    refs: Vec<RemoteRef>,
    depth: usize,
) -> RemoteFetchOutcome {
    let mut outcome = RemoteFetchOutcome::default();

    for chunk in refs.chunks(FETCH_CONCURRENCY) {
        let handles: Vec<_> = chunk
            .iter()
            .map(|(kind, raw)| {
                let client = client.clone();
                let (kind, url) = (*kind, html_unescape(raw));
                tauri::async_runtime::spawn(
                    async move { fetch_one(&client, kind, &url, depth).await },
                )
            })
            .collect();
        for (handle, found) in handles.into_iter().zip(chunk) {
            match handle.await {
                Ok(Ok((data_uri, nested_failures))) => {
                    outcome.data_uris.insert(found.clone(), data_uri);
                    outcome.failed.extend(nested_failures);
                }
                _ => outcome.failed.push(html_unescape(&found.1)),
            }
        }
    }
    outcome.failed.dedup();
    outcome
}

/// 出力 HTML 内の http(s) の参照を取得して埋め込む。戻り値は（書き換え後の HTML, 外部参照のまま残った URL）
pub async fn embed_remote_resources(html: String) -> (String, Vec<String>) {
    let refs = collect_remote_refs(&html);
    if refs.is_empty() {
        return (html, Vec::new());
    }
    let outcome = fetch_remote_resources(refs).await;
    (
        apply_remote_data_uris(&html, &outcome.data_uris),
        outcome.failed,
    )
}

/// PDF 用に、Web 上の画像・フォントを先に取得して埋め込む。
/// 応答しないサーバーへの参照が残っているとブラウザが印刷を始めないため、取得できなかったものは空にする
pub async fn embed_remote_resources_for_pdf(html: String) -> (String, Vec<String>) {
    let refs = collect_remote_refs(&html);
    if refs.is_empty() {
        return (html, Vec::new());
    }
    // 動画・音声は PDF に載らないので、取得せず知らせもしない
    let wanted = refs
        .iter()
        .filter(|(kind, _)| *kind != RefKind::Media)
        .cloned()
        .collect();
    let mut outcome = fetch_remote_resources(wanted).await;
    for found in refs {
        let empty = match found.0 {
            RefKind::Stylesheet => "data:text/css,",
            RefKind::Asset | RefKind::Media => "data:,",
        };
        outcome
            .data_uris
            .entry(found)
            .or_insert_with(|| empty.to_string());
    }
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
        let out = rewrite_css_refs(css, &mut |_, v| Some(format!("X-{v}")));
        assert_eq!(
            out,
            r#"a{background:url("X-a.png")} b{background:url( 'X-b.png' )} c{background:url(X-c.png)} d{x:myurl(d.png)}"#
        );
    }

    #[test]
    fn css_rewrite_reads_strings_in_image_set_but_not_types() {
        let css = r#"a{background:image-set("a.png" type("image/png") 1x, url(b.png) 2x)} b{content:"c.png"}"#;
        assert_eq!(
            rewrite_css_refs(css, &mut |_, v| Some(format!("X-{v}"))),
            r#"a{background:image-set("X-a.png" type("image/png") 1x, url(X-b.png) 2x)} b{content:"c.png"}"#
        );
    }

    #[test]
    fn local_css_refs_that_do_not_exist_are_reported() {
        let html = concat!(
            "<style>a{background:url(missing-a.png)} b{background:url(https://example.com/x.png)}",
            " c{fill:url(#grad)} d{background:url(data:image/png;base64,AA)}</style>",
            r#"<p style="background:url('missing-b.png')">x</p>"#,
        );
        assert_eq!(
            find_missing_css_refs(html, Some(&std::env::temp_dir())),
            ["missing-a.png", "missing-b.png"]
        );
    }

    #[test]
    fn css_url_rewrite_leaves_unmatched_values_untouched() {
        let css = "a{background:url( \"keep.png\" )}";
        assert_eq!(rewrite_css_refs(css, &mut |_, _| None), css);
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
        let urls: Vec<_> = collect_remote_refs(html).into_iter().map(|r| r.1).collect();
        assert_eq!(
            urls,
            vec![
                "https://example.com/a.png?x=1&amp;y=2",
                "https://example.com/bg.jpg",
                "https://example.com/c.webp",
            ]
        );
    }

    #[test]
    fn finds_every_kind_of_external_reference() {
        let html = concat!(
            r#"<style>/* url(https://e.com/comment.png) */ @import "https://e.com/a.css" screen;"#,
            r#"@IMPORT URL(https://e.com/b.css) layer(x); a::before{content:"url(https://e.com/str.png)"}"#,
            r#"b{background:URL('https://e.com/upper.png')}</style>"#,
            r#"<picture><source srcset="https://e.com/1.webp 1x, https://e.com/2.webp 2x"><img src="x.png"></picture>"#,
            r#"<video poster="https://e.com/p.jpg" src="https://e.com/v.mp4"></video>"#,
            r#"<svg><image xlink:href="https://e.com/i.png"/></svg>"#,
        );
        let refs: Vec<_> = collect_remote_refs(html)
            .into_iter()
            .map(|(kind, url)| (kind, url.replace("https://e.com/", "")))
            .collect();
        let expected = [
            (RefKind::Asset, "1.webp"),
            (RefKind::Asset, "2.webp"),
            (RefKind::Asset, "p.jpg"),
            (RefKind::Media, "v.mp4"),
            (RefKind::Asset, "i.png"),
            (RefKind::Stylesheet, "a.css"),
            (RefKind::Stylesheet, "b.css"),
            (RefKind::Asset, "upper.png"),
        ]
        .map(|(kind, url)| (kind, url.to_string()));
        assert_eq!(refs, expected);
    }

    #[test]
    fn urls_in_a_fetched_stylesheet_are_relative_to_it() {
        assert_eq!(
            absolutize_css_refs(
                r#"@import "b.css"; @font-face{src:url(../f/a.woff2),url(data:font/woff2;base64,AA)}"#,
                "https://e.com/css/a.css?v=1"
            ),
            r#"@import "https://e.com/css/b.css"; @font-face{src:url(https://e.com/f/a.woff2),url(data:font/woff2;base64,AA)}"#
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
            (RefKind::Asset, "https://example.com/a.png".to_string()),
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
        let out = embed_local_html_refs(html, Some(&tmp));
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
