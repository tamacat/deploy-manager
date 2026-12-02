//! AWS Signature Version 4（https://docs.aws.amazon.com/IAM/latest/UserGuide/reference_sigv.html）。

use crate::crypto::{hex, hmac_sha256, sha256_hex};
use dm_http::{Request, Secret};
use serde::{Deserialize, Serialize};

/// IAM の認証情報（一時認証情報を想定）。
#[derive(Clone, Serialize, Deserialize)]
pub struct AwsCredentials {
    pub access_key_id: String,
    pub secret_access_key: String,
    pub session_token: Option<String>,
    /// 有効期限（UNIX 秒）
    pub expiration: Option<i64>,
}

impl std::fmt::Debug for AwsCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AwsCredentials")
            .field("access_key_id", &self.access_key_id)
            .field("expiration", &self.expiration)
            .finish_non_exhaustive()
    }
}

impl AwsCredentials {
    pub fn is_valid(&self, now: i64) -> bool {
        self.expiration.is_none_or(|e| e - 300 > now)
    }
}

/// `YYYYMMDDTHHMMSSZ`
pub fn amz_date(secs: i64) -> String {
    let s = dm_core::time::format_utc(secs);
    s.replace(['-', ':'], "")
}

/// パスの各セグメントを URI エンコードする（`/` は残す）。
fn canonical_uri(path: &str) -> String {
    if path.is_empty() {
        return "/".into();
    }
    path.split('/').map(dm_http::url_encode).collect::<Vec<_>>().join("/")
}

