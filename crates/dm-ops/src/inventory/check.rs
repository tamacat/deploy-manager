//! M2: 観測の検査（docs/design.md 12.7）。
//!
//! 保存したスナップショット（`inventory.collect` の結果）だけを見て、
//! リリースと成果物の対応（紐づけ）と、注意すべき状態（指摘）を出す。外部には問い合わせない。
//!
//! 指摘の深刻度: `error`（リリースしたのに成果物が無い、CI の失敗など、直すべきもの） /
//! `warning`（リリースしていないコミット、動くタグが古いなど、確かめるべきもの） /
//! `info`（放置されたブランチ、開いている PR など、知っておくとよいもの）。
//! 系列の状態（`dev` / `eol`）によって深刻度を下げる。

use dm_core::time::parse_utc;
use serde_json::{Value, json};

/// コミットのラベル
const REVISION_LABEL: &str = "org.opencontainers.image.revision";
/// 指摘の例として挙げる数
const EXAMPLES: usize = 5;

/// 指摘を集める先。
struct Findings(Vec<Value>);

impl Findings {
    fn push(&mut self, severity: &str, code: &str, at: &At, artifact: Option<&str>, message: String) {
        let mut v = json!({ "severity": severity, "code": code, "system": at.app, "message": message });
        if let Some(l) = at.line {
            v["line"] = json!(l);
        }
        if let Some(r) = at.repo {
            v["repo"] = json!(r);
        }
        if let Some(a) = artifact {
            v["artifact"] = json!(a);
        }
        self.0.push(v);
    }
}

/// 指摘の場所。
struct At<'a> {
    app: &'a str,
    line: Option<&'a str>,
    repo: Option<&'a str>,
}

