//! AWS の認証（docs/design.md 9.1）。
//!
//! - 人: IAM Identity Center のデバイス認可（SSO OIDC: RegisterClient → StartDeviceAuthorization → CreateToken）→
//!   SSO: GetRoleCredentials。`~/.aws/config` の `[sso-session <name>]` を読み、トークンは AWS CLI と同じ
//!   `~/.aws/sso/cache/<sha1(name)>.json` に保存する（AWS CLI と相互に使える）
//! - CI: `AWS_ROLE_ARN` + `AWS_WEB_IDENTITY_TOKEN_FILE` → STS AssumeRoleWithWebIdentity
//! - 最終手段: 環境変数のアクセスキー（`AWS_ACCESS_KEY_ID` など）

use crate::crypto::sha1_hex;
use crate::sigv4::AwsCredentials;
use crate::{Notify, home_dir, poll_interval};
use dm_core::time::{format_utc, now_secs, parse_utc};
use dm_core::{Error, Result};
use dm_http::{Client, Request, Secret};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// `~/.aws/config`（`AWS_CONFIG_FILE` で変更可）の場所。
pub fn config_path() -> Option<PathBuf> {
    std::env::var_os("AWS_CONFIG_FILE").map(PathBuf::from).or_else(|| home_dir().map(|h| h.join(".aws").join("config")))
}

/// INI 形式の `~/.aws/config` を読む（セクション名 → キー → 値）。
pub fn parse_config(text: &str) -> BTreeMap<String, BTreeMap<String, String>> {
    let mut out: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let mut section = String::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name.split_whitespace().collect::<Vec<_>>().join(" ");
            out.entry(section.clone()).or_default();
        } else if let Some((k, v)) = line.split_once('=') {
            out.entry(section.clone()).or_default().insert(k.trim().to_string(), v.trim().to_string());
        }
    }
    out
}

/// IAM Identity Center のセッション。
#[derive(Debug, Clone)]
pub struct SsoSession {
    pub name: String,
    pub start_url: String,
    pub region: String,
    /// SSO OIDC の URL（既定: `https://oidc.<region>.amazonaws.com`）
    pub oidc_url: String,
    /// SSO ポータルの URL（既定: `https://portal.sso.<region>.amazonaws.com`）
    pub portal_url: String,
    /// トークンのキャッシュ（既定: `~/.aws/sso/cache`）
    pub cache_dir: PathBuf,
}

impl SsoSession {
    pub fn new(name: &str, start_url: &str, region: &str, cache_dir: PathBuf) -> SsoSession {
        SsoSession {
            name: name.into(),
            start_url: start_url.into(),
            region: region.into(),
            oidc_url: format!("https://oidc.{region}.amazonaws.com"),
            portal_url: format!("https://portal.sso.{region}.amazonaws.com"),
            cache_dir,
        }
    }

    /// `~/.aws/config` の `[sso-session <name>]` から作る。
    pub fn from_config(name: &str) -> Result<SsoSession> {
        let path = config_path().ok_or_else(|| {
            Error::not_found(dm_core::text!("ホームディレクトリが分かりません", "Cannot find the home directory").get())
        })?;
        let text = fs::read_to_string(&path).map_err(|e| {
            Error::not_found(dm_core::tr!(
                "{} を読めません（aws configure sso で作成してください）: {e}",
                "Cannot read {} (create it with aws configure sso): {e}",
                path.display()
            ))
        })?;
        let cfg = parse_config(&text);
        let sec = cfg.get(&format!("sso-session {name}")).ok_or_else(|| {
            Error::not_found(dm_core::tr!(
                "{} に [sso-session {name}] がありません",
                "{} has no [sso-session {name}]",
                path.display()
            ))
        })?;
        let get = |k: &str| {
            sec.get(k).cloned().ok_or_else(|| {
                Error::invalid(dm_core::tr!(
                    "[sso-session {name}] に {k} がありません",
                    "[sso-session {name}] has no {k}"
                ))
            })
        };
        let cache = home_dir().map(|h| h.join(".aws").join("sso").join("cache")).unwrap_or_default();
        Ok(SsoSession::new(name, &get("sso_start_url")?, &get("sso_region")?, cache))
    }

    pub fn allowed_hosts(&self) -> Vec<String> {
        [&self.oidc_url, &self.portal_url].iter().filter_map(|u| dm_http::parse_url(u).map(|(_, h)| h)).collect()
    }

    fn cache_file(&self) -> PathBuf {
        self.cache_dir.join(format!("{}.json", sha1_hex(self.name.as_bytes())))
    }

