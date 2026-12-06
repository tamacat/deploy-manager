//! HTTP クライアントの薄いラッパー（docs/adr/0008）。
//!
//! - 通信先は許可リスト（ホスト名）に限る。https のみ（テスト用に localhost / 127.0.0.1 だけ http を許す）
//! - リダイレクトはしない（認証ヘッダーを別のホストへ送らないため）
//! - 応答の大きさに上限を設ける
//! - 資格情報は [`Secret`] で包み、`Debug` やエラーメッセージに出さない
//! - 証明書は OS の証明書ストアで検証する（社内 CA・TLS 検査プロキシに対応）。プロキシは `HTTPS_PROXY` 等に従う

pub mod mock;

use dm_core::{Error, Result};
use std::fmt;
use std::time::Duration;

const USER_AGENT: &str = concat!("deploy-manager/", env!("CARGO_PKG_VERSION"));
const MAX_BODY: u64 = 16 * 1024 * 1024;

/// 資格情報（トークン・パスワード）。表示しない。
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(s: impl Into<String>) -> Secret {
        Secret(s.into())
    }
    /// 値を使う（ヘッダーへの設定など、送る直前にだけ呼ぶ）。
    pub fn expose(&self) -> &str {
        &self.0
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(********)")
    }
}

/// 送るリクエスト。
#[derive(Debug, Clone)]
pub struct Request {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    secret_headers: Vec<(String, Secret)>,
    pub body: Option<Vec<u8>>,
}

impl Request {
    pub fn new(method: &str, url: impl Into<String>) -> Request {
        Request { method: method.into(), url: url.into(), headers: Vec::new(), secret_headers: Vec::new(), body: None }
    }
    pub fn get(url: impl Into<String>) -> Request {
        Request::new("GET", url)
    }
    pub fn header(mut self, name: &str, value: impl Into<String>) -> Request {
        self.headers.push((name.into(), value.into()));
        self
    }
    /// 値を表示しないヘッダー（Authorization など）。
    pub fn secret_header(mut self, name: &str, value: Secret) -> Request {
        self.secret_headers.push((name.into(), value));
        self
    }
    pub fn bearer(self, token: &Secret) -> Request {
        self.secret_header("Authorization", Secret::new(format!("Bearer {}", token.expose())))
    }
    pub fn basic(self, user: &str, password: &Secret) -> Request {
        let v = base64(format!("{user}:{}", password.expose()).as_bytes());
        self.secret_header("Authorization", Secret::new(format!("Basic {v}")))
    }
    pub fn json(mut self, body: &serde_json::Value) -> Request {
        self.body = Some(serde_json::to_vec(body).unwrap_or_default());
        self.header("Content-Type", "application/json")
    }
    pub fn form(mut self, fields: &[(&str, &str)]) -> Request {
        self.body = Some(form_encode(fields).into_bytes());
        self.header("Content-Type", "application/x-www-form-urlencoded")
    }
    pub fn raw_body(mut self, content_type: &str, body: Vec<u8>) -> Request {
        self.body = Some(body);
        self.header("Content-Type", content_type)
    }
    /// 値を表示しないヘッダーの名前（署名の計算などで使う）。
    pub fn secret_header_value(&self, name: &str) -> Option<&Secret> {
        self.secret_headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v)
    }
}

/// 受け取った応答。
#[derive(Debug, Clone)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }
    pub fn json(&self) -> Result<serde_json::Value> {
        serde_json::from_slice(&self.body).map_err(|e| {
            Error::tool(dm_core::tr!(
                "応答を JSON として読めません（HTTP {}）: {e}",
                "Cannot read the response as JSON (HTTP {}): {e}",
                self.status
            ))
        })
    }
    /// 2xx でなければエラーにする（本文の先頭だけをメッセージに含める）。
    pub fn error_for_status(self, what: &str) -> Result<Response> {
        if self.ok() {
            return Ok(self);
        }
        let mut text: String = self.text().chars().take(300).collect();
        if text.is_empty() {
            text = dm_core::text!("（本文なし）", "(no body)").get().into();
        }
        let msg = format!("{what}: HTTP {} {text}", self.status);
        Err(match self.status {
            401 | 403 => Error::denied(msg),
            404 => Error::not_found(msg),
            _ => Error::tool(msg),
        })
    }
}

