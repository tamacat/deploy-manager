//! 外部ツールの子プロセス実行（docs/adr/0002-external-tools-as-subprocess.md）。
//!
//! - 実行ファイルを解決し、SHA-256 が指定されていれば検証する（違えば実行しない）
//! - 環境変数は空にしてから、許可したものだけを渡す
//! - 標準出力・標準エラーを並行して読み、タイムアウトしたら終了させる

use dm_core::id::sha256_hex;
use dm_core::workspace::ToolDef;
use dm_core::{Error, Result};
use serde::Serialize;
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// 子プロセスへ常に渡す環境変数（OS の動作・一時ディレクトリ・プロキシ）。
const BASE_ENV: &[&str] = &[
    "PATH",
    "PATHEXT",
    "SYSTEMROOT",
    "SystemRoot",
    "WINDIR",
    "COMSPEC",
    "TEMP",
    "TMP",
    "TMPDIR",
    "HOME",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "PROGRAMDATA",
    "LANG",
    "LC_ALL",
    "HTTPS_PROXY",
    "HTTP_PROXY",
    "NO_PROXY",
    "https_proxy",
    "http_proxy",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
];

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(600);

/// 実行するツール。
#[derive(Debug, Clone)]
pub struct Tool {
    pub name: String,
    pub program: PathBuf,
    pub sha256: Option<String>,
    pub timeout: Duration,
    /// [`BASE_ENV`] に加えて渡す環境変数の名前
    pub extra_env: Vec<String>,
    /// 値を指定して設定する環境変数
    pub set_env: Vec<(String, String)>,
}

impl Tool {
    /// ワークスペースの設定（無ければ名前で PATH から探す）からツールを作る。
    pub fn from_def(name: &str, def: Option<&ToolDef>, base_dir: &Path) -> Tool {
        let (program, sha256, timeout) = match def {
            Some(d) => {
                let p = Path::new(&d.path);
                let program =
                    if p.components().count() > 1 && !p.is_absolute() { base_dir.join(p) } else { p.to_path_buf() };
                (program, d.sha256.clone(), d.timeout_secs.map(Duration::from_secs).unwrap_or(DEFAULT_TIMEOUT))
            }
            None => (PathBuf::from(name), None, DEFAULT_TIMEOUT),
        };
        Tool { name: name.to_string(), program, sha256, timeout, extra_env: Vec::new(), set_env: Vec::new() }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Tool {
        self.timeout = timeout;
        self
    }

    /// 実行ファイルの場所を解決する（名前だけなら PATH から）。
    pub fn resolve(&self) -> Result<PathBuf> {
        if self.program.components().count() > 1 || self.program.is_absolute() {
            return if self.program.is_file() {
                Ok(self.program.clone())
            } else {
                Err(Error::not_found(dm_core::tr!(
                    "{}: {} が見つかりません",
                    "{}: {} not found",
                    self.name,
                    self.program.display()
                )))
            };
        }
        which(&self.program.to_string_lossy()).ok_or_else(|| {
            Error::not_found(dm_core::tr!(
                "{} が見つかりません（PATH に置くか、workspace.toml の [tools.{}] path で指定してください）",
                "{} not found (put it on PATH, or set path in [tools.{}] of workspace.toml)",
                self.program.display(),
                self.name
            ))
        })
    }

    /// 実行ファイルのチェックサムを検証する。指定が無ければ `Ok(false)`（未検証）。
    pub fn verify(&self, resolved: &Path) -> Result<bool> {
        let Some(expected) = &self.sha256 else { return Ok(false) };
        let bytes = std::fs::read(resolved).map_err(|e| Error::io_at(resolved, e))?;
        let actual = sha256_hex(&bytes);
        if !actual.eq_ignore_ascii_case(expected.trim()) {
            return Err(Error::denied(dm_core::tr!(
                "{}: チェックサムが一致しないため実行しません（期待 {expected}、実際 {actual}）",
                "{}: not running because the checksum does not match (expected {expected}, actual {actual})",
                resolved.display()
            )));
        }
        Ok(true)
    }
}

/// 実行結果。
#[derive(Serialize, Debug, Clone)]
pub struct Output {
    pub program: String,
    /// チェックサムを検証したか
    pub verified: bool,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub duration_ms: u64,
}

impl Output {
    pub fn success(&self) -> bool {
        self.exit_code == Some(0)
    }
}

/// ツールを実行する。
pub fn run(tool: &Tool, args: &[OsString], cwd: Option<&Path>) -> Result<Output> {
    run_inner(tool, args, cwd, None)
}

/// [`run`] と同じ。標準出力を読みながら `log` にも書く（長く動くツールの進み具合を、別の操作から読めるようにする）。
pub fn run_logged(tool: &Tool, args: &[OsString], cwd: Option<&Path>, log: &Path) -> Result<Output> {
    run_inner(tool, args, cwd, Some(log))
}

fn run_inner(tool: &Tool, args: &[OsString], cwd: Option<&Path>, log: Option<&Path>) -> Result<Output> {
    let program = tool.resolve()?;
    let verified = tool.verify(&program)?;

    let mut cmd = Command::new(&program);
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).env_clear();
    for name in BASE_ENV.iter().copied().chain(tool.extra_env.iter().map(String::as_str)) {
        if let Some(v) = std::env::var_os(name) {
            cmd.env(name, v);
        }
    }
    for (k, v) in &tool.set_env {
        cmd.env(k, v);
    }
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }

    let start = Instant::now();
    let mut child = cmd.spawn().map_err(|e| {
        Error::tool(dm_core::tr!("{} を起動できません: {e}", "Cannot start {}: {e}", program.display()))
    })?;
    let mut out_pipe = child.stdout.take().expect("piped stdout");
    let mut err_pipe = child.stderr.take().expect("piped stderr");
    let mut log_file = match log {
        Some(path) => Some(std::fs::File::create(path).map_err(|e| Error::io_at(path, e))?),
        None => None,
    };
    let out_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            match out_pipe.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(f) = log_file.as_mut() {
                        let _ = std::io::Write::write_all(f, &chunk[..n]);
                        let _ = std::io::Write::flush(f);
                    }
                }
            }
        }
        buf
    });
    let err_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = err_pipe.read_to_end(&mut buf);
        buf
    });

    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if start.elapsed() >= tool.timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Error::tool(dm_core::tr!(
                    "{} が {} 秒以内に終わらなかったため終了しました",
                    "{} was terminated because it did not finish within {} seconds",
                    tool.name,
                    tool.timeout.as_secs()
                )));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => {
                return Err(Error::tool(dm_core::tr!(
                    "{} の終了を待てません: {e}",
                    "Cannot wait for {} to finish: {e}",
                    tool.name
                )));
            }
        }
    };
    let stdout = String::from_utf8_lossy(&out_reader.join().unwrap_or_default()).into_owned();
    let stderr = String::from_utf8_lossy(&err_reader.join().unwrap_or_default()).into_owned();
    Ok(Output {
        program: program.display().to_string(),
        verified,
        exit_code: status.code(),
        stdout,
        stderr,
        duration_ms: start.elapsed().as_millis() as u64,
    })
}

