//! git ホスティングの REST API（P1b: PR の作成・取得、PR の承認の取得）。
//!
//! | 種類 | API |
//! |---|---|
//! | github | REST v3（`/repos/{owner}/{repo}/pulls`、`/reviews`） |
//! | azure-devops | Git REST 7.1（`/{project}/_apis/git/repositories/{repo}/pullrequests`） |
//! | codecommit | JSON 1.1（`CreatePullRequest`、`GetPullRequest`、`GetPullRequestApprovalStates`）。SigV4 で署名 |
//!
//! 認証情報は呼び出し側（dm-ops）が解決して [`Credential`] で渡す。
//!
//! 観測（docs/adr/0012）: 開いている PR の一覧と、コミットの CI の状態（GitHub のみ。他は後続）。

use dm_cloud::sigv4::{self, AwsCredentials};
use dm_core::model::{ForgeFile, ForgeKind};
use dm_core::{Error, Result};
use dm_http::{Client, Request, Secret};
use serde::Serialize;
use serde_json::{Value, json};

/// API の認証情報。
#[derive(Debug, Clone)]
pub enum Credential {
    Bearer(Secret),
    Basic { user: String, password: Secret },
    Aws(AwsCredentials),
}

/// PR の状態。
#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum PrState {
    Open,
    Merged,
    Closed,
}

/// PR の承認 1 件。
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct PrApproval {
    pub reviewer: String,
    /// 承認したときの PR の先頭コミット（分かる場合）
    pub commit: Option<String>,
}

#[derive(Serialize, Debug, Clone)]
pub struct PullRequest {
    pub id: String,
    /// 人が開く URL
    pub url: String,
    pub state: PrState,
    pub source_branch: String,
    pub target_branch: String,
    /// PR の先頭（source）のコミット
    pub head_commit: Option<String>,
    pub merge_commit: Option<String>,
    pub author: Option<String>,
    pub approvals: Vec<PrApproval>,
}

pub struct NewPullRequest<'a> {
    pub source_branch: &'a str,
    pub target_branch: &'a str,
    pub title: &'a str,
    pub body: &'a str,
}

