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
    Context::new(ws, Actor { kind: ActorKind::Agent, id: "test".into() }, channel)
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
fn lists_and_validates_all_projects() {
    let c = ctx("list", Channel::Cli);
    let list = run(&c, "project.list", json!({}));
    let ids: Vec<&str> = list.as_array().unwrap().iter().map(|p| p["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["billing", "portal", "tamacat"]);
    for p in list.as_array().unwrap() {
        assert!(p.get("load_error").is_none(), "{p}");
        let v = run(&c, "project.validate", json!({ "project": p["id"] }));
        assert_eq!(v["ok"], true, "{v}");
    }
    let show = run(&c, "project.show", json!({ "project": "billing" }));
    let kinds: Vec<&str> = show["forges"].as_array().unwrap().iter().map(|f| f["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["azure-devops", "codecommit"]);
}

/// 環境の無いプロジェクト（tamacat）の系列と成果物。系列を書かない App はリポジトリごとの系列を持つ。
#[test]
fn lists_lines_of_a_project_without_environments() {
    let c = ctx("lines", Channel::Cli);
    let show = run(&c, "project.show", json!({ "project": "tamacat" }));
    assert_eq!(show["environments"], json!([]));
    assert_eq!(show["channels"][0]["id"], "tamacat-mvn");

    let lines = run(&c, "line.list", json!({ "project": "tamacat", "app": "httpd" }));
    let ids: Vec<(&str, &str)> =
        lines.as_array().unwrap().iter().map(|l| (l["id"].as_str().unwrap(), l["branch"].as_str().unwrap())).collect();
    assert_eq!(ids, [("1.5", "master"), ("1.6", "v1.6"), ("1.7", "v1.7"), ("2.0", "v2.0")]);
    let l17 = &lines[2];
    assert_eq!(l17["status"], "active");
    assert_eq!(l17["updater"], "maven");
    assert_eq!(l17["artifacts"][1]["tags"], json!(["{version}", "1.7", "latest"]));

    let all = run(&c, "line.list", json!({ "project": "tamacat" }));
    let zabbix: Vec<&Value> = all.as_array().unwrap().iter().filter(|l| l["app"] == "zabbix").collect();
    assert_eq!(zabbix.len(), 4);
    assert!(zabbix.iter().all(|l| l["artifacts"].as_array().unwrap().len() == 4));
    let monitor = all.as_array().unwrap().iter().find(|l| l["app"] == "monitor").unwrap();
    assert_eq!((monitor["id"].as_str(), monitor["implicit"].as_bool()), (Some("monitor"), Some(true)));

    let app = run(&c, "app.show", json!({ "project": "tamacat", "app": "zabbix" }));
    assert_eq!(app["lines"].as_array().unwrap().len(), 4);
    assert!(execute(&c, "line.list", &json!({ "project": "tamacat", "app": "nope" })).is_err());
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
    // 反映先は手元の bare リポジトリにする（テストから外部へは接続しない）
    let root = ws.file.parent().unwrap().to_path_buf();
    let bare = root.join("delivery.git");
    assert!(std::process::Command::new("git").args(["init", "-q", "--bare"]).arg(&bare).status().unwrap().success());
    let app_toml = root.join("billing/apps/web-api/app.toml");
    let text = std::fs::read_to_string(&app_toml).unwrap().replace(
        "path = \"billing-web-api-delivery\", primary = true }",
        &format!("path = \"billing-web-api-delivery\", url = \"{}\", primary = true }}", file_url(&bare)),
    );
    std::fs::write(&app_toml, text).unwrap();
    let base = json!({ "project": "billing", "app": "web-api", "change": cr, "dry_run": true });
    let with_env = |env: &str| {
        let mut v = base.clone();
        v["env"] = env.into();
        v
    };
    let ai = Context::new(ws, Actor { kind: ActorKind::Agent, id: "claude".into() }, Channel::Mcp);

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
    let bob = Context::new(ai.ws, Actor { kind: ActorKind::Human, id: "billing-lead-bob".into() }, Channel::Cli);
    let input = json!({ "project": "billing", "app": "web-api", "change": cr });
    let e = execute(&bob, "change.approve", &input).unwrap_err();
    assert!(e.message.contains("提案者"), "{e}");
    // 一覧と台帳
    let list = run(&bob, "change.list", json!({ "project": "billing" }));
    assert_eq!(list[0]["state"], "validated", "{list}");
    let ledger = run(&bob, "ledger.verify", json!({ "project": "billing", "app": "web-api" }));
    assert_eq!(ledger[0]["ok"], true);
}

fn file_url(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    if s.starts_with('/') { format!("file://{s}") } else { format!("file:///{s}") }
}

/// PR 経由の反映と、レビュー用 PR の承認（GitHub の API は手元のモックサーバ、git は手元の bare リポジトリ）。
#[test]
fn pull_request_flow() {
    use dm_http::mock::{Reply, Server};
    let (ws, cr) = change_fixture("pr");
    let root = ws.file.parent().unwrap().to_path_buf();
    let mgmt = root.join("billing");
    let cr_json: Value =
        serde_json::from_str(&std::fs::read_to_string(mgmt.join(format!("apps/web-api/changes/{cr}.json"))).unwrap())
            .unwrap();
    let head = cr_json["head_commit"].as_str().unwrap().to_string();

    let h = head.clone();
    let cr2 = cr.clone();
    let server = Server::start(move |req| {
        assert_eq!(req.header("authorization"), Some("Bearer tok"), "{}", req.path);
        let pr = |n: u64, branch: &str, base: &str, merged: bool| {
            json!({ "number": n, "html_url": format!("https://github.example/pull/{n}"), "state": if merged { "closed" } else { "open" },
                    "merged": merged, "merge_commit_sha": "m2", "head": { "ref": branch, "sha": h }, "base": { "ref": base }, "user": { "login": "dm-bot" } })
        };
        match (req.method.as_str(), req.path.as_str()) {
            ("POST", "/repos/o/src/pulls") => {
                assert_eq!(req.json()["head"], format!("dm/{cr2}"));
                assert_eq!(req.json()["base"], "main");
                Reply::json(201, &pr(1, &format!("dm/{cr2}"), "main", false))
            }
            ("GET", "/repos/o/src/pulls/1") => Reply::json(200, &pr(1, &format!("dm/{cr2}"), "main", false)),
            ("GET", "/repos/o/src/pulls/1/reviews?per_page=100") => Reply::json(
                200,
                &json!([
                    { "user": { "login": "alice" }, "state": "APPROVED", "commit_id": h },
                    { "user": { "login": "dm-bot" }, "state": "APPROVED", "commit_id": h },
                    { "user": { "login": "carol" }, "state": "APPROVED", "commit_id": "old" }
                ]),
            ),
            ("POST", "/repos/o/delivery/pulls") => {
                assert_eq!(req.json()["head"], format!("dm/{cr2}/prod"));
                Reply::json(201, &pr(2, &format!("dm/{cr2}/prod"), "main", false))
            }
            ("GET", "/repos/o/delivery/pulls/2") => Reply::json(200, &pr(2, &format!("dm/{cr2}/prod"), "main", true)),
            ("GET", "/repos/o/delivery/pulls/2/reviews?per_page=100") => Reply::json(200, &json!([])),
            _ => Reply::text(404, "not found"),
        }
    });

    // 手元の bare リポジトリ（source と deploy）
    let bare = |name: &str| {
        let p = root.join(name);
        let out = std::process::Command::new("git").args(["init", "-q", "--bare"]).arg(&p).output().unwrap();
        assert!(out.status.success());
        file_url(&p)
    };
    let (src, delivery) = (bare("src.git"), bare("delivery.git"));
    let write = |rel: &str, text: String| std::fs::write(mgmt.join(rel), text).unwrap();
    write(
        "forges/gh.toml",
        format!(
            "kind = \"github\"\napi_url = \"{}\"\nauth = {{ method = \"token\", env = \"DM_TEST_GH_TOKEN\" }}\n",
            server.url()
        ),
    );
    write(
        "forges/ghe.toml",
        "kind = \"github\"\nbase_url = \"https://ghe.example.invalid\"\nauth = { method = \"token\", env = \"DM_TEST_GH_TOKEN\" }\n".into(),
    );
    write(
        "apps/web-api/app.toml",
        format!(
            "name = \"請求 API\"\n\n[[repo]]\nid = \"api\"\nrole = \"source\"\nbranch = \"main\"\nupdater = \"maven\"\nremotes = [\n  {{ name = \"origin\", forge = \"gh\", path = \"o/src\", url = \"{src}\", primary = true }},\n  {{ name = \"mirror\", forge = \"ghe\", path = \"o/mirror\" }},\n]\n\n[[repo]]\nid = \"api-delivery\"\nrole = \"deploy\"\nremotes = [ {{ name = \"origin\", forge = \"gh\", path = \"o/delivery\", url = \"{delivery}\", primary = true }} ]\n"
        ),
    );
    write(
        "apps/web-api/deploy/prod.toml",
        "[target]\nrepo = \"api-delivery\"\nmode = \"pull-request\"\nbranch = \"main\"\n".into(),
    );
    write(
        "envs/stage.toml",
        "publish_roles = [\"publisher-nonprod\"]\napprovals = 1\napproval_sources = [\"forge-pr\"]\n".into(),
    );
    write(
        "envs/prod.toml",
        "production = true\napprovals = 1\napproval_sources = [\"forge-pr\"]\npublish_roles = [\"publisher-prod\"]\n"
            .into(),
    );
    for args in [vec!["add", "."], vec!["commit", "-q", "-m", "pr fixture"]] {
        assert!(std::process::Command::new("git").args(&args).current_dir(&mgmt).status().unwrap().success());
    }
    // SAFETY: この環境変数はこのテストだけが使う
    unsafe { std::env::set_var("DM_TEST_GH_TOKEN", "tok") };

    let state_dir = ws.state_dir.clone();
    let as_user = |id: &str| {
        let mut ws = Workspace::load(&root.join("workspace.toml")).unwrap();
        ws.state_dir = state_dir.clone();
        Context::new(ws, Actor { kind: ActorKind::Human, id: id.into() }, Channel::Cli)
    };
    let bob = as_user("dev-bob");
    let base = json!({ "project": "billing", "app": "web-api", "change": cr });
    let with = |k: &str, v: &str| {
        let mut x = base.clone();
        x[k] = v.into();
        x
    };

    // レビュー用 PR（source リポジトリへ push して PR を作る）
    let r = run(&bob, "change.review", base.clone());
    assert_eq!(r["created"], true, "{r}");
    assert_eq!(r["pull_request"]["id"], "1");
    let r = run(&bob, "publish.run", with("env", "dev"));
    assert_eq!(r["pushed"]["commit"], head.as_str(), "{r}");
    // 反映先の env/test に別の系統のコミットがあると、fast-forward にならないので反映できない
    let other = root.join("other");
    std::fs::create_dir_all(&other).unwrap();
    let g = |args: &[&str]| {
        let out = std::process::Command::new("git").args(args).current_dir(&other).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    };
    g(&["init", "-q", "-b", "main"]);
    std::fs::write(other.join("x.txt"), "x").unwrap();
    g(&["add", "."]);
    g(&[
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@example.invalid",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "-q",
        "-m",
        "other",
    ]);
    g(&["push", "-q", &delivery, "HEAD:refs/heads/env/test"]);
    let mut dry = with("env", "test");
    dry["dry_run"] = true.into();
    let gt = run(&bob, "publish.run", dry.clone());
    assert_eq!(gt["ready"], false, "{gt}");
    assert!(gt["blockers"].to_string().contains("fast-forward"), "{gt}");
    // 反映先を消せば（新しいブランチとして）反映できる
    g(&["push", "-q", &delivery, ":refs/heads/env/test"]);
    assert_eq!(run(&bob, "publish.run", dry)["ready"], true);
    let r = run(&bob, "publish.run", with("env", "test"));
    assert_eq!(r["pushed"]["commit"], head.as_str(), "{r}");
    // stage: PR の承認（作成者 dm-bot と古いコミットへの承認は数えない）
    let mut dry = with("env", "stage");
    dry["dry_run"] = true.into();
    let g = run(&bob, "publish.run", dry);
    assert_eq!(g["ready"], true, "{g}");
    assert_eq!(g["approvals"], 1);
    run(&bob, "publish.run", with("env", "stage"));

    // prod: PR 経由（billing-lead-* は publisher-prod）
    let alice = as_user("billing-lead-alice");
    let r = run(&alice, "publish.run", with("env", "prod"));
    assert_eq!(r["pull_request"]["id"], "2", "{r}");
    assert_eq!(r["release"], "https://github.example/pull/2");

    let v = run(&alice, "change.verify", base.clone());
    assert_eq!(v["state"], "verified", "{v}");
    let d = run(&alice, "change.diff", base.clone());
    // このフィクスチャは base = head（差分なし）
    assert_eq!((d["head"].as_str(), d["base"].as_str()), (Some(head.as_str()), Some(head.as_str())), "{d}");
    assert_eq!(d["files"], json!([]));
    let shown = run(&alice, "change.show", base.clone());
    assert_eq!(shown["publishes"][3]["pull_request"]["merge_commit"], "m2");
    assert_eq!(shown["review"]["url"], "https://github.example/pull/1");

    // git の資格情報ヘルパー（token 方式）
    let c = run(
        &alice,
        "git.credential",
        json!({ "project": "billing", "protocol": "https", "host": "ghe.example.invalid", "path": "o/mirror.git" }),
    );
    assert_eq!(
        (c["forge"].as_str(), c["username"].as_str(), c["password"].as_str()),
        (Some("ghe"), Some("x-access-token"), Some("tok"))
    );
    assert!(execute(&alice, "git.credential", &json!({ "project": "billing", "host": "evil.example" })).is_err());
    // 監査ログに資格情報を残さない
    let audit = std::fs::read_to_string(state_dir.join("projects/billing/audit.jsonl")).unwrap();
    assert!(!audit.contains("\"tok\""));
    let ledger = run(&alice, "ledger.verify", json!({ "project": "billing", "app": "web-api" }));
    assert_eq!(ledger[0]["ok"], true);
}

/// 並行に実行しても監査ログのハッシュチェーンが切れない（GUI は読み取りを並行に実行する）。
#[test]
fn concurrent_ops_keep_audit_chain() {
    let c = std::sync::Arc::new(ctx("concurrent", Channel::Gui));
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let c = std::sync::Arc::clone(&c);
            std::thread::spawn(move || {
                for _ in 0..10 {
                    run(&c, "project.list", json!({}));
                    run(&c, "env.list", json!({ "project": "billing" }));
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    let v = run(&c, "audit.verify", json!({ "project": "billing" }));
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["records"], 80, "{v}");
    let v = run(&c, "audit.verify", json!({}));
    assert_eq!(v["ok"], true, "{v}");
}

/// イメージの反映: 最初の環境で blob とマニフェストを送り、次の環境では同じ digest にタグを付けるだけ（レジストリは手元のモック）。
#[test]
fn image_publish_flow() {
    let (ws, cr) = change_fixture("image");
    let root = ws.file.parent().unwrap().to_path_buf();
    let mgmt = root.join("billing");
    let (server, store) = dm_oci::mock::registry();
    // 検証でビルドしたイメージ（アーカイブ）を用意する
    let (archive, digest) = dm_oci::archive::sample::image_archive(&root.join("images"), b"app-layer");
    let var = format!("DM_TEST_REGISTRY_TOKEN_{}", std::process::id());
    // SAFETY: このテストだけが使う名前の環境変数
    unsafe { std::env::set_var(&var, "p") };
    std::fs::create_dir_all(mgmt.join("registries")).unwrap();
    std::fs::write(
        mgmt.join("registries/local.toml"),
        format!("url = \"{}\"\nauth = {{ method = \"token\", env = \"{var}\", user = \"u\" }}\n", server.url()),
    )
    .unwrap();
    let app_toml = mgmt.join("apps/web-api/app.toml");
    let mut text = std::fs::read_to_string(&app_toml).unwrap();
    text.push_str(
        "\n[[image]]\nid = \"api\"\nrepo = \"api\"\nregistry = \"local\"\nrepository = \"billing/web-api\"\n",
    );
    std::fs::write(&app_toml, text).unwrap();
    for env in ["dev", "test"] {
        std::fs::write(
            mgmt.join(format!("apps/web-api/deploy/{env}.toml")),
            "[image]\nimage = \"api\"\ntags = [\"{env}\", \"{env}-{commit}\"]\n",
        )
        .unwrap();
    }
    let cr_path = mgmt.join(format!("apps/web-api/changes/{cr}.json"));
    let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&cr_path).unwrap()).unwrap();
    v["validation"] = json!({ "at": "2026-12-03T00:00:00Z", "outcome": "passed", "images": [{
        "image": "api", "digest": digest, "size": 1, "archive": archive.to_string_lossy(), "engine": "podman",
        "vulnerabilities": { "low": 1 }, "blocking": []
    }]});
    std::fs::write(&cr_path, serde_json::to_string_pretty(&v).unwrap()).unwrap();

    let ai = Context::new(ws, Actor { kind: ActorKind::Agent, id: "claude".into() }, Channel::Mcp);
    let input = |env: &str| json!({ "project": "billing", "app": "web-api", "change": cr, "env": env });
    let issues = run(&ai, "config.check", json!({ "project": "billing" }));
    assert!(!issues.to_string().contains("registries/local.toml"), "{issues}");

    // dev: blob とマニフェストを送る
    let dev = run(&ai, "publish.run", input("dev"));
    assert_eq!(dev["image"]["digest"], digest.as_str(), "{dev}");
    assert_eq!(dev["image"]["repository"], format!("{}/billing/web-api", server.url().trim_start_matches("http://")));
    assert_eq!(dev["image"]["pushed"], true, "{dev}");
    let commit = v["head_commit"].as_str().unwrap()[..12].to_string();
    assert_eq!(dev["image"]["tags"], json!(["dev", format!("dev-{commit}")]));
    assert!(dev["pushed"].is_null(), "git へは push しない: {dev}");
    let blobs_after_dev = store.lock().unwrap().blobs.len();
    assert_eq!(blobs_after_dev, 2);
    let uploads = |s: &dm_http::mock::Server| {
        s.requests().iter().filter(|r| r.method == "PUT" && r.path.contains("/blobs/")).count()
    };
    assert_eq!(uploads(&server), 2);

    // test: 同じ digest にタグを付けるだけ（blob は送らない）
    let test = run(&ai, "publish.run", input("test"));
    assert_eq!(test["image"]["pushed"], false, "{test}");
    assert_eq!(test["image"]["digest"], digest.as_str());
    assert_eq!(uploads(&server), 2);
    {
        let st = store.lock().unwrap();
        let tagged = |t: &str| {
            st.manifests.get(&("billing/web-api".to_string(), t.to_string())).map(|(_, b)| dm_oci::sha256_digest(b))
        };
        assert_eq!(tagged("dev").as_deref(), Some(digest.as_str()));
        assert_eq!(tagged("test").as_deref(), Some(digest.as_str()));
    }

    // 確認: タグが digest を指していること
    let verify = run(&ai, "change.verify", json!({ "project": "billing", "app": "web-api", "change": cr }));
    assert_eq!(verify["results"][0]["verified"], true, "{verify}");
    assert_eq!(verify["results"][1]["image"]["verified"], true, "{verify}");
    // タグが別の digest に付け替えられていれば確認できない
    store.lock().unwrap().manifests.get_mut(&("billing/web-api".to_string(), "dev".to_string())).unwrap().1 =
        b"{}".to_vec();
    let shown = run(&ai, "change.show", json!({ "project": "billing", "app": "web-api", "change": cr }));
    assert_eq!(shown["publishes"][0]["verified"], true, "記録済みの確認は保つ: {shown}");

    // ビルドされていないイメージは反映できない
    let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&cr_path).unwrap()).unwrap();
    v["validation"]["images"] = json!([]);
    v["publishes"] = json!([]);
    std::fs::write(&cr_path, serde_json::to_string_pretty(&v).unwrap()).unwrap();
    let dry = run(
        &ai,
        "publish.run",
        json!({ "project": "billing", "app": "web-api", "change": cr, "env": "dev", "dry_run": true }),
    );
    assert!(dry["blockers"].to_string().contains("ビルドされていません"), "{dry}");
    unsafe { std::env::remove_var(&var) };
}

/// 実際の podman / docker と trivy でビルド・スキャンする（`cargo test -p dm-ops -- --ignored real_image_build`）。
/// `FROM scratch` のイメージなので、ベースイメージの取得はしない。
#[test]
#[ignore = "podman / docker と trivy が必要"]
fn real_image_build() {
    let (ws, cr) = change_fixture("real-image");
    let root = ws.file.parent().unwrap().to_path_buf();
    // 依存のスキャンに使う software-update-checker-cli の場所（PATH に無いとき）
    let ws = match std::env::var("DM_TEST_SUC") {
        Ok(suc) => {
            let text = std::fs::read_to_string(&ws.file).unwrap();
            let tools = format!(
                "[tools.software-update-checker-cli]
path = {suc:?}
"
            );
            std::fs::write(&ws.file, format!("{tools}{text}")).unwrap();
            let mut w = Workspace::load(&ws.file).unwrap();
            w.state_dir = ws.state_dir.clone();
            w
        }
        Err(_) => ws,
    };
    let mgmt = root.join("billing");
    let work = root.join("work");
    std::fs::write(work.join("hello.txt"), "hello\n").unwrap();
    std::fs::write(work.join("Dockerfile"), "FROM scratch\nCOPY hello.txt /hello.txt\n").unwrap();
    std::fs::create_dir_all(mgmt.join("registries")).unwrap();
    std::fs::write(mgmt.join("registries/local.toml"), "url = \"http://127.0.0.1:5000\"\n").unwrap();
    let app_toml = mgmt.join("apps/web-api/app.toml");
    let mut text = std::fs::read_to_string(&app_toml).unwrap();
    text.push_str(
        "\n[[image]]\nid = \"api\"\nrepo = \"api\"\nregistry = \"local\"\nrepository = \"billing/web-api\"\n",
    );
    std::fs::write(&app_toml, text).unwrap();
    let human = Context::new(ws, Actor { kind: ActorKind::Human, id: "bob".into() }, Channel::Cli);
    let v = run(&human, "change.validate", json!({ "project": "billing", "app": "web-api", "change": cr }));
    let images = v["validation"]["images"].as_array().cloned().unwrap_or_default();
    assert_eq!(images.len(), 1, "{v}");
    let img = &images[0];
    assert!(dm_oci::valid_digest(img["digest"].as_str().unwrap()), "{img}");
    let a = dm_oci::archive::Archive::open(Path::new(img["archive"].as_str().unwrap())).unwrap();
    assert_eq!(a.image().unwrap().digest, img["digest"].as_str().unwrap());
    // podman が作ったアーカイブをそのままレジストリへ送れる（digest が変わらない）
    let (server, _store) = dm_oci::mock::registry();
    let creds = dm_oci::Credentials::Basic { user: "u".into(), password: dm_http::Secret::new("p") };
    let reg = dm_oci::Registry::new(&server.url(), creds, &[]).unwrap();
    let pushed = dm_oci::push(&reg, "billing/web-api", &a, &["dev".into()]).unwrap();
    assert_eq!(pushed.digest, img["digest"].as_str().unwrap());
    assert_eq!(reg.manifest_digest("billing/web-api", "dev").unwrap().as_deref(), Some(pushed.digest.as_str()));
    eprintln!("{}", serde_json::to_string_pretty(&v["validation"]).unwrap());
}
