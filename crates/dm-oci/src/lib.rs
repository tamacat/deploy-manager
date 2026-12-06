//! OCI イメージの push とタグの付け替え（docs/design.md 5.5、docs/adr/0004、0011）。
//!
//! - ビルドしたイメージは OCI のアーカイブ（[`archive`]）として受け取り、レジストリへ blob とマニフェストを送る
//! - 環境への昇格は、同じ digest のマニフェストに環境のタグを付けるだけ（作り直さない）
//! - レジストリとの通信は OCI Distribution API を直接呼ぶ。認証は 401 の `WWW-Authenticate` に従う
//!   （Bearer: トークンサービスから取得、Basic: そのまま送る）。資格情報の取得（ECR / ACR など）は呼び出し側
//! - 観測（docs/adr/0012）: タグの一覧、タグの digest、イメージのラベル（設定の blob）を読む

pub mod archive;

use dm_core::{Error, Result};
use dm_http::{Client, Request, Response, Secret};
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::time::Duration;

pub const MEDIA_OCI_MANIFEST: &str = "application/vnd.oci.image.manifest.v1+json";
pub const MEDIA_OCI_INDEX: &str = "application/vnd.oci.image.index.v1+json";
pub const MEDIA_DOCKER_MANIFEST: &str = "application/vnd.docker.distribution.manifest.v2+json";
pub const MEDIA_DOCKER_LIST: &str = "application/vnd.docker.distribution.manifest.list.v2+json";
const ACCEPT: &str = "application/vnd.oci.image.manifest.v1+json, application/vnd.oci.image.index.v1+json, application/vnd.docker.distribution.manifest.v2+json, application/vnd.docker.distribution.manifest.list.v2+json";
/// レイヤーのアップロードは大きいことがあるため、全体のタイムアウトを長くする
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// blob の記述子。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Descriptor {
    pub media_type: String,
    pub digest: String,
    pub size: u64,
}

impl Descriptor {
    fn from_json(v: &serde_json::Value) -> Option<Descriptor> {
        let digest = v["digest"].as_str().filter(|d| valid_digest(d))?.to_string();
        Some(Descriptor {
            media_type: v["mediaType"].as_str().unwrap_or_default().to_string(),
            digest,
            size: v["size"].as_u64()?,
        })
    }
}

pub fn sha256_digest(data: &[u8]) -> String {
    let h = Sha256::digest(data);
    let mut s = String::from("sha256:");
    for b in h {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// `sha256:<64 桁の 16 進>`
pub fn valid_digest(d: &str) -> bool {
    d.strip_prefix("sha256:")
        .is_some_and(|h| h.len() == 64 && h.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)))
}

/// レジストリ上のリポジトリ名（`[a-z0-9]+([._-][a-z0-9]+)*` を `/` でつないだもの）。
pub fn valid_repository(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && name.split('/').all(|part| {
            !part.is_empty()
                && part.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'_' | b'-'))
                && part.as_bytes()[0].is_ascii_alphanumeric()
                && part.as_bytes()[part.len() - 1].is_ascii_alphanumeric()
        })
}

/// タグ（`[A-Za-z0-9_][A-Za-z0-9._-]{0,127}`）。
pub fn valid_tag(tag: &str) -> bool {
    !tag.is_empty()
        && tag.len() <= 128
        && (tag.as_bytes()[0].is_ascii_alphanumeric() || tag.as_bytes()[0] == b'_')
        && tag.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
}

/// レジストリの資格情報。
#[derive(Debug, Clone)]
pub enum Credentials {
    Anonymous,
    /// ユーザー名とパスワード（ECR は `AWS` と認可トークン、ACR は既定の GUID とリフレッシュトークン、GHCR はユーザー名と PAT）
    Basic {
        user: String,
        password: Secret,
    },
}

/// レジストリ 1 つへの接続。
pub struct Registry {
    base: String,
    host: String,
    client: Client,
    upload: Client,
    creds: Credentials,
    /// スコープ → Authorization ヘッダーの値
    auth: RefCell<BTreeMap<String, Secret>>,
    /// blob の取得でリダイレクトされる先（CDN）。認証ヘッダーは付けない
    blob_redirect: Option<Client>,
}

