use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{self, AtomicU64};
use std::time::{SystemTime, UNIX_EPOCH};

static PASTE_IMAGE_COUNTER: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileEntry {
    pub name: String,
    pub path: String,
    pub rel_path: String,
    pub is_dir: bool,
    pub can_open: bool,
    pub extension: Option<String>,
    /// 自分を含むフォルダへ戻るリンク（中を順に調べると終わらない）
    pub loops_back: bool,
}

/// 名前の並び順。大文字・小文字を区別せず、数字の部分は数の大きさで比べる（第2回 → 第10回）
pub fn natural_name_cmp(a: &str, b: &str) -> Ordering {
    let (lower_a, lower_b) = (a.to_lowercase(), b.to_lowercase());
    let (mut rest_a, mut rest_b) = (lower_a.as_str(), lower_b.as_str());
    while let (Some(ca), Some(cb)) = (rest_a.chars().next(), rest_b.chars().next()) {
        let order = if digit_value(ca).is_some() && digit_value(cb).is_some() {
            let (na, nb) = (take_digits(&mut rest_a), take_digits(&mut rest_b));
            na.len().cmp(&nb.len()).then(na.cmp(&nb))
        } else {
            rest_a = &rest_a[ca.len_utf8()..];
            rest_b = &rest_b[cb.len_utf8()..];
            ca.cmp(&cb)
        };
        if order != Ordering::Equal {
            return order;
        }
    }
    rest_a.len().cmp(&rest_b.len()).then_with(|| a.cmp(b))
}

/// 半角・全角の数字の値
fn digit_value(c: char) -> Option<u8> {
    match c {
        '0'..='9' => Some(c as u8 - b'0'),
        '０'..='９' => Some((c as u32 - '０' as u32) as u8),
        _ => None,
    }
}

/// 先頭の数字の並びを取り出す（前の 0 は除く）
fn take_digits(rest: &mut &str) -> Vec<u8> {
    let end = rest
        .find(|c| digit_value(c).is_none())
        .unwrap_or(rest.len());
    let digits = rest[..end]
        .chars()
        .filter_map(digit_value)
        .skip_while(|d| *d == 0)
        .collect();
    *rest = &rest[end..];
    digits
}

/// デフォルトのワークスペースを返す。
/// - 開発ビルド (`cargo run` / `tauri dev`): リポジトリ同梱の `sample-lectures`
/// - リリースビルド: `~/Documents/Lectern`（無ければ作成してサンプルを 1 つ置く）
///
/// `CARGO_MANIFEST_DIR` はビルドしたマシンのソースパスなので、リリースバイナリには埋め込まない
/// （開発機でビルドした配布物が手元のリポジトリを開いてしまうのを防ぐ）
pub fn resolve_default_workspace() -> PathBuf {
    #[cfg(debug_assertions)]
    {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        if let Some(parent) = manifest_dir.parent() {
            let sample_dir = parent.join("sample-lectures");
            if sample_dir.exists() {
                return sample_dir;
            }
        }
    }

    // パッケージ化された .app / .exe 単体起動時のフォールバック: ~/Documents/Lectern
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));

    let user_ws = home.join("Documents").join("Lectern");
    if !user_ws.exists() {
        let _ = fs::create_dir_all(&user_ws);
        let _ = create_new_markdown(&user_ws, "01_welcome_lecture.md", None);
    }
    user_ws
}

/// 指定ディレクトリ直下のサブフォルダおよびすべての通常ファイルを走査して返す
/// Markdown (`.md` / `.markdown`) のみ `can_open = true` とする
pub fn list_markdown_workspace(workspace_path: &Path) -> Result<Vec<FileEntry>, String> {
    if !workspace_path.exists() {
        return Err(format!(
            "指定されたフォルダが存在しません: {}",
            workspace_path.display()
        ));
    }

    let mut entries = Vec::new();
    collect_entries(workspace_path, &mut entries)?;
    Ok(entries)
}

fn is_openable_markdown(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown"))
        .unwrap_or(false)
}

fn collect_entries(current: &Path, out: &mut Vec<FileEntry>) -> Result<(), String> {
    let read_dir = fs::read_dir(current).map_err(|e| {
        format!(
            "ディレクトリの読み込みに失敗しました ({}): {}",
            current.display(),
            e
        )
    })?;

    let mut dirs = Vec::new();
    let mut files = Vec::new();

    for item in read_dir.flatten() {
        let path = item.path();
        let file_name = item.file_name().to_string_lossy().to_string();

        // 隠しファイルや node_modules / target / dist は除外
        if file_name.starts_with('.')
            || file_name == "node_modules"
            || file_name == "target"
            || file_name == "dist"
        {
            continue;
        }

        if path.is_dir() {
            dirs.push((file_name, path));
        } else if path.is_file() {
            let can_open = is_openable_markdown(&path);
            let extension = path
                .extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| ext.to_lowercase());
            files.push((file_name, path, can_open, extension));
        }
    }

    dirs.sort_by(|a, b| natural_name_cmp(&a.0, &b.0));
    files.sort_by(|a, b| natural_name_cmp(&a.0, &b.0));

    let current_real = fs::canonicalize(current).ok();
    let loops_back = |path: &Path| {
        path.is_symlink()
            && fs::canonicalize(path)
                .ok()
                .zip(current_real.as_ref())
                .is_some_and(|(target, current)| current.starts_with(target))
    };

    // ディレクトリを先頭に配置
    for (name, path) in dirs {
        out.push(FileEntry {
            name: name.clone(),
            path: path.to_string_lossy().to_string(),
            rel_path: name,
            is_dir: true,
            can_open: false,
            extension: None,
            loops_back: loops_back(&path),
        });
    }

    // すべてのファイル（開ける Markdown と開けないファイルの両方）を続けて配置
    for (name, path, can_open, extension) in files {
        out.push(FileEntry {
            name: name.clone(),
            path: path.to_string_lossy().to_string(),
            rel_path: name,
            is_dir: false,
            can_open,
            extension,
            loops_back: false,
        });
    }

    Ok(())
}

