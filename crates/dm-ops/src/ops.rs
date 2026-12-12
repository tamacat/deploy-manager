//! 操作の一覧と実装（P0: 読み取りと、手元の状態だけを変える操作）。

use crate::schema::{self, boolean, enumeration, integer, object, string};
use crate::{Access, Context, Op};
use dm_core::finding::{Finding, FindingKind, Severity};
use dm_core::project::{App, Project};
use dm_core::{Error, Result};
use dm_scan::vex::Vex;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;

pub fn all() -> Vec<Op> {
    vec![
        Op {
            name: "workspace.show",
            summary: dm_core::text!("ワークスペースの設定（設定ファイル、状態の保存先、外部ツール）を表示する", "Show workspace settings (settings file, state directory, external tools)").get(),
            access: Access::Read,
            ai: true,
            input: || object(vec![]),
            handler: workspace_show,
        },
        Op {
            name: "project.list",
            summary: dm_core::text!("登録されているプロジェクトの一覧", "List registered projects").get(),
            access: Access::Read,
            ai: true,
            input: || object(vec![]),
            handler: project_list,
        },
        Op {
            name: "project.show",
            summary: dm_core::text!("プロジェクトの詳細（環境、git ホスティング接続、システム、検証結果）", "Project details (environments, git hosting connections, systems, validation results)").get(),
            access: Access::Read,
            ai: true,
            input: || object(vec![schema::project()]),
            handler: project_show,
        },
        Op {
            name: "project.validate",
            summary: dm_core::text!("管理リポジトリの内容を検証する", "Validate the contents of the management repository").get(),
            access: Access::Read,
            ai: true,
            input: || object(vec![schema::project()]),
            handler: project_validate,
        },
        Op {
            name: "project.init",
            summary: dm_core::text!("管理リポジトリの雛形を作り（git にして最初のコミットまで）、ワークスペースに登録する", "Create a management repository skeleton (initialize git and make the first commit) and register it in the workspace").get(),
            access: Access::LocalWrite,
            ai: false,
            input: || {
                object(vec![
                    string("id", dm_core::text!("プロジェクト ID（英小文字・数字・-・_）", "Project ID (lowercase letters, digits, -, _)").get(), true),
                    string("path", dm_core::text!("作成する場所（workspace.toml からの相対パスも可）", "Location to create (a path relative to workspace.toml is also allowed)").get(), true),
                    string("name", dm_core::text!("表示名", "Display name").get(), false),
                    string(
                        "environments",
                        dm_core::text!("環境をカンマ区切りで（既定: dev,test,stage,prod。環境へ反映しないプロジェクトは none）", "Environments, comma-separated (default: dev,test,stage,prod; none for projects that do not publish to environments)").get(),
                        false,
                    ),
                    boolean("no_register", dm_core::text!("ワークスペースに登録しない", "Do not register in the workspace").get()),
                ])
            },
            handler: project_init,
        },
        Op {
            name: "project.register",
            summary: dm_core::text!("既にある管理リポジトリ（clone したものなど）をワークスペースに登録する", "Register an existing management repository (such as a clone) in the workspace").get(),
            access: Access::LocalWrite,
            ai: false,
            input: || {
                object(vec![
                    string("path", dm_core::text!("管理リポジトリの場所（project.toml のあるディレクトリ。workspace.toml からの相対パスも可）", "Location of the management repository (the directory with project.toml; a path relative to workspace.toml is also allowed)").get(), true),
                    string("id", dm_core::text!("プロジェクト ID（省略時は project.toml の id。指定したら project.toml の id と同じであること）", "Project ID (defaults to the id in project.toml; if given, it must match the id in project.toml)").get(), false),
                ])
            },
            handler: project_register,
        },
        Op {
            name: "system.list",
            summary: dm_core::text!("プロジェクトのシステムの一覧", "List the systems of a project").get(),
            access: Access::Read,
            ai: true,
            input: || object(vec![schema::project()]),
            handler: app_list,
        },
        Op {
            name: "system.show",
            summary: dm_core::text!("システムの詳細（リポジトリ、環境ごとの反映先、設定キーの属性）", "System details (repositories, publish targets per environment, attributes of configuration keys)").get(),
            access: Access::Read,
            ai: true,
            input: || object(vec![schema::project(), string("system", dm_core::text!("システム ID", "System ID").get(), true)]),
            handler: app_show,
        },
        Op {
            name: "line.list",
            summary: dm_core::text!("系列（バージョンの系統 = リポジトリ × ブランチ）の一覧と、系列から出る成果物", "List lines (version series = repository × branch) and the artifacts they produce").get(),
            access: Access::Read,
            ai: true,
            input: || object(vec![schema::project(), string("system", dm_core::text!("システム ID（省略時は全システム）", "System ID (defaults to all systems)").get(), false)]),
            handler: line_list,
        },
        Op {
            name: "env.list",
            summary: dm_core::text!("環境の一覧（システムを指定すると、そのシステムの環境ごとの反映先）", "List environments (with a system, its publish targets per environment)").get(),
            access: Access::Read,
            ai: true,
            input: || object(vec![schema::project(), string("system", dm_core::text!("システム ID", "System ID").get(), false)]),
            handler: env_list,
        },
        Op {
            name: "repo.list",
            summary: dm_core::text!("リポジトリの一覧（リモート URL、git ホスティングの capability、作業コピーの状態）", "List repositories (remote URLs, git hosting capabilities, working copy status)").get(),
            access: Access::Read,
            ai: true,
            input: || object(vec![schema::project(), string("system", dm_core::text!("システム ID（省略時は全システム）", "System ID (defaults to all systems)").get(), false)]),
            handler: repo_list,
        },
        Op {
            name: "repo.sync",
            summary: dm_core::text!("ツールが管理する作業コピーを clone / fetch する（リモートには書き込まない。local_repos は変更しない）", "Clone / fetch the working copies managed by the tool (nothing is written to the remote; local_repos are not changed)").get(),
            access: Access::LocalWrite,
            ai: true,
            input: || {
                object(vec![
                    schema::project(),
                    string("system", dm_core::text!("システム ID（省略時は全システム）", "System ID (defaults to all systems)").get(), false),
                    string("repo", dm_core::text!("リポジトリ ID（app と一緒に指定）", "Repository ID (given together with app)").get(), false),
                ])
            },
            handler: repo_sync,
        },
        Op {
            name: "repo.log",
            summary: dm_core::text!("コミット履歴（新しい順）", "Commit history (newest first)").get(),
            access: Access::Read,
            ai: true,
            input: || {
                object(vec![
                    schema::project(),
                    string("system", dm_core::text!("システム ID", "System ID").get(), true),
                    string("repo", dm_core::text!("リポジトリ ID", "Repository ID").get(), true),
                    string("rev", dm_core::text!("ブランチ・タグ・コミット（省略時は HEAD）", "Branch, tag or commit (defaults to HEAD)").get(), false),
                    integer("limit", dm_core::text!("件数（既定 20）", "Count (default 20)").get(), 1, 1000),
                ])
            },
            handler: repo_log,
        },
        Op {
            name: "scan.run",
            summary: dm_core::text!("依存をスキャンする（software-update-checker-cli）。結果は保存され finding.list で参照できる", "Scan dependencies (software-update-checker-cli). The results are saved and can be viewed with finding.list").get(),
            access: Access::LocalWrite,
            ai: true,
            input: || object(vec![schema::project(), string("system", dm_core::text!("システム ID（省略時は全システム）", "System ID (defaults to all systems)").get(), false)]),
            handler: scan_run,
        },
        Op {
            name: "finding.list",
            summary: dm_core::text!("検出事項の一覧（優先度順: 悪意あるパッケージ → KEV → 深刻度 → EPSS → EOL → 更新候補）", "List findings (in priority order: malicious package → KEV → severity → EPSS → EOL → update candidates)").get(),
            access: Access::Read,
            ai: true,
            input: || {
                object(vec![
                    schema::project(),
                    string("system", dm_core::text!("システム ID（省略時は全システム）", "System ID (defaults to all systems)").get(), false),
                    string("line", dm_core::text!("系列 ID（その系列のブランチの検出事項だけ）", "Line ID (only findings on that line's branch)").get(), false),
                    enumeration(
                        "kind",
                        dm_core::text!("種類", "Kind").get(),
                        &["malicious", "vulnerability", "eol", "deprecated", "outdated"],
                        false,
                    ),
                    enumeration("min_severity", dm_core::text!("この深刻度以上", "This severity or higher").get(), &["low", "medium", "high", "critical"], false),
                    enumeration(
                        "severity",
                        dm_core::text!("この深刻度だけ", "Only this severity").get(),
                        &["critical", "high", "medium", "low", "unknown", "info"],
                        false,
                    ),
                    boolean(
                        "shipped_only",
                        dm_core::text!(
                            "成果物に入る依存だけ（test・provided・dev など、成果物に入らない範囲の依存を除く）",
                            "Only dependencies that go into the artifact (excludes test, provided, dev and other scopes that are not shipped)"
                        )
                        .get(),
                    ),
                    boolean(
                        "hide_vex_resolved",
                        dm_core::text!(
                            "VEX で対応不要（not_affected・fixed）としたものを除く",
                            "Exclude findings that VEX marks as needing no action (not_affected, fixed)"
                        )
                        .get(),
                    ),
                    integer("limit", dm_core::text!("件数（既定 100）", "Count (default 100)").get(), 1, 10000),
                ])
            },
            handler: finding_list,
        },
        Op {
            name: "finding.show",
            summary: dm_core::text!("検出事項の詳細", "Finding details").get(),
            access: Access::Read,
            ai: true,
            input: || object(vec![schema::project(), string("id", dm_core::text!("Finding ID（F-…）", "Finding ID (F-…)").get(), true)]),
            handler: finding_show,
        },
        Op {
            name: "finding.summary",
            summary: dm_core::text!("全プロジェクトの検出事項の件数（読み取り専用の集計）", "Number of findings in all projects (read-only summary)").get(),
            access: Access::Read,
            ai: true,
            input: || object(vec![]),
            handler: finding_summary,
        },
        Op {
            name: "config.show",
            summary: dm_core::text!("環境の設定（base + overlay を重ねた結果。シークレットは伏せる）", "Environment configuration (base + overlay merged; secrets are masked)").get(),
            access: Access::Read,
            ai: true,
            input: || {
                object(vec![schema::project(), string("system", dm_core::text!("システム ID", "System ID").get(), true), string("env", dm_core::text!("環境", "Environments").get(), true)])
            },
            handler: config_show,
        },
        Op {
            name: "diff.env",
            summary: dm_core::text!("環境間の設定の差分（normalized: 環境依存とシークレットを除いた、意図しない差だけ）", "Configuration differences between environments (normalized: only unintended differences, excluding environment-specific values and secrets)").get(),
            access: Access::Read,
            ai: true,
            input: || {
                object(vec![
                    schema::project(),
                    string("system", dm_core::text!("システム ID", "System ID").get(), true),
                    string("from", dm_core::text!("比較元の環境", "Environment to compare from").get(), true),
                    string("to", dm_core::text!("比較先の環境", "Environment to compare to").get(), true),
                    enumeration("view", dm_core::text!("ビュー（既定: normalized）", "View (default: normalized)").get(), &["raw", "normalized"], false),
                ])
            },
            handler: diff_env,
        },
        Op {
            name: "config.check",
            summary: dm_core::text!("設定の検査（must_equal の不一致、シークレットの平文）", "Check configuration (must_equal mismatches, plaintext secrets)").get(),
            access: Access::Read,
            ai: true,
            input: || object(vec![schema::project(), string("system", dm_core::text!("システム ID（省略時は全システム）", "System ID (defaults to all systems)").get(), false)]),
            handler: config_check,
        },
        Op {
            name: "audit.verify",
            summary: dm_core::text!("監査ログのハッシュチェーンを検証する", "Verify the hash chain of the audit log").get(),
            access: Access::Read,
            ai: true,
            input: || object(vec![string("project", dm_core::text!("プロジェクト ID（省略時はワークスペースの監査ログ）", "Project ID (defaults to the workspace audit log)").get(), false)]),
            handler: audit_verify,
        },
    ]
}

