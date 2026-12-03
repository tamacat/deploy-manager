//! クラウドの認証と最小の API クライアント（docs/design.md 9.1、docs/adr/0004）。
//!
//! SDK は使わず、必要な API だけを [`dm_http`] で呼ぶ。長期のアクセスキーは原則使わない。

pub mod aws;
pub mod azure;
pub mod crypto;
pub mod keystore;
pub mod registry;
pub mod sigv4;

use dm_core::{Error, Result};
use std::path::{Path, PathBuf};

/// 人への通知（デバイス認可のコードの表示など）。
pub type Notify<'a> = &'a dyn Fn(&str);

pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from)
}

pub(crate) fn poll_interval(secs: u64) {
    std::thread::sleep(std::time::Duration::from_secs(secs));
}

/// 資格情報のキャッシュを書く（Unix では所有者だけが読めるようにする。Windows はユーザープロファイルの ACL に従う）。
pub(crate) fn write_private(path: &Path, data: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| Error::io_at(parent, e))?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, data).map_err(|e| Error::io_at(&tmp, e))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600)).map_err(|e| Error::io_at(&tmp, e))?;
    }
    std::fs::rename(&tmp, path).map_err(|e| Error::io_at(path, e))
}