/// ファイルの先頭に BOM（U+FEFF）が付いているか
pub fn has_utf8_bom(file_path: &Path) -> bool {
    use std::io::Read;
    let mut head = [0_u8; 3];
    fs::File::open(file_path).is_ok_and(|mut f| f.read_exact(&mut head).is_ok())
        && head == [0xEF, 0xBB, 0xBF]
}

/// UTF-8 のテキストを読む。先頭の BOM は本文に含めない
pub fn read_file_utf8(file_path: &Path) -> Result<String, String> {
    let text = read_file_utf8_raw(file_path)?;
    Ok(match text.strip_prefix('\u{FEFF}') {
        Some(rest) => rest.to_string(),
        None => text,
    })
}

fn read_file_utf8_raw(file_path: &Path) -> Result<String, String> {
    fs::read_to_string(file_path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::InvalidData {
            return "文字コードが UTF-8 ではないため開けません（Shift_JIS などの可能性があります）。ほかのエディタで UTF-8 に変換して保存し直してください".to_string();
        }
        format!(
            "ファイルの読み込みに失敗しました ({}): {}",
            file_path.display(),
            e
        )
    })
}

static ATOMIC_WRITE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// 保存時の競合（外部での変更）を示すエラーメッセージの接頭辞。フロントエンドはこれで判定する
pub const SAVE_CONFLICT_PREFIX: &str = "LECTERN_SAVE_CONFLICT:";
/// 開いていたファイルが削除・移動されていることを示すエラーメッセージの接頭辞
pub const SAVE_MISSING_PREFIX: &str = "LECTERN_SAVE_MISSING:";
/// 読み取り専用のファイルであることを示すエラーメッセージの接頭辞
pub const SAVE_READONLY_PREFIX: &str = "LECTERN_SAVE_READONLY:";

/// ファイルの最終更新時刻（UNIX エポックからのミリ秒）。取得できなければ `None`
pub fn file_mtime_ms(file_path: &Path) -> Option<u64> {
    let modified = fs::metadata(file_path).ok()?.modified().ok()?;
    let ms = modified.duration_since(UNIX_EPOCH).ok()?.as_millis();
    u64::try_from(ms).ok()
}

/// UTF-8 テキストを原子的に書き込む。
/// 同じディレクトリの一時ファイルに書き出してから `rename` で置き換えるため、
/// 書き込み途中でクラッシュ・電源断が起きても元のファイルが中途半端な内容で壊れない。
/// 既存ファイルのパーミッションと拡張属性（macOS の Finder タグなど）を引き継ぎ、
/// シンボリックリンクはリンク先を更新する。ハードリンクされたファイルは、リンクが切れないよう直接書き込む。
pub fn write_file_utf8(file_path: &Path, content: &str) -> Result<(), String> {
    write_file(file_path, content.as_bytes())
}

/// 出力ファイル（HTML / PDF）を書き込む。読み取り専用のファイルやフォルダは置き換えない
pub fn write_output_file(file_path: &Path, content: &[u8]) -> Result<(), String> {
    if let Ok(meta) = fs::metadata(file_path) {
        let problem = if meta.is_dir() {
            Some("同じ名前のフォルダがあります")
        } else if meta.permissions().readonly() {
            Some("読み取り専用のファイルです")
        } else {
            None
        };
        if let Some(problem) = problem {
            return Err(format!(
                "出力先に書き込めません ({}): {}",
                file_path.display(),
                problem
            ));
        }
    }
    write_file(file_path, content).map_err(|e| {
        if cfg!(windows) && file_path.exists() {
            format!("{e}（ほかのアプリで開いている場合は、閉じてからやり直してください）")
        } else {
            e
        }
    })
}

fn write_file(file_path: &Path, content: &[u8]) -> Result<(), String> {
    let target = match fs::symlink_metadata(file_path) {
        Ok(meta) if meta.file_type().is_symlink() => fs::canonicalize(file_path).map_err(|e| {
            format!(
                "シンボリックリンクの解決に失敗しました ({}): {}",
                file_path.display(),
                e
            )
        })?,
        _ => file_path.to_path_buf(),
    };

    let save_error = |e: std::io::Error| {
        format!(
            "ファイルの保存に失敗しました ({}): {}",
            file_path.display(),
            e
        )
    };
    if is_hard_linked(&target) {
        return fs::write(&target, content).map_err(save_error);
    }

    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    fs::create_dir_all(&parent)
        .map_err(|e| format!("親ディレクトリの作成に失敗しました: {}", e))?;

    let file_name = target
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "untitled".to_string());
    let seq = ATOMIC_WRITE_COUNTER.fetch_add(1, atomic::Ordering::Relaxed);
    let temp_path = parent.join(format!(
        ".{}.lectern-tmp-{}-{}",
        file_name,
        std::process::id(),
        seq
    ));

    let write_result = (|| -> std::io::Result<()> {
        use std::io::Write;
        let mut file = fs::File::create(&temp_path)?;
        file.write_all(content)?;
        file.sync_all()?;
        if let Ok(existing) = fs::metadata(&target) {
            copy_extended_attributes(&target, &temp_path);
            fs::set_permissions(&temp_path, existing.permissions())?;
        }
        fs::rename(&temp_path, &target)
    })();

    write_result.map_err(|e| {
        let _ = fs::remove_file(&temp_path);
        save_error(e)
    })
}

#[cfg(unix)]
fn is_hard_linked(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(path).is_ok_and(|m| m.is_file() && m.nlink() > 1)
}

#[cfg(not(unix))]
fn is_hard_linked(_path: &Path) -> bool {
    false
}

/// Finder のタグなどの拡張属性と ACL を引き継ぐ。失敗しても保存は続ける
#[cfg(target_os = "macos")]
fn copy_extended_attributes(from: &Path, to: &Path) {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let (Ok(from), Ok(to)) = (
        CString::new(from.as_os_str().as_bytes()),
        CString::new(to.as_os_str().as_bytes()),
    ) else {
        return;
    };
    // SAFETY: どちらも NUL 終端の有効なパスで、呼び出しの間は生存している。state は省略可能（NULL）
    unsafe {
        libc::copyfile(
            from.as_ptr(),
            to.as_ptr(),
            std::ptr::null_mut(),
            libc::COPYFILE_XATTR | libc::COPYFILE_ACL,
        );
    }
}