// ---------------------------------------------------------------- 共通

pub(crate) fn opt<'a>(input: &'a Value, key: &str) -> Option<&'a str> {
    input.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

pub(crate) fn req<'a>(input: &'a Value, key: &str) -> Result<&'a str> {
    opt(input, key).ok_or_else(|| Error::invalid(dm_core::tr!("{key} を指定してください", "Specify {key}")))
}

pub(crate) fn load(ctx: &Context, input: &Value) -> Result<Project> {
    ctx.ws.load_project(req(input, "project")?)
}

fn target_apps<'a>(project: &'a Project, input: &Value) -> Result<Vec<&'a App>> {
    match opt(input, "system") {
        Some(id) => Ok(vec![project.app(id)?]),
        None => Ok(project.apps.iter().collect()),
    }
}

pub(crate) fn to_value<T: serde::Serialize>(v: &T) -> Value {
    serde_json::to_value(v).unwrap_or(Value::Null)
}

pub(crate) fn git_tool(ctx: &Context) -> dm_exec::Tool {
    dm_git::tool(ctx.ws.tool("git"), &ctx.ws.dir())
}

// ---------------------------------------------------------------- workspace / project

fn workspace_show(ctx: &Context, _: &Value) -> Result<Value> {
    let ws = &ctx.ws;
    let mut tools = serde_json::Map::new();
    for name in [dm_scan::TOOL_NAME, "git"] {
        let t = if name == "git" { git_tool(ctx) } else { dm_scan::tool(ws) };
        let resolved = t.resolve();
        tools.insert(
            name.into(),
            json!({
                "configured": ws.tool(name).is_some(),
                "path": resolved.as_ref().ok().map(|p| p.display().to_string()),
                "error": resolved.as_ref().err().map(|e| e.message.clone()),
                "sha256_pinned": t.sha256.is_some(),
                "timeout_secs": t.timeout.as_secs(),
            }),
        );
    }
    Ok(json!({
        "file": ws.file.display().to_string(),
        "exists": ws.file.is_file(),
        "state_dir": ws.state_dir.display().to_string(),
        "lang": ws.lang(),
        "projects": ws.def.projects.iter().map(|p| p.id.clone()).collect::<Vec<_>>(),
        "tools": tools,
    }))
}