    fn read_cache(&self) -> Option<Value> {
        fs::read_to_string(self.cache_file()).ok().and_then(|t| serde_json::from_str(&t).ok())
    }

    fn write_cache(&self, v: &Value) -> Result<()> {
        crate::write_private(&self.cache_file(), &serde_json::to_vec_pretty(v).unwrap_or_default())
    }

    /// キャッシュの状態（期限）。トークン自体は返さない。
    pub fn status(&self) -> Value {
        match self.read_cache() {
            None => json!({ "logged_in": false }),
            Some(c) => {
                let exp = c["expiresAt"].as_str().and_then(parse_utc);
                json!({
                    "logged_in": exp.is_some_and(|e| e > now_secs()),
                    "expires_at": c["expiresAt"],
                    "refreshable": c["refreshToken"].is_string(),
                })
            }
        }
    }

    pub fn logout(&self) -> Result<bool> {
        let f = self.cache_file();
        if f.is_file() {
            fs::remove_file(&f).map_err(|e| Error::io_at(&f, e))?;
            return Ok(true);
        }
        Ok(false)
    }

    fn oidc(&self, http: &Client, path: &str, body: Value) -> Result<(u16, Value)> {
        let r = http.send(&Request::new("POST", format!("{}{path}", self.oidc_url)).json(&body))?;
        let v = if r.body.is_empty() { Value::Null } else { r.json()? };
        Ok((r.status, v))
    }

    /// デバイス認可でサインインする（人が操作する）。
    pub fn login(&self, http: &Client, notify: Notify) -> Result<()> {
        let (status, reg) = self.oidc(
            http,
            "/client/register",
            json!({ "clientName": "deploy-manager", "clientType": "public", "scopes": ["sso:account:access"] }),
        )?;
        if status != 200 {
            return Err(Error::tool(format!("SSO OIDC RegisterClient: HTTP {status} {reg}")));
        }
        let client_id = reg["clientId"].as_str().unwrap_or_default().to_string();
        let client_secret = reg["clientSecret"].as_str().unwrap_or_default().to_string();
        let (status, dev) = self.oidc(
            http,
            "/device_authorization",
            json!({ "clientId": client_id, "clientSecret": client_secret, "startUrl": self.start_url }),
        )?;
        if status != 200 {
            return Err(Error::tool(format!("SSO OIDC StartDeviceAuthorization: HTTP {status} {dev}")));
        }
        let url = dev["verificationUriComplete"].as_str().or(dev["verificationUri"].as_str()).unwrap_or_default();
        notify(&dm_core::tr!(
            "ブラウザで次の URL を開き、コード {} を確認してサインインしてください: {url}",
            "Open the following URL in a browser, confirm code {} and sign in: {url}",
            dev["userCode"].as_str().unwrap_or_default()
        ));
        let deadline = now_secs() + dev["expiresIn"].as_i64().unwrap_or(600);
        let mut interval = dev["interval"].as_u64().unwrap_or(5);
        loop {
            if now_secs() > deadline {
                return Err(Error::denied(
                    dm_core::text!(
                        "サインインの期限が切れました。もう一度実行してください",
                        "The sign-in expired. Run it again"
                    )
                    .get(),
                ));
            }
            poll_interval(interval);
            let (status, tok) = self.oidc(
                http,
                "/token",
                json!({
                    "clientId": client_id,
                    "clientSecret": client_secret,
                    "grantType": "urn:ietf:params:oauth:grant-type:device_code",
                    "deviceCode": dev["deviceCode"],
                }),
            )?;
            if status == 200 {
                self.save_token(&tok, &client_id, &client_secret, reg["clientSecretExpiresAt"].as_i64())?;
                return Ok(());
            }
            match tok["error"].as_str() {
                Some("authorization_pending") => {}
                Some("slow_down") => interval += 5,
                other => {
                    return Err(Error::denied(dm_core::tr!(
                        "SSO のサインインに失敗しました: {}",
                        "SSO sign-in failed: {}",
                        other.unwrap_or("unknown")
                    )));
                }
            }
        }
    }

    fn save_token(&self, tok: &Value, client_id: &str, client_secret: &str, reg_exp: Option<i64>) -> Result<()> {
        let mut cache = json!({
            "startUrl": self.start_url,
            "region": self.region,
            "accessToken": tok["accessToken"],
            "expiresAt": format_utc(now_secs() + tok["expiresIn"].as_i64().unwrap_or(3600)),
            "clientId": client_id,
            "clientSecret": client_secret,
        });
        if let Some(e) = reg_exp {
            cache["registrationExpiresAt"] = format_utc(e).into();
        }
        if let Some(r) = tok["refreshToken"].as_str() {
            cache["refreshToken"] = r.into();
        }
        self.write_cache(&cache)
    }

