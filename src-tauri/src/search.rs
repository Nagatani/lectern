//! フォルダ内の Markdown ファイルを横断検索する（検索のみ。書き換えは行わない）

use regex::{Regex, RegexBuilder};
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};

/// 返すヒット数の上限（超えた分は `truncated` で知らせる）
pub const MAX_TOTAL_HITS: usize = 1000;
/// これより大きいファイルは検索しない
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
/// フォルダをたどる深さの上限
const MAX_DEPTH: usize = 16;
/// プレビューに含める、ヒット位置より前の文字数（狭いサイドバーでも一致箇所が見えるよう短め）
const PREVIEW_BEFORE_CHARS: usize = 6;
/// プレビューに含める、ヒット位置より後の文字数
const PREVIEW_AFTER_CHARS: usize = 60;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SearchHit {
    /// 1 始まりの行番号
    pub line: usize,
    /// 行頭からの位置（UTF-16 単位。テキストエリアの選択範囲にそのまま使える）
    pub column: usize,
    /// 一致した長さ（UTF-16 単位）
    pub length: usize,
    /// 一致箇所の前後を切り出した 1 行のテキスト
    pub preview: String,
    /// `preview` 内での一致箇所の開始位置と長さ（UTF-16 単位）
    pub preview_start: usize,
    pub preview_length: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchFileResult {
    pub path: String,
    pub rel_path: String,
    pub hits: Vec<SearchHit>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchResponse {
    pub files: Vec<SearchFileResult>,
    pub total_hits: usize,
    pub truncated: bool,
    /// 調べられなかったファイル（UTF-8 以外、大きすぎる、読み取れない）の相対パス
    pub skipped: Vec<String>,
}

pub fn build_matcher(query: &str, case_sensitive: bool, use_regex: bool) -> Result<Regex, String> {
    let pattern = if use_regex {
        query.to_string()
    } else {
        regex::escape(query)
    };
    RegexBuilder::new(&pattern)
        .case_insensitive(!case_sensitive)
        .size_limit(1 << 20)
        .build()
        .map_err(|e| format!("正規表現が正しくありません: {}", e))
}

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// 1 つのファイル内容からヒットを集める（`limit` 件まで）
pub fn search_text(content: &str, matcher: &Regex, limit: usize) -> Vec<SearchHit> {
    // エディタと同じく、CR だけの改行も LF にそろえる
    let normalized = content.replace("\r\n", "\n").replace('\r', "\n");
    let mut hits = Vec::new();
    for (idx, line) in normalized.split('\n').enumerate() {
        for m in matcher.find_iter(line) {
            if m.start() == m.end() {
                continue; // 空文字にマッチする正規表現は無視
            }
            if hits.len() >= limit {
                return hits;
            }
            let before = &line[..m.start()];
            let matched = m.as_str();
            let after = &line[m.end()..];

            let before_chars: Vec<char> = before.chars().collect();
            let skip = before_chars.len().saturating_sub(PREVIEW_BEFORE_CHARS);
            let prefix: String = before_chars[skip..].iter().collect();
            let suffix: String = after.chars().take(PREVIEW_AFTER_CHARS).collect();
            let lead = if skip > 0 { "…" } else { "" };
            let tail = if after.chars().count() > PREVIEW_AFTER_CHARS {
                "…"
            } else {
                ""
            };
            let preview_prefix = format!("{}{}", lead, prefix.trim_start());

            hits.push(SearchHit {
                line: idx + 1,
                column: utf16_len(before),
                length: utf16_len(matched),
                preview: format!("{}{}{}{}", preview_prefix, matched, suffix, tail),
                preview_start: utf16_len(&preview_prefix),
                preview_length: utf16_len(matched),
            });
        }
    }
    hits
}

fn is_markdown(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown"))
}

/// フォルダ内の Markdown ファイルをファイル一覧と同じ順で返す（`recursive` ならサブフォルダも。隠しフォルダ等は除外）
pub fn list_markdown_files(dir: &Path, recursive: bool) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut ancestors = Vec::new();
    collect_markdown_files(
        dir,
        if recursive { 0 } else { MAX_DEPTH },
        &mut ancestors,
        &mut out,
    );
    out
}

/// `ancestors` は現在位置までのフォルダの実体。シンボリックリンクで親へ戻る循環を防ぐ
fn collect_markdown_files(
    dir: &Path,
    depth: usize,
    ancestors: &mut Vec<PathBuf>,
    out: &mut Vec<PathBuf>,
) {
    if depth > MAX_DEPTH {
        return;
    }
    let real = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    if ancestors.contains(&real) {
        return;
    }
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = read_dir.flatten().collect();
    entries.sort_by(|a, b| {
        crate::fs_ops::natural_name_cmp(
            &a.file_name().to_string_lossy(),
            &b.file_name().to_string_lossy(),
        )
    });
    let mut subdirs = Vec::new();
    for entry in entries {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || matches!(name.as_str(), "node_modules" | "target" | "dist") {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            subdirs.push(path);
        } else if path.is_file() && is_markdown(&path) {
            out.push(path);
        }
    }
    // ファイル一覧と同じく、各フォルダ直下のファイル → サブフォルダの順
    if depth >= MAX_DEPTH {
        return;
    }
    ancestors.push(real);
    for sub in subdirs {
        collect_markdown_files(&sub, depth + 1, ancestors, out);
    }
    ancestors.pop();
}

pub fn search_workspace(
    root: &Path,
    query: &str,
    case_sensitive: bool,
    use_regex: bool,
) -> Result<SearchResponse, String> {
    if query.is_empty() {
        return Ok(SearchResponse {
            files: Vec::new(),
            total_hits: 0,
            truncated: false,
            skipped: Vec::new(),
        });
    }
    if !root.is_dir() {
        return Err(format!("フォルダが見つかりません: {}", root.display()));
    }
    let matcher = build_matcher(query, case_sensitive, use_regex)?;

    let paths = list_markdown_files(root, true);

    let mut files = Vec::new();
    let mut total_hits = 0;
    let mut truncated = false;
    let mut skipped = Vec::new();
    for path in paths {
        if total_hits >= MAX_TOTAL_HITS {
            truncated = true;
            break;
        }
        let rel_path = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let is_searchable = fs::metadata(&path).is_ok_and(|m| m.len() <= MAX_FILE_BYTES);
        let content = if is_searchable {
            crate::fs_ops::read_file_utf8(&path).ok()
        } else {
            None
        };
        let Some(content) = content else {
            skipped.push(rel_path);
            continue;
        };
        let remaining = MAX_TOTAL_HITS - total_hits;
        let hits = search_text(&content, &matcher, remaining + 1);
        if hits.len() > remaining {
            truncated = true;
        }
        let hits: Vec<SearchHit> = hits.into_iter().take(remaining).collect();
        if hits.is_empty() {
            continue;
        }
        total_hits += hits.len();
        files.push(SearchFileResult {
            path: path.to_string_lossy().to_string(),
            rel_path,
            hits,
        });
    }

    Ok(SearchResponse {
        files,
        total_hits,
        truncated,
        skipped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lone_carriage_returns_end_lines_and_unreadable_files_are_reported() {
        let matcher = build_matcher("探す", false, false).unwrap();
        let hits = search_text("一\r二\r\n探す", &matcher, 10);
        assert_eq!((hits[0].line, hits[0].column), (3, 0));

        let dir = std::env::temp_dir().join(format!("lectern_skipped_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("sjis.md"), [0x82u8, 0xa0, 0x82, 0xa2]).unwrap();
        fs::write(dir.join("ok.md"), "本文").unwrap();
        let res = search_workspace(&dir, "あい", false, false).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!((res.total_hits, res.skipped), (0, vec!["sjis.md".into()]));
    }

    #[cfg(unix)]
    #[test]
    fn follows_symlinks_without_looping() {
        let dir = std::env::temp_dir().join(format!("lectern_links_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("a.md"), "x").unwrap();
        std::os::unix::fs::symlink(dir.join("a.md"), dir.join("link.md")).unwrap();
        std::os::unix::fs::symlink(&dir, dir.join("sub").join("loop")).unwrap();
        assert_eq!(list_markdown_files(&dir, true).len(), 2);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn finds_hits_with_utf16_columns_and_previews() {
        let m = build_matcher("マージ", true, false).unwrap();
        let hits = search_text("前置き\r\n# 😀 マージソートとマージ\n", &m, 10);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].line, 2);
        // "# 😀 " は UTF-16 で 5 単位（絵文字はサロゲートペア）
        assert_eq!(hits[0].column, 5);
        assert_eq!(hits[0].length, 3);
        assert_eq!(hits[0].preview, "# 😀 マージソートとマージ");
        assert_eq!(hits[0].preview_start, 5);
        assert_eq!(hits[1].column, 12);
    }

    #[test]
    fn plain_queries_are_literal_and_case_option_works() {
        let lit = build_matcher("a.b", false, false).unwrap();
        assert_eq!(search_text("axb a.b A.B", &lit, 10).len(), 2);
        let cs = build_matcher("a.b", true, false).unwrap();
        assert_eq!(search_text("axb a.b A.B", &cs, 10).len(), 1);
        let re = build_matcher(r"\d+", true, true).unwrap();
        assert_eq!(search_text("x1 y22 z", &re, 10).len(), 2);
        assert!(build_matcher("(", true, true).is_err());
        // 空文字にマッチするパターンでは結果を返さない
        let empty = build_matcher("x*", true, true).unwrap();
        assert!(search_text("abc", &empty, 10).is_empty());
    }

    #[test]
    fn long_lines_are_trimmed_around_the_match() {
        let m = build_matcher("needle", true, false).unwrap();
        let line = format!("{}needle{}", "a".repeat(100), "b".repeat(100));
        let hit = &search_text(&line, &m, 10)[0];
        assert!(hit.preview.starts_with('…') && hit.preview.ends_with('…'));
        assert_eq!(
            &hit.preview
                .chars()
                .skip(hit.preview_start)
                .take(6)
                .collect::<String>(),
            "needle"
        );
        assert_eq!(hit.column, 100);
    }

    #[test]
    fn walks_markdown_files_and_skips_hidden_folders() {
        let tmp = std::env::temp_dir().join(format!("lectern_search_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("sub")).unwrap();
        fs::create_dir_all(tmp.join(".git")).unwrap();
        fs::write(tmp.join("a.md"), "find me\n").unwrap();
        fs::write(
            tmp.join("sub").join("b.markdown"),
            "no\nfind me twice: find me\n",
        )
        .unwrap();
        fs::write(tmp.join("notes.txt"), "find me").unwrap();
        fs::write(tmp.join(".git").join("c.md"), "find me").unwrap();

        assert_eq!(list_markdown_files(&tmp, false), vec![tmp.join("a.md")]);
        assert_eq!(list_markdown_files(&tmp, true).len(), 2);

        let res = search_workspace(&tmp, "FIND ME", false, false).unwrap();
        let rels: Vec<_> = res.files.iter().map(|f| f.rel_path.as_str()).collect();
        assert_eq!(rels, vec!["a.md", "sub/b.markdown"]);
        assert_eq!(res.total_hits, 3);
        assert!(!res.truncated);
        assert_eq!(
            search_workspace(&tmp, "", false, false).unwrap().total_hits,
            0
        );
        let _ = fs::remove_dir_all(&tmp);
    }
}