fn project_list(ctx: &Context, _: &Value) -> Result<Value> {
    let list: Vec<Value> = ctx
        .ws
        .def
        .projects
        .iter()
        .map(|entry| match ctx.ws.load_project(&entry.id) {
            Ok(p) => json!({
                "id": entry.id,
                "name": p.def.name,
                "path": p.root.display().to_string(),
                "environments": p.envs.iter().map(|e| e.id.clone()).collect::<Vec<_>>(),
                "systems": p.apps.iter().map(|a| a.id.clone()).collect::<Vec<_>>(),
                "errors": p.issues.iter().filter(|i| i.level == "error").count(),
                "warnings": p.issues.iter().filter(|i| i.level == "warning").count(),
            }),
            Err(e) => json!({
                "id": entry.id,
                "path": ctx.ws.resolve(&entry.path).display().to_string(),
                "load_error": e.message,
            }),
        })
        .collect();
    Ok(Value::Array(list))
}

fn project_show(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    Ok(json!({
        "id": p.id(),
        "name": p.def.name,
        "description": p.def.description,
        "self_approval": p.def.self_approval,
        "root": p.root.display().to_string(),
        "environments": p.envs.iter().map(|e| json!({
            "id": e.id,
            "name": e.def.name,
            "production": e.def.production,
            "approvals": e.def.approvals,
            "publish_roles": e.def.publish_roles,
        })).collect::<Vec<_>>(),
        "forges": p.forges.iter().map(|(id, f)| json!({
            "id": id,
            "kind": f.kind.as_str(),
            "base_url": f.base_url,
            "region": f.region,
            "auth_method": f.auth.get("method").and_then(|m| m.as_str()),
            "capabilities": to_value(&dm_forge::capabilities(f.kind)),
        })).collect::<Vec<_>>(),
        "clouds": p.clouds.iter().map(|(id, c)| json!({ "id": id, "kind": to_value(&c.kind), "description": c.description })).collect::<Vec<_>>(),
        "systems": p.apps.iter().map(|a| json!({
            "id": a.id,
            "name": a.def.name,
            "envs": a.envs,
            "repos": a.def.repos.iter().map(|r| r.id.clone()).collect::<Vec<_>>(),
            "lines": a.lines.iter().map(|l| l.id.clone()).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "registries": p.registries.iter().map(|(id, r)| json!({ "id": id, "url": r.url, "description": r.description })).collect::<Vec<_>>(),
        "channels": p.channels.iter().map(|(id, c)| json!({ "id": id, "kind": to_value(&c.kind), "url": c.url, "description": c.description })).collect::<Vec<_>>(),
        "issues": p.issues,
    }))
}

fn project_validate(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let errors = p.issues.iter().filter(|i| i.level == "error").count();
    Ok(json!({
        "project": p.id(),
        "ok": errors == 0,
        "errors": errors,
        "warnings": p.issues.len() - errors,
        "issues": p.issues,
    }))
}

fn project_init(ctx: &Context, input: &Value) -> Result<Value> {
    let id = req(input, "id")?;
    if !dm_core::id::is_valid_id(id) {
        return Err(Error::invalid(dm_core::tr!(
            "プロジェクト ID {id:?} は使えません（英小文字・数字・-・_）",
            "Project ID {id:?} cannot be used (lowercase letters, digits, -, _)"
        )));
    }
    let register = !input.get("no_register").and_then(Value::as_bool).unwrap_or(false);
    if register && ctx.ws.entry(id).is_ok() {
        return Err(Error::invalid(dm_core::tr!(
            "プロジェクト {id} は既に登録されています",
            "Project {id} is already registered"
        )));
    }
    let path_input = req(input, "path")?;
    let root = ctx.ws.resolve(path_input);
    if root.exists() && root.read_dir().map(|mut d| d.next().is_some()).unwrap_or(true) {
        return Err(Error::invalid(dm_core::tr!("{} は空ではありません", "{} is not empty", root.display())));
    }
    let envs: Vec<String> = opt(input, "environments")
        .unwrap_or("dev,test,stage,prod")
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && s != "none")
        .collect();
    if let Some(bad) = envs.iter().find(|e| !dm_core::id::is_valid_id(e)) {
        return Err(Error::invalid(dm_core::tr!(
            "環境 ID {bad:?} は使えません",
            "Environment ID {bad:?} cannot be used"
        )));
    }
    let toml_str = |s: &str| toml::Value::String(s.to_string()).to_string();
    let write = |rel: &str, text: String| -> Result<()> {
        let p = root.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).map_err(|e| Error::io_at(parent, e))?;
        }
        fs::write(&p, text).map_err(|e| Error::io_at(&p, e))
    };

    let mut project = dm_core::tr!(
        "# プロジェクト定義（docs/design.md 5.1）\nid = {}\n",
        "# Project definition (docs/design.md 5.1)\nid = {}\n",
        toml_str(id)
    );
    if let Some(name) = opt(input, "name") {
        project.push_str(&format!("name = {}\n", toml_str(name)));
    }
    project.push_str(&dm_core::tr!(
        "# 先頭から順に昇格する（環境へ反映しないプロジェクトは空）\nenvironments = [{}]\n",
        "# Promoted from top to bottom (empty for projects that do not publish to environments)\nenvironments = [{}]\n",
        envs.iter().map(|e| toml_str(e)).collect::<Vec<_>>().join(", ")
    ));
    write("project.toml", project)?;
    let last = envs.last().cloned().unwrap_or_default();
    for e in &envs {
        let text = if *e == last {
            dm_core::text!("# 本番環境。publish には人の承認が必要\nproduction = true\napprovals = 2\npublish_roles = [\"publisher-prod\"]\n", "# Production environment. publish requires human approval\nproduction = true\napprovals = 2\npublish_roles = [\"publisher-prod\"]\n").get().to_string()
        } else {
            "production = false\napprovals = 0\npublish_roles = [\"publisher-nonprod\"]\n".to_string()
        };
        write(&format!("envs/{e}.toml"), text)?;
    }
    write(
        "forges/README.md",
        dm_core::text!("# git ホスティング接続\n\n`<forge-id>.toml` を置く。例:\n\n```toml\nkind = \"azure-devops\"   # github | gitlab | azure-devops | codecommit | bitbucket | gitea | generic\nbase_url = \"https://dev.azure.com/example-org\"\nauth = { method = \"entra\" }\n```\n", "# Git hosting connections\n\nPut `<forge-id>.toml` here. Example:\n\n```toml\nkind = \"azure-devops\"   # github | gitlab | azure-devops | codecommit | bitbucket | gitea | generic\nbase_url = \"https://dev.azure.com/example-org\"\nauth = { method = \"entra\" }\n```\n").get().into(),
    )?;
    write(
        "systems/README.md",
        dm_core::text!("# システム（管理の単位）

- `<system>/system.toml` … ソース管理の連携（`[[source]]`）、系列（`[[line]]`）、成果物
- `<system>/deploy/<env>.toml` … 環境ごとのデプロイ管理の連携（`[git]`、`[image]`）
- `<system>/config/base/`、`<system>/config/overlays/<env>/`、`<system>/config.schema.toml` … 環境ごとの設定
", "# Systems (units of management)\n\n- `<system>/system.toml` … source control links (`[[source]]`), lines (`[[line]]`), artifacts\n- `<system>/deploy/<env>.toml` … per-environment deployment links (`[git]`, `[image]`)\n- `<system>/config/base/`, `<system>/config/overlays/<env>/`, `<system>/config.schema.toml` … per-environment configuration\n").get()
        .into(),
    )?;
    write(
        "roles.toml",
        dm_core::text!("# ロールの割り当て（P1 で使う）。docs/design.md 9.2\n# [[assign]]\n# principal = \"user:alice@example.com\"\n# roles = [\"approver\"]\n", "# Role assignments (used in P1). docs/design.md 9.2\n# [[assign]]\n# principal = \"user:alice@example.com\"\n# roles = [\"approver\"]\n").get().into(),
    )?;

    // 管理リポジトリは git にする（変更・承認・台帳をコミットで記録するため）。最初のコミットまで行う
    let tool = git_tool(ctx);
    let mut git = json!({ "git": dm_git::is_work_tree(&tool, &root) });
    if !dm_git::is_work_tree(&tool, &root) {
        let init = dm_git::git(&tool, Some(&root), &["init", "-q"])
            .and_then(|_| dm_git::git(&tool, Some(&root), &["add", "-A"]))
            .and_then(|_| {
                dm_git::git(
                    &tool,
                    Some(&root),
                    &["commit", "-q", "-m", &dm_core::tr!("dm: プロジェクト {id} を作成", "dm: create project {id}")],
                )
            })
            .and_then(|_| dm_git::head(&tool, &root));
        git = match init {
            Ok(h) => json!({ "git": true, "initialized": true, "commit": h.commit }),
            // git の利用者の設定（user.email など）が無いときは、初期化だけして続ける
            Err(e) => {
                json!({ "git": dm_git::is_work_tree(&tool, &root), "initialized": true, "commit": null, "error": e.message })
            }
        };
    }

    if register {
        append_project(ctx, id, &root)?;
    }
    let registered = register;
    Ok(json!({
        "project": id,
        "path": root.display().to_string(),
        "environments": envs,
        "registered": registered,
        "workspace": ctx.ws.file.display().to_string(),
        "management": git,
    }))
}

/// workspace.toml の末尾に `[[project]]` を足す（ほかの内容とコメントはそのまま）。
fn append_project(ctx: &Context, id: &str, root: &std::path::Path) -> Result<()> {
    let toml_str = |s: &str| toml::Value::String(s.to_string()).to_string();
    let mut text = if ctx.ws.file.is_file() {
        fs::read_to_string(&ctx.ws.file).map_err(|e| Error::io_at(&ctx.ws.file, e))?
    } else {
        String::new()
    };
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(&format!(
        "\n[[project]]\nid = {}\npath = {}\n",
        toml_str(id),
        toml_str(&root.to_string_lossy().replace('\\', "/"))
    ));
    if let Some(parent) = ctx.ws.file.parent() {
        fs::create_dir_all(parent).map_err(|e| Error::io_at(parent, e))?;
    }
    fs::write(&ctx.ws.file, text).map_err(|e| Error::io_at(&ctx.ws.file, e))
}

/// 既にある管理リポジトリを登録する。読むのは手元のファイルと git だけ（リモートには接続しない）
fn project_register(ctx: &Context, input: &Value) -> Result<Value> {
    let path_input = req(input, "path")?;
    let root = ctx.ws.resolve(path_input);
    if !root.join("project.toml").is_file() {
        return Err(Error::invalid(dm_core::tr!(
            "{} に project.toml がありません（管理リポジトリを clone した場所を指定してください）",
            "{} has no project.toml (specify where the management repository was cloned)",
            root.display()
        )));
    }
    let p = Project::load(&root)?;
    let id = p.id().to_string();
    if let Some(want) = opt(input, "id")
        && want != id
    {
        return Err(Error::invalid(dm_core::tr!(
            "指定した ID {want} と project.toml の id {id} が違います",
            "The given ID {want} differs from the id {id} in project.toml"
        )));
    }
    if !dm_core::id::is_valid_id(&id) {
        return Err(Error::invalid(dm_core::tr!(
            "プロジェクト ID {id:?} は使えません（英小文字・数字・-・_）",
            "Project ID {id:?} cannot be used (lowercase letters, digits, -, _)"
        )));
    }
    if ctx.ws.entry(&id).is_ok() {
        return Err(Error::invalid(dm_core::tr!(
            "プロジェクト {id} は既に登録されています",
            "Project {id} is already registered"
        )));
    }
    for e in &ctx.ws.def.projects {
        let other = ctx.ws.resolve(&e.path);
        if fs::canonicalize(&other).ok().map(dm_core::project::strip_verbatim).as_deref() == Some(p.root.as_path()) {
            return Err(Error::invalid(dm_core::tr!(
                "{} は既にプロジェクト {} として登録されています",
                "{} is already registered as project {}",
                p.root.display(),
                e.id
            )));
        }
    }
    let tool = git_tool(ctx);
    let is_git = dm_git::is_work_tree(&tool, &p.root);
    let management = if is_git {
        let head = dm_git::head(&tool, &p.root).ok();
        let origin = dm_git::git(&tool, Some(&p.root), &["remote", "get-url", "origin"])
            .ok()
            .map(|u| dm_forge::redact_url(u.trim()));
        json!({ "git": true, "branch": head.as_ref().and_then(|h| h.branch.clone()),
                "commit": head.map(|h| h.commit), "origin": origin })
    } else {
        json!({ "git": false })
    };
    append_project(ctx, &id, &p.root)?;
    let errors = p.issues.iter().filter(|i| i.level == "error").count();
    Ok(json!({
        "project": id,
        "name": p.def.name,
        "path": p.root.display().to_string(),
        "registered": true,
        "workspace": ctx.ws.file.display().to_string(),
        "management": management,
        "systems": p.apps.len(),
        "errors": errors,
        "warnings": p.issues.len() - errors,
    }))
}

// ---------------------------------------------------------------- app / env

fn app_list(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    Ok(Value::Array(
        p.apps
            .iter()
            .map(|a| {
                json!({
                    "id": a.id,
                    "name": a.def.name,
                    "description": a.def.description,
                    "envs": a.envs,
                    "repos": a.def.repos.iter().map(|r| json!({ "id": r.id, "role": to_value(&r.role), "remotes": r.remotes.len() })).collect::<Vec<_>>(),
                })
            })
            .collect(),
    ))
}

pub(crate) fn deploy_json(a: &App, env: &str) -> Value {
    match a.deploys.get(env) {
        None => {
            json!({ "env": env, "configured": false, "target": null, "overlay": env, "overlay_exists": a.config_overlay_dir(env).is_dir() })
        }
        Some(d) => json!({
            "env": env,
            "configured": true,
            "description": d.description,
            "line": d.line,
            "git": d.git.as_ref().map(to_value),
            "target": d.target.as_ref().map(to_value),
            "image": d.image.as_ref().map(to_value),
            "overlay": d.overlay.clone().unwrap_or_else(|| env.to_string()),
            "overlay_exists": a.config_overlay_dir(env).is_dir(),
        }),
    }
}

fn app_show(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let a = p.app(req(input, "system")?)?;
    let prefix = format!("systems/{}", a.id);
    Ok(json!({
        "id": a.id,
        "name": a.def.name,
        "description": a.def.description,
        "envs": a.envs,
        "repos": to_value(&a.def.repos),
        "images": to_value(&a.def.images),
        "lines": a.lines.iter().map(|l| line_json(a, l)).collect::<Vec<_>>(),
        "deployments": a.envs.iter().map(|e| deploy_json(a, e)).collect::<Vec<_>>(),
        "config_keys": to_value(&a.schema.keys),
        "issues": p.issues.iter().filter(|i| i.location.starts_with(&prefix)).collect::<Vec<_>>(),
    }))
}

pub(crate) fn line_json(a: &App, l: &dm_core::model::LineDef) -> Value {
    json!({
        "system": a.id,
        "id": l.id,
        "name": l.name,
        "description": l.description,
        "repo": l.repo,
        "branch": a.line_branch(l),
        // 設定に書いた値（画面の編集で使う。branch は省略時の既定を含めた値）
        "branch_set": l.branch,
        "jdk": l.update.as_ref().and_then(|u| u.jdk),
        // 更新の提案でビルドに使う JDK（系列に無ければソースの設定）
        "build_jdk": l.update.as_ref().and_then(|u| u.jdk).or_else(|| a.repo(&l.repo).and_then(|r| r.update.jdk)),
        "status": to_value(&l.status),
        "versions": l.versions,
        "release_tag": l.release_tag,
        "updater": l.updater.as_ref().or_else(|| a.repo(&l.repo).and_then(|r| r.updater.as_ref())),
        "upstream": to_value(&l.upstream),
        "artifacts": to_value(&l.artifacts),
        "envs": a.envs.iter().filter(|e| {
            a.deploys.get(*e).is_some_and(|d| d.line.as_deref() == Some(l.id.as_str()) || (d.line.is_none() && a.lines.len() == 1))
        }).collect::<Vec<_>>(),
        "implicit": a.def.lines.is_empty(),
    })
}

fn line_list(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let only = opt(input, "system");
    if let Some(id) = only {
        p.app(id)?;
    }
    Ok(Value::Array(
        p.apps
            .iter()
            .filter(|a| only.is_none_or(|id| a.id == id))
            .flat_map(|a| a.lines.iter().map(move |l| line_json(a, l)))
            .collect(),
    ))
}

fn env_list(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let app = opt(input, "system").map(|id| p.app(id)).transpose()?;
    Ok(Value::Array(
        p.envs
            .iter()
            .filter(|e| app.is_none_or(|a| a.envs.contains(&e.id)))
            .map(|e| {
                let mut v = json!({
                    "id": e.id,
                    "name": e.def.name,
                    "production": e.def.production,
                    "approvals": e.def.approvals,
                    "publish_roles": e.def.publish_roles,
                });
                if let Some(a) = app {
                    v["deployment"] = deploy_json(a, &e.id);
                }
                v
            })
            .collect(),
    ))
}

// ---------------------------------------------------------------- repo

pub(crate) fn remote_specs(p: &Project, repo: &dm_core::model::RepoDef) -> Result<Vec<dm_git::RemoteSpec>> {
    let any_primary = repo.remotes.iter().any(|r| r.primary);
    repo.remotes
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let forge = p.forges.get(&r.forge).ok_or_else(|| {
                Error::invalid(dm_core::tr!(
                    "Forge 接続 {} がありません",
                    "Forge connection {} does not exist",
                    r.forge
                ))
            })?;
            Ok(dm_git::RemoteSpec {
                name: r.name.clone(),
                url: dm_forge::remote_def_url(forge, r, &p.root)?,
                primary: r.primary || (!any_primary && i == 0),
            })
        })
        .collect()
}

