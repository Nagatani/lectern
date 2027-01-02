mod backups;
mod block_scan;
mod code_colors;
pub mod converter;
pub mod embed;
pub mod fs_ops;
mod heading_ids;
mod html_tags;
mod markdown;
pub mod pdf;
pub mod quit;
mod sanitize;
pub mod search;
mod slide_layout;
pub mod themes;

use converter::{
    build_slideshow_html_with_base_dir, build_standalone_html_with_base_dir,
    compile_lecture_markdown, CompileResult, ImageMode,
};
use fs_ops::{
    create_directory, create_new_markdown, delete_entry, list_markdown_workspace, read_file_utf8,
    rename_entry, resolve_default_workspace, trash_entry, write_file_utf8, write_output_file,
    FileEntry,
};
use pdf::render_html_to_pdf;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use tauri::menu::{Menu, MenuBuilder, MenuItemBuilder, PredefinedMenuItem, SubmenuBuilder};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_window_state::StateFlags;
use themes::{list_available_themes, resolve_theme_css, save_custom_theme_file, ThemeInfo};

/// Finder / エクスプローラーや起動時の引数で渡され、まだ開いていないファイル・フォルダ
#[derive(Default)]
struct PendingOpenState(Mutex<Vec<String>>);

/// 起動時の引数のうち、開くファイル・フォルダ（先頭はアプリ自身のパス）
fn paths_from_args(args: &[String], cwd: &Path) -> Vec<String> {
    args.iter()
        .skip(1)
        .filter(|arg| !arg.is_empty() && !arg.starts_with('-'))
        .map(|arg| cwd.join(arg).to_string_lossy().to_string())
        .collect()
}

/// 開くファイルを受け取り、フロントエンドに知らせる。起動の途中なら、準備ができたときに取りに来る
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn request_open(app: &AppHandle, paths: Vec<String>) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
    if paths.is_empty() {
        return;
    }
    if let Ok(mut pending) = app.state::<PendingOpenState>().0.lock() {
        pending.extend(paths);
    }
    let _ = app.emit("open-paths", ());
}

/// まだ開いていないファイル・フォルダを受け取る
#[tauri::command]
fn take_pending_open_paths(state: State<'_, PendingOpenState>) -> Vec<String> {
    state
        .0
        .lock()
        .map(|mut pending| std::mem::take(&mut *pending))
        .unwrap_or_default()
}

struct RecentWorkspacesMenuState(Mutex<Vec<String>>);

/// プレビュー画像用に asset プロトコルのスコープへ追加済みのディレクトリ（重複登録を避ける）
#[derive(Default)]
struct AssetScopeState(Mutex<HashSet<PathBuf>>);

/// プレビュー中の Markdown があるディレクトリ配下の画像を asset URL で読めるようにする
fn allow_preview_asset_dir(app: &AppHandle, state: &AssetScopeState, dir: &Path) -> bool {
    let Ok(canonical) = dir.canonicalize() else {
        return false;
    };
    let Ok(mut allowed) = state.0.lock() else {
        return false;
    };
    if allowed.contains(&canonical) {
        return true;
    }
    match app.asset_protocol_scope().allow_directory(&canonical, true) {
        Ok(()) => {
            allowed.insert(canonical);
            true
        }
        Err(_) => false,
    }
}

#[derive(Debug, Clone, Serialize)]
struct MenuActionPayload {
    action: String,
    path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportResult {
    pub output_path: String,
    pub bytes_written: u64,
    pub message: String,
    /// Web 上の画像・フォントの埋め込みで取得できなかった URL（埋め込みがオフ・対象なしなら空）
    #[serde(default)]
    pub remote_failed: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DroppedPathInfo {
    pub is_dir: bool,
    pub workspace_path: String,
    pub file_path: Option<String>,
    pub file_name: Option<String>,
}

#[tauri::command]
fn get_default_workspace() -> String {
    resolve_default_workspace().to_string_lossy().to_string()
}

#[tauri::command]
fn get_parent_directory(path: String) -> Option<String> {
    let p = Path::new(&path);
    p.parent()
        .filter(|parent| !parent.as_os_str().is_empty() && *parent != p)
        .map(|parent| parent.to_string_lossy().to_string())
}

#[tauri::command]
fn inspect_dropped_path(path: String) -> Result<DroppedPathInfo, String> {
    let p = Path::new(&path);
    if !p.exists() {
        return Err(format!("パスが存在しません: {}", path));
    }
    if p.is_dir() {
        Ok(DroppedPathInfo {
            is_dir: true,
            workspace_path: p.to_string_lossy().to_string(),
            file_path: None,
            file_name: None,
        })
    } else {
        let parent = p
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_string_lossy()
            .to_string();
        let name = p
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        Ok(DroppedPathInfo {
            is_dir: false,
            workspace_path: parent,
            file_path: Some(p.to_string_lossy().to_string()),
            file_name: Some(name),
        })
    }
}

/// 出力した HTML / PDF を既定のアプリで開く。
/// 任意のファイル（実行ファイルなど）を開けないよう、拡張子を出力形式に限定する
#[tauri::command]
fn open_exported_file(path: String) -> Result<(), String> {
    let target = Path::new(&path);
    let ext = target
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    if !matches!(ext.as_str(), "html" | "htm" | "pdf") {
        return Err("HTML / PDF ファイル以外は開けません".to_string());
    }
    if !target.is_file() {
        return Err(format!("ファイルが見つかりません: {}", path));
    }
    open_with_default_app(target)
}

/// 既定のアプリで開いてよいリンクか検証し、正規化した URL を返す
fn parse_external_url(url: &str) -> Result<tauri::Url, String> {
    let parsed =
        tauri::Url::parse(url.trim()).map_err(|e| format!("URL の形式が不正です: {}", e))?;
    if !matches!(parsed.scheme(), "http" | "https" | "mailto" | "tel") {
        return Err(format!("対応していないリンクです: {}", url));
    }
    Ok(parsed)
}

/// プレビュー内のリンクを既定のブラウザ・メールアプリで開く
#[tauri::command]
fn open_external_url(url: String) -> Result<(), String> {
    let url = parse_external_url(&url)?;
    #[cfg(target_os = "macos")]
    let mut cmd = Command::new("open");
    // explorer.exe は URL によってフォルダーを開いてしまうため、URL 専用のハンドラーを使う
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = Command::new("rundll32.exe");
        c.arg("url.dll,FileProtocolHandler");
        c
    };
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    let mut cmd = Command::new("xdg-open");

    cmd.arg(url.as_str())
        .spawn()
        .map_err(|e| format!("既定のアプリを起動できませんでした: {}", e))?;
    Ok(())
}

/// アプリ本体の画面への遷移（起動・再読み込み）か。
/// 同じオリジンでも、相対リンクによる別ページへの遷移は含めない
fn is_app_page_url(url: &tauri::Url, dev_url: Option<&tauri::Url>) -> bool {
    if !matches!(url.path(), "" | "/" | "/index.html") {
        return false;
    }
    match dev_url {
        Some(dev) => url.origin() == dev.origin(),
        // macOS / Linux は tauri://localhost、Windows は http(s)://tauri.localhost
        None => match url.scheme() {
            "tauri" => url.host_str() == Some("localhost"),
            "http" | "https" => url.host_str() == Some("tauri.localhost"),
            _ => false,
        },
    }
}

/// リンクなどでアプリの画面そのものが別のページに置き換わるのを防ぐ
fn navigation_guard<R: tauri::Runtime>() -> tauri::plugin::TauriPlugin<R> {
    tauri::plugin::Builder::new("navigation-guard")
        .on_navigation(|webview, url| {
            let config = webview.config();
            let dev_url = config.build.dev_url.as_ref().filter(|_| tauri::is_dev());
            is_app_page_url(url, dev_url)
        })
        .build()
}

fn open_with_default_app(target: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = Command::new("open");
        c.arg(target);
        c
    };
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = Command::new("explorer.exe");
        c.arg(target);
        c
    };
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    let mut cmd = {
        let mut c = Command::new("xdg-open");
        c.arg(target);
        c
    };
    cmd.spawn()
        .map_err(|e| format!("ファイルを開けませんでした: {}", e))?;
    Ok(())
}

#[tauri::command]
fn reveal_in_file_explorer(path: String) -> Result<(), String> {
    let target = Path::new(&path);
    if !target.exists() {
        return Err(format!("指定されたパスが存在しません: {}", path));
    }

    #[cfg(target_os = "macos")]
    {
        let mut cmd = Command::new("open");
        if target.is_file() {
            cmd.arg("-R").arg(target);
        } else {
            cmd.arg(target);
        }
        cmd.spawn()
            .map_err(|e| format!("Finder の起動に失敗しました: {}", e))?;
    }

    #[cfg(target_os = "windows")]
    {
        let mut cmd = Command::new("explorer.exe");
        if target.is_file() {
            cmd.arg(format!("/select,{}", target.to_string_lossy()));
        } else {
            cmd.arg(target);
        }
        cmd.spawn()
            .map_err(|e| format!("エクスプローラーの起動に失敗しました: {}", e))?;
    }

    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        let dir = if target.is_file() {
            target.parent().unwrap_or(target)
        } else {
            target
        };
        Command::new("xdg-open")
            .arg(dir)
            .spawn()
            .map_err(|e| format!("ファイルマネージャーの起動に失敗しました: {}", e))?;
    }

    Ok(())
}