#[cfg(not(target_os = "macos"))]
fn copy_extended_attributes(_from: &Path, _to: &Path) {}

/// Markdown を保存する。`expected_mtime_ms` が指定され、ディスク上の更新時刻がそれと異なる場合は
/// 他のアプリで変更されたとみなし、上書きせずに `SAVE_CONFLICT_PREFIX` 付きのエラーを返す。
/// ファイルがなくなっている場合・読み取り専用の場合も、同様に専用のエラーを返す。
/// `accepted` に含まれる接頭辞の確認は済んでいるものとして書き込む。成功時は保存後の更新時刻を返す。
pub fn save_markdown_checked(
    file_path: &Path,
    content: &str,
    expected_mtime_ms: Option<u64>,
    accepted: &[&str],
) -> Result<Option<u64>, String> {
    let asks = |prefix: &str| !accepted.contains(&prefix);
    if expected_mtime_ms.is_some() && asks(SAVE_MISSING_PREFIX) && !file_path.exists() {
        return Err(format!(
            "{} {} が見つかりません",
            SAVE_MISSING_PREFIX,
            file_path.display()
        ));
    }
    if asks(SAVE_READONLY_PREFIX)
        && fs::metadata(file_path).is_ok_and(|m| m.permissions().readonly())
    {
        return Err(format!(
            "{} {} は読み取り専用です",
            SAVE_READONLY_PREFIX,
            file_path.display()
        ));
    }
    if let (Some(expected), Some(actual)) = (expected_mtime_ms, file_mtime_ms(file_path)) {
        if expected != actual && asks(SAVE_CONFLICT_PREFIX) {
            return Err(format!(
                "{} {} は開いた後に他のアプリで変更されています",
                SAVE_CONFLICT_PREFIX,
                file_path.display()
            ));
        }
    }
    write_file_utf8(file_path, content)?;
    Ok(file_mtime_ms(file_path))
}

/// 今日の日付（ローカルタイムゾーン）を `YYYY-MM-DD` で返す
pub fn today_local_ymd() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// 新規講義資料の初期テンプレート（フロントマター＋サンプル本文）
pub fn new_lecture_template(title: &str, date: &str) -> String {
    let title_value = frontmatter_value(title);
    format!(
        "---\ncourse: 講義科目名\ntitle: {title_value}\ndescription: この講義資料の概要や学習目標を簡潔に記述します。\nauthor: 担当教員\ndate: {date}\ntheme: handout\n---\n\n# {title}\n\nここに講義の導入や到達目標を記述します。\n\n> [!NOTE]\n> **ポイント**: 数式 $E = mc^2$ やコードブロック、Mermaid図表を記述できます。\n\n---\n\n# 2. 数式とアルゴリズムの例\n\n$$\n\\sum_{{i=1}}^{{n}} i = \\frac{{n(n+1)}}{{2}}\n$$\n\n```rust\nfn main() {{\n    println!(\"Hello, Lectern!\");\n}}\n```\n"
    )
}

/// フロントマターの値として書く。コメントや引用符と読まれる文字を含むときは、引用符で囲む
fn frontmatter_value(value: &str) -> String {
    let is_plain = !value.contains(['#', '"', '\'', '\\', ':'])
        && !value.starts_with([
            '&', '*', '!', '|', '>', '%', '@', '`', '[', '{', '-', '?', ',',
        ]);
    if is_plain {
        return value.to_string();
    }
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

/// 新規作成のひな形の置き場所（作業フォルダからの相対パス）
pub const LECTURE_TEMPLATE_PATH: [&str; 2] = ["templates", "new_lecture.md"];

fn lecture_template_path(workspace: &Path) -> PathBuf {
    workspace.join(LECTURE_TEMPLATE_PATH.iter().collect::<PathBuf>())
}

/// 新規ファイルの内容。作業フォルダにひな形があればそれを、なければ内蔵のものを使う
pub fn new_lecture_content(workspace: Option<&Path>, title: &str) -> Result<String, String> {
    let date = today_local_ymd();
    match workspace.map(lecture_template_path).filter(|p| p.is_file()) {
        Some(path) => {
            let template = read_file_utf8(&path)
                .map_err(|e| format!("ひな形 ({}) を使えません: {}", path.display(), e))?;
            Ok(fill_lecture_template(&template, title, &date))
        }
        None => Ok(new_lecture_template(title, &date)),
    }
}

/// ひな形の `{{title}}` と `{{date}}` を置き換える。
/// フロントマターの中の題名は、記号を含んでいても正しく読まれるように書く
fn fill_lecture_template(template: &str, title: &str, date: &str) -> String {
    const TITLE: &str = "{{title}}";
    let mut out = String::with_capacity(template.len() + title.len());
    let mut in_frontmatter = false;
    for (i, line) in template.split_inclusive('\n').enumerate() {
        if line.trim_end() == "---" {
            in_frontmatter = i == 0;
        }
        let line = line.replace("{{date}}", date);
        let field = line
            .split_once(':')
            .filter(|(_, value)| in_frontmatter && value.contains(TITLE));
        let Some((key, rest)) = field else {
            out.push_str(&line.replace(TITLE, title));
            continue;
        };
        let value = rest.trim();
        let filled = if value.starts_with('"') {
            value.replace(TITLE, &title.replace('\\', "\\\\").replace('"', "\\\""))
        } else if value.starts_with('\'') {
            value.replace(TITLE, &title.replace('\'', "''"))
        } else if value.contains(" #") {
            value.replace(TITLE, title)
        } else {
            frontmatter_value(&value.replace(TITLE, title))
        };
        out.push_str(&format!(
            "{key}: {filled}{}",
            &rest[rest.trim_end().len()..]
        ));
    }
    out
}

/// 新規作成のひな形のパスを返す。まだなければ、内蔵のひな形をもとに作る
pub fn ensure_lecture_template(workspace: &Path) -> Result<PathBuf, String> {
    let path = lecture_template_path(workspace);
    if !path.exists() {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)
                .map_err(|e| format!("フォルダを作成できません ({}): {}", dir.display(), e))?;
        }
        write_file_utf8(&path, &new_lecture_template("{{title}}", "{{date}}"))?;
    }
    Ok(path)
}