fn repo_list(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let tool = git_tool(ctx);
    let mut out = Vec::new();
    for a in target_apps(&p, input)? {
        for r in &a.def.repos {
            let checkout = ctx.ws.checkout(p.id(), &a.id, &r.id)?;
            let is_git = dm_git::is_work_tree(&tool, &checkout.path);
            let head = if is_git { dm_git::head(&tool, &checkout.path).ok() } else { None };
            let any_primary = r.remotes.iter().any(|x| x.primary);
            let remotes: Vec<Value> = r
                .remotes
                .iter()
                .enumerate()
                .map(|(i, rm)| {
                    let forge = p.forges.get(&rm.forge);
                    json!({
                        "name": rm.name,
                        "forge": rm.forge,
                        "kind": forge.map(|f| f.kind.as_str()),
                        "url": forge.and_then(|f| dm_forge::remote_def_url(f, rm, &p.root).ok()).map(|u| dm_forge::redact_url(&u)),
                        "primary": rm.primary || (!any_primary && i == 0),
                        "capabilities": forge.map(|f| to_value(&dm_forge::capabilities(f.kind))),
                    })
                })
                .collect();
            out.push(json!({
                "system": a.id,
                "repo": r.id,
                "role": to_value(&r.role),
                "branch": r.branch,
                "updater": r.updater,
                "checkout": {
                    "path": checkout.path.display().to_string(),
                    "managed": checkout.managed,
                    "exists": checkout.path.is_dir(),
                    "is_git": is_git,
                },
                "head": head,
                "remotes": remotes,
            }));
        }
    }
    Ok(Value::Array(out))
}

