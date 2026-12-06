// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use lectern_lib::converter::{build_standalone_html_with_base_dir, compile_lecture_markdown};
use lectern_lib::fs_ops::{read_file_utf8, write_file_utf8};
use lectern_lib::pdf::render_html_to_pdf;
use lectern_lib::themes::{resolve_theme_css, resolve_theme_css_allowing_path};
use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().collect();

    // CLI Mode: `cargo run -- --cli <input.md> [--mode document|slide] [--theme <id_or_css_path>] [--output <out.html|out.pdf>]`
    if let Some(cli_idx) = args.iter().position(|a| a == "--cli") {
        if let Err(e) = run_cli(&args[cli_idx + 1..]) {
            eprintln!("CLI Error: {}", e);
            std::process::exit(1);
        }
        return;
    }

    // Default: Launch Tauri GUI Application
    lectern_lib::run()
}

fn run_cli(cli_args: &[String]) -> Result<(), String> {
    if cli_args.is_empty() {
        return Err(
            "使用法: --cli <input.md> [--mode document|slide] [--theme <theme_id_or_css>] [--output <out.html|out.pdf>]"
                .to_string(),
        );
    }

    let input_path = PathBuf::from(&cli_args[0]);
    let mut mode = "document".to_string();
    let mut cli_theme: Option<String> = None;
    let mut output_path: Option<PathBuf> = None;

    let mut i = 1;
    while i < cli_args.len() {
        match cli_args[i].as_str() {
            "--mode" | "-m" => {
                if i + 1 < cli_args.len() {
                    mode = cli_args[i + 1].clone();
                    i += 2;
                } else {
                    return Err(
                        "--mode の後に document または slide を指定してください".to_string()
                    );
                }
            }
            "--theme" | "-t" => {
                if i + 1 < cli_args.len() {
                    cli_theme = Some(cli_args[i + 1].clone());
                    i += 2;
                } else {
                    return Err(
                        "--theme の後にテーマ名または .css ファイルパスを指定してください"
                            .to_string(),
                    );
                }
            }
            "--output" | "-o" => {
                if i + 1 < cli_args.len() {
                    output_path = Some(PathBuf::from(&cli_args[i + 1]));
                    i += 2;
                } else {
                    return Err("--output の後に出力ファイルパスを指定してください".to_string());
                }
            }
            _ => {
                i += 1;
            }
        }
    }

    let md = read_file_utf8(&input_path)?;
    let compiled = compile_lecture_markdown(&md, &mode);
    let ws_dir = input_path.parent();
    // ファイルパス指定は明示的な --theme のみ許可（フロントマターの theme: はテーマ ID として扱う）
    let (resolved_id, resolved_css) = match cli_theme.as_deref() {
        Some(theme) => resolve_theme_css_allowing_path(ws_dir, Some(theme), None),
        None => resolve_theme_css(ws_dir, compiled.theme.as_deref(), None),
    };

    let full_html = build_standalone_html_with_base_dir(
        &md,
        None,
        &mode,
        Some(&resolved_id),
        Some(&resolved_css),
        ws_dir,
    );

    let out = output_path.unwrap_or_else(|| {
        let mut p = input_path.clone();
        p.set_extension("html");
        p
    });

    let is_pdf = out
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("pdf"))
        .unwrap_or(false);

    if is_pdf {
        let bytes = render_html_to_pdf(&full_html, &out)?;
        println!(
            "✅ PDF出力完了: {} ({:.1} KB, mode={}, theme={})",
            out.display(),
            bytes as f64 / 1024.0,
            mode,
            resolved_id
        );
    } else {
        write_file_utf8(&out, &full_html)?;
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