/// URL の scheme とホスト（ポートを除く、小文字）。
pub fn parse_url(url: &str) -> Option<(String, String)> {
    let (scheme, rest) = url.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.contains('@') {
        return None; // URL に資格情報を含めない
    }
    let host = if let Some(stripped) = authority.strip_prefix('[') {
        format!("[{}]", stripped.split(']').next()?)
    } else {
        authority.split(':').next()?.to_string()
    };
    if host.is_empty() {
        return None;
    }
    Some((scheme.to_ascii_lowercase(), host.to_ascii_lowercase()))
}

fn is_loopback(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "[::1]")
}

/// 許可リストとの照合。`*.example.com` はサブドメインに一致する。
pub fn host_allowed(allowed: &[String], host: &str) -> bool {
    allowed.iter().any(|a| {
        let a = a.to_ascii_lowercase();
        match a.strip_prefix("*.") {
            Some(suffix) => host.ends_with(&format!(".{suffix}")),
            None => a == host,
        }
    })
}

pub struct Client {
    agent: ureq::Agent,
    allowed: Vec<String>,
}

impl Client {
    /// 通信してよいホストを指定して作る。
    pub fn new(allowed_hosts: impl IntoIterator<Item = String>) -> Client {
        Client::with_timeout(allowed_hosts, Duration::from_secs(120))
    }

    /// 全体のタイムアウトを指定して作る（レジストリへの大きなアップロードなど）。
    pub fn with_timeout(allowed_hosts: impl IntoIterator<Item = String>, timeout: Duration) -> Client {
        let tls = ureq::tls::TlsConfig::builder().root_certs(ureq::tls::RootCerts::PlatformVerifier).build();
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .user_agent(USER_AGENT)
            .tls_config(tls)
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_global(Some(timeout))
            .build();
        Client { agent: config.new_agent(), allowed: allowed_hosts.into_iter().collect() }
    }

    pub fn allowed_hosts(&self) -> &[String] {
        &self.allowed
    }

    pub fn send(&self, req: &Request) -> Result<Response> {
        let (scheme, host) = parse_url(&req.url).ok_or_else(|| {
            Error::invalid(dm_core::tr!("URL {:?} は使えません", "URL {:?} cannot be used", redact(&req.url)))
        })?;
        if scheme != "https" && !(scheme == "http" && is_loopback(&host)) {
            return Err(Error::denied(dm_core::tr!(
                "https 以外では通信しません: {}",
                "Only https is allowed: {}",
                redact(&req.url)
            )));
        }
        if !is_loopback(&host) && !host_allowed(&self.allowed, &host) {
            return Err(Error::denied(dm_core::tr!(
                "{host} への通信は許可されていません（プロジェクトの forges / clouds に無い通信先）",
                "Connections to {host} are not allowed (not among the project's forges / clouds)"
            )));
        }
        let mut builder = ureq::http::Request::builder().method(req.method.as_str()).uri(&req.url);
        for (n, v) in &req.headers {
            builder = builder.header(n.as_str(), v.as_str());
        }
        for (n, v) in &req.secret_headers {
            builder = builder.header(n.as_str(), v.expose());
        }
        let http_req = builder.body(req.body.clone().unwrap_or_default()).map_err(|e| {
            Error::invalid(dm_core::tr!("リクエストを作れません: {e}", "Cannot build the request: {e}"))
        })?;
        let mut resp = self.agent.run(http_req).map_err(|e| {
            Error::tool(dm_core::tr!(
                "{} {} に接続できません: {e}",
                "Cannot connect to {} {}: {e}",
                req.method,
                redact(&req.url)
            ))
        })?;
        let status = resp.status().as_u16();
        let headers = resp
            .headers()
            .iter()
            .map(|(n, v)| (n.as_str().to_string(), v.to_str().unwrap_or("").to_string()))
            .collect();
        let body = resp.body_mut().with_config().limit(MAX_BODY).read_to_vec().map_err(|e| {
            Error::tool(dm_core::tr!(
                "{} の応答を読めません: {e}",
                "Cannot read the response of {}: {e}",
                redact(&req.url)
            ))
        })?;
        Ok(Response { status, headers, body })
    }
}

