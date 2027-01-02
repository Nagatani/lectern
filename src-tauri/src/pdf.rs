use crate::fs_ops::write_output_file;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// ヘッドレスブラウザによる PDF 印刷の上限時間。
/// プロファイルのロックやクラッシュレポーターなどでブラウザが応答しなくなっても、出力処理が戻ってこなくならないようにする
const PDF_RENDER_TIMEOUT: Duration = Duration::from_secs(120);

/// 子プロセスを起動し、`timeout` 以内に終わらなければ強制終了してエラーを返す。
/// stderr はパイプが詰まってデッドロックしないよう別スレッドで読み続ける
fn run_with_timeout(cmd: &mut Command, timeout: Duration) -> Result<(ExitStatus, String), String> {
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("ブラウザ印刷エンジンの起動に失敗しました: {}", e))?;

    let stderr_reader = child.stderr.take().map(|mut stderr| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = stderr.read_to_end(&mut buf);
            String::from_utf8_lossy(&buf).to_string()
        })
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "PDF生成が {} 秒以内に完了しなかったため中断しました（ブラウザが応答していない可能性があります）",
                    timeout.as_secs()
                ));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => return Err(format!("PDF生成プロセスの監視に失敗しました: {}", e)),
        }
    };

    let stderr = stderr_reader
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();
    Ok((status, stderr))
}

/// RAII ガード: スコープを抜ける際に一時ファイルを必ず削除する
struct TempFileGuard(PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// ローカルファイルパスを percent-encode 済みの `file://` URL に変換する
/// (スペース、`#`、`%`、`?`、非 ASCII 文字を含むパスでも Chromium が正しく読み込めるようにする)
pub fn path_to_file_url(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    let is_windows_drive =
        raw.len() >= 2 && raw.as_bytes()[0].is_ascii_alphabetic() && raw.as_bytes()[1] == b':';

    let mut encoded = String::with_capacity(raw.len() + 16);
    if is_windows_drive {
        encoded.push_str("file:///");
    } else if raw.starts_with('/') {
        encoded.push_str("file://");
    } else {
        encoded.push_str("file:///");
    }

    for (idx, byte) in raw.bytes().enumerate() {
        let keep = matches!(
            byte,
            b'A'..=b'Z'
                | b'a'..=b'z'
                | b'0'..=b'9'
                | b'-'
                | b'_'
                | b'.'
                | b'~'
                | b'/'
        ) || (is_windows_drive && idx == 1 && byte == b':');

        if keep {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{:02X}", byte));
        }
    }

    encoded
}

/// システムにインストールされている Chromium 系ブラウザ (macOS / Windows / Linux) の実行ファイルパスを検索する
pub fn detect_chromium_binary() -> Option<PathBuf> {
    let candidates = [
        // macOS
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
        "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
        "/Applications/Chromium.app/Contents/MacOS/Chromium",
        // Windows (Standard Program Files & Edge pre-installed on Windows 10/11)
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe",
        // Linux
        "/usr/bin/google-chrome",
        "/usr/bin/chromium",
        "/usr/bin/chromium-browser",
        "/usr/bin/microsoft-edge",
    ];

    for c in candidates {
        let p = PathBuf::from(c);
        if p.exists() {
            return Some(p);
        }
    }

    // Windows ユーザーローカルの AppData 配下にインストールされた Chrome / Edge もチェック
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
        let local_candidates = [
            PathBuf::from(&local_app_data).join(r"Google\Chrome\Application\chrome.exe"),
            PathBuf::from(&local_app_data).join(r"Microsoft\Edge\Application\msedge.exe"),
        ];
        for p in local_candidates {
            if p.exists() {
                return Some(p);
            }
        }
    }

    None
}

/// はみ出しの調整など、PDF にするときだけ必要なスタイルとスクリプトを加える
fn prepare_for_pdf(html: &str) -> String {
    let print_fit =
        include_str!("../assets/export/print-fit.js").replace("export function", "function");
    let addition = include_str!("../assets/export/pdf-prepare.html")
        .replacen(
            "@@print_css@@",
            include_str!("../assets/export/print.css"),
            1,
        )
        .replacen("@@print_fit@@", &print_fit, 1);
    match html.rfind("</body>") {
        Some(at) => format!("{}{}{}", &html[..at], addition, &html[at..]),
        None => format!("{html}{addition}"),
    }
}

