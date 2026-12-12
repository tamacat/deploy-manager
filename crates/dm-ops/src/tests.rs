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
fn english_summaries_and_inputs() {
    use dm_core::i18n::{Language, with_language};
    // 表示言語が英語なら、操作の説明・入力の説明・エラーに日本語が残らない（翻訳の漏れを見つける）
    let ja = |s: &str| s.chars().any(|c| matches!(c, '\u{3040}'..='\u{30ff}' | '\u{4e00}'..='\u{9fff}'));
    with_language(Language::English, || {
        for op in registry() {
            assert!(!ja(op.summary), "{}: {}", op.name, op.summary);
            let schema = (op.input)().to_string();
            assert!(!ja(&schema), "{}: {schema}", op.name);
        }
        let c = ctx("english", Channel::Cli);
        let e = execute(&c, "system.show", &json!({ "project": "billing", "system": "nothing" })).unwrap_err();
        assert!(!ja(&e.to_string()), "{e}");
    });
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
        // AI に公開しない操作は、状態を変えるもの（手元への書き込みと、人だけが行う外部への書き込み）に限る
        if !op.ai {
            assert_ne!(op.access, Access::Read, "{}", op.name);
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
    let forges: Vec<(&str, &str)> = show["forges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (f["id"].as_str().unwrap(), f["kind"].as_str().unwrap()))
        .collect();
    assert_eq!(forges, [("delivery-git", "generic"), ("dev-git", "generic")]);
}

/// 環境の無いプロジェクト（tamacat）の系列と成果物。系列を書かない システムはリポジトリごとの系列を持つ。
#[test]
fn lists_lines_of_a_project_without_environments() {
    let c = ctx("lines", Channel::Cli);
    let show = run(&c, "project.show", json!({ "project": "tamacat" }));
    assert_eq!(show["environments"], json!([]));
    assert_eq!(show["channels"][0]["id"], "tamacat-mvn");

    let lines = run(&c, "line.list", json!({ "project": "tamacat", "system": "httpd" }));
    let ids: Vec<(&str, &str)> =
        lines.as_array().unwrap().iter().map(|l| (l["id"].as_str().unwrap(), l["branch"].as_str().unwrap())).collect();
    assert_eq!(ids, [("1.5", "master"), ("1.6", "v1.6"), ("1.7", "v1.7"), ("2.0", "v2.0")]);
    let l17 = &lines[2];
    assert_eq!(l17["status"], "active");
    assert_eq!(l17["updater"], "maven");
    assert_eq!(l17["artifacts"][1]["tags"], json!(["{version}", "1.7", "latest"]));

    let all = run(&c, "line.list", json!({ "project": "tamacat" }));
    let zabbix: Vec<&Value> = all.as_array().unwrap().iter().filter(|l| l["system"] == "zabbix").collect();
    assert_eq!(zabbix.len(), 4);
    assert!(zabbix.iter().all(|l| l["artifacts"].as_array().unwrap().len() == 4));
    let monitor = all.as_array().unwrap().iter().find(|l| l["system"] == "monitor").unwrap();
    assert_eq!((monitor["id"].as_str(), monitor["implicit"].as_bool()), (Some("monitor"), Some(true)));

    let app = run(&c, "system.show", json!({ "project": "tamacat", "system": "zabbix" }));
    assert_eq!(app["lines"].as_array().unwrap().len(), 4);
    assert!(execute(&c, "line.list", &json!({ "project": "tamacat", "system": "nope" })).is_err());
}

#[test]
fn resolves_remotes_across_forges() {
    let c = ctx("repo", Channel::Cli);
    let repos = run(&c, "repo.list", json!({ "project": "billing", "system": "web-api" }));
    let urls: Vec<&str> = repos.as_array().unwrap().iter().map(|r| r["remotes"][0]["url"].as_str().unwrap()).collect();
    assert_eq!(urls, ["file:///srv/git/billing/web-api", "file:///srv/git/delivery/billing-web-api-delivery",]);
    let api = &repos[0];
    assert_eq!(api["checkout"]["managed"], false);
    assert_eq!(api["checkout"]["exists"], true);
    assert_eq!(repos[1]["checkout"]["managed"], true);
}

#[test]
fn diffs_environment_config() {
    let c = ctx("diff", Channel::Mcp);
    let d = run(&c, "diff.env", json!({ "project": "billing", "system": "web-api", "from": "stage", "to": "prod" }));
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
        json!({ "project": "billing", "system": "web-api", "from": "stage", "to": "prod", "view": "raw" }),
    );
    let key = raw["entries"].as_array().unwrap().iter().find(|e| e["key"] == "payment.api-key").unwrap();
    assert_eq!(key["to"], "********", "平文のシークレットは返さない");

    let checks = run(&c, "config.check", json!({ "project": "billing", "system": "web-api" }));
    let rules: Vec<(String, String)> = checks[0]["issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| (i["rule"].as_str().unwrap().to_string(), i["key"].as_str().unwrap().to_string()))
        .collect();
    assert!(rules.contains(&("plain_secret".into(), "payment.api-key".into())), "{rules:?}");
    assert!(rules.contains(&("must_equal".into(), "feature.bulk-export".into())), "{rules:?}");

    let portal =
        run(&c, "diff.env", json!({ "project": "portal", "system": "portal-web", "from": "dev", "to": "prod" }));
    let keys: Vec<&str> = portal["entries"].as_array().unwrap().iter().map(|e| e["key"].as_str().unwrap()).collect();
    assert_eq!(keys, ["features.chat"]);
}

#[test]
fn enforces_channel_and_records_audit() {
    let c = ctx("audit", Channel::Mcp);
    let err = execute(&c, "project.init", &json!({ "id": "x", "path": "x" })).unwrap_err();
    assert_eq!(err.kind, dm_core::error::ErrorKind::Denied);
    let err = execute(&c, "system.show", &json!({ "project": "billing" })).unwrap_err();
    assert!(err.message.contains("system"), "{err}");
    run(&c, "system.list", json!({ "project": "billing" }));
    let f = run(&c, "finding.list", json!({ "project": "portal" }));
    assert_eq!(f["not_scanned"], json!(["portal-web"]));

    let v = run(&c, "audit.verify", json!({ "project": "billing" }));
    assert_eq!(v["records"], 2, "system.show の検証エラーと system.list");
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

/// 既にある管理リポジトリ（別の場所で作って clone したもの）を登録する。リモートには接続しない
#[test]
fn registers_an_existing_project() {
    use std::process::Command;
    let mut c = ctx("register", Channel::Cli);
    let dir = c.ws.state_dir.clone();
    std::fs::create_dir_all(&dir).unwrap();
    let ws_file = dir.join("workspace.toml");
    std::fs::write(&ws_file, "# 手で書いたコメント\nlang = \"ja\"\n").unwrap();
    c.ws = Workspace::load(&ws_file).unwrap();
    // 別の人の手元: 管理リポジトリを作る（登録はしない）
    let out = run(
        &c,
        "project.init",
        json!({ "id": "shared", "path": "origin/shared", "environments": "dev,prod", "no_register": true }),
    );
    assert_eq!(out["registered"], false);
    let origin = dir.join("origin/shared");
    let git = |cwd: &Path, args: &[&str]| {
        let o = Command::new("git").args(args).current_dir(cwd).output().unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    };
    if out["management"]["commit"].is_null() {
        for (k, v) in [("user.email", "a@example.invalid"), ("user.name", "a"), ("commit.gpgsign", "false")] {
            git(&origin, &["config", k, v]);
        }
        git(&origin, &["commit", "-q", "-m", "init"]);
    }
    // 自分の手元: clone して登録する
    git(&dir, &["clone", "-q", &origin.to_string_lossy(), "mine"]);

    // project.toml の無い場所・ID の違いは登録しない
    assert!(execute(&c, "project.register", &json!({ "path": "origin" })).is_err());
    assert!(execute(&c, "project.register", &json!({ "path": "mine", "id": "other" })).is_err());
    let before = std::fs::read_to_string(&ws_file).unwrap();
    assert!(!before.contains("[[project]]"), "失敗したら workspace.toml を変えない");

    let v = run(&c, "project.register", json!({ "path": "mine" }));
    assert_eq!((v["project"].as_str(), v["registered"].as_bool()), (Some("shared"), Some(true)), "{v}");
    assert_eq!(v["management"]["git"], true, "{v}");
    assert!(v["management"]["commit"].as_str().is_some_and(|s| s.len() == 40), "{v}");
    assert!(v["management"]["origin"].as_str().unwrap().contains("shared"), "{v}");
    assert_eq!(v["errors"], 0, "{v}");
    let text = std::fs::read_to_string(&ws_file).unwrap();
    assert!(text.starts_with("# 手で書いたコメント\nlang = \"ja\"\n"), "{text}");
    c.ws = Workspace::load(&ws_file).unwrap();
    let list = run(&c, "project.list", json!({}));
    assert_eq!(list[0]["id"], "shared", "{list}");
    assert!(list[0].get("load_error").is_none(), "{list}");

    // 同じ ID・同じ場所は 2 度登録しない
    assert!(execute(&c, "project.register", &json!({ "path": "mine" })).is_err());
    let t = dir.join("mine/project.toml");
    let s = std::fs::read_to_string(&t).unwrap().replace("id = \"shared\"", "id = \"renamed\"");
    std::fs::write(&t, s).unwrap();
    let err = execute(&c, "project.register", &json!({ "path": "mine" })).unwrap_err();
    assert!(err.message.contains("shared"), "{err}");
    std::fs::remove_dir_all(&dir).ok();
}

/// 設定の操作（S2）: プロジェクトの作成（git にする）、設定の変更、システムの追加・変更・削除。
/// コメントを残して書き換え、操作ごとにコミットする。
#[test]
fn edits_project_and_systems() {
    use std::process::Command;
    let mut c = ctx("setup", Channel::Cli);
    let dir = c.ws.state_dir.clone();
    std::fs::create_dir_all(&dir).unwrap();
    let ws_file = dir.join("workspace.toml");
    std::fs::write(&ws_file, "").unwrap();
    c.ws = Workspace::load(&ws_file).unwrap();
    let out = run(&c, "project.init", json!({ "id": "edit", "path": "mgmt/edit", "environments": "dev,stage,prod" }));
    assert_eq!(out["management"]["git"], true, "{out}");
    c.ws = Workspace::load(&ws_file).unwrap();
    let root = dir.join("mgmt/edit");
    let git = |args: &[&str]| {
        let o = Command::new("git").args(args).current_dir(&root).output().unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    };
    git(&["config", "user.email", "setup@example.invalid"]);
    git(&["config", "user.name", "setup"]);
    git(&["config", "commit.gpgsign", "false"]);
    if out["management"]["commit"].is_null() {
        // git の利用者の設定が無い環境では、最初のコミットは手で行う
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "init"]);
    }
    let subject = || git(&["log", "-1", "--format=%s"]);

    // プロジェクトの設定: コメントは残る
    let v = run(&c, "project.update", json!({ "project": "edit", "name": "編集の試験", "description": "説明" }));
    assert_eq!(v["changed"], json!(["name", "description"]));
    let text = std::fs::read_to_string(root.join("project.toml")).unwrap();
    assert!(text.contains("# プロジェクト定義") && text.contains("name = \"編集の試験\""), "{text}");
    assert_eq!(subject(), "dm: プロジェクト edit の設定を変更");
    let v = run(&c, "project.update", json!({ "project": "edit", "name": "編集の試験" }));
    assert_eq!(v["changed"], json!([]));

    // システムの追加: 環境はプロジェクトの順にそろえる
    let v = run(&c, "system.create", json!({ "project": "edit", "system": "api", "name": "API", "envs": "prod,dev" }));
    assert!(v["commit"]["id"].is_string(), "{v}");
    assert_eq!(subject(), "dm: システム api を追加");
    let s = run(&c, "system.show", json!({ "project": "edit", "system": "api" }));
    assert_eq!((s["name"].as_str(), s["envs"].clone()), (Some("API"), json!(["dev", "prod"])));
    for bad in [
        json!({ "project": "edit", "system": "api" }),
        json!({ "project": "edit", "system": "Bad ID" }),
        json!({ "project": "edit", "system": "web", "envs": "qa" }),
    ] {
        assert!(execute(&c, "system.create", &bad).is_err(), "{bad}");
    }
    assert!(!root.join("systems/web").exists(), "失敗した追加は何も残さない");

    // システムの変更: 人が書いたコメントは残る。環境を空にするとプロジェクトの全環境
    let f = root.join("systems/api/system.toml");
    let text = std::fs::read_to_string(&f).unwrap().replace("name = \"API\"", "name = \"API\" # 画面に出す名前");
    std::fs::write(
        &f,
        format!(
            "{text}
# ソースはあとで連携する
"
        ),
    )
    .unwrap();
    git(&["commit", "-q", "-am", "手で編集"]);
    let v = run(&c, "system.update", json!({ "project": "edit", "system": "api", "name": "請求 API", "envs": "" }));
    assert_eq!(v["changed"], json!(["name", "envs"]));
    let text = std::fs::read_to_string(&f).unwrap();
    assert!(text.contains("name = \"請求 API\" # 画面に出す名前"), "{text}");
    assert!(text.contains("# ソースはあとで連携する") && !text.contains("envs"), "{text}");
    let s = run(&c, "system.show", json!({ "project": "edit", "system": "api" }));
    assert_eq!(s["envs"], json!(["dev", "stage", "prod"]));

    // システムの削除: 記録があれば断る
    std::fs::create_dir_all(root.join("systems/api/changes")).unwrap();
    std::fs::write(root.join("systems/api/changes/CR-1.json"), "{}").unwrap();
    let err = execute(&c, "system.delete", &json!({ "project": "edit", "system": "api" })).unwrap_err();
    assert!(err.message.contains("changes"), "{err}");
    std::fs::remove_dir_all(root.join("systems/api/changes")).unwrap();
    run(&c, "system.delete", json!({ "project": "edit", "system": "api" }));
    assert!(!root.join("systems/api").exists());
    assert_eq!(subject(), "dm: システム api を削除");
    assert_eq!(git(&["status", "--porcelain"]), "", "作業ツリーに残りが無い");
    std::fs::remove_dir_all(&dir).ok();
}

/// 連携の設定（S3）: git ホスティングとの接続と、ソース管理のリポジトリ。「確かめる」は ls-remote で読む。
#[test]
fn links_forges_and_sources() {
    use std::process::Command;
    let mut c = ctx("connect", Channel::Cli);
    let dir = c.ws.state_dir.clone();
    std::fs::create_dir_all(&dir).unwrap();
    let ws_file = dir.join("workspace.toml");
    std::fs::write(&ws_file, "").unwrap();
    c.ws = Workspace::load(&ws_file).unwrap();
    let out = run(&c, "project.init", json!({ "id": "link", "path": "mgmt/link", "environments": "none" }));
    c.ws = Workspace::load(&ws_file).unwrap();
    let root = dir.join("mgmt/link");
    let git = |cwd: &Path, args: &[&str]| {
        let o = Command::new("git").args(args).current_dir(cwd).output().unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    };
    for (k, v) in [("user.email", "link@example.invalid"), ("user.name", "link"), ("commit.gpgsign", "false")] {
        git(&root, &["config", k, v]);
    }
    if out["management"]["commit"].is_null() {
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "init"]);
    }
    // 連携先のリポジトリ（手元の bare リポジトリを generic の接続で読む）
    let hosted = dir.join("hosted");
    let work = dir.join("work");
    std::fs::create_dir_all(&work).unwrap();
    git(&work, &["init", "-q", "-b", "main"]);
    for (k, v) in [("user.email", "w@example.invalid"), ("user.name", "w"), ("commit.gpgsign", "false")] {
        git(&work, &["config", k, v]);
    }
    std::fs::write(work.join("a.txt"), "a").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "a"]);
    git(&work, &["branch", "v1"]);
    git(&work, &["tag", "v1.0"]);
    std::fs::create_dir_all(&hosted).unwrap();
    git(&hosted, &["clone", "-q", "--bare", work.to_str().unwrap(), "app.git"]);
    let subject = || git(&root, &["log", "-1", "--format=%s"]);

    // 接続: 種類ごと・認証の方法ごとに必要な項目を確かめる
    let base = hosted.to_string_lossy().replace('\\', "/");
    for bad in [
        json!({ "project": "link", "forge": "gl", "kind": "gitlab" }),
        json!({ "project": "link", "forge": "cc", "kind": "codecommit" }),
        json!({ "project": "link", "forge": "gh", "kind": "github", "auth_method": "token" }),
        json!({ "project": "link", "forge": "gh", "kind": "github", "auth_method": "entra", "auth_cloud": "nope" }),
    ] {
        assert!(execute(&c, "forge.create", &bad).is_err(), "{bad}");
    }
    run(
        &c,
        "forge.create",
        json!({ "project": "link", "forge": "local", "kind": "generic", "base_url": base, "description": "手元" }),
    );
    assert_eq!(subject(), "dm: git ホスティングとの接続 local を追加");
    let t = run(&c, "forge.test", json!({ "project": "link", "forge": "local", "path": "app.git" }));
    assert_eq!(
        (t["credential"]["state"].as_str(), t["repository"]["ok"].as_bool()),
        (Some("unused"), Some(true)),
        "{t}"
    );

    // ソース管理: 保存前の値で確かめてから連携する
    run(&c, "system.create", json!({ "project": "link", "system": "app" }));
    let t = run(&c, "source.test", json!({ "project": "link", "forge": "local", "path": "app.git", "branch": "v1" }));
    assert_eq!(t["default_branch"], "main", "{t}");
    assert_eq!(
        (t["branches"].as_u64(), t["tags"].as_u64(), t["branch"]["exists"].as_bool()),
        (Some(2), Some(1), Some(true))
    );
    let t = run(&c, "source.test", json!({ "project": "link", "forge": "local", "path": "nope.git" }));
    assert_eq!(t["ok"], false);
    run(
        &c,
        "source.create",
        json!({ "project": "link", "system": "app", "source": "app", "forge": "local", "path": "app.git", "updater": "maven" }),
    );
    assert_eq!(subject(), "dm: システム app のソース管理に app を連携");
    assert!(
        execute(
            &c,
            "source.create",
            &json!({ "project": "link", "system": "app", "source": "app", "forge": "local", "path": "x" })
        )
        .is_err()
    );
    assert!(
        execute(
            &c,
            "source.create",
            &json!({ "project": "link", "system": "app", "source": "b", "forge": "nope", "path": "x" })
        )
        .is_err()
    );
    let s = run(&c, "system.show", json!({ "project": "link", "system": "app" }));
    assert_eq!(s["repos"][0]["remotes"][0]["path"], "app.git", "{s}");
    let t = run(&c, "source.test", json!({ "project": "link", "system": "app", "source": "app" }));
    assert_eq!(t["ok"], true, "{t}");

    // 更新の提案は、JDK が決まっていなければ clone の前に断る（どこで決めるかを示す）
    let err = execute(&c, "change.propose", &json!({ "project": "link", "system": "app" })).unwrap_err();
    assert!(err.message.contains("リポジトリ app のビルドに使う JDK"), "{err}");
    let v = run(&c, "source.update", json!({ "project": "link", "system": "app", "source": "app", "jdk": "21" }));
    assert_eq!(v["changed"], json!(["jdk"]), "{v}");
    let f = root.join("systems/app/system.toml");
    assert!(std::fs::read_to_string(&f).unwrap().contains("update = { jdk = 21 }"));
    let err = execute(&c, "change.propose", &json!({ "project": "link", "system": "app" })).unwrap_err();
    assert!(err.message.contains("JDK 21 の場所がありません"), "{err}");
    run(&c, "source.update", json!({ "project": "link", "system": "app", "source": "app", "jdk": "" }));
    assert!(!std::fs::read_to_string(&f).unwrap().contains("jdk"));
    // スキャンから外すパス（改行・カンマ区切り → 配列。空で消す。リポジトリの外は書けない）
    let v = run(
        &c,
        "source.update",
        json!({ "project": "link", "system": "app", "source": "app", "scan_exclude": "sources/*/sass/icons/
./docs, " }),
    );
    assert_eq!(v["changed"], json!(["scan_exclude"]), "{v}");
    assert!(std::fs::read_to_string(&f).unwrap().contains(r#"scan_exclude = ["sources/*/sass/icons", "docs"]"#));
    let s = run(&c, "project.structure", json!({ "project": "link" }));
    assert!(s.to_string().contains("sources/*/sass/icons"), "構成に出る");
    assert!(
        execute(
            &c,
            "source.update",
            &json!({ "project": "link", "system": "app", "source": "app", "scan_exclude": "../x" })
        )
        .is_err()
    );
    run(&c, "source.update", json!({ "project": "link", "system": "app", "source": "app", "scan_exclude": "" }));
    assert!(!std::fs::read_to_string(&f).unwrap().contains("scan_exclude"));

    // Go のビルドの対象と main パッケージ（`./` で始まる形にそろえる）
    let v = run(
        &c,
        "source.update",
        json!({ "project": "link", "system": "app", "source": "app", "go_target": "linux/amd64, windows/amd64\nlinux/amd64",
                "go_tags": "openssl,pcre2", "go_packages": "cmd/zabbix_agent2/\n./cmd/web" }),
    );
    assert_eq!(v["changed"], json!(["go_target", "go_tags", "go_packages"]), "{v}");
    let text = std::fs::read_to_string(&f).unwrap();
    assert!(text.contains(r#"go_target = ["linux/amd64", "windows/amd64"]"#), "{text}");
    assert!(text.contains(r#"go_tags = ["openssl", "pcre2"]"#), "{text}");
    assert!(text.contains(r#"go_packages = ["./cmd/zabbix_agent2", "./cmd/web"]"#), "{text}");
    let st = run(&c, "project.structure", json!({ "project": "link" }));
    assert!(st.to_string().contains(r#""go_target":["linux/amd64","windows/amd64"]"#), "{st}");
    // 同じ並びなら変えない
    let v = run(
        &c,
        "source.update",
        json!({ "project": "link", "system": "app", "source": "app", "go_target": "linux/amd64,windows/amd64" }),
    );
    assert_eq!(v["changed"], json!([]), "{v}");
    for bad in [
        json!({ "go_target": "linux" }),
        json!({ "go_target": "linux/amd64,windows" }),
        json!({ "go_tags": "a b" }),
        json!({ "go_packages": "../x" }),
        json!({ "go_packages": "/abs" }),
    ] {
        let mut i = json!({ "project": "link", "system": "app", "source": "app" });
        i.as_object_mut().unwrap().extend(bad.as_object().unwrap().clone());
        assert!(execute(&c, "source.update", &i).is_err(), "{bad}");
    }
    run(
        &c,
        "source.update",
        json!({ "project": "link", "system": "app", "source": "app", "go_target": "", "go_tags": "", "go_packages": "" }),
    );
    let text = std::fs::read_to_string(&f).unwrap();
    assert!(!text.contains("go_target") && !text.contains("go_tags") && !text.contains("go_packages"), "{text}");

    // 2 つ目は 1 つ目の後ろ（[[line]] より前）に入る。コメントは残る
    let text = std::fs::read_to_string(&f).unwrap();
    std::fs::write(&f, format!("{text}\n# 系列\n[[line]]\nid = \"main\"\nsource = \"app\"\n")).unwrap();
    git(&root, &["commit", "-q", "-am", "系列"]);
    run(
        &c,
        "source.create",
        json!({ "project": "link", "system": "app", "source": "lib", "forge": "local", "path": "lib.git", "branch": "main" }),
    );
    let text = std::fs::read_to_string(&f).unwrap();
    let (a, b, l) =
        (text.find("id = \"app\"").unwrap(), text.find("id = \"lib\"").unwrap(), text.find("\n[[line]]").unwrap());
    assert!(a < b && b < l && text.contains("# 系列\n[[line]]"), "{text}");

    // 変更: 主のリモートとブランチ。参照されていれば外せない
    let v = run(
        &c,
        "source.update",
        json!({ "project": "link", "system": "app", "source": "lib", "path": "app.git", "branch": "" }),
    );
    assert_eq!(v["changed"], json!(["branch", "path"]));
    assert!(
        execute(&c, "source.update", &json!({ "project": "link", "system": "app", "source": "lib", "forge": "" }))
            .is_err()
    );
    let err =
        execute(&c, "source.delete", &json!({ "project": "link", "system": "app", "source": "app" })).unwrap_err();
    assert!(err.message.contains("系列 main"), "{err}");
    run(&c, "source.delete", json!({ "project": "link", "system": "app", "source": "lib" }));
    assert_eq!(subject(), "dm: システム app のソース管理から lib を外す");
    assert!(!std::fs::read_to_string(&f).unwrap().contains("lib"));

    // 接続: 使われていれば削除できない。変更はコメントを残す
    let err = execute(&c, "forge.delete", &json!({ "project": "link", "forge": "local" })).unwrap_err();
    assert!(err.message.contains("app/app"), "{err}");
    let v = run(
        &c,
        "forge.update",
        json!({ "project": "link", "forge": "local", "description": "", "auth_method": "git-credential" }),
    );
    assert_eq!(v["changed"], json!(["description", "auth_method"]));
    let text = std::fs::read_to_string(root.join("forges/local.toml")).unwrap();
    assert!(text.starts_with("# git ホスティングとの接続") && text.contains("method = \"git-credential\""), "{text}");
    run(
        &c,
        "forge.update",
        json!({ "project": "link", "forge": "local", "auth_method": "token", "auth_env": "LOCAL_TOKEN" }),
    );
    let text = std::fs::read_to_string(root.join("forges/local.toml")).unwrap();
    assert!(text.contains("auth = { method = \"token\", env = \"LOCAL_TOKEN\" }"), "{text}");
    run(&c, "forge.update", json!({ "project": "link", "forge": "local", "auth_method": "none" }));
    run(&c, "forge.create", json!({ "project": "link", "forge": "unused", "kind": "github" }));
    run(&c, "forge.delete", json!({ "project": "link", "forge": "unused" }));
    assert!(!root.join("forges/unused.toml").exists());
    assert_eq!(git(&root, &["status", "--porcelain"]), "", "作業ツリーに残りが無い");
    std::fs::remove_dir_all(&dir).ok();
}

/// 一時ディレクトリに billing の管理リポジトリ（git）と、提案済みの作業コピーを作る。
/// 構成: 設定の進み具合・接続を使っている所・管理リポジトリの状態をまとめて返す。
#[test]
fn configures_envs_and_deploys() {
    use std::process::Command;
    let mut c = ctx("envs", Channel::Cli);
    let dir = c.ws.state_dir.clone();
    std::fs::create_dir_all(&dir).unwrap();
    let ws_file = dir.join("workspace.toml");
    std::fs::write(&ws_file, "").unwrap();
    c.ws = Workspace::load(&ws_file).unwrap();
    let out = run(&c, "project.init", json!({ "id": "envs", "path": "mgmt/envs", "environments": "dev,prod" }));
    c.ws = Workspace::load(&ws_file).unwrap();
    let root = dir.join("mgmt/envs");
    let git = |cwd: &Path, args: &[&str]| {
        let o = Command::new("git").args(args).current_dir(cwd).output().unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    };
    for (k, v) in [("user.email", "envs@example.invalid"), ("user.name", "envs"), ("commit.gpgsign", "false")] {
        git(&root, &["config", k, v]);
    }
    if out["management"]["commit"].is_null() {
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "init"]);
    }
    let subject = || git(&root, &["log", "-1", "--format=%s"]);
    let read = |rel: &str| std::fs::read_to_string(root.join(rel)).unwrap();
    let order = || {
        let v = run(&c, "env.list", json!({ "project": "envs" }));
        v.as_array().unwrap().iter().map(|e| e["id"].as_str().unwrap().to_string()).collect::<Vec<_>>()
    };

    // 環境の追加: 位置を指定できる
    for bad in [
        json!({ "project": "envs", "env": "dev" }),
        json!({ "project": "envs", "env": "Bad" }),
        json!({ "project": "envs", "env": "qa", "before": "nope" }),
        json!({ "project": "envs", "env": "qa", "approval_sources": "email" }),
    ] {
        assert!(execute(&c, "env.create", &bad).is_err(), "{bad}");
    }
    let v = run(
        &c,
        "env.create",
        json!({ "project": "envs", "env": "qa", "name": "検証", "approvals": 1, "publish_roles": "publisher-nonprod", "before": "prod" }),
    );
    assert_eq!(v["order"], json!(["dev", "qa", "prod"]), "{v}");
    assert_eq!(subject(), "dm: 環境 qa を追加");
    assert_eq!(order(), ["dev", "qa", "prod"]);
    let qa = read("envs/qa.toml");
    assert!(qa.contains("approvals = 1") && qa.contains("publish_roles = [\"publisher-nonprod\"]"), "{qa}");
    assert!(!qa.contains("production"), "既定の値は書かない: {qa}");
    assert!(read("project.toml").contains("# 先頭から順に昇格する"), "コメントは残る");

    // 環境の変更: コメントは残る。同じ値なら変更なし
    let v = run(
        &c,
        "env.update",
        json!({ "project": "envs", "env": "prod", "approvals": 3, "approval_sources": "forge-pr,signed-commit" }),
    );
    assert_eq!(v["changed"], json!(["approvals", "approval_sources"]), "{v}");
    let prod = read("envs/prod.toml");
    assert!(prod.contains("# 本番環境") && prod.contains("approvals = 3"), "{prod}");
    assert_eq!(subject(), "dm: 環境 prod の設定を変更");
    let v = run(&c, "env.update", json!({ "project": "envs", "env": "dev", "approvals": 0, "production": false }));
    assert_eq!(v["changed"], json!([]), "{v}");
    // 先頭のキーを消しても、その前のコメント（ファイルの見出し）は残す
    run(&c, "env.update", json!({ "project": "envs", "env": "qa", "name": "" }));
    let qa = read("envs/qa.toml");
    assert!(qa.starts_with("# 環境 qa。") && !qa.contains("name"), "{qa}");

    // 並べ替え: すべての環境を並べる
    assert!(execute(&c, "env.order", &json!({ "project": "envs", "order": "prod,dev" })).is_err());
    run(&c, "env.order", json!({ "project": "envs", "order": "qa,dev,prod" }));
    assert_eq!(order(), ["qa", "dev", "prod"]);
    assert_eq!(subject(), "dm: 環境の並びを qa → dev → prod に変更");

    // デプロイ管理: 反映先のリポジトリ（手元の bare リポジトリ）
    let hosted = dir.join("hosted");
    let work = dir.join("work");
    std::fs::create_dir_all(&work).unwrap();
    git(&work, &["init", "-q", "-b", "main"]);
    for (k, v) in [("user.email", "w@example.invalid"), ("user.name", "w"), ("commit.gpgsign", "false")] {
        git(&work, &["config", k, v]);
    }
    std::fs::write(work.join("a.txt"), "a").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "a"]);
    git(&work, &["branch", "release/dev"]);
    std::fs::create_dir_all(&hosted).unwrap();
    git(&hosted, &["clone", "-q", "--bare", work.to_str().unwrap(), "app.git"]);
    let base = hosted.to_string_lossy().replace('\\', "/");
    run(&c, "forge.create", json!({ "project": "envs", "forge": "local", "kind": "generic", "base_url": base }));
    run(&c, "system.create", json!({ "project": "envs", "system": "api", "envs": "dev,prod" }));
    run(
        &c,
        "source.create",
        json!({ "project": "envs", "system": "api", "source": "app", "forge": "local", "path": "app.git" }),
    );

    // ソースと同じリポジトリのブランチへ
    let v = run(
        &c,
        "deploy.update",
        json!({ "project": "envs", "system": "api", "env": "dev", "target": "source", "source": "app", "mode": "branch", "branch": "release/dev" }),
    );
    assert_eq!(v["created"], true, "{v}");
    assert_eq!(subject(), "dm: システム api の環境 dev のデプロイ管理を設定");
    let t = run(&c, "deploy.test", json!({ "project": "envs", "system": "api", "env": "dev" }));
    assert_eq!((t["ok"].as_bool(), t["branch"]["exists"].as_bool()), (Some(true), Some(true)), "{t}");
    // 方式に必要な項目が無ければ元に戻す（読み込みの検証）
    let before = read("systems/api/deploy/dev.toml");
    assert!(
        execute(
            &c,
            "deploy.update",
            &json!({ "project": "envs", "system": "api", "env": "dev", "target": "source", "mode": "pull-request", "branch": "" })
        )
        .is_err()
    );
    assert_eq!(read("systems/api/deploy/dev.toml"), before);
    // 別のリポジトリのタグへ。方式で使わない項目は消す
    let v = run(
        &c,
        "deploy.update",
        json!({ "project": "envs", "system": "api", "env": "prod", "target": "repo", "forge": "local", "path": "/app.git/", "mode": "tag", "tag_pattern": "api/{date}-{seq}", "branch": "x" }),
    );
    assert_eq!(v["created"], true, "{v}");
    let prod = read("systems/api/deploy/prod.toml");
    assert!(prod.contains("path = \"app.git\"") && !prod.contains("branch"), "{prod}");
    let v = run(
        &c,
        "deploy.update",
        json!({ "project": "envs", "system": "api", "env": "prod", "target": "source", "source": "app", "mode": "tag" }),
    );
    assert_eq!(v["changed"], json!(["git"]), "{v}");
    let prod = read("systems/api/deploy/prod.toml");
    assert!(prod.contains("source = \"app\"") && !prod.contains("forge"), "{prod}");
    assert!(prod.contains("# システム api の環境 prod"), "{prod}");
    for bad in [
        json!({ "project": "envs", "system": "api", "env": "qa", "target": "none" }),
        json!({ "project": "envs", "system": "api", "env": "dev", "target": "source", "source": "nope", "mode": "branch" }),
        json!({ "project": "envs", "system": "api", "env": "dev", "target": "repo", "forge": "nope", "path": "x", "mode": "branch" }),
        json!({ "project": "envs", "system": "api", "env": "dev", "image": "nope" }),
    ] {
        assert!(execute(&c, "deploy.update", &bad).is_err(), "{bad}");
    }
    // 参照されているソースは外せない
    assert!(execute(&c, "source.delete", &json!({ "project": "envs", "system": "api", "source": "app" })).is_err());

    // 環境の削除: 参照があれば断る
    let e = execute(&c, "env.delete", &json!({ "project": "envs", "env": "dev" })).unwrap_err();
    assert!(e.message.contains("システム api の使う環境") && e.message.contains("デプロイ管理"), "{}", e.message);
    run(&c, "deploy.delete", json!({ "project": "envs", "system": "api", "env": "dev" }));
    assert_eq!(subject(), "dm: システム api の環境 dev のデプロイ管理を外す");
    run(&c, "system.update", json!({ "project": "envs", "system": "api", "envs": "prod" }));
    run(&c, "env.delete", json!({ "project": "envs", "env": "dev" }));
    assert_eq!(subject(), "dm: 環境 dev を削除");
    assert_eq!(order(), ["qa", "prod"]);
    assert!(!root.join("envs/dev.toml").exists());

    let v = run(&c, "project.validate", json!({ "project": "envs" }));
    assert_eq!(v["errors"], 0, "{v}");
    assert_eq!(git(&root, &["status", "--porcelain"]), "");
}

#[test]
fn configures_lines_artifacts_and_stores() {
    use std::process::Command;
    let mut c = ctx("line-setup", Channel::Cli);
    let dir = c.ws.state_dir.clone();
    std::fs::create_dir_all(&dir).unwrap();
    let ws_file = dir.join("workspace.toml");
    std::fs::write(&ws_file, "").unwrap();
    c.ws = Workspace::load(&ws_file).unwrap();
    let out = run(&c, "project.init", json!({ "id": "lines", "path": "mgmt/lines", "environments": "none" }));
    c.ws = Workspace::load(&ws_file).unwrap();
    let root = dir.join("mgmt/lines");
    let git = |args: &[&str]| {
        let o = Command::new("git").args(args).current_dir(&root).output().unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    };
    for (k, v) in [("user.email", "lines@example.invalid"), ("user.name", "lines"), ("commit.gpgsign", "false")] {
        git(&["config", k, v]);
    }
    if out["management"]["commit"].is_null() {
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "init"]);
    }
    let subject = || git(&["log", "-1", "--format=%s"]);
    let read = |rel: &str| std::fs::read_to_string(root.join(rel)).unwrap();
    let pj = |v: Value| {
        let mut v = v;
        v["project"] = json!("lines");
        v
    };

    // 置き場: レジストリ（認証の方法ごとに必要な項目）と Maven
    for bad in [
        json!({ "registry": "hub" }),
        json!({ "registry": "hub", "url": "registry.example.invalid" }),
        json!({ "registry": "hub", "url": "https://registry.example.invalid", "auth_method": "token" }),
        json!({ "registry": "hub", "url": "https://registry.example.invalid", "auth_method": "ecr", "auth_cloud": "nope" }),
    ] {
        assert!(execute(&c, "registry.create", &pj(bad.clone())).is_err(), "{bad}");
    }
    run(
        &c,
        "registry.create",
        pj(
            json!({ "registry": "hub", "url": "https://registry.example.invalid", "token_hosts": "auth.example.invalid" }),
        ),
    );
    assert_eq!(subject(), "dm: レジストリ hub を追加");
    let v =
        run(&c, "registry.update", pj(json!({ "registry": "hub", "auth_method": "token", "auth_env": "HUB_TOKEN" })));
    assert_eq!(v["changed"], json!(["auth_method", "auth_env"]), "{v}");
    let hub = read("registries/hub.toml");
    assert!(hub.contains("auth = { method = \"token\", env = \"HUB_TOKEN\" }"), "{hub}");
    assert!(hub.contains("token_hosts = [\"auth.example.invalid\"]"), "{hub}");
    run(&c, "channel.create", pj(json!({ "channel": "mvn", "url": "https://repo.example.invalid/maven2/" })));
    assert!(read("channels/mvn.toml").contains("kind = \"maven\""));

    // 系列: 最初の系列を書くと暗黙の系列は使わなくなる
    run(&c, "system.create", pj(json!({ "system": "app" })));
    let base = dir.join("hosted").to_string_lossy().replace('\\', "/");
    run(&c, "forge.create", pj(json!({ "forge": "local", "kind": "generic", "base_url": base })));
    run(&c, "source.create", pj(json!({ "system": "app", "source": "app", "forge": "local", "path": "app.git" })));
    let v = run(
        &c,
        "line.create",
        pj(
            json!({ "system": "app", "line": "1.7", "source": "app", "branch": "v1.7", "versions": "1.7.*", "release_tag": "v{version}", "jdk": "25" }),
        ),
    );
    assert_eq!(v["implicit_replaced"], json!(["app"]), "{v}");
    assert_eq!(subject(), "dm: システム app に系列 1.7 を追加");
    run(
        &c,
        "line.create",
        pj(json!({ "system": "app", "line": "2.0", "source": "app", "branch": "v2.0", "status": "dev" })),
    );
    for bad in [
        json!({ "system": "app", "line": "2.0", "source": "app" }),
        json!({ "system": "app", "line": "Bad", "source": "app" }),
        json!({ "system": "app", "line": "3.0", "source": "nope" }),
        json!({ "system": "app", "line": "3.0", "source": "app", "branch": "v3", "release_tag": "v" }),
        json!({ "system": "app", "line": "3.0", "source": "app", "branch": "v1.7" }),
    ] {
        assert!(execute(&c, "line.create", &pj(bad.clone())).is_err(), "{bad}");
    }

    // 成果物: その系列の終わりに入る
    run(
        &c,
        "artifact.create",
        pj(
            json!({ "system": "app", "line": "1.7", "artifact": "jar", "kind": "maven", "channel": "mvn", "coordinates": "org.example:app" }),
        ),
    );
    run(
        &c,
        "artifact.create",
        pj(
            json!({ "system": "app", "line": "1.7", "artifact": "image", "kind": "image", "registry": "hub", "repository": "example/app", "tags": "{version}, 1.7" }),
        ),
    );
    assert_eq!(subject(), "dm: システム app の系列 1.7 に成果物 image を追加");
    for bad in [
        json!({ "system": "app", "line": "1.7", "artifact": "jar", "kind": "maven", "channel": "mvn", "coordinates": "a:b" }),
        json!({ "system": "app", "line": "1.7", "artifact": "x", "kind": "maven", "channel": "nope", "coordinates": "a:b" }),
        json!({ "system": "app", "line": "1.7", "artifact": "x", "kind": "image", "registry": "hub", "repository": "Bad/App" }),
        json!({ "system": "app", "line": "1.7", "artifact": "x", "kind": "image", "registry": "hub", "repository": "a/b", "tags": "{nope}" }),
    ] {
        assert!(execute(&c, "artifact.create", &pj(bad.clone())).is_err(), "{bad}");
    }
    let lines = run(&c, "line.list", pj(json!({ "system": "app" })));
    let arts = |i: usize| {
        lines[i]["artifacts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["id"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!((lines[0]["id"].as_str(), lines[1]["id"].as_str()), (Some("1.7"), Some("2.0")), "{lines}");
    assert_eq!(arts(0), ["jar", "image"]);
    assert!(arts(1).is_empty());
    let sys = read("systems/app/system.toml");
    assert!(sys.contains("update = { jdk = 25 }") && sys.contains("tags = [\"{version}\", \"1.7\"]"), "{sys}");

    // 変更: 使わない項目は消す
    let v = run(&c, "artifact.update", pj(json!({ "system": "app", "line": "1.7", "artifact": "image", "tags": "" })));
    assert_eq!(v["changed"], json!(["tags"]), "{v}");
    let v = run(&c, "line.update", pj(json!({ "system": "app", "line": "1.7", "status": "maintained", "jdk": "" })));
    assert_eq!(v["changed"], json!(["status", "jdk"]), "{v}");
    let sys = read("systems/app/system.toml");
    assert!(!sys.contains("update =") && sys.contains("status = \"maintained\""), "{sys}");
    assert_eq!(subject(), "dm: システム app の系列 1.7 を変更");
    // 上流の版（1 つ）: 1 行の配列で書き、名前を空にすると消す
    let v = run(
        &c,
        "line.update",
        pj(
            json!({ "system": "app", "line": "2.0", "upstream_name": "zabbix", "upstream_path": "sources/zabbix-{version}", "upstream_source": "https://git.example.invalid/upstream/zabbix.git" }),
        ),
    );
    assert_eq!(v["changed"], json!(["upstream"]), "{v}");
    let sys = read("systems/app/system.toml");
    assert!(
        sys.contains("upstream = [{ name = \"zabbix\", path = \"sources/zabbix-{version}\", source = \"https://git.example.invalid/upstream/zabbix.git\" }]"),
        "{sys}"
    );
    run(
        &c,
        "line.update",
        pj(json!({ "system": "app", "line": "2.0", "upstream_file": "VERSION", "upstream_key": "ZBX" })),
    );
    let sys = read("systems/app/system.toml");
    assert!(sys.contains("file = \"VERSION\"") && !sys.contains("path = \"sources"), "{sys}");
    run(&c, "line.update", pj(json!({ "system": "app", "line": "2.0", "upstream_name": "" })));
    assert!(!read("systems/app/system.toml").contains("upstream"));

    // 並べ替え: 塊（成果物と直前のコメントを含む）ごと動かす
    let path = root.join("systems/app/system.toml");
    let sys =
        read("systems/app/system.toml").replace("[[line]]\nid = \"2.0\"", "# 開発中の系列\n[[line]]\nid = \"2.0\"");
    std::fs::write(&path, &sys).unwrap();
    git(&["commit", "-qam", "comment"]);
    for bad in ["2.0", "2.0,1.7,1.7", "2.0,nope"] {
        assert!(execute(&c, "line.order", &pj(json!({ "system": "app", "order": bad }))).is_err(), "{bad}");
    }
    let v = run(&c, "line.order", pj(json!({ "system": "app", "order": "2.0, 1.7" })));
    assert_eq!(v["order"], json!(["2.0", "1.7"]), "{v}");
    assert_eq!(subject(), "dm: システム app の系列の並びを 2.0, 1.7 に変更");
    let lines = run(&c, "line.list", pj(json!({ "system": "app" })));
    assert_eq!((lines[0]["id"].as_str(), lines[1]["id"].as_str()), (Some("2.0"), Some("1.7")), "{lines}");
    assert_eq!(lines[1]["artifacts"].as_array().unwrap().len(), 2, "{lines}");
    let sys = read("systems/app/system.toml");
    assert!(sys.find("# 開発中の系列\n[[line]]\nid = \"2.0\"").unwrap() < sys.find("id = \"1.7\"").unwrap(), "{sys}");
    run(&c, "line.order", pj(json!({ "system": "app", "order": "1.7,2.0" })));

    // 削除: 使われている置き場は削除しない
    let e = execute(&c, "registry.delete", &pj(json!({ "registry": "hub" }))).unwrap_err();
    assert!(e.message.contains("app/1.7/image"), "{}", e.message);
    assert!(execute(&c, "channel.delete", &pj(json!({ "channel": "mvn" }))).is_err());
    run(&c, "artifact.delete", pj(json!({ "system": "app", "line": "1.7", "artifact": "jar" })));
    run(&c, "channel.delete", pj(json!({ "channel": "mvn" })));
    assert_eq!(subject(), "dm: Maven の置き場 mvn を削除");
    run(&c, "line.delete", pj(json!({ "system": "app", "line": "2.0" })));
    let lines = run(&c, "line.list", pj(json!({ "system": "app" })));
    assert_eq!(lines.as_array().unwrap().len(), 1);
    // ソースは系列が参照していれば外せない
    assert!(execute(&c, "source.delete", &pj(json!({ "system": "app", "source": "app" }))).is_err());

    let v = run(&c, "project.validate", pj(json!({})));
    assert_eq!(v["errors"], 0, "{v}");
    assert_eq!(git(&["status", "--porcelain"]), "");
}

#[test]
fn shows_project_structure() {
    let c = ctx("structure", Channel::Cli);
    let v = run(&c, "project.structure", json!({ "project": "billing" }));
    let ids: Vec<&str> = v["setup"].as_array().unwrap().iter().filter_map(|s| s["id"].as_str()).collect();
    assert_eq!(ids, ["project", "forges", "systems", "repos", "environments", "lines", "artifacts", "roles"]);
    let step = |id: &str| v["setup"].as_array().unwrap().iter().find(|s| s["id"] == id).unwrap().clone();
    assert_eq!(step("environments")["state"], "done");
    assert_eq!(step("lines")["state"], "optional", "billing は系列を書いていない");
    assert!(step("repos")["detail"].as_str().unwrap().contains("取得済み 0 / 3"), "{}", step("repos"));
    assert_eq!(v["summary"]["systems"], 2);
    let forge = v["connections"]["forges"].as_array().unwrap().iter().find(|f| f["id"] == "delivery-git").unwrap();
    assert_eq!(
        forge["used_by"],
        json!([{ "system": "web-api", "repo": "billing-web-api-delivery", "remote": "origin" }])
    );
    let api = v["systems"].as_array().unwrap().iter().find(|a| a["id"] == "web-api").unwrap();
    assert_eq!(api["sources"].as_array().unwrap().len(), 1, "{}", api["sources"]);
    let delivery =
        api["deploy_repos"].as_array().unwrap().iter().find(|r| r["id"] == "billing-web-api-delivery").unwrap();
    assert_eq!(delivery["remotes"][0]["url"], "file:///srv/git/delivery/billing-web-api-delivery");
    assert_eq!(api["deployments"].as_array().unwrap().len(), 4);

    // 環境の無いプロジェクトは「使わない」。管理リポジトリが git なら、その状態を返す
    let t = run(&c, "project.structure", json!({ "project": "tamacat" }));
    let envs = t["setup"].as_array().unwrap().iter().find(|s| s["id"] == "environments").unwrap().clone();
    assert_eq!(envs["state"], "skipped");
    assert!(t["summary"]["artifacts"].as_u64().unwrap() > 0);
    let (ws, _) = change_fixture("structure");
    let g = Context::new(ws, Actor { kind: ActorKind::Human, id: "bob".into() }, Channel::Gui);
    let m = run(&g, "project.structure", json!({ "project": "billing" }))["management"].clone();
    assert_eq!(
        (m["git"].as_bool(), m["own_repository"].as_bool(), m["changes"].as_u64()),
        (Some(true), Some(true), Some(0)),
        "{m}"
    );
}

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
        "id": "CR-20261203-test01", "project": "billing", "system": "web-api", "repo": "api", "title": "test",
        "state": "validated", "proposer": { "kind": "human", "id": "bob" }, "created_at": "2026-12-03T00:00:00Z",
        "base_branch": "main", "base_commit": head, "branch": "dm/CR-20261203-test01", "head_commit": head,
        "proposer_email": "bob@example.invalid", "workdir": work.to_string_lossy(), "updater": "maven",
    });
    let path = mgmt.join("systems/web-api/changes/CR-20261203-test01.json");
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
    for env in ["dev", "test", "stage", "prod"] {
        let f = root.join(format!("billing/systems/web-api/deploy/{env}.toml"));
        // Windows で core.autocrlf=true なら、例のファイルは CRLF で取り出される
        let before = std::fs::read_to_string(&f).unwrap().replace("\r\n", "\n");
        let text = before.replace(
            "path = \"billing-web-api-delivery\"\n",
            &format!("path = \"billing-web-api-delivery\"\nurl = \"{}\"\n", file_url(&bare)),
        );
        assert_ne!(text, before, "{env}: 反映先を手元の bare リポジトリに書き換えられない");
        std::fs::write(&f, text).unwrap();
    }
    let base = json!({ "project": "billing", "system": "web-api", "change": cr, "dry_run": true });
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
    let input = json!({ "project": "billing", "system": "web-api", "change": cr });
    let e = execute(&bob, "change.approve", &input).unwrap_err();
    assert!(e.message.contains("提案者"), "{e}");
    // 一覧と台帳
    let list = run(&bob, "change.list", json!({ "project": "billing" }));
    assert_eq!(list[0]["state"], "validated", "{list}");
    let ledger = run(&bob, "ledger.verify", json!({ "project": "billing", "system": "web-api" }));
    assert_eq!(ledger[0]["ok"], true);

    // 1 人で保守するプロジェクト: 提案者自身の承認を認める設定
    let set = run(&bob, "project.update", json!({ "project": "billing", "self_approval": true }));
    assert_eq!(set["changed"], json!(["self_approval"]), "{set}");
    let toml = std::fs::read_to_string(ws_dir(&bob).join("billing/project.toml")).unwrap();
    assert!(toml.contains("self_approval = true"), "{toml}");
    let mut unsigned = input.clone();
    unsigned["unsigned"] = true.into();
    let ok = run(&bob, "change.approve", unsigned);
    assert_eq!(ok["self_approval"], true, "{ok}");
    assert_eq!(ok["state"], "approved", "{ok}");
    let show = run(&bob, "change.show", input.clone());
    assert_eq!(show["self_approval_allowed"], true);
    assert!(show["approvals"][0]["problem"].is_null(), "{show}");
    assert!(show["history"].to_string().contains("提案者自身の承認"), "{show}");
    // 設定を戻すと、その承認は数えない
    run(&bob, "project.update", json!({ "project": "billing", "self_approval": false }));
    let show = run(&bob, "change.show", input);
    assert!(show["approvals"][0]["problem"].to_string().contains("提案者自身"), "{show}");
}

fn ws_dir(ctx: &Context) -> PathBuf {
    ctx.ws.file.parent().unwrap().to_path_buf()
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
    let cr_json: Value = serde_json::from_str(
        &std::fs::read_to_string(mgmt.join(format!("systems/web-api/changes/{cr}.json"))).unwrap(),
    )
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
        "systems/web-api/system.toml",
        format!(
            "name = \"請求 API\"\n\n[[source]]\nid = \"api\"\nbranch = \"main\"\nupdater = \"maven\"\nremotes = [\n  {{ name = \"origin\", forge = \"gh\", path = \"o/src\", url = \"{src}\", primary = true }},\n  {{ name = \"mirror\", forge = \"ghe\", path = \"o/mirror\" }},\n]\n"
        ),
    );
    for env in ["dev", "test", "stage"] {
        write(
            &format!("systems/web-api/deploy/{env}.toml"),
            format!(
                "[git]
forge = \"gh\"
path = \"o/delivery\"
url = \"{delivery}\"
mode = \"branch\"
branch = \"env/{env}\"
"
            ),
        );
    }
    write(
        "systems/web-api/deploy/prod.toml",
        format!(
            "[git]\nforge = \"gh\"\npath = \"o/delivery\"\nurl = \"{delivery}\"\nmode = \"pull-request\"\nbranch = \"main\"\n"
        ),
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
    let base = json!({ "project": "billing", "system": "web-api", "change": cr });
    let with = |k: &str, v: &str| {
        let mut x = base.clone();
        x[k] = v.into();
        x
    };

    // レビュー用 PR（ソースのリポジトリへ push して PR を作る）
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
    let ledger = run(&alice, "ledger.verify", json!({ "project": "billing", "system": "web-api" }));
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
    let app_toml = mgmt.join("systems/web-api/system.toml");
    let mut text = std::fs::read_to_string(&app_toml).unwrap();
    text.push_str(
        "\n[[image]]\nid = \"api\"\nsource = \"api\"\nregistry = \"local\"\nrepository = \"billing/web-api\"\n",
    );
    std::fs::write(&app_toml, text).unwrap();
    for env in ["dev", "test"] {
        std::fs::write(
            mgmt.join(format!("systems/web-api/deploy/{env}.toml")),
            "[image]\nimage = \"api\"\ntags = [\"{env}\", \"{env}-{commit}\"]\n",
        )
        .unwrap();
    }
    let cr_path = mgmt.join(format!("systems/web-api/changes/{cr}.json"));
    let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&cr_path).unwrap()).unwrap();
    v["validation"] = json!({ "at": "2026-12-03T00:00:00Z", "outcome": "passed", "images": [{
        "image": "api", "digest": digest, "size": 1, "archive": archive.to_string_lossy(), "engine": "podman",
        "vulnerabilities": { "low": 1 }, "blocking": []
    }]});
    std::fs::write(&cr_path, serde_json::to_string_pretty(&v).unwrap()).unwrap();

    let ai = Context::new(ws, Actor { kind: ActorKind::Agent, id: "claude".into() }, Channel::Mcp);
    let input = |env: &str| json!({ "project": "billing", "system": "web-api", "change": cr, "env": env });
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
    let verify = run(&ai, "change.verify", json!({ "project": "billing", "system": "web-api", "change": cr }));
    assert_eq!(verify["results"][0]["verified"], true, "{verify}");
    assert_eq!(verify["results"][1]["image"]["verified"], true, "{verify}");
    // タグが別の digest に付け替えられていれば確認できない
    store.lock().unwrap().manifests.get_mut(&("billing/web-api".to_string(), "dev".to_string())).unwrap().1 =
        b"{}".to_vec();
    let shown = run(&ai, "change.show", json!({ "project": "billing", "system": "web-api", "change": cr }));
    assert_eq!(shown["publishes"][0]["verified"], true, "記録済みの確認は保つ: {shown}");

    // ビルドされていないイメージは反映できない
    let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&cr_path).unwrap()).unwrap();
    v["validation"]["images"] = json!([]);
    v["publishes"] = json!([]);
    std::fs::write(&cr_path, serde_json::to_string_pretty(&v).unwrap()).unwrap();
    let dry = run(
        &ai,
        "publish.run",
        json!({ "project": "billing", "system": "web-api", "change": cr, "env": "dev", "dry_run": true }),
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
    let app_toml = mgmt.join("systems/web-api/system.toml");
    let mut text = std::fs::read_to_string(&app_toml).unwrap();
    text.push_str(
        "\n[[image]]\nid = \"api\"\nsource = \"api\"\nregistry = \"local\"\nrepository = \"billing/web-api\"\n",
    );
    std::fs::write(&app_toml, text).unwrap();
    let human = Context::new(ws, Actor { kind: ActorKind::Human, id: "bob".into() }, Channel::Cli);
    let v = run(&human, "change.validate", json!({ "project": "billing", "system": "web-api", "change": cr }));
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

/// 観測（inventory）: git は手元の bare リポジトリ、GitHub・レジストリ・Maven は手元のモックサーバ。
#[test]
fn inventory_collects_lines_and_artifacts() {
    use dm_http::mock::{Reply, Server};
    use std::process::Command;
    let root = std::env::temp_dir().join(format!("dm-ops-inventory-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let git_env = |dir: &Path, args: &[&str], date: Option<&str>| {
        let mut c = Command::new("git");
        c.args(args).current_dir(dir);
        if let Some(d) = date {
            c.env("GIT_COMMITTER_DATE", d).env("GIT_AUTHOR_DATE", d);
        }
        let out = c.output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    let git = |dir: &Path, args: &[&str]| git_env(dir, args, None);

    // 開発のリポジトリ: main と v1.7。v1.7.0 のタグの後に 2 コミット。放置されたボットのブランチ
    let src = root.join("src");
    std::fs::create_dir_all(src.join("sources/zabbix-7.0.32")).unwrap();
    git(&src, &["init", "-q", "-b", "main"]);
    git(&src, &["config", "user.email", "dev@example.invalid"]);
    git(&src, &["config", "user.name", "dev"]);
    git(&src, &["config", "commit.gpgsign", "false"]);
    git(&src, &["config", "tag.gpgsign", "false"]);
    std::fs::write(src.join(".env.example"), "# comment\nZABBIX_VERSION=7.0.32\n").unwrap();
    std::fs::write(src.join("sources/zabbix-7.0.32/README"), "x").unwrap();
    git(&src, &["add", "."]);
    git(&src, &["commit", "-q", "-m", "init"]);
    git(&src, &["checkout", "-q", "-b", "dependabot/maven/old"]);
    std::fs::write(src.join("old.txt"), "old").unwrap();
    git(&src, &["add", "."]);
    git_env(&src, &["commit", "-q", "-m", "old bump"], Some("2020-01-01T00:00:00Z"));
    git(&src, &["checkout", "-q", "main"]);
    git(&src, &["checkout", "-q", "-b", "v1.7"]);
    std::fs::write(src.join("a.txt"), "1").unwrap();
    git(&src, &["add", "."]);
    git(&src, &["commit", "-q", "-m", "release 1.7.0"]);
    git(&src, &["tag", "-a", "v1.7.0", "-m", "1.7.0"]);
    git(&src, &["tag", "v1.6.9"]);
    for i in 2..4 {
        std::fs::write(src.join("a.txt"), i.to_string()).unwrap();
        git(&src, &["commit", "-q", "-am", &format!("fix {i}")]);
    }
    git(&src, &["checkout", "-q", "main"]);
    let head = git(&src, &["rev-parse", "v1.7"]);
    let origin = root.join("origin.git");
    let mirror = root.join("mirror.git");
    git(&root, &["clone", "-q", "--bare", src.to_str().unwrap(), origin.to_str().unwrap()]);
    git(&root, &["clone", "-q", "--bare", src.to_str().unwrap(), mirror.to_str().unwrap()]);
    // ミラーは 1 コミット遅れ
    git(&mirror, &["update-ref", "refs/heads/v1.7", "v1.7~1"]);

    // GitHub（PR と CI）
    let head_runs = format!("/repos/o/r/commits/{head}/check-runs?per_page=100");
    let gh = Server::start(move |req| {
        let p = req.path.as_str();
        if p == "/repos/o/r/pulls?state=open&per_page=100" {
            Reply::json(
                200,
                &json!([
                    { "number": 5, "html_url": "u5", "title": "Bump org.ex:lib from 1.0.0 to 1.1.0", "user": { "login": "dependabot[bot]", "type": "Bot" },
                      "head": { "ref": "dependabot/maven/lib", "sha": "ab12" }, "base": { "ref": "v1.7" } },
                    { "number": 6, "html_url": "u6", "title": "docs", "user": { "login": "alice", "type": "User" },
                      "head": { "ref": "docs", "sha": "cd34" }, "base": { "ref": "main" } }
                ]),
            )
        } else if p == head_runs {
            Reply::json(
                200,
                &json!({ "check_runs": [{ "name": "build", "status": "completed", "conclusion": "success" }] }),
            )
        } else if p == "/repos/o/r/commits/ab12/check-runs?per_page=100" {
            Reply::json(
                200,
                &json!({ "check_runs": [{ "name": "build", "status": "completed", "conclusion": "failure" }] }),
            )
        } else if p.ends_with("/status") {
            Reply::json(200, &json!({ "statuses": [] }))
        } else {
            Reply::text(404, p)
        }
    });
    // レジストリ: 1.7.0 と動くタグ 1.7・latest は同じ digest、1.6.0 は別の系列
    let (reg_server, _store) = dm_oci::mock::registry();
    let (a17, d17) = dm_oci::archive::sample::image_archive(&root.join("img17"), b"layer-17");
    let (a16, _) = dm_oci::archive::sample::image_archive(&root.join("img16"), b"layer-16");
    let creds = dm_oci::Credentials::Basic { user: "u".into(), password: dm_http::Secret::new("p") };
    let reg = dm_oci::Registry::new(&reg_server.url(), creds, &[]).unwrap();
    let open = |p: &Path| dm_oci::archive::Archive::open(p).unwrap();
    dm_oci::push(&reg, "o/app", &open(&a17), &["1.7.0".into(), "1.7".into(), "latest".into()]).unwrap();
    dm_oci::push(&reg, "o/app", &open(&a16), &["1.6.0".into()]).unwrap();
    // Maven
    let mvn = Server::start(|req| match req.path.as_str() {
        "/maven2/org/ex/app/maven-metadata.xml" => Reply::text(
            200,
            "<metadata><versioning><release>1.7.0</release><versions><version>1.6.0</version><version>1.7.0</version></versions><lastUpdated>20261201</lastUpdated></versioning></metadata>",
        ),
        _ => Reply::text(404, ""),
    });

    // 管理リポジトリ（環境なし）
    let mgmt = root.join("oss");
    let w = |rel: &str, text: String| {
        let p = mgmt.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    };
    let var = format!("DM_TEST_INVENTORY_TOKEN_{}", std::process::id());
    // SAFETY: このテストだけが使う名前の環境変数
    unsafe { std::env::set_var(&var, "p") };
    w("project.toml", "id = \"oss\"\n".into());
    w("forges/gh.toml", format!("kind = \"github\"\napi_url = \"{}\"\nauth = {{ method = \"none\" }}\n", gh.url()));
    w(
        "registries/local.toml",
        format!("url = \"{}\"\nauth = {{ method = \"token\", env = \"{var}\", user = \"u\" }}\n", reg_server.url()),
    );
    w("channels/mvn.toml", format!("kind = \"maven\"\nurl = \"{}/maven2/\"\n", mvn.url()));
    let app_toml = r#"
[[source]]
id = "app"
remotes = [
  { name = "origin", forge = "gh", path = "o/r", url = "ORIGIN", primary = true },
  { name = "mirror", forge = "gh", path = "o/m", url = "MIRROR" },
]

[[line]]
id = "1.7"
source = "app"
branch = "v1.7"
versions = "1.7.*"
release_tag = "v{version}"
upstream = [{ name = "zbx", file = ".env.example", key = "ZABBIX_VERSION" }, { name = "src", path = "sources/zabbix-{version}" }]

[[line.artifact]]
id = "jar"
kind = "maven"
channel = "mvn"
coordinates = "org.ex:app"

[[line.artifact]]
id = "image"
kind = "image"
registry = "local"
repository = "o/app"
tags = ["{version}", "1.7", "latest"]

[[line]]
id = "next"
source = "app"
branch = "v2.0"
"#;
    w("systems/app/system.toml", app_toml.replace("ORIGIN", &file_url(&origin)).replace("MIRROR", &file_url(&mirror)));
    let ws_file = root.join("workspace.toml");
    std::fs::write(&ws_file, "[[project]]\nid = \"oss\"\npath = \"oss\"\n").unwrap();
    let mut ws = Workspace::load(&ws_file).unwrap();
    ws.state_dir = root.join("state");
    let c = Context::new(ws, Actor { kind: ActorKind::Agent, id: "claude".into() }, Channel::Mcp);
    let v = run(&c, "project.validate", json!({ "project": "oss" }));
    assert_eq!(v["ok"], true, "{v}");

    // 集める（1 つの系列のエラーで止めない）
    let inv = run(&c, "inventory.collect", json!({ "project": "oss" }));
    assert!(Path::new(inv["file"].as_str().unwrap()).is_file());
    let repo = &inv["repos"][0];
    assert_eq!(repo["fetch"], "cloned", "{repo}");
    assert_eq!(repo["default_branch"], "main");
    let branch = |name: &str| repo["branches"].as_array().unwrap().iter().find(|b| b["name"] == name).unwrap().clone();
    assert_eq!((branch("v1.7")["kind"].as_str(), branch("main")["kind"].as_str()), (Some("line"), Some("default")));
    let old = branch("dependabot/maven/old");
    assert_eq!((old["kind"].as_str(), old["stale"].as_bool()), (Some("bot"), Some(true)));
    // 系列の向き先でない PR はリポジトリに残る
    assert_eq!(repo["pull_requests"][0]["id"], "6", "{repo}");

    let l = &inv["lines"][0];
    assert_eq!(l["line"], "1.7");
    assert_eq!(l["head"]["commit"], head.as_str());
    assert_eq!(l["head"]["subject"], "fix 3");
    assert_eq!(l["release"]["tag"], "v1.7.0", "v1.6.9 は versions に合わないので除く: {l}");
    assert_eq!(l["release"]["commits_since"], 2);
    assert_eq!(l["release"]["unreleased"][0]["subject"], "fix 3");
    assert_eq!(l["remotes"][0]["remote"], "mirror");
    assert_eq!((l["remotes"][0]["missing"].as_u64(), l["remotes"][0]["extra"].as_u64()), (Some(1), Some(0)));
    assert_eq!(l["upstream"], json!([{ "name": "zbx", "value": "7.0.32" }, { "name": "src", "value": "7.0.32" }]));
    assert_eq!(l["ci"]["state"], "success", "{l}");
    assert_eq!(l["pull_requests"][0]["id"], "5");
    assert_eq!(l["pull_requests"][0]["bot"], true);
    assert_eq!(l["pull_requests"][0]["ci"]["state"], "failure");
    let jar = &l["artifacts"][0];
    assert_eq!((jar["latest"].as_str(), jar["has_release"].as_bool()), (Some("1.7.0"), Some(true)), "{jar}");
    assert_eq!(jar["versions"], json!(["1.7.0"]));
    let img = &l["artifacts"][1];
    assert_eq!(img["version_tags"].as_array().unwrap().len(), 1, "1.6.0 は系列の外: {img}");
    assert_eq!(img["version_tags"][0]["digest"], d17.as_str());
    assert_eq!(img["moving_tags"][0], json!({ "tag": "1.7", "exists": true, "digest": d17, "points_to": ["1.7.0"] }));
    assert_eq!(img["current"]["tag"], "1.7.0");
    assert_eq!(img["latest"]["labels"]["org.opencontainers.image.revision"], "0123456789abcdef");
    // ブランチの無い系列はエラーとして残す
    let next = &inv["lines"][1];
    assert!(next["errors"][0].as_str().unwrap().contains("v2.0"), "{next}");

    // 表示と、範囲を絞った再収集（前回の結果に重ねる）
    let shown = run(&c, "inventory.show", json!({ "project": "oss", "system": "app", "line": "1.7" }));
    assert_eq!(shown["lines"].as_array().unwrap().len(), 1);
    let again =
        run(&c, "inventory.collect", json!({ "project": "oss", "system": "app", "line": "1.7", "no_network": true }));
    assert_eq!(again["lines"][0]["artifacts"][0]["note"], "no_network");
    assert_eq!(again["repos"][0]["fetch"], "fetched");
    let all = run(&c, "inventory.show", json!({ "project": "oss" }));
    assert_eq!(all["lines"].as_array().unwrap().len(), 2, "next は前回の結果を残す: {all}");
    assert!(execute(&c, "inventory.collect", &json!({ "project": "oss", "line": "1.7" })).is_err());

    // 検査（M2）: 収集の結果にも件数が付く
    assert!(inv["check"]["summary"]["error"].as_u64().unwrap() >= 1, "{}", inv["check"]);
    let first = inv["snapshot"].as_str().unwrap().to_string();
    let chk = run(&c, "inventory.check", json!({ "project": "oss", "snapshot": first }));
    let has = |code: &str, line: Option<&str>| {
        chk["findings"].as_array().unwrap().iter().any(|f| f["code"] == code && line.is_none_or(|l| f["line"] == l))
    };
    for (code, line) in [
        ("unreleased", Some("1.7")),
        ("remote_behind", Some("1.7")),
        ("pr_ci_failure", Some("1.7")),
        ("bot_prs", Some("1.7")),
        ("collect_error", Some("next")),
        ("stale_branches", None),
        ("prs_outside_lines", None),
    ] {
        assert!(has(code, line), "{code} が無い: {chk}");
    }
    // 成果物はそろっている（リリースの 1.7.0 が Maven にもイメージにもあり、動くタグも最新を指す）
    assert!(!has("release_not_published", None) && !has("moving_tag_stale", None), "{chk}");
    let link = chk["links"].as_array().unwrap().iter().find(|l| l["line"] == "1.7").unwrap();
    assert_eq!(link["release"]["tag"], "v1.7.0");
    assert_eq!(link["artifacts"][0]["state"], "published");
    assert_eq!(
        (link["artifacts"][1]["tag"].as_str(), link["artifacts"][1]["basis"].as_str()),
        (Some("1.7.0"), Some("release_tag"))
    );
    let only = run(&c, "inventory.check", json!({ "project": "oss", "system": "app", "line": "next" }));
    // 系列の指摘はその系列だけ（リポジトリの指摘は残る）
    assert!(
        only["findings"].as_array().unwrap().iter().all(|f| f["line"] == "next" || f.get("line").is_none()),
        "{only}"
    );
    assert_eq!(only["links"].as_array().unwrap().len(), 1);

    // 履歴と差: 2 回目（git のみ）は全体の状態として保存され、HEAD が変わらなければ差は無い。
    // 問い合わせていない PR・成果物は「無くなった」とみなさない
    let hist = run(&c, "inventory.history", json!({ "project": "oss" }));
    assert_eq!(hist.as_array().unwrap().len(), 2, "{hist}");
    assert_eq!(hist[1]["snapshot"], first.as_str());
    assert_eq!(hist[0]["lines"], 2, "絞った収集も全体を保存: {hist}");
    let d = run(&c, "inventory.diff", json!({ "project": "oss" }));
    assert_eq!(d["from"]["snapshot"], first.as_str());
    assert_eq!(d["changes"], json!([]), "{d}");
    // 開発のリポジトリにコミットを足して集め直すと、HEAD とブランチの差が出る
    git(&src, &["checkout", "-q", "v1.7"]);
    std::fs::write(src.join("a.txt"), "4").unwrap();
    git(&src, &["commit", "-q", "-am", "fix 4"]);
    git(&src, &["branch", "feature/x"]);
    git(
        &root,
        &["--git-dir", origin.to_str().unwrap(), "fetch", "-q", src.to_str().unwrap(), "+refs/heads/*:refs/heads/*"],
    );
    run(&c, "inventory.collect", json!({ "project": "oss", "system": "app", "line": "1.7", "no_network": true }));
    let d = run(&c, "inventory.diff", json!({ "project": "oss", "system": "app" }));
    let kinds: Vec<&str> = d["changes"].as_array().unwrap().iter().filter_map(|x| x["kind"].as_str()).collect();
    assert_eq!(kinds, ["head", "branches_added"], "{d}");
    assert!(d["changes"][0]["message"].as_str().unwrap().contains("fix 4"));
    let whole = run(&c, "inventory.diff", json!({ "project": "oss", "from": first }));
    assert!(whole["changes"].as_array().unwrap().iter().any(|x| x["kind"] == "head"), "{whole}");
    assert!(execute(&c, "inventory.diff", &json!({ "project": "oss", "from": "nope" })).is_err());

    // PR の取り込み（M4）: dependabot の PR #5 を系列 1.7 の ChangeRequest にする
    git(&src, &["checkout", "-q", "-b", "dependabot/maven/lib", "v1.7"]);
    std::fs::write(src.join("pom.xml"), "<lib>1.1.0</lib>").unwrap();
    git(&src, &["add", "."]);
    git(&src, &["commit", "-q", "-m", "Bump org.ex:lib from 1.0.0 to 1.1.0"]);
    let pr_head = git(&src, &["rev-parse", "HEAD"]);
    git(&src, &["checkout", "-q", "main"]);
    git(
        &root,
        &[
            "--git-dir",
            origin.to_str().unwrap(),
            "fetch",
            "-q",
            src.to_str().unwrap(),
            "+refs/heads/dependabot/maven/lib:refs/pull/5/head",
        ],
    );
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.email", "ops@example.invalid"],
        &["config", "user.name", "ops"],
        &["config", "commit.gpgsign", "false"],
        &["add", "."],
        &["commit", "-q", "-m", "init"],
    ] {
        git(&mgmt, args);
    }
    let a = run(&c, "change.adopt", json!({ "project": "oss", "system": "app", "pr": "#5" }));
    assert_eq!((a["created"].as_bool(), a["line"].as_str()), (Some(true), Some("1.7")), "{a}");
    assert_eq!(a["head_commit"], pr_head.as_str());
    assert_eq!(a["commits"].as_array().unwrap().len(), 1, "{a}");
    assert!(
        a["warnings"].to_string().contains("ab12") || a["warnings"].to_string().contains("head"),
        "モックの head と違う: {a}"
    );
    let cr_id = a["change"].as_str().unwrap().to_string();
    let cr = run(&c, "change.show", json!({ "project": "oss", "system": "app", "change": cr_id }));
    assert_eq!(cr["adopted"]["id"], "5", "{cr}");
    assert_eq!((cr["base_branch"].as_str(), cr["updater"].as_str()), (Some("v1.7"), Some("pull-request")));
    assert_eq!(cr["updates"][0]["target"], "org.ex:lib");
    assert_eq!(cr["updates"][0]["classification"], "MINOR");
    // 同じ PR は 2 度取り込まない
    let again = run(&c, "change.adopt", json!({ "project": "oss", "system": "app", "pr": "5" }));
    assert_eq!((again["created"].as_bool(), again["change"].as_str()), (Some(false), Some(cr_id.as_str())), "{again}");
    // 系列で絞った一覧
    let listed = run(&c, "change.list", json!({ "project": "oss", "system": "app", "line": "1.7" }));
    let listed = listed.as_array().unwrap();
    assert_eq!((listed.len(), listed[0]["adopted"]["id"].as_str()), (1, Some("5")), "{listed:?}");
    let none = run(&c, "change.list", json!({ "project": "oss", "system": "app", "line": "next" }));
    assert_eq!(none.as_array().unwrap().len(), 0);
    // 宛先が系列のブランチと違う・番号が無い・番号が不正
    assert!(
        execute(&c, "change.adopt", &json!({ "project": "oss", "system": "app", "pr": "6", "line": "1.7" })).is_err()
    );
    assert!(execute(&c, "change.adopt", &json!({ "project": "oss", "system": "app", "pr": "99" })).is_err());
    assert!(execute(&c, "change.adopt", &json!({ "project": "oss", "system": "app", "pr": "5;x" })).is_err());
    std::fs::remove_dir_all(&root).ok();
}

/// 環境を使わないシステムの取り込み（S8）: 承認した提案を、系列のブランチへ fast-forward で push する（手元の bare リポジトリ）。
#[test]
fn merge_without_envs() {
    use std::process::Command;
    let mut c = ctx("merge", Channel::Cli);
    c.actor = Actor { kind: ActorKind::Human, id: "solo".into() };
    let dir = c.ws.state_dir.clone();
    std::fs::create_dir_all(&dir).unwrap();
    let ws_file = dir.join("workspace.toml");
    std::fs::write(&ws_file, "").unwrap();
    c.ws = Workspace::load(&ws_file).unwrap();
    let out = run(&c, "project.init", json!({ "id": "solo", "path": "mgmt", "environments": "none" }));
    c.ws = Workspace::load(&ws_file).unwrap();
    let root = dir.join("mgmt");
    let git = |cwd: &Path, args: &[&str]| {
        let o = Command::new("git").args(args).current_dir(cwd).output().unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    };
    let ident = |cwd: &Path| {
        for (k, v) in [("user.email", "solo@example.invalid"), ("user.name", "solo"), ("commit.gpgsign", "false")] {
            git(cwd, &["config", k, v]);
        }
    };
    ident(&root);
    if out["management"]["commit"].is_null() {
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "init"]);
    }
    // 反映先（ホスティングの代わりの bare リポジトリ）と、提案の作業コピー
    let hosted = dir.join("hosted");
    let seed = dir.join("seed");
    std::fs::create_dir_all(&seed).unwrap();
    git(&seed, &["init", "-q", "-b", "main"]);
    ident(&seed);
    std::fs::write(seed.join("pom.xml"), "<project>1</project>").unwrap();
    git(&seed, &["add", "."]);
    git(&seed, &["commit", "-q", "-m", "base"]);
    let base = git(&seed, &["rev-parse", "HEAD"]);
    std::fs::create_dir_all(&hosted).unwrap();
    git(&hosted, &["clone", "-q", "--bare", seed.to_str().unwrap(), "app.git"]);
    let bare = hosted.join("app.git");
    let work = dir.join("work");
    git(&dir, &["clone", "-q", bare.to_str().unwrap(), "work"]);
    ident(&work);
    git(&work, &["checkout", "-q", "-b", "dm/CR-20261206-merge1"]);
    std::fs::write(work.join("pom.xml"), "<project>2</project>").unwrap();
    git(&work, &["commit", "-q", "-am", "update"]);
    let head = git(&work, &["rev-parse", "HEAD"]);

    let hosted_url = hosted.to_string_lossy().replace('\\', "/");
    run(&c, "forge.create", json!({ "project": "solo", "forge": "local", "kind": "generic", "base_url": hosted_url }));
    run(&c, "system.create", json!({ "project": "solo", "system": "app" }));
    run(
        &c,
        "source.create",
        json!({ "project": "solo", "system": "app", "source": "app", "forge": "local", "path": "app.git", "branch": "main" }),
    );
    let write_cr = |id: &str, base_commit: &str, head_commit: &str| {
        let cr = json!({
            "id": id, "project": "solo", "system": "app", "repo": "app", "title": "test",
            "state": "validated", "proposer": { "kind": "human", "id": "solo" }, "created_at": "2026-12-06T00:00:00Z",
            "base_branch": "main", "base_commit": base_commit, "branch": format!("dm/{id}"), "head_commit": head_commit,
            "proposer_email": "solo@example.invalid", "workdir": work.to_string_lossy(), "updater": "maven",
        });
        let path = root.join(format!("systems/app/changes/{id}.json"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, serde_json::to_string_pretty(&cr).unwrap()).unwrap();
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "cr"]);
    };
    write_cr("CR-20261206-merge1", &base, &head);
    let input = json!({ "project": "solo", "system": "app", "change": "CR-20261206-merge1" });
    let with = |k: &str, v: Value| {
        let mut i = input.clone();
        i[k] = v;
        i
    };

    // 承認の前は取り込めない
    let dry = run(&c, "change.merge", with("dry_run", true.into()));
    assert_eq!(dry["ready"], false, "{dry}");
    assert!(dry["blockers"].to_string().contains("承認済みの提案だけ"), "{dry}");
    assert_eq!(dry["target"]["branch"], "main");
    assert!(execute(&c, "change.merge", &input).is_err());
    // AI は取り込めない（MCP に公開しない）
    let ai = Context::new(c.ws.clone(), Actor { kind: ActorKind::Agent, id: "claude".into() }, Channel::Cli);
    assert_eq!(execute(&ai, "change.merge", &input).unwrap_err().kind, dm_core::error::ErrorKind::Denied);

    // 1 人で保守: 提案者自身の承認を認めて承認する
    run(&c, "project.update", json!({ "project": "solo", "self_approval": true }));
    run(&c, "change.approve", with("unsigned", true.into()));
    let dry = run(&c, "change.merge", with("dry_run", true.into()));
    assert_eq!(dry["ready"], true, "{dry}");
    assert_eq!(dry["target"]["remote_commit"], base.as_str());

    let merged = run(&c, "change.merge", input.clone());
    assert_eq!(merged["state"], "published", "{merged}");
    assert_eq!(git(&bare, &["rev-parse", "refs/heads/main"]), head, "bare の main が提案のコミットになる");
    // 確かめる前に、別の人がその上にコミットを積んでも、取り込んだコミットを含んでいれば確認できる
    let other = dir.join("other");
    git(&dir, &["clone", "-q", bare.to_str().unwrap(), "other"]);
    ident(&other);
    std::fs::write(other.join("README"), "x").unwrap();
    git(&other, &["add", "."]);
    git(&other, &["commit", "-q", "-m", "later"]);
    git(&other, &["push", "-q", "origin", "main"]);
    let tip = git(&other, &["rev-parse", "HEAD"]);
    let v = run(&c, "change.verify", input.clone());
    assert_eq!(v["state"], "verified", "{v}");
    assert_eq!(v["results"][0]["contains"], true, "{v}");
    let show = run(&c, "change.show", input.clone());
    assert!(show["history"].to_string().contains("系列のブランチ main へ取り込み"), "{show}");
    let ledger = run(&c, "ledger.verify", json!({ "project": "solo", "system": "app" }));
    assert_eq!(ledger[0]["ok"], true, "{ledger}");

    // リモートが提案の後に進んでいれば取り込まない（古い元のコミットの提案）
    git(&work, &["checkout", "-q", "-b", "dm/CR-20261206-merge2", &base]);
    std::fs::write(work.join("pom.xml"), "<project>3</project>").unwrap();
    git(&work, &["commit", "-q", "-am", "other"]);
    let head2 = git(&work, &["rev-parse", "HEAD"]);
    write_cr("CR-20261206-merge2", &base, &head2);
    let input2 = json!({ "project": "solo", "system": "app", "change": "CR-20261206-merge2" });
    let mut a2 = input2.clone();
    a2["unsigned"] = true.into();
    run(&c, "change.approve", a2);
    let mut d2 = input2.clone();
    d2["dry_run"] = true.into();
    let dry = run(&c, "change.merge", d2);
    assert!(dry["blockers"].to_string().contains("提案の後に進んでいます"), "{dry}");
    assert!(execute(&c, "change.merge", &input2).is_err());
    assert_eq!(git(&bare, &["rev-parse", "refs/heads/main"]), tip, "bare は変わらない");
    std::fs::remove_dir_all(&dir).ok();
}