#[tauri::command]
fn open_in_terminal(path: String) -> Result<(), String> {
    let target = Path::new(&path);
    if !target.exists() {
        return Err(format!("指定されたパスが存在しません: {}", path));
    }
    let dir = if target.is_file() {
        target.parent().unwrap_or(target)
    } else {
        target
    };

    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg("-a")
            .arg("Terminal")
            .arg(dir)
            .spawn()
            .map_err(|e| format!("ターミナルの起動に失敗しました: {}", e))?;
    }

    #[cfg(target_os = "windows")]
    {
        let wt_ok = Command::new("wt.exe").arg("-d").arg(dir).spawn().is_ok();
        if !wt_ok {
            Command::new("cmd")
                .args(["/C", "start", "cmd", "/K", "cd", "/D"])
                .arg(dir)
                .spawn()
                .map_err(|e| format!("コマンドプロンプトの起動に失敗しました: {}", e))?;
        }
    }

    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        let launched = [
            "x-terminal-emulator",
            "gnome-terminal",
            "konsole",
            "xfce4-terminal",
            "alacritty",
            "xterm",
        ]
        .iter()
        .any(|bin| Command::new(bin).current_dir(dir).spawn().is_ok());
        if !launched {
            return Err("利用可能なターミナルアプリが見つかりませんでした".to_string());
        }
    }

    Ok(())
}

#[tauri::command]
async fn pick_workspace_folder(current_path: Option<String>) -> Option<String> {
    let mut dialog = rfd::AsyncFileDialog::new().set_title("講義フォルダ（ワークスペース）を選択");
    if let Some(p) = current_path.filter(|s| !s.trim().is_empty()) {
        let dir = Path::new(&p);
        if dir.exists() && dir.is_dir() {
            dialog = dialog.set_directory(dir);
        }
    }
    dialog
        .pick_folder()
        .await
        .map(|handle| handle.path().to_string_lossy().to_string())
}

#[tauri::command]
fn list_workspace_files(workspace_path: String) -> Result<Vec<FileEntry>, String> {
    list_markdown_workspace(Path::new(&workspace_path))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileWithMeta {
    pub content: String,
    pub mtime_ms: Option<u64>,
    /// 元のファイルに BOM が付いていたか（`content` には含めない。保存時に元へ戻すため）
    pub has_bom: bool,
}

#[tauri::command]
fn read_markdown_file(file_path: String) -> Result<String, String> {
    read_file_utf8(Path::new(&file_path))
}

/// 内容と最終更新時刻をまとめて返す（保存時の外部変更検知に使う）
#[tauri::command]
fn read_markdown_file_with_meta(file_path: String) -> Result<FileWithMeta, String> {
    let path = Path::new(&file_path);
    let content = read_file_utf8(path)?;
    Ok(FileWithMeta {
        content,
        has_bom: fs_ops::has_utf8_bom(path),
        mtime_ms: fs_ops::file_mtime_ms(path),
    })
}

#[tauri::command]
fn get_file_mtime(file_path: String) -> Option<u64> {
    fs_ops::file_mtime_ms(Path::new(&file_path))
}

/// 保存して保存後の更新時刻を返す。`expected_mtime_ms` がディスクと食い違う場合は上書きせず競合エラーを返す
#[tauri::command]
fn save_markdown_file(
    file_path: String,
    content: String,
    expected_mtime_ms: Option<u64>,
    accepted: Option<Vec<String>>,
) -> Result<Option<u64>, String> {
    let accepted = accepted.unwrap_or_default();
    let accepted: Vec<&str> = accepted.iter().map(String::as_str).collect();
    fs_ops::save_markdown_checked(
        Path::new(&file_path),
        &content,
        expected_mtime_ms,
        &accepted,
    )
}

#[tauri::command]
async fn create_markdown_file(
    workspace_path: String,
    file_name: Option<String>,
    initial_content: Option<String>,
    template_root: Option<String>,
) -> Result<Option<String>, String> {
    let template_root = template_root
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(Path::new);
    // もし file_name が直接渡された場合はその名前で作成、渡されない場合は OS 標準の保存ダイアログを開く
    if let Some(name) = file_name.filter(|s| !s.trim().is_empty()) {
        let created = create_new_markdown(Path::new(&workspace_path), &name, template_root)?;
        if let Some(content) = initial_content {
            write_file_utf8(&created, &content)?;
        }
        return Ok(Some(created.to_string_lossy().to_string()));
    }

    let mut dialog = rfd::AsyncFileDialog::new()
        .set_title("新規講義 Markdown ファイルを作成")
        .add_filter("Markdown Document", &["md", "markdown"])
        .set_file_name("new_lecture.md");

    let ws_dir = Path::new(&workspace_path);
    if ws_dir.exists() && ws_dir.is_dir() {
        dialog = dialog.set_directory(ws_dir);
    }

    let Some(handle) = dialog.save_file().await else {
        return Ok(None);
    };

    let target_path = handle.path().to_path_buf();
    let content_to_write = if let Some(content) = initial_content {
        content
    } else {
        let stem = target_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("新規講義資料");

        fs_ops::new_lecture_content(template_root, stem)?
    };

    write_file_utf8(&target_path, &content_to_write)?;
    Ok(Some(target_path.to_string_lossy().to_string()))
}

/// 新規作成のひな形のパスを返す（まだなければ作る）
#[tauri::command]
fn ensure_lecture_template(workspace_path: String) -> Result<String, String> {
    fs_ops::ensure_lecture_template(Path::new(&workspace_path))
        .map(|path| path.to_string_lossy().to_string())
}

/// 「別名で保存」用の保存ダイアログ（書き込みはフロントエンドが行う）
#[tauri::command]
async fn pick_markdown_save_path(
    current_path: Option<String>,
    workspace_path: String,
) -> Result<Option<String>, String> {
    let current = current_path
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(Path::new);
    let dir = current
        .and_then(Path::parent)
        .filter(|d| d.is_dir())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from(&workspace_path));
    let file_name = current
        .and_then(Path::file_name)
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "new_lecture.md".to_string());

    let mut dialog = rfd::AsyncFileDialog::new()
        .set_title("別名で保存")
        .add_filter("Markdown Document", &["md", "markdown"])
        .set_file_name(&file_name);
    if dir.is_dir() {
        dialog = dialog.set_directory(&dir);
    }
    Ok(dialog
        .save_file()
        .await
        .map(|h| h.path().to_string_lossy().to_string()))
}

fn backup_dir(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_data_dir()
        .map(|d| d.join("unsaved-backups"))
        .map_err(|e| format!("アプリのデータフォルダが見つかりません: {e}"))
}

/// 未保存の変更があるかを記録する（メニュー以外からの終了で確認するかどうかに使う）
#[tauri::command]
fn set_unsaved_state(unsaved: bool) {
    quit::set_unsaved(unsaved);
}

#[tauri::command]
fn write_unsaved_backup(app: AppHandle, key: String, json: String) -> Result<(), String> {
    backups::write_backup(&backup_dir(&app)?, &key, &json)
}

#[tauri::command]
fn remove_unsaved_backup(app: AppHandle, key: String) -> Result<(), String> {
    backups::remove_backup(&backup_dir(&app)?, &key)
}

#[tauri::command]
fn list_unsaved_backups(app: AppHandle) -> Result<Vec<String>, String> {
    Ok(backups::list_backups(&backup_dir(&app)?))
}

#[tauri::command]
fn create_folder(parent_dir: String, name: String) -> Result<String, String> {
    let created = create_directory(Path::new(&parent_dir), &name)?;
    Ok(created.to_string_lossy().to_string())
}

#[tauri::command]
fn rename_workspace_entry(old_path: String, new_name: String) -> Result<String, String> {
    let renamed = rename_entry(Path::new(&old_path), &new_name)?;
    Ok(renamed.to_string_lossy().to_string())
}

#[tauri::command]
fn delete_workspace_entry(target_path: String, permanent: bool) -> Result<(), String> {
    let target = Path::new(&target_path);
    if permanent {
        delete_entry(target)
    } else {
        trash_entry(target)
    }
}

#[tauri::command]
fn compile_markdown(
    app: AppHandle,
    asset_scope: State<'_, AssetScopeState>,
    markdown: String,
    mode: String,
    theme_id: Option<String>,
    base_dir: Option<String>,
    workspace_path: Option<String>,
) -> CompileResult {
    let base_path = base_dir
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(Path::new);
    let workspace = workspace_path
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(Path::new);

    // コードブロック配色は、表示テーマ（指定 → フロントマター → handout）の CSS 宣言で決める
    let effective_theme = theme_id
        .clone()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| converter::frontmatter_theme(&markdown))
        .unwrap_or_else(|| "handout".to_string());
    // 見つからないテーマ名は、表示と同じく既定のテーマとして扱う
    let (effective_theme, _) = resolve_theme_css(workspace, Some(&effective_theme), None);
    let code_theme = themes::code_theme_for_theme(workspace, &effective_theme);

    // asset スコープに登録できたディレクトリ配下の画像だけを asset URL で参照し、
    // それ以外（登録失敗時やディレクトリ外の画像）は Data URI で埋め込む
    let asset_scope_ready =
        base_path.is_some_and(|dir| allow_preview_asset_dir(&app, &asset_scope, dir));
    let image_mode = if asset_scope_ready {
        ImageMode::AssetUrl
    } else {
        ImageMode::DataUri
    };
    converter::compile_lecture_markdown_with_image_mode(
        &markdown,
        &mode,
        theme_id.as_deref(),
        base_path,
        image_mode,
        Some(code_theme),
    )
}