fn repo_sync(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let only_repo = opt(input, "repo");
    if only_repo.is_some() && opt(input, "system").is_none() {
        return Err(Error::invalid(
            dm_core::text!("repo を指定するときは app も指定してください", "When specifying repo, also specify app")
                .get(),
        ));
    }
    let tool = git_tool(ctx);
    let mut out = Vec::new();
    for a in target_apps(&p, input)? {
        for r in a.def.repos.iter().filter(|r| only_repo.is_none_or(|id| id == r.id)) {
            let checkout = ctx.ws.checkout(p.id(), &a.id, &r.id)?;
            let mut v = json!({ "system": a.id, "repo": r.id, "path": checkout.path.display().to_string() });
            if !checkout.managed {
                v["action"] = json!("skipped");
                v["message"] = json!(
                    dm_core::text!(
                        "local_repos で指定した作業コピーは変更しません",
                        "Working copies given in local_repos are not changed"
                    )
                    .get()
                );
            } else if r.remotes.is_empty() {
                v["action"] = json!("skipped");
                v["message"] = json!(dm_core::text!("リモートがありません", "There is no remote").get());
            } else {
                match remote_specs(&p, r)
                    .and_then(|specs| dm_git::sync_managed(&tool, &checkout.path, &specs, r.branch.as_deref()))
                {
                    Ok(res) => {
                        v["action"] = json!(res.action);
                        v["head"] = to_value(&res.head);
                        v["warnings"] = json!(res.warnings);
                    }
                    Err(e) => {
                        v["action"] = json!("failed");
                        v["message"] = json!(e.message);
                    }
                }
            }
            out.push(v);
        }
    }
    if let Some(id) = only_repo
        && out.is_empty()
    {
        return Err(Error::not_found(dm_core::tr!("リポジトリ {id} はありません", "Repository {id} does not exist")));
    }
    Ok(Value::Array(out))
}