/// 作成中の提案の進み具合（作業場所の目印と、更新ツールの標準出力の写しを読む）。
#[test]
fn propose_progress() {
    let c = ctx("progress", Channel::Cli);
    let input = json!({ "project": "billing" });
    assert_eq!(run(&c, "change.progress", input.clone()), json!([]));
    let root = c.ws.project_state_dir("billing").join("work").join("CR-20261206-prog01");
    std::fs::create_dir_all(root.join("updater")).unwrap();
    std::fs::write(
        root.join("propose.json"),
        json!({ "change": "CR-20261206-prog01", "system": "web-api", "repo": "api", "started_at": "2026-12-06T00:00:00Z" })
            .to_string(),
    )
    .unwrap();
    let v = run(&c, "change.progress", input.clone());
    assert_eq!(v[0]["stage"], "prepare", "{v}");
    std::fs::write(
        root.join("updater/progress.log"),
        "DETECTION target=\"a:b\" outcome=CANDIDATE_FOUND current=1 candidate=2\n\
         DETECTION target=\"c:d\" outcome=CANDIDATE_FOUND current=1 candidate=3\n\
         RESULT target=\"a:b\" current=1 candidate=2 validation=INCOMPATIBLE validationDiagnostic=\"BUILD FAILURE \\n [ERROR] x\"\n",
    )
    .unwrap();
    let v = run(&c, "change.progress", input.clone());
    assert_eq!(v[0]["stage"], "validate", "{v}");
    assert_eq!(v[0]["candidates"], json!(["a:b", "c:d"]));
    assert_eq!(v[0]["done"][0]["diagnostic"], "BUILD FAILURE\n[ERROR] x");
    std::fs::remove_dir_all(&c.ws.state_dir).ok();
}

