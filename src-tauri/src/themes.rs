use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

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
        if let Some(ct) = fs::read_to_string(css_path)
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
                    if let Ok(css_content) = fs::read_to_string(&css_path) {
                        let collides_with_builtin = themes
                            .iter()
                            .any(|t| t.is_builtin && t.id.eq_ignore_ascii_case(&stem));
                        if collides_with_builtin {
                            // 内蔵テーマを上書きせず、別エントリとして選択可能にする
                            themes.push(ThemeInfo {
                                id: format!("local-{}", stem),
                                name: format!("Local: {}.css", stem),
                                css: css_content,
                                is_builtin: false,
                                file_path: Some(css_path.to_string_lossy().to_string()),
                            });
                        } else {
                            themes.push(ThemeInfo {
                                id: stem.clone(),
                                name: format!("Custom: {}.css", stem),
                                css: css_content,
                                is_builtin: false,
                                file_path: Some(css_path.to_string_lossy().to_string()),
                            });
                        }
                    }
                }
            }
        }
    }

    themes
}

/// カスタムテーマを `<workspace>/themes/<theme_id>.css` として保存する
pub fn save_custom_theme_file(
    workspace_path: &Path,
    theme_id: &str,
    css_content: &str,
) -> Result<ThemeInfo, String> {
    let clean_id = theme_id
        .trim()
        .trim_end_matches(".css")
        .replace(['/', '\\', ' '], "-");
    if clean_id.is_empty() {
        return Err("テーマ名を入力してください".to_string());
    }

    let themes_dir = workspace_path.join("themes");
    fs::create_dir_all(&themes_dir)
        .map_err(|e| format!("themesフォルダの作成に失敗しました: {}", e))?;

    let css_path = themes_dir.join(format!("{}.css", clean_id));
    fs::write(&css_path, css_content)
        .map_err(|e| format!("カスタムCSSの保存に失敗しました: {}", e))?;

    Ok(ThemeInfo {
        id: clean_id.clone(),
        name: format!("Custom: {}.css", clean_id),
        css: css_content.to_string(),
        is_builtin: false,
        file_path: Some(css_path.to_string_lossy().to_string()),
    })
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
        if let Ok(c) = fs::read_to_string(direct_path) {
            resolved_css = c;
            resolved_id = direct_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("custom")
                .to_string();
        }
    }

    // 2. 利用可能なテーマ一覧から検索
    if resolved_css.is_empty() {
        let clean_key = requested.trim_end_matches(".css");
        let available = list_available_themes(workspace_path);
        if let Some(found) = available
            .into_iter()
            .find(|t| t.id.eq_ignore_ascii_case(clean_key))
        {
            resolved_id = found.id;
            resolved_css = found.css;
        } else {
            resolved_id = "handout".to_string();
            resolved_css = THEME_HANDOUT_CSS.to_string();
        }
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
