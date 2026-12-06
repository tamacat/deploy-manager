//! 認証（docs/design.md 6.3、9.1）。
//!
//! - `auth.login` / `auth.logout` / `auth.status`: クラウド（AWS IAM Identity Center、Entra ID）へのサインイン
//! - `git.credential`: git の資格情報ヘルパー（`dm git-credential`）。git ホスティングへの push に
//!   短期の資格情報をその場で渡す。ユーザーの git 設定は変えず、push のときだけ `-c credential.helper=…` で指定する
//! - 各 git ホスティングの API の認証情報の解決（[`forge_credential`]）
//! - コンテナレジストリの資格情報の解決（[`registry`]。docs/adr/0011）

use crate::ops::{load, opt, req};
use crate::schema::{self, object, string};
use crate::{Access, Context, Op};
use dm_cloud::aws::{self, SsoSession};
use dm_cloud::azure::{AZURE_DEVOPS_SCOPE, Entra};
use dm_cloud::sigv4::AwsCredentials;
use dm_core::model::{CloudFile, CloudKind, ForgeFile, ForgeKind};
use dm_core::project::Project;
use dm_core::{Error, Result};
use dm_forge::api::Credential;
use dm_http::{Client, Secret};
use serde_json::{Value, json};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

pub fn all() -> Vec<Op> {
    vec![
        Op {
            name: "auth.status",
            summary: dm_core::text!("クラウドへのサインイン状態と、git ホスティングごとの認証方式", "Cloud sign-in status and the authentication method of each git host").get(),
            access: Access::Read,
            ai: true,
            input: || object(vec![schema::project()]),
            handler: auth_status,
        },
        Op {
            name: "auth.login",
            summary: dm_core::text!("クラウドにサインインする（AWS IAM Identity Center / Entra ID のデバイス認可。表示されるコードをブラウザで入力する）", "Sign in to a cloud (device authorization for AWS IAM Identity Center / Entra ID; enter the displayed code in a browser)").get(),
            access: Access::LocalWrite,
            ai: false,
            input: || {
                object(vec![
                    schema::project(),
                    string("cloud", dm_core::text!("クラウド ID（clouds/<id>.toml）", "Cloud ID (clouds/<id>.toml)").get(), true),
                    string("scope", dm_core::text!("Entra ID のスコープ（既定: Azure DevOps）", "Entra ID scope (default: Azure DevOps)").get(), false),
                ])
            },
            handler: auth_login,
        },
        Op {
            name: "auth.logout",
            summary: dm_core::text!("クラウドのサインイン情報（キャッシュしたトークン）を消す", "Delete the cloud sign-in information (cached tokens)").get(),
            access: Access::LocalWrite,
            ai: false,
            input: || object(vec![schema::project(), string("cloud", dm_core::text!("クラウド ID", "Cloud ID").get(), true)]),
            handler: auth_logout,
        },
        Op {
            name: "git.credential",
            summary: dm_core::text!("git の資格情報ヘルパー（git から `dm git-credential get` として呼ばれる）", "git credential helper (called by git as `dm git-credential get`)").get(),
            access: Access::LocalWrite,
            ai: false,
            input: || {
                object(vec![
                    schema::project(),
                    string("protocol", "https", false),
                    string("host", dm_core::text!("ホスト", "Host").get(), true),
                    string("path", dm_core::text!("パス（credential.useHttpPath）", "Path (credential.useHttpPath)").get(), false),
                ])
            },
            handler: git_credential,
        },
    ]
}

// ---------------------------------------------------------------- 設定の読み取り

fn cloud<'a>(p: &'a Project, id: &str) -> Result<&'a CloudFile> {
    p.clouds.get(id).ok_or_else(|| {
        Error::not_found(dm_core::tr!(
            "クラウド {id}（clouds/{id}.toml）がありません",
            "Cloud {id} (clouds/{id}.toml) does not exist"
        ))
    })
}

fn setting(c: &CloudFile, key: &str) -> Option<String> {
    c.settings.get(key).and_then(|v| v.as_str()).map(str::to_string)
}

fn auth_str(f: &ForgeFile, key: &str) -> Option<String> {
    f.auth.get(key).and_then(|v| v.as_str()).map(str::to_string)
}

pub(crate) fn method(f: &ForgeFile) -> String {
    auth_str(f, "method").unwrap_or_else(|| "git-credential".into())
}