/// イメージの情報（観測用）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ImageInfo {
    /// タグが指すマニフェスト（index のこともある）の digest
    pub digest: String,
    pub media_type: String,
    /// index の場合に選んだプラットフォームのマニフェストの digest
    pub platform_digest: Option<String>,
    /// 設定の `created`
    pub created: Option<String>,
    /// 設定の `Labels`
    pub labels: BTreeMap<String, String>,
}

impl Registry {
    /// `url` は `https://<host>`（テストでは `http://127.0.0.1:<port>`）。
    /// `token_hosts` はトークンサービスがレジストリと別のホストにある場合に許可するホスト。
    pub fn new(url: &str, creds: Credentials, token_hosts: &[String]) -> Result<Registry> {
        let base = url.trim_end_matches('/').to_string();
        let (_, host) = dm_http::parse_url(&base).ok_or_else(|| {
            Error::invalid(dm_core::tr!("レジストリの URL {url:?} は使えません", "Registry URL {url:?} cannot be used"))
        })?;
        let mut hosts = vec![host.clone()];
        hosts.extend(token_hosts.iter().cloned());
        Ok(Registry {
            base,
            host,
            client: Client::new(hosts.clone()),
            upload: Client::with_timeout(hosts, UPLOAD_TIMEOUT),
            creds,
            auth: RefCell::new(BTreeMap::new()),
            blob_redirect: None,
        })
    }