#[tauri::command]
async fn pick_image_file(
    workspace_path: String,
    current_file_path: Option<String>,
) -> Option<String> {
    let base_dir = current_file_path
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .and_then(|p| Path::new(p).parent())
        .unwrap_or_else(|| Path::new(&workspace_path));

    let mut dialog = rfd::AsyncFileDialog::new()
        .set_title("埋め込む画像ファイルを選択 (JPEG / PNG / GIF / WebP / SVG)")
        .add_filter(
            "Image Files",
            &[
                "png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "ico", "avif",
            ],
        );

    if base_dir.exists() && base_dir.is_dir() {
        dialog = dialog.set_directory(base_dir);
    }

    let handle = dialog.pick_file().await?;
    Some(handle.path().to_string_lossy().to_string())
}

/// 画像を資料からの相対パスで参照できるようにする（作業フォルダの外にあればコピーする）
#[tauri::command(async)]
fn link_image(
    base_dir: String,
    workspace_path: String,
    image_path: String,
) -> Result<fs_ops::LinkedImage, String> {
    fs_ops::link_image(
        Path::new(&base_dir),
        Path::new(&workspace_path),
        Path::new(&image_path),
    )
}

#[tauri::command]
fn save_pasted_image(
    base_dir: String,
    image_bytes: Vec<u8>,
    ext: String,
) -> Result<String, String> {
    fs_ops::save_pasted_image(Path::new(&base_dir), &image_bytes, &ext)
}

#[tauri::command]
fn list_themes(workspace_path: String) -> Vec<ThemeInfo> {
    let ws = if workspace_path.trim().is_empty() {
        None
    } else {
        Some(Path::new(&workspace_path))
    };
    list_available_themes(ws)
}

#[tauri::command]
fn save_custom_theme(
    workspace_path: String,
    theme_id: String,
    css_content: String,
    overwrite: bool,
) -> Result<ThemeInfo, String> {
    save_custom_theme_file(
        Path::new(&workspace_path),
        &theme_id,
        &css_content,
        overwrite,
    )
}

fn default_export_dir_and_filename(
    source_path: Option<&str>,
    workspace_path: &str,
    extension: &str,
) -> (PathBuf, String) {
    if let Some(src) = source_path.filter(|s| !s.trim().is_empty()) {
        let p = Path::new(src);
        let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("lecture");
        let dir = p
            .parent()
            .unwrap_or_else(|| Path::new(workspace_path))
            .to_path_buf();
        (dir, format!("{}.{}", stem, extension))
    } else {
        (
            PathBuf::from(workspace_path),
            format!("lecture.{}", extension),
        )
    }
}

/// 出力先の指定方法
#[derive(Debug, Default, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExportTarget {
    /// 指定されていればダイアログを出さずにこのパスへ出力する（「同じ設定で再出力」）
    output_path: Option<String>,
    /// ダイアログの初期フォルダ・ファイル名（前回の出力先）
    suggested_path: Option<String>,
}

/// 再出力のパスとして使えるか（拡張子が出力形式と一致し、親フォルダが存在する）
fn usable_export_path(path: &str, filter_exts: &[&str]) -> Option<PathBuf> {
    let candidate = PathBuf::from(path);
    let ext = candidate.extension()?.to_str()?.to_ascii_lowercase();
    let parent_ok = candidate.parent().is_some_and(|p| p.is_dir());
    (filter_exts.contains(&ext.as_str()) && parent_ok && candidate.is_absolute())
        .then_some(candidate)
}

/// 出力先を決める。戻り値は (出力パス, 画像解決の基準フォルダ)。キャンセル時は None
async fn pick_export_destination(
    source_path: Option<&str>,
    workspace_path: &str,
    target: &ExportTarget,
    dialog_title: &str,
    filter_name: &str,
    filter_exts: &[&str],
    extension: &str,
) -> Result<Option<(PathBuf, PathBuf)>, String> {
    let (default_dir, mut default_filename) =
        default_export_dir_and_filename(source_path, workspace_path, extension);

    if let Some(path) = target.output_path.as_deref() {
        let out = usable_export_path(path, filter_exts).ok_or_else(|| {
            format!(
                "前回の出力先に書き込めません（フォルダが存在しない可能性があります）: {}",
                path
            )
        })?;
        return Ok(Some((out, default_dir)));
    }

    let mut dialog_dir = default_dir.clone();
    if let Some(suggested) = target
        .suggested_path
        .as_deref()
        .and_then(|p| usable_export_path(p, filter_exts))
    {
        if let (Some(dir), Some(name)) = (suggested.parent(), suggested.file_name()) {
            dialog_dir = dir.to_path_buf();
            default_filename = name.to_string_lossy().to_string();
        }
    }

    let mut dialog = rfd::AsyncFileDialog::new()
        .set_title(dialog_title)
        .add_filter(filter_name, filter_exts)
        .set_file_name(&default_filename);
    if dialog_dir.is_dir() {
        dialog = dialog.set_directory(&dialog_dir);
    }

    let Some(handle) = dialog.save_file().await else {
        return Ok(None);
    };
    Ok(Some((handle.path().to_path_buf(), default_dir)))
}

/// 指定テーマ → フロントマターの `theme:` → 既定 (handout) の順でテーマ CSS を解決する
fn resolve_export_theme(
    markdown: &str,
    mode: &str,
    workspace_path: &str,
    theme_id: Option<&str>,
    custom_css: Option<&str>,
) -> (String, String, CompileResult) {
    let compiled = compile_lecture_markdown(markdown, mode);
    let requested_theme = theme_id.or(compiled.theme.as_deref());
    let (resolved_id, resolved_css) =
        resolve_theme_css(Some(Path::new(workspace_path)), requested_theme, custom_css);
    (resolved_id, resolved_css, compiled)
}

fn mode_label(mode: &str) -> &'static str {
    if mode == "slide" {
        "スライド"
    } else {
        "ドキュメント"
    }
}

/// 設定でオンのとき、出力 HTML 内の Web 上の画像・フォントを取得して Data URI に埋め込む
async fn maybe_embed_remote(html: String, embed_remote: Option<bool>) -> (String, Vec<String>) {
    if embed_remote.unwrap_or(false) {
        embed::embed_remote_resources(html).await
    } else {
        (html, Vec::new())
    }
}

#[tauri::command]
#[allow(clippy::too_many_arguments)] // Tauri コマンドの引数はフロントエンドから個別に渡される
async fn export_lecture_html(
    source_path: Option<String>,
    workspace_path: String,
    markdown: String,
    rendered_body_html: Option<String>,
    mode: String,
    theme_id: Option<String>,
    custom_css: Option<String>,
    target: Option<ExportTarget>,
    embed_remote: Option<bool>,
) -> Result<Option<ExportResult>, String> {
    let Some((out_path, base_dir)) = pick_export_destination(
        source_path.as_deref(),
        &workspace_path,
        &target.unwrap_or_default(),
        "HTMLファイルの保存先を選択",
        "HTML Document",
        &["html", "htm"],
        "html",
    )
    .await?
    else {
        return Ok(None);
    };

    let (resolved_id, resolved_css, _) = resolve_export_theme(
        &markdown,
        &mode,
        &workspace_path,
        theme_id.as_deref(),
        custom_css.as_deref(),
    );
    let full_html = build_standalone_html_with_base_dir(
        &markdown,
        rendered_body_html.as_deref(),
        &mode,
        Some(&resolved_id),
        Some(&resolved_css),
        Some(&base_dir),
    );
    let (full_html, remote_failed) = maybe_embed_remote(full_html, embed_remote).await;
    write_output_file(&out_path, full_html.as_bytes())?;
    let bytes = full_html.len() as u64;

    Ok(Some(ExportResult {
        output_path: out_path.to_string_lossy().to_string(),
        bytes_written: bytes,
        message: format!(
            "HTMLファイルを出力しました ({} Mode / Theme: {}, {:.1} KB)",
            mode_label(&mode),
            resolved_id,
            bytes as f64 / 1024.0
        ),
        remote_failed,
    }))
}

