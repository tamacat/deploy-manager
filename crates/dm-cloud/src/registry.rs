//! コンテナレジストリの資格情報（docs/adr/0011）。
//!
//! - Amazon ECR: `GetAuthorizationToken`（SigV4）で 12 時間有効なパスワードを得る。ユーザー名は `AWS`
//! - Azure Container Registry: Entra ID のアクセストークンを `/oauth2/exchange` で ACR のリフレッシュトークンに
//!   交換する。ユーザー名は既定の GUID（[`ACR_USER`]）
//!
//! どちらも得たものを OCI Distribution API の Basic 認証（またはトークンサービスへの Basic 認証）に使う。

use crate::sigv4::{self, AwsCredentials};
use dm_core::{Error, Result};
use dm_http::{Client, Request, Secret};

/// ACR のトークン交換で使うユーザー名。
pub const ACR_USER: &str = "00000000-0000-0000-0000-000000000000";
/// ACR 用の Entra ID のスコープ。
pub const ACR_SCOPE: &str = "https://containerregistry.azure.net/.default";

pub fn ecr_api_host(region: &str) -> String {
    format!("api.ecr.{region}.amazonaws.com")
}

/// ECR の資格情報（ユーザー名、パスワード）。`api_url` はテスト用。
pub fn ecr_credentials(
    http: &Client,
    creds: &AwsCredentials,
    region: &str,
    api_url: Option<&str>,
) -> Result<(String, Secret)> {
    let url = api_url
        .map(|u| u.trim_end_matches('/').to_string())
        .unwrap_or_else(|| format!("https://{}", ecr_api_host(region)));
    let req = Request::new("POST", format!("{url}/"))
        .raw_body("application/x-amz-json-1.1", b"{}".to_vec())
        .header("X-Amz-Target", "AmazonEC2ContainerRegistry_V20150921.GetAuthorizationToken");
    let req = sigv4::sign(req, creds, region, "ecr", dm_core::time::now_secs());
    let v = http.send(&req)?.error_for_status("ECR GetAuthorizationToken")?.json()?;
    let token = v["authorizationData"][0]["authorizationToken"].as_str().ok_or_else(|| {
        Error::tool(
            dm_core::text!(
                "ECR の応答に authorizationToken がありません",
                "The ECR response has no authorizationToken"
            )
            .get(),
        )
    })?;
    let decoded = dm_http::base64_decode(token).and_then(|b| String::from_utf8(b).ok()).ok_or_else(|| {
        Error::tool(
            dm_core::text!("ECR の authorizationToken を読めません", "Cannot read the ECR authorizationToken").get(),
        )
    })?;
    let (user, password) = decoded.split_once(':').ok_or_else(|| {
        Error::tool(
            dm_core::text!(
                "ECR の authorizationToken の形式が違います",
                "The ECR authorizationToken has an unexpected format"
            )
            .get(),
        )
    })?;
    Ok((user.to_string(), Secret::new(password)))
}

/// ACR のリフレッシュトークン（Entra ID のアクセストークンと交換する）。
pub fn acr_refresh_token(http: &Client, registry_url: &str, tenant: &str, aad_token: &Secret) -> Result<Secret> {
    let base = registry_url.trim_end_matches('/');
    let (_, host) = dm_http::parse_url(base).ok_or_else(|| {
        Error::invalid(dm_core::tr!("レジストリの URL {base:?} は使えません", "Registry URL {base:?} cannot be used"))
    })?;
    let req = Request::new("POST", format!("{base}/oauth2/exchange")).form(&[
        ("grant_type", "access_token"),
        ("service", &host),
        ("tenant", tenant),
        ("access_token", aad_token.expose()),
    ]);
    let v =
        http.send(&req)?.error_for_status(dm_core::text!("ACR のトークン交換", "ACR token exchange").get())?.json()?;
    v["refresh_token"].as_str().map(Secret::new).ok_or_else(|| {
        Error::tool(
            dm_core::text!("ACR の応答に refresh_token がありません", "The ACR response has no refresh_token").get(),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use dm_http::mock::{Reply, Server};
    use serde_json::json;

    #[test]
    fn ecr_and_acr() {
        let server = Server::start(|req| match req.path.as_str() {
            "/" => {
                assert_eq!(
                    req.header("X-Amz-Target"),
                    Some("AmazonEC2ContainerRegistry_V20150921.GetAuthorizationToken")
                );
                assert!(req.header("Authorization").unwrap_or("").contains("/ecr/aws4_request"));
                Reply::json(
                    200,
                    &json!({ "authorizationData": [{ "authorizationToken": dm_http::base64(b"AWS:ecr-pass") }] }),
                )
            }
            "/oauth2/exchange" => {
                let body = req.body_text();
                assert!(
                    body.contains("grant_type=access_token")
                        && body.contains("access_token=aad")
                        && body.contains("tenant=t1")
                );
                Reply::json(200, &json!({ "refresh_token": "acr-rt" }))
            }
            _ => Reply::text(404, "no"),
        });
        let http = Client::new(Vec::<String>::new());
        let creds = AwsCredentials {
            access_key_id: "AKIDEXAMPLE".into(),
            secret_access_key: "secret".into(),
            session_token: None,
            expiration: None,
        };
        let (user, pw) = ecr_credentials(&http, &creds, "ap-northeast-1", Some(&server.url())).unwrap();
        assert_eq!((user.as_str(), pw.expose()), ("AWS", "ecr-pass"));
        let rt = acr_refresh_token(&http, &server.url(), "t1", &Secret::new("aad")).unwrap();
        assert_eq!(rt.expose(), "acr-rt");
    }
}