#[test]
fn lists_findings_with_severity_counts() {
    let c = ctx("finding-counts", Channel::Cli);
    let finding = |id: &str, severity: &str, line: &str| {
        json!({
            "id": id, "kind": "vulnerability", "severity": severity, "priority": 10, "title": id,
            "project": "billing", "system": "web-api", "repo": "app", "line": line, "source": "pom.xml",
            "component": { "ecosystem": "maven", "name": "x", "scope": if id == "c" { "test" } else { "compile" } },
            "detected_by": "test", "detected_at": "2026-12-06T00:00:00Z",
        })
    };
    let scan = json!({
        "project": "billing", "system": "web-api", "scanned_at": "2026-12-06T00:00:00Z", "tool": null,
        "tool_verified": false, "repos": [],
        "findings": [finding("a", "high", "main"), finding("b", "high", "main"), finding("c", "low", "main"), finding("d", "critical", "old")],
    });
    let path = dm_scan::scan_path(&c.ws, "billing", "web-api");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, scan.to_string()).unwrap();

    // 件数は深刻度の絞り込みの前（系列では絞る）
    let v = run(
        &c,
        "finding.list",
        json!({ "project": "billing", "system": "web-api", "line": "main", "severity": "high" }),
    );
    assert_eq!(v["counts"], json!({ "high": 2, "low": 1 }), "{v}");
    assert_eq!((v["total"].as_u64(), v["findings"][0]["id"].as_str()), (Some(2), Some("a")), "{v}");
    let v = run(&c, "finding.list", json!({ "project": "billing", "system": "web-api", "min_severity": "high" }));
    assert_eq!(v["total"], 3, "{v}");
    assert_eq!(v["counts"]["critical"], 1, "{v}");
    // 成果物に入る依存だけ（c は test）。除いた数は返す
    let v = run(&c, "finding.list", json!({ "project": "billing", "system": "web-api", "shipped_only": true }));
    assert_eq!((v["total"].as_u64(), v["not_shipped"].as_u64()), (Some(3), Some(1)), "{v}");
    assert_eq!(v["counts"].get("low"), None, "{v}");
    let all = run(&c, "finding.list", json!({ "project": "billing", "system": "web-api" }));
    let c_brief = all["findings"].as_array().unwrap().iter().find(|f| f["id"] == "c").unwrap().clone();
    assert_eq!((c_brief["scope"].as_str(), c_brief["shipped"].as_bool()), (Some("test"), Some(false)));
    std::fs::remove_dir_all(&c.ws.state_dir).ok();
}