/// 系列の状態による深刻度。`live`（active / maintained）はそのまま、`dev` は 1 段、`eol` は info に下げる。
fn weigh(status: &str, severity: &'static str) -> &'static str {
    match (status, severity) {
        ("eol", _) => "info",
        ("dev", "error") => "warning",
        ("dev", _) => "info",
        _ => severity,
    }
}

fn str_of(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

fn short(s: &str) -> &str {
    s.get(..8).unwrap_or(s)
}

/// スナップショットを検査する。結果は `{ summary, findings, links }`。
pub fn check(snapshot: &Value) -> Value {
    let mut f = Findings(Vec::new());
    let mut links = Vec::new();
    for l in snapshot["lines"].as_array().into_iter().flatten() {
        links.push(check_line(l, &mut f));
    }
    for r in snapshot["repos"].as_array().into_iter().flatten() {
        check_repo(r, &mut f);
    }
    let rank = |s: &str| match s {
        "error" => 0,
        "warning" => 1,
        _ => 2,
    };
    f.0.sort_by_key(|x| rank(str_of(&x["severity"])));
    let count = |s: &str| f.0.iter().filter(|x| x["severity"] == s).count();
    json!({
        "summary": { "error": count("error"), "warning": count("warning"), "info": count("info") },
        "findings": f.0,
        "links": links,
    })
}

fn check_repo(r: &Value, f: &mut Findings) {
    let at = At { app: str_of(&r["system"]), line: None, repo: r["repo"].as_str() };
    for e in r["errors"].as_array().into_iter().flatten() {
        f.push(
            "error",
            "collect_error",
            &at,
            None,
            dm_core::tr!("収集できません: {}", "Cannot collect: {}", first_line(str_of(e))),
        );
    }
    let branches: Vec<&Value> = r["branches"].as_array().into_iter().flatten().collect();
    let stale: Vec<&Value> = branches
        .iter()
        .copied()
        .filter(|b| b["stale"] == true && !matches!(str_of(&b["kind"]), "line" | "default"))
        .collect();
    if !stale.is_empty() {
        let bots = stale.iter().filter(|b| b["kind"] == "bot").count();
        let names: Vec<&str> = stale.iter().take(EXAMPLES).map(|b| str_of(&b["name"])).collect();
        f.push(
            "info",
            "stale_branches",
            &at,
            None,
            dm_core::tr!(
                "90 日以上更新の無いブランチが {} 本（うちボット {bots}）: {}{}",
                "{} branches not updated for 90 days or more ({bots} by bots): {}{}",
                stale.len(),
                names.join(", "),
                if stale.len() > EXAMPLES { " …" } else { "" }
            ),
        );
    }
    let prs: Vec<&Value> = r["pull_requests"].as_array().into_iter().flatten().collect();
    if !prs.is_empty() {
        let list: Vec<String> = prs
            .iter()
            .take(EXAMPLES)
            .map(|p| format!("#{} → {}", str_of(&p["id"]), str_of(&p["target_branch"])))
            .collect();
        f.push(
            "info",
            "prs_outside_lines",
            &at,
            None,
            dm_core::tr!(
                "系列のブランチ以外を宛先にした PR が {} 件: {}",
                "{} PRs target branches other than line branches: {}",
                prs.len(),
                list.join(", ")
            ),
        );
    }
}

/// 系列を検査し、リリースと成果物の対応を返す。
fn check_line(l: &Value, f: &mut Findings) -> Value {
    let status = str_of(&l["status"]);
    let at = At { app: str_of(&l["system"]), line: l["line"].as_str(), repo: l["repo"].as_str() };
    let mut link = json!({ "system": l["system"], "line": l["line"], "status": l["status"] });
    for e in l["errors"].as_array().into_iter().flatten() {
        f.push(weigh(status, "error"), "collect_error", &at, None, first_line(str_of(e)).to_string());
    }
    if l["head"].is_null() {
        return link;
    }
    let head_commit = str_of(&l["head"]["commit"]);
    let head_time = l["head"]["date"].as_str().and_then(parse_utc);

    // CI
    if l["ci"]["state"] == "failure" {
        let failed: Vec<&str> = l["ci"]["failed"].as_array().into_iter().flatten().map(str_of).collect();
        f.push(
            weigh(status, "error"),
            "ci_failure",
            &at,
            None,
            dm_core::tr!(
                "HEAD（{}）の CI が失敗しています: {}",
                "CI of HEAD ({}) is failing: {}",
                short(head_commit),
                failed.join(", ")
            ),
        );
    }

    // リリース（git のタグ）
    let release = &l["release"];
    let has_release_tag = l.get("release").is_some();
    if has_release_tag && release.is_null() {
        f.push(
            weigh(status, "warning"),
            "no_release",
            &at,
            None,
            dm_core::text!(
                "リリースのタグ（release_tag と versions に合うもの）がありません",
                "No release tag (matching release_tag and versions)"
            )
            .get()
            .into(),
        );
    }
    if let Some(n) = release["commits_since"].as_u64()
        && n > 0
    {
        f.push(
            weigh(status, "warning"),
            "unreleased",
            &at,
            None,
            dm_core::tr!(
                "最新のリリース {} の後に {n} コミットあります",
                "There are {n} commits after the latest release {}",
                str_of(&release["tag"])
            ),
        );
    }

    // 上流の新しい版
    for u in l["upstream"].as_array().into_iter().flatten() {
        if u["outdated"] == true {
            f.push(
                weigh(status, "warning"),
                "upstream_outdated",
                &at,
                None,
                dm_core::tr!(
                    "上流 {} の新しい版 {} があります（いまは {}、追う範囲 {}）",
                    "Upstream {} has a new version {} (now {}, tracking {})",
                    str_of(&u["name"]),
                    str_of(&u["latest"]),
                    str_of(&u["value"]),
                    str_of(&u["track"])
                ),
            );
        }
        if let Some(e) = u["source_error"].as_str() {
            f.push(
                "info",
                "upstream_error",
                &at,
                None,
                dm_core::tr!(
                    "上流 {} の新しい版を確かめられません: {}",
                    "Cannot check for new versions of upstream {}: {}",
                    str_of(&u["name"]),
                    first_line(e)
                ),
            );
        }
    }

    // 他のリモート（ミラーなど）
    for r in l["remotes"].as_array().into_iter().flatten() {
        let name = str_of(&r["remote"]);
        if r["exists"] == false {
            f.push(
                weigh(status, "warning"),
                "remote_missing",
                &at,
                None,
                dm_core::tr!("{name} に系列のブランチがありません", "{name} has no line branch"),
            );
            continue;
        }
        if let Some(n) = r["missing"].as_u64().filter(|n| *n > 0) {
            f.push(
                weigh(status, "warning"),
                "remote_behind",
                &at,
                None,
                dm_core::tr!("{name} に {n} コミットが反映されていません", "{n} commits are not published to {name}"),
            );
        }
        if let Some(n) = r["extra"].as_u64().filter(|n| *n > 0) {
            f.push(
                weigh(status, "warning"),
                "remote_ahead",
                &at,
                None,
                dm_core::tr!("{name} にだけあるコミットが {n} あります", "{n} commits exist only on {name}"),
            );
        }
    }

    // PR
    let prs: Vec<&Value> = l["pull_requests"].as_array().into_iter().flatten().collect();
    for p in prs.iter().filter(|p| p["ci"]["state"] == "failure") {
        f.push(
            weigh(status, "warning"),
            "pr_ci_failure",
            &at,
            None,
            dm_core::tr!(
                "PR #{}（{}）の CI が失敗しています",
                "CI of PR #{} ({}) is failing",
                str_of(&p["id"]),
                str_of(&p["title"])
            ),
        );
    }
    let bots: Vec<String> = prs.iter().filter(|p| p["bot"] == true).map(|p| format!("#{}", str_of(&p["id"]))).collect();
    if !bots.is_empty() {
        f.push(
            "info",
            "bot_prs",
            &at,
            None,
            dm_core::tr!(
                "ボットの PR が {} 件開いています（取り込みの候補）: {}",
                "{} bot PRs are open (candidates for adoption): {}",
                bots.len(),
                bots.join(", ")
            ),
        );
    }
    let others = prs.len() - bots.len();
    if others > 0 {
        f.push(
            "info",
            "open_prs",
            &at,
            None,
            dm_core::tr!("開いている PR が {others} 件あります", "{others} PRs are open"),
        );
    }

    // 成果物
    let mut old_images: Vec<String> = Vec::new();
    let mut unlabeled: Vec<&str> = Vec::new();
    let mut art_links = Vec::new();
    for a in l["artifacts"].as_array().into_iter().flatten() {
        let id = str_of(&a["id"]);
        if let Some(e) = a["errors"].as_array().and_then(|e| e.first()) {
            f.push(
                weigh(status, "warning"),
                "artifact_error",
                &at,
                Some(id),
                dm_core::tr!("{id} を読み取れません: {}", "Cannot read {id}: {}", first_line(str_of(e))),
            );
            continue;
        }
        if a.get("note").is_some() {
            continue;
        }
        match str_of(&a["kind"]) {
            "maven" => art_links.push(check_maven(a, release, status, &at, f)),
            _ => {
                let (lk, older, no_label) = check_image(a, release, head_commit, head_time, status, &at, f);
                art_links.push(lk);
                if let Some(o) = older {
                    old_images.push(o);
                }
                if no_label {
                    unlabeled.push(id);
                }
            }
        }
    }
    if !old_images.is_empty() {
        f.push(
            weigh(status, "warning"),
            "image_older_than_head",
            &at,
            None,
            dm_core::tr!("最新のイメージが HEAD のコミット（{}）より前に作られています: {}（CI でイメージを作らない変更なら問題ありません）", "The latest image was built before the HEAD commit ({}): {} (fine if the change does not build an image in CI)",
                str_of(&l["head"]["date"]),
                old_images.join(", ")
            ),
        );
    }
    if !unlabeled.is_empty() && !has_release_tag {
        f.push(
            "info",
            "no_revision_label",
            &at,
            None,
            dm_core::tr!(
                "イメージに {REVISION_LABEL} のラベルが無く、コミットとは作成日時でしか紐づけられません: {}",
                "The image has no {REVISION_LABEL} label, so it can be linked to commits only by creation time: {}",
                unlabeled.join(", ")
            ),
        );
    }

    // 紐づけ: 何を根拠に、どのコミット・版がどの成果物になったか
    link["head"] = json!(head_commit);
    if !release.is_null() {
        link["release"] = json!({ "tag": release["tag"], "version": release["version"], "commit": release["commit"] });
    }
    let ups: Vec<Value> =
        l["upstream"].as_array().into_iter().flatten().filter(|u| u.get("value").is_some()).cloned().collect();
    if !ups.is_empty() {
        link["upstream"] = json!(ups);
    }
    link["artifacts"] = json!(art_links);
    link
}

fn check_maven(a: &Value, release: &Value, status: &str, at: &At, f: &mut Findings) -> Value {
    let id = str_of(&a["id"]);
    let coords = str_of(&a["coordinates"]);
    let latest = a["latest"].as_str();
    let mut link = json!({ "id": id, "kind": "maven", "latest": latest });
    if let Some(ver) = release["version"].as_str() {
        let published = a["has_release"] == true;
        link["release_version"] = json!(ver);
        link["state"] = json!(if published { "published" } else { "missing" });
        link["basis"] = json!("version");
        if !published {
            f.push(
                weigh(status, "error"),
                "release_not_published",
                at,
                Some(id),
                dm_core::tr!(
                    "リリース {ver} が {coords} にありません（CI が失敗したか、まだ終わっていません）",
                    "Release {ver} is not in {coords} (CI failed or has not finished yet)"
                ),
            );
        } else if latest.is_some_and(|x| x != ver) {
            f.push(
                weigh(status, "warning"),
                "artifact_ahead_of_release",
                at,
                Some(id),
                dm_core::tr!("{coords} の最新 {} が git の最新のリリース {ver} と違います（タグの無い配置か、タグの付け忘れ）", "The latest {} of {coords} differs from the latest git release {ver} (deployed without a tag, or the tag was forgotten)",
                    latest.unwrap_or("")
                ),
            );
        }
    } else {
        link["state"] = json!(if latest.is_some() { "unlinked" } else { "none" });
    }
    link
}

/// 戻り値: (紐づけ, HEAD より古いイメージ, コミットのラベルが無いか)
fn check_image(
    a: &Value,
    release: &Value,
    head_commit: &str,
    head_time: Option<i64>,
    status: &str,
    at: &At,
    f: &mut Findings,
) -> (Value, Option<String>, bool) {
    let id = str_of(&a["id"]);
    let repository = str_of(&a["repository"]);
    let newest = &a["version_tags"][0];
    let mut link = json!({ "id": id, "kind": "image", "repository": repository, "newest": newest["tag"] });

    // 期待するタグ（最新のリリースの版・上流の版）
    if a.get("current").is_some() {
        let tag = &a["current"]["tag"];
        link["expected"] = a["current"]["expected"].clone();
        link["tag"] = tag.clone();
        let digest = a["version_tags"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|t| t["tag"] == *tag)
            .map(|t| t["digest"].clone())
            .unwrap_or(Value::Null);
        link["digest"] = digest;
        if tag.is_null() {
            let expected: Vec<String> = a["current"]["expected"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(k, v)| format!("{k}={}", str_of(v)))
                .collect();
            f.push(
                weigh(status, "error"),
                "release_not_published",
                at,
                Some(id),
                dm_core::tr!(
                    "{} に合うタグが {repository} にありません（CI が失敗したか、まだ終わっていません）",
                    "No tag matching {} in {repository} (CI failed or has not finished yet)",
                    expected.join(", ")
                ),
            );
        }
    }

    // 動くタグ
    for m in a["moving_tags"].as_array().into_iter().flatten() {
        let tag = str_of(&m["tag"]);
        if m["exists"] == false {
            f.push(
                weigh(status, "warning"),
                "moving_tag_missing",
                at,
                Some(id),
                dm_core::tr!("{repository}:{tag} がありません", "{repository}:{tag} does not exist"),
            );
            continue;
        }
        let Some(newest_tag) = newest["tag"].as_str() else { continue };
        let points: Vec<&str> = m["points_to"].as_array().into_iter().flatten().map(str_of).collect();
        if !points.contains(&newest_tag) {
            let to = if points.is_empty() {
                dm_core::tr!(
                    "新しい {} 件の版のタグのどれでもない {}",
                    "{} is none of the {} newest version tags",
                    a["version_tags"].as_array().map_or(0, Vec::len),
                    str_of(&m["digest"])
                )
            } else {
                points.join(", ")
            };
            f.push(
                weigh(status, "warning"),
                "moving_tag_stale",
                at,
                Some(id),
                dm_core::tr!(
                    "{repository}:{tag} が最新の {newest_tag} を指していません（指している先: {to}）",
                    "{repository}:{tag} does not point to the newest {newest_tag} (points to: {to})"
                ),
            );
        }
    }

    // コミットとの対応: タグ（git のリリース）> ラベル > 作成日時
    let latest = &a["latest"];
    let revision = latest["labels"][REVISION_LABEL].as_str();
    let created = latest["created"].as_str().and_then(parse_utc);
    let mut older = None;
    if a.get("current").is_some() && !release.is_null() && !link["tag"].is_null() {
        link["basis"] = json!("release_tag");
        link["commit"] = release["commit"].clone();
    } else if let Some(rev) = revision {
        link["basis"] = json!("label");
        link["commit"] = json!(rev);
        link["at_head"] = json!(head_commit.starts_with(rev) || rev.starts_with(head_commit));
    } else if let (Some(c), Some(h)) = (created, head_time) {
        link["basis"] = json!("time");
        link["at_head"] = json!(c >= h);
        // リリースのタグで作る系列は、ブランチの HEAD とイメージの新しさを比べない
        if c < h && release.is_null() && a.get("current").is_some_and(|c| c["expected"].get("version").is_none()) {
            older = Some(dm_core::tr!("{id}（{}）", "{id} ({})", str_of(&latest["tag"])));
        }
    }
    (link, older, latest.is_object() && revision.is_none())
}

fn first_line(s: &str) -> &str {
    s.lines().next().unwrap_or(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codes(v: &Value) -> Vec<(String, String)> {
        v["findings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| (str_of(&f["severity"]).to_string(), str_of(&f["code"]).to_string()))
            .collect()
    }

    #[test]
    fn release_line_findings() {
        let snap = json!({
            "lines": [{
                "system": "httpd", "line": "1.7", "repo": "httpd", "status": "active",
                "head": { "commit": "aaaa1111bbbb", "date": "2026-11-21T01:00:00Z" },
                "ci": { "state": "failure", "failed": ["build"] },
                "release": { "tag": "v1.7.1", "version": "1.7.1", "commit": "cccc", "commits_since": 3 },
                "remotes": [{ "remote": "mirror", "exists": true, "missing": 1, "extra": 0 }],
                "pull_requests": [{ "id": "5", "title": "bump", "bot": true, "ci": { "state": "failure" } }],
                "upstream": [{ "name": "tomcat", "value": "11.0.27", "latest": "11.0.30", "track": "11.0.*", "outdated": true }],
                "artifacts": [
                    { "id": "jar", "kind": "maven", "coordinates": "o:a", "latest": "1.7.0", "has_release": false },
                    { "id": "image", "kind": "image", "repository": "o/a",
                      "version_tags": [{ "tag": "1.7.0", "digest": "d1" }],
                      "moving_tags": [{ "tag": "1.7", "exists": true, "digest": "d0", "points_to": [] },
                                      { "tag": "latest", "exists": false }],
                      "current": { "expected": { "version": "1.7.1" }, "tag": null },
                      "latest": { "tag": "1.7.0", "created": "2026-11-01T00:00:00Z", "labels": {} } }
                ]
            }],
            "repos": [{ "system": "httpd", "repo": "httpd", "branches": [
                { "name": "dependabot/x", "kind": "bot", "stale": true },
                { "name": "v1.5", "kind": "line", "stale": true }
            ], "pull_requests": [] }]
        });
        let v = check(&snap);
        let c = codes(&v);
        for want in [
            ("error", "ci_failure"),
            ("warning", "unreleased"),
            ("warning", "remote_behind"),
            ("warning", "pr_ci_failure"),
            ("info", "bot_prs"),
            ("error", "release_not_published"),
            ("warning", "moving_tag_stale"),
            ("warning", "moving_tag_missing"),
            ("info", "stale_branches"),
            ("warning", "upstream_outdated"),
        ] {
            assert!(c.contains(&(want.0.to_string(), want.1.to_string())), "{want:?} が無い: {c:?}");
        }
        // jar と image の 2 つとも「リリースが無い」
        assert_eq!(c.iter().filter(|x| x.1 == "release_not_published").count(), 2);
        // リリースのタグで作る系列は HEAD とイメージの新しさを比べない
        assert!(!c.iter().any(|x| x.1 == "image_older_than_head"));
        // 系列のブランチは放置に数えない
        let stale = v["findings"].as_array().unwrap().iter().find(|f| f["code"] == "stale_branches").unwrap();
        assert!(stale["message"].as_str().unwrap().contains("1 本"), "{stale}");
        assert_eq!(v["summary"]["error"], 3);
        assert_eq!(v["findings"][0]["severity"], "error", "重い順");
        assert_eq!(v["links"][0]["artifacts"][0]["state"], "missing");
    }

    #[test]
    fn branch_built_images_and_status() {
        // zabbix の形: git のタグが無く、上流の版と日付のタグ。ラベルは source だけ
        let line = |status: &str, created: &str| {
            json!({
                "system": "zabbix", "line": "7.0", "repo": "z70", "status": status,
                "head": { "commit": "abcdef0123", "date": "2026-12-02T12:00:00Z" },
                "ci": { "state": "failure", "failed": ["build"] },
                "upstream": [{ "name": "zabbix", "value": "7.0.32" }],
                "artifacts": [{ "id": "server", "kind": "image", "repository": "t/zs",
                    "version_tags": [{ "tag": "7.0.32-b1", "digest": "d1" }],
                    "moving_tags": [{ "tag": "7.0-latest", "exists": true, "digest": "d1", "points_to": ["7.0.32-b1"] }],
                    "current": { "expected": { "upstream.zabbix": "7.0.32" }, "tag": "7.0.32-b1" },
                    "latest": { "tag": "7.0.32-b1", "created": created, "labels": { "org.opencontainers.image.source": "s" } } }]
            })
        };
        let v = check(&json!({ "lines": [line("active", "2026-12-01T00:00:00Z")], "repos": [] }));
        let c = codes(&v);
        assert!(c.contains(&("warning".into(), "image_older_than_head".into())), "{c:?}");
        assert!(c.contains(&("info".into(), "no_revision_label".into())), "{c:?}");
        assert!(!c.iter().any(|x| x.1 == "moving_tag_stale"));
        let art = &v["links"][0]["artifacts"][0];
        assert_eq!((art["basis"].as_str(), art["at_head"].as_bool()), (Some("time"), Some(false)), "{art}");
        assert_eq!(art["digest"], "d1");

        // HEAD より後に作られたイメージは指摘しない
        let v = check(&json!({ "lines": [line("active", "2026-12-02T15:00:00Z")], "repos": [] }));
        assert!(!codes(&v).iter().any(|x| x.1 == "image_older_than_head"));
        assert_eq!(v["links"][0]["artifacts"][0]["at_head"], true);

        // eol の系列はすべて info に下げる
        let v = check(&json!({ "lines": [line("eol", "2026-12-01T00:00:00Z")], "repos": [] }));
        assert!(codes(&v).iter().all(|x| x.0 == "info"), "{:?}", codes(&v));
        // dev は 1 段下げる
        assert_eq!(weigh("dev", "error"), "warning");
        assert_eq!(weigh("maintained", "error"), "error");
    }
}