fn credentials_dir(ctx: &Context) -> PathBuf {
    ctx.ws.state_dir.join("credentials")
}

fn entra(ctx: &Context, c: &CloudFile, id: &str) -> Result<Entra> {
    let tenant = setting(c, "tenant_id").ok_or_else(|| {
        Error::invalid(dm_core::tr!("clouds/{id}.toml に tenant_id がありません", "clouds/{id}.toml has no tenant_id"))
    })?;
    let client = setting(c, "client_id").ok_or_else(|| {
        Error::invalid(dm_core::tr!("clouds/{id}.toml に client_id（組織で登録したパブリッククライアントのアプリケーション ID）がありません", "clouds/{id}.toml has no client_id (the application ID of the public client registered by your organization)"
        ))
    })?;
    let dir = credentials_dir(ctx);
    let e = Entra::new(&tenant, &client, setting(c, "authority").as_deref(), &dir);
    // リフレッシュトークンの保存先（docs/adr/0010）。既定は OS のキーストア
    match setting(c, "credential_store").as_deref() {
        None | Some("os") => Ok(e),
        Some("file") => Ok(e.with_keystore(dm_cloud::keystore::Keystore::file(&dir))),
        Some(other) => Err(Error::invalid(dm_core::tr!(
            "clouds/{id}.toml の credential_store は os か file です（{other}）",
            "credential_store in clouds/{id}.toml must be os or file ({other})"
        ))),
    }
}

fn sso(c: &CloudFile, id: &str) -> Result<SsoSession> {
    let name = setting(c, "sso_session").ok_or_else(|| {
        Error::invalid(dm_core::tr!(
            "clouds/{id}.toml に sso_session（~/.aws/config の sso-session 名）がありません",
            "clouds/{id}.toml has no sso_session (the sso-session name in ~/.aws/config)"
        ))
    })?;
    // sso_start_url があればクラウドの定義だけで作る（~/.aws/config がなくてもよい）。キャッシュは AWS CLI と共有する
    let mut s = match setting(c, "sso_start_url") {
        Some(url) => {
            let region = setting(c, "sso_region").or_else(|| setting(c, "region")).ok_or_else(|| {
                Error::invalid(dm_core::tr!(
                    "clouds/{id}.toml に sso_region がありません",
                    "clouds/{id}.toml has no sso_region"
                ))
            })?;
            let cache = dm_cloud::home_dir().map(|h| h.join(".aws").join("sso").join("cache")).unwrap_or_default();
            SsoSession::new(&name, &url, &region, cache)
        }
        None => SsoSession::from_config(&name)?,
    };
    if let Some(u) = setting(c, "oidc_url") {
        s.oidc_url = u;
    }
    if let Some(u) = setting(c, "portal_url") {
        s.portal_url = u;
    }
    Ok(s)
}

/// AWS の一時認証情報（CI の Web ID → IAM Identity Center → 環境変数のアクセスキーの順）。
pub(crate) fn aws_credentials(
    ctx: &Context,
    p: &Project,
    cloud_id: &str,
    role: Option<&str>,
) -> Result<AwsCredentials> {
    let _ = ctx;
    let c = cloud(p, cloud_id)?;
    if c.kind != CloudKind::Aws {
        return Err(Error::invalid(dm_core::tr!(
            "クラウド {cloud_id} は AWS ではありません",
            "Cloud {cloud_id} is not AWS"
        )));
    }
    let region = setting(c, "region").unwrap_or_else(|| "us-east-1".into());
    let sts_host = format!("sts.{region}.amazonaws.com");
    if let Some(creds) =
        aws::web_identity_credentials(&Client::new(vec![sts_host]), &region, setting(c, "sts_url").as_deref())?
    {
        return Ok(creds);
    }
    if setting(c, "sso_session").is_some() {
        let s = sso(c, cloud_id)?;
        let account = setting(c, "account_id").ok_or_else(|| {
            Error::invalid(dm_core::tr!(
                "clouds/{cloud_id}.toml に account_id がありません",
                "clouds/{cloud_id}.toml has no account_id"
            ))
        })?;
        let role = role.map(str::to_string).or_else(|| setting(c, "role")).ok_or_else(|| {
            Error::invalid(
                dm_core::text!(
                    "使うロール（forges の auth.role または clouds の role）を指定してください",
                    "Specify the role to use (auth.role in forges or role in clouds)"
                )
                .get(),
            )
        })?;
        return s.role_credentials(&Client::new(s.allowed_hosts()), &account, &role);
    }
    aws::env_credentials().ok_or_else(|| {
        Error::denied(dm_core::tr!("AWS（{cloud_id}）の認証情報がありません。clouds/{cloud_id}.toml に sso_session を指定し、`dm auth login` を実行してください", "No AWS ({cloud_id}) credentials. Set sso_session in clouds/{cloud_id}.toml and run `dm auth login`"))
    })
}