/// VEX を系列・部品に限って記録すると、その系列のその部品の Finding だけが対応不要になる。
/// ほかの系列の同じ脆弱性は残り、後から affected と記録し直せば戻る。
#[test]
fn vex_scoped_to_line_and_component() {
    use std::process::Command;
    let mut c = ctx("vex-line", Channel::Cli);
    c.actor = Actor { kind: ActorKind::Human, id: "solo".into() };
    let dir = c.ws.state_dir.clone();
    std::fs::create_dir_all(&dir).unwrap();
    let ws_file = dir.join("workspace.toml");
    std::fs::write(&ws_file, "").unwrap();
    c.ws = Workspace::load(&ws_file).unwrap();
    let out = run(&c, "project.init", json!({ "id": "solo", "path": "mgmt", "environments": "none" }));
    c.ws = Workspace::load(&ws_file).unwrap();
    let root = dir.join("mgmt");
    let git = |args: &[&str]| {
        let o = Command::new("git").args(args).current_dir(&root).output().unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    };
    for (k, v) in [("user.email", "solo@example.invalid"), ("user.name", "solo"), ("commit.gpgsign", "false")] {
        git(&["config", k, v]);
    }
    if out["management"]["commit"].is_null() {
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "init"]);
    }
    let pj = |mut v: Value| {
        v["project"] = "solo".into();
        v
    };
    run(&c, "system.create", pj(json!({ "system": "agent" })));
    run(&c, "forge.create", pj(json!({ "forge": "local", "kind": "generic", "base_url": "file:///nowhere" })));
    run(
        &c,
        "source.create",
        pj(json!({ "system": "agent", "source": "agent", "forge": "local", "path": "agent.git" })),
    );
    for (l, b) in [("1.0", "v5"), ("2.0", "v6")] {
        run(&c, "line.create", pj(json!({ "system": "agent", "line": l, "source": "agent", "branch": b })));
    }
    let finding = |id: &str, line: &str, name: &str| {
        json!({
            "id": id, "kind": "vulnerability", "severity": "high", "priority": 3000, "title": id,
            "project": "solo", "system": "agent", "repo": "agent", "line": line, "source": "go.mod",
            "component": { "ecosystem": "golang", "group": "github.com/example", "name": name, "version": "v1.0.0",
                           "purl": format!("pkg:golang/github.com/example/{name}@v1.0.0") },
            "vulnerability": { "id": "GO-2026-0001", "aliases": ["CVE-2026-0001"] },
            "detected_by": "test", "detected_at": "2026-12-08T00:00:00Z",
        })
    };
    let scan = json!({
        "project": "solo", "system": "agent", "scanned_at": "2026-12-08T00:00:00Z", "tool": null,
        "tool_verified": false, "repos": [],
        "findings": [finding("a", "1.0", "dbdriver"), finding("b", "1.0", "wire"), finding("c", "2.0", "dbdriver")],
    });
    let path = dm_scan::scan_path(&c.ws, "solo", "agent");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, scan.to_string()).unwrap();

    // 系列 1.0 の dbdriver だけを影響なしにする（部品は版つきの purl で渡しても版を除いて記録する）
    let v = run(
        &c,
        "vex.add",
        pj(json!({
            "system": "agent", "vulnerability": "CVE-2026-0001", "status": "not_affected",
            "justification": "vulnerable_code_not_present", "statement": "この機能をビルドに入れていない",
            "line": "1.0", "component": "pkg:golang/github.com/example/dbdriver@v1.0.0",
        })),
    );
    assert_eq!(
        v["statement"]["products"],
        json!([{ "@id": "urn:deploy-manager:solo:agent:line:1.0",
                 "subcomponents": [{ "@id": "pkg:golang/github.com/example/dbdriver" }] }]),
        "{v}"
    );
    let list = |extra: Value| {
        let mut i = pj(json!({ "system": "agent" }));
        for (k, x) in extra.as_object().unwrap() {
            i[k] = x.clone();
        }
        run(&c, "finding.list", i)
    };
    let all = list(json!({}));
    assert_eq!(all["vex_resolved"], 1, "{all}");
    let by_id = |v: &Value, id: &str| v["findings"].as_array().unwrap().iter().find(|f| f["id"] == id).cloned();
    let a = by_id(&all, "a").unwrap();
    assert_eq!((a["vex"]["status"].as_str(), a["vex"]["line"].as_str()), (Some("not_affected"), Some("1.0")), "{a}");
    assert_eq!(a["component_id"], "pkg:golang/github.com/example/dbdriver");
    assert!(by_id(&all, "b").unwrap()["vex"].is_null(), "同じ系列のほかの部品には効かない");
    assert!(by_id(&all, "c").unwrap()["vex"].is_null(), "ほかの系列には効かない");
    let hidden = list(json!({ "hide_vex_resolved": true }));
    assert_eq!((hidden["total"].as_u64(), hidden["vex_resolved"].as_u64()), (Some(2), Some(1)), "{hidden}");
    assert!(by_id(&hidden, "a").is_none());
    let show = run(&c, "finding.show", pj(json!({ "id": "a" })));
    assert_eq!(show["vex"]["justification"], "vulnerable_code_not_present", "{show}");

    // 同じ範囲に affected と記録し直すと、対応が要る状態に戻る
    run(
        &c,
        "vex.add",
        pj(json!({
            "system": "agent", "vulnerability": "GO-2026-0001", "status": "affected",
            "line": "1.0", "component": "pkg:golang/github.com/example/dbdriver",
        })),
    );
    let again = list(json!({ "hide_vex_resolved": true }));
    assert_eq!((again["total"].as_u64(), again["vex_resolved"].as_u64()), (Some(3), Some(0)), "{again}");
    assert_eq!(by_id(&again, "a").unwrap()["vex"]["status"], "affected");

    // 無い系列・使えない部品は記録しない
    let bad = |extra: Value| {
        let mut i = pj(json!({ "system": "agent", "vulnerability": "CVE-2026-0001", "status": "not_affected",
                               "justification": "component_not_present" }));
        for (k, x) in extra.as_object().unwrap() {
            i[k] = x.clone();
        }
        execute(&c, "vex.add", &i).is_err()
    };
    assert!(bad(json!({ "line": "9.9" })));
    assert!(bad(json!({ "component": "a b" })));
    std::fs::remove_dir_all(&dir).ok();
}

