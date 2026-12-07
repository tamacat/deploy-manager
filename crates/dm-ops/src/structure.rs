//! 管理の枠組み（プロジェクト → システム → リポジトリ・系列・成果物、環境、接続、ロール）を
//! 1 つにまとめて返す。人が「何が設定されていて、何が足りないか」を見るための読み取りの操作。

use crate::ops::{deploy_json, git_tool, line_json, load, remote_specs, to_value};
use crate::schema::{self, object};
use crate::{Access, Context, Op};
use dm_core::Result;
use dm_core::model::{ArtifactKind, RepoRole};
use dm_core::project::{App, Issue, Project};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;

pub fn all() -> Vec<Op> {
    vec![Op {
        name: "project.structure",
        summary: dm_core::text!("管理の枠組み（システム・リポジトリ・系列・成果物・環境・接続・ロール）と、設定の進み具合・誤りをまとめて表示する", "Show the management framework (systems, repositories, lines, artifacts, environments, connections, roles) together with setup progress and errors").get(),
        access: Access::Read,
        ai: true,
        input: || object(vec![schema::project()]),
        handler: project_structure,
    }]
}

fn issues_at<'a>(issues: &'a [Issue], prefix: &str) -> Vec<&'a Issue> {
    issues.iter().filter(|i| i.location == prefix || i.location.starts_with(&format!("{prefix}/"))).collect()
}

/// 管理リポジトリの git の状態。親のリポジトリの中にあるだけなら、そのことを示す。
fn management(ctx: &Context, p: &Project) -> Value {
    let tool = git_tool(ctx);
    if !dm_git::is_work_tree(&tool, &p.root) {
        return json!({ "git": false });
    }
    let top = dm_git::git(&tool, Some(&p.root), &["rev-parse", "--show-toplevel"]).map(|s| s.trim().to_string()).ok();
    let canon = |x: &Path| std::fs::canonicalize(x).ok();
    let own = top.as_deref().is_some_and(|t| canon(Path::new(t)) == canon(&p.root));
    let head = dm_git::head(&tool, &p.root).ok();
    json!({
        "git": true,
        "own_repository": own,
        "toplevel": top,
        "branch": head.as_ref().and_then(|h| h.branch.clone()),
        "commit": head.as_ref().map(|h| h.commit.clone()),
        "date": head.as_ref().map(|h| h.date.clone()),
        "subject": head.as_ref().map(|h| h.subject.clone()),
        "upstream": head.as_ref().and_then(|h| h.upstream.clone()),
        "changes": head.as_ref().map(|h| h.changes),
        "remotes": dm_git::remotes(&tool, &p.root).map(|r| to_value(&r)).unwrap_or(json!([])),
    })
}

fn repo_json(ctx: &Context, p: &Project, a: &App, r: &dm_core::model::RepoDef) -> Value {
    let tool = git_tool(ctx);
    let urls: BTreeMap<String, String> = match remote_specs(p, r) {
        Ok(specs) => specs.into_iter().map(|s| (s.name, s.url)).collect(),
        Err(_) => BTreeMap::new(),
    };
    let checkout = ctx.ws.checkout(p.id(), &a.id, &r.id).ok();
    let cloned = checkout.as_ref().is_some_and(|c| dm_git::is_work_tree(&tool, &c.path));
    json!({
        "id": r.id,
        "branch": r.branch,
        "updater": r.updater,
        "update": to_value(&r.update),
        "scan_exclude": r.scan_exclude,
        "go_target": r.go_target,
        "go_packages": r.go_packages,
        "go_tags": r.go_tags,
        "remotes": r.remotes.iter().map(|m| json!({
            "name": m.name,
            "forge": m.forge,
            "forge_kind": p.forges.get(&m.forge).map(|f| f.kind.as_str()),
            "path": m.path,
            "url": urls.get(&m.name),
            // 設定に書いた URL（無ければ接続とパスから作る）
            "url_set": m.url,
            "primary": m.primary,
        })).collect::<Vec<_>>(),
        "lines": a.lines.iter().filter(|l| l.repo == r.id).map(|l| l.id.clone()).collect::<Vec<_>>(),
        "checkout": checkout.map(|c| json!({ "path": c.path.display().to_string(), "managed": c.managed, "cloned": cloned })),
    })
}