#[tauri::command]
#[allow(clippy::too_many_arguments)] // Tauri コマンドの引数はフロントエンドから個別に渡される
async fn export_lecture_slideshow_html(
    source_path: Option<String>,
    workspace_path: String,
    markdown: String,
    rendered_body_html: Option<String>,
    theme_id: Option<String>,
    custom_css: Option<String>,
    target: Option<ExportTarget>,
    embed_remote: Option<bool>,
) -> Result<Option<ExportResult>, String> {
    let Some((out_path, base_dir)) = pick_export_destination(
        source_path.as_deref(),
        &workspace_path,
        &target.unwrap_or_default(),
        "スライドショー HTML ファイルの保存先を選択",
        "HTML Slideshow",
        &["html", "htm"],
        "html",
    )
    .await?
    else {
        return Ok(None);
    };

    let (resolved_id, resolved_css, compiled) = resolve_export_theme(
        &markdown,
        "slide",
        &workspace_path,
        theme_id.as_deref(),
        custom_css.as_deref(),
    );
    let full_html = build_slideshow_html_with_base_dir(
        &markdown,
        rendered_body_html.as_deref(),
        Some(&resolved_id),
        Some(&resolved_css),
        Some(&base_dir),
    );
    let (full_html, remote_failed) = maybe_embed_remote(full_html, embed_remote).await;
    write_output_file(&out_path, full_html.as_bytes())?;
    let bytes = full_html.len() as u64;

    Ok(Some(ExportResult {
        output_path: out_path.to_string_lossy().to_string(),
        bytes_written: bytes,
        message: format!(
            "スライドショー HTML を出力しました (全 {} 枚 / Theme: {}, {:.1} KB)",
            compiled.slide_count,
            resolved_id,
            bytes as f64 / 1024.0
        ),
        remote_failed,
    }))
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct MarkdownFileRef {
    path: String,
    /// `dir` からの相対パス（区切りは `/`）
    rel_path: String,
}

/// 一括出力の対象：フォルダ内の Markdown ファイル（`recursive` ならサブフォルダも）
#[tauri::command]
fn list_markdown_files(dir: String, recursive: bool) -> Result<Vec<MarkdownFileRef>, String> {
    let root = Path::new(&dir);
    if !root.is_dir() {
        return Err(format!("フォルダが見つかりません: {}", dir));
    }
    Ok(search::list_markdown_files(root, recursive)
        .into_iter()
        .map(|p| MarkdownFileRef {
            rel_path: p
                .strip_prefix(root)
                .unwrap_or(&p)
                .to_string_lossy()
                .replace('\\', "/"),
            path: p.to_string_lossy().to_string(),
        })
        .collect())
}

#[tauri::command]
async fn pick_output_folder(current_path: Option<String>) -> Option<String> {
    let mut dialog = rfd::AsyncFileDialog::new().set_title("出力先のフォルダを選択");
    if let Some(p) = current_path.filter(|s| !s.trim().is_empty()) {
        if Path::new(&p).is_dir() {
            dialog = dialog.set_directory(&p);
        }
    }
    dialog
        .pick_folder()
        .await
        .map(|handle| handle.path().to_string_lossy().to_string())
}

/// 一括出力での出力ファイルのパス。
/// `out_root` が無ければ元ファイルと同じフォルダ、あれば `source_root` からの相対フォルダ構成を `out_root` の下に再現する
fn batch_output_path(
    source: &Path,
    source_root: &Path,
    out_root: Option<&Path>,
    kind: &str,
    keep_extension: bool,
) -> PathBuf {
    // 同じフォルダに lecture.md と lecture.markdown があるときは、拡張子を残して別のファイルにする
    let stem = if keep_extension {
        source.file_name()
    } else {
        source.file_stem()
    };
    let stem = stem
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "lecture".to_string());
    let file_name = match kind {
        "pdf" => format!("{}.pdf", stem),
        "slideshow" => format!("{}-slideshow.html", stem),
        _ => format!("{}.html", stem),
    };
    let source_dir = source.parent().unwrap_or(source_root);
    let dir = match out_root {
        Some(root) => match source_dir.strip_prefix(source_root) {
            Ok(rel) => root.join(rel),
            Err(_) => root.to_path_buf(),
        },
        None => source_dir.to_path_buf(),
    };
    dir.join(file_name)
}

/// 一括出力の 1 ファイル分の出力パスを決め、必要なら出力先フォルダを作る
#[tauri::command]
fn prepare_batch_output(
    source_path: String,
    source_root: String,
    out_root: Option<String>,
    kind: String,
    keep_extension: Option<bool>,
) -> Result<String, String> {
    let out_root = out_root.filter(|s| !s.trim().is_empty());
    if let Some(root) = out_root.as_deref() {
        if !Path::new(root).is_absolute() {
            return Err(format!("出力先のフォルダが正しくありません: {}", root));
        }
    }
    let out = batch_output_path(
        Path::new(&source_path),
        Path::new(&source_root),
        out_root.as_deref().map(Path::new),
        &kind,
        keep_extension.unwrap_or(false),
    );
    if let Some(parent) = out.parent() {
        fs::create_dir_all(parent).map_err(|e| {
            format!(
                "出力先フォルダを作成できません ({}): {}",
                parent.display(),
                e
            )
        })?;
    }
    Ok(out.to_string_lossy().to_string())
}

/// フォルダ内の Markdown ファイルを横断検索する（ファイルは書き換えない）
#[tauri::command]
async fn search_workspace(
    workspace_path: String,
    query: String,
    case_sensitive: bool,
    use_regex: bool,
) -> Result<search::SearchResponse, String> {
    tauri::async_runtime::spawn_blocking(move || {
        search::search_workspace(
            Path::new(&workspace_path),
            &query,
            case_sensitive,
            use_regex,
        )
    })
    .await
    .map_err(|e| format!("検索に失敗しました: {}", e))?
}

/// アプリ内の更新を使えるか。開発版（デバッグビルド）で更新すると、ビルドの出力先がリリース版で置き換わる
#[tauri::command]
fn updates_supported() -> bool {
    !cfg!(debug_assertions)
}

/// 現在の Markdown をスライドショー HTML として一時フォルダに書き出し、既定のブラウザで開く。
/// `start_slide` は 1 始まりのスライド番号（発表を始める位置）
#[tauri::command]
fn start_slideshow(
    source_path: Option<String>,
    workspace_path: String,
    markdown: String,
    rendered_body_html: Option<String>,
    theme_id: Option<String>,
    custom_css: Option<String>,
    start_slide: Option<u32>,
) -> Result<String, String> {
    let (default_dir, file_name) =
        default_export_dir_and_filename(source_path.as_deref(), &workspace_path, "html");
    let base_dir = source_path
        .as_deref()
        .and_then(|p| Path::new(p).parent())
        .map(Path::to_path_buf)
        .unwrap_or(default_dir);

    let (resolved_id, resolved_css, _) = resolve_export_theme(
        &markdown,
        "slide",
        &workspace_path,
        theme_id.as_deref(),
        custom_css.as_deref(),
    );
    let html = build_slideshow_html_with_base_dir(
        &markdown,
        rendered_body_html.as_deref(),
        Some(&resolved_id),
        Some(&resolved_css),
        Some(&base_dir),
    );
    let html = with_start_slide(&html, start_slide.unwrap_or(1).max(1));

    let dir = std::env::temp_dir().join("lectern-slideshow");
    fs::create_dir_all(&dir).map_err(|e| format!("一時フォルダを作成できません: {}", e))?;
    let out = dir.join(slideshow_temp_name(
        &file_name,
        source_path.as_deref(),
        &markdown,
    ));
    write_file_utf8(&out, &html)?;
    open_with_default_app(&out)?;
    Ok(out.to_string_lossy().to_string())
}

/// 発表用の一時ファイル名。別フォルダの同名ファイルや無題のファイルで上書きし合わないように、
/// 元ファイルのパス（無題なら内容）から求めた値を付ける
fn slideshow_temp_name(file_name: &str, source_path: Option<&str>, markdown: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    source_path.unwrap_or(markdown).hash(&mut hasher);
    let stem = file_name.strip_suffix(".html").unwrap_or(file_name);
    format!("{}-{:016x}-slideshow.html", stem, hasher.finish())
}

/// `<html ...>` に開始スライド番号 `data-start-slide` を付ける
fn with_start_slide(html: &str, slide: u32) -> String {
    match html.find("<html") {
        Some(idx) => {
            let insert_at = idx + "<html".len();
            format!(
                "{} data-start-slide=\"{}\"{}",
                &html[..insert_at],
                slide,
                &html[insert_at..]
            )
        }
        None => html.to_string(),
    }
}

/// 配布資料 PDF 用の HTML：通常のスライド HTML（テーマ込み）に、用紙サイズとハンドアウト用 CSS を加える
fn build_handout_html(
    standalone_slide_html: &str,
    page_width_mm: f64,
    page_height_mm: f64,
) -> String {
    let style = format!(
        "<style>\n        @page {{ size: {:.1}mm {:.1}mm; margin: 0; }}\n{}</style>\n",
        page_width_mm,
        page_height_mm,
        include_str!("../assets/export/page-handout.css")
    );
    let html = match standalone_slide_html.find("</head>") {
        Some(idx) => format!(
            "{}{}{}",
            &standalone_slide_html[..idx],
            style,
            &standalone_slide_html[idx..]
        ),
        None => format!("{}{}", style, standalone_slide_html),
    };
    html.replacen("<body class=\"", "<body class=\"handout ", 1)
}

