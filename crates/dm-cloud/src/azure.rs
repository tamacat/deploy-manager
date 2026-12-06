//! Entra ID（Azure）の認証（docs/design.md 9.1）。
//!
//! - 人: デバイスコードフロー（OAuth 2.0 device authorization grant）。リフレッシュトークンは OS のキーストアに、
//!   短命のアクセストークンは所有者だけが読めるキャッシュファイルに置く（docs/adr/0010）
//! - CI: Workload Identity Federation（`AZURE_CLIENT_ID` + `AZURE_TENANT_ID` + `AZURE_FEDERATED_TOKEN_FILE`）
//!
//! クライアント ID は組織で登録したパブリッククライアントを `clouds/<id>.toml` の `client_id` に指定する
//! （他製品のクライアント ID は借用しない）。

use crate::keystore::Keystore;
use crate::{Notify, poll_interval};
use dm_core::time::now_secs;
use dm_core::{Error, Result};
use dm_http::{Client, Request, Secret};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};

/// Azure DevOps のリソース ID（Azure DevOps の REST API と git に使うトークンのスコープ）。
pub const AZURE_DEVOPS_SCOPE: &str = "499b84ac-1321-427f-aa17-267ca6975798/.default";

#[derive(Debug, Clone)]
pub struct Entra {
    pub tenant: String,
    pub client_id: String,
    /// 既定: `https://login.microsoftonline.com`（ソブリンクラウドでは変更する）
    pub authority: String,
    /// アクセストークンのキャッシュ（ワークスペースの state 配下）
    pub cache_file: PathBuf,
    /// リフレッシュトークンの保存先
    pub keystore: Keystore,
}

impl Entra {
    pub fn new(tenant: &str, client_id: &str, authority: Option<&str>, cache_dir: &Path) -> Entra {
        Entra {
            tenant: tenant.into(),
            client_id: client_id.into(),
            authority: authority.unwrap_or("https://login.microsoftonline.com").trim_end_matches('/').into(),
            cache_file: cache_dir.join(format!("entra-{}-{}.json", safe(tenant), safe(client_id))),
            keystore: Keystore::system(cache_dir),
        }
    }

    /// リフレッシュトークンの保存先を差し替える（テスト、または OS のキーストアを使わないとき）。
    pub fn with_keystore(mut self, keystore: Keystore) -> Entra {
        self.keystore = keystore;
        self
    }

    fn account(&self) -> String {
        format!("entra:{}:{}", self.tenant, self.client_id)
    }

    /// リフレッシュトークン。以前の版がキャッシュファイルに置いたものはキーストアへ移す。
    fn refresh_token(&self) -> Result<Option<String>> {
        let mut c = self.read_cache();
        if let Some(old) = c["refresh_token"].as_str().map(str::to_string) {
            self.keystore.set(&self.account(), &old)?;
            c.as_object_mut().map(|o| o.remove("refresh_token"));
            self.write_cache(&c)?;
            return Ok(Some(old));
        }
        self.keystore.get(&self.account())
    }

    pub fn allowed_hosts(&self) -> Vec<String> {
        dm_http::parse_url(&self.authority).map(|(_, h)| vec![h]).unwrap_or_default()
    }

    fn endpoint(&self, name: &str) -> String {
        format!("{}/{}/oauth2/v2.0/{name}", self.authority, self.tenant)
    }

