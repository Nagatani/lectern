use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::sync::LazyLock;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThemeInfo {
    pub id: String,
    pub name: String,
    pub css: String,
    pub is_builtin: bool,
    pub file_path: Option<String>,
}

pub const THEME_HANDOUT_CSS: &str = include_str!("../assets/themes/handout.css");

pub const THEME_HANDOUT_SLIDE_CSS: &str = include_str!("../assets/themes/handout-slide.css");

pub const THEME_DEFAULT_CSS: &str = include_str!("../assets/themes/default.css");

pub const THEME_ACADEMIC_CSS: &str = include_str!("../assets/themes/academic.css");

pub const THEME_CHALKBOARD_CSS: &str = include_str!("../assets/themes/chalkboard.css");

pub const THEME_MIDNIGHT_CSS: &str = include_str!("../assets/themes/midnight.css");

/// コードブロックのシンタックスハイライト配色
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeTheme {
    Light,
    Dark,
}

/// テーマ CSS を読む。先頭の BOM が残ると、最初のセレクターの一部とみなされて効かなくなる
fn read_css(path: &Path) -> std::io::Result<String> {
    let css = fs::read_to_string(path)?;
    Ok(css
        .strip_prefix('\u{FEFF}')
        .map_or(css.clone(), str::to_string))
}

/// テーマ CSS 内の宣言 `lectern-code-theme: light|dark`（コメント内に書く）を読み取る
pub fn code_theme_from_css(css: &str) -> Option<CodeTheme> {
    const KEY: &str = "lectern-code-theme";
    let mut rest = css;
    while let Some(idx) = rest.find(KEY) {
        let after = rest[idx + KEY.len()..].trim_start();
        if let Some(value) = after.strip_prefix(':') {
            let word: String = value
                .trim_start()
                .chars()
                .take_while(|c| c.is_ascii_alphabetic())
                .collect();
            match word.to_ascii_lowercase().as_str() {
                "light" => return Some(CodeTheme::Light),
                "dark" => return Some(CodeTheme::Dark),
                _ => {}
            }
        }
        rest = &rest[idx + KEY.len()..];
    }
    None
}

/// テーマ ID からコードブロック配色を決める。
/// 1. 内蔵テーマ → その CSS の宣言
/// 2. ワークスペースの `themes/<id>.css`（`local-<id>` は `<id>.css`）→ その宣言
/// 3. 宣言がない場合: 旧来の明色テーマ名 (`sunset-warm`) は light、それ以外は dark
pub fn code_theme_for_theme(workspace_path: Option<&Path>, theme_id: &str) -> CodeTheme {
    let id = theme_id.trim().trim_end_matches(".css");
    let is_local_override = id.starts_with("local-");
    if !is_local_override {
        if let Some(builtin) = builtin_themes()
            .into_iter()
            .find(|t| t.id.eq_ignore_ascii_case(id))
        {
            if let Some(ct) = code_theme_from_css(&builtin.css) {
                return ct;
            }
        }
    }

    let file_stem = id.strip_prefix("local-").unwrap_or(id);
    let is_safe_stem = !file_stem.is_empty()
        && !file_stem.contains(['/', '\\'])
        && file_stem != "."
        && file_stem != "..";
    if let (Some(ws), true) = (workspace_path, is_safe_stem) {
        let css_path = ws.join("themes").join(format!("{}.css", file_stem));
        if let Some(ct) = read_css(&css_path)
            .ok()
            .as_deref()
            .and_then(code_theme_from_css)
        {
            return ct;
        }
    }

    if file_stem.eq_ignore_ascii_case("sunset-warm") {
        CodeTheme::Light
    } else {
        CodeTheme::Dark
    }
}

static THEME_ID_SELECTOR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"\[\s*data-lecture-theme\s*=\s*(?:"([^"\]]*)"|'([^'\]]*)'|([^"'\]\s]+))\s*\]"#)
        .unwrap()
});

/// CSS の識別子として使えない ASCII 文字をエスケープする
fn css_ident(id: &str) -> String {
    id.chars()
        .flat_map(|c| {
            let plain = !c.is_ascii() || c.is_ascii_alphanumeric() || c == '-' || c == '_';
            (!plain).then_some('\\').into_iter().chain([c])
        })
        .collect()
}