/// 設定の進み具合。`state` は done / todo / skipped / optional。
fn setup(ctx: &Context, p: &Project) -> Vec<Value> {
    let tool = git_tool(ctx);
    let cloned = p
        .apps
        .iter()
        .flat_map(|a| a.def.repos.iter().map(move |r| (a, r)))
        .filter(|(a, r)| ctx.ws.checkout(p.id(), &a.id, &r.id).is_ok_and(|c| dm_git::is_work_tree(&tool, &c.path)))
        .count();
    let repos: usize = p.apps.iter().map(|a| a.def.repos.len()).sum();
    let apps_without_repo: Vec<&str> = p
        .apps
        .iter()
        .filter(|a| !a.def.repos.iter().any(|r| r.role == RepoRole::Source))
        .map(|a| a.id.as_str())
        .collect();
    let sources: usize = p.apps.iter().map(|a| a.def.repos.iter().filter(|r| r.role == RepoRole::Source).count()).sum();
    let explicit_lines: usize = p.apps.iter().map(|a| a.def.lines.len()).sum();
    let artifacts: usize = p.apps.iter().flat_map(|a| &a.lines).map(|l| l.artifacts.len()).sum();
    let uses_envs = !p.envs.is_empty();
    let deploys_missing: Vec<String> = p
        .apps
        .iter()
        .flat_map(|a| a.envs.iter().filter(|e| !a.deploys.contains_key(*e)).map(move |e| format!("{}/{e}", a.id)))
        .collect();
    let errors = p.issues.iter().filter(|i| i.level == "error").count();
    let step = |id: &str, label: &str, state: &str, detail: String| json!({ "id": id, "label": label, "state": state, "detail": detail });
    vec![
        step(
            "project",
            dm_core::text!("プロジェクト", "Project").get(),
            if errors == 0 { "done" } else { "todo" },
            if errors == 0 {
                dm_core::text!("設定の誤りはありません", "No configuration errors").get().into()
            } else {
                dm_core::tr!("設定の誤りが {errors} 件あります", "There are {errors} configuration errors")
            },
        ),
        step(
            "forges",
            dm_core::text!("git ホスティングとの接続", "Git hosting connections").get(),
            if p.forges.is_empty() { "todo" } else { "done" },
            dm_core::tr!("{} 件", "{}", p.forges.len()),
        ),
        step(
            "systems",
            dm_core::text!("システム", "System").get(),
            if p.apps.is_empty() { "todo" } else { "done" },
            dm_core::tr!("{} 件", "{}", p.apps.len()),
        ),
        step(
            "repos",
            dm_core::text!("リポジトリの連携", "Repository links").get(),
            if repos == 0 || !apps_without_repo.is_empty() { "todo" } else { "done" },
            if apps_without_repo.is_empty() {
                dm_core::tr!(
                    "ソース管理 {sources} 件・デプロイ管理 {} 件。手元に取得済み {cloned} / {repos}{}",
                    "Source control {sources}, deployment {}. Cloned locally {cloned} / {repos}{}",
                    repos - sources,
                    if cloned < repos {
                        dm_core::text!(
                            "（未取得のものは、つながるか確かめていません）",
                            " (connectivity of those not cloned has not been checked)"
                        )
                        .get()
                    } else {
                        ""
                    }
                )
            } else {
                dm_core::tr!(
                    "ソース管理のリポジトリが無いシステム: {}",
                    "Systems without a source repository: {}",
                    apps_without_repo.join(", ")
                )
            },
        ),
        step(
            "environments",
            dm_core::text!("環境", "Environments").get(),
            if !uses_envs {
                "skipped"
            } else if deploys_missing.is_empty() {
                "done"
            } else {
                "todo"
            },
            if !uses_envs {
                dm_core::text!(
                    "環境へ反映しないプロジェクト（観測と更新の提案だけ）",
                    "A project that does not publish to environments (observation and update proposals only)"
                )
                .get()
                .into()
            } else if deploys_missing.is_empty() {
                dm_core::tr!("{} 件、反映先はすべて設定済み", "{}, all publish targets configured", p.envs.len())
            } else {
                dm_core::tr!("反映先が無い: {}", "No publish target: {}", deploys_missing.join(", "))
            },
        ),
        step(
            "lines",
            dm_core::text!("系列（ブランチ・版）", "Lines (branches and versions)").get(),
            if explicit_lines > 0 { "done" } else { "optional" },
            if explicit_lines > 0 {
                dm_core::tr!("{explicit_lines} 件", "{explicit_lines}")
            } else {
                dm_core::text!(
                    "未設定（リポジトリの既定のブランチを 1 つの系列として扱う）",
                    "Not set (each repository's default branch is treated as one line)"
                )
                .get()
                .into()
            },
        ),
        step(
            "artifacts",
            dm_core::text!("成果物（Maven・イメージ）", "Artifacts (Maven, images)").get(),
            if artifacts > 0 { "done" } else { "optional" },
            if artifacts > 0 {
                dm_core::tr!("{artifacts} 件", "{artifacts}")
            } else {
                dm_core::text!("未設定（成果物は観測しない）", "Not set (artifacts are not observed)").get().into()
            },
        ),
        step(
            "roles",
            dm_core::text!("ロール", "Roles").get(),
            if p.roles.assign.is_empty() { "optional" } else { "done" },
            if p.roles.assign.is_empty() {
                dm_core::text!("未設定（ロールによる制限をしない）", "Not set (no restriction by role)").get().into()
            } else {
                dm_core::tr!("割り当て {} 件", "{} assignments", p.roles.assign.len())
            },
        ),
    ]
}

