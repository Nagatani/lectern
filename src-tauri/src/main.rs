// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use clap::{Parser, ValueEnum};
use lectern_lib::converter::{
    build_standalone_html_with_base_dir, compile_lecture_markdown_with_image_mode,
    frontmatter_mode, percent_decode_path, ImageMode,
};
use lectern_lib::embed::{embed_remote_resources, embed_remote_resources_for_pdf};
use lectern_lib::fs_ops::{read_file_utf8, write_output_file};
use lectern_lib::pdf::render_html_to_pdf;
use lectern_lib::themes::{find_theme, resolve_theme_css_allowing_path};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();

    // CLI Mode: `lectern --cli <input.md>... [options]`（`--cli` 以降を CLI 引数として解釈する）
    // `--help` / `--version` だけは `--cli` がなくても表示する
    let info_only = args.len() == 2
        && matches!(
            args[1].as_str(),
            "--help" | "-h" | "help" | "--version" | "-V"
        );
    let cli_idx = args
        .iter()
        .position(|a| a == "--cli")
        .or(info_only.then_some(0));
    if let Some(cli_idx) = cli_idx {
        #[cfg(windows)]
        attach_parent_console();
        let cli_args =
            std::iter::once("lectern --cli".to_string()).chain(args[cli_idx + 1..].iter().cloned());
        let parsed = match CliArgs::try_parse_from(cli_args) {
            Ok(parsed) => parsed,
            // --help / --version は終了コード 0、引数エラーは 2 で使い方を表示して終了
            Err(e) => e.exit(),
        };
        return run_cli(&parsed);
    }

    // Default: Launch Tauri GUI Application
    lectern_lib::run();
    ExitCode::SUCCESS
}

/// Windows のリリース版は GUI アプリとしてビルドされるため、起動元のコンソールにつないで結果を表示する。
/// 出力がリダイレクトされているときは、その出力先をそのまま使う
#[cfg(windows)]
fn attach_parent_console() {
    use std::os::windows::io::AsRawHandle;
    #[link(name = "kernel32")]
    extern "system" {
        fn AttachConsole(process_id: u32) -> i32;
    }
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    if std::io::stdout().as_raw_handle().is_null() {
        // SAFETY: 引数は定数のみ。起動元にコンソールがなければ失敗を返すだけで、何も変わらない
        unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Mode {
    /// A4 縦のドキュメント（配布資料）
    Document,
    /// 16:9 のスライド（`---` でページ分割）
    Slide,
}

impl Mode {
    fn as_str(self) -> &'static str {
        match self {
            Mode::Document => "document",
            Mode::Slide => "slide",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Format {
    Html,
    Pdf,
}

impl Format {
    fn extension(self) -> &'static str {
        match self {
            Format::Html => "html",
            Format::Pdf => "pdf",
        }
    }
}

/// Lectern CLI — Markdown 講義資料を HTML / PDF に変換する
#[derive(Debug, Parser)]
#[command(
    name = "lectern --cli",
    version,
    after_help = "例:\n  lectern --cli lecture.md -o lecture.pdf\n  lectern --cli week*.md --mode slide --format pdf --out-dir exports/"
)]
struct CliArgs {
    /// 変換する Markdown ファイル（複数指定で一括変換）
    #[arg(required = true, value_name = "INPUT.md")]
    inputs: Vec<PathBuf>,

    /// 表示形式。省略時はフロントマターの `mode:`、それも無ければ document
    #[arg(short, long, value_enum)]
    mode: Option<Mode>,

    /// テーマ ID（handout / academic / ... / themes/ 内の名前）または .css ファイルのパス。
    /// 省略時はフロントマターの `theme:`、それも無ければ handout
    #[arg(short, long, value_name = "THEME_OR_CSS")]
    theme: Option<String>,

    /// ワークスペースのフォルダ（この中の themes/ からカスタムテーマを探す）。
    /// 省略時は、入力ファイルのフォルダから上へたどり、最後にカレントフォルダを探す
    #[arg(short, long, value_name = "DIR")]
    workspace: Option<PathBuf>,

    /// 出力ファイル（入力が 1 つのときのみ）。拡張子は .html / .htm / .pdf
    #[arg(short, long, value_name = "FILE", conflicts_with = "out_dir")]
    output: Option<PathBuf>,

    /// 出力先フォルダ（省略時は各入力ファイルと同じフォルダ）
    #[arg(long, value_name = "DIR")]
    out_dir: Option<PathBuf>,

    /// --output を指定しないときの出力形式
    #[arg(short, long, value_enum, default_value_t = Format::Html)]
    format: Format,

    /// HTML 出力で、Web 上（http/https）の画像・フォントを取得して埋め込む（オフライン閲覧用）
    #[arg(long)]
    embed_remote: bool,

    /// 見つからない画像・テーマ、埋め込めなかった Web 上のファイルがあれば失敗（終了コード 1）にする
    #[arg(long)]
    strict: bool,
}

impl CliArgs {
    /// 入力ごとの出力パスを決める
    fn output_paths(&self) -> Result<Vec<PathBuf>, String> {
        if let Some(output) = &self.output {
            if self.inputs.len() != 1 {
                return Err(
                    "--output は入力が 1 つのときだけ指定できます（複数入力では --out-dir を使ってください）"
                        .to_string(),
                );
            }
            let supported = output.extension().is_some_and(|ext| {
                ["html", "htm", "pdf"]
                    .iter()
                    .any(|e| ext.eq_ignore_ascii_case(e))
            });
            if !supported {
                return Err(format!(
                    "--output の拡張子は .html / .htm / .pdf のいずれかにしてください: {}",
                    output.display()
                ));
            }
            return self.checked(vec![output.clone()]);
        }

        let outputs = self
            .inputs
            .iter()
            .map(|input| {
                let file_name = input
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "lecture".to_string());
                let dir = self
                    .out_dir
                    .clone()
                    .or_else(|| input.parent().map(Path::to_path_buf))
                    .unwrap_or_default();
                dir.join(format!("{}.{}", file_name, self.format.extension()))
            })
            .collect();
        self.checked(outputs)
    }

    /// 入力ファイルや、ほかの入力の出力結果を上書きしないことを確かめる
    fn checked(&self, outputs: Vec<PathBuf>) -> Result<Vec<PathBuf>, String> {
        let inputs: Vec<PathBuf> = self.inputs.iter().map(|p| file_identity(p)).collect();
        let mut sources: HashMap<PathBuf, &PathBuf> = HashMap::new();
        for ((input, input_id), output) in self.inputs.iter().zip(&inputs).zip(&outputs) {
            let output_id = file_identity(output);
            if inputs.contains(&output_id) {
                return Err(format!(
                    "出力先が入力ファイルと同じです。別のファイル名を指定してください: {}",
                    output.display()
                ));
            }
            if let Some(other) = sources.insert(output_id, input) {
                if file_identity(other) != *input_id {
                    return Err(format!(
                        "{} と {} の出力先が同じになります（{}）。フォルダごとに分けて出力してください",
                        other.display(),
                        input.display(),
                        output.display()
                    ));
                }
            }
        }
        Ok(outputs)
    }
}