    /// 有効なアクセストークン（期限切れならリフレッシュする。できなければサインインを求める）。
    pub fn access_token(&self, http: &Client) -> Result<Secret> {
        let need_login = || {
            Error::denied(dm_core::tr!(
                "AWS SSO（{}）にサインインしていません。`dm auth login` を実行してください",
                "Not signed in to AWS SSO ({}). Run `dm auth login`",
                self.name
            ))
        };
        let cache = self.read_cache().ok_or_else(need_login)?;
        let exp = cache["expiresAt"].as_str().and_then(parse_utc).unwrap_or(0);
        if exp - 60 > now_secs()
            && let Some(t) = cache["accessToken"].as_str()
        {
            return Ok(Secret::new(t));
        }
        let (Some(refresh), Some(cid), Some(csec)) =
            (cache["refreshToken"].as_str(), cache["clientId"].as_str(), cache["clientSecret"].as_str())
        else {
            return Err(need_login());
        };
        let (status, tok) = self.oidc(
            http,
            "/token",
            json!({ "clientId": cid, "clientSecret": csec, "grantType": "refresh_token", "refreshToken": refresh }),
        )?;
        if status != 200 {
            return Err(need_login());
        }
        let reg_exp = cache["registrationExpiresAt"].as_str().and_then(parse_utc);
        self.save_token(&tok, cid, csec, reg_exp)?;
        tok["accessToken"].as_str().map(Secret::new).ok_or_else(need_login)
    }

    /// ロールの一時認証情報（SSO: GetRoleCredentials）。
    pub fn role_credentials(&self, http: &Client, account_id: &str, role: &str) -> Result<AwsCredentials> {
        let token = self.access_token(http)?;
        let url = format!(
            "{}/federation/credentials?account_id={}&role_name={}",
            self.portal_url,
            dm_http::url_encode(account_id),
            dm_http::url_encode(role)
        );
        let r = http.send(&Request::get(url).secret_header("x-amz-sso_bearer_token", token))?.error_for_status(
            &dm_core::tr!(
                "SSO GetRoleCredentials（{account_id} / {role}）",
                "SSO GetRoleCredentials ({account_id} / {role})"
            ),
        )?;
        let v = r.json()?;
        let c = &v["roleCredentials"];
        Ok(AwsCredentials {
            access_key_id: c["accessKeyId"].as_str().unwrap_or_default().into(),
            secret_access_key: c["secretAccessKey"].as_str().unwrap_or_default().into(),
            session_token: c["sessionToken"].as_str().map(str::to_string),
            expiration: c["expiration"].as_i64().map(|ms| ms / 1000),
        })
    }
}

/// 環境変数のアクセスキー（最終手段）。
pub fn env_credentials() -> Option<AwsCredentials> {
    let id = std::env::var("AWS_ACCESS_KEY_ID").ok().filter(|s| !s.is_empty())?;
    let secret = std::env::var("AWS_SECRET_ACCESS_KEY").ok().filter(|s| !s.is_empty())?;
    Some(AwsCredentials {
        access_key_id: id,
        secret_access_key: secret,
        session_token: std::env::var("AWS_SESSION_TOKEN").ok().filter(|s| !s.is_empty()),
        expiration: None,
    })
}

fn xml_text<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let start = xml.find(&format!("<{tag}>"))? + tag.len() + 2;
    let end = xml[start..].find(&format!("</{tag}>"))? + start;
    Some(&xml[start..end])
}