/// 新しい Markdown ファイルを作る。`template_root` は、ひな形を探す作業フォルダ
pub fn create_new_markdown(
    workspace_path: &Path,
    file_name: &str,
    template_root: Option<&Path>,
) -> Result<PathBuf, String> {
    let clean_name = file_name.trim().trim_start_matches(['/', '\\']);
    if clean_name.is_empty() {
        return Err("ファイル名が空です".to_string());
    }

    let final_name = if is_openable_markdown(Path::new(clean_name)) {
        clean_name.to_string()
    } else {
        format!("{}.md", clean_name)
    };

    let target_path = workspace_path.join(&final_name);
    if target_path.exists() {
        return Err(format!("既に同名のファイルが存在します: {}", final_name));
    }

    let stem = target_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("新規講義資料");

    write_file_utf8(&target_path, &new_lecture_content(template_root, stem)?)?;
    Ok(target_path)
}

fn validate_entry_name(raw_name: &str) -> Result<String, String> {
    let clean = raw_name.trim();
    if clean.is_empty() {
        return Err("名前が空です".to_string());
    }
    if clean == "." || clean == ".." {
        return Err("「.」や「..」は名前として使用できません".to_string());
    }
    if clean.contains('/') || clean.contains('\\') || clean.contains('\0') {
        return Err("名前にパス区切り文字 (/ や \\) は使用できません".to_string());
    }
    Ok(clean.to_string())
}

/// 指定された親ディレクトリ直下に新しいサブフォルダを安全に作成する
pub fn create_directory(parent_dir: &Path, name: &str) -> Result<PathBuf, String> {
    if !parent_dir.exists() {
        return Err(format!(
            "親ディレクトリが存在しません: {}",
            parent_dir.display()
        ));
    }
    if !parent_dir.is_dir() {
        return Err(format!(
            "親パスはディレクトリではありません: {}",
            parent_dir.display()
        ));
    }

    let clean_name = validate_entry_name(name)?;
    let target_path = parent_dir.join(&clean_name);
    if target_path.exists() {
        return Err(format!(
            "既に同名のファイルまたはフォルダが存在します: {}",
            clean_name
        ));
    }

    fs::create_dir(&target_path).map_err(|e| {
        format!(
            "フォルダの作成に失敗しました ({}): {}",
            target_path.display(),
            e
        )
    })?;
    Ok(target_path)
}

/// ファイルまたはフォルダを同一親ディレクトリ内で安全にリネームする
pub fn rename_entry(old_path: &Path, new_name: &str) -> Result<PathBuf, String> {
    if !old_path.exists() {
        return Err(format!(
            "リネーム対象が見つかりません: {}",
            old_path.display()
        ));
    }

    let clean_name = validate_entry_name(new_name)?;
    let parent = old_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| "親ディレクトリを特定できません".to_string())?;

    let new_path = parent.join(&clean_name);
    if old_path == new_path {
        return Ok(new_path);
    }

    // 大文字小文字や濁点の表記だけの変更では、変更先として自分自身が見つかることがある
    if new_path.symlink_metadata().is_ok() && !is_same_entry(old_path, &new_path) {
        return Err(format!(
            "既に同名のファイルまたはフォルダが存在します: {}",
            clean_name
        ));
    }

    fs::rename(old_path, &new_path).map_err(|e| {
        format!(
            "名前の変更に失敗しました ({} -> {}): {}",
            old_path.display(),
            new_path.display(),
            e
        )
    })?;
    Ok(new_path)
}

/// 2 つのパスが同じファイル・フォルダを指すか（リンクはたどらない）
#[cfg(unix)]
fn is_same_entry(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (a.symlink_metadata(), b.symlink_metadata()) {
        (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
        _ => false,
    }
}

#[cfg(not(unix))]
fn is_same_entry(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// ファイルまたはフォルダを OS のゴミ箱へ移す
pub fn trash_entry(target_path: &Path) -> Result<(), String> {
    check_deletable(target_path)?;
    #[allow(unused_mut)]
    let mut ctx = trash::TrashContext::new();
    // 既定の方法は Finder を操作する許可を求めるダイアログが出るため、OS の API を直接使う
    #[cfg(target_os = "macos")]
    {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        ctx.set_delete_method(DeleteMethod::NsFileManager);
    }
    ctx.delete(target_path)
        .map_err(|e| format!("ゴミ箱へ移動できませんでした: {}", e))
}

fn check_deletable(target_path: &Path) -> Result<fs::Metadata, String> {
    if target_path.as_os_str().is_empty() || target_path.parent().is_none() {
        return Err("ルートディレクトリは削除できません".to_string());
    }

    fs::symlink_metadata(target_path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            format!("削除対象が見つかりません: {}", target_path.display())
        } else {
            format!(
                "削除対象の情報を取得できませんでした ({}): {}",
                target_path.display(),
                e
            )
        }
    })
}

/// ファイルまたはフォルダ（空・非空どちらも）を完全に削除する（ゴミ箱を使えない場所向け）
pub fn delete_entry(target_path: &Path) -> Result<(), String> {
    if check_deletable(target_path)?.is_dir() {
        fs::remove_dir_all(target_path).map_err(|e| {
            format!(
                "フォルダの削除に失敗しました ({}): {}",
                target_path.display(),
                e
            )
        })
    } else {
        fs::remove_file(target_path).map_err(|e| {
            format!(
                "ファイルの削除に失敗しました ({}): {}",
                target_path.display(),
                e
            )
        })
    }
}