/// 内蔵テーマなどを元にしたカスタムテーマのセレクターを、そのテーマ自身の ID に合わせる。
///
/// 内蔵の CSS は `[data-lecture-theme="handout"]` のように ID で対象を絞っているため、
/// 別の ID で保存したままではどこにも一致しない。自分の ID を使っている CSS は変更しない
pub fn retarget_theme_css(css: &str, theme_id: &str) -> String {
    let old_ids: BTreeSet<&str> = THEME_ID_SELECTOR
        .captures_iter(css)
        .filter_map(|c| c.get(1).or(c.get(2)).or(c.get(3)).map(|m| m.as_str()))
        .collect();
    if old_ids.is_empty() || old_ids.contains(theme_id) {
        return css.to_string();
    }
    let mut out = THEME_ID_SELECTOR
        .replace_all(css, |_: &regex::Captures| {
            format!("[data-lecture-theme=\"{}\"]", theme_id)
        })
        .into_owned();
    for old in old_ids {
        let class = Regex::new(&format!(
            r"\.theme-{}([^\w-]|$)",
            regex::escape(&css_ident(old))
        ))
        .unwrap();
        out = class
            .replace_all(&out, |c: &regex::Captures| {
                format!(".theme-{}{}", css_ident(theme_id), &c[1])
            })
            .into_owned();
    }
    out
}

fn is_builtin_id(id: &str) -> bool {
    builtin_themes()
        .iter()
        .any(|t| t.id.eq_ignore_ascii_case(id))
}

pub fn builtin_themes() -> Vec<ThemeInfo> {
    vec![
        ThemeInfo {
            id: "handout".to_string(),
            name: "Handout (講義レジュメ・明朝)".to_string(),
            css: THEME_HANDOUT_CSS.to_string(),
            is_builtin: true,
            file_path: None,
        },
        ThemeInfo {
            id: "handout-slide".to_string(),
            name: "Handout Slide (講義スライド・ゴシック)".to_string(),
            css: THEME_HANDOUT_SLIDE_CSS.to_string(),
            is_builtin: true,
            file_path: None,
        },
        ThemeInfo {
            id: "default".to_string(),
            name: "Modern (モダン・サンセリフ)".to_string(),
            css: THEME_DEFAULT_CSS.to_string(),
            is_builtin: true,
            file_path: None,
        },
        ThemeInfo {
            id: "academic".to_string(),
            name: "Academic (論文・モノグラフ)".to_string(),
            css: THEME_ACADEMIC_CSS.to_string(),
            is_builtin: true,
            file_path: None,
        },
        ThemeInfo {
            id: "chalkboard".to_string(),
            name: "Chalkboard (黒板・チョーク)".to_string(),
            css: THEME_CHALKBOARD_CSS.to_string(),
            is_builtin: true,
            file_path: None,
        },
        ThemeInfo {
            id: "midnight".to_string(),
            name: "Midnight (ダーク・プロジェクター)".to_string(),
            css: THEME_MIDNIGHT_CSS.to_string(),
            is_builtin: true,
            file_path: None,
        },
    ]
}

/// ワークスペースの `themes/` フォルダ内の `.css` ファイルを含めた全利用可能テーマ一覧を返す
///
/// 内蔵テーマ (`handout` 等) は常にアプリの最新定義をそのまま使用し、
/// フォルダを開くだけで勝手に `themes/` や `handout.css` を自動生成・上書きしない。
pub fn list_available_themes(workspace_path: Option<&Path>) -> Vec<ThemeInfo> {
    let mut themes = builtin_themes();

    if let Some(ws) = workspace_path {
        let themes_dir = ws.join("themes");
        if themes_dir.exists() && themes_dir.is_dir() {
            if let Ok(entries) = fs::read_dir(&themes_dir) {
                let mut custom_files = Vec::new();
                for item in entries.flatten() {
                    let path = item.path();
                    if path
                        .extension()
                        .and_then(|e| e.to_str())
                        .map(|e| e.eq_ignore_ascii_case("css"))
                        .unwrap_or(false)
                    {
                        custom_files.push(path);
                    }
                }
                custom_files.sort();

                for css_path in custom_files {
                    let stem = css_path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("custom")
                        .to_string();
                    if let Ok(css_content) = read_css(&css_path) {
                        themes.push(custom_theme_info(&stem, &css_content, &css_path));
                    }
                }
            }
        }
    }

    themes
}