/// スライドを 1 ページに複数枚並べた配布資料 PDF を出力する。
/// `handout_body_html` はフロントエンドが組み立てたページ群（描画済みスライドを含む）
#[tauri::command]
#[allow(clippy::too_many_arguments)] // Tauri コマンドの引数はフロントエンドから個別に渡される
async fn export_lecture_handout_pdf(
    source_path: Option<String>,
    workspace_path: String,
    markdown: String,
    handout_body_html: String,
    theme_id: Option<String>,
    custom_css: Option<String>,
    page_width_mm: f64,
    page_height_mm: f64,
    page_count: u32,
    target: Option<ExportTarget>,
) -> Result<Option<ExportResult>, String> {
    let valid = |v: f64| v.is_finite() && (50.0..=600.0).contains(&v);
    if !valid(page_width_mm) || !valid(page_height_mm) {
        return Err("用紙サイズが正しくありません".to_string());
    }
    let Some((out_path, base_dir)) = pick_export_destination(
        source_path.as_deref(),
        &workspace_path,
        &target.unwrap_or_default(),
        "配布資料 PDF の保存先を選択",
        "PDF Document",
        &["pdf"],
        "pdf",
    )
    .await?
    else {
        return Ok(None);
    };

    let (resolved_id, resolved_css, compiled) = resolve_export_theme(
        &markdown,
        "slide",
        &workspace_path,
        theme_id.as_deref(),
        custom_css.as_deref(),
    );
    let slide_html = build_standalone_html_with_base_dir(
        &markdown,
        Some(&handout_body_html),
        "slide",
        Some(&resolved_id),
        Some(&resolved_css),
        Some(&base_dir),
    );
    let html = build_handout_html(&slide_html, page_width_mm, page_height_mm);
    let (html, remote_failed) = embed::embed_remote_resources_for_pdf(html).await;
    let out_for_task = out_path.clone();
    let bytes =
        tauri::async_runtime::spawn_blocking(move || render_html_to_pdf(&html, &out_for_task))
            .await
            .map_err(|e| format!("PDF 生成タスクが失敗しました: {}", e))??;

    Ok(Some(ExportResult {
        output_path: out_path.to_string_lossy().to_string(),
        bytes_written: bytes,
        message: format!(
            "配布資料 PDF を出力しました (スライド {} 枚 / {} ページ / Theme: {}, {:.1} KB)",
            compiled.slide_count,
            page_count,
            resolved_id,
            bytes as f64 / 1024.0
        ),
        remote_failed,
    }))
}

#[tauri::command]
#[allow(clippy::too_many_arguments)] // Tauri コマンドの引数はフロントエンドから個別に渡される
async fn export_lecture_pdf(
    source_path: Option<String>,
    workspace_path: String,
    markdown: String,
    rendered_body_html: Option<String>,
    mode: String,
    theme_id: Option<String>,
    custom_css: Option<String>,
    target: Option<ExportTarget>,
) -> Result<Option<ExportResult>, String> {
    let Some((out_path, base_dir)) = pick_export_destination(
        source_path.as_deref(),
        &workspace_path,
        &target.unwrap_or_default(),
        "PDFファイルの保存先を選択",
        "PDF Document",
        &["pdf"],
        "pdf",
    )
    .await?
    else {
        return Ok(None);
    };

    let (resolved_id, resolved_css, _) = resolve_export_theme(
        &markdown,
        &mode,
        &workspace_path,
        theme_id.as_deref(),
        custom_css.as_deref(),
    );
    let full_html = build_standalone_html_with_base_dir(
        &markdown,
        rendered_body_html.as_deref(),
        &mode,
        Some(&resolved_id),
        Some(&resolved_css),
        Some(&base_dir),
    );
    let (full_html, remote_failed) = embed::embed_remote_resources_for_pdf(full_html).await;
    let out_path_for_pdf = out_path.clone();
    let bytes = tauri::async_runtime::spawn_blocking(move || {
        render_html_to_pdf(&full_html, &out_path_for_pdf)
    })
    .await
    .map_err(|e| format!("PDF変換タスクの実行に失敗しました: {}", e))??;

    Ok(Some(ExportResult {
        output_path: out_path.to_string_lossy().to_string(),
        bytes_written: bytes,
        message: format!(
            "PDFファイルを出力しました ({} Mode / Theme: {}, {:.1} KB)",
            mode_label(&mode),
            resolved_id,
            bytes as f64 / 1024.0
        ),
        remote_failed,
    }))
}

fn format_recent_menu_label(dir_path: &str) -> String {
    let p = Path::new(dir_path);
    let name = p
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(dir_path);

    let short_path = if let Ok(home) = std::env::var("HOME") {
        if let Some(stripped) = dir_path.strip_prefix(&home) {
            format!("~{}", stripped)
        } else {
            dir_path.to_string()
        }
    } else {
        dir_path.to_string()
    };

    if name == short_path {
        name.to_string()
    } else {
        format!("{}  ({})", name, short_path)
    }
}