/// 同じファイルを指すパスが同じ値になるようにする（まだないファイルは、親フォルダを基準にする）。
/// macOS と Windows のファイルシステムは通常、大文字小文字を区別しない
fn file_identity(path: &Path) -> PathBuf {
    let resolved = path.canonicalize().unwrap_or_else(|_| {
        let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        match (absolute.parent(), absolute.file_name()) {
            (Some(dir), Some(name)) => dir
                .canonicalize()
                .unwrap_or_else(|_| dir.to_path_buf())
                .join(name),
            _ => absolute,
        }
    });
    if cfg!(any(target_os = "macos", windows)) {
        PathBuf::from(resolved.to_string_lossy().to_lowercase())
    } else {
        resolved
    }
}

/// テーマを探すワークスペース: 指定 → 入力ファイルのフォルダとその上位 → カレントフォルダ
fn theme_workspace(theme: &str, input: &Path, args: &CliArgs) -> Option<PathBuf> {
    let has_theme = |dir: &Path| find_theme(Some(dir), theme).is_some();
    if let Some(dir) = &args.workspace {
        return has_theme(dir).then(|| dir.clone());
    }
    let input = std::path::absolute(input).unwrap_or_else(|_| input.to_path_buf());
    input
        .ancestors()
        .skip(1)
        .map(Path::to_path_buf)
        .chain(std::env::current_dir().ok())
        .find(|dir| has_theme(dir))
}