fn repo_log(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let a = p.app(req(input, "system")?)?;
    let repo_id = req(input, "repo")?;
    a.repo(repo_id).ok_or_else(|| {
        Error::not_found(dm_core::tr!(
            "システム {} にリポジトリ {repo_id} はありません",
            "System {} has no repository {repo_id}",
            a.id
        ))
    })?;
    let checkout = ctx.ws.checkout(p.id(), &a.id, repo_id)?;
    let tool = git_tool(ctx);
    if !dm_git::is_work_tree(&tool, &checkout.path) {
        return Err(Error::not_found(dm_core::tr!(
            "{} は git の作業コピーではありません（`dm repo sync` を実行してください）",
            "{} is not a git working copy (run `dm repo sync`)",
            checkout.path.display()
        )));
    }
    let limit = input.get("limit").and_then(Value::as_u64).unwrap_or(20) as u32;
    Ok(to_value(&dm_git::log(&tool, &checkout.path, opt(input, "rev"), limit)?))
}

// ---------------------------------------------------------------- scan / finding

fn count_by<F: Fn(&Finding) -> &'static str>(findings: &[Finding], f: F) -> BTreeMap<&'static str, usize> {
    let mut m = BTreeMap::new();
    for x in findings {
        *m.entry(f(x)).or_insert(0) += 1;
    }
    m
}

