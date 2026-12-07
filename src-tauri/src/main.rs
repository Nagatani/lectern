// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use clap::{Parser, ValueEnum};
use lectern_lib::converter::{
    build_standalone_html_with_base_dir, compile_lecture_markdown, frontmatter_mode,
};
use lectern_lib::embed::embed_remote_resources;
use lectern_lib::fs_ops::{read_file_utf8, write_file_utf8};
use lectern_lib::pdf::render_html_to_pdf;
use lectern_lib::themes::{resolve_theme_css, resolve_theme_css_allowing_path};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();

    // CLI Mode: `lectern --cli <input.md>... [options]`（`--cli` 以降を CLI 引数として解釈する）
    if let Some(cli_idx) = args.iter().position(|a| a == "--cli") {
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

    /// 出力ファイル（入力が 1 つのときのみ）。拡張子 .pdf なら PDF、それ以外は HTML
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
            return Ok(vec![output.clone()]);
        }

        Ok(self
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
            .collect())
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
    let compiled = compile_lecture_markdown(&md, mode);
    let ws_dir = input_path.parent();
    // ファイルパス指定は明示的な --theme のみ許可（フロントマターの theme: はテーマ ID として扱う）
    let (resolved_id, resolved_css) = match args.theme.as_deref() {
        Some(theme) => resolve_theme_css_allowing_path(ws_dir, Some(theme), None),
        None => resolve_theme_css(ws_dir, compiled.theme.as_deref(), None),
    };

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
            for url in &failed {
                eprintln!("⚠️  埋め込めなかった画像・フォント: {}", url);
            }
            html
        } else {
            full_html
        };
        write_file_utf8(out, &full_html)?;
        println!(
            "✅ HTML出力完了: {} ({:.1} KB, mode={}, theme={})",
            out.display(),
            full_html.len() as f64 / 1024.0,
            mode,
            resolved_id
        );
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
