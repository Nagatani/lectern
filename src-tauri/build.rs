use base64::Engine;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    generate_inlined_katex_css();
    copy_client_render_scripts();
    tauri_build::build()
}

/// CLI 出力（GUI で描画済みの HTML が無い場合）にインライン埋め込みする KaTeX / Mermaid の JS を OUT_DIR に用意する。
/// `node_modules` が無い環境でもビルドは通るよう、見つからなければ空ファイルを書き出す（その場合は埋め込みをスキップ）。
fn copy_client_render_scripts() {
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| ".".into()));
    let node_modules = manifest_dir
        .parent()
        .map(|p| p.join("node_modules"))
        .unwrap_or_else(|| PathBuf::from("../node_modules"));

    for (src_rel, out_name) in [
        ("katex/dist/katex.min.js", "katex.min.js"),
        ("mermaid/dist/mermaid.min.js", "mermaid.min.js"),
    ] {
        let src = node_modules.join(src_rel);
        println!("cargo:rerun-if-changed={}", src.display());
        let content = fs::read_to_string(&src).unwrap_or_default();
        // `</script` が含まれていても <script> 要素を途中で閉じないようにする
        let safe = content.replace("</script", "<\\/script");
        let _ = fs::write(out_dir.join(out_name), safe);
    }
    bundle_mermaid_math(&node_modules, &out_dir);
}

/// Mermaid の数式プラグイン（ES モジュールのみ配布）を単体の `<script>` 用にまとめ、OUT_DIR に用意する。
/// まとめられない場合は空ファイルにする（図の中の数式だけが TeX のまま表示される）。
fn bundle_mermaid_math(node_modules: &Path, out_dir: &Path) {
    let package = node_modules.join("@mermaid-js/plugin-math/package.json");
    let out = out_dir.join("mermaid-math.js");
    println!("cargo:rerun-if-changed={}", package.display());
    println!("cargo:rerun-if-changed=../scripts/bundle-mermaid-math.mjs");
    let _ = fs::write(&out, "");
    if !package.exists() {
        return;
    }
    let result = Command::new("node")
        .arg("../scripts/bundle-mermaid-math.mjs")
        .arg(out_dir)
        .output();
    match result {
        Ok(output) if output.status.success() => {
            let content = fs::read_to_string(&out).unwrap_or_default();
            let _ = fs::write(&out, content.replace("</script", "<\\/script"));
        }
        Ok(output) => {
            let _ = fs::write(&out, "");
            let message = String::from_utf8_lossy(&output.stderr).replace('\n', " ");
            println!("cargo:warning=Mermaid 数式プラグインをまとめられませんでした: {message}");
        }
        Err(e) => println!("cargo:warning=node を実行できませんでした: {e}"),
    }
}

fn generate_inlined_katex_css() {
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let out_css_path = out_dir.join("katex_standalone.css");

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| ".".into()));
    let katex_dir = manifest_dir
        .parent()
        .map(|p| p.join("node_modules/katex/dist"))
        .unwrap_or_else(|| PathBuf::from("../node_modules/katex/dist"));

    let css_path = katex_dir.join("katex.min.css");
    let fonts_dir = katex_dir.join("fonts");

    println!("cargo:rerun-if-changed={}", css_path.display());

    let Ok(mut css) = fs::read_to_string(&css_path) else {
        let _ = fs::write(&out_css_path, "/* KaTeX CSS fallback */");
        return;
    };

    // Replace every `url(fonts/<FontName>.woff2) format("woff2"),url(fonts/<FontName>.woff) format("woff"),url(fonts/<FontName>.ttf) format("truetype")`
    // with `url(data:font/woff2;base64,<BASE64>) format("woff2")` so exported HTML is 100% self-contained with zero external font requests.
    if let Ok(entries) = fs::read_dir(&fonts_dir) {
        let engine = base64::engine::general_purpose::STANDARD;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("woff2") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let Ok(bytes) = fs::read(&path) else {
                continue;
            };
            let b64 = engine.encode(&bytes);

            let pattern_full = format!(
                r#"url(fonts/{stem}.woff2) format("woff2"),url(fonts/{stem}.woff) format("woff"),url(fonts/{stem}.ttf) format("truetype")"#,
                stem = stem
            );
            let replacement = format!(r#"url("data:font/woff2;base64,{}") format("woff2")"#, b64);

            if css.contains(&pattern_full) {
                css = css.replace(&pattern_full, &replacement);
            } else {
                let pattern_woff2 = format!("url(fonts/{}.woff2)", stem);
                let rep_woff2 = format!(r#"url("data:font/woff2;base64,{}")"#, b64);
                css = css.replace(&pattern_woff2, &rep_woff2);
            }
        }
    }

    let _ = fs::write(&out_css_path, css);
}