    fn read_cache(&self) -> Value {
        fs::read_to_string(&self.cache_file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}))
    }

    fn write_cache(&self, v: &Value) -> Result<()> {
        crate::write_private(&self.cache_file, &serde_json::to_vec_pretty(v).unwrap_or_default())
    }

    pub fn status(&self) -> Value {
        let c = self.read_cache();
        let tokens: Vec<Value> = c["tokens"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(scope, t)| json!({ "scope": scope, "expires_at": t["expires_at"].as_i64().map(dm_core::time::format_utc) }))
            .collect();
        let logged_in = self.refresh_token().ok().flatten().is_some();
        json!({ "logged_in": logged_in, "storage": self.keystore.kind(), "tokens": tokens })
    }

    pub fn logout(&self) -> Result<bool> {
        let mut removed = self.keystore.delete(&self.account())?;
        if self.cache_file.is_file() {
            fs::remove_file(&self.cache_file).map_err(|e| Error::io_at(&self.cache_file, e))?;
            removed = true;
        }
        Ok(removed)
    }

    fn token_request(&self, http: &Client, fields: &[(&str, &str)]) -> Result<(u16, Value)> {
        let r = http.send(&Request::new("POST", self.endpoint("token")).form(fields))?;
        Ok((r.status, r.json().unwrap_or(Value::Null)))
    }

    fn store(&self, scope: &str, tok: &Value) -> Result<Secret> {
        if let Some(r) = tok["refresh_token"].as_str() {
            self.keystore.set(&self.account(), r)?;
        }
        let mut c = self.read_cache();
        c.as_object_mut().map(|o| o.remove("refresh_token"));
        let at = tok["access_token"].as_str().ok_or_else(|| {
            Error::tool(
                dm_core::text!("トークンの応答に access_token がありません", "The token response has no access_token")
                    .get(),
            )
        })?;
        if !c["tokens"].is_object() {
            c["tokens"] = json!({});
        }
        c["tokens"][scope] =
            json!({ "access_token": at, "expires_at": now_secs() + tok["expires_in"].as_i64().unwrap_or(3600) });
        self.write_cache(&c)?;
        Ok(Secret::new(at))
    }

    /// デバイスコードフローでサインインする（人が操作する）。
    pub fn login(&self, http: &Client, scope: &str, notify: Notify) -> Result<()> {
        let full_scope = format!("{scope} offline_access");
        let r = http.send(
            &Request::new("POST", self.endpoint("devicecode"))
                .form(&[("client_id", &self.client_id), ("scope", &full_scope)]),
        )?;
        let dev = r
            .error_for_status(dm_core::text!("Entra ID のデバイスコード要求", "Entra ID device code request").get())?
            .json()?;
        notify(&dm_core::tr!(
            "ブラウザで {} を開き、コード {} を入力してサインインしてください",
            "Open {} in a browser, enter code {} and sign in",
            dev["verification_uri"].as_str().unwrap_or("https://microsoft.com/devicelogin"),
            dev["user_code"].as_str().unwrap_or_default()
        ));
        let deadline = now_secs() + dev["expires_in"].as_i64().unwrap_or(900);
        let mut interval = dev["interval"].as_u64().unwrap_or(5);
        let device_code = dev["device_code"].as_str().unwrap_or_default().to_string();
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
            let (status, tok) = self.token_request(
                http,
                &[
                    ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                    ("client_id", &self.client_id),
                    ("device_code", &device_code),
                ],
            )?;
            if status == 200 {
                self.store(scope, &tok)?;
                return Ok(());
            }
            match tok["error"].as_str() {
                Some("authorization_pending") => {}
                Some("slow_down") => interval += 5,
                other => {
                    return Err(Error::denied(dm_core::tr!(
                        "Entra ID のサインインに失敗しました: {}",
                        "Entra ID sign-in failed: {}",
                        other.unwrap_or("unknown")
                    )));
                }
            }
        }
    }

    /// 有効なアクセストークン。期限切れならリフレッシュトークンで取り直す。
    pub fn access_token(&self, http: &Client, scope: &str) -> Result<Secret> {
        if let Some(t) = federated_token(http, &self.authority, scope)? {
            return Ok(t);
        }
        let c = self.read_cache();
        let t = &c["tokens"][scope];
        if t["expires_at"].as_i64().is_some_and(|e| e - 120 > now_secs())
            && let Some(at) = t["access_token"].as_str()
        {
            return Ok(Secret::new(at));
        }
        let need_login = || {
            Error::denied(dm_core::tr!(
                "Entra ID（テナント {}）にサインインしていません。`dm auth login` を実行してください",
                "Not signed in to Entra ID (tenant {}). Run `dm auth login`",
                self.tenant
            ))
        };
        let refresh = self.refresh_token()?.ok_or_else(need_login)?;
        let full_scope = format!("{scope} offline_access");
        let (status, tok) = self.token_request(
            http,
            &[
                ("grant_type", "refresh_token"),
                ("client_id", &self.client_id),
                ("refresh_token", &refresh),
                ("scope", &full_scope),
            ],
        )?;
        if status != 200 {
            return Err(need_login());
        }
        self.store(scope, &tok)
    }
}