/// クリップボードから貼り付けられた画像を `<base_dir>/images/` に衝突安全に保存し、
/// Markdown 用の相対パス `"images/<filename>"` を返す
pub fn save_pasted_image(base_dir: &Path, image_bytes: &[u8], ext: &str) -> Result<String, String> {
    if image_bytes.is_empty() {
        return Err("画像データが空です".to_string());
    }

    let cleaned_ext = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    let safe_ext = match cleaned_ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" => cleaned_ext.as_str(),
        _ => "png",
    };

    let images_dir = base_dir.join("images");
    fs::create_dir_all(&images_dir).map_err(|e| {
        format!(
            "画像保存先フォルダの作成に失敗しました ({}): {}",
            images_dir.display(),
            e
        )
    })?;

    let unix_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);

    let (filename, target_path) = loop {
        let counter = PASTE_IMAGE_COUNTER.fetch_add(1, atomic::Ordering::Relaxed);
        let candidate_name = format!("paste_{}_{}.{}", unix_ms, counter, safe_ext);
        let candidate_path = images_dir.join(&candidate_name);
        if !candidate_path.exists() {
            break (candidate_name, candidate_path);
        }
    };

    fs::write(&target_path, image_bytes).map_err(|e| {
        format!(
            "貼り付け画像の保存に失敗しました ({}): {}",
            target_path.display(),
            e
        )
    })?;

    Ok(format!("images/{}", filename))
}

/// 資料から参照できるようにした画像
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LinkedImage {
    /// 資料のフォルダからの相対パス（区切りは `/`）
    pub path: String,
    /// 資料のフォルダの `images/` へコピーしたか
    pub copied: bool,
}

/// 画像を相対パスで参照できるようにする。資料のフォルダか作業フォルダの中にある画像はそのまま参照し、
/// 外にある画像は `<base_dir>/images/` へコピーする
pub fn link_image(base_dir: &Path, workspace: &Path, image: &Path) -> Result<LinkedImage, String> {
    if let Some(path) = relative_image_path(base_dir, workspace, image) {
        return Ok(LinkedImage {
            path,
            copied: false,
        });
    }
    // リンクをたどった先や、大文字小文字の違うパスでも比べる
    let real = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    if let Some(path) = relative_image_path(&real(base_dir), &real(workspace), &real(image)) {
        return Ok(LinkedImage {
            path,
            copied: false,
        });
    }
    Ok(LinkedImage {
        path: copy_image(base_dir, image)?,
        copied: true,
    })
}

fn relative_image_path(base_dir: &Path, workspace: &Path, image: &Path) -> Option<String> {
    let (up, rest) = if let Ok(rest) = image.strip_prefix(base_dir) {
        (0, rest)
    } else {
        if workspace.as_os_str().is_empty() || !image.starts_with(workspace) {
            return None;
        }
        // 資料も作業フォルダの中にあるときだけ、`../` でたどる
        base_dir.strip_prefix(workspace).ok()?;
        let common = base_dir.ancestors().find(|dir| image.starts_with(dir))?;
        let up = base_dir.strip_prefix(common).ok()?.components().count();
        (up, image.strip_prefix(common).ok()?)
    };
    let rest: Vec<_> = rest
        .components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect();
    Some(format!("{}{}", "../".repeat(up), rest.join("/")))
}