fn entra_token(ctx: &Context, p: &Project, cloud_id: &str, scope: &str) -> Result<Secret> {
    let c = cloud(p, cloud_id)?;
    if c.kind != CloudKind::Azure {
        return Err(Error::invalid(dm_core::tr!(
            "クラウド {cloud_id} は Azure ではありません",
            "Cloud {cloud_id} is not Azure"
        )));
    }
    let e = entra(ctx, c, cloud_id)?;
    e.access_token(&Client::new(e.allowed_hosts()), scope)
}

fn require_cloud(f: &ForgeFile, forge_id: &str) -> Result<String> {
    auth_str(f, "cloud").ok_or_else(|| {
        Error::invalid(dm_core::tr!(
            "forges/{forge_id}.toml の auth に cloud がありません",
            "auth in forges/{forge_id}.toml has no cloud"
        ))
    })
}

fn token_from_env(f: &ForgeFile, forge_id: &str) -> Result<Secret> {
    let var = auth_str(f, "env").ok_or_else(|| {
        Error::invalid(dm_core::tr!(
            "forges/{forge_id}.toml の auth に env（トークンを入れた環境変数名）がありません",
            "auth in forges/{forge_id}.toml has no env (the name of the environment variable holding the token)"
        ))
    })?;
    std::env::var(&var).ok().filter(|v| !v.is_empty()).map(Secret::new).ok_or_else(|| {
        Error::denied(dm_core::tr!("環境変数 {var} にトークンがありません", "Environment variable {var} has no token"))
    })
}

/// ユーザーの git の資格情報ヘルパーから取得する（`git credential fill`）。
fn git_credential_fill(ctx: &Context, host: &str, path: Option<&str>) -> Result<(String, Secret)> {
    let git = crate::ops::git_tool(ctx);
    let program = git.resolve()?;
    let mut child = Command::new(program)
        .args(["credential", "fill"])
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            Error::tool(dm_core::tr!(
                "git credential fill を実行できません: {e}",
                "Cannot run git credential fill: {e}"
            ))
        })?;
    let mut input = format!("protocol=https\nhost={host}\n");
    if let Some(p) = path {
        input.push_str(&format!("path={p}\n"));
    }
    input.push('\n');
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input.as_bytes());
    }
    let out = child.wait_with_output().map_err(|e| Error::tool(e.to_string()))?;
    if !out.status.success() {
        return Err(Error::denied(dm_core::tr!(
            "git の資格情報ヘルパーから {host} の資格情報を取得できません",
            "Cannot get credentials for {host} from the git credential helper"
        )));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let field = |k: &str| text.lines().find_map(|l| l.strip_prefix(&format!("{k}="))).map(str::to_string);
    let password = field("password")
        .ok_or_else(|| Error::denied(dm_core::tr!("{host} の資格情報がありません", "No credentials for {host}")))?;
    Ok((field("username").unwrap_or_default(), Secret::new(password)))
}

/// git ホスティングの API の認証情報。
pub(crate) fn forge_credential(ctx: &Context, p: &Project, forge_id: &str) -> Result<Credential> {
    let f = p.forges.get(forge_id).ok_or_else(|| {
        Error::not_found(dm_core::tr!(
            "Forge 接続 {forge_id} がありません",
            "Forge connection {forge_id} does not exist"
        ))
    })?;
    match method(f).as_str() {
        "entra" => Ok(Credential::Bearer(entra_token(ctx, p, &require_cloud(f, forge_id)?, AZURE_DEVOPS_SCOPE)?)),
        "sigv4" => {
            Ok(Credential::Aws(aws_credentials(ctx, p, &require_cloud(f, forge_id)?, auth_str(f, "role").as_deref())?))
        }
        "token" | "pat" => {
            let t = token_from_env(f, forge_id)?;
            Ok(match f.kind {
                ForgeKind::AzureDevops | ForgeKind::Bitbucket => {
                    Credential::Basic { user: auth_str(f, "user").unwrap_or_default(), password: t }
                }
                _ => Credential::Bearer(t),
            })
        }
        "git-credential" => {
            let host = f
                .base_url
                .as_deref()
                .and_then(dm_http::parse_url)
                .map(|(_, h)| h)
                .unwrap_or_else(|| if f.kind == ForgeKind::Github { "github.com".into() } else { String::new() });
            if host.is_empty() {
                return Err(Error::invalid(dm_core::tr!(
                    "forges/{forge_id}.toml に base_url がありません",
                    "forges/{forge_id}.toml has no base_url"
                )));
            }
            let (user, password) = git_credential_fill(ctx, &host, None)?;
            Ok(match f.kind {
                ForgeKind::Github => Credential::Bearer(password),
                _ => Credential::Basic { user, password },
            })
        }
        other => Err(Error::invalid(dm_core::tr!(
            "forges/{forge_id}.toml の auth.method = {other:?} では API を使えません（entra / sigv4 / token / git-credential）",
            "The API cannot be used with auth.method = {other:?} in forges/{forge_id}.toml (entra / sigv4 / token / git-credential)"
        ))),
    }
}