/// `themes/<stem>.css` のテーマ情報。内蔵テーマと同名なら上書きせず `local-<stem>` として扱う
fn custom_theme_info(stem: &str, css: &str, path: &Path) -> ThemeInfo {
    let (id, label) = if is_builtin_id(stem) {
        (format!("local-{}", stem), "Local")
    } else {
        (stem.to_string(), "Custom")
    };
    ThemeInfo {
        css: retarget_theme_css(css, &id),
        id,
        name: format!("{}: {}.css", label, stem),
        is_builtin: false,
        file_path: Some(path.to_string_lossy().to_string()),
    }
}

/// 同名のテーマが既にあるときのエラーの先頭（フロントエンドが確認ダイアログを出す目印）
pub const THEME_EXISTS_PREFIX: &str = "THEME_EXISTS:";

/// カスタムテーマを `<workspace>/themes/<theme_id>.css` として保存する。
/// `overwrite` が false で同名のファイルがあれば、書き込まずに `THEME_EXISTS:` で始まるエラーを返す
pub fn save_custom_theme_file(
    workspace_path: &Path,
    theme_id: &str,
    css_content: &str,
    overwrite: bool,
) -> Result<ThemeInfo, String> {
    // ID は CSS のセレクター・YAML・ファイル名に使われるため、区切りになる文字は `-` にする
    let clean_id: String = theme_id
        .trim()
        .trim_end_matches(".css")
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '-'
            }
        })
        .collect();
    // 一覧の `local-handout` は themes/handout.css を指す
    let clean_id = match clean_id.strip_prefix("local-") {
        Some(rest) if is_builtin_id(rest) => rest.to_string(),
        _ => clean_id,
    };
    if clean_id.trim_matches(['.', '-']).is_empty() {
        return Err("テーマ名を入力してください".to_string());
    }

    let themes_dir = workspace_path.join("themes");
    fs::create_dir_all(&themes_dir)
        .map_err(|e| format!("themesフォルダの作成に失敗しました: {}", e))?;

    let css_path = themes_dir.join(format!("{}.css", clean_id));
    if !overwrite && css_path.exists() {
        return Err(format!("{}{}.css", THEME_EXISTS_PREFIX, clean_id));
    }
    let info = custom_theme_info(&clean_id, css_content, &css_path);
    fs::write(&css_path, &info.css)
        .map_err(|e| format!("カスタムCSSの保存に失敗しました: {}", e))?;
    Ok(info)
}

/// テーマ ID（`.css` 付きでもよい）に一致するテーマ
pub fn find_theme(workspace_path: Option<&Path>, theme_id: &str) -> Option<ThemeInfo> {
    let id = theme_id.trim().trim_end_matches(".css");
    list_available_themes(workspace_path)
        .into_iter()
        .find(|t| t.id.eq_ignore_ascii_case(id))
}

/// 指定されたテーマID（または直接の `.css` パス）と追加インラインCSSから、最終的なテーマCSSを解決する
/// テーマ ID（内蔵 / ワークスペースの `themes/*.css`）からテーマ CSS を解決する。
/// フロントマターの `theme:` は他人の書いた Markdown からも来るため、ここではファイルパスとして解釈しない
pub fn resolve_theme_css(
    workspace_path: Option<&Path>,
    theme_id: Option<&str>,
    extra_custom_css: Option<&str>,
) -> (String, String) {
    resolve_theme_css_impl(workspace_path, theme_id, extra_custom_css, false)
}

/// CLI 用: `--theme` に `.css` ファイルのパスも指定できる（相対パスはカレントディレクトリ基準）
pub fn resolve_theme_css_allowing_path(
    workspace_path: Option<&Path>,
    theme_id_or_path: Option<&str>,
    extra_custom_css: Option<&str>,
) -> (String, String) {
    resolve_theme_css_impl(workspace_path, theme_id_or_path, extra_custom_css, true)
}