    /// blob の取得でリダイレクトされる先（CDN）のホストを許可する（Docker Hub など）。
    pub fn with_blob_hosts(mut self, hosts: &[String]) -> Registry {
        if !hosts.is_empty() {
            self.blob_redirect = Some(Client::new(hosts.to_vec()));
        }
        self
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    /// 表示用の参照（`<host>/<repository>@<digest>` など）。
    pub fn reference(&self, repo: &str, suffix: &str) -> String {
        let authority = self.base.split_once("://").map(|(_, r)| r).unwrap_or(&self.base);
        format!("{authority}/{repo}{suffix}")
    }

    fn url(&self, repo: &str, rest: &str) -> String {
        format!("{}/v2/{repo}/{rest}", self.base)
    }

    fn send(&self, client: &Client, req: &Request, scope: &str) -> Result<Response> {
        let cached = self.auth.borrow().get(scope).cloned();
        let with = |a: Option<&Secret>| match a {
            Some(h) => req.clone().secret_header("Authorization", h.clone()),
            None => req.clone(),
        };
        let resp = client.send(&with(cached.as_ref()))?;
        if resp.status != 401 {
            return Ok(resp);
        }
        let header = self.authorize(resp.header("WWW-Authenticate").unwrap_or(""), scope)?;
        self.auth.borrow_mut().insert(scope.to_string(), header.clone());
        client.send(&with(Some(&header)))
    }

    fn authorize(&self, challenge: &str, scope: &str) -> Result<Secret> {
        let (scheme, params) = parse_challenge(challenge);
        match scheme.to_ascii_lowercase().as_str() {
            "bearer" => {
                let realm = params.get("realm").ok_or_else(|| {
                    Error::tool(dm_core::tr!(
                        "{}: 認証の要求に realm がありません",
                        "{}: the authentication challenge has no realm",
                        self.host
                    ))
                })?;
                let mut url = format!(
                    "{realm}{}scope={}",
                    if realm.contains('?') { '&' } else { '?' },
                    dm_http::url_encode(scope)
                );
                if let Some(service) = params.get("service") {
                    url.push_str(&format!("&service={}", dm_http::url_encode(service)));
                }
                let mut req = Request::get(url);
                if let Credentials::Basic { user, password } = &self.creds {
                    req = req.basic(user, password);
                }
                let v = self
                    .client
                    .send(&req)?
                    .error_for_status(&dm_core::tr!("{} のトークン", "Token for {}", self.host))?
                    .json()?;
                let token = v["token"].as_str().or(v["access_token"].as_str()).ok_or_else(|| {
                    Error::tool(dm_core::tr!(
                        "{}: トークンの応答に token がありません",
                        "{}: the token response has no token",
                        self.host
                    ))
                })?;
                Ok(Secret::new(format!("Bearer {token}")))
            }
            "basic" | "" => match &self.creds {
                Credentials::Basic { user, password } => Ok(Secret::new(format!(
                    "Basic {}",
                    dm_http::base64(format!("{user}:{}", password.expose()).as_bytes())
                ))),
                Credentials::Anonymous => Err(Error::denied(dm_core::tr!(
                    "{} は認証が必要です（registries の auth を確認してください）",
                    "{} requires authentication (check auth in registries)",
                    self.host
                ))),
            },
            other => Err(Error::denied(dm_core::tr!(
                "{}: 認証方式 {other} は扱えません",
                "{}: authentication scheme {other} is not supported",
                self.host
            ))),
        }
    }

    fn scope(repo: &str, push: bool) -> String {
        format!("repository:{repo}:{}", if push { "pull,push" } else { "pull" })
    }

    /// タグまたは digest が指すマニフェストの digest（無ければ None）。
    pub fn manifest_digest(&self, repo: &str, reference: &str) -> Result<Option<String>> {
        let req = Request::new("HEAD", self.url(repo, &format!("manifests/{reference}"))).header("Accept", ACCEPT);
        let resp = self.send(&self.client, &req, &Registry::scope(repo, false))?;
        if resp.status == 404 {
            return Ok(None);
        }
        let resp = resp.error_for_status(&dm_core::tr!(
            "{} のマニフェスト",
            "Manifest of {}",
            self.reference(repo, &format!(":{reference}"))
        ))?;
        match resp.header("Docker-Content-Digest").filter(|d| valid_digest(d)) {
            Some(d) => Ok(Some(d.to_string())),
            None => Ok(self.get_manifest(repo, reference)?.map(|(_, body)| sha256_digest(&body))),
        }
    }

    /// マニフェストの種類と本文（無ければ None）。
    pub fn get_manifest(&self, repo: &str, reference: &str) -> Result<Option<(String, Vec<u8>)>> {
        let req = Request::get(self.url(repo, &format!("manifests/{reference}"))).header("Accept", ACCEPT);
        let resp = self.send(&self.client, &req, &Registry::scope(repo, false))?;
        if resp.status == 404 {
            return Ok(None);
        }
        let resp = resp.error_for_status(&dm_core::tr!(
            "{} のマニフェスト",
            "Manifest of {}",
            self.reference(repo, &format!(":{reference}"))
        ))?;
        let media = resp.header("Content-Type").unwrap_or(MEDIA_OCI_MANIFEST).to_string();
        Ok(Some((media, resp.body)))
    }

    pub fn blob_exists(&self, repo: &str, digest: &str) -> Result<bool> {
        let req = Request::new("HEAD", self.url(repo, &format!("blobs/{digest}")));
        let resp = self.send(&self.client, &req, &Registry::scope(repo, true))?;
        match resp.status {
            200 => Ok(true),
            404 => Ok(false),
            _ => resp.error_for_status(&format!("blob {digest}")).map(|_| false),
        }
    }

    /// blob を 1 回の PUT で送る（POST でアップロードを始め、Location に digest を付けて PUT する）。
    pub fn upload_blob(&self, repo: &str, digest: &str, data: Vec<u8>) -> Result<()> {
        let scope = Registry::scope(repo, true);
        let start = Request::new("POST", self.url(repo, "blobs/uploads/")).header("Content-Length", "0");
        let resp = self.send(&self.client, &start, &scope)?.error_for_status(&dm_core::tr!(
            "{} へのアップロードの開始",
            "Starting the upload to {}",
            self.reference(repo, "")
        ))?;
        let location = resp.header("Location").ok_or_else(|| {
            Error::tool(dm_core::tr!(
                "{}: アップロードの応答に Location がありません",
                "{}: the upload response has no Location",
                self.host
            ))
        })?;
        let mut url = if location.starts_with("http://") || location.starts_with("https://") {
            location.to_string()
        } else if location.starts_with('/') {
            format!("{}{location}", self.base)
        } else {
            return Err(Error::tool(dm_core::tr!(
                "{}: アップロードの Location {location:?} を扱えません",
                "{}: cannot handle the upload Location {location:?}",
                self.host
            )));
        };
        url.push(if url.contains('?') { '&' } else { '?' });
        url.push_str(&format!("digest={}", dm_http::url_encode(digest)));
        let put = Request::new("PUT", url).raw_body("application/octet-stream", data);
        self.send(&self.upload, &put, &scope)?
            .error_for_status(&dm_core::tr!("blob {digest} のアップロード", "Uploading blob {digest}"))?;
        Ok(())
    }

    /// マニフェストを送り、レジストリが返した digest を返す（本文から計算した digest と一致しなければエラー）。
    /// タグの一覧（`Link` の rel="next" をたどる）。リポジトリが無ければ空。
    pub fn list_tags(&self, repo: &str) -> Result<Vec<String>> {
        let mut out = Vec::new();
        let mut next = Some(self.url(repo, "tags/list?n=1000"));
        let mut pages = 0;
        while let Some(url) = next.take() {
            pages += 1;
            if pages > 100 {
                return Err(Error::tool(dm_core::tr!(
                    "{}: タグの一覧が多すぎます",
                    "{}: the tag list is too long",
                    self.reference(repo, "")
                )));
            }
            let resp = self.send(&self.client, &Request::get(url), &Registry::scope(repo, false))?;
            if resp.status == 404 {
                return Ok(out);
            }
            let resp =
                resp.error_for_status(&dm_core::tr!("{} のタグの一覧", "Tag list of {}", self.reference(repo, "")))?;
            if let Some(link) = resp.header("Link") {
                next = parse_next_link(link).map(|l| if l.starts_with('/') { format!("{}{l}", self.base) } else { l });
                if next.as_deref().is_some_and(|n| !n.starts_with(&self.base)) {
                    return Err(Error::denied(dm_core::tr!(
                        "{}: タグの一覧の次のページが別のホストです",
                        "{}: the next page of the tag list is on another host",
                        self.host
                    )));
                }
            }
            let v = resp.json()?;
            out.extend(v["tags"].as_array().into_iter().flatten().filter_map(|t| t.as_str().map(str::to_string)));
        }
        Ok(out)
    }

    /// blob を取得し、digest を確かめる。CDN へのリダイレクトは `with_blob_hosts` で許可したホストだけたどる。
    pub fn get_blob(&self, repo: &str, digest: &str) -> Result<Vec<u8>> {
        if !valid_digest(digest) {
            return Err(Error::invalid(dm_core::tr!(
                "digest {digest:?} は使えません",
                "digest {digest:?} cannot be used"
            )));
        }
        let resp = self.send(
            &self.client,
            &Request::get(self.url(repo, &format!("blobs/{digest}"))),
            &Registry::scope(repo, false),
        )?;
        let body = if matches!(resp.status, 301 | 302 | 303 | 307 | 308) {
            let location = resp.header("Location").ok_or_else(|| {
                Error::tool(dm_core::tr!(
                    "{}: blob のリダイレクトに Location がありません",
                    "{}: the blob redirect has no Location",
                    self.host
                ))
            })?;
            let location =
                if location.starts_with('/') { format!("{}{location}", self.base) } else { location.to_string() };
            let client = self.blob_redirect.as_ref().ok_or_else(|| {
                let host = dm_http::parse_url(&location).map(|(_, h)| h).unwrap_or_default();
                Error::denied(dm_core::tr!(
                    "{}: blob が {host} へリダイレクトされました（registries の blob_hosts で許可してください）",
                    "{}: the blob was redirected to {host} (allow it with blob_hosts in registries)",
                    self.host
                ))
            })?;
            client.send(&Request::get(location))?.error_for_status(&format!("blob {digest}"))?.body
        } else {
            resp.error_for_status(&format!("blob {digest}"))?.body
        };
        if sha256_digest(&body) != digest {
            return Err(Error::tool(dm_core::tr!(
                "{}: blob {digest} の内容が digest と一致しません",
                "{}: the content of blob {digest} does not match its digest",
                self.host
            )));
        }
        Ok(body)
    }

    /// タグ（または digest）のイメージの digest・ラベル。index の場合は `linux/amd64`（無ければ先頭）のマニフェストを見る。
    pub fn image_info(&self, repo: &str, reference: &str) -> Result<Option<ImageInfo>> {
        let Some((media, body)) = self.get_manifest(repo, reference)? else { return Ok(None) };
        let digest = sha256_digest(&body);
        let v: serde_json::Value = serde_json::from_slice(&body).map_err(|e| {
            Error::tool(dm_core::tr!(
                "{}: マニフェストを読めません: {e}",
                "{}: cannot read the manifest: {e}",
                self.reference(repo, "")
            ))
        })?;
        let media = v["mediaType"].as_str().map(str::to_string).unwrap_or(media);
        let mut platform_digest = None;
        let manifest = if media == MEDIA_OCI_INDEX || media == MEDIA_DOCKER_LIST || v["manifests"].is_array() {
            let list: Vec<&serde_json::Value> = v["manifests"].as_array().into_iter().flatten().collect();
            let pick = list
                .iter()
                .find(|m| m["platform"]["os"] == "linux" && m["platform"]["architecture"] == "amd64")
                .or_else(|| list.iter().find(|m| m["platform"]["os"].as_str().is_some_and(|o| o != "unknown")))
                .copied();
            let Some(d) = pick.and_then(|m| m["digest"].as_str()).filter(|d| valid_digest(d)) else {
                return Ok(Some(ImageInfo {
                    digest,
                    media_type: media,
                    platform_digest,
                    created: None,
                    labels: BTreeMap::new(),
                }));
            };
            platform_digest = Some(d.to_string());
            let (_, child) = self.get_manifest(repo, d)?.ok_or_else(|| {
                Error::tool(dm_core::tr!(
                    "{}: index のマニフェスト {d} がありません",
                    "{}: manifest {d} of the index is missing",
                    self.reference(repo, "")
                ))
            })?;
            serde_json::from_slice(&child).map_err(|e| {
                Error::tool(dm_core::tr!(
                    "{}: マニフェストを読めません: {e}",
                    "{}: cannot read the manifest: {e}",
                    self.reference(repo, "")
                ))
            })?
        } else {
            v
        };
        let mut info = ImageInfo { digest, media_type: media, platform_digest, created: None, labels: BTreeMap::new() };
        if let Some(cfg) = manifest["config"]["digest"].as_str().filter(|d| valid_digest(d)) {
            let blob = self.get_blob(repo, cfg)?;
            let c: serde_json::Value = serde_json::from_slice(&blob).unwrap_or_default();
            info.created = c["created"].as_str().map(str::to_string);
            if let Some(labels) = c["config"]["Labels"].as_object() {
                info.labels =
                    labels.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string()))).collect();
            }
        }
        Ok(Some(info))
    }

    pub fn put_manifest(&self, repo: &str, reference: &str, media_type: &str, body: &[u8]) -> Result<String> {
        let expected = sha256_digest(body);
        let req =
            Request::new("PUT", self.url(repo, &format!("manifests/{reference}"))).raw_body(media_type, body.to_vec());
        let resp = self.send(&self.client, &req, &Registry::scope(repo, true))?.error_for_status(&dm_core::tr!(
            "{} のマニフェストの登録",
            "Registering the manifest of {}",
            self.reference(repo, &format!(":{reference}"))
        ))?;
        if let Some(d) = resp.header("Docker-Content-Digest")
            && d != expected
        {
            return Err(Error::tool(dm_core::tr!(
                "{}: 登録したマニフェストの digest が一致しません（{d} / {expected}）",
                "{}: the digest of the registered manifest does not match ({d} / {expected})",
                self.host
            )));
        }
        Ok(expected)
    }
}