/// git ホスティングの API 用の HTTP クライアント。
pub(crate) fn forge_client(p: &Project, forge_id: &str) -> Result<Client> {
    let f = p.forges.get(forge_id).ok_or_else(|| {
        Error::not_found(dm_core::tr!(
            "Forge 接続 {forge_id} がありません",
            "Forge connection {forge_id} does not exist"
        ))
    })?;
    Ok(Client::new(dm_forge::api::api_hosts(f)))
}

// ---------------------------------------------------------------- コンテナレジストリ

/// レジストリへの接続（`registries/<id>.toml` の auth から資格情報を作る）。
pub(crate) fn registry(ctx: &Context, p: &Project, id: &str) -> Result<dm_oci::Registry> {
    let r = p.registries.get(id).ok_or_else(|| {
        Error::not_found(dm_core::tr!(
            "レジストリ {id}（registries/{id}.toml）がありません",
            "Registry {id} (registries/{id}.toml) does not exist"
        ))
    })?;
    let get = |k: &str| r.auth.get(k).and_then(|v| v.as_str()).map(str::to_string);
    let need_cloud = || {
        get("cloud").ok_or_else(|| {
            Error::invalid(dm_core::tr!(
                "registries/{id}.toml の auth に cloud がありません",
                "auth in registries/{id}.toml has no cloud"
            ))
        })
    };
    let creds = match get("method").as_deref().unwrap_or("none") {
        "none" => dm_oci::Credentials::Anonymous,
        "token" => {
            let var = get("env").ok_or_else(|| {
                Error::invalid(dm_core::tr!(
                    "registries/{id}.toml の auth に env（トークンを入れた環境変数名）がありません",
                    "auth in registries/{id}.toml has no env (the name of the environment variable holding the token)"
                ))
            })?;
            let token = std::env::var(&var).ok().filter(|v| !v.is_empty()).ok_or_else(|| {
                Error::denied(dm_core::tr!(
                    "環境変数 {var} にトークンがありません",
                    "Environment variable {var} has no token"
                ))
            })?;
            dm_oci::Credentials::Basic {
                user: get("user").unwrap_or_else(|| "token".into()),
                password: Secret::new(token),
            }
        }
        "ecr" => {
            let cloud_id = need_cloud()?;
            let region = get("region")
                .or_else(|| cloud(p, &cloud_id).ok().and_then(|c| setting(c, "region")))
                .ok_or_else(|| {
                    Error::invalid(dm_core::tr!(
                        "registries/{id}.toml の auth に region がありません",
                        "auth in registries/{id}.toml has no region"
                    ))
                })?;
            let creds = aws_credentials(ctx, p, &cloud_id, get("role").as_deref())?;
            let http = Client::new(vec![dm_cloud::registry::ecr_api_host(&region)]);
            let (user, password) = dm_cloud::registry::ecr_credentials(&http, &creds, &region, None)?;
            dm_oci::Credentials::Basic { user, password }
        }
        "acr" => {
            let cloud_id = need_cloud()?;
            let tenant = cloud(p, &cloud_id).ok().and_then(|c| setting(c, "tenant_id")).ok_or_else(|| {
                Error::invalid(dm_core::tr!(
                    "clouds/{cloud_id}.toml に tenant_id がありません",
                    "clouds/{cloud_id}.toml has no tenant_id"
                ))
            })?;
            let aad = entra_token(ctx, p, &cloud_id, dm_cloud::registry::ACR_SCOPE)?;
            let host = dm_http::parse_url(&r.url).map(|(_, h)| h).unwrap_or_default();
            let rt = dm_cloud::registry::acr_refresh_token(&Client::new(vec![host]), &r.url, &tenant, &aad)?;
            dm_oci::Credentials::Basic { user: dm_cloud::registry::ACR_USER.into(), password: rt }
        }
        other => {
            return Err(Error::invalid(dm_core::tr!(
                "registries/{id}.toml の auth.method = {other:?} は使えません（ecr / acr / token / none）",
                "auth.method = {other:?} in registries/{id}.toml cannot be used (ecr / acr / token / none)"
            )));
        }
    };
    Ok(dm_oci::Registry::new(&r.url, creds, &r.token_hosts)?.with_blob_hosts(&r.blob_hosts))
}

