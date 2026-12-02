//! examples/ のワークスペース（2 プロジェクト）で操作を確かめる。状態は一時ディレクトリに書く。

use super::*;
use dm_core::audit::ActorKind;
use serde_json::json;
use std::path::Path;

fn ctx(name: &str, channel: Channel) -> Context {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/workspace.toml");
    let mut ws = Workspace::load(&file).unwrap();
    ws.state_dir = std::env::temp_dir().join(format!("dm-ops-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&ws.state_dir);
    Context { ws, actor: Actor { kind: ActorKind::Agent, id: "test".into() }, channel }
}

fn run(c: &Context, op: &str, input: Value) -> Value {
    execute(c, op, &input).unwrap_or_else(|e| panic!("{op}: {e}"))
}

#[test]
fn registry_is_consistent() {
    let ops = registry();
    let mut names = std::collections::BTreeSet::new();
    for op in &ops {
        assert!(names.insert(op.name), "重複: {}", op.name);
        let tool = op.tool_name();
        assert!(tool.len() <= 64 && tool.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'), "{tool}");
        let schema = (op.input)();
        assert_eq!(schema["type"], "object", "{}", op.name);
        // AI に公開しない操作は手元の状態を変えるものに限る
        if !op.ai {
            assert_eq!(op.access, Access::LocalWrite, "{}", op.name);
        }
    }
    assert!(find("finding_list").is_some());
}

#[test]
fn lists_and_validates_both_projects() {
    let c = ctx("list", Channel::Cli);
    let list = run(&c, "project.list", json!({}));
    let ids: Vec<&str> = list.as_array().unwrap().iter().map(|p| p["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["billing", "portal"]);
    for p in list.as_array().unwrap() {
        assert!(p.get("load_error").is_none(), "{p}");
        let v = run(&c, "project.validate", json!({ "project": p["id"] }));
        assert_eq!(v["ok"], true, "{v}");
    }
    let show = run(&c, "project.show", json!({ "project": "billing" }));
    let kinds: Vec<&str> = show["forges"].as_array().unwrap().iter().map(|f| f["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["azure-devops", "codecommit"]);
}

#[test]
fn resolves_remotes_across_forges() {
    let c = ctx("repo", Channel::Cli);
    let repos = run(&c, "repo.list", json!({ "project": "billing", "app": "web-api" }));
    let urls: Vec<&str> = repos.as_array().unwrap().iter().map(|r| r["remotes"][0]["url"].as_str().unwrap()).collect();
    assert_eq!(
        urls,
        [
            "https://dev.azure.com/example-org/billing/_git/web-api",
            "https://git-codecommit.ap-northeast-1.amazonaws.com/v1/repos/billing-web-api-delivery",
        ]
    );
    let api = &repos[0];
    assert_eq!(api["checkout"]["managed"], false);
    assert_eq!(api["checkout"]["exists"], true);
    assert_eq!(repos[1]["checkout"]["managed"], true);
}

#[test]
fn diffs_environment_config() {
    let c = ctx("diff", Channel::Mcp);
    let d = run(&c, "diff.env", json!({ "project": "billing", "app": "web-api", "from": "stage", "to": "prod" }));
    let keys: Vec<&str> = d["entries"].as_array().unwrap().iter().map(|e| e["key"].as_str().unwrap()).collect();
    assert!(keys.contains(&"spring.datasource.hikari.maximum-pool-size"), "{keys:?}");
    assert!(keys.contains(&"payment.timeout-ms"));
    assert!(keys.contains(&"feature.bulk-export"));
    assert!(
        !keys.iter().any(|k| k.starts_with("spring.datasource.url") || k.contains("password") || k.contains("api-key"))
    );
    assert!(d["excluded"].as_u64().unwrap() >= 4);

    let raw = run(
        &c,
        "diff.env",
        json!({ "project": "billing", "app": "web-api", "from": "stage", "to": "prod", "view": "raw" }),
    );
    let key = raw["entries"].as_array().unwrap().iter().find(|e| e["key"] == "payment.api-key").unwrap();
    assert_eq!(key["to"], "********", "平文のシークレットは返さない");

    let checks = run(&c, "config.check", json!({ "project": "billing", "app": "web-api" }));
    let rules: Vec<(String, String)> = checks[0]["issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| (i["rule"].as_str().unwrap().to_string(), i["key"].as_str().unwrap().to_string()))
        .collect();
    assert!(rules.contains(&("plain_secret".into(), "payment.api-key".into())), "{rules:?}");
    assert!(rules.contains(&("must_equal".into(), "feature.bulk-export".into())), "{rules:?}");

    let portal = run(&c, "diff.env", json!({ "project": "portal", "app": "portal-web", "from": "dev", "to": "prod" }));
    let keys: Vec<&str> = portal["entries"].as_array().unwrap().iter().map(|e| e["key"].as_str().unwrap()).collect();
    assert_eq!(keys, ["features.chat"]);
}

#[test]
fn enforces_channel_and_records_audit() {
    let c = ctx("audit", Channel::Mcp);
    let err = execute(&c, "project.init", &json!({ "id": "x", "path": "x" })).unwrap_err();
    assert_eq!(err.kind, dm_core::error::ErrorKind::Denied);
    let err = execute(&c, "app.show", &json!({ "project": "billing" })).unwrap_err();
    assert!(err.message.contains("app"), "{err}");
    run(&c, "app.list", json!({ "project": "billing" }));
    let f = run(&c, "finding.list", json!({ "project": "portal" }));
    assert_eq!(f["not_scanned"], json!(["portal-web"]));

    let v = run(&c, "audit.verify", json!({ "project": "billing" }));
    assert_eq!(v["records"], 2, "app.show の検証エラーと app.list");
    let text = std::fs::read_to_string(c.ws.project_state_dir("billing").join("audit.jsonl")).unwrap();
    assert!(text.contains("\"result\":\"error\"") && text.contains("\"kind\":\"agent\""));
    let ws_log = run(&c, "audit.verify", json!({}));
    // 検証は自分自身の記録より前に行うため、project.init（denied）の 1 件だけ
    assert_eq!(ws_log["records"], 1);
    std::fs::remove_dir_all(&c.ws.state_dir).ok();
}

#[test]
fn initializes_a_project() {
    let mut c = ctx("init", Channel::Cli);
    let dir = c.ws.state_dir.clone();
    std::fs::create_dir_all(&dir).unwrap();
    let ws_file = dir.join("workspace.toml");
    std::fs::write(&ws_file, "lang = \"ja\"\n").unwrap();
    c.ws = Workspace::load(&ws_file).unwrap();
    let out = run(
        &c,
        "project.init",
        json!({ "id": "newproj", "path": "mgmt/newproj", "name": "新規", "environments": "dev,prod" }),
    );
    assert_eq!(out["registered"], true);
    c.ws = Workspace::load(&ws_file).unwrap();
    let v = run(&c, "project.validate", json!({ "project": "newproj" }));
    assert_eq!(v["ok"], true, "{v}");
    assert!(execute(&c, "project.init", &json!({ "id": "newproj", "path": "mgmt/other" })).is_err());
    std::fs::remove_dir_all(&dir).ok();
}

/// 一時ディレクトリに billing の管理リポジトリ（git）と、提案済みの作業コピーを作る。
fn change_fixture(name: &str) -> (Workspace, String) {
    use std::process::Command;
    let root = std::env::temp_dir().join(format!("dm-ops-change-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let git = |dir: &Path, args: &[&str]| {
        let out = Command::new("git").args(args).current_dir(dir).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    let init = |dir: &Path| {
        git(dir, &["init", "-q", "-b", "main"]);
        git(dir, &["config", "user.email", "bob@example.invalid"]);
        git(dir, &["config", "user.name", "bob"]);
        git(dir, &["config", "commit.gpgsign", "false"]);
    };
    // 管理リポジトリ
    let mgmt = root.join("billing");
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/projects/billing");
    copy_dir(&src, &mgmt);
    init(&mgmt);
    git(&mgmt, &["add", "."]);
    git(&mgmt, &["commit", "-q", "-m", "init"]);
    // 提案の作業コピー
    let work = root.join("work");
    std::fs::create_dir_all(&work).unwrap();
    init(&work);
    std::fs::write(work.join("pom.xml"), "<project/>").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "update"]);
    let head = git(&work, &["rev-parse", "HEAD"]);
    let cr = json!({
        "id": "CR-20261203-test01", "project": "billing", "app": "web-api", "repo": "api", "title": "test",
        "state": "validated", "proposer": { "kind": "human", "id": "bob" }, "created_at": "2026-12-03T00:00:00Z",
        "base_branch": "main", "base_commit": head, "branch": "dm/CR-20261203-test01", "head_commit": head,
        "proposer_email": "bob@example.invalid", "workdir": work.to_string_lossy(), "updater": "maven",
    });
    let path = mgmt.join("apps/web-api/changes/CR-20261203-test01.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, serde_json::to_string_pretty(&cr).unwrap()).unwrap();
    git(&mgmt, &["add", "."]);
    git(&mgmt, &["commit", "-q", "-m", "cr"]);

    let ws_file = root.join("workspace.toml");
    std::fs::write(&ws_file, "[[project]]\nid = \"billing\"\npath = \"billing\"\n").unwrap();
    let mut ws = Workspace::load(&ws_file).unwrap();
    ws.state_dir = root.join("state");
    (ws, "CR-20261203-test01".into())
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            copy_dir(&p, &to.join(e.file_name()));
        } else {
            std::fs::copy(&p, to.join(e.file_name())).unwrap();
        }
    }
}

#[test]
fn publish_gates() {
    let (ws, cr) = change_fixture("gates");
    let base = json!({ "project": "billing", "app": "web-api", "change": cr, "dry_run": true });
    let with_env = |env: &str| {
        let mut v = base.clone();
        v["env"] = env.into();
        v
    };
    let ai = Context { ws, actor: Actor { kind: ActorKind::Agent, id: "claude".into() }, channel: Channel::Mcp };

    // dev: 承認不要・agent:* は publisher-nonprod を持つ
    let dev = run(&ai, "publish.run", with_env("dev"));
    assert_eq!(dev["ready"], true, "{dev}");
    // stage: 昇格順
    let stage = run(&ai, "publish.run", with_env("stage"));
    assert!(stage["blockers"].to_string().contains("昇格順"), "{stage}");
    // prod: 承認・ロール・AI からの本番反映の禁止
    let prod = run(&ai, "publish.run", with_env("prod"));
    let b = prod["blockers"].to_string();
    assert!(b.contains("承認が足りません") && b.contains("publisher-prod") && b.contains("AI（MCP）"), "{b}");
    // 承認は AI（MCP）に公開しない
    let e = execute(&ai, "change.approve", &base).unwrap_err();
    assert_eq!(e.kind, dm_core::error::ErrorKind::Denied);
    // 提案者自身は承認できない
    let bob = Context {
        ws: ai.ws,
        actor: Actor { kind: ActorKind::Human, id: "billing-lead-bob".into() },
        channel: Channel::Cli,
    };
    let input = json!({ "project": "billing", "app": "web-api", "change": cr });
    let e = execute(&bob, "change.approve", &input).unwrap_err();
    assert!(e.message.contains("提案者"), "{e}");
    // 一覧と台帳
    let list = run(&bob, "change.list", json!({ "project": "billing" }));
    assert_eq!(list[0]["state"], "validated", "{list}");
    let ledger = run(&bob, "ledger.verify", json!({ "project": "billing", "app": "web-api" }));
    assert_eq!(ledger[0]["ok"], true);
}
