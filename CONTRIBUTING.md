# 開発への参加

不具合の報告や機能の提案は [Issues](https://github.com/Nagatani/lectern/issues) へお願いします。脆弱性は [SECURITY.md](SECURITY.md) の手順で非公開に報告してください。

## 準備

Node.js 22、Rust stable、[Tauri v2 の前提パッケージ](https://v2.tauri.app/start/prerequisites/)が必要です。

```bash
npm ci
npm run tauri dev
```

## 変更を送る前の確認

CI と同じ内容です。Rust の確認は `npm ci` と `npm run build` の後に実行してください。

```bash
npm test
npm run build
cargo fmt --manifest-path src-tauri/Cargo.toml --check
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path src-tauri/Cargo.toml
```

コミットメッセージは `feat(editor): ...`、`fix(theme): ...`、`docs(manual): ...` の形式にそろえています。リリースノートはコミットの件名から自動生成されるため、件名だけで変更内容が伝わるように書いてください。