fn scan_run(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let mut out = Vec::new();
    for a in target_apps(&p, input)? {
        let s = dm_scan::scan_app(&ctx.ws, &p, a)?;
        let vex = Vex::load(a)?;
        out.push(json!({
            "system": a.id,
            "scanned_at": s.scanned_at,
            "tool": s.tool,
            "tool_verified": s.tool_verified,
            "findings": s.findings.len(),
            "by_kind": count_by(&s.findings, |f| f.kind.as_str()),
            "by_severity": count_by(&s.findings, |f| f.severity.as_str()),
            "resolved_by_vex": s.findings.iter().filter(|f| vex.resolves(f)).count(),
            "repos": to_value(&s.repos),
        }));
    }
    Ok(Value::Array(out))
}

/// Finding に当てはまる VEX の判断（画面に出す形）
fn vex_json(s: Option<&dm_scan::vex::Statement>) -> Value {
    s.map_or(Value::Null, |s| {
        json!({
            "status": s.status,
            "resolves": s.resolves(),
            "justification": s.justification,
            "statement": s.statement,
            "timestamp": s.timestamp,
            "line": s.line,
            "component": s.component,
            "file": s.file,
        })
    })
}

fn finding_brief(f: &Finding, vex: Option<&dm_scan::vex::Statement>) -> Value {
    json!({
        "id": f.id,
        "system": f.app,
        "repo": f.repo,
        "line": f.line,
        "source": f.source,
        "kind": f.kind,
        "severity": f.severity,
        "priority": f.priority,
        "title": f.title,
        "component": f.component.display_name(),
        "version": f.component.version,
        "scope": f.component.scope,
        "optional": f.component.optional,
        "shipped": f.component.shipped(),
        "kev": f.vulnerability.as_ref().map(|v| v.kev),
        "epss": f.vulnerability.as_ref().and_then(|v| v.epss),
        "fix": f.fix.as_ref().and_then(|x| x.in_series.clone().or(x.in_major.clone()).or(x.minimum.clone())).or(f.latest.clone()),
        "component_id": dm_scan::vex::component_id(&f.component),
        "vulnerability": f.vulnerability.as_ref().map(|v| v.cve().unwrap_or(&v.id).to_string()),
        "vex": vex_json(vex),
    })
}