fn project_structure(ctx: &Context, input: &Value) -> Result<Value> {
    let p = load(ctx, input)?;

    // 接続を使っている所
    let mut forge_used: BTreeMap<&str, Vec<Value>> = BTreeMap::new();
    let mut registry_used: BTreeMap<&str, Vec<Value>> = BTreeMap::new();
    let mut channel_used: BTreeMap<&str, Vec<Value>> = BTreeMap::new();
    for a in &p.apps {
        for r in &a.def.repos {
            for m in &r.remotes {
                forge_used.entry(&m.forge).or_default().push(json!({ "system": a.id, "repo": r.id, "remote": m.name }));
            }
        }
        for l in &a.lines {
            for art in &l.artifacts {
                let at = json!({ "system": a.id, "line": l.id, "artifact": art.id });
                match art.kind {
                    ArtifactKind::Maven => {
                        if let Some(c) = &art.channel {
                            channel_used.entry(c).or_default().push(at);
                        }
                    }
                    _ => {
                        if let Some(r) = &art.registry {
                            registry_used.entry(r).or_default().push(at);
                        }
                    }
                }
            }
        }
        for img in &a.def.images {
            registry_used.entry(&img.registry).or_default().push(json!({ "system": a.id, "image": img.id }));
        }
    }
    let cloud_of = |auth: &toml::Table| auth.get("cloud").and_then(|c| c.as_str()).map(str::to_string);

    let apps: Vec<Value> = p
        .apps
        .iter()
        .map(|a| {
            json!({
                "id": a.id,
                "name": a.def.name,
                "description": a.def.description,
                "dir": a.dir.display().to_string(),
                "envs": a.envs,
                // ソース管理（system.toml の [[source]]）と、デプロイ管理（deploy/<env>.toml の [git]）で
                // 連携するリポジトリ。後者はソースと別のリポジトリへ反映するときだけ現れる
                "sources": a.def.repos.iter().filter(|r| r.role == RepoRole::Source).map(|r| repo_json(ctx, &p, a, r)).collect::<Vec<_>>(),
                "deploy_repos": a.def.repos.iter().filter(|r| r.role == RepoRole::Deploy).map(|r| repo_json(ctx, &p, a, r)).collect::<Vec<_>>(),
                "lines": a.lines.iter().map(|l| line_json(a, l)).collect::<Vec<_>>(),
                "implicit_lines": a.def.lines.is_empty(),
                "images": to_value(&a.def.images),
                "deployments": a.envs.iter().map(|e| deploy_json(a, e)).collect::<Vec<_>>(),
                "config_keys": a.schema.keys.len(),
                "issues": issues_at(&p.issues, &format!("systems/{}", a.id)),
            })
        })
        .collect();

    let role_names: Vec<String> = {
        let mut v: Vec<String> = p.roles.assign.iter().flat_map(|r| r.roles.clone()).collect();
        v.sort();
        v.dedup();
        v
    };

    Ok(json!({
        "project": {
            "id": p.id(),
            "name": p.def.name,
            "description": p.def.description,
            "self_approval": p.def.self_approval,
            "root": p.root.display().to_string(),
            "issues": p.issues.iter().filter(|i| !i.location.starts_with("systems/")).collect::<Vec<_>>(),
        },
        "workspace": ctx.ws.file.display().to_string(),
        "management": management(ctx, &p),
        "setup": setup(ctx, &p),
        "summary": {
            "systems": p.apps.len(),
            "repos": p.apps.iter().map(|a| a.def.repos.len()).sum::<usize>(),
            "lines": p.apps.iter().map(|a| a.lines.len()).sum::<usize>(),
            "artifacts": p.apps.iter().flat_map(|a| &a.lines).map(|l| l.artifacts.len()).sum::<usize>(),
            "environments": p.envs.len(),
            "connections": p.forges.len() + p.registries.len() + p.channels.len() + p.clouds.len(),
            "errors": p.issues.iter().filter(|i| i.level == "error").count(),
            "warnings": p.issues.iter().filter(|i| i.level != "error").count(),
        },
        "systems": apps,
        "environments": p.envs.iter().map(|e| json!({
            "id": e.id,
            "name": e.def.name,
            "description": e.def.description,
            "production": e.def.production,
            "approvals": e.def.approvals,
            "publish_roles": e.def.publish_roles,
            "approval_sources": e.def.approval_sources,
            "allow_unsigned_approvals": e.def.allow_unsigned_approvals,
            "systems": p.apps.iter().filter(|a| a.envs.contains(&e.id)).map(|a| a.id.clone()).collect::<Vec<_>>(),
            "issues": issues_at(&p.issues, &format!("envs/{}.toml", e.id)),
        })).collect::<Vec<_>>(),
        "connections": {
            "forges": p.forges.iter().map(|(id, f)| json!({
                "id": id,
                "kind": f.kind.as_str(),
                "description": f.description,
                "base_url": f.base_url,
                "api_url": f.api_url,
                "region": f.region,
                "auth_method": f.auth.get("method").and_then(|m| m.as_str()),
                "cloud": cloud_of(&f.auth),
                "auth_env": f.auth.get("env").and_then(|v| v.as_str()),
                "auth_role": f.auth.get("role").and_then(|v| v.as_str()),
                "capabilities": to_value(&dm_forge::capabilities(f.kind)),
                "used_by": forge_used.remove(id.as_str()).unwrap_or_default(),
                "issues": issues_at(&p.issues, &format!("forges/{id}.toml")),
            })).collect::<Vec<_>>(),
            "registries": p.registries.iter().map(|(id, r)| json!({
                "id": id,
                "url": r.url,
                "description": r.description,
                "token_hosts": r.token_hosts,
                "blob_hosts": r.blob_hosts,
                "auth_method": r.auth.get("method").and_then(|v| v.as_str()).unwrap_or("none"),
                "auth_cloud": r.auth.get("cloud").and_then(|v| v.as_str()),
                "auth_role": r.auth.get("role").and_then(|v| v.as_str()),
                "auth_region": r.auth.get("region").and_then(|v| v.as_str()),
                "auth_env": r.auth.get("env").and_then(|v| v.as_str()),
                "auth_user": r.auth.get("user").and_then(|v| v.as_str()),
                "used_by": registry_used.remove(id.as_str()).unwrap_or_default(),
                "issues": issues_at(&p.issues, &format!("registries/{id}.toml")),
            })).collect::<Vec<_>>(),
            "channels": p.channels.iter().map(|(id, c)| json!({
                "id": id,
                "kind": to_value(&c.kind),
                "url": c.url,
                "description": c.description,
                "used_by": channel_used.remove(id.as_str()).unwrap_or_default(),
                "issues": issues_at(&p.issues, &format!("channels/{id}.toml")),
            })).collect::<Vec<_>>(),
            "clouds": p.clouds.iter().map(|(id, c)| json!({
                "id": id,
                "kind": to_value(&c.kind),
                "description": c.description,
                "used_by": p.forges.iter().filter(|(_, f)| cloud_of(&f.auth).as_deref() == Some(id.as_str())).map(|(fid, _)| fid.clone()).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
        },
        "roles": {
            "assign": to_value(&p.roles.assign),
            "names": role_names,
        },
        "issues": p.issues,
    }))
}