fn resolve_theme_css_impl(
    workspace_path: Option<&Path>,
    theme_id_or_path: Option<&str>,
    extra_custom_css: Option<&str>,
    allow_file_path: bool,
) -> (String, String) {
    let requested = theme_id_or_path
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("handout");

    let mut resolved_css = String::new();
    let mut resolved_id = requested.to_string();

    // 1. 直接存在する .css ファイルパスが指定された場合 (CLI等)
    let direct_path = Path::new(requested);
    if allow_file_path && direct_path.is_file() {
        if let Ok(c) = read_css(direct_path) {
            resolved_id = direct_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("custom")
                .to_string();
            resolved_css = retarget_theme_css(&c, &resolved_id);
        }
    }

    // 2. 利用可能なテーマ一覧から検索
    if resolved_css.is_empty() {
        let found = find_theme(workspace_path, requested);
        resolved_id = found.as_ref().map_or("handout", |t| &t.id).to_string();
        resolved_css = found.map_or_else(|| THEME_HANDOUT_CSS.to_string(), |t| t.css);
    }

    if let Some(extra) = extra_custom_css.filter(|s| !s.trim().is_empty()) {
        resolved_css.push_str("\n/* Inline Custom CSS Override */\n");
        resolved_css.push_str(extra);
    }

    (resolved_id, resolved_css)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_file_paths_are_only_honored_for_the_cli() {
        let tmp = std::env::temp_dir().join(format!("lectern_theme_path_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let css_path = tmp.join("secret.css");
        fs::write(&css_path, ".x { color: red; }").unwrap();
        let path_str = css_path.to_string_lossy().to_string();

        // GUI / frontmatter: a path is not read, falls back to the default theme
        let (id, css) = resolve_theme_css(None, Some(&path_str), None);
        assert_eq!(id, "handout");
        assert!(!css.contains(".x { color: red; }"));

        // CLI: explicit --theme path is allowed
        let (id, css) = resolve_theme_css_allowing_path(None, Some(&path_str), None);
        assert_eq!(id, "secret");
        assert!(css.contains(".x { color: red; }"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn a_byte_order_mark_is_not_part_of_the_theme() {
        let dir = std::env::temp_dir().join(format!("lectern-theme-bom-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("bom.css");
        fs::write(&path, "\u{FEFF}.lecture-render-root { color: red; }").unwrap();
        let css = read_css(&path).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert!(css.starts_with(".lecture-render-root"));
    }

    #[test]
    fn copies_of_builtin_themes_match_their_new_id() {
        let css = retarget_theme_css(THEME_HANDOUT_CSS, "my-handout");
        assert!(css.contains(r#".lecture-render-root[data-lecture-theme="my-handout"] h1"#));
        assert!(css.contains("body.mode-document.theme-my-handout,"));
        assert!(!css.contains(r#"data-lecture-theme="handout""#));
        assert!(!css.contains(".theme-handout"));
        assert_eq!(retarget_theme_css(&css, "my-handout"), css);

        let own = r#"[data-lecture-theme='mine'] h1 {} [data-lecture-theme=handout] h1 {}"#;
        assert_eq!(retarget_theme_css(own, "mine"), own, "own id is in use");
        assert_eq!(
            retarget_theme_css(
                "body.theme-a.x {} .theme-ab {} [data-lecture-theme=a] {}",
                "v1.2"
            ),
            r#"body.theme-v1\.2.x {} .theme-ab {} [data-lecture-theme="v1.2"] {}"#
        );
    }

    #[test]
    fn saving_a_theme_asks_before_replacing_and_never_shadows_a_builtin() {
        let tmp = std::env::temp_dir().join(format!("lectern_theme_save_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let saved = save_custom_theme_file(&tmp, "handout", THEME_HANDOUT_CSS, false).unwrap();
        assert_eq!(saved.id, "local-handout");
        assert!(saved.css.contains(r#"data-lecture-theme="local-handout""#));
        assert!(tmp.join("themes/handout.css").is_file());
        assert!(list_available_themes(Some(&tmp))
            .iter()
            .any(|t| t.id == saved.id && t.css == saved.css));

        // 一覧の ID のまま保存しても、同じファイルを指す
        let err = save_custom_theme_file(&tmp, "local-handout", "a", false).unwrap_err();
        assert_eq!(err, "THEME_EXISTS:handout.css");
        let again = save_custom_theme_file(&tmp, "local-handout", "a", true).unwrap();
        assert_eq!(again.id, "local-handout");
        assert_eq!(
            fs::read_to_string(tmp.join("themes/handout.css")).unwrap(),
            "a"
        );

        let odd = save_custom_theme_file(&tmp, "青 \"テーマ\"", "a", false).unwrap();
        assert_eq!(odd.id, "青--テーマ-");
        assert!(save_custom_theme_file(&tmp, " .. ", "a", false).is_err());
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn code_theme_follows_css_declaration_with_legacy_fallbacks() {
        assert_eq!(
            code_theme_from_css("/* lectern-code-theme: light */"),
            Some(CodeTheme::Light)
        );
        assert_eq!(
            code_theme_from_css("/* lectern-code-theme:DARK */"),
            Some(CodeTheme::Dark)
        );
        assert_eq!(code_theme_from_css("/* nothing here */"), None);
        assert_eq!(code_theme_from_css("/* lectern-code-theme: blue */"), None);

        assert_eq!(code_theme_for_theme(None, "handout"), CodeTheme::Light);
        assert_eq!(
            code_theme_for_theme(None, "handout-slide"),
            CodeTheme::Light
        );
        assert_eq!(code_theme_for_theme(None, "academic"), CodeTheme::Light);
        assert_eq!(code_theme_for_theme(None, "midnight"), CodeTheme::Dark);
        assert_eq!(code_theme_for_theme(None, "default"), CodeTheme::Dark);
        assert_eq!(code_theme_for_theme(None, "sunset-warm"), CodeTheme::Light);
        assert_eq!(
            code_theme_for_theme(None, "unknown-custom"),
            CodeTheme::Dark
        );

        let tmp = std::env::temp_dir().join(format!("lectern_code_theme_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("themes")).unwrap();
        fs::write(
            tmp.join("themes").join("paper.css"),
            "/* lectern-code-theme: light */",
        )
        .unwrap();
        fs::write(
            tmp.join("themes").join("handout.css"),
            "/* lectern-code-theme: dark */",
        )
        .unwrap();
        assert_eq!(code_theme_for_theme(Some(&tmp), "paper"), CodeTheme::Light);
        assert_eq!(
            code_theme_for_theme(Some(&tmp), "local-handout"),
            CodeTheme::Dark
        );
        assert_eq!(
            code_theme_for_theme(Some(&tmp), "handout"),
            CodeTheme::Light,
            "built-in wins"
        );
        assert_eq!(
            code_theme_for_theme(Some(&tmp), "../paper"),
            CodeTheme::Dark,
            "no traversal"
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn builtin_handout_is_not_shadowed_by_workspace_file_and_no_auto_create() {
        let tmp = std::env::temp_dir().join(format!("lectern_themes_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        // themes/ が無いワークスペースを開いても自動生成しない
        let themes = list_available_themes(Some(&tmp));
        assert!(!tmp.join("themes").exists());
        assert!(themes.iter().any(|t| t.id == "handout" && t.is_builtin));

        // 古い themes/handout.css が存在しても内蔵 handout は上書きされない
        fs::create_dir_all(tmp.join("themes")).unwrap();
        fs::write(tmp.join("themes/handout.css"), "/* stale css */").unwrap();

        let themes_with_stale = list_available_themes(Some(&tmp));
        let builtin = themes_with_stale
            .iter()
            .find(|t| t.id == "handout")
            .unwrap();
        assert!(builtin.is_builtin);
        assert_eq!(builtin.css, THEME_HANDOUT_CSS);

        let local_copy = themes_with_stale
            .iter()
            .find(|t| t.id == "local-handout")
            .unwrap();
        assert!(!local_copy.is_builtin);
        assert_eq!(local_copy.css, "/* stale css */");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn all_builtin_themes_include_slide_layout_and_print_optimizations() {
        let themes = builtin_themes();
        assert_eq!(themes.len(), 6);
        for theme in &themes {
            assert!(
                theme.css.contains(".lecture-slide .code-block-wrapper pre"),
                "theme '{}' missing slide code-block sizing",
                theme.id
            );
            assert!(
                theme.css.contains(".lecture-slide .mermaid-container svg"),
                "theme '{}' missing slide mermaid sizing",
                theme.id
            );
            assert!(
                theme.css.contains(".lecture-slide img"),
                "theme '{}' missing slide image max-height",
                theme.id
            );
            assert!(
                theme.css.contains("@media print"),
                "theme '{}' missing print media rules",
                theme.id
            );
        }
    }
}