fn build_app_menu(app: &AppHandle, recent_paths: &[String]) -> tauri::Result<Menu<tauri::Wry>> {
    // 1. 最近開いたフォルダ サブメニュー
    let mut recent_sub = SubmenuBuilder::new(app, "最近開いたフォルダ");
    if recent_paths.is_empty() {
        let empty_item = MenuItemBuilder::with_id("recent:empty", "(履歴なし)")
            .enabled(false)
            .build(app)?;
        recent_sub = recent_sub.item(&empty_item);
    } else {
        for (idx, path) in recent_paths.iter().take(10).enumerate() {
            let label = format_recent_menu_label(path);
            let item = MenuItemBuilder::with_id(format!("recent:{}", idx), label).build(app)?;
            recent_sub = recent_sub.item(&item);
        }
    }
    let clear_recent = MenuItemBuilder::with_id("file:clear-recent", "履歴をクリア")
        .enabled(!recent_paths.is_empty())
        .build(app)?;
    let recent_submenu = recent_sub.separator().item(&clear_recent).build()?;

    // 2. ファイル メニュー
    let new_file = MenuItemBuilder::with_id("file:new", "新規作成...")
        .accelerator("CmdOrCtrl+N")
        .build(app)?;
    let edit_template =
        MenuItemBuilder::with_id("file:edit-template", "新規作成のひな形を編集...").build(app)?;
    let open_folder = MenuItemBuilder::with_id("file:open-folder", "フォルダを開く...")
        .accelerator("CmdOrCtrl+O")
        .build(app)?;
    let quick_open = MenuItemBuilder::with_id("file:quick-open", "ファイル名で開く...")
        .accelerator("CmdOrCtrl+Shift+P")
        .build(app)?;
    let reopen_tab = MenuItemBuilder::with_id("file:reopen-tab", "閉じたタブを開き直す")
        .accelerator("CmdOrCtrl+Alt+T")
        .build(app)?;
    let save_file = MenuItemBuilder::with_id("file:save", "保存")
        .accelerator("CmdOrCtrl+S")
        .build(app)?;
    let save_as = MenuItemBuilder::with_id("file:save-as", "別名で保存...")
        .accelerator("CmdOrCtrl+Shift+S")
        .build(app)?;
    let save_all = MenuItemBuilder::with_id("file:save-all", "すべて保存")
        .accelerator("CmdOrCtrl+Alt+S")
        .build(app)?;
    let reexport = MenuItemBuilder::with_id("file:reexport", "前回と同じ設定で再出力")
        .accelerator("CmdOrCtrl+E")
        .build(app)?;
    let export_html = MenuItemBuilder::with_id("file:export-html", "HTML として出力...")
        .accelerator("CmdOrCtrl+Shift+E")
        .build(app)?;
    let export_slideshow =
        MenuItemBuilder::with_id("file:export-slideshow", "スライドショー HTML として出力...")
            .accelerator("CmdOrCtrl+Alt+E")
            .build(app)?;
    let export_pdf = MenuItemBuilder::with_id("file:export-pdf", "PDF として出力...")
        .accelerator("CmdOrCtrl+P")
        .build(app)?;
    let export_handout =
        MenuItemBuilder::with_id("file:export-handout", "配布資料 PDF として出力...").build(app)?;
    let batch_export =
        MenuItemBuilder::with_id("file:batch-export", "フォルダを一括出力...").build(app)?;
    let reveal_explorer = MenuItemBuilder::with_id(
        "file:reveal-explorer",
        "Finder / エクスプローラーでディレクトリを開く",
    )
    .accelerator("CmdOrCtrl+Shift+R")
    .build(app)?;
    let open_terminal =
        MenuItemBuilder::with_id("file:open-terminal", "ターミナルでディレクトリを開く")
            .accelerator("CmdOrCtrl+Shift+T")
            .build(app)?;

    #[allow(unused_mut)]
    let mut file_sub = SubmenuBuilder::new(app, "ファイル")
        .item(&new_file)
        .item(&edit_template)
        .item(&open_folder)
        .item(&recent_submenu)
        .item(&quick_open)
        .item(&reopen_tab)
        .separator()
        .item(&save_file)
        .item(&save_as)
        .item(&save_all)
        .separator()
        .item(&export_html)
        .item(&export_pdf)
        .item(&export_slideshow)
        .item(&export_handout)
        .item(&reexport)
        .item(&batch_export)
        .separator()
        .item(&reveal_explorer)
        .item(&open_terminal);

    #[cfg(not(target_os = "macos"))]
    {
        file_sub = file_sub
            .separator()
            .item(&MenuItemBuilder::with_id("app:quit", "終了").build(app)?);
    }
    let file_submenu = file_sub.build()?;

    // 3. 編集 メニュー（OS標準の Undo/Redo/Cut/Copy/Paste/SelectAll + 検索置換・行操作・画像挿入）
    let find_item = MenuItemBuilder::with_id("edit:find", "検索...")
        .accelerator("CmdOrCtrl+F")
        .build(app)?;
    let find_in_folder = MenuItemBuilder::with_id("edit:find-in-folder", "フォルダ内を検索...")
        .accelerator("CmdOrCtrl+Shift+F")
        .build(app)?;
    let replace_item = MenuItemBuilder::with_id("edit:replace", "置換...")
        .accelerator("CmdOrCtrl+H")
        .build(app)?;
    let goto_line = MenuItemBuilder::with_id("edit:goto-line", "指定行へ移動...")
        .accelerator("CmdOrCtrl+G")
        .build(app)?;
    let open_outline = MenuItemBuilder::with_id("edit:open-outline", "見出しアウトラインへ移動...")
        .accelerator("CmdOrCtrl+Shift+O")
        .build(app)?;
    let dup_line = MenuItemBuilder::with_id("edit:duplicate-line", "行を複製")
        .accelerator("CmdOrCtrl+Shift+D")
        .build(app)?;
    let del_line = MenuItemBuilder::with_id("edit:delete-line", "行を削除")
        .accelerator("CmdOrCtrl+Shift+K")
        .build(app)?;
    // エディタの履歴はタブごとにフロントエンドが管理するため、OS 標準の項目は使わない
    let undo = MenuItemBuilder::with_id("edit:undo", "元に戻す")
        .accelerator("CmdOrCtrl+Z")
        .build(app)?;
    let redo = MenuItemBuilder::with_id("edit:redo", "やり直す")
        .accelerator("CmdOrCtrl+Shift+Z")
        .build(app)?;
    let edit_submenu = SubmenuBuilder::new(app, "編集")
        .item(&undo)
        .item(&redo)
        .separator()
        .cut()
        .copy()
        .paste()
        .select_all()
        .separator()
        .item(&find_item)
        .item(&replace_item)
        .item(&find_in_folder)
        .item(&goto_line)
        .item(&open_outline)
        .separator()
        .item(&dup_line)
        .item(&del_line)
        .build()?;

    // 3.5. 挿入 メニュー（クイック挿入バーから移動・アイコンなし）
    let insert =
        |id: &str, label: &str| MenuItemBuilder::with_id(format!("insert:{id}"), label).build(app);
    let insert_image = MenuItemBuilder::with_id("edit:insert-image", "画像を挿入...")
        .accelerator("CmdOrCtrl+Shift+I")
        .build(app)?;
    let insert_callout = SubmenuBuilder::new(app, "コールアウト")
        .item(&insert("callout-note", "補足 (NOTE)")?)
        .item(&insert("callout-tip", "ヒント (TIP)")?)
        .item(&insert("callout-important", "重要・演習 (IMPORTANT)")?)
        .item(&insert("callout-warning", "注意 (WARNING)")?)
        .item(&insert("callout-caution", "警告 (CAUTION)")?)
        .build()?;
    let insert_layout = SubmenuBuilder::new(app, "スライドのレイアウト")
        .item(&insert("layout-cover", "表紙・扉 (cover)")?)
        .item(&insert("layout-section", "章の区切り (section)")?)
        .item(&insert("layout-center", "中央に配置 (center)")?)
        .item(&insert("layout-quote", "引用 (quote)")?)
        .item(&insert("layout-fact", "数字・キーワード (fact)")?)
        .build()?;
    let insert_submenu = SubmenuBuilder::new(app, "挿入")
        .item(&insert("slide-break", "スライド区切り (---)")?)
        .item(&insert("speaker-note", "スピーカーノート")?)
        .item(&insert_layout)
        .item(&insert("column-break", "スライドの段組みの区切り")?)
        .separator()
        .item(&insert("math-block", "数式ブロック ($$ ... $$)")?)
        .item(&insert("math-inline", "インライン数式 ($ ... $)")?)
        .separator()
        .item(&insert("table", "表")?)
        .item(&insert("code-block", "コードブロック")?)
        .item(&insert("mermaid", "Mermaid図表")?)
        .item(&insert_image)
        .separator()
        .item(&insert_callout)
        .item(&insert("two-column", "2カラムレイアウト")?)
        .item(&insert("page-break", "改ページ（印刷・PDF）")?)
        .build()?;

    // 3.6. 書式 メニュー
    let format_item = |id: &str, label: &str, accelerator: Option<&str>| {
        let item = MenuItemBuilder::with_id(format!("format:{id}"), label);
        match accelerator {
            Some(keys) => item.accelerator(keys).build(app),
            None => item.build(app),
        }
    };
    let format_submenu = SubmenuBuilder::new(app, "書式")
        .item(&format_item("bold", "太字", Some("CmdOrCtrl+Shift+B"))?)
        .item(&format_item("italic", "斜体", Some("CmdOrCtrl+I"))?)
        .item(&format_item("strike", "取り消し線", None)?)
        .item(&format_item("code", "インラインコード", None)?)
        .separator()
        .item(&format_item("link", "リンク", Some("CmdOrCtrl+K"))?)
        .build()?;

    // 4. 表示 メニュー
    let mode_doc = MenuItemBuilder::with_id("view:mode-document", "ドキュメント形式 (A4縦)")
        .accelerator("CmdOrCtrl+1")
        .build(app)?;
    let start_show = MenuItemBuilder::with_id("view:start-slideshow", "スライドショーを開始")
        .accelerator("CmdOrCtrl+Shift+Enter")
        .build(app)?;
    let mode_slide = MenuItemBuilder::with_id("view:mode-slide", "スライド形式 (16:9)")
        .accelerator("CmdOrCtrl+2")
        .build(app)?;
    let toggle_sidebar =
        MenuItemBuilder::with_id("view:toggle-sidebar", "ファイル一覧の表示 / 非表示")
            .accelerator("CmdOrCtrl+B")
            .build(app)?;
    let toggle_preview =
        MenuItemBuilder::with_id("view:toggle-preview", "プレビューの表示 / 非表示")
            .accelerator("CmdOrCtrl+\\")
            .build(app)?;
    let edit_theme =
        MenuItemBuilder::with_id("view:edit-theme", "カスタム CSS テーマを編集...").build(app)?;
    let toggle_color_scheme =
        MenuItemBuilder::with_id("view:toggle-color-scheme", "ライト / ダークモード切替")
            .build(app)?;
    let open_logs = MenuItemBuilder::with_id("view:open-logs", "アクティビティログを表示...")
        .accelerator("CmdOrCtrl+Shift+L")
        .build(app)?;
    let open_settings_view = MenuItemBuilder::with_id("app:open-settings", "環境設定...")
        .accelerator("CmdOrCtrl+,")
        .build(app)?;

    let zoom_in = MenuItemBuilder::with_id("view:zoom-in", "エディタの文字を大きく")
        .accelerator("CmdOrCtrl+=")
        .build(app)?;
    let zoom_out = MenuItemBuilder::with_id("view:zoom-out", "エディタの文字を小さく")
        .accelerator("CmdOrCtrl+-")
        .build(app)?;
    let zoom_reset = MenuItemBuilder::with_id("view:zoom-reset", "エディタの文字を標準に戻す")
        .accelerator("CmdOrCtrl+0")
        .build(app)?;

    let view_submenu = SubmenuBuilder::new(app, "表示")
        .item(&mode_doc)
        .item(&mode_slide)
        .item(&start_show)
        .separator()
        .item(&toggle_sidebar)
        .item(&toggle_preview)
        .separator()
        .item(&zoom_in)
        .item(&zoom_out)
        .item(&zoom_reset)
        .separator()
        .item(&edit_theme)
        .item(&toggle_color_scheme)
        .separator()
        .item(&open_logs)
        .separator()
        .item(&open_settings_view)
        .build()?;

    // 5. ヘルプ メニュー
    let check_update_help =
        MenuItemBuilder::with_id("app:check-update", "アップデートを確認...").build(app)?;
    let open_manual =
        MenuItemBuilder::with_id("help:open-manual", "ユーザーマニュアル...").build(app)?;
    let open_help =
        MenuItemBuilder::with_id("help:open-guide", "Markdown 記法ガイド").build(app)?;
    let open_shortcuts =
        MenuItemBuilder::with_id("help:shortcuts", "キーボードショートカット一覧").build(app)?;
    let help_submenu = SubmenuBuilder::new(app, "ヘルプ")
        .item(&open_manual)
        .item(&open_shortcuts)
        .item(&open_help)
        .separator()
        .item(&check_update_help)
        .build()?;

    #[allow(unused_mut)]
    let mut root = MenuBuilder::new(app);

    #[cfg(target_os = "macos")]
    {
        let check_update_app =
            MenuItemBuilder::with_id("app:check-update", "アップデートを確認...").build(app)?;
        let open_settings_app = MenuItemBuilder::with_id("app:open-settings", "環境設定...")
            .accelerator("CmdOrCtrl+,")
            .build(app)?;
        // OS 標準の終了項目は、未保存の確認を通らずに終了する
        let quit_app = MenuItemBuilder::with_id("app:quit", "Lectern を終了")
            .accelerator("CmdOrCtrl+Q")
            .build(app)?;
        let app_submenu = SubmenuBuilder::new(app, "Lectern")
            .item(&PredefinedMenuItem::about(
                app,
                Some("Lectern について"),
                None,
            )?)
            .item(&check_update_app)
            .separator()
            .item(&open_settings_app)
            .separator()
            .item(&PredefinedMenuItem::hide(app, Some("Lectern を隠す"))?)
            .item(&PredefinedMenuItem::hide_others(app, Some("ほかを隠す"))?)
            .item(&PredefinedMenuItem::show_all(app, Some("すべてを表示"))?)
            .separator()
            .item(&quit_app)
            .build()?;
        root = root.item(&app_submenu);
    }

    root.item(&file_submenu)
        .item(&edit_submenu)
        .item(&insert_submenu)
        .item(&format_submenu)
        .item(&view_submenu)
        .item(&help_submenu)
        .build()
}