/// `Link: </v2/x/tags/list?last=a&n=10>; rel="next"` の URL。
fn parse_next_link(link: &str) -> Option<String> {
    link.split(',').find(|part| part.contains("rel=\"next\"") || part.contains("rel=next")).and_then(|part| {
        let start = part.find('<')? + 1;
        let end = part[start..].find('>')? + start;
        Some(part[start..end].to_string())
    })
}

/// `Bearer realm="...",service="...",scope="..."` を分ける（値の中のカンマを考慮する）。
fn parse_challenge(s: &str) -> (String, BTreeMap<String, String>) {
    let s = s.trim();
    let (scheme, rest) = s.split_once(' ').unwrap_or((s, ""));
    let mut params = BTreeMap::new();
    let mut chars = rest.chars().peekable();
    loop {
        while chars.peek().is_some_and(|c| *c == ',' || c.is_whitespace()) {
            chars.next();
        }
        let key: String = std::iter::from_fn(|| chars.next_if(|c| *c != '=')).collect();
        if key.is_empty() || chars.next() != Some('=') {
            break;
        }
        let mut value = String::new();
        if chars.peek() == Some(&'"') {
            chars.next();
            while let Some(c) = chars.next() {
                match c {
                    '\\' => value.extend(chars.next()),
                    '"' => break,
                    _ => value.push(c),
                }
            }
        } else {
            value = std::iter::from_fn(|| chars.next_if(|c| *c != ',')).collect::<String>().trim().to_string();
        }
        params.insert(key.trim().to_ascii_lowercase(), value);
    }
    (scheme.to_string(), params)
}