/// PATH から実行ファイルを探す（Windows では PATHEXT も試す）。
pub fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let exts: Vec<String> = if cfg!(windows) {
        let has_ext = Path::new(name).extension().is_some();
        let mut v: Vec<String> = if has_ext { vec![String::new()] } else { Vec::new() };
        v.extend(
            std::env::var("PATHEXT")
                .unwrap_or_else(|_| ".EXE;.CMD;.BAT;.COM".into())
                .split(';')
                .filter(|e| !e.is_empty())
                .map(|e| e.to_ascii_lowercase()),
        );
        v
    } else {
        vec![String::new()]
    };
    for dir in std::env::split_paths(&path) {
        for ext in &exts {
            let candidate = dir.join(format!("{name}{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git() -> Tool {
        Tool::from_def("git", None, Path::new("."))
    }

    #[test]
    fn runs_and_captures_output() {
        let out = run(&git(), &["--version".into()], None).unwrap();
        assert!(out.success());
        assert!(out.stdout.starts_with("git version"), "{}", out.stdout);
        assert!(!out.verified);
    }

    #[test]
    fn rejects_checksum_mismatch() {
        let mut t = git();
        t.sha256 = Some("00".repeat(32));
        let err = run(&t, &["--version".into()], None).unwrap_err();
        assert_eq!(err.kind, dm_core::error::ErrorKind::Denied);
    }

    #[test]
    fn accepts_matching_checksum() {
        let mut t = git();
        let path = t.resolve().unwrap();
        t.sha256 = Some(sha256_hex(&std::fs::read(&path).unwrap()).to_uppercase());
        assert!(run(&t, &["--version".into()], None).unwrap().verified);
    }

    #[test]
    fn reports_missing_tool() {
        let t = Tool::from_def("definitely-not-a-real-tool-xyz", None, Path::new("."));
        assert_eq!(run(&t, &[], None).unwrap_err().kind, dm_core::error::ErrorKind::NotFound);
    }
}