#[tauri::command]
fn update_recent_workspaces_menu(
    app: AppHandle,
    state: State<'_, RecentWorkspacesMenuState>,
    recent_paths: Vec<String>,
) -> Result<(), String> {
    let trimmed: Vec<String> = recent_paths
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .take(10)
        .collect();

    if let Ok(mut guard) = state.0.lock() {
        *guard = trimmed.clone();
    }

    let menu = build_app_menu(&app, &trimmed)
        .map_err(|e| format!("メニューの構築に失敗しました: {}", e))?;
    app.set_menu(menu)
        .map_err(|e| format!("メニューの更新に失敗しました: {}", e))?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let args: Vec<String> = std::env::args_os()
        .map(|arg| arg.to_string_lossy().to_string())
        .collect();
    let to_open = paths_from_args(&args, &std::env::current_dir().unwrap_or_default());
    #[allow(unused_mut)]
    let mut builder = tauri::Builder::default();
    // 2 つ目の起動では、開いているウィンドウを前面に出し、渡されたファイルをそこで開く（復旧用のバックアップを取り合わないように）
    #[cfg(any(windows, target_os = "linux"))]
    {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, args, cwd| {
            request_open(app, paths_from_args(&args, Path::new(&cwd)));
        }));
    }
    builder
        .plugin(navigation_guard())
        .plugin(tauri_plugin_process::init())
        .plugin(
            tauri_plugin_window_state::Builder::new()
                .with_state_flags(StateFlags::SIZE | StateFlags::POSITION | StateFlags::MAXIMIZED)
                .build(),
        )
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(RecentWorkspacesMenuState(Mutex::new(Vec::new())))
        .manage(AssetScopeState::default())
        .manage(PendingOpenState(Mutex::new(to_open)))
        .setup(|app| {
            let menu = build_app_menu(app.handle(), &[])?;
            app.set_menu(menu)?;
            #[cfg(target_os = "macos")]
            quit::install_terminate_guard(app.handle());
            Ok(())
        })
        .on_menu_event(|app, event| {
            let id = event.id().as_ref().to_string();
            if id == "app:quit" {
                quit::request_quit(app);
                return;
            }
            if let Some(idx_str) = id.strip_prefix("recent:") {
                if let Ok(idx) = idx_str.parse::<usize>() {
                    let target_path = app
                        .state::<RecentWorkspacesMenuState>()
                        .0
                        .lock()
                        .ok()
                        .and_then(|list| list.get(idx).cloned());
                    if let Some(path) = target_path {
                        let _ = app.emit(
                            "menu-action",
                            MenuActionPayload {
                                action: "file:open-recent".to_string(),
                                path: Some(path),
                            },
                        );
                    }
                }
                return;
            }

            let _ = app.emit(
                "menu-action",
                MenuActionPayload {
                    action: id,
                    path: None,
                },
            );
        })
        .invoke_handler(tauri::generate_handler![
            updates_supported,
            set_unsaved_state,
            get_default_workspace,
            get_parent_directory,
            inspect_dropped_path,
            reveal_in_file_explorer,
            open_exported_file,
            open_external_url,
            start_slideshow,
            search_workspace,
            list_markdown_files,
            pick_output_folder,
            prepare_batch_output,
            export_lecture_handout_pdf,
            pick_markdown_save_path,
            write_unsaved_backup,
            remove_unsaved_backup,
            list_unsaved_backups,
            open_in_terminal,
            pick_workspace_folder,
            pick_image_file,
            save_pasted_image,
            link_image,
            ensure_lecture_template,
            take_pending_open_paths,
            list_workspace_files,
            read_markdown_file,
            read_markdown_file_with_meta,
            get_file_mtime,
            save_markdown_file,
            create_markdown_file,
            create_folder,
            rename_workspace_entry,
            delete_workspace_entry,
            compile_markdown,
            list_themes,
            save_custom_theme,
            export_lecture_html,
            export_lecture_slideshow_html,
            export_lecture_pdf,
            update_recent_workspaces_menu,
        ])
        .build(tauri::generate_context!())
        .expect("error while running Lectern Tauri application")
        .run(|_app, _event| {
            // macOS では、Finder で開いたファイルは引数ではなくイベントで届く
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Opened { urls } = _event {
                let paths = urls
                    .iter()
                    .filter_map(|url| url.to_file_path().ok())
                    .map(|path| path.to_string_lossy().to_string())
                    .collect();
                request_open(_app, paths);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_to_open_are_taken_from_the_arguments() {
        let cwd = std::env::temp_dir();
        let absolute = cwd.join("b c.md").to_string_lossy().to_string();
        let args = ["lectern", "a.md", "--flag", "", &absolute].map(String::from);
        assert_eq!(
            paths_from_args(&args, &cwd),
            [cwd.join("a.md").to_string_lossy().to_string(), absolute]
        );
        assert!(paths_from_args(&args[..1], &cwd).is_empty());
    }

    #[test]
    fn external_links_are_limited_to_web_mail_and_phone() {
        for ok in [
            "https://example.com/a?b=1&c=2",
            "http://example.com",
            "mailto:teacher@example.com",
            "tel:0312345678",
        ] {
            assert!(parse_external_url(ok).is_ok(), "{ok}");
        }
        for ng in [
            "file:///etc/hosts",
            "javascript:alert(1)",
            "other.md",
            "-a Terminal",
            "",
        ] {
            assert!(parse_external_url(ng).is_err(), "{ng}");
        }
    }

    #[test]
    fn navigation_is_limited_to_the_app_page() {
        let url = |s: &str| tauri::Url::parse(s).unwrap();
        for ok in [
            "tauri://localhost",
            "tauri://localhost/",
            "http://tauri.localhost/",
            "https://tauri.localhost/index.html",
        ] {
            assert!(is_app_page_url(&url(ok), None), "{ok}");
        }
        for ng in [
            "https://example.com/",
            "tauri://localhost/other.md",
            "http://localhost:1420/",
            "file:///",
        ] {
            assert!(!is_app_page_url(&url(ng), None), "{ng}");
        }
        let dev = url("http://localhost:1420");
        assert!(is_app_page_url(&url("http://localhost:1420/"), Some(&dev)));
        assert!(!is_app_page_url(&url("https://example.com/"), Some(&dev)));
    }

    #[test]
    fn handout_html_sets_page_size_and_body_class() {
        let html = build_handout_html(
            "<html><head><style>x</style></head><body class=\"mode-slide theme-a\"></body></html>",
            210.0,
            297.0,
        );
        assert!(html.contains("@page { size: 210.0mm 297.0mm; margin: 0; }"));
        assert!(html.contains("<body class=\"handout mode-slide theme-a\">"));
        assert!(html.find("@page").unwrap() < html.find("</head>").unwrap());
    }

    #[test]
    fn batch_output_paths_mirror_subfolders() {
        let src_root = Path::new("/w/lectures");
        let src = Path::new("/w/lectures/week1/intro.md");
        assert_eq!(
            batch_output_path(src, src_root, None, "html", false),
            PathBuf::from("/w/lectures/week1/intro.html")
        );
        assert_eq!(
            batch_output_path(src, src_root, Some(Path::new("/out")), "pdf", false),
            PathBuf::from("/out/week1/intro.pdf")
        );
        assert_eq!(
            batch_output_path(src, src_root, None, "html", true),
            PathBuf::from("/w/lectures/week1/intro.md.html")
        );
        assert_eq!(
            batch_output_path(
                Path::new("/w/lectures/a.md"),
                src_root,
                Some(Path::new("/out")),
                "slideshow",
                false
            ),
            PathBuf::from("/out/a-slideshow.html")
        );
    }

    #[test]
    fn start_slide_is_passed_on_the_html_element() {
        assert_eq!(
            with_start_slide("<!DOCTYPE html>\n<html lang=\"ja\"><body></body></html>", 3),
            "<!DOCTYPE html>\n<html data-start-slide=\"3\" lang=\"ja\"><body></body></html>"
        );
        assert_eq!(with_start_slide("<p>no root</p>", 2), "<p>no root</p>");
    }

    #[test]
    fn slideshow_temp_files_are_kept_apart_per_source() {
        let name = |source: Option<&str>, md: &str| slideshow_temp_name("slides.html", source, md);
        assert_eq!(
            name(Some("/a/slides.md"), "x"),
            name(Some("/a/slides.md"), "y")
        );
        assert_ne!(
            name(Some("/a/slides.md"), "x"),
            name(Some("/b/slides.md"), "x")
        );
        assert_ne!(name(None, "x"), name(None, "y"));
        assert!(name(None, "x").ends_with("-slideshow.html"));
    }

    #[test]
    fn reexport_paths_must_match_format_and_existing_folder() {
        let dir = std::env::temp_dir();
        let pdf = dir.join("lectern_reexport.pdf");
        let pdf = pdf.to_string_lossy();
        assert!(usable_export_path(&pdf, &["pdf"]).is_some());
        assert!(
            usable_export_path(&pdf, &["html", "htm"]).is_none(),
            "wrong format"
        );
        assert!(
            usable_export_path("relative.pdf", &["pdf"]).is_none(),
            "relative"
        );
        let missing = dir.join("lectern_no_such_dir_xyz").join("a.pdf");
        assert!(usable_export_path(&missing.to_string_lossy(), &["pdf"]).is_none());
        let exe = dir.join("evil.sh");
        assert!(usable_export_path(&exe.to_string_lossy(), &["pdf"]).is_none());
    }

    #[test]
    fn test_compile_markdown_document_and_slide_modes_and_themes() {
        let md = r#"---
course: 情報工学特論
title: テスト講義
description: 本資料ではアルゴリズムの基礎を解説します。
author: 担当教員
date: 2026-11-17
theme: academic
---

# スライド1

インライン数式 $E = mc^2$ とディスプレイ数式:

$$
\int_0^\infty e^{-x^2} dx = \frac{\sqrt{\pi}}{2}
$$

> [!IMPORTANT]
> 重要な定理の補足です。

---

# スライド2

```rust
fn add(a: i32, b: i32) -> i32 {
    a + b
}
```

```mermaid
flowchart LR
    A --> B
```
"#;

        let doc_res = compile_lecture_markdown(md, "document");
        assert_eq!(doc_res.course, "情報工学特論");
        assert_eq!(doc_res.title, "テスト講義");
        assert_eq!(
            doc_res.description,
            "本資料ではアルゴリズムの基礎を解説します。"
        );
        assert!(doc_res.html.contains("course-badge"));
        assert!(doc_res.html.contains("lecture-doc-description"));
        assert_eq!(doc_res.theme.as_deref(), Some("academic"));
        assert_eq!(doc_res.slide_count, 2);
        assert!(doc_res.html.contains("math-inline"));
        assert!(doc_res.html.contains("math-display"));
        assert!(doc_res.html.contains("callout-important"));
        assert!(doc_res.html.contains("code-block-wrapper"));
        assert!(doc_res.html.contains("mermaid-container"));

        let (resolved_id, resolved_css) = resolve_theme_css(
            None,
            doc_res.theme.as_deref(),
            Some(".custom-rule { color: red; }"),
        );
        assert_eq!(resolved_id, "academic");
        assert!(resolved_css.contains("Hiragino Mincho ProN"));
        assert!(resolved_css.contains(".custom-rule"));

        let sample_dir = resolve_default_workspace();
        let md_with_img = format!(
            "{}\n\n![分割統治法](images/divide_and_conquer.png)\n\n<img src=\"images/divide_and_conquer.png\" width=\"300\" />",
            md
        );
        let standalone = build_standalone_html_with_base_dir(
            &md_with_img,
            None,
            "slide",
            Some(&resolved_id),
            Some(&resolved_css),
            Some(&sample_dir),
        );
        assert!(standalone.contains("data-lecture-theme=\"academic\""));
        assert!(standalone.contains(".custom-rule"));
        // 画像が Base64 Data URI として埋め込まれていること
        assert!(standalone.contains("data:image/png;base64,"));
        // KaTeX フォントも Base64 Data URI としてインライン埋め込みされ、外部 CDN スクリプト・CSS が一切ないこと
        assert!(standalone.contains("data:font/woff2;base64,"));
        assert!(!standalone.contains("https://cdn.jsdelivr.net"));
    }

    #[test]
    fn test_cjk_emphasis_and_inline_code_without_spaces() {
        let md = r#"これは**「重要」**なポイントです。

配列の**サイズ(N)**を計算します。

**C++**や**Rust**を学びます。

これは**「`code`」**です。

これは~~「取り消し」~~です。

これは`println!`です。関数`foo()`と`「バー」`を呼ぶ。

インラインコード内の`**not bold**`は変換しない。

```rust
let ptr = **x;
```
"#;

        let res = compile_lecture_markdown(md, "document");
        assert!(
            res.html
                .contains("これは<strong>「重要」</strong>なポイントです。"),
            "html={}",
            res.html
        );
        assert!(
            res.html
                .contains("配列の<strong>サイズ(N)</strong>を計算します。"),
            "html={}",
            res.html
        );
        assert!(
            res.html
                .contains("<strong>C++</strong>や<strong>Rust</strong>を学びます。"),
            "html={}",
            res.html
        );
        assert!(
            res.html
                .contains("これは<strong>「<code>code</code>」</strong>です。"),
            "html={}",
            res.html
        );
        assert!(
            res.html.contains("これは<del>「取り消し」</del>です。"),
            "html={}",
            res.html
        );
        assert!(
            res.html.contains("これは<code>println!</code>です。"),
            "html={}",
            res.html
        );
        assert!(
            res.html
                .contains("関数<code>foo()</code>と<code>「バー」</code>を呼ぶ。"),
            "html={}",
            res.html
        );
        assert!(
            res.html.contains("<code>**not bold**</code>"),
            "html={}",
            res.html
        );
        assert!(
            !res.html.contains("<strong>not bold</strong>"),
            "html={}",
            res.html
        );

        // チェックボックス（タスクリスト）が disabled なしでインタラクティブに出力されること
        let task_md = "- [ ] 未確認項目\n- [x] 確認済み項目\n";
        let task_res = compile_lecture_markdown(task_md, "document");
        assert!(task_res.html.contains(
            r#"<input type="checkbox" class="task-list-checkbox" aria-label="タスクの完了状態" />"#
        ));
        assert!(task_res
            .html
            .contains(r#"<input type="checkbox" class="task-list-checkbox" aria-label="タスクの完了状態" checked />"#));
        assert!(!task_res.html.contains("disabled"));
    }

    #[test]
    fn test_nested_markdown_code_blocks_and_escaped_fences() {
        // 1. 4連バッククォートでネストされた Markdown コードブロック（内部に ``` / > [!NOTE] / --- を含む）
        let nested_4 = "````markdown\n# 例\n\n> [!NOTE]\n> サンプル\n\n---\n\n```rust\nfn main() {}\n```\n````\n";
        let res_slide = compile_lecture_markdown(nested_4, "slide");
        assert_eq!(
            res_slide.slide_count, 1,
            "コードブロック内の --- でスライド分割されてはならない"
        );
        assert!(
            !res_slide.html.contains(r#"class="callout callout-note""#),
            "コードブロック内の > [!NOTE] がコールアウトHTMLに変換されてはならない: {}",
            res_slide.html
        );
        assert!(
            res_slide.html.contains("```</span>") && res_slide.html.contains("rust"),
            "ネストされた ```rust がそのまま出力されること: {}",
            res_slide.html
        );

        // 2. ```markdown 内でバックスラッシュエスケープされた \`\`\` / \``` が復元されて出力されること
        let escaped_md = "```markdown\n\\`\\`\\`rust\nfn hi() {}\n\\`\\`\\`\n\\```python\nprint(1)\n\\```\n```\n";
        let res_esc = compile_lecture_markdown(escaped_md, "document");
        assert!(
            res_esc.html.contains("```</span>") && res_esc.html.contains("rust"),
            "html={}",
            res_esc.html
        );
        assert!(res_esc.html.contains("python"), "html={}", res_esc.html);
        assert!(
            !res_esc.html.contains(r"\`\`\`"),
            "エスケープ記号が残ってはならない: {}",
            res_esc.html
        );
        assert!(
            !res_esc.html.contains(r"\```"),
            "エスケープ記号が残ってはならない: {}",
            res_esc.html
        );
    }

    #[test]
    fn test_slideshow_standalone_html_generation() {
        let md = "# スライド1\n\n内容A\n\n---\n\n# スライド2\n\n数式 $E=mc^2$\n";
        let (id, css) = resolve_theme_css(None, Some("midnight"), None);
        let html = build_slideshow_html_with_base_dir(md, None, Some(&id), Some(&css), None);
        assert!(html.contains("mode-slideshow"));
        assert!(html.contains("lectern-slideshow-css"));
        assert!(html.contains("slideshow-hud"));
        assert!(html.contains("ss-overview"));
        assert!(html.contains("ss-fullscreen"));
        assert!(html.contains("data:font/woff2;base64,"));
        assert!(!html.contains("https://cdn.jsdelivr.net"));
    }
}