/// CI の Workload Identity Federation（環境変数があるときだけ）。
fn federated_token(http: &Client, authority: &str, scope: &str) -> Result<Option<Secret>> {
    let (Ok(client), Ok(tenant), Ok(file)) = (
        std::env::var("AZURE_CLIENT_ID"),
        std::env::var("AZURE_TENANT_ID"),
        std::env::var("AZURE_FEDERATED_TOKEN_FILE"),
    ) else {
        return Ok(None);
    };
    let assertion = fs::read_to_string(&file).map_err(|e| Error::io_at(Path::new(&file), e))?;
    let r = http.send(&Request::new("POST", format!("{authority}/{tenant}/oauth2/v2.0/token")).form(&[
        ("grant_type", "client_credentials"),
        ("client_id", &client),
        ("scope", scope),
        ("client_assertion_type", "urn:ietf:params:oauth:client-assertion-type:jwt-bearer"),
        ("client_assertion", assertion.trim()),
    ]))?;
    let v = r
        .error_for_status(
            dm_core::text!("Entra ID（Workload Identity Federation）", "Entra ID (Workload Identity Federation)").get(),
        )?
        .json()?;
    Ok(v["access_token"].as_str().map(Secret::new))
}

fn safe(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use dm_http::mock::{Reply, Server};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn device_code_and_refresh() {
        let calls = Arc::new(AtomicUsize::new(0));
        let c2 = calls.clone();
        let server = Server::start(move |req| {
            let body = req.body_text();
            match req.path.as_str() {
                "/tenant-1/oauth2/v2.0/devicecode" => {
                    assert!(body.contains("client_id=app-1") && body.contains("offline_access"));
                    Reply::json(
                        200,
                        &json!({ "device_code": "dc", "user_code": "XYZ", "verification_uri": "https://microsoft.com/devicelogin", "expires_in": 900, "interval": 0 }),
                    )
                }
                "/tenant-1/oauth2/v2.0/token" if body.contains("grant_type=urn") => {
                    if c2.fetch_add(1, Ordering::SeqCst) == 0 {
                        Reply::json(400, &json!({ "error": "authorization_pending" }))
                    } else {
                        Reply::json(200, &json!({ "access_token": "at1", "refresh_token": "rt1", "expires_in": 0 }))
                    }
                }
                "/tenant-1/oauth2/v2.0/token" if body.contains("grant_type=refresh_token") => {
                    assert!(body.contains("refresh_token=rt1"));
                    Reply::json(200, &json!({ "access_token": "at2", "refresh_token": "rt2", "expires_in": 3600 }))
                }
                _ => Reply::text(404, "no"),
            }
        });
        let dir = std::env::temp_dir().join(format!("dm-cloud-entra-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let e = Entra::new("tenant-1", "app-1", Some(&server.url()), &dir).with_keystore(Keystore::file(&dir));
        let http = Client::new(Vec::<String>::new());
        assert!(e.access_token(&http, AZURE_DEVOPS_SCOPE).unwrap_err().message.contains("dm auth login"));
        e.login(&http, AZURE_DEVOPS_SCOPE, &|m| assert!(m.contains("XYZ"))).unwrap();
        // expires_in = 0 のため、次はリフレッシュする
        assert_eq!(e.access_token(&http, AZURE_DEVOPS_SCOPE).unwrap().expose(), "at2");
        assert_eq!(e.access_token(&http, AZURE_DEVOPS_SCOPE).unwrap().expose(), "at2");
        assert_eq!(e.status()["logged_in"], true);
        assert_eq!(e.status()["storage"], "file");
        // リフレッシュトークンはアクセストークンのキャッシュに入らない
        let cache = fs::read_to_string(&e.cache_file).unwrap();
        assert!(!cache.contains("rt2") && cache.contains("at2"));
        assert_eq!(e.keystore.get("entra:tenant-1:app-1").unwrap().as_deref(), Some("rt2"));
        assert!(e.logout().unwrap());
        assert_eq!(e.status()["logged_in"], false);

        // 以前の版の形式（キャッシュファイルにリフレッシュトークン）はキーストアへ移す
        fs::create_dir_all(&dir).unwrap();
        fs::write(&e.cache_file, r#"{"refresh_token":"rt-old","tokens":{}}"#).unwrap();
        assert_eq!(e.status()["logged_in"], true);
        assert!(!fs::read_to_string(&e.cache_file).unwrap().contains("rt-old"));
        assert_eq!(e.keystore.get("entra:tenant-1:app-1").unwrap().as_deref(), Some("rt-old"));
        assert!(e.logout().unwrap());
        fs::remove_dir_all(&dir).ok();
    }
}