/// 開いている PR（観測用）。
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct OpenPullRequest {
    pub id: String,
    pub url: String,
    pub title: String,
    pub author: Option<String>,
    /// ボット（dependabot・snyk・GitHub Actions など）が作ったか
    pub bot: bool,
    pub draft: bool,
    pub source_branch: String,
    pub target_branch: String,
    pub head_commit: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

/// コミットの CI の状態（観測用）。
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct CiStatus {
    /// `success` / `failure` / `pending` / `none`（CI が無い）
    pub state: String,
    pub total: usize,
    /// 失敗したチェックの名前
    pub failed: Vec<String>,
    /// 終わっていないチェックの名前
    pub pending: Vec<String>,
}

/// 観測（PR の一覧・CI の状態）に対応しているか。
pub fn supports_observation(kind: ForgeKind) -> bool {
    kind == ForgeKind::Github
}

/// 開いている PR（最大 100 件）。`cred` が無ければ認証なしで呼ぶ（公開リポジトリ）。
pub fn list_open_pull_requests(
    http: &Client,
    forge: &ForgeFile,
    path: &str,
    cred: Option<&Credential>,
) -> Result<Vec<OpenPullRequest>> {
    match forge.kind {
        ForgeKind::Github => github::list_open(http, forge, path, cred),
        other => Err(Error::invalid(dm_core::tr!(
            "{} の PR の一覧には対応していません",
            "Listing PRs is not supported for {}",
            other.as_str()
        ))),
    }
}

/// コミットの CI の状態。
pub fn commit_ci_status(
    http: &Client,
    forge: &ForgeFile,
    path: &str,
    cred: Option<&Credential>,
    commit: &str,
) -> Result<CiStatus> {
    match forge.kind {
        ForgeKind::Github => github::ci_status(http, forge, path, cred, commit),
        other => Err(Error::invalid(dm_core::tr!(
            "{} の CI の状態には対応していません",
            "CI status is not supported for {}",
            other.as_str()
        ))),
    }
}

/// PR の API に対応しているか。
pub fn supports_pull_requests(kind: ForgeKind) -> bool {
    matches!(kind, ForgeKind::Github | ForgeKind::AzureDevops | ForgeKind::Codecommit)
}

/// API の URL（末尾の `/` なし）。
pub fn api_base(forge: &ForgeFile) -> Result<String> {
    if let Some(u) = &forge.api_url {
        return Ok(u.trim_end_matches('/').to_string());
    }
    let base = forge.base_url.as_deref().map(|b| b.trim_end_matches('/'));
    Ok(match forge.kind {
        ForgeKind::Github => match base {
            None | Some("https://github.com") => "https://api.github.com".into(),
            Some(b) => format!("{b}/api/v3"),
        },
        ForgeKind::AzureDevops => base
            .ok_or_else(|| {
                Error::invalid(
                    dm_core::text!("azure-devops には base_url が必要です", "azure-devops requires base_url").get(),
                )
            })?
            .into(),
        ForgeKind::Codecommit => {
            let region = forge.region.as_deref().ok_or_else(|| {
                Error::invalid(dm_core::text!("codecommit には region が必要です", "codecommit requires region").get())
            })?;
            format!("https://codecommit.{region}.amazonaws.com")
        }
        other => {
            return Err(Error::invalid(dm_core::tr!(
                "{} の API には対応していません",
                "The API of {} is not supported",
                other.as_str()
            )));
        }
    })
}

/// API で通信するホスト（HTTP クライアントの許可リストに入れる）。
pub fn api_hosts(forge: &ForgeFile) -> Vec<String> {
    api_base(forge).ok().and_then(|u| dm_http::parse_url(&u)).map(|(_, h)| vec![h]).unwrap_or_default()
}

fn auth(req: Request, cred: &Credential) -> Request {
    match cred {
        Credential::Bearer(t) => req.bearer(t),
        Credential::Basic { user, password } => req.basic(user, password),
        Credential::Aws(_) => req,
    }
}

fn trim_git(path: &str) -> &str {
    path.trim_matches('/').trim_end_matches(".git")
}

fn branch_name(r: &str) -> String {
    r.strip_prefix("refs/heads/").unwrap_or(r).to_string()
}

pub fn create_pull_request(
    http: &Client,
    forge: &ForgeFile,
    path: &str,
    cred: &Credential,
    pr: &NewPullRequest,
) -> Result<PullRequest> {
    match forge.kind {
        ForgeKind::Github => github::create(http, forge, path, cred, pr),
        ForgeKind::AzureDevops => azdo::create(http, forge, path, cred, pr),
        ForgeKind::Codecommit => codecommit::create(http, forge, path, cred, pr),
        other => {
            Err(Error::invalid(dm_core::tr!("{} では PR を作れません", "PRs cannot be created on {}", other.as_str())))
        }
    }
}

pub fn get_pull_request(
    http: &Client,
    forge: &ForgeFile,
    path: &str,
    cred: &Credential,
    id: &str,
) -> Result<PullRequest> {
    match forge.kind {
        ForgeKind::Github => github::get(http, forge, path, cred, id),
        ForgeKind::AzureDevops => azdo::get(http, forge, path, cred, id),
        ForgeKind::Codecommit => codecommit::get(http, forge, path, cred, id),
        other => Err(Error::invalid(dm_core::tr!(
            "{} の PR は取得できません",
            "PRs cannot be fetched from {}",
            other.as_str()
        ))),
    }
}

mod github {
    use super::*;

    fn req(r: Request, cred: &Credential) -> Request {
        auth(r, cred).header("Accept", "application/vnd.github+json").header("X-GitHub-Api-Version", "2022-11-28")
    }

    fn req_opt(r: Request, cred: Option<&Credential>) -> Request {
        let r = match cred {
            Some(c) => auth(r, c),
            None => r,
        };
        r.header("Accept", "application/vnd.github+json").header("X-GitHub-Api-Version", "2022-11-28")
    }

    pub fn list_open(
        http: &Client,
        f: &ForgeFile,
        path: &str,
        cred: Option<&Credential>,
    ) -> Result<Vec<OpenPullRequest>> {
        let url = format!("{}/repos/{}/pulls?state=open&per_page=100", api_base(f)?, trim_git(path));
        let v = http
            .send(&req_opt(Request::get(url), cred))?
            .error_for_status(dm_core::text!("GitHub の PR の一覧", "GitHub PR list").get())?
            .json()?;
        Ok(v.as_array()
            .into_iter()
            .flatten()
            .map(|p| {
                let login = p["user"]["login"].as_str().map(str::to_string);
                OpenPullRequest {
                    id: p["number"].as_u64().map(|n| n.to_string()).unwrap_or_default(),
                    url: p["html_url"].as_str().unwrap_or_default().into(),
                    title: p["title"].as_str().unwrap_or_default().into(),
                    bot: p["user"]["type"] == "Bot" || login.as_deref().is_some_and(|l| l.ends_with("[bot]")),
                    author: login,
                    draft: p["draft"].as_bool().unwrap_or(false),
                    source_branch: p["head"]["ref"].as_str().unwrap_or_default().into(),
                    target_branch: p["base"]["ref"].as_str().unwrap_or_default().into(),
                    head_commit: p["head"]["sha"].as_str().map(str::to_string),
                    created_at: p["created_at"].as_str().map(str::to_string),
                    updated_at: p["updated_at"].as_str().map(str::to_string),
                }
            })
            .collect())
    }

    /// check-runs（GitHub Actions など）と、旧来のコミットステータスをまとめる。
    pub fn ci_status(
        http: &Client,
        f: &ForgeFile,
        path: &str,
        cred: Option<&Credential>,
        commit: &str,
    ) -> Result<CiStatus> {
        if !commit.chars().all(|c| c.is_ascii_hexdigit()) || commit.is_empty() {
            return Err(Error::invalid(dm_core::tr!(
                "コミット {commit:?} は使えません",
                "Commit {commit:?} cannot be used"
            )));
        }
        let base = format!("{}/repos/{}/commits/{commit}", api_base(f)?, trim_git(path));
        let runs = http
            .send(&req_opt(Request::get(format!("{base}/check-runs?per_page=100")), cred))?
            .error_for_status(dm_core::text!("GitHub の check-runs", "GitHub check-runs").get())?
            .json()?;
        let statuses = http
            .send(&req_opt(Request::get(format!("{base}/status")), cred))?
            .error_for_status(dm_core::text!("GitHub のステータス", "GitHub statuses").get())?
            .json()?;
        let mut st = CiStatus { state: String::new(), total: 0, failed: Vec::new(), pending: Vec::new() };
        for r in runs["check_runs"].as_array().into_iter().flatten() {
            st.total += 1;
            let name = r["name"].as_str().unwrap_or("?").to_string();
            if r["status"] != "completed" {
                st.pending.push(name);
            } else if matches!(
                r["conclusion"].as_str(),
                Some("failure" | "timed_out" | "cancelled" | "action_required" | "startup_failure")
            ) {
                st.failed.push(name);
            }
        }
        for s in statuses["statuses"].as_array().into_iter().flatten() {
            st.total += 1;
            let name = s["context"].as_str().unwrap_or("?").to_string();
            match s["state"].as_str() {
                Some("pending") => st.pending.push(name),
                Some("failure" | "error") => st.failed.push(name),
                _ => {}
            }
        }
        st.state = if st.total == 0 {
            "none"
        } else if !st.failed.is_empty() {
            "failure"
        } else if !st.pending.is_empty() {
            "pending"
        } else {
            "success"
        }
        .into();
        Ok(st)
    }

    fn parse(v: &Value) -> PullRequest {
        let merged = v["merged"].as_bool().unwrap_or(false) || v["merged_at"].is_string();
        PullRequest {
            id: v["number"].as_u64().map(|n| n.to_string()).unwrap_or_default(),
            url: v["html_url"].as_str().unwrap_or_default().into(),
            state: if merged {
                PrState::Merged
            } else if v["state"] == "open" {
                PrState::Open
            } else {
                PrState::Closed
            },
            source_branch: v["head"]["ref"].as_str().unwrap_or_default().into(),
            target_branch: v["base"]["ref"].as_str().unwrap_or_default().into(),
            head_commit: v["head"]["sha"].as_str().map(str::to_string),
            merge_commit: if merged { v["merge_commit_sha"].as_str().map(str::to_string) } else { None },
            author: v["user"]["login"].as_str().map(str::to_string),
            approvals: Vec::new(),
        }
    }

    pub fn create(
        http: &Client,
        f: &ForgeFile,
        path: &str,
        cred: &Credential,
        pr: &NewPullRequest,
    ) -> Result<PullRequest> {
        let url = format!("{}/repos/{}/pulls", api_base(f)?, trim_git(path));
        let body = json!({ "title": pr.title, "head": pr.source_branch, "base": pr.target_branch, "body": pr.body });
        let v = http
            .send(&req(Request::new("POST", url), cred).json(&body))?
            .error_for_status(dm_core::text!("GitHub の PR 作成", "GitHub PR creation").get())?
            .json()?;
        Ok(parse(&v))
    }

    pub fn get(http: &Client, f: &ForgeFile, path: &str, cred: &Credential, id: &str) -> Result<PullRequest> {
        let base = format!("{}/repos/{}/pulls/{}", api_base(f)?, trim_git(path), dm_http::url_encode(id));
        let v = http
            .send(&req(Request::get(base.clone()), cred))?
            .error_for_status(dm_core::text!("GitHub の PR 取得", "GitHub PR fetch").get())?
            .json()?;
        let mut pr = parse(&v);
        let reviews = http
            .send(&req(Request::get(format!("{base}/reviews?per_page=100")), cred))?
            .error_for_status(dm_core::text!("GitHub の PR レビュー取得", "GitHub PR review fetch").get())?
            .json()?;
        // レビュアーごとの最新の状態（APPROVED / CHANGES_REQUESTED / DISMISSED）
        let mut latest: Vec<(String, String, Option<String>)> = Vec::new();
        for r in reviews.as_array().into_iter().flatten() {
            let user = r["user"]["login"].as_str().unwrap_or_default().to_string();
            let state = r["state"].as_str().unwrap_or_default().to_string();
            if state == "COMMENTED" || user.is_empty() {
                continue;
            }
            latest.retain(|(u, _, _)| *u != user);
            latest.push((user, state, r["commit_id"].as_str().map(str::to_string)));
        }
        pr.approvals = latest
            .into_iter()
            .filter(|(_, s, _)| s == "APPROVED")
            .map(|(reviewer, _, commit)| PrApproval { reviewer, commit })
            .collect();
        Ok(pr)
    }
}

mod azdo {
    use super::*;

    /// `project/_git/repo` → (project, repo)
    fn split(path: &str) -> Result<(String, String)> {
        let p = trim_git(path);
        let (project, repo) = p.split_once("/_git/").ok_or_else(|| {
            Error::invalid(dm_core::tr!(
                "Azure DevOps のパス {path:?} は <project>/_git/<repo> の形にしてください",
                "Azure DevOps path {path:?} must have the form <project>/_git/<repo>"
            ))
        })?;
        Ok((project.to_string(), repo.to_string()))
    }

    fn api(f: &ForgeFile, path: &str) -> Result<(String, String)> {
        let (project, repo) = split(path)?;
        let base = api_base(f)?;
        let web = format!("{}/{}/_git/{}", f.base_url.as_deref().unwrap_or(&base).trim_end_matches('/'), project, repo);
        Ok((
            format!(
                "{base}/{}/_apis/git/repositories/{}/pullrequests",
                dm_http::url_encode(&project),
                dm_http::url_encode(&repo)
            ),
            web,
        ))
    }

    fn parse(v: &Value, web: &str) -> PullRequest {
        let id = v["pullRequestId"].as_u64().map(|n| n.to_string()).unwrap_or_default();
        let state = match v["status"].as_str() {
            Some("completed") => PrState::Merged,
            Some("active") => PrState::Open,
            _ => PrState::Closed,
        };
        let head = v["lastMergeSourceCommit"]["commitId"].as_str().map(str::to_string);
        PullRequest {
            url: format!("{web}/pullrequest/{id}"),
            id,
            state,
            source_branch: branch_name(v["sourceRefName"].as_str().unwrap_or_default()),
            target_branch: branch_name(v["targetRefName"].as_str().unwrap_or_default()),
            merge_commit: if state == PrState::Merged {
                v["lastMergeCommit"]["commitId"].as_str().map(str::to_string)
            } else {
                None
            },
            author: v["createdBy"]["uniqueName"].as_str().map(str::to_string),
            // vote: 10 = 承認、5 = 提案付きで承認。投票は PR の現在の内容に対するもの
            approvals: v["reviewers"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|r| r["vote"].as_i64().is_some_and(|x| x >= 5) && !r["isContainer"].as_bool().unwrap_or(false))
                .map(|r| PrApproval {
                    reviewer: r["uniqueName"].as_str().or(r["displayName"].as_str()).unwrap_or_default().into(),
                    commit: head.clone(),
                })
                .collect(),
            head_commit: head,
        }
    }

    pub fn create(
        http: &Client,
        f: &ForgeFile,
        path: &str,
        cred: &Credential,
        pr: &NewPullRequest,
    ) -> Result<PullRequest> {
        let (api, web) = api(f, path)?;
        let body = json!({
            "sourceRefName": format!("refs/heads/{}", pr.source_branch),
            "targetRefName": format!("refs/heads/{}", pr.target_branch),
            "title": pr.title,
            "description": pr.body,
        });
        let v = http
            .send(&auth(Request::new("POST", format!("{api}?api-version=7.1")), cred).json(&body))?
            .error_for_status(dm_core::text!("Azure DevOps の PR 作成", "Azure DevOps PR creation").get())?
            .json()?;
        Ok(parse(&v, &web))
    }

    pub fn get(http: &Client, f: &ForgeFile, path: &str, cred: &Credential, id: &str) -> Result<PullRequest> {
        let (api, web) = api(f, path)?;
        let v = http
            .send(&auth(Request::get(format!("{api}/{}?api-version=7.1", dm_http::url_encode(id))), cred))?
            .error_for_status(dm_core::text!("Azure DevOps の PR 取得", "Azure DevOps PR fetch").get())?
            .json()?;
        Ok(parse(&v, &web))
    }
}

mod codecommit {
    use super::*;

    fn call(http: &Client, f: &ForgeFile, cred: &Credential, op: &str, body: Value) -> Result<Value> {
        let Credential::Aws(creds) = cred else {
            return Err(Error::invalid(
                dm_core::text!(
                    "CodeCommit の API には AWS の認証情報（auth.method = \"sigv4\"）が必要です",
                    "The CodeCommit API requires AWS credentials (auth.method = \"sigv4\")"
                )
                .get(),
            ));
        };
        let region = f.region.as_deref().ok_or_else(|| {
            Error::invalid(dm_core::text!("codecommit には region が必要です", "codecommit requires region").get())
        })?;
        let req = Request::new("POST", format!("{}/", api_base(f)?))
            .raw_body("application/x-amz-json-1.1", serde_json::to_vec(&body).unwrap_or_default())
            .header("X-Amz-Target", format!("CodeCommit_20150413.{op}"));
        let req = sigv4::sign(req, creds, region, "codecommit", dm_core::time::now_secs());
        http.send(&req)?.error_for_status(&format!("CodeCommit {op}"))?.json()
    }

    fn parse(f: &ForgeFile, repo: &str, v: &Value) -> PullRequest {
        let pr = &v["pullRequest"];
        let t = &pr["pullRequestTargets"][0];
        let id = pr["pullRequestId"].as_str().unwrap_or_default().to_string();
        let merged = t["mergeMetadata"]["isMerged"].as_bool().unwrap_or(false);
        let region = f.region.as_deref().unwrap_or_default();
        PullRequest {
            url: format!(
                "https://{region}.console.aws.amazon.com/codesuite/codecommit/repositories/{repo}/pull-requests/{id}?region={region}"
            ),
            id,
            state: if merged {
                PrState::Merged
            } else if pr["pullRequestStatus"] == "OPEN" {
                PrState::Open
            } else {
                PrState::Closed
            },
            source_branch: branch_name(t["sourceReference"].as_str().unwrap_or_default()),
            target_branch: branch_name(t["destinationReference"].as_str().unwrap_or_default()),
            head_commit: t["sourceCommit"].as_str().map(str::to_string),
            merge_commit: t["mergeMetadata"]["mergeCommitId"].as_str().map(str::to_string),
            author: pr["authorArn"].as_str().map(str::to_string),
            approvals: Vec::new(),
        }
    }

    pub fn create(
        http: &Client,
        f: &ForgeFile,
        path: &str,
        cred: &Credential,
        pr: &NewPullRequest,
    ) -> Result<PullRequest> {
        let repo = trim_git(path);
        let v = call(
            http,
            f,
            cred,
            "CreatePullRequest",
            json!({
                "title": pr.title,
                "description": pr.body,
                "targets": [{ "repositoryName": repo, "sourceReference": pr.source_branch, "destinationReference": pr.target_branch }],
            }),
        )?;
        Ok(parse(f, repo, &v))
    }

    pub fn get(http: &Client, f: &ForgeFile, path: &str, cred: &Credential, id: &str) -> Result<PullRequest> {
        let repo = trim_git(path);
        let v = call(http, f, cred, "GetPullRequest", json!({ "pullRequestId": id }))?;
        let mut pr = parse(f, repo, &v);
        if let Some(rev) = v["pullRequest"]["revisionId"].as_str() {
            let a =
                call(http, f, cred, "GetPullRequestApprovalStates", json!({ "pullRequestId": id, "revisionId": rev }))?;
            // 承認は revision（その時点の内容）に対するもの
            pr.approvals = a["approvals"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|x| x["approvalState"] == "APPROVE")
                .map(|x| PrApproval {
                    reviewer: x["userArn"].as_str().unwrap_or_default().into(),
                    commit: pr.head_commit.clone(),
                })
                .collect();
        }
        Ok(pr)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dm_http::mock::{Reply, Server};

    fn forge(kind: ForgeKind, api: &str) -> ForgeFile {
        ForgeFile {
            kind,
            description: None,
            base_url: Some("https://azure-devops.example.invalid/example-org".into()),
            region: Some("ap-northeast-1".into()),
            api_url: Some(api.into()),
            auth: Default::default(),
        }
    }

    #[test]
    fn github_observation() {
        let s = Server::start(|req| {
            assert!(req.header("authorization").is_none(), "認証なし");
            match req.path.as_str() {
                "/repos/o/r/pulls?state=open&per_page=100" => Reply::json(
                    200,
                    &json!([
                        { "number": 3, "html_url": "u3", "title": "Bump x", "draft": false, "user": { "login": "dependabot[bot]", "type": "Bot" },
                          "head": { "ref": "dependabot/maven/x", "sha": "aa" }, "base": { "ref": "v1.7" }, "created_at": "2026-12-01T00:00:00Z" },
                        { "number": 4, "html_url": "u4", "title": "feat", "draft": true, "user": { "login": "alice", "type": "User" },
                          "head": { "ref": "feature/y", "sha": "bb" }, "base": { "ref": "main" } }
                    ]),
                ),
                "/repos/o/r/commits/aa/check-runs?per_page=100" => Reply::json(
                    200,
                    &json!({ "check_runs": [
                        { "name": "build", "status": "completed", "conclusion": "success" },
                        { "name": "codeql", "status": "completed", "conclusion": "failure" },
                        { "name": "smoke", "status": "in_progress" }
                    ] }),
                ),
                "/repos/o/r/commits/aa/status" => {
                    Reply::json(200, &json!({ "statuses": [{ "context": "ci/legacy", "state": "success" }] }))
                }
                "/repos/o/r/commits/bb/check-runs?per_page=100" => Reply::json(200, &json!({ "check_runs": [] })),
                "/repos/o/r/commits/bb/status" => Reply::json(200, &json!({ "statuses": [] })),
                other => Reply::text(404, other),
            }
        });
        let f = forge(ForgeKind::Github, &s.url());
        let http = Client::new(Vec::<String>::new());
        let prs = list_open_pull_requests(&http, &f, "o/r", None).unwrap();
        assert_eq!(prs.len(), 2);
        assert!(prs[0].bot && !prs[1].bot && prs[1].draft);
        assert_eq!((prs[0].target_branch.as_str(), prs[0].head_commit.as_deref()), ("v1.7", Some("aa")));
        let ci = commit_ci_status(&http, &f, "o/r", None, "aa").unwrap();
        assert_eq!((ci.state.as_str(), ci.total), ("failure", 4));
        assert_eq!((ci.failed.clone(), ci.pending.clone()), (vec!["codeql".to_string()], vec!["smoke".to_string()]));
        assert_eq!(commit_ci_status(&http, &f, "o/r", None, "bb").unwrap().state, "none");
        assert!(commit_ci_status(&http, &f, "o/r", None, "../x").is_err());
        assert!(list_open_pull_requests(&http, &forge(ForgeKind::Gitlab, &s.url()), "o/r", None).is_err());
    }

    fn new_pr() -> NewPullRequest<'static> {
        NewPullRequest { source_branch: "dm/CR-1", target_branch: "main", title: "t", body: "b" }
    }

    #[test]
    fn github_create_and_reviews() {
        let s = Server::start(|req| {
            assert_eq!(req.header("authorization"), Some("Bearer tok"));
            match (req.method.as_str(), req.path.as_str()) {
                ("POST", "/repos/o/r/pulls") => {
                    assert_eq!(req.json()["head"], "dm/CR-1");
                    Reply::json(
                        201,
                        &json!({ "number": 7, "html_url": "https://github.com/o/r/pull/7", "state": "open", "head": { "ref": "dm/CR-1", "sha": "abc" }, "base": { "ref": "main" }, "user": { "login": "bot" } }),
                    )
                }
                ("GET", "/repos/o/r/pulls/7") => Reply::json(
                    200,
                    &json!({ "number": 7, "html_url": "u", "state": "closed", "merged": true, "merge_commit_sha": "m1", "head": { "ref": "dm/CR-1", "sha": "abc" }, "base": { "ref": "main" }, "user": { "login": "bot" } }),
                ),
                ("GET", "/repos/o/r/pulls/7/reviews?per_page=100") => Reply::json(
                    200,
                    &json!([
                        { "user": { "login": "alice" }, "state": "APPROVED", "commit_id": "abc" },
                        { "user": { "login": "carol" }, "state": "APPROVED", "commit_id": "old" },
                        { "user": { "login": "carol" }, "state": "CHANGES_REQUESTED", "commit_id": "abc" },
                        { "user": { "login": "dave" }, "state": "COMMENTED" }
                    ]),
                ),
                _ => Reply::text(404, "no"),
            }
        });
        let f = forge(ForgeKind::Github, &s.url());
        let http = Client::new(Vec::<String>::new());
        let cred = Credential::Bearer(Secret::new("tok"));
        let pr = create_pull_request(&http, &f, "o/r.git", &cred, &new_pr()).unwrap();
        assert_eq!((pr.id.as_str(), pr.state, pr.head_commit.as_deref()), ("7", PrState::Open, Some("abc")));
        let pr = get_pull_request(&http, &f, "o/r", &cred, "7").unwrap();
        assert_eq!(pr.state, PrState::Merged);
        assert_eq!(pr.merge_commit.as_deref(), Some("m1"));
        assert_eq!(pr.approvals, vec![PrApproval { reviewer: "alice".into(), commit: Some("abc".into()) }]);
    }

    #[test]
    fn azure_devops_votes() {
        let s = Server::start(|req| {
            assert!(req.header("authorization").unwrap().starts_with("Basic "));
            match (req.method.as_str(), req.path.as_str()) {
                ("POST", "/billing/_apis/git/repositories/web-api/pullrequests?api-version=7.1") => {
                    assert_eq!(req.json()["targetRefName"], "refs/heads/main");
                    Reply::json(
                        201,
                        &json!({ "pullRequestId": 12, "status": "active", "sourceRefName": "refs/heads/dm/CR-1", "targetRefName": "refs/heads/main", "lastMergeSourceCommit": { "commitId": "abc" }, "createdBy": { "uniqueName": "bot@example.invalid" } }),
                    )
                }
                ("GET", "/billing/_apis/git/repositories/web-api/pullrequests/12?api-version=7.1") => Reply::json(
                    200,
                    &json!({
                        "pullRequestId": 12, "status": "completed", "sourceRefName": "refs/heads/dm/CR-1", "targetRefName": "refs/heads/main",
                        "lastMergeSourceCommit": { "commitId": "abc" }, "lastMergeCommit": { "commitId": "m2" },
                        "reviewers": [
                            { "uniqueName": "alice@example.invalid", "vote": 10 },
                            { "uniqueName": "bob@example.invalid", "vote": -5 },
                            { "uniqueName": "[billing]\\Contributors", "vote": 10, "isContainer": true }
                        ]
                    }),
                ),
                _ => Reply::text(404, "no"),
            }
        });
        let f = forge(ForgeKind::AzureDevops, &s.url());
        let http = Client::new(Vec::<String>::new());
        let cred = Credential::Basic { user: String::new(), password: Secret::new("pat") };
        let pr = create_pull_request(&http, &f, "billing/_git/web-api", &cred, &new_pr()).unwrap();
        assert_eq!(pr.url, "https://azure-devops.example.invalid/example-org/billing/_git/web-api/pullrequest/12");
        let pr = get_pull_request(&http, &f, "billing/_git/web-api", &cred, "12").unwrap();
        assert_eq!(pr.state, PrState::Merged);
        assert_eq!(pr.approvals.len(), 1);
        assert_eq!(pr.approvals[0].reviewer, "alice@example.invalid");
    }

    #[test]
    fn codecommit_signed_calls() {
        let s = Server::start(|req| {
            assert!(req.header("authorization").unwrap().starts_with("AWS4-HMAC-SHA256 Credential=ASIA1/"));
            assert_eq!(req.header("x-amz-security-token"), Some("tok"));
            let pr = json!({ "pullRequest": { "pullRequestId": "42", "pullRequestStatus": "OPEN", "revisionId": "rev1", "authorArn": "arn:aws:sts::1:assumed-role/dm/bot",
                "pullRequestTargets": [{ "sourceReference": "refs/heads/dm/CR-1", "destinationReference": "refs/heads/main", "sourceCommit": "abc", "mergeMetadata": { "isMerged": false } }] } });
            match req.header("x-amz-target") {
                Some("CodeCommit_20150413.CreatePullRequest") => {
                    assert_eq!(req.json()["targets"][0]["repositoryName"], "billing-web-api-delivery");
                    Reply::json(200, &pr)
                }
                Some("CodeCommit_20150413.GetPullRequest") => Reply::json(200, &pr),
                Some("CodeCommit_20150413.GetPullRequestApprovalStates") => {
                    assert_eq!(req.json()["revisionId"], "rev1");
                    Reply::json(
                        200,
                        &json!({ "approvals": [ { "userArn": "arn:aws:iam::1:user/alice", "approvalState": "APPROVE" }, { "userArn": "x", "approvalState": "REVOKE" } ] }),
                    )
                }
                _ => Reply::text(400, "no"),
            }
        });
        let f = forge(ForgeKind::Codecommit, &s.url());
        let http = Client::new(Vec::<String>::new());
        let cred = Credential::Aws(AwsCredentials {
            access_key_id: "ASIA1".into(),
            secret_access_key: "s".into(),
            session_token: Some("tok".into()),
            expiration: None,
        });
        let pr = create_pull_request(&http, &f, "billing-web-api-delivery", &cred, &new_pr()).unwrap();
        assert_eq!((pr.id.as_str(), pr.source_branch.as_str()), ("42", "dm/CR-1"));
        let pr = get_pull_request(&http, &f, "billing-web-api-delivery", &cred, "42").unwrap();
        assert_eq!(pr.approvals.len(), 1);
        assert!(get_pull_request(&http, &f, "x", &Credential::Bearer(Secret::new("t")), "42").is_err());
    }

    #[test]
    fn api_urls() {
        let mut f = forge(ForgeKind::Github, "x");
        f.api_url = None;
        f.base_url = None;
        assert_eq!(api_base(&f).unwrap(), "https://api.github.com");
        f.base_url = Some("https://ghe.example.com/".into());
        assert_eq!(api_base(&f).unwrap(), "https://ghe.example.com/api/v3");
        f.kind = ForgeKind::Codecommit;
        assert_eq!(api_hosts(&f), ["codecommit.ap-northeast-1.amazonaws.com"]);
    }
}