/// (テーマ ID, CSS, 警告)。明示した `--theme` が見つからなければエラーにする
fn resolve_cli_theme(
    input: &Path,
    declared: Option<&str>,
    args: &CliArgs,
) -> Result<(String, String, Option<String>), String> {
    // ファイルパス指定は明示的な --theme のみ許可（フロントマターの theme: はテーマ ID として扱う）
    if let Some(theme) = args.theme.as_deref().filter(|t| Path::new(t).is_file()) {
        let (id, css) = resolve_theme_css_allowing_path(None, Some(theme), None);
        return Ok((id, css, None));
    }
    let requested = args.theme.as_deref().or(declared).unwrap_or("handout");
    let found = theme_workspace(requested, input, args)
        .and_then(|workspace| find_theme(Some(&workspace), requested));
    match found {
        Some(theme) => Ok((theme.id, theme.css, None)),
        None if args.theme.is_some() => {
            Err(format!("--theme のテーマが見つかりません: {}", requested))
        }
        None => {
            let (id, css) = resolve_theme_css_allowing_path(None, None, None);
            let warning = format!(
                "theme: のテーマが見つからないため {} を使いました: {}",
                id, requested
            );
            Ok((id, css, Some(warning)))
        }
    }
}

fn run_cli(args: &CliArgs) -> ExitCode {
    let outputs = match args.output_paths() {
        Ok(outputs) => outputs,
        Err(e) => {
            eprintln!("CLI Error: {}", e);
            return ExitCode::from(2);
        }
    };

    let mut failures = 0usize;
    for (input, output) in args.inputs.iter().zip(outputs.iter()) {
        if let Err(e) = convert_one(input, output, args) {
            eprintln!("❌ {}: {}", input.display(), e);
            failures += 1;
        }
    }

    if args.inputs.len() > 1 {
        println!(
            "完了: {} 件中 {} 件成功{}",
            args.inputs.len(),
            args.inputs.len() - failures,
            if failures > 0 {
                format!(" / {} 件失敗", failures)
            } else {
                String::new()
            }
        );
    }

    if failures > 0 {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn convert_one(input_path: &Path, out: &Path, args: &CliArgs) -> Result<(), String> {
    let md = read_file_utf8(input_path)?;
    let frontmatter_mode = frontmatter_mode(&md);
    let mode = match args.mode {
        Some(m) => m.as_str(),
        None if frontmatter_mode.as_deref() == Some("slide") => "slide",
        None => "document",
    };
    let ws_dir = input_path.parent();
    let compiled =
        compile_lecture_markdown_with_image_mode(&md, mode, None, ws_dir, ImageMode::DataUri, None);
    let (resolved_id, resolved_css, theme_warning) =
        resolve_cli_theme(input_path, compiled.theme.as_deref(), args)?;
    let mut warnings: Vec<String> = theme_warning.into_iter().collect();
    warnings.extend(
        compiled
            .missing_images
            .iter()
            .map(|src| format!("見つからない画像: {}", percent_decode_path(src))),
    );

    let full_html = build_standalone_html_with_base_dir(
        &md,
        None,
        mode,
        Some(&resolved_id),
        Some(&resolved_css),
        ws_dir,
    );

    let is_pdf = out
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("pdf"))
        .unwrap_or(false);

    if is_pdf {
        let (full_html, failed) =
            tauri::async_runtime::block_on(embed_remote_resources_for_pdf(full_html));
        warnings.extend(
            failed
                .iter()
                .map(|url| format!("読み込めなかった Web 上のファイル: {}", url)),
        );
        let bytes = render_html_to_pdf(&full_html, out)?;
        println!(
            "✅ PDF出力完了: {} ({:.1} KB, mode={}, theme={})",
            out.display(),
            bytes as f64 / 1024.0,
            mode,
            resolved_id
        );
    } else {
        let full_html = if args.embed_remote {
            let (html, failed) = tauri::async_runtime::block_on(embed_remote_resources(full_html));
            warnings.extend(
                failed
                    .iter()
                    .map(|url| format!("埋め込めなかった Web 上のファイル: {}", url)),
            );
            html
        } else {
            full_html
        };
        write_output_file(out, full_html.as_bytes())?;
        println!(
            "✅ HTML出力完了: {} ({:.1} KB, mode={}, theme={})",
            out.display(),
            full_html.len() as f64 / 1024.0,
            mode,
            resolved_id
        );
    }
    for warning in &warnings {
        eprintln!("⚠️  {}: {}", input_path.display(), warning);
    }
    if args.strict && !warnings.is_empty() {
        return Err(format!("警告が {} 件あります（--strict）", warnings.len()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<CliArgs, clap::Error> {
        CliArgs::try_parse_from(std::iter::once("lectern --cli").chain(args.iter().copied()))
    }

    #[test]
    fn legacy_single_file_invocation_still_works() {
        let a = parse(&["in.md", "--mode", "slide", "--output", "out.pdf"]).unwrap();
        assert_eq!(a.mode, Some(Mode::Slide));
        assert_eq!(a.output_paths().unwrap(), vec![PathBuf::from("out.pdf")]);

        let a = parse(&["dir/in.md"]).unwrap();
        assert_eq!(a.mode, None, "falls back to frontmatter, then document");
        assert_eq!(
            a.output_paths().unwrap(),
            vec![PathBuf::from("dir/in.html")]
        );
    }

    #[test]
    fn batch_conversion_uses_out_dir_and_format() {
        let a = parse(&[
            "a/w1.md",
            "b/w2.md",
            "--format",
            "pdf",
            "--out-dir",
            "exports",
        ])
        .unwrap();
        assert_eq!(
            a.output_paths().unwrap(),
            vec![
                PathBuf::from("exports/w1.pdf"),
                PathBuf::from("exports/w2.pdf")
            ]
        );

        let a = parse(&["a/w1.md", "b/w2.md"]).unwrap();
        assert_eq!(
            a.output_paths().unwrap(),
            vec![PathBuf::from("a/w1.html"), PathBuf::from("b/w2.html")]
        );
    }

    #[test]
    fn outputs_never_overwrite_inputs_or_each_other() {
        let tmp = std::env::temp_dir().join(format!("lectern_cli_out_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        for dir in ["a", "b"] {
            std::fs::create_dir_all(tmp.join(dir)).unwrap();
            std::fs::write(tmp.join(dir).join("w1.md"), "# x").unwrap();
        }
        let path = |p: &str| tmp.join(p).to_string_lossy().to_string();
        let outputs = |args: &[&str]| parse(args).unwrap().output_paths();

        std::fs::write(tmp.join("page.html"), "# x").unwrap();
        let err = outputs(&[&path("page.html"), "-o", &path("a/../page.html")]).unwrap_err();
        assert!(err.contains("入力ファイルと同じ"), "{err}");
        assert!(outputs(&[&path("page.html")]).is_err());
        assert!(outputs(&[&path("a/w1.md"), "-o", "x.md"]).is_err());
        assert!(outputs(&[&path("a/w1.md"), "-o", "noext"]).is_err());

        let both = [path("a/w1.md"), path("b/w1.md")];
        let err = outputs(&[&both[0], &both[1], "--out-dir", &path("out")]).unwrap_err();
        assert!(err.contains("出力先が同じ"), "{err}");
        assert!(outputs(&[&both[0], &both[1]]).is_ok());
        assert!(
            outputs(&[&both[0], &both[0]]).is_ok(),
            "the same input twice"
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn themes_are_found_in_parent_folders_and_unknown_ones_reported() {
        let tmp = std::env::temp_dir().join(format!("lectern_cli_theme_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("themes")).unwrap();
        std::fs::create_dir_all(tmp.join("lectures/week1")).unwrap();
        std::fs::write(tmp.join("themes/univ.css"), "h1 { color: navy }").unwrap();
        let input = tmp.join("lectures/week1/1.md");
        let resolve =
            |args: &[&str], declared| resolve_cli_theme(&input, declared, &parse(args).unwrap());

        let (id, css, warning) = resolve(&["1.md"], Some("univ")).unwrap();
        assert_eq!((id.as_str(), warning), ("univ", None));
        assert!(css.contains("navy"));
        assert_eq!(resolve(&["1.md", "-t", "univ"], None).unwrap().0, "univ");
        assert_eq!(resolve(&["1.md"], None).unwrap().0, "handout");
        assert!(resolve(&["1.md", "-t", "acadmic"], None).is_err());
        assert!(resolve(&["1.md", "-t", "none.css"], None).is_err());
        let (id, _, warning) = resolve(&["1.md"], Some("acadmic")).unwrap();
        assert_eq!(id, "handout");
        assert!(warning.unwrap().contains("acadmic"));
        let other = tmp.join("lectures").to_string_lossy().to_string();
        assert!(resolve(&["1.md", "-t", "univ", "-w", &other], None).is_err());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn invalid_arguments_are_rejected() {
        assert!(parse(&[]).is_err(), "input is required");
        assert!(
            parse(&["in.md", "--mode", "poster"]).is_err(),
            "unknown mode"
        );
        assert!(parse(&["in.md", "--bogus"]).is_err(), "unknown flag");
        assert!(parse(&["in.md", "-o", "x.html", "--out-dir", "d"]).is_err());
        let multi = parse(&["a.md", "b.md", "-o", "x.html"]).unwrap();
        assert!(
            multi.output_paths().is_err(),
            "--output with several inputs"
        );
    }
}
