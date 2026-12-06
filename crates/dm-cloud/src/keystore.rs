//! 資格情報の保存先（docs/design.md 9.1、docs/adr/0010）。
//!
//! 長期の資格情報（Entra ID のリフレッシュトークンなど）は OS のキーストアに置く。
//! - Windows: 資格情報マネージャー（汎用資格情報。この PC のこのユーザーだけ）
//! - Linux: Secret Service（libsecret の `secret-tool` を子プロセスで呼ぶ。値は標準入力で渡す）
//! - それ以外、または OS のキーストアが使えないとき: 所有者だけが読めるファイル（`write_private`）
//!
//! 名前は `deploy-manager:<account>`。値はログ・エラーメッセージに出さない。

use dm_core::{Error, Result};
use std::path::{Path, PathBuf};

const SERVICE: &str = "deploy-manager";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Backend {
    Os,
    File,
}

#[derive(Debug, Clone)]
pub struct Keystore {
    backend: Backend,
    /// ファイルに置くときのディレクトリ（OS のキーストアが使えないときもここ）
    dir: PathBuf,
}

impl Keystore {
    /// OS のキーストアを使う（使えなければ `dir` のファイル）。
    pub fn system(dir: &Path) -> Keystore {
        Keystore { backend: if os::AVAILABLE { Backend::Os } else { Backend::File }, dir: dir.to_path_buf() }
    }

    /// ファイルだけを使う（テスト、または OS のキーストアを使わない設定）。
    pub fn file(dir: &Path) -> Keystore {
        Keystore { backend: Backend::File, dir: dir.to_path_buf() }
    }

    fn path(&self, account: &str) -> PathBuf {
        self.dir.join(format!("{}.secret", safe(account)))
    }

    /// 値を読む。OS のキーストア → ファイルの順に探す（以前の版がファイルに置いたものも読める）。
    pub fn get(&self, account: &str) -> Result<Option<String>> {
        if self.backend == Backend::Os
            && let Some(v) = os::get(account)?
        {
            return Ok(Some(v));
        }
        let p = self.path(account);
        match std::fs::read_to_string(&p) {
            Ok(v) => Ok(Some(v)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(Error::io_at(&p, e)),
        }
    }

    /// 値を保存し、保存先（`os` / `file`）を返す。OS のキーストアに書けなければファイルに置く。
    pub fn set(&self, account: &str, value: &str) -> Result<&'static str> {
        if self.backend == Backend::Os && os::set(account, value).is_ok() {
            // 以前ファイルに置いた値は消す
            let _ = std::fs::remove_file(self.path(account));
            return Ok(os::NAME);
        }
        crate::write_private(&self.path(account), value.as_bytes())?;
        Ok("file")
    }

    /// 値を消す。消したものがあれば true。
    pub fn delete(&self, account: &str) -> Result<bool> {
        let mut removed = false;
        if self.backend == Backend::Os {
            removed |= os::delete(account)?;
        }
        let p = self.path(account);
        if p.is_file() {
            std::fs::remove_file(&p).map_err(|e| Error::io_at(&p, e))?;
            removed = true;
        }
        Ok(removed)
    }

    /// 保存先の名前（状態の表示用）。
    pub fn kind(&self) -> &'static str {
        if self.backend == Backend::Os { os::NAME } else { "file" }
    }
}

fn safe(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect()
}

fn target(account: &str) -> String {
    format!("{SERVICE}:{account}")
}

#[cfg(windows)]
mod os {
    //! Windows の資格情報マネージャー（CredWriteW / CredReadW / CredDeleteW）。
    use super::target;
    use dm_core::{Error, Result};
    use windows_sys::Win32::Foundation::ERROR_NOT_FOUND;
    use windows_sys::Win32::Security::Credentials::{
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW, CredWriteW,
    };

    pub const AVAILABLE: bool = true;
    pub const NAME: &str = "windows-credential-manager";
    /// 資格情報マネージャーの値の上限（CRED_MAX_CREDENTIAL_BLOB_SIZE）
    const MAX_BLOB: usize = 5 * 512;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn last_error(what: &str) -> Error {
        Error::io(dm_core::tr!(
            "資格情報マネージャー（{what}）: {}",
            "Credential Manager ({what}): {}",
            std::io::Error::last_os_error()
        ))
    }