fn canonical_query(query: &str) -> String {
    let mut pairs: Vec<(String, String)> = query
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (dm_http::url_encode(&percent_decode(k)), dm_http::url_encode(&percent_decode(v)))
        })
        .collect();
    pairs.sort();
    pairs.into_iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&")
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Ok(v) = u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16)
        {
            out.push(v);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

/// URL を (host[:port], path, query) に分ける。
fn split_url(url: &str) -> (String, String, String) {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let (authority, path_query) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let (path, query) = path_query.split_once('?').unwrap_or((path_query, ""));
    (authority.to_string(), path.to_string(), query.to_string())
}

fn signing_key(secret: &str, date: &str, region: &str, service: &str) -> [u8; 32] {
    let k_date = hmac_sha256(format!("AWS4{secret}").as_bytes(), date.as_bytes());
    let k_region = hmac_sha256(&k_date, region.as_bytes());
    let k_service = hmac_sha256(&k_region, service.as_bytes());
    hmac_sha256(&k_service, b"aws4_request")
}

/// 署名の計算結果（テストと CodeCommit の git 資格情報で使う）。
pub struct Signed {
    pub canonical_request: String,
    pub string_to_sign: String,
    pub signature: String,
    pub signed_headers: String,
    pub scope: String,
}

/// 署名を計算する。`headers` は署名に含めるヘッダー（host は自動で加える）。
#[allow(clippy::too_many_arguments)]
pub fn compute(
    creds: &AwsCredentials,
    method: &str,
    url: &str,
    headers: &[(String, String)],
    payload: &[u8],
    region: &str,
    service: &str,
    amz_date: &str,
) -> Signed {
    let (host, path, query) = split_url(url);
    let mut hs: Vec<(String, String)> = headers
        .iter()
        .map(|(n, v)| (n.to_ascii_lowercase(), v.split_whitespace().collect::<Vec<_>>().join(" ")))
        .filter(|(n, _)| n != "host" && n != "authorization")
        .collect();
    hs.push(("host".into(), host));
    hs.sort();
    let canonical_headers: String = hs.iter().map(|(n, v)| format!("{n}:{v}\n")).collect();
    let signed_headers = hs.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(";");
    let canonical_request = format!(
        "{method}\n{}\n{}\n{canonical_headers}\n{signed_headers}\n{}",
        canonical_uri(&path),
        canonical_query(&query),
        sha256_hex(payload)
    );
    let date = &amz_date[..8];
    let scope = format!("{date}/{region}/{service}/aws4_request");
    let string_to_sign = format!("AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}", sha256_hex(canonical_request.as_bytes()));
    let signature =
        hex(&hmac_sha256(&signing_key(&creds.secret_access_key, date, region, service), string_to_sign.as_bytes()));
    Signed { canonical_request, string_to_sign, signature, signed_headers, scope }
}

/// リクエストに署名する（X-Amz-Date、X-Amz-Security-Token、Authorization を付ける）。
pub fn sign(req: Request, creds: &AwsCredentials, region: &str, service: &str, now: i64) -> Request {
    let date = amz_date(now);
    let mut req = req.header("X-Amz-Date", date.clone());
    if let Some(t) = &creds.session_token {
        req = req.secret_header("X-Amz-Security-Token", Secret::new(t.clone()));
    }
    let mut headers = req.headers.clone();
    if let Some(t) = req.secret_header_value("X-Amz-Security-Token") {
        headers.push(("x-amz-security-token".into(), t.expose().to_string()));
    }
    let payload = req.body.clone().unwrap_or_default();
    let s = compute(creds, &req.method, &req.url, &headers, &payload, region, service, &date);
    let auth = format!(
        "AWS4-HMAC-SHA256 Credential={}/{}, SignedHeaders={}, Signature={}",
        creds.access_key_id, s.scope, s.signed_headers, s.signature
    );
    req.secret_header("Authorization", Secret::new(auth))
}

/// CodeCommit の HTTPS git 用の資格情報（AWS CLI の `codecommit credential-helper` と同じ方式）。
/// 戻り値は (username, password)。
pub fn codecommit_git_credentials(
    creds: &AwsCredentials,
    host: &str,
    path: &str,
    region: &str,
    now: i64,
) -> (String, Secret) {
    let date = amz_date(now);
    let canonical_request = format!("GIT\n{path}\n\nhost:{host}\n\nhost\n");
    let scope = format!("{}/{region}/codecommit/aws4_request", &date[..8]);
    let string_to_sign = format!("AWS4-HMAC-SHA256\n{date}\n{scope}\n{}", sha256_hex(canonical_request.as_bytes()));
    let signature = hex(&hmac_sha256(
        &signing_key(&creds.secret_access_key, &date[..8], region, "codecommit"),
        string_to_sign.as_bytes(),
    ));
    let username = match &creds.session_token {
        Some(t) => format!("{}%{t}", creds.access_key_id),
        None => creds.access_key_id.clone(),
    };
    (username, Secret::new(format!("{}Z{signature}", &date[..15])))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example() -> AwsCredentials {
        AwsCredentials {
            access_key_id: "AKIDEXAMPLE".into(),
            secret_access_key: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".into(),
            session_token: None,
            expiration: None,
        }
    }

    #[test]
    fn aws_test_suite_get_vanilla() {
        // aws-sig-v4-test-suite: get-vanilla / get-vanilla-query-order-key-case
        let h = vec![("X-Amz-Date".to_string(), "20150830T123600Z".to_string())];
        let s = compute(
            &example(),
            "GET",
            "https://example.amazonaws.com/",
            &h,
            b"",
            "us-east-1",
            "service",
            "20150830T123600Z",
        );
        assert_eq!(s.signed_headers, "host;x-amz-date");
        assert_eq!(s.signature, "5fa00fa31553b73ebf1942676e86291e8372ff2a2260956d9b8aae1d763fbf31");
        let s = compute(
            &example(),
            "GET",
            "https://example.amazonaws.com/?Param2=value2&Param1=value1",
            &h,
            b"",
            "us-east-1",
            "service",
            "20150830T123600Z",
        );
        assert_eq!(s.signature, "b97d918cfa904a5beff61c982a1b6f458b799221646efd99d3219ec94cdf2500");
    }

    #[test]
    fn signs_requests_and_git_credentials() {
        let mut c = example();
        c.session_token = Some("TOKEN".into());
        let req = sign(
            Request::new("POST", "https://codecommit.ap-northeast-1.amazonaws.com/"),
            &c,
            "ap-northeast-1",
            "codecommit",
            1_440_938_160,
        );
        assert!(req.headers.iter().any(|(n, v)| n == "X-Amz-Date" && v == "20150830T123600Z"));
        let auth = req.secret_header_value("Authorization").unwrap().expose().to_string();
        assert!(auth.starts_with("AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/ap-northeast-1/codecommit/aws4_request, SignedHeaders=host;x-amz-date;x-amz-security-token, Signature="), "{auth}");
        let (user, pass) = codecommit_git_credentials(
            &c,
            "git-codecommit.ap-northeast-1.amazonaws.com",
            "/v1/repos/x",
            "ap-northeast-1",
            1_440_938_160,
        );
        assert_eq!(user, "AKIDEXAMPLE%TOKEN");
        assert!(pass.expose().starts_with("20150830T123600Z") && pass.expose().len() == 16 + 64);
        assert!(!format!("{c:?}").contains("wJal"));
    }
}
