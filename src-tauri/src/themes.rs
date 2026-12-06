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

pub const THEME_DEFAULT_CSS: &str = include_str!("../assets/themes/default.css");

pub const THEME_ACADEMIC_CSS: &str = include_str!("../assets/themes/academic.css");

pub const THEME_CHALKBOARD_CSS: &str = include_str!("../assets/themes/chalkboard.css");

pub const THEME_MIDNIGHT_CSS: &str = include_str!("../assets/themes/midnight.css");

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
                        let collides_with_builtin =
                            themes.iter().any(|t| t.is_builtin && t.id.eq_ignore_ascii_case(&stem));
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
pub fn resolve_theme_css(
    workspace_path: Option<&Path>,
    theme_id_or_path: Option<&str>,
    extra_custom_css: Option<&str>,
) -> (String, String) {
    let requested = theme_id_or_path
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("handout");

    let mut resolved_css = String::new();
    let mut resolved_id = requested.to_string();

    // 1. 直接存在する .css ファイルパスが指定された場合 (CLI等)
    let direct_path = Path::new(requested);
    if direct_path.exists() && direct_path.is_file() {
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
    fn builtin_handout_is_not_shadowed_by_workspace_file_and_no_auto_create() {
        let tmp = std::env::temp_dir().join(format!(
            "lectern_themes_test_{}",
            std::process::id()
        ));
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
    fn all_five_builtin_themes_include_slide_layout_and_print_optimizations() {
        let themes = builtin_themes();
        assert_eq!(themes.len(), 5);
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