    pub fn set(account: &str, value: &str) -> Result<()> {
        if value.len() > MAX_BLOB {
            return Err(Error::invalid(
                dm_core::text!(
                    "値が資格情報マネージャーの上限（2560 バイト）を超えています",
                    "The value exceeds the Credential Manager limit (2560 bytes)"
                )
                .get(),
            ));
        }
        let mut name = wide(&target(account));
        let mut user = wide(super::SERVICE);
        let mut blob = value.as_bytes().to_vec();
        // SAFETY: CREDENTIALW は C の構造体で、ゼロ初期化が有効な値。ポインタは呼び出しの間だけ有効なバッファを指す
        let ok = unsafe {
            let mut c: CREDENTIALW = std::mem::zeroed();
            c.Type = CRED_TYPE_GENERIC;
            c.TargetName = name.as_mut_ptr();
            c.UserName = user.as_mut_ptr();
            c.CredentialBlobSize = blob.len() as u32;
            c.CredentialBlob = blob.as_mut_ptr();
            c.Persist = CRED_PERSIST_LOCAL_MACHINE;
            CredWriteW(&c, 0)
        };
        if ok == 0 { Err(last_error(dm_core::text!("保存", "write").get())) } else { Ok(()) }
    }

    pub fn get(account: &str) -> Result<Option<String>> {
        let name = wide(&target(account));
        let mut p: *mut CREDENTIALW = std::ptr::null_mut();
        // SAFETY: 成功時は CredReadW が確保した構造体を返し、CredFree で解放する
        unsafe {
            if CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut p) == 0 {
                if std::io::Error::last_os_error().raw_os_error() == Some(ERROR_NOT_FOUND as i32) {
                    return Ok(None);
                }
                return Err(last_error(dm_core::text!("読み取り", "read").get()));
            }
            let c = &*p;
            let bytes = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize).to_vec();
            CredFree(p as *const _);
            String::from_utf8(bytes).map(Some).map_err(|_| {
                Error::invalid(
                    dm_core::text!(
                        "資格情報マネージャーの値が UTF-8 ではありません",
                        "The Credential Manager value is not UTF-8"
                    )
                    .get(),
                )
            })
        }
    }

    pub fn delete(account: &str) -> Result<bool> {
        let name = wide(&target(account));
        // SAFETY: name は NUL 終端の UTF-16
        if unsafe { CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
            if std::io::Error::last_os_error().raw_os_error() == Some(ERROR_NOT_FOUND as i32) {
                return Ok(false);
            }
            return Err(last_error(dm_core::text!("削除", "delete").get()));
        }
        Ok(true)
    }
}

#[cfg(target_os = "linux")]
mod os {
    pub const AVAILABLE: bool = true;
    pub const NAME: &str = "secret-service";
    pub use super::secret_tool::{delete, get, set};
}

#[cfg(not(any(windows, target_os = "linux")))]
mod os {
    //! macOS などは未対応（ファイルに置く）。docs/adr/0010
    use dm_core::Result;
    pub const AVAILABLE: bool = false;
    pub const NAME: &str = "file";
    pub fn set(_: &str, _: &str) -> Result<()> {
        Err(dm_core::Error::invalid(
            dm_core::text!("OS のキーストアは未対応です", "The OS keystore is not supported").get(),
        ))
    }
    pub fn get(_: &str) -> Result<Option<String>> {
        Ok(None)
    }
    pub fn delete(_: &str) -> Result<bool> {
        Ok(false)
    }
}