// ---------------------------------------------------------------- git の資格情報ヘルパー

/// push / ls-remote のときに付ける git の設定（dm を資格情報ヘルパーにする）。dm が扱わない方式なら空。
pub(crate) fn git_helper_config(ctx: &Context, p: &Project, forge_id: &str) -> Vec<String> {
    let Some(f) = p.forges.get(forge_id) else { return Vec::new() };
    if !matches!(method(f).as_str(), "entra" | "sigv4" | "token" | "pat") {
        return Vec::new();
    }
    let Some(exe) = dm_exe() else { return Vec::new() };
    let q = |s: &str| format!("'{}'", s.replace('\\', "/").replace('\'', "'\\''"));
    vec![
        // ユーザーのヘルパーより先に dm を使う（空の値で一覧を空にしてから追加する）
        "credential.helper=".into(),
        format!(
            "credential.helper=!{} -w {} -p {} git-credential",
            q(&exe.to_string_lossy()),
            q(&ctx.ws.file.to_string_lossy()),
            q(p.id())
        ),
        // CodeCommit は資格情報がリポジトリのパスごとに違う
        "credential.useHttpPath=true".into(),
    ]
}

/// git の子プロセス（とその先の dm）に渡す環境変数。
pub(crate) fn git_helper_env(p: &Project, forge_id: &str) -> Vec<String> {
    let mut v: Vec<String> = [
        "AWS_CONFIG_FILE",
        "AWS_ROLE_ARN",
        "AWS_WEB_IDENTITY_TOKEN_FILE",
        "AWS_ROLE_SESSION_NAME",
        "AWS_ACCESS_KEY_ID",
        "AWS_SECRET_ACCESS_KEY",
        "AWS_SESSION_TOKEN",
        "AZURE_CLIENT_ID",
        "AZURE_TENANT_ID",
        "AZURE_FEDERATED_TOKEN_FILE",
        "DM_ACTOR",
        "DM_ACTOR_ID",
        "HTTPS_PROXY",
        "https_proxy",
        "NO_PROXY",
        "no_proxy",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    if let Some(var) = p.forges.get(forge_id).and_then(|f| auth_str(f, "env")) {
        v.push(var);
    }
    v
}

/// dm の実行ファイル（`DM_EXE`、または実行中のプログラムと同じ場所の dm）。
fn dm_exe() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("DM_EXE").map(PathBuf::from).filter(|p| p.is_file()) {
        return Some(p);
    }
    let name = if cfg!(windows) { "dm.exe" } else { "dm" };
    let cur = std::env::current_exe().ok()?;
    let dir = cur.parent()?;
    [dir.join(name), dir.parent()?.join(name)].into_iter().find(|p| p.is_file())
}

/// リモート URL のホストとパスから、どの Forge 接続の資格情報を出すかを決める。
fn forge_for(p: &Project, host: &str, path: Option<&str>) -> Option<(String, String)> {
    let path = path.map(|s| s.trim_matches('/').to_string());
    for app in &p.apps {
        for repo in &app.def.repos {
            for r in &repo.remotes {
                let Some(f) = p.forges.get(&r.forge) else { continue };
                let Ok(url) = dm_forge::remote_def_url(f, r, &p.root) else { continue };
                let Some((_, h)) = dm_http::parse_url(&url) else { continue };
                if !h.eq_ignore_ascii_case(host) {
                    continue;
                }
                let url_path = url
                    .split_once("://")
                    .and_then(|(_, rest)| rest.split_once('/'))
                    .map(|(_, p)| p.trim_matches('/').to_string())
                    .unwrap_or_default();
                if path.as_ref().is_none_or(|want| *want == url_path) {
                    return Some((r.forge.clone(), url_path));
                }
            }
        }
    }
    None
}