fn finding_list(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let kind = opt(input, "kind").and_then(FindingKind::parse);
    let min = opt(input, "min_severity").and_then(Severity::parse);
    let limit = input.get("limit").and_then(Value::as_u64).unwrap_or(100) as usize;
    let mut scanned = Vec::new();
    let mut not_scanned = Vec::new();
    let mut all: Vec<Finding> = Vec::new();
    let mut vex: BTreeMap<String, Vex> = BTreeMap::new();
    for a in target_apps(&p, input)? {
        match dm_scan::load_app_scan(&ctx.ws, p.id(), &a.id)? {
            None => not_scanned.push(a.id.clone()),
            Some(s) => {
                let errors: Vec<String> = s
                    .repos
                    .iter()
                    .flat_map(|r| {
                        r.error.iter().map(move |e| format!("{}: {e}", r.repo)).chain(
                            r.inputs
                                .iter()
                                .filter_map(move |i| i.error.as_ref().map(|e| format!("{}/{}: {e}", r.repo, i.source))),
                        )
                    })
                    .collect();
                scanned.push(json!({ "system": a.id, "scanned_at": s.scanned_at, "tool": s.tool, "errors": errors }));
                all.extend(s.findings);
                vex.insert(a.id.clone(), Vex::load(a)?);
            }
        }
    }
    let line = opt(input, "line");
    let only = opt(input, "severity").and_then(Severity::parse);
    all.retain(|f| kind.is_none_or(|k| f.kind == k) && line.is_none_or(|l| f.line.as_deref() == Some(l)));
    // 成果物に入らない依存の件数（絞り込みの前。画面で「n 件を除いています」と出す）
    let not_shipped = all.iter().filter(|f| !f.component.shipped()).count();
    if input.get("shipped_only").and_then(Value::as_bool).unwrap_or(false) {
        all.retain(|f| f.component.shipped());
    }
    let decide = |f: &Finding| vex.get(&f.app).and_then(|v| v.decide(f));
    // VEX で対応不要とした件数（成果物の絞り込みの後。画面で「n 件を除いています」と出す）
    let vex_resolved = all.iter().filter(|f| decide(f).is_some_and(|s| s.resolves())).count();
    if input.get("hide_vex_resolved").and_then(Value::as_bool).unwrap_or(false) {
        all.retain(|f| !decide(f).is_some_and(|s| s.resolves()));
    }
    // 深刻度ごとの件数（深刻度の絞り込みの前。画面の絞り込みの数に使う）
    let mut counts = serde_json::Map::new();
    for f in &all {
        let e = counts.entry(f.severity.as_str()).or_insert(json!(0));
        *e = json!(e.as_u64().unwrap_or(0) + 1);
    }
    all.retain(|f| min.is_none_or(|m| f.severity >= m) && only.is_none_or(|o| f.severity == o));
    all.sort_by(|a, b| a.priority.cmp(&b.priority).then_with(|| a.app.cmp(&b.app)).then_with(|| a.title.cmp(&b.title)));
    let total = all.len();
    Ok(json!({
        "project": p.id(),
        "scanned": scanned,
        "not_scanned": not_scanned,
        "total": total,
        "shown": total.min(limit),
        "counts": counts,
        "not_shipped": not_shipped,
        "vex_resolved": vex_resolved,
        "findings": all.iter().take(limit).map(|f| finding_brief(f, decide(f))).collect::<Vec<_>>(),
    }))
}

fn finding_show(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let id = req(input, "id")?;
    for a in &p.apps {
        if let Some(s) = dm_scan::load_app_scan(&ctx.ws, p.id(), &a.id)?
            && let Some(f) = s.findings.into_iter().find(|f| f.id == id)
        {
            let vex = Vex::load(a)?;
            let mut v = to_value(&f);
            v["vex"] = vex_json(vex.decide(&f));
            v["component_id"] = dm_scan::vex::component_id(&f.component).into();
            return Ok(v);
        }
    }
    Err(Error::not_found(dm_core::tr!(
        "Finding {id} はありません（scan.run の結果にありません）",
        "There is no finding {id} (not in the results of scan.run)"
    )))
}

fn finding_summary(ctx: &Context, _: &Value) -> Result<Value> {
    let mut out = Vec::new();
    for entry in &ctx.ws.def.projects {
        let p = match ctx.ws.load_project(&entry.id) {
            Ok(p) => p,
            Err(e) => {
                out.push(json!({ "project": entry.id, "load_error": e.message }));
                continue;
            }
        };
        let mut apps = Vec::new();
        for a in &p.apps {
            match dm_scan::load_app_scan(&ctx.ws, p.id(), &a.id)? {
                None => apps.push(json!({ "system": a.id, "scanned_at": null })),
                Some(s) => {
                    // 集計なので、VEX を読めないときは判断なしとして数える（finding.list ではエラーにする）
                    let vex = Vex::load(a).unwrap_or_default();
                    let top = s.findings.first().map(|f| f.title.clone());
                    apps.push(json!({
                        "system": a.id,
                        "scanned_at": s.scanned_at,
                        "findings": s.findings.len(),
                        "not_shipped": s.findings.iter().filter(|f| !f.component.shipped()).count(),
                        "vex_resolved": s.findings.iter().filter(|f| vex.resolves(f)).count(),
                        "by_kind": count_by(&s.findings, |f| f.kind.as_str()),
                        "by_severity": count_by(&s.findings, |f| f.severity.as_str()),
                        "kev": s.findings.iter().filter(|f| f.vulnerability.as_ref().is_some_and(|v| v.kev)).count(),
                        "top": top,
                    }))
                }
            }
        }
        out.push(json!({ "project": p.id(), "systems": apps }));
    }
    Ok(Value::Array(out))
}

// ---------------------------------------------------------------- config

fn config_show(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let a = p.app(req(input, "system")?)?;
    let env = req(input, "env")?;
    p.env(env)?;
    let (entries, warnings) = dm_config::show(a, env)?;
    Ok(json!({ "system": a.id, "env": env, "entries": entries, "warnings": warnings }))
}

fn diff_env(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let a = p.app(req(input, "system")?)?;
    let view =
        dm_config::View::parse(opt(input, "view").unwrap_or("normalized")).unwrap_or(dm_config::View::Normalized);
    Ok(to_value(&dm_config::diff(a, req(input, "from")?, req(input, "to")?, view)?))
}

fn config_check(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;
    let mut out = Vec::new();
    for a in target_apps(&p, input)? {
        out.push(json!({ "system": a.id, "issues": dm_config::check(a)? }));
    }
    Ok(Value::Array(out))
}

// ---------------------------------------------------------------- audit

fn audit_verify(ctx: &Context, input: &Value) -> Result<Value> {
    let path = match opt(input, "project") {
        Some(p) => {
            ctx.ws.entry(p)?;
            ctx.ws.project_state_dir(p).join("audit.jsonl")
        }
        None => ctx.ws.state_dir.join("audit.jsonl"),
    };
    let records = dm_core::audit::verify(&path)?;
    Ok(json!({ "path": path.display().to_string(), "ok": true, "records": records }))
}