/// スタンドアロンHTML文字列を一時ファイルに書き出し、ブラウザのHeadless印刷エンジンで高品質PDFに変換する
pub fn render_html_to_pdf(html_content: &str, output_pdf_path: &Path) -> Result<u64, String> {
    let browser_bin = detect_chromium_binary().ok_or_else(|| {
        "PDF変換用のブラウザエンジン (Google Chrome / Microsoft Edge / Chromium) が見つかりませんでした。"
            .to_string()
    })?;

    // 衝突しないユニークな一時HTMLファイルを生成し、RAIIガードで確実に削除する
    let temp_dir = std::env::temp_dir();
    let seq = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let ts_millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let temp_html_path = temp_dir.join(format!(
        "lectern_export_{}_{}_{}.html",
        std::process::id(),
        ts_millis,
        seq
    ));
    fs::write(&temp_html_path, prepare_for_pdf(html_content))
        .map_err(|e| format!("一時HTMLファイルの書き込みに失敗しました: {}", e))?;
    let _temp_guard = TempFileGuard(temp_html_path.clone());
    // ブラウザは PDF を書き込めなくても正常終了することがあるため、一時ファイルに出力して中身を確かめてから
    // 保存先へ書き込む（失敗したときに、以前の PDF を成功と取り違えない）
    let temp_pdf_path = temp_html_path.with_extension("pdf");
    let _temp_pdf_guard = TempFileGuard(temp_pdf_path.clone());

    let file_url = path_to_file_url(&temp_html_path);

    let mut cmd = Command::new(&browser_bin);
    cmd.arg("--headless")
        .arg("--disable-gpu")
        // CLI 出力では KaTeX / Mermaid をページ内スクリプトで描画するため、印刷前に JS の実行を待つ
        // （仮想時間なので、描画が早く終われば実時間ではすぐに印刷される）
        .arg("--virtual-time-budget=20000")
        .arg("--run-all-compositor-stages-before-draw")
        .arg("--no-pdf-header-footer")
        .arg("--print-to-pdf-no-header")
        // 見出しから、PDF のしおり（目次）を作る
        .arg("--generate-pdf-document-outline")
        .arg(format!(
            "--print-to-pdf={}",
            temp_pdf_path.to_string_lossy()
        ))
        .arg(&file_url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

    // Windows でサブプロセス起動時に黒いコンソール画面 (cmd.exe) が一瞬出るのを防止
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let (status, stderr_str) = run_with_timeout(&mut cmd, PDF_RENDER_TIMEOUT)?;

    if !status.success() {
        let stderr_trimmed = stderr_str.trim();
        let detail = if stderr_trimmed.is_empty() {
            String::new()
        } else {
            let truncated: String = stderr_trimmed.chars().take(500).collect();
            format!(" — {}", truncated)
        };
        return Err(format!(
            "PDF生成プロセスがエラーコードで終了しました: {:?}{}",
            status.code(),
            detail
        ));
    }

    let pdf = fs::read(&temp_pdf_path).map_err(|e| {
        format!(
            "PDFを生成できませんでした（ブラウザが PDF を出力していません）: {}",
            e
        )
    })?;
    if !pdf.starts_with(b"%PDF") {
        return Err("PDFを生成できませんでした（出力の内容が正しくありません）".to_string());
    }
    write_output_file(output_pdf_path, &pdf)?;
    Ok(pdf.len() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_path_to_file_url_encodes_spaces_hash_percent_and_utf8() {
        let unix_path = Path::new("/tmp/my folder/講義#1 100%?test.html");
        let url = path_to_file_url(unix_path);
        assert_eq!(
            url,
            "file:///tmp/my%20folder/%E8%AC%9B%E7%BE%A9%231%20100%25%3Ftest.html"
        );
    }

    #[test]
    fn test_path_to_file_url_handles_windows_drive_path() {
        let win_path = Path::new(r"C:\Users\First Last\AppData\Local\Temp\lectern #1.html");
        let url = path_to_file_url(win_path);
        assert_eq!(
            url,
            "file:///C:/Users/First%20Last/AppData/Local/Temp/lectern%20%231.html"
        );
    }

    #[cfg(unix)]
    #[test]
    fn run_with_timeout_kills_hung_processes_and_returns_output() {
        let mut slow = Command::new("sleep");
        slow.arg("10").stdout(Stdio::null()).stderr(Stdio::piped());
        let started = Instant::now();
        let err = run_with_timeout(&mut slow, Duration::from_millis(300)).unwrap_err();
        assert!(err.contains("中断"), "{}", err);
        assert!(started.elapsed() < Duration::from_secs(5));

        let mut ok = Command::new("sh");
        ok.args(["-c", "echo oops >&2; exit 3"])
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let (status, stderr) = run_with_timeout(&mut ok, Duration::from_secs(5)).unwrap();
        assert_eq!(status.code(), Some(3));
        assert_eq!(stderr.trim(), "oops");
    }

    #[test]
    fn test_temp_file_guard_cleans_up_on_drop() {
        let temp_path =
            std::env::temp_dir().join(format!("lectern_guard_test_{}.html", std::process::id()));
        fs::write(&temp_path, "<html></html>").expect("write temp file");
        assert!(temp_path.exists());
        {
            let _guard = TempFileGuard(temp_path.clone());
        }
        assert!(!temp_path.exists());
    }
}