fn git_credential(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    if opt(input, "protocol").is_some_and(|x| x != "https") {
        return Err(Error::denied(
            dm_core::text!("https 以外には資格情報を渡しません", "Credentials are only passed over https").get(),
        ));
    }
    let host = req(input, "host")?;
    let (forge_id, path) = forge_for(&p, host, opt(input, "path")).ok_or_else(|| {
        Error::not_found(dm_core::tr!(
            "{host} はこのプロジェクトのリモートではありません",
            "{host} is not a remote of this project"
        ))
    })?;
    let f = &p.forges[&forge_id];
    let (username, password) = match method(f).as_str() {
        "entra" => ("dm".to_string(), entra_token(ctx, &p, &require_cloud(f, &forge_id)?, AZURE_DEVOPS_SCOPE)?),
        "sigv4" => {
            let creds = aws_credentials(ctx, &p, &require_cloud(f, &forge_id)?, auth_str(f, "role").as_deref())?;
            let region = f.region.clone().unwrap_or_default();
            dm_cloud::sigv4::codecommit_git_credentials(
                &creds,
                host,
                &format!("/{path}"),
                &region,
                dm_core::time::now_secs(),
            )
        }
        "token" | "pat" => {
            let user = auth_str(f, "user")
                .unwrap_or_else(|| if f.kind == ForgeKind::Github { "x-access-token".into() } else { "dm".into() });
            (user, token_from_env(f, &forge_id)?)
        }
        other => {
            return Err(Error::invalid(dm_core::tr!(
                "auth.method = {other:?} の資格情報は dm からは渡しません",
                "dm does not pass credentials for auth.method = {other:?}"
            )));
        }
    };
    Ok(json!({ "forge": forge_id, "username": username, "password": password.expose() }))
}

// ---------------------------------------------------------------- サインイン

fn auth_status(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let clouds: Vec<Value> = p
        .clouds
        .iter()
        .map(|(id, c)| {
            let status = match c.kind {
                CloudKind::Aws => match setting(c, "sso_session") {
                    Some(_) => sso(c, id).map(|s| s.status()).unwrap_or_else(|e| json!({ "error": e.message })),
                    None => json!({ "logged_in": aws::env_credentials().is_some(), "source": "env" }),
                },
                CloudKind::Azure => {
                    entra(ctx, c, id).map(|e| e.status()).unwrap_or_else(|e| json!({ "error": e.message }))
                }
            };
            json!({ "cloud": id, "kind": c.kind, "status": status })
        })
        .collect();
    let forges: Vec<Value> = p
        .forges
        .iter()
        .map(|(id, f)| {
            json!({
                "forge": id,
                "kind": f.kind.as_str(),
                "method": method(f),
                "cloud": auth_str(f, "cloud"),
                "pull_requests": dm_forge::api::supports_pull_requests(f.kind),
                "git_helper": matches!(method(f).as_str(), "entra" | "sigv4" | "token" | "pat"),
            })
        })
        .collect();
    Ok(json!({ "project": p.id(), "clouds": clouds, "forges": forges }))
}

fn auth_login(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let id = req(input, "cloud")?;
    let c = cloud(&p, id)?;
    match c.kind {
        CloudKind::Aws => {
            let s = sso(c, id)?;
            s.login(&Client::new(s.allowed_hosts()), &|m| (ctx.notify)(m))?;
            Ok(json!({ "cloud": id, "logged_in": true, "status": s.status() }))
        }
        CloudKind::Azure => {
            let e = entra(ctx, c, id)?;
            let scope = opt(input, "scope").unwrap_or(AZURE_DEVOPS_SCOPE);
            e.login(&Client::new(e.allowed_hosts()), scope, &|m| (ctx.notify)(m))?;
            Ok(json!({ "cloud": id, "logged_in": true, "status": e.status() }))
        }
    }
}

fn auth_logout(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let id = req(input, "cloud")?;
    let c = cloud(&p, id)?;
    let removed = match c.kind {
        CloudKind::Aws => sso(c, id)?.logout()?,
        CloudKind::Azure => entra(ctx, c, id)?.logout()?,
    };
    Ok(json!({ "cloud": id, "removed": removed }))
}