/// 画像を `<base_dir>/images/` へコピーし、相対パスを返す。
/// 同じ名前で同じ内容の画像があればそれを使い、内容が違えば番号を付ける
fn copy_image(base_dir: &Path, image: &Path) -> Result<String, String> {
    let bytes = fs::read(image)
        .map_err(|e| format!("画像を読み込めません ({}): {}", image.display(), e))?;
    let images_dir = base_dir.join("images");
    fs::create_dir_all(&images_dir).map_err(|e| {
        format!(
            "画像保存先フォルダの作成に失敗しました ({}): {}",
            images_dir.display(),
            e
        )
    })?;
    let part = |s: Option<&std::ffi::OsStr>| s.unwrap_or_default().to_string_lossy().to_string();
    let (stem, ext) = (part(image.file_stem()), part(image.extension()));
    for n in 1.. {
        let name = match n {
            1 => format!("{stem}.{ext}"),
            _ => format!("{stem}-{n}.{ext}"),
        };
        let target = images_dir.join(&name);
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
        {
            Ok(mut file) => {
                file.write_all(&bytes).map_err(|e| {
                    let _ = fs::remove_file(&target);
                    format!("画像をコピーできません ({}): {}", target.display(), e)
                })?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                if !fs::read(&target).is_ok_and(|existing| existing == bytes) {
                    continue;
                }
            }
            Err(e) => {
                return Err(format!(
                    "画像をコピーできません ({}): {}",
                    target.display(),
                    e
                ))
            }
        }
        return Ok(format!("images/{name}"));
    }
    unreachable!("番号は尽きない")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{self, AtomicU64};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn make_temp_dir(label: &str) -> PathBuf {
        let id = TEST_COUNTER.fetch_add(1, atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "lectern_fs_ops_{}_{}_{}",
            label,
            std::process::id(),
            id
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn output_is_not_written_over_folders_or_read_only_files() {
        let tmp = std::env::temp_dir().join(format!("lectern_output_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("dir.pdf")).unwrap();
        assert!(write_output_file(&tmp.join("dir.pdf"), b"x").is_err());

        let file = tmp.join("a.pdf");
        write_output_file(&file, b"old").unwrap();
        let mut permissions = fs::metadata(&file).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&file, permissions.clone()).unwrap();
        let err = write_output_file(&file, b"new").unwrap_err();
        assert!(err.contains("読み取り専用"), "{err}");
        assert_eq!(fs::read(&file).unwrap(), b"old");

        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        fs::set_permissions(&file, permissions).unwrap();
        write_output_file(&file, b"new").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"new");
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn names_are_ordered_by_the_numbers_in_them() {
        let mut names = vec![
            "第10回.md",
            "第2回.md",
            "b.md",
            "A.md",
            "第1回.md",
            "第１１回.md",
            "02.md",
            "1.md",
            "1-a.md",
            "a.md",
        ];
        names.sort_by(|a, b| natural_name_cmp(a, b));
        assert_eq!(
            names,
            [
                "1-a.md",
                "1.md",
                "02.md",
                "A.md",
                "a.md",
                "b.md",
                "第1回.md",
                "第2回.md",
                "第10回.md",
                "第１１回.md"
            ]
        );
    }

    #[test]
    fn template_title_survives_symbols_in_the_file_name() {
        for title in [
            "演習 #1",
            "第3回: 導入 #2 [演習]",
            "\"引用\"について",
            "'25年度 計画",
            "a\\b",
            "- x",
        ] {
            let md = new_lecture_template(title, "2026-12-06");
            let compiled = crate::converter::compile_lecture_markdown(&md, "document");
            assert_eq!(compiled.title, title);
        }
    }

    #[test]
    fn new_files_use_the_template_of_the_workspace() {
        let tmp = make_temp_dir("template");
        let sub = tmp.join("week1");
        fs::create_dir_all(&sub).unwrap();
        let read = |p: PathBuf| fs::read_to_string(p).unwrap();

        let builtin = read(create_new_markdown(&sub, "a", Some(&tmp)).unwrap());
        assert!(builtin.contains("講義科目名"));

        // 内蔵のひな形を書き出したものからも、同じ題名の資料ができる
        let path = ensure_lecture_template(&tmp).unwrap();
        assert_eq!(path, tmp.join("templates").join("new_lecture.md"));
        let title = "演習 #1 \"導入\"";
        let md = new_lecture_content(Some(&tmp), title).unwrap();
        assert!(!md.contains("{{"), "{md}");
        let compiled = crate::converter::compile_lecture_markdown(&md, "document");
        assert_eq!(compiled.title, title);

        fs::write(&path, "\u{FEFF}---\r\ntitle: {{title}}\r\ncourse: 情報: {{title}}\r\ndate: {{date}}\r\n---\r\n\r\n# {{title}}\r\n---\r\nx: {{title}}\r\n").unwrap();
        assert_eq!(
            ensure_lecture_template(&tmp).unwrap(),
            path,
            "kept as it is"
        );
        let md = read(create_new_markdown(&sub, "第2回: 探索", Some(&tmp)).unwrap());
        let today = today_local_ymd();
        assert_eq!(
            md,
            format!("---\r\ntitle: \"第2回: 探索\"\r\ncourse: \"情報: 第2回: 探索\"\r\ndate: {today}\r\n---\r\n\r\n# 第2回: 探索\r\n---\r\nx: 第2回: 探索\r\n")
        );

        fs::write(&path, b"\x83\x65").unwrap();
        let err = create_new_markdown(&sub, "b", Some(&tmp)).unwrap_err();
        assert!(err.contains("ひな形"), "{err}");
        assert!(!sub.join("b.md").exists());
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn images_are_linked_relatively_or_copied() {
        let tmp = make_temp_dir("link_image");
        let (ws, outside) = (tmp.join("ws"), tmp.join("desktop"));
        let base = ws.join("week1").join("a");
        for dir in [&base, &ws.join("shared"), &outside, &outside.join("other")] {
            fs::create_dir_all(dir).unwrap();
        }
        let image = |path: PathBuf, content: &str| {
            fs::write(&path, content).unwrap();
            path
        };
        let link = |image: &Path| {
            let linked = link_image(&base, &ws, image).unwrap();
            (linked.path, linked.copied)
        };
        let kept = |path: &str| (path.to_string(), false);
        let copied = |path: &str| (path.to_string(), true);

        assert_eq!(link(&image(base.join("x.png"), "1")), kept("x.png"));
        let shared = image(ws.join("shared").join("図 1.png"), "1");
        assert_eq!(link(&shared), kept("../../shared/図 1.png"));
        let sibling = image(ws.join("week1").join("y.png"), "1");
        assert_eq!(link(&sibling), kept("../y.png"));

        let first = image(outside.join("fig.png"), "1");
        assert_eq!(link(&first), copied("images/fig.png"));
        assert_eq!(link(&first), copied("images/fig.png"), "same content");
        let second = image(outside.join("other").join("fig.png"), "2");
        assert_eq!(link(&second), copied("images/fig-2.png"));
        assert_eq!(fs::read(base.join("images/fig.png")).unwrap(), b"1");
        assert_eq!(fs::read(base.join("images/fig-2.png")).unwrap(), b"2");
        assert!(link_image(&base, &ws, &outside.join("none.png")).is_err());

        // 作業フォルダの外にある資料から、作業フォルダの中の画像は参照しない
        let linked = link_image(&outside, &ws, &shared).unwrap();
        assert_eq!((linked.path, linked.copied), copied("images/図 1.png"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn new_lecture_template_uses_given_title_and_date() {
        let t = new_lecture_template("第3回 グラフ探索", "2026-12-06");
        assert!(t.starts_with("---\ncourse: 講義科目名\ntitle: 第3回 グラフ探索\n"));
        assert!(t.contains("\ndate: 2026-12-06\n"));
        assert!(t.contains("\n# 第3回 グラフ探索\n"));
        assert!(t.contains("\\sum_{i=1}^{n} i = \\frac{n(n+1)}{2}"));
        assert!(t.contains("fn main() {\n    println!(\"Hello, Lectern!\");\n}"));
        let today = today_local_ymd();
        assert_eq!(today.len(), 10);
        assert_eq!(today.as_bytes()[4], b'-');
    }

    #[test]
    fn write_file_utf8_is_atomic_and_keeps_no_temp_files() {
        let tmp = make_temp_dir("atomic");
        let target = tmp.join("lecture.md");
        write_file_utf8(&target, "v1").unwrap();
        write_file_utf8(&target, "v2 — 上書き").unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "v2 — 上書き");
        let leftovers: Vec<_> = fs::read_dir(&tmp)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains("lectern-tmp"))
            .collect();
        assert!(leftovers.is_empty(), "temp files left behind");

        // Nested parent directories are created
        let nested = tmp.join("a").join("b").join("c.md");
        write_file_utf8(&nested, "deep").unwrap();
        assert_eq!(fs::read_to_string(&nested).unwrap(), "deep");
        let _ = fs::remove_dir_all(&tmp);
    }

    #[cfg(unix)]
    #[test]
    fn write_file_utf8_preserves_permissions_and_symlinks() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let tmp = make_temp_dir("perm_link");
        let real = tmp.join("real.md");
        fs::write(&real, "old").unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o600)).unwrap();
        let link = tmp.join("link.md");
        symlink(&real, &link).unwrap();

        write_file_utf8(&link, "new").unwrap();
        assert!(fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(fs::read_to_string(&real).unwrap(), "new");
        assert_eq!(
            fs::metadata(&real).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn save_markdown_checked_detects_external_modification() {
        let tmp = make_temp_dir("conflict");
        let target = tmp.join("lecture.md");
        fs::write(&target, "original").unwrap();
        let opened_mtime = file_mtime_ms(&target).unwrap();

        // Matching mtime saves and returns the new mtime
        let new_mtime = save_markdown_checked(&target, "edit 1", Some(opened_mtime), &[]).unwrap();
        assert!(new_mtime.is_some());

        // Stale mtime (file changed elsewhere) is rejected without writing
        let err = save_markdown_checked(
            &target,
            "edit 2",
            Some(opened_mtime.saturating_sub(5_000)),
            &[],
        )
        .unwrap_err();
        assert!(err.starts_with(SAVE_CONFLICT_PREFIX), "{}", err);
        assert_eq!(fs::read_to_string(&target).unwrap(), "edit 1");

        // No expectation (forced overwrite) always writes
        save_markdown_checked(&target, "forced", None, &[]).unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "forced");
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn lists_openable_and_non_openable_files_and_dirs() {
        let tmp = make_temp_dir("list");
        fs::create_dir_all(tmp.join("sub_folder")).unwrap();
        fs::write(tmp.join("01_intro.md"), "# Intro").unwrap();
        fs::write(tmp.join("02_notes.MARKDOWN"), "# Notes").unwrap();
        fs::write(tmp.join("diagram.png"), b"png").unwrap();
        fs::write(tmp.join("handout.pdf"), b"pdf").unwrap();
        fs::write(tmp.join(".hidden.md"), "hidden").unwrap();

        let entries = list_markdown_workspace(&tmp).unwrap();
        let _ = fs::remove_dir_all(&tmp);

        assert_eq!(entries.len(), 5);
        assert!(entries[0].is_dir && entries[0].name == "sub_folder" && !entries[0].can_open);

        let intro = entries.iter().find(|e| e.name == "01_intro.md").unwrap();
        assert!(intro.can_open);
        assert_eq!(intro.extension.as_deref(), Some("md"));

        let notes = entries
            .iter()
            .find(|e| e.name == "02_notes.MARKDOWN")
            .unwrap();
        assert!(notes.can_open);
        assert_eq!(notes.extension.as_deref(), Some("markdown"));

        let png = entries.iter().find(|e| e.name == "diagram.png").unwrap();
        assert!(!png.can_open);
        assert_eq!(png.extension.as_deref(), Some("png"));

        let pdf = entries.iter().find(|e| e.name == "handout.pdf").unwrap();
        assert!(!pdf.can_open);
        assert_eq!(pdf.extension.as_deref(), Some("pdf"));
    }

    #[test]
    fn list_markdown_workspace_errors_on_missing_directory() {
        let missing =
            std::env::temp_dir().join(format!("lectern_fs_ops_nonexistent_{}", std::process::id()));
        let _ = fs::remove_dir_all(&missing);
        let err = list_markdown_workspace(&missing).unwrap_err();
        assert!(err.contains("存在しません"));
    }

    #[test]
    fn create_directory_creates_and_validates() {
        let tmp = make_temp_dir("mkdir");

        let created = create_directory(&tmp, "week01").unwrap();
        assert!(created.exists() && created.is_dir());
        assert_eq!(created.file_name().and_then(|n| n.to_str()), Some("week01"));

        // Duplicate name rejected
        let dup_err = create_directory(&tmp, "week01").unwrap_err();
        assert!(dup_err.contains("既に同名"));

        // Invalid names rejected
        assert!(create_directory(&tmp, "   ").is_err());
        assert!(create_directory(&tmp, "..").is_err());
        assert!(create_directory(&tmp, ".").is_err());
        assert!(create_directory(&tmp, "a/b").is_err());
        assert!(create_directory(&tmp, "a\\b").is_err());

        // Non-existent parent rejected
        assert!(create_directory(&tmp.join("missing_parent"), "child").is_err());

        // File as parent rejected
        let file_path = tmp.join("note.md");
        fs::write(&file_path, "# hi").unwrap();
        assert!(create_directory(&file_path, "child").is_err());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn rename_entry_allows_case_only_changes_but_never_replaces_another_file() {
        let dir = std::env::temp_dir().join(format!("lectern_case_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for (from, to) in [
            ("a.md", "A.md"),
            ("Ａ.md", "ａ.md"),
            ("caf\u{e9}.md", "CAF\u{c9}.md"),
        ] {
            fs::write(dir.join(from), from).unwrap();
            let renamed = rename_entry(&dir.join(from), to).unwrap();
            assert_eq!(fs::read_to_string(renamed).unwrap(), from);
        }
        fs::write(dir.join("b.md"), "b").unwrap();
        fs::write(dir.join("c.md"), "c").unwrap();
        assert!(rename_entry(&dir.join("b.md"), "c.md").is_err());
        assert!(!is_same_entry(&dir.join("b.md"), &dir.join("c.md")));
        assert_eq!(fs::read_to_string(dir.join("c.md")).unwrap(), "c");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rename_entry_renames_files_and_dirs_safely() {
        let tmp = make_temp_dir("rename");
        let file_a = tmp.join("draft.md");
        let file_b = tmp.join("existing.md");
        fs::write(&file_a, "# Draft").unwrap();
        fs::write(&file_b, "# Existing").unwrap();

        // Rename file
        let renamed = rename_entry(&file_a, "final.md").unwrap();
        assert!(!file_a.exists());
        assert!(renamed.exists());
        assert_eq!(fs::read_to_string(&renamed).unwrap(), "# Draft");

        // Same-name rename is a no-op
        let same = rename_entry(&renamed, "final.md").unwrap();
        assert_eq!(same, renamed);

        // Collision rejected
        let col_err = rename_entry(&renamed, "existing.md").unwrap_err();
        assert!(col_err.contains("既に同名"));

        // Invalid names rejected
        assert!(rename_entry(&renamed, "").is_err());
        assert!(rename_entry(&renamed, "../escape.md").is_err());
        assert!(rename_entry(&renamed, "sub/file.md").is_err());

        // Rename directory
        let dir_old = tmp.join("old_dir");
        fs::create_dir_all(&dir_old).unwrap();
        fs::write(dir_old.join("inside.md"), "ok").unwrap();
        let dir_new = rename_entry(&dir_old, "new_dir").unwrap();
        assert!(!dir_old.exists());
        assert!(dir_new.join("inside.md").exists());

        // Missing source rejected
        assert!(rename_entry(&tmp.join("nope.md"), "other.md").is_err());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn save_reports_missing_and_read_only_files_until_forced() {
        let tmp = make_temp_dir("save_guards");
        let target = tmp.join("a.md");
        fs::write(&target, "\u{FEFF}original").unwrap();
        assert!(has_utf8_bom(&target));
        assert_eq!(read_file_utf8(&target).unwrap(), "original");
        let opened = file_mtime_ms(&target);

        let mut perms = fs::metadata(&target).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&target, perms).unwrap();
        let err = save_markdown_checked(&target, "x", opened, &[]).unwrap_err();
        assert!(err.starts_with(SAVE_READONLY_PREFIX));
        #[cfg(unix)]
        {
            save_markdown_checked(&target, "forced", opened, &[SAVE_READONLY_PREFIX]).unwrap();
            assert_eq!(fs::read_to_string(&target).unwrap(), "forced");
            fs::remove_file(&target).unwrap();
            let err = save_markdown_checked(&target, "x", opened, &[]).unwrap_err();
            assert!(err.starts_with(SAVE_MISSING_PREFIX));
            assert!(!target.exists());

            fs::write(&target, "one").unwrap();
            let linked = tmp.join("linked.md");
            fs::hard_link(&target, &linked).unwrap();
            write_file_utf8(&target, "two").unwrap();
            assert_eq!(fs::read_to_string(&linked).unwrap(), "two");
            let _ = fs::remove_dir_all(&tmp);
        }
    }

    #[test]
    fn new_file_keeps_an_upper_case_extension() {
        let tmp = make_temp_dir("upper_ext");
        let created = create_new_markdown(&tmp, "NOTE.MD", None).unwrap();
        assert_eq!(created.file_name().unwrap(), "NOTE.MD");
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn delete_entry_deletes_files_empty_dirs_and_non_empty_dirs() {
        let tmp = make_temp_dir("delete");

        // Delete regular file
        let f = tmp.join("remove_me.md");
        fs::write(&f, "bye").unwrap();
        delete_entry(&f).unwrap();
        assert!(!f.exists());

        // Delete empty directory
        let empty_dir = tmp.join("empty_dir");
        fs::create_dir(&empty_dir).unwrap();
        delete_entry(&empty_dir).unwrap();
        assert!(!empty_dir.exists());

        // Delete non-empty directory recursively
        let nested_dir = tmp.join("nested_dir");
        fs::create_dir_all(nested_dir.join("sub")).unwrap();
        fs::write(nested_dir.join("sub").join("lecture.md"), "# Lecture").unwrap();
        delete_entry(&nested_dir).unwrap();
        assert!(!nested_dir.exists());

        // Missing path rejected
        let missing_err = delete_entry(&tmp.join("ghost.md")).unwrap_err();
        assert!(missing_err.contains("見つかりません"));

        // Root path rejected
        assert!(delete_entry(Path::new("/")).is_err());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn save_pasted_image_saves_with_validated_ext_and_no_collisions() {
        let tmp = make_temp_dir("paste_img");
        let sample_bytes = b"\x89PNG\r\n\x1a\nfake-image-payload";

        // Rejects empty bytes
        let empty_err = save_pasted_image(&tmp, &[], "png").unwrap_err();
        assert!(empty_err.contains("空"));

        // Creates images/ directory and saves valid PNG
        let rel_png = save_pasted_image(&tmp, sample_bytes, "png").unwrap();
        assert!(rel_png.starts_with("images/paste_"));
        assert!(rel_png.ends_with(".png"));
        let saved_png = tmp.join(&rel_png);
        assert!(saved_png.exists());
        assert_eq!(fs::read(&saved_png).unwrap(), sample_bytes);

        // Allowed extensions (case-insensitive, optional leading dot)
        for (input_ext, expected_suffix) in [
            ("jpg", ".jpg"),
            ("JPEG", ".jpeg"),
            (".gif", ".gif"),
            (" webp ", ".webp"),
        ] {
            let rel = save_pasted_image(&tmp, b"img-data", input_ext).unwrap();
            assert!(
                rel.ends_with(expected_suffix),
                "expected {} to end with {}",
                rel,
                expected_suffix
            );
            assert!(tmp.join(&rel).exists());
        }

        // Unsupported / unsafe extensions fall back to .png
        for unsafe_ext in ["", "svg", "exe", "../evil.sh", "png/../../x"] {
            let rel = save_pasted_image(&tmp, b"fallback-data", unsafe_ext).unwrap();
            assert!(
                rel.ends_with(".png"),
                "unsafe ext '{}' should default to .png, got {}",
                unsafe_ext,
                rel
            );
            assert!(tmp.join(&rel).exists());
        }

        // Rapid consecutive calls produce unique filenames
        let rel_a = save_pasted_image(&tmp, b"a", "png").unwrap();
        let rel_b = save_pasted_image(&tmp, b"b", "png").unwrap();
        assert_ne!(rel_a, rel_b);
        assert_eq!(fs::read(tmp.join(&rel_a)).unwrap(), b"a");
        assert_eq!(fs::read(tmp.join(&rel_b)).unwrap(), b"b");

        let _ = fs::remove_dir_all(&tmp);
    }
}
