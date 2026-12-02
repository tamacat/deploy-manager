//! プロセスをまたぐ排他ロック（監査ログ・台帳の追記を直列にする）。
//!
//! 追記は「最終行を読んでハッシュをつなぐ → 1 行足す」なので、GUI・CLI・MCP が同時に追記すると
//! チェーンが切れたり行が混ざったりする。ロック用のファイルを別に作り、それを OS のロックで排他する
//! （データのファイル自体はロックしないので、読み取りは止めない）。

use crate::{Error, Result};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};

/// ロックを持っている間だけ有効。drop で解放する。
#[derive(Debug)]
pub struct Guard {
    _file: File,
}

/// `lock_file` を作って排他ロックを取る（取れるまで待つ）。
pub fn exclusive(lock_file: &Path) -> Result<Guard> {
    if let Some(parent) = lock_file.parent() {
        fs::create_dir_all(parent).map_err(|e| Error::io_at(parent, e))?;
    }
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(lock_file)
        .map_err(|e| Error::io_at(lock_file, e))?;
    file.lock().map_err(|e| Error::io_at(lock_file, e))?;
    Ok(Guard { _file: file })
}

/// データのファイルの隣に置くロックファイル（`<name>.lock`）。
pub fn beside(path: &Path) -> PathBuf {
    let mut name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(".lock");
    path.with_file_name(name)
}

/// 一時ディレクトリに置くロックファイル（git の作業コピーの中にファイルを増やしたくないとき）。
/// 同じファイルには同じロックファイルを使うよう、絶対パスのハッシュで名前を付ける。
pub fn in_temp(path: &Path) -> PathBuf {
    let abs = fs::canonicalize(path.parent().unwrap_or(Path::new(".")))
        .map(|p| p.join(path.file_name().unwrap_or_default()))
        .unwrap_or_else(|_| path.to_path_buf());
    let digest = Sha256::digest(abs.to_string_lossy().to_lowercase().as_bytes());
    let hex: String = digest.iter().take(12).map(|b| format!("{b:02x}")).collect();
    std::env::temp_dir().join("deploy-manager").join(format!("{hex}.lock"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};

    #[test]
    fn serializes_threads() {
        let dir = std::env::temp_dir().join(format!("dm-lock-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let data = dir.join("count.txt");
        fs::write(&data, "0").unwrap();
        let barrier = Arc::new(Barrier::new(8));
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let (data, barrier) = (data.clone(), Arc::clone(&barrier));
                std::thread::spawn(move || {
                    barrier.wait();
                    for _ in 0..20 {
                        let _g = exclusive(&beside(&data)).unwrap();
                        let n: u32 = fs::read_to_string(&data).unwrap().parse().unwrap();
                        fs::write(&data, (n + 1).to_string()).unwrap();
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        assert_eq!(fs::read_to_string(&data).unwrap(), "160");
        assert_eq!(beside(&data).file_name().unwrap(), "count.txt.lock");
        assert_eq!(in_temp(&data), in_temp(&dir.join(".").join("count.txt")));
        fs::remove_dir_all(&dir).ok();
    }
}