/// リリース（旧 M5）: 系列のブランチにタグを打って push し（手元の bare リポジトリ）、
/// CI が出す成果物（Maven の版。手元のモックサーバ）が出たら確認済みにする。
#[test]
fn release_tag_and_verify() {
    use dm_http::mock::{Reply, Server};
    use std::process::Command;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    let root = std::env::temp_dir().join(format!("dm-ops-release-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let git = |cwd: &Path, args: &[&str]| {
        let o = Command::new("git").args(args).current_dir(cwd).output().unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    };
    let ident = |cwd: &Path| {
        for (k, v) in [
            ("user.email", "rel@example.invalid"),
            ("user.name", "rel"),
            ("commit.gpgsign", "false"),
            ("tag.gpgsign", "false"),
        ] {
            git(cwd, &["config", k, v]);
        }
    };
    // 開発のリポジトリ（v1.0.0 のタグの後に 1 コミット）
    let src = root.join("src");
    std::fs::create_dir_all(&src).unwrap();
    git(&src, &["init", "-q", "-b", "main"]);
    ident(&src);
    std::fs::write(src.join("a.txt"), "1").unwrap();
    git(&src, &["add", "."]);
    git(&src, &["commit", "-q", "-m", "1.0.0"]);
    git(&src, &["tag", "-a", "v1.0.0", "-m", "1.0.0"]);
    std::fs::write(src.join("a.txt"), "2").unwrap();
    git(&src, &["commit", "-q", "-am", "fix"]);
    let head = git(&src, &["rev-parse", "HEAD"]);
    let first = git(&src, &["rev-parse", "HEAD~1"]);
    let origin = root.join("origin.git");
    git(&root, &["clone", "-q", "--bare", src.to_str().unwrap(), origin.to_str().unwrap()]);

    // Maven（CI が 1.0.1 を出したかどうかを切り替える）
    let published = Arc::new(AtomicBool::new(false));
    let flag = published.clone();
    let mvn = Server::start(move |req| match req.path.as_str() {
        "/maven2/org/ex/app/maven-metadata.xml" => {
            let extra = if flag.load(Ordering::SeqCst) { "<version>1.0.1</version>" } else { "" };
            Reply::text(
                200,
                &format!(
                    "<metadata><versioning><versions><version>1.0.0</version>{extra}</versions></versioning></metadata>"
                ),
            )
        }
        _ => Reply::text(404, ""),
    });

    // 管理リポジトリ（環境なし、git）
    let mgmt = root.join("oss");
    let w = |rel: &str, text: String| {
        let p = mgmt.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    };
    w("project.toml", "id = \"oss\"\n".into());
    w("forges/plain.toml", "kind = \"generic\"\n".into());
    w("channels/mvn.toml", format!("kind = \"maven\"\nurl = \"{}/maven2/\"\n", mvn.url()));
    w(
        "systems/app/system.toml",
        format!(
            r#"[[source]]
id = "app"
remotes = [{{ name = "origin", forge = "plain", path = "o/app", url = "{}", primary = true }}]

[[line]]
id = "1.0"
source = "app"
branch = "main"
versions = "1.0.*"
release_tag = "v{{version}}"

[[line.artifact]]
id = "jar"
kind = "maven"
channel = "mvn"
coordinates = "org.ex:app"
"#,
            file_url(&origin)
        ),
    );
    git(&mgmt, &["init", "-q", "-b", "main"]);
    ident(&mgmt);
    git(&mgmt, &["add", "-A"]);
    git(&mgmt, &["commit", "-q", "-m", "init"]);
    let ws_file = root.join("workspace.toml");
    std::fs::write(&ws_file, "[[project]]\nid = \"oss\"\npath = \"oss\"\n").unwrap();
    let mut ws = Workspace::load(&ws_file).unwrap();
    ws.state_dir = root.join("state");
    let c = Context::new(ws, Actor { kind: ActorKind::Human, id: "rel".into() }, Channel::Cli);
    // ツールが管理する clone を作り、タグを打つための名前を付ける（タグは注釈付き）
    run(&c, "inventory.collect", json!({ "project": "oss", "no_network": true }));
    let clone = c.ws.checkout("oss", "app", "app").unwrap().path;
    ident(&clone);

    let input = |version: &str| json!({ "project": "oss", "system": "app", "line": "1.0", "version": version });
    let with = |mut v: Value, k: &str, x: Value| {
        v[k] = x;
        v
    };
    // 確かめるだけ: 版の形・既存のタグ・ブランチに無いコミットは断る
    assert!(execute(&c, "release.create", &with(input("2.0.0"), "dry_run", true.into())).is_err(), "版の形に合わない");
    let dry = run(&c, "release.create", with(input("1.0.0"), "dry_run", true.into()));
    assert_eq!(dry["ready"], false, "v1.0.0 はリモートにある: {dry}");
    let dry =
        run(&c, "release.create", with(with(input("1.0.1"), "commit", "deadbeef".into()), "dry_run", true.into()));
    assert_eq!(dry["ready"], false, "{dry}");
    let dry = run(&c, "release.create", with(input("1.0.1"), "dry_run", true.into()));
    assert_eq!(
        (dry["ready"].as_bool(), dry["tag"].as_str(), dry["commit"].as_str()),
        (Some(true), Some("v1.0.1"), Some(head.as_str())),
        "{dry}"
    );
    assert_eq!(dry["artifacts"][0]["coordinates"], "org.ex:app");
    assert!(git(&origin, &["tag", "--list", "v1.0.1"]).is_empty(), "dry_run は push しない");

    // AI は打てない
    let ai = Context::new(c.ws.clone(), Actor { kind: ActorKind::Agent, id: "claude".into() }, Channel::Mcp);
    assert!(execute(&ai, "release.create", &input("1.0.1")).is_err());

    // タグを打って push する
    let out = run(&c, "release.create", input("1.0.1"));
    assert_eq!(out["pushed"], true, "{out}");
    assert_eq!(git(&origin, &["rev-parse", "v1.0.1^{commit}"]), head);
    assert_eq!(git(&origin, &["cat-file", "-t", "v1.0.1"]), "tag", "注釈付きタグ");
    assert!(git(&mgmt, &["log", "-1", "--format=%s"]).contains("v1.0.1"));
    assert!(execute(&c, "release.create", &input("1.0.1")).is_err(), "同じ版は 2 度打たない");

    // CI がまだ: 確かめられない
    let v = run(&c, "release.verify", json!({ "project": "oss", "system": "app", "line": "1.0" }));
    assert_eq!((v["verified"].as_bool(), v["tag_seen"].as_bool()), (Some(false), Some(true)), "{v}");
    assert_eq!(v["artifacts"][0]["found"], false);
    // CI が出した: 確認済み
    published.store(true, Ordering::SeqCst);
    let v = run(&c, "release.verify", json!({ "project": "oss", "system": "app", "line": "1.0", "version": "1.0.1" }));
    assert_eq!(v["verified"], true, "{v}");
    let list = run(&c, "release.list", json!({ "project": "oss", "system": "app" }));
    assert_eq!(list["releases"][0]["state"], "verified", "{list}");
    assert!(
        execute(&c, "release.verify", &json!({ "project": "oss", "system": "app", "line": "1.0" })).is_err(),
        "確かめていないリリースは無い"
    );

    // 前のコミットを指定して打つ（ブランチに含まれるコミット）
    let dry =
        run(&c, "release.create", with(with(input("1.0.2"), "commit", first[..10].into()), "dry_run", true.into()));
    assert_eq!((dry["ready"].as_bool(), dry["commit"].as_str()), (Some(true), Some(first.as_str())), "{dry}");
    assert!(dry["warnings"][0].as_str().unwrap_or("").contains("v1.0.0"), "前のリリースと同じコミット: {dry}");
    // システムは記録があるので削除しない
    assert!(execute(&c, "system.delete", &json!({ "project": "oss", "system": "app" })).is_err());
    std::fs::remove_dir_all(&root).ok();
}