/// push の結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pushed {
    pub digest: String,
    /// 送った blob の数と大きさ
    pub uploaded: usize,
    pub uploaded_bytes: u64,
    /// レジストリに既にあった blob の数
    pub reused: usize,
}

/// アーカイブのイメージをレジストリへ送り、タグを付ける（タグが無ければ digest だけで登録する）。
pub fn push(reg: &Registry, repo: &str, archive: &archive::Archive, tags: &[String]) -> Result<Pushed> {
    check_names(repo, tags)?;
    let img = archive.image()?;
    let mut out = Pushed { digest: img.digest.clone(), uploaded: 0, uploaded_bytes: 0, reused: 0 };
    for d in img.blobs() {
        if reg.blob_exists(repo, &d.digest)? {
            out.reused += 1;
            continue;
        }
        reg.upload_blob(repo, &d.digest, archive.blob(&d.digest)?)?;
        out.uploaded += 1;
        out.uploaded_bytes += d.size;
    }
    reg.put_manifest(repo, &img.digest, &img.media_type, &img.manifest)?;
    for t in tags {
        reg.put_manifest(repo, t, &img.media_type, &img.manifest)?;
    }
    Ok(out)
}

/// レジストリにある digest のイメージにタグを付ける（環境への昇格。作り直さない）。
pub fn tag(reg: &Registry, repo: &str, digest: &str, tags: &[String]) -> Result<()> {
    check_names(repo, tags)?;
    if !valid_digest(digest) {
        return Err(Error::invalid(dm_core::tr!("digest {digest:?} は使えません", "digest {digest:?} cannot be used")));
    }
    let (media, body) = reg.get_manifest(repo, digest)?.ok_or_else(|| {
        Error::not_found(dm_core::tr!(
            "{} はレジストリにありません",
            "{} is not in the registry",
            reg.reference(repo, &format!("@{digest}"))
        ))
    })?;
    if sha256_digest(&body) != digest {
        return Err(Error::tool(dm_core::tr!(
            "{}: 取得したマニフェストが digest と一致しません",
            "{}: the fetched manifest does not match the digest",
            reg.host()
        )));
    }
    for t in tags {
        reg.put_manifest(repo, t, &media, &body)?;
    }
    Ok(())
}