/// CI の OIDC トークンで AssumeRoleWithWebIdentity（`AWS_ROLE_ARN` + `AWS_WEB_IDENTITY_TOKEN_FILE`）。
pub fn web_identity_credentials(http: &Client, region: &str, sts_url: Option<&str>) -> Result<Option<AwsCredentials>> {
    let (Ok(role), Ok(file)) = (std::env::var("AWS_ROLE_ARN"), std::env::var("AWS_WEB_IDENTITY_TOKEN_FILE")) else {
        return Ok(None);
    };
    let token = fs::read_to_string(&file).map_err(|e| Error::io_at(Path::new(&file), e))?;
    let session = std::env::var("AWS_ROLE_SESSION_NAME").unwrap_or_else(|_| "deploy-manager".into());
    let base = sts_url.map(str::to_string).unwrap_or_else(|| format!("https://sts.{region}.amazonaws.com"));
    let body = dm_http::form_encode(&[
        ("Action", "AssumeRoleWithWebIdentity"),
        ("Version", "2011-06-15"),
        ("RoleArn", &role),
        ("RoleSessionName", &session),
        ("WebIdentityToken", token.trim()),
    ]);
    let r = http
        .send(
            &Request::new("POST", format!("{base}/")).raw_body("application/x-www-form-urlencoded", body.into_bytes()),
        )?
        .error_for_status("STS AssumeRoleWithWebIdentity")?;
    let xml = r.text();
    let get = |t: &str| xml_text(&xml, t).map(str::to_string);
    Ok(Some(AwsCredentials {
        access_key_id: get("AccessKeyId").ok_or_else(|| {
            Error::tool(
                dm_core::text!("STS の応答に AccessKeyId がありません", "The STS response has no AccessKeyId").get(),
            )
        })?,
        secret_access_key: get("SecretAccessKey").unwrap_or_default(),
        session_token: get("SessionToken"),
        expiration: get("Expiration").and_then(|e| parse_utc(&e)),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use dm_http::mock::{Reply, Server};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn parses_aws_config() {
        let cfg = parse_config(
            "[default]\nregion = x\n[sso-session  my-sso]\nsso_start_url = https://d-1.awsapps.com/start\n# c\nsso_region=ap-northeast-1\n",
        );
        assert_eq!(cfg["sso-session my-sso"]["sso_region"], "ap-northeast-1");
        assert_eq!(cfg["default"]["region"], "x");
    }

    #[test]
    fn device_flow_and_role_credentials() {
        let polls = Arc::new(AtomicUsize::new(0));
        let p = polls.clone();
        let server = Server::start(move |req| match req.path.as_str() {
            "/client/register" => Reply::json(
                200,
                &json!({ "clientId": "cid", "clientSecret": "csec", "clientSecretExpiresAt": 4_102_444_800i64 }),
            ),
            "/device_authorization" => {
                assert_eq!(req.json()["startUrl"], "https://d-1.awsapps.com/start");
                Reply::json(
                    200,
                    &json!({ "deviceCode": "dc", "userCode": "ABCD-EFGH", "verificationUriComplete": "https://device.example/?code=ABCD-EFGH", "expiresIn": 600, "interval": 0 }),
                )
            }
            "/token" => {
                if p.fetch_add(1, Ordering::SeqCst) == 0 {
                    Reply::json(400, &json!({ "error": "authorization_pending" }))
                } else {
                    Reply::json(200, &json!({ "accessToken": "at", "expiresIn": 3600, "refreshToken": "rt" }))
                }
            }
            path if path.starts_with("/federation/credentials?account_id=123456789012&role_name=dm-publisher") => {
                assert_eq!(req.header("x-amz-sso_bearer_token"), Some("at"));
                Reply::json(
                    200,
                    &json!({ "roleCredentials": { "accessKeyId": "ASIA1", "secretAccessKey": "s", "sessionToken": "t", "expiration": 4_102_444_800_000i64 } }),
                )
            }
            _ => Reply::text(404, "no"),
        });
        let dir = std::env::temp_dir().join(format!("dm-cloud-sso-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut s = SsoSession::new("my-sso", "https://d-1.awsapps.com/start", "ap-northeast-1", dir.clone());
        s.oidc_url = server.url();
        s.portal_url = server.url();
        let http = Client::new(Vec::<String>::new());
        assert!(s.access_token(&http).unwrap_err().message.contains("dm auth login"));
        let shown = std::sync::Mutex::new(String::new());
        s.login(&http, &|m| *shown.lock().unwrap() = m.to_string()).unwrap();
        assert!(shown.lock().unwrap().contains("ABCD-EFGH"));
        // AWS CLI と同じ場所・形式
        let cache: Value =
            serde_json::from_str(&fs::read_to_string(dir.join(format!("{}.json", sha1_hex(b"my-sso")))).unwrap())
                .unwrap();
        assert_eq!(cache["accessToken"], "at");
        assert_eq!(cache["refreshToken"], "rt");
        assert_eq!(s.status()["logged_in"], true);
        let c = s.role_credentials(&http, "123456789012", "dm-publisher").unwrap();
        assert_eq!(c.access_key_id, "ASIA1");
        assert_eq!(c.expiration, Some(4_102_444_800));
        assert!(s.logout().unwrap());
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn reads_sts_xml() {
        let xml = "<AssumeRoleWithWebIdentityResponse><Credentials><AccessKeyId>ASIA</AccessKeyId><Expiration>2026-12-03T01:23:45Z</Expiration></Credentials></AssumeRoleWithWebIdentityResponse>";
        assert_eq!(xml_text(xml, "AccessKeyId"), Some("ASIA"));
        assert_eq!(xml_text(xml, "Expiration").and_then(parse_utc), Some(1_796_261_025));
    }
}