/// libsecret の `secret-tool`（Linux）。どのプラットフォームでもビルドできるよう、選ぶのは `os` の側で行う。
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod secret_tool {
    use super::{SERVICE, target};
    use dm_core::{Error, Result};
    use std::io::Write;
    use std::process::{Command, Stdio};

    pub(super) fn attrs(account: &str) -> [&str; 4] {
        ["service", SERVICE, "account", account]
    }

    fn command() -> Command {
        let mut c = Command::new("secret-tool");
        c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        c
    }

    fn spawn_error(e: std::io::Error) -> Error {
        Error::tool(dm_core::tr!(
            "secret-tool を実行できません（libsecret-tools が必要です）: {e}",
            "Cannot run secret-tool (libsecret-tools is required): {e}"
        ))
    }

    pub fn set(account: &str, value: &str) -> Result<()> {
        let label = format!("--label={}", target(account));
        let mut child = command().arg("store").arg(&label).args(attrs(account)).spawn().map_err(spawn_error)?;
        // 値はコマンドラインに載せず、標準入力で渡す
        child
            .stdin
            .take()
            .ok_or_else(|| {
                Error::tool(
                    dm_core::text!(
                        "secret-tool の標準入力を開けません",
                        "Cannot open the standard input of secret-tool"
                    )
                    .get(),
                )
            })?
            .write_all(value.as_bytes())
            .map_err(|e| Error::tool(format!("secret-tool: {e}")))?;
        let out = child.wait_with_output().map_err(spawn_error)?;
        if out.status.success() {
            Ok(())
        } else {
            Err(Error::tool(format!("secret-tool store: {}", String::from_utf8_lossy(&out.stderr).trim())))
        }
    }

    pub fn get(account: &str) -> Result<Option<String>> {
        let out = command().arg("lookup").args(attrs(account)).stdin(Stdio::null()).output().map_err(spawn_error)?;
        if !out.status.success() || out.stdout.is_empty() {
            return Ok(None); // 見つからない（または Secret Service が動いていない）
        }
        let s = String::from_utf8(out.stdout).map_err(|_| {
            Error::invalid(
                dm_core::text!("secret-tool の値が UTF-8 ではありません", "The secret-tool value is not UTF-8").get(),
            )
        })?;
        Ok(Some(s.trim_end_matches('\n').to_string()))
    }

    pub fn delete(account: &str) -> Result<bool> {
        let had = get(account)?.is_some();
        let out = command().arg("clear").args(attrs(account)).stdin(Stdio::null()).output().map_err(spawn_error)?;
        Ok(had && out.status.success())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("dm-keystore-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn file_backend() {
        let d = dir("file");
        let k = Keystore::file(&d);
        assert_eq!(k.get("entra:t:c").unwrap(), None);
        assert_eq!(k.set("entra:t:c", "rt-1").unwrap(), "file");
        assert_eq!(k.get("entra:t:c").unwrap().as_deref(), Some("rt-1"));
        assert!(d.join("entra_t_c.secret").is_file());
        assert!(k.delete("entra:t:c").unwrap());
        assert!(!k.delete("entra:t:c").unwrap());
        assert_eq!(k.kind(), "file");
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn secret_tool_args_keep_value_off_the_command_line() {
        assert_eq!(secret_tool::attrs("entra:t:c"), ["service", "deploy-manager", "account", "entra:t:c"]);
    }

    /// 実際の資格情報マネージャーに一時的な値を書いて消す（Windows のみ）。
    #[cfg(windows)]
    #[test]
    fn windows_credential_manager() {
        let d = dir("win");
        let k = Keystore::system(&d);
        let account = format!("test:{}", std::process::id());
        assert_eq!(k.kind(), "windows-credential-manager");
        // 以前の版がファイルに置いた値も読め、OS へ保存し直すとファイルは消える
        Keystore::file(&d).set(&account, "old").unwrap();
        assert_eq!(k.get(&account).unwrap().as_deref(), Some("old"));
        assert_eq!(k.set(&account, "rt-あ").unwrap(), "windows-credential-manager");
        assert!(!k.path(&account).exists());
        assert_eq!(k.get(&account).unwrap().as_deref(), Some("rt-あ"));
        assert!(k.delete(&account).unwrap());
        assert_eq!(k.get(&account).unwrap(), None);
        // 上限を超える値はファイルに置く
        assert_eq!(k.set(&account, &"x".repeat(3000)).unwrap(), "file");
        assert!(k.delete(&account).unwrap());
        std::fs::remove_dir_all(&d).ok();
    }
}