fn check_names(repo: &str, tags: &[String]) -> Result<()> {
    if !valid_repository(repo) {
        return Err(Error::invalid(dm_core::tr!(
            "レジストリのリポジトリ名 {repo:?} は使えません",
            "Registry repository name {repo:?} cannot be used"
        )));
    }
    if let Some(t) = tags.iter().find(|t| !valid_tag(t)) {
        return Err(Error::invalid(dm_core::tr!("タグ {t:?} は使えません", "Tag {t:?} cannot be used")));
    }
    Ok(())
}

/// テスト用のレジストリ（メモリ上。Bearer のトークンサービスを模す）。他のクレートのテストからも使う。
pub mod mock {
    use super::sha256_digest;
    use dm_http::mock::{Reply, Server};
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    pub struct Store {
        pub blobs: BTreeMap<String, Vec<u8>>,
        /// (リポジトリ, タグまたは digest) → (種類, 本文)
        pub manifests: BTreeMap<(String, String), (String, Vec<u8>)>,
        /// blob の GET を `/cdn/<digest>` へリダイレクトする（CDN の代わり）
        pub redirect_blobs: bool,
    }

    /// ユーザー `u`、パスワード `p` でトークン `t1` を払い出すレジストリ。
    pub fn registry() -> (Server, Arc<Mutex<Store>>) {
        let store = Arc::new(Mutex::new(Store::default()));
        let s = store.clone();
        let base: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));
        let b = base.clone();
        let server = Server::start(move |req| {
            let path = req.path.clone();
            if let Some(d) = path.strip_prefix("/cdn/") {
                // CDN は認証ヘッダーを受け取らない
                if req.header("Authorization").is_some() {
                    return Reply::text(400, "auth to cdn");
                }
                return match s.lock().unwrap().blobs.get(d) {
                    Some(b) => Reply::bytes(200, "application/octet-stream", b.clone()),
                    None => Reply::text(404, ""),
                };
            }
            if path.starts_with("/token") {
                let ok = req.header("Authorization") == Some(&format!("Basic {}", dm_http::base64(b"u:p")));
                return if ok {
                    Reply::json(200, &serde_json::json!({ "token": "t1" }))
                } else {
                    Reply::text(401, "bad")
                };
            }
            if req.header("Authorization") != Some("Bearer t1") {
                let realm = format!("{}/token", b.lock().unwrap());
                return Reply::text(401, "auth").header(
                    "WWW-Authenticate",
                    format!("Bearer realm=\"{realm}\",service=\"mock\",scope=\"repository:x:pull,push\""),
                );
            }
            let mut st = s.lock().unwrap();
            let rest = path.trim_start_matches("/v2/");
            if let Some((repo, query)) = rest.split_once("/tags/list") {
                // n=2 のときだけページを分ける（Link のたどり方を確かめる）
                let mut tags: Vec<String> = st
                    .manifests
                    .keys()
                    .filter(|(r, t)| r == repo && !t.starts_with("sha256:"))
                    .map(|(_, t)| t.clone())
                    .collect();
                if tags.is_empty() {
                    return Reply::text(404, "name unknown");
                }
                tags.sort();
                let last = query.split("last=").nth(1).map(|l| l.split('&').next().unwrap_or("").to_string());
                if let Some(l) = &last {
                    tags.retain(|t| t > l);
                }
                if query.contains("n=2") && tags.len() > 2 {
                    tags.truncate(2);
                    let next = format!("</v2/{repo}/tags/list?n=2&last={}>; rel=\"next\"", tags[1]);
                    return Reply::json(200, &serde_json::json!({ "name": repo, "tags": tags })).header("Link", next);
                }
                return Reply::json(200, &serde_json::json!({ "name": repo, "tags": tags }));
            }
            if let Some((repo, tail)) = rest.split_once("/blobs/") {
                if req.method == "GET" && !tail.starts_with("uploads/") {
                    if st.redirect_blobs {
                        return Reply::text(307, "").header("Location", format!("{}/cdn/{tail}", b.lock().unwrap()));
                    }
                    return match st.blobs.get(tail) {
                        Some(body) => Reply::bytes(200, "application/octet-stream", body.clone()),
                        None => Reply::text(404, ""),
                    };
                }
                if tail.starts_with("uploads/") && req.method == "POST" {
                    return Reply::text(202, "").header("Location", format!("/v2/{repo}/blobs/uploads/u1?_state=x"));
                }
                if req.method == "PUT" {
                    let digest = tail.split("digest=").nth(1).unwrap_or("").replace("%3A", ":");
                    if sha256_digest(&req.body) != digest {
                        return Reply::text(400, "digest mismatch");
                    }
                    st.blobs.insert(digest, req.body.clone());
                    return Reply::text(201, "");
                }
                return if st.blobs.contains_key(tail) { Reply::text(200, "") } else { Reply::text(404, "") };
            }
            if let Some((repo, reference)) = rest.split_once("/manifests/") {
                let key = (repo.to_string(), reference.to_string());
                if req.method == "PUT" {
                    let d = sha256_digest(&req.body);
                    let media = req.header("Content-Type").unwrap_or("").to_string();
                    st.manifests.insert(key, (media.clone(), req.body.clone()));
                    st.manifests.insert((repo.to_string(), d.clone()), (media, req.body.clone()));
                    return Reply::text(201, "").header("Docker-Content-Digest", d);
                }
                return match st.manifests.get(&key) {
                    Some((media, body)) => {
                        Reply::bytes(200, media, body.clone()).header("Docker-Content-Digest", sha256_digest(body))
                    }
                    None => Reply::text(404, "unknown"),
                };
            }
            Reply::text(404, "no")
        });
        *base.lock().unwrap() = server.url();
        (server, store)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(valid_repository("billing/web-api"));
        assert!(!valid_repository("Billing/web-api") && !valid_repository("a//b") && !valid_repository("-a"));
        assert!(valid_tag("stage") && valid_tag("web-api.20261203-1") && !valid_tag(".x") && !valid_tag("a/b"));
        assert!(valid_digest(&sha256_digest(b"x")) && !valid_digest("sha256:abc"));
    }

    #[test]
    fn challenge() {
        let (s, p) = parse_challenge(
            r#"Bearer realm="https://auth.example/token",service="reg",scope="repository:a/b:pull,push""#,
        );
        assert_eq!(s, "Bearer");
        assert_eq!(p["realm"], "https://auth.example/token");
        assert_eq!(p["scope"], "repository:a/b:pull,push");
        assert_eq!(parse_challenge("Basic realm=\"x\"").0, "Basic");
    }

    #[test]
    fn push_and_promote() {
        let dir = std::env::temp_dir().join(format!("dm-oci-push-{}", std::process::id()));
        let (path, digest) = archive::sample::image_archive(&dir, b"layer-1");
        let a = archive::Archive::open(&path).unwrap();
        let (server, store) = mock::registry();
        let creds = Credentials::Basic { user: "u".into(), password: Secret::new("p") };
        let reg = Registry::new(&server.url(), creds, &[]).unwrap();

        let pushed = push(&reg, "billing/web-api", &a, &["dev".into()]).unwrap();
        assert_eq!(pushed.digest, digest);
        assert_eq!((pushed.uploaded, pushed.reused), (2, 0));
        assert_eq!(reg.manifest_digest("billing/web-api", "dev").unwrap().as_deref(), Some(digest.as_str()));
        // 2 回目は blob を送らない
        let again = push(&reg, "billing/web-api", &a, &[]).unwrap();
        assert_eq!((again.uploaded, again.reused), (0, 2));
        // 昇格: 同じ digest に stage のタグ
        tag(&reg, "billing/web-api", &digest, &["stage".into()]).unwrap();
        assert_eq!(reg.manifest_digest("billing/web-api", "stage").unwrap().as_deref(), Some(digest.as_str()));
        assert_eq!(reg.manifest_digest("billing/web-api", "prod").unwrap(), None);
        assert!(tag(&reg, "billing/web-api", &sha256_digest(b"none"), &["x".into()]).is_err());
        assert!(push(&reg, "Bad Name", &a, &[]).is_err());
        // トークンは 1 回だけ取得し、スコープごとに使い回す
        let token_calls = server.requests().iter().filter(|r| r.path.starts_with("/token")).count();
        assert_eq!(token_calls, 2, "pull,push と pull の 2 スコープ");
        assert_eq!(store.lock().unwrap().blobs.len(), 2);

        // 資格情報が違えば拒否される
        let bad =
            Registry::new(&server.url(), Credentials::Basic { user: "u".into(), password: Secret::new("x") }, &[])
                .unwrap();
        assert!(bad.manifest_digest("billing/web-api", "dev").is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn observes_tags_and_labels() {
        let dir = std::env::temp_dir().join(format!("dm-oci-observe-{}", std::process::id()));
        let (path, digest) = archive::sample::image_archive(&dir, b"layer-o");
        let a = archive::Archive::open(&path).unwrap();
        let (server, store) = mock::registry();
        let creds = Credentials::Basic { user: "u".into(), password: Secret::new("p") };
        let reg = Registry::new(&server.url(), creds.clone(), &[]).unwrap();
        push(&reg, "o/app", &a, &["1.0.0".into(), "1.0".into(), "latest".into()]).unwrap();

        // Link の rel="next" をたどる
        assert_eq!(
            parse_next_link("</v2/o/app/tags/list?n=2&last=b>; rel=\"next\"").as_deref(),
            Some("/v2/o/app/tags/list?n=2&last=b")
        );
        let all = reg.list_tags("o/app").unwrap();
        assert_eq!(all, ["1.0", "1.0.0", "latest"]);
        assert!(reg.list_tags("o/none").unwrap().is_empty());

        let info = reg.image_info("o/app", "1.0").unwrap().unwrap();
        assert_eq!(info.digest, digest);
        assert_eq!(info.labels["org.opencontainers.image.revision"], "0123456789abcdef");
        assert_eq!(info.created.as_deref(), Some("2026-12-01T00:00:00Z"));
        assert!(reg.image_info("o/app", "nope").unwrap().is_none());

        // CDN へのリダイレクトは許可したときだけたどる（認証ヘッダーは付けない）
        store.lock().unwrap().redirect_blobs = true;
        let strict = Registry::new(&server.url(), creds.clone(), &[]).unwrap();
        let err = strict.image_info("o/app", "1.0").unwrap_err();
        assert!(err.message.contains("blob_hosts"), "{err}");
        let cdn = Registry::new(&server.url(), creds, &[]).unwrap().with_blob_hosts(&["cdn.example".into()]);
        assert_eq!(cdn.image_info("o/app", "latest").unwrap().unwrap().digest, digest);
        std::fs::remove_dir_all(&dir).ok();
    }
}
