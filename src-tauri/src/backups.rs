//! 未保存の変更のバックアップ。アプリのデータフォルダに、文書ごとに 1 ファイルで保存する。
//! 中身の JSON の形式はフロントエンド（`src/session-store.ts`）が決める。

use crate::fs_ops::write_file_utf8;
use std::fs;
use std::path::{Path, PathBuf};

/// 文書の識別子（パスまたは `untitled:N`）からファイル名を決める（FNV-1a）
fn backup_file(dir: &Path, key: &str) -> PathBuf {
    let hash = key.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    dir.join(format!("{hash:016x}.json"))
}

pub fn write_backup(dir: &Path, key: &str, json: &str) -> Result<(), String> {
    write_file_utf8(&backup_file(dir, key), json)
}

pub fn remove_backup(dir: &Path, key: &str) -> Result<(), String> {
    match fs::remove_file(backup_file(dir, key)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("バックアップを削除できませんでした: {e}"))
        }
        _ => Ok(()),
    }
}

/// 保存されているバックアップをすべて読む。読めないファイルは飛ばす
pub fn list_backups(dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .filter_map(|p| fs::read_to_string(p).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backups_round_trip_per_document() {
        let dir = std::env::temp_dir().join(format!("lectern_backups_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert!(list_backups(&dir).is_empty());

        write_backup(&dir, "/w/a.md", "A1").unwrap();
        write_backup(&dir, "/w/a.md", "A2").unwrap();
        write_backup(&dir, "untitled:1", "U").unwrap();
        let mut all = list_backups(&dir);
        all.sort();
        assert_eq!(all, ["A2", "U"]);

        remove_backup(&dir, "/w/a.md").unwrap();
        remove_backup(&dir, "/w/a.md").unwrap();
        assert_eq!(list_backups(&dir), ["U"]);
        let _ = fs::remove_dir_all(&dir);
    }
}