/// 表示用（クエリ文字列を伏せる）。
pub fn redact(url: &str) -> String {
    match url.split_once('?') {
        Some((base, _)) => format!("{base}?…"),
        None => url.to_string(),
    }
}

/// RFC 3986 の unreserved 以外をエンコードする。
pub fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn form_encode(fields: &[(&str, &str)]) -> String {
    fields.iter().map(|(k, v)| format!("{}={}", url_encode(k), url_encode(v))).collect::<Vec<_>>().join("&")
}

pub fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

/// base64（標準のアルファベット。`=` の有無は問わない）を読む。不正な文字があれば None。
pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.trim().trim_end_matches('=').bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_round_trip() {
        for s in ["", "f", "fo", "foo", "AWS:pass-word"] {
            assert_eq!(base64_decode(&base64(s.as_bytes())).unwrap(), s.as_bytes());
        }
        assert_eq!(base64_decode("QVdTOng="), Some(b"AWS:x".to_vec()));
        assert_eq!(base64_decode("@@"), None);
    }

    #[test]
    fn parses_and_checks_hosts() {
        assert_eq!(parse_url("https://Dev.Azure.com/org/x?y=1"), Some(("https".into(), "dev.azure.com".into())));
        assert_eq!(parse_url("http://127.0.0.1:8080/a"), Some(("http".into(), "127.0.0.1".into())));
        assert_eq!(parse_url("https://user:pw@host/x"), None);
        let allowed = vec!["api.github.com".to_string(), "*.amazonaws.com".to_string()];
        assert!(host_allowed(&allowed, "api.github.com"));
        assert!(host_allowed(&allowed, "codecommit.ap-northeast-1.amazonaws.com"));
        assert!(!host_allowed(&allowed, "amazonaws.com.evil.example"));
        assert!(!host_allowed(&allowed, "github.com"));
    }

    #[test]
    fn encodes() {
        assert_eq!(url_encode("a b/c~"), "a%20b%2Fc~");
        assert_eq!(form_encode(&[("k", "v 1"), ("x", "&")]), "k=v%201&x=%26");
        assert_eq!(base64(b"user:pass"), "dXNlcjpwYXNz");
        assert_eq!(base64(b"a"), "YQ==");
        assert_eq!(format!("{:?}", Secret::new("tok")), "Secret(********)");
    }

    #[test]
    fn refuses_disallowed_and_plain_http() {
        let c = Client::new(vec!["api.github.com".into()]);
        assert_eq!(c.send(&Request::get("https://example.com/")).unwrap_err().kind, dm_core::error::ErrorKind::Denied);
        assert_eq!(
            c.send(&Request::get("http://api.github.com/")).unwrap_err().kind,
            dm_core::error::ErrorKind::Denied
        );
    }

    #[test]
    fn talks_to_local_server() {
        let server = mock::Server::start(|req| {
            assert_eq!(req.header("authorization"), Some("Bearer t0k"));
            mock::Reply::json(201, &serde_json::json!({ "path": req.path, "body": req.body_text() }))
        });
        let c = Client::new(Vec::<String>::new());
        let r = c
            .send(
                &Request::new("POST", format!("{}/x?y=1", server.url()))
                    .bearer(&Secret::new("t0k"))
                    .json(&serde_json::json!({"a": 1})),
            )
            .unwrap();
        assert_eq!(r.status, 201);
        let v = r.json().unwrap();
        assert_eq!(v["path"], "/x?y=1");
        assert_eq!(v["body"], "{\"a\":1}");
    }
}
