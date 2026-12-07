//! 人が読むための表示。機械が読む場合は `--json` を使う。

use serde_json::Value;
use std::fmt::Write;

/// 端末での表示幅（全角は 2）。
fn width(s: &str) -> usize {
    s.chars()
        .map(|c| {
            let u = c as u32;
            if (0x1100..=0x115F).contains(&u)
                || (0x2E80..=0xA4CF).contains(&u)
                || (0xAC00..=0xD7A3).contains(&u)
                || (0xF900..=0xFAFF).contains(&u)
                || (0xFE30..=0xFE4F).contains(&u)
                || (0xFF00..=0xFF60).contains(&u)
                || (0xFFE0..=0xFFE6).contains(&u)
                || (0x1F300..=0x1FAFF).contains(&u)
            {
                2
            } else {
                1
            }
        })
        .sum()
}

fn truncate(s: &str, max: usize) -> String {
    if width(s) <= max {
        return s.to_string();
    }
    let mut out = String::new();
    let mut w = 0;
    for c in s.chars() {
        let cw = width(&c.to_string());
        if w + cw > max.saturating_sub(1) {
            break;
        }
        out.push(c);
        w += cw;
    }
    out.push('…');
    out
}

fn pad(s: &str, w: usize) -> String {
    format!("{s}{}", " ".repeat(w.saturating_sub(width(s))))
}

/// 表を描く。最後の列は幅をそろえない。
fn table(headers: &[&str], rows: Vec<Vec<String>>) -> String {
    let mut widths: Vec<usize> = headers.iter().map(|h| width(h)).collect();
    for row in &rows {
        for (i, cell) in row.iter().enumerate() {
            widths[i] = widths[i].max(width(cell));
        }
    }
    let mut out = String::new();
    let line = |cells: Vec<String>| -> String {
        let last = cells.len().saturating_sub(1);
        cells
            .iter()
            .enumerate()
            .map(|(i, c)| if i == last { c.clone() } else { pad(c, widths[i]) })
            .collect::<Vec<_>>()
            .join("  ")
            .trim_end()
            .to_string()
    };
    let _ = writeln!(out, "{}", line(headers.iter().map(|h| h.to_string()).collect()));
    for row in rows {
        let _ = writeln!(out, "{}", line(row));
    }
    out
}

fn s(v: &Value) -> String {
    match v {
        Value::Null => "-".into(),
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().map(s).collect::<Vec<_>>().join(", "),
        other => other.to_string(),
    }
}

fn join(v: &Value, sep: &str) -> String {
    v.as_array().into_iter().flatten().map(s).collect::<Vec<_>>().join(sep)
}

fn short(v: &Value, n: usize) -> String {
    v.as_str().map(|x| x.chars().take(n).collect()).unwrap_or_else(|| "-".into())
}

/// 観測の結果（系列ごとの表と、リポジトリごとの要約）。
fn inventory(v: &Value) -> String {
    let mut out = dm_core::tr!("{} の状態（{}）\n\n", "Status of {} ({})\n\n", s(&v["project"]), s(&v["collected_at"]));
    let rows = v["lines"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|l| {
            let head = if l["head"].is_null() {
                "-".to_string()
            } else {
                format!("{} {}", short(&l["head"]["date"], 10), short(&l["head"]["commit"], 8))
            };
            let mut remotes: Vec<String> = Vec::new();
            for r in l["remotes"].as_array().into_iter().flatten() {
                if r["exists"] == Value::Bool(false) {
                    remotes.push(dm_core::tr!("{}:なし", "{}:none", s(&r["remote"])));
                } else if r["missing"].as_u64().unwrap_or(0) > 0 || r["extra"].as_u64().unwrap_or(0) > 0 {
                    remotes.push(dm_core::tr!("{}:未反映{}", "{}:unpublished{}", s(&r["remote"]), s(&r["missing"])));
                }
            }
            if !remotes.is_empty() {
                // 他のリモートとの差は HEAD の後ろに書く
                remotes.insert(0, String::new());
            }
            let release = match &l["release"] {
                Value::Null if l.get("release").is_some() => dm_core::text!("（なし）", "(none)").get().to_string(),
                Value::Null => "-".to_string(),
                r => s(&r["tag"]),
            };
            let unreleased =
                l["release"]["commits_since"].as_u64().map(|n| n.to_string()).unwrap_or_else(|| "-".into());
            let prs: Vec<&Value> = l["pull_requests"].as_array().into_iter().flatten().collect();
            let pr = if prs.is_empty() {
                "-".to_string()
            } else {
                let bots = prs.iter().filter(|p| p["bot"] == Value::Bool(true)).count();
                let failing = prs.iter().filter(|p| p["ci"]["state"] == "failure").count();
                let mut t = format!("{}", prs.len());
                if bots > 0 {
                    t.push_str(&dm_core::tr!("（ボット {bots}）", " (bots {bots})"));
                }
                if failing > 0 {
                    t.push_str(&dm_core::tr!(" CI失敗 {failing}", " CI failing {failing}"));
                }
                t
            };
            let ci = s(&l["ci"]["state"]);
            let arts: Vec<String> = l["artifacts"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|a| {
                    if a["errors"].is_array() {
                        return dm_core::tr!("{}:エラー", "{}:error", s(&a["id"]));
                    }
                    match a["kind"].as_str() {
                        Some("maven") => {
                            let mark = if a["has_release"] == Value::Bool(false) {
                                dm_core::text!("（リリース無し）", "(no release)").get()
                            } else {
                                ""
                            };
                            format!("{}:{}{mark}", s(&a["id"]), s(&a["latest"]))
                        }
                        _ => {
                            let moving = a["moving_tags"]
                                .as_array()
                                .and_then(|m| m.first())
                                .map(|m| {
                                    let to = m["points_to"].as_array().and_then(|p| p.first()).map(s);
                                    format!("{}→{}", s(&m["tag"]), to.unwrap_or_else(|| short(&m["digest"], 19)))
                                })
                                .unwrap_or_else(|| s(&a["latest"]["tag"]));
                            let cur = if a["current"]["tag"].is_null() && a.get("current").is_some() {
                                dm_core::text!("（現版の無い）", "(no current version)").get()
                            } else {
                                ""
                            };
                            format!("{}:{moving}{cur}", s(&a["id"]))
                        }
                    }
                })
                .collect();
            let errors = l["errors"].as_array().map(|e| e.len()).unwrap_or(0);
            vec![
                s(&l["system"]),
                s(&l["line"]),
                s(&l["status"]),
                format!("{head}{}", remotes.join(" ")),
                release,
                unreleased,
                pr,
                ci,
                if errors > 0 {
                    dm_core::tr!("エラー {errors} / {}", "Errors {errors} / {}", arts.join(", "))
                } else {
                    arts.join(", ")
                },
            ]
        })
        .collect();
    out.push_str(&table(
        &[
            dm_core::text!("システム", "System").get(),
            dm_core::text!("系列", "Line").get(),
            dm_core::text!("状態", "Status").get(),
            "HEAD",
            dm_core::text!("最新リリース", "Latest release").get(),
            dm_core::text!("未リリース", "Unreleased").get(),
            "PR",
            "CI",
            dm_core::text!("成果物", "Artifacts").get(),
        ],
        rows,
    ));

    let mut repo_lines = Vec::new();
    for r in v["repos"].as_array().into_iter().flatten() {
        let branches: Vec<&Value> = r["branches"].as_array().into_iter().flatten().collect();
        let bots = branches.iter().filter(|b| b["kind"] == "bot").count();
        let stale = branches.iter().filter(|b| b["stale"] == Value::Bool(true) && b["kind"] != "line").count();
        let other_prs = r["pull_requests"].as_array().map(|p| p.len()).unwrap_or(0);
        let mut notes = Vec::new();
        if bots > 0 {
            notes.push(dm_core::tr!("ボットのブランチ {bots}", "Bot branches {bots}"));
        }
        if stale > 0 {
            notes.push(dm_core::tr!("放置 {stale}（{} 日以上）", "Stale {stale} ({} days or more)", 90));
        }
        if other_prs > 0 {
            notes.push(dm_core::tr!("系列以外への PR {other_prs}", "PRs to other than lines {other_prs}"));
        }
        for e in r["errors"].as_array().into_iter().flatten() {
            notes.push(dm_core::tr!("エラー: {}", "Error: {}", s(e)));
        }
        if !notes.is_empty() {
            repo_lines.push(format!("  {}/{}: {}", s(&r["system"]), s(&r["repo"]), notes.join(" / ")));
        }
    }
    if !repo_lines.is_empty() {
        out.push_str(dm_core::text!("\nリポジトリ:\n", "\nRepositories:\n").get());
        out.push_str(&repo_lines.join("\n"));
        out.push('\n');
    }
    let mut details = Vec::new();
    for l in v["lines"].as_array().into_iter().flatten() {
        for e in l["errors"].as_array().into_iter().flatten() {
            details.push(format!("  {}/{}: {}", s(&l["system"]), s(&l["line"]), s(e)));
        }
        for a in l["artifacts"].as_array().into_iter().flatten() {
            for e in a["errors"].as_array().into_iter().flatten() {
                details.push(format!("  {}/{} {}: {}", s(&l["system"]), s(&l["line"]), s(&a["id"]), s(e)));
            }
        }
    }
    for w in v["warnings"].as_array().into_iter().flatten() {
        details.push(format!("  {}", s(w)));
    }
    if !details.is_empty() {
        out.push_str(dm_core::text!("\nエラー・警告:\n", "\nErrors and warnings:\n").get());
        out.push_str(&details.join("\n"));
        out.push('\n');
    }
    // 収集の直後は検査の件数だけ
    if v["check"].is_object() {
        let sm = &v["check"]["summary"];
        let _ = writeln!(
            out,
            "{}",
            dm_core::tr!(
                "\n検査: エラー {} / 警告 {} / 情報 {}（詳しくは inventory check）",
                "\nChecks: errors {} / warnings {} / info {} (details: inventory check)",
                s(&sm["error"]),
                s(&sm["warning"]),
                s(&sm["info"])
            )
        );
    }
    out
}

/// 場所（App/系列 または App/リポジトリ）と成果物。
fn place(f: &Value) -> String {
    let mut p = s(&f["system"]);
    if let Some(l) = f["line"].as_str() {
        p.push('/');
        p.push_str(l);
    } else if let Some(r) = f["repo"].as_str() {
        p.push_str(&dm_core::tr!("（{r}）", " ({r})"));
    }
    if let Some(a) = f["artifact"].as_str() {
        p.push(' ');
        p.push_str(a);
    }
    p
}

/// 検査の結果（指摘と、リリースと成果物の紐づけ）。
fn inventory_check(v: &Value) -> String {
    let sm = &v["summary"];
    let mut out = dm_core::tr!(
        "{} の検査（{} に集めた状態）: エラー {} / 警告 {} / 情報 {}\n",
        "Checks of {} (status collected at {}): errors {} / warnings {} / info {}\n",
        s(&v["project"]),
        s(&v["collected_at"]),
        s(&sm["error"]),
        s(&sm["warning"]),
        s(&sm["info"])
    );
    let label = |x: &str| match x {
        "error" => dm_core::text!("エラー", "Error").get(),
        "warning" => dm_core::text!("警告", "Warning").get(),
        _ => dm_core::text!("情報", "Info").get(),
    };
    let rows: Vec<Vec<String>> = v["findings"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|f| vec![label(f["severity"].as_str().unwrap_or("")).to_string(), place(f), s(&f["message"])])
        .collect();
    if !rows.is_empty() {
        out.push('\n');
        out.push_str(&table(
            &[
                dm_core::text!("重さ", "Severity").get(),
                dm_core::text!("場所", "Location").get(),
                dm_core::text!("内容", "Details").get(),
            ],
            rows,
        ));
    }
    let rows: Vec<Vec<String>> = v["links"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|l| l["artifacts"].as_array().is_some_and(|a| !a.is_empty()))
        .map(|l| {
            let basis = if l["release"].is_object() {
                dm_core::tr!("{}（{}）", "{} ({})", s(&l["release"]["tag"]), short(&l["release"]["commit"], 8))
            } else {
                let ups: Vec<String> = l["upstream"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|u| format!("{}={}", s(&u["name"]), s(&u["value"])))
                    .collect();
                format!(
                    "HEAD {}{}",
                    short(&l["head"], 8),
                    if ups.is_empty() { String::new() } else { format!(" {}", ups.join(" ")) }
                )
            };
            let arts: Vec<String> = l["artifacts"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|a| {
                    let id = s(&a["id"]);
                    match a["kind"].as_str() {
                        Some("maven") => match a["state"].as_str() {
                            Some("missing") => dm_core::tr!("{id}:無い", "{id}:missing"),
                            _ => format!("{id}:{}", s(&a["latest"])),
                        },
                        _ => {
                            let tag = if a.get("tag").is_some() { &a["tag"] } else { &a["newest"] };
                            let tag = if tag.is_null() {
                                dm_core::text!("無い", "missing").get().to_string()
                            } else {
                                s(tag)
                            };
                            let mark = match (a["basis"].as_str(), a["at_head"].as_bool()) {
                                (Some("time" | "label"), Some(false)) => {
                                    dm_core::text!("（HEAD より前）", " (before HEAD)").get()
                                }
                                _ => "",
                            };
                            format!("{id}:{tag}{mark}")
                        }
                    }
                })
                .collect();
            vec![s(&l["system"]), s(&l["line"]), basis, arts.join(", ")]
        })
        .collect();
    if !rows.is_empty() {
        out.push_str(dm_core::text!("\n紐づけ:\n", "\nLinks:\n").get());
        out.push_str(&table(
            &[
                dm_core::text!("システム", "System").get(),
                dm_core::text!("系列", "Line").get(),
                dm_core::text!("リリース / 元", "Release / source").get(),
                dm_core::text!("成果物", "Artifacts").get(),
            ],
            rows,
        ));
    }
    out
}

/// スナップショット間の差。
fn inventory_diff(v: &Value) -> String {
    let mut out = dm_core::tr!(
        "{} の変化: {}（{}）→ {}（{}）\n",
        "Changes in {}: {} ({}) → {} ({})\n",
        s(&v["project"]),
        s(&v["from"]["snapshot"]),
        s(&v["from"]["collected_at"]),
        s(&v["to"]["snapshot"]),
        s(&v["to"]["collected_at"])
    );
    let rows: Vec<Vec<String>> =
        v["changes"].as_array().into_iter().flatten().map(|c| vec![place(c), s(&c["message"])]).collect();
    if rows.is_empty() {
        out.push_str(dm_core::text!("\n変化はありません\n", "\nNo changes\n").get());
    } else {
        out.push('\n');
        out.push_str(&table(&[dm_core::text!("場所", "Location").get(), dm_core::text!("変化", "Change").get()], rows));
    }
    out
}

/// YAML 風の汎用表示。
fn generic(v: &Value, indent: usize, out: &mut String) {
    let sp = " ".repeat(indent);
    match v {
        Value::Object(m) if m.is_empty() => {
            let _ = writeln!(out, "{sp}{{}}");
        }
        Value::Object(m) => {
            for (k, val) in m {
                match val {
                    Value::Object(inner) if !inner.is_empty() => {
                        let _ = writeln!(out, "{sp}{k}:");
                        generic(val, indent + 2, out);
                    }
                    Value::Array(a) if a.iter().any(|x| x.is_object() || x.is_array()) => {
                        let _ = writeln!(out, "{sp}{k}:");
                        generic(val, indent + 2, out);
                    }
                    _ => {
                        let _ = writeln!(out, "{sp}{k}: {}", s(val));
                    }
                }
            }
        }
        Value::Array(a) if a.is_empty() => {
            let _ = writeln!(out, "{}", dm_core::tr!("{sp}（なし）", "{sp}(none)"));
        }
        Value::Array(a) => {
            for item in a {
                match item {
                    Value::Object(_) | Value::Array(_) => {
                        let mut inner = String::new();
                        generic(item, indent + 2, &mut inner);
                        let replaced = inner.replacen(&format!("{sp}  "), &format!("{sp}- "), 1);
                        out.push_str(&replaced);
                    }
                    _ => {
                        let _ = writeln!(out, "{sp}- {}", s(item));
                    }
                }
            }
        }
        other => {
            let _ = writeln!(out, "{sp}{}", s(other));
        }
    }
}

fn severity_mark(sev: &str) -> &'static str {
    match sev {
        "critical" => "CRIT",
        "high" => "HIGH",
        "medium" => "MED",
        "low" => "LOW",
        "info" => "info",
        _ => "?",
    }
}

pub fn render(op: &str, v: &Value) -> String {
    match op {
        "project.list" => {
            let rows = v
                .as_array()
                .into_iter()
                .flatten()
                .map(|p| {
                    let status = match p.get("load_error") {
                        Some(e) => dm_core::tr!("読み込みエラー: {}", "Load error: {}", s(e)),
                        None => dm_core::tr!(
                            "エラー {} / 警告 {}",
                            "Errors {} / warnings {}",
                            s(&p["errors"]),
                            s(&p["warnings"])
                        ),
                    };
                    vec![s(&p["id"]), s(&p["name"]), s(&p["environments"]), s(&p["systems"]), status]
                })
                .collect();
            table(
                &[
                    "ID",
                    dm_core::text!("名前", "Name").get(),
                    dm_core::text!("環境", "Environments").get(),
                    dm_core::text!("システム", "System").get(),
                    dm_core::text!("検証", "Validation").get(),
                ],
                rows,
            )
        }
        "project.validate" => {
            let mut out = dm_core::tr!(
                "{}: {}（エラー {} / 警告 {}）\n",
                "{}: {} (errors {} / warnings {})\n",
                s(&v["project"]),
                if v["ok"] == Value::Bool(true) { "OK" } else { "NG" },
                s(&v["errors"]),
                s(&v["warnings"])
            );
            for i in v["issues"].as_array().into_iter().flatten() {
                let _ = writeln!(out, "  [{}] {}: {}", s(&i["level"]), s(&i["location"]), s(&i["message"]));
            }
            out
        }
        "system.list" => {
            let rows = v
                .as_array()
                .into_iter()
                .flatten()
                .map(|a| {
                    let repos: Vec<String> = a["repos"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|r| {
                            if r["role"] == "deploy" {
                                dm_core::tr!("{}（デプロイ）", "{} (deploy)", s(&r["id"]))
                            } else {
                                s(&r["id"])
                            }
                        })
                        .collect();
                    vec![s(&a["id"]), s(&a["name"]), s(&a["envs"]), repos.join(", ")]
                })
                .collect();
            table(
                &[
                    "ID",
                    dm_core::text!("名前", "Name").get(),
                    dm_core::text!("環境", "Environments").get(),
                    dm_core::text!("リポジトリ", "Repository").get(),
                ],
                rows,
            )
        }
        "inventory.collect" | "inventory.show" => inventory(v),
        "inventory.check" => inventory_check(v),
        "inventory.diff" => inventory_diff(v),
        "inventory.history" => {
            let rows = v
                .as_array()
                .into_iter()
                .flatten()
                .map(|h| {
                    let sc = &h["scope"];
                    let mut scope = match (sc["system"].as_str(), sc["line"].as_str()) {
                        (Some(a), Some(l)) => format!("{a}/{l}"),
                        (Some(a), None) => a.to_string(),
                        _ => dm_core::text!("全体", "All").get().to_string(),
                    };
                    if sc["network"] == Value::Bool(false) {
                        scope.push_str(dm_core::text!("（git のみ）", " (git only)").get());
                    }
                    vec![s(&h["snapshot"]), s(&h["collected_at"]), scope, s(&h["lines"])]
                })
                .collect();
            table(
                &[
                    dm_core::text!("スナップショット", "Snapshot").get(),
                    dm_core::text!("日時", "Date").get(),
                    dm_core::text!("集めた範囲", "Scope").get(),
                    dm_core::text!("系列", "Line").get(),
                ],
                rows,
            )
        }
        "line.list" => {
            let rows = v
                .as_array()
                .into_iter()
                .flatten()
                .map(|l| {
                    let arts: Vec<String> = l["artifacts"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|a| match a["kind"].as_str() {
                            Some("maven") => format!("maven:{}", s(&a["coordinates"])),
                            _ => format!("image:{}", s(&a["repository"])),
                        })
                        .collect();
                    let branch = if l["branch"].is_null() {
                        dm_core::text!("(既定)", "(default)").get().to_string()
                    } else {
                        s(&l["branch"])
                    };
                    vec![
                        s(&l["system"]),
                        s(&l["id"]),
                        s(&l["status"]),
                        format!("{}@{branch}", s(&l["repo"])),
                        s(&l["versions"]),
                        s(&l["release_tag"]),
                        arts.join(", "),
                    ]
                })
                .collect();
            table(
                &[
                    dm_core::text!("システム", "System").get(),
                    dm_core::text!("系列", "Line").get(),
                    dm_core::text!("状態", "Status").get(),
                    dm_core::text!("リポジトリ@ブランチ", "Repository@branch").get(),
                    dm_core::text!("版", "Version").get(),
                    dm_core::text!("リリースタグ", "Release tag").get(),
                    dm_core::text!("成果物", "Artifacts").get(),
                ],
                rows,
            )
        }
        "repo.list" => {
            let mut out = String::new();
            for r in v.as_array().into_iter().flatten() {
                let co = &r["checkout"];
                let state = if co["exists"] != Value::Bool(true) {
                    dm_core::text!("未取得（dm repo sync）", "Not cloned (dm repo sync)").get().to_string()
                } else if co["is_git"] != Value::Bool(true) {
                    dm_core::text!("git 管理外", "Not under git").get().to_string()
                } else {
                    let h = &r["head"];
                    let commit: String = s(&h["commit"]).chars().take(10).collect();
                    let mut st = format!("{} {commit}", s(&h["branch"]));
                    if h["behind"].as_u64().unwrap_or(0) > 0 {
                        st.push_str(&dm_core::tr!(" 遅れ {}", " behind {}", s(&h["behind"])));
                    }
                    if h["changes"].as_u64().unwrap_or(0) > 0 {
                        st.push_str(&dm_core::tr!(" 変更 {}", " changed {}", s(&h["changes"])));
                    }
                    st
                };
                let managed = if co["managed"] == Value::Bool(true) {
                    dm_core::text!("管理", "managed").get()
                } else {
                    dm_core::text!("手元", "local").get()
                };
                let _ = writeln!(
                    out,
                    "{}",
                    dm_core::tr!(
                        "{}/{}  [{}]  {}（{managed}: {}）",
                        "{}/{}  [{}]  {} ({managed}: {})",
                        s(&r["system"]),
                        s(&r["repo"]),
                        s(&r["role"]),
                        state,
                        s(&co["path"])
                    )
                );
                for rm in r["remotes"].as_array().into_iter().flatten() {
                    let primary = if rm["primary"] == Value::Bool(true) { " *" } else { "" };
                    let caps: Vec<String> = rm["capabilities"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|c| c["support"] == "available")
                        .map(|c| s(&c["capability"]))
                        .collect();
                    let _ = writeln!(
                        out,
                        "{}",
                        dm_core::tr!(
                            "    {}{primary}  {}  {}  (使える機能: {})",
                            "    {}{primary}  {}  {}  (capabilities: {})",
                            s(&rm["name"]),
                            s(&rm["kind"]),
                            s(&rm["url"]),
                            caps.join(", ")
                        )
                    );
                }
            }
            if out.is_empty() {
                dm_core::text!("（リポジトリはありません）\n", "(no repositories)\n").get().into()
            } else {
                out
            }
        }
        "repo.sync" => {
            let rows = v
                .as_array()
                .into_iter()
                .flatten()
                .map(|r| {
                    let detail = r.get("message").map(s).unwrap_or_else(|| {
                        let h = &r["head"];
                        let commit: String = s(&h["commit"]).chars().take(10).collect();
                        let mut d = format!("{} {commit} {}", s(&h["branch"]), s(&h["subject"]));
                        for w in r["warnings"].as_array().into_iter().flatten() {
                            d.push_str(&format!(" / {}", s(w)));
                        }
                        d
                    });
                    vec![format!("{}/{}", s(&r["system"]), s(&r["repo"])), s(&r["action"]), detail]
                })
                .collect();
            table(
                &[
                    dm_core::text!("リポジトリ", "Repository").get(),
                    dm_core::text!("結果", "Result").get(),
                    dm_core::text!("詳細", "Details").get(),
                ],
                rows,
            )
        }
        "repo.log" => {
            let rows = v
                .as_array()
                .into_iter()
                .flatten()
                .map(|c| {
                    vec![
                        s(&c["commit"]).chars().take(10).collect(),
                        s(&c["date"]).chars().take(10).collect(),
                        s(&c["author"]),
                        s(&c["subject"]),
                    ]
                })
                .collect();
            table(
                &[
                    dm_core::text!("コミット", "Commit").get(),
                    dm_core::text!("日付", "Date").get(),
                    dm_core::text!("作成者", "Author").get(),
                    dm_core::text!("件名", "Subject").get(),
                ],
                rows,
            )
        }
        "scan.run" => {
            let mut out = String::new();
            for a in v.as_array().into_iter().flatten() {
                let verified = if a["tool_verified"] == Value::Bool(true) {
                    dm_core::text!("検証済み", "verified").get()
                } else {
                    dm_core::text!("チェックサム未指定", "no checksum").get()
                };
                let _ = writeln!(
                    out,
                    "{}",
                    dm_core::tr!(
                        "{}: {} 件（{}、{verified}）",
                        "{}: {} ({}, {verified})",
                        s(&a["system"]),
                        s(&a["findings"]),
                        s(&a["tool"])
                    )
                );
                let kinds: Vec<String> =
                    a["by_kind"].as_object().into_iter().flatten().map(|(k, n)| format!("{k} {n}")).collect();
                if !kinds.is_empty() {
                    let _ = writeln!(out, "{}", dm_core::tr!("  種類: {}", "  Kinds: {}", kinds.join(" / ")));
                }
                if let Some(n) = a["resolved_by_vex"].as_u64().filter(|n| *n > 0) {
                    let _ =
                        writeln!(out, "{}", dm_core::tr!("  VEX で対応不要: {n} 件", "  No action needed by VEX: {n}"));
                }
                for r in a["repos"].as_array().into_iter().flatten() {
                    if !r["error"].is_null() {
                        let _ = writeln!(out, "  {}: {}", s(&r["repo"]), s(&r["error"]));
                    }
                    for i in r["inputs"].as_array().into_iter().flatten() {
                        let status = if i["error"].is_null() {
                            dm_core::tr!(
                                "{} 部品 / {} 件",
                                "{} components / {}",
                                s(&i["components"]),
                                s(&i["findings"])
                            )
                        } else {
                            s(&i["error"])
                        };
                        let _ = writeln!(out, "  {}/{}: {status}", s(&r["repo"]), s(&i["source"]));
                        let go = &i["go"];
                        if go.is_object() {
                            let targets: Vec<String> = go["targets"].as_array().into_iter().flatten().map(s).collect();
                            let mut targets = targets.join(" + ");
                            if let Some(tags) = go["tags"].as_array().filter(|a| !a.is_empty()) {
                                targets.push_str(&format!(
                                    " (-tags {})",
                                    tags.iter().map(s).collect::<Vec<_>>().join(",")
                                ));
                            }
                            let line = if go["error"].is_null() {
                                let gone: Vec<String> =
                                    go["not_linked"].as_array().into_iter().flatten().map(s).collect();
                                dm_core::tr!(
                                    "    Go {}: バイナリに入るモジュール {}、入らない（Finding あり）{}",
                                    "    Go {}: {} modules in the binary; not in it (with findings): {}",
                                    targets,
                                    s(&go["linked"]),
                                    if gone.is_empty() { "-".to_string() } else { gone.join(", ") }
                                )
                            } else {
                                dm_core::tr!(
                                    "    Go {}: 確かめられません（Finding は変えていません）: {}",
                                    "    Go {}: could not check (findings unchanged): {}",
                                    targets,
                                    s(&go["error"])
                                )
                            };
                            let _ = writeln!(out, "{line}");
                        }
                    }
                }
            }
            out
        }
        "finding.list" => {
            let mut out = String::new();
            for sc in v["scanned"].as_array().into_iter().flatten() {
                for e in sc["errors"].as_array().into_iter().flatten() {
                    let _ = writeln!(out, "{}", dm_core::tr!("注意 {}: {}", "Warning {}: {}", s(&sc["system"]), s(e)));
                }
            }
            if let Some(ns) = v["not_scanned"].as_array().filter(|a| !a.is_empty()) {
                let _ = writeln!(
                    out,
                    "{}",
                    dm_core::tr!(
                        "未スキャン: {}（dm scan run）",
                        "Not scanned: {} (dm scan run)",
                        s(&Value::Array(ns.clone()))
                    )
                );
            }
            let rows = v["findings"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|f| {
                    let kev = if f["kev"] == Value::Bool(true) { "KEV" } else { "" };
                    // 切り捨てて表示する（0.99999 を 100.0% と見せない）
                    let epss =
                        f["epss"].as_f64().map(|e| format!("{:.1}%", (e * 1000.0).floor() / 10.0)).unwrap_or_default();
                    vec![
                        s(&f["id"]),
                        s(&f["system"]),
                        severity_mark(f["severity"].as_str().unwrap_or("")).into(),
                        s(&f["kind"]),
                        kev.into(),
                        epss,
                        f["vex"]["status"].as_str().unwrap_or_default().to_string(),
                        if f["fix"].is_null() { String::new() } else { format!("→ {}", s(&f["fix"])) },
                        truncate(&s(&f["title"]), 80),
                    ]
                })
                .collect();
            out.push_str(&table(
                &[
                    "ID",
                    dm_core::text!("システム", "System").get(),
                    dm_core::text!("深刻度", "Severity").get(),
                    dm_core::text!("種類", "Kind").get(),
                    "KEV",
                    "EPSS",
                    "VEX",
                    dm_core::text!("更新先", "Update to").get(),
                    dm_core::text!("内容", "Details").get(),
                ],
                rows,
            ));
            let _ = writeln!(
                out,
                "{}",
                dm_core::tr!("{} 件中 {} 件を表示", "Showing {1} of {0}", s(&v["total"]), s(&v["shown"]))
            );
            out
        }
        "finding.summary" => {
            let mut rows = Vec::new();
            for p in v.as_array().into_iter().flatten() {
                if let Some(e) = p.get("load_error") {
                    rows.push(vec![
                        s(&p["project"]),
                        "-".into(),
                        "-".into(),
                        "-".into(),
                        dm_core::tr!("読み込みエラー: {}", "Load error: {}", s(e)),
                    ]);
                    continue;
                }
                for a in p["systems"].as_array().into_iter().flatten() {
                    if a["scanned_at"].is_null() {
                        rows.push(vec![
                            s(&p["project"]),
                            s(&a["system"]),
                            "-".into(),
                            "-".into(),
                            dm_core::text!("未スキャン", "Not scanned").get().into(),
                        ]);
                        continue;
                    }
                    let sev: Vec<String> = ["critical", "high", "medium", "low"]
                        .iter()
                        .filter_map(|k| a["by_severity"].get(*k).map(|n| format!("{} {n}", severity_mark(k))))
                        .collect();
                    rows.push(vec![
                        s(&p["project"]),
                        s(&a["system"]),
                        s(&a["findings"]),
                        s(&a["kev"]),
                        sev.join(" / "),
                    ]);
                }
            }
            table(
                &[
                    dm_core::text!("プロジェクト", "Project").get(),
                    dm_core::text!("システム", "System").get(),
                    dm_core::text!("件数", "Count").get(),
                    "KEV",
                    dm_core::text!("深刻度", "Severity").get(),
                ],
                rows,
            )
        }
        "diff.env" => {
            let mut out = dm_core::tr!(
                "{}: {} → {}（{}）\n",
                "{}: {} → {} ({})\n",
                s(&v["system"]),
                s(&v["from"]),
                s(&v["to"]),
                s(&v["view"])
            );
            let rows: Vec<Vec<String>> = v["entries"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|e| {
                    let key = if s(&e["key"]).is_empty() {
                        dm_core::tr!("{}（内容）", "{} (content)", s(&e["file"]))
                    } else {
                        format!("{}:{}", s(&e["file"]), s(&e["key"]))
                    };
                    let mark = match e["status"].as_str() {
                        Some("added") => "+",
                        Some("removed") => "-",
                        _ => "~",
                    };
                    vec![mark.into(), key, truncate(&s(&e["from"]), 40), truncate(&s(&e["to"]), 40), s(&e["class"])]
                })
                .collect();
            if rows.is_empty() {
                out.push_str(dm_core::text!("差分はありません\n", "No differences\n").get());
            } else {
                out.push_str(&table(
                    &[
                        "",
                        dm_core::text!("キー", "Key").get(),
                        dm_core::text!("変更前", "Before").get(),
                        dm_core::text!("変更後", "After").get(),
                        dm_core::text!("分類", "Classification").get(),
                    ],
                    rows,
                ));
            }
            if v["excluded"].as_u64().unwrap_or(0) > 0 {
                let _ = writeln!(
                    out,
                    "{}",
                    dm_core::tr!(
                        "（環境依存・シークレットの差分 {} 件を除外。--view raw で全件）",
                        "({} environment-specific / secret differences excluded; --view raw shows all)",
                        s(&v["excluded"])
                    )
                );
            }
            for w in v["warnings"].as_array().into_iter().flatten() {
                let _ = writeln!(out, "{}", dm_core::tr!("注意: {}", "Warning: {}", s(w)));
            }
            out
        }
        "config.show" => {
            let rows = v["entries"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|e| {
                    vec![s(&e["file"]), s(&e["key"]), truncate(&s(&e["value"]), 60), s(&e["origin"]), s(&e["class"])]
                })
                .collect();
            let mut out = table(
                &[
                    dm_core::text!("ファイル", "File").get(),
                    dm_core::text!("キー", "Key").get(),
                    dm_core::text!("値", "Value").get(),
                    dm_core::text!("由来", "Origin").get(),
                    dm_core::text!("分類", "Classification").get(),
                ],
                rows,
            );
            for w in v["warnings"].as_array().into_iter().flatten() {
                let _ = writeln!(out, "{}", dm_core::tr!("注意: {}", "Warning: {}", s(w)));
            }
            out
        }
        "config.check" => {
            let mut out = String::new();
            for a in v.as_array().into_iter().flatten() {
                let issues = a["issues"].as_array().cloned().unwrap_or_default();
                let _ = writeln!(
                    out,
                    "{}: {}",
                    s(&a["system"]),
                    if issues.is_empty() {
                        dm_core::text!("問題なし", "No problems").get().into()
                    } else {
                        dm_core::tr!("{} 件", "{}", issues.len())
                    }
                );
                for i in issues {
                    let values: Vec<String> = i["values"]
                        .as_object()
                        .into_iter()
                        .flatten()
                        .map(|(e, val)| format!("{e}={}", s(val)))
                        .collect();
                    let _ = writeln!(
                        out,
                        "  [{}] {}:{}  {}  ({})",
                        s(&i["rule"]),
                        s(&i["file"]),
                        s(&i["key"]),
                        s(&i["message"]),
                        values.join(", ")
                    );
                }
            }
            out
        }
        "change.list" => {
            let rows: Vec<Vec<String>> = v
                .as_array()
                .into_iter()
                .flatten()
                .map(|c| {
                    vec![
                        s(&c["change"]),
                        s(&c["system"]),
                        s(&c["line"]),
                        s(&c["state"]),
                        s(&c["published"]),
                        s(&c["created_at"]),
                        truncate(&s(&c["title"]), 60),
                    ]
                })
                .collect();
            if rows.is_empty() {
                return dm_core::text!("ChangeRequest はありません\n", "No change requests\n").get().into();
            }
            table(&["CHANGE", "SYSTEM", "LINE", "STATE", "PUBLISHED", "CREATED", "TITLE"], rows)
        }
        "project.structure" => {
            let pr = &v["project"];
            let mut out = dm_core::tr!("{}（{}）\n", "{} ({})\n", s(&pr["name"]), s(&pr["id"]));
            let m = &v["management"];
            let _ = writeln!(
                out,
                "{}",
                dm_core::tr!(
                    "管理リポジトリ: {}  {}",
                    "Management repository: {}  {}",
                    s(&pr["root"]),
                    if m["git"].as_bool() != Some(true) {
                        dm_core::text!("git リポジトリではない", "not a git repository").get().to_string()
                    } else if m["own_repository"].as_bool() != Some(true) {
                        dm_core::tr!("別のリポジトリ（{}）の中", "inside another repository ({})", s(&m["toplevel"]))
                    } else {
                        format!("git {}", s(&m["branch"]))
                    }
                )
            );
            out.push_str(dm_core::text!("\n設定の進み具合:\n", "\nSetup progress:\n").get());
            for st in v["setup"].as_array().into_iter().flatten() {
                let mark = match st["state"].as_str() {
                    Some("done") => "✓",
                    Some("todo") => "!",
                    Some("skipped") => "-",
                    _ => "·",
                };
                let _ = writeln!(out, "  {mark} {}: {}", s(&st["label"]), s(&st["detail"]));
            }
            out.push_str(dm_core::text!("\n構成:\n", "\nStructure:\n").get());
            for a in v["systems"].as_array().into_iter().flatten() {
                let _ = writeln!(out, "{}", dm_core::tr!("  {}（{}）", "  {} ({})", s(&a["name"]), s(&a["id"])));
                let remote_of = |r: &Value| {
                    let remote = r["remotes"][0]["url"].as_str().or(r["remotes"][0]["path"].as_str()).unwrap_or("-");
                    let cloned = if r["checkout"]["cloned"].as_bool() == Some(true) {
                        dm_core::text!("取得済み", "cloned").get()
                    } else {
                        dm_core::text!("未取得", "not cloned").get()
                    };
                    format!("{remote}  {cloned}")
                };
                out.push_str(dm_core::text!("    ソース管理:\n", "    Source control:\n").get());
                for r in a["sources"].as_array().into_iter().flatten() {
                    let _ = writeln!(out, "      {}  {}", s(&r["id"]), remote_of(r));
                    for l in a["lines"].as_array().into_iter().flatten().filter(|l| l["repo"] == r["id"]) {
                        let arts: Vec<String> =
                            l["artifacts"].as_array().into_iter().flatten().map(|x| s(&x["id"])).collect();
                        let _ = writeln!(
                            out,
                            "{}",
                            dm_core::tr!(
                                "        系列 {} @{} {}{}",
                                "        line {} @{} {}{}",
                                s(&l["id"]),
                                s(&l["branch"]),
                                s(&l["status"]),
                                if arts.is_empty() {
                                    String::new()
                                } else {
                                    dm_core::tr!("  成果物 {}", "  artifacts {}", arts.join(", "))
                                }
                            )
                        );
                    }
                }
                if a["deployments"].as_array().is_some_and(|d| !d.is_empty()) {
                    out.push_str(dm_core::text!("    デプロイ管理:\n", "    Deployment:\n").get());
                }
                for d in a["deployments"].as_array().into_iter().flatten() {
                    let t = &d["target"];
                    let to = if t.is_null() {
                        dm_core::text!("反映先なし", "no target").get().to_string()
                    } else if t["mode"] == "tag" {
                        dm_core::tr!("{} にタグ {}", "tag {1} on {0}", s(&t["repo"]), s(&t["tag_pattern"]))
                    } else {
                        dm_core::tr!("{} の {}", "{1} of {0}", s(&t["repo"]), s(&t["branch"]))
                    };
                    // ソースと別のリポジトリへ反映するときは、その連携先も出す
                    let other = a["deploy_repos"].as_array().into_iter().flatten().find(|r| r["id"] == t["repo"]);
                    let via = other.map(|r| format!("  {}", remote_of(r))).unwrap_or_default();
                    let _ = writeln!(out, "      {} → {to}{via}", s(&d["env"]));
                }
            }
            let issues = v["issues"].as_array().map_or(0, Vec::len);
            if issues > 0 {
                let _ = writeln!(
                    out,
                    "{}",
                    dm_core::tr!(
                        "\n設定の誤り・注意 {issues} 件（project validate で一覧）",
                        "\n{issues} configuration errors / warnings (list with project validate)"
                    )
                );
            }
            out
        }
        "change.adopt" => {
            let pr = &v["pr"];
            let mut out = if v["created"].as_bool() == Some(true) {
                dm_core::tr!(
                    "PR #{} を {} として取り込みました（系列 {}、{} → {}、コミット {} 件）\n  {}\n",
                    "Adopted PR #{} as {} (line {}, {} → {}, {} commits)\n  {}\n",
                    s(&pr["id"]),
                    s(&v["change"]),
                    s(&v["line"]),
                    s(&pr["source_branch"]),
                    s(&pr["target_branch"]),
                    v["commits"].as_array().map_or(0, Vec::len),
                    s(&v["title"]),
                )
            } else {
                format!("{}\n", s(&v["message"]))
            };
            for w in v["warnings"].as_array().into_iter().flatten() {
                let _ = writeln!(out, "{}", dm_core::tr!("  注意: {}", "  Warning: {}", s(w)));
            }
            if let Some(n) = v["next"].as_str() {
                let _ = writeln!(out, "{}", dm_core::tr!("次: {n}", "Next: {n}"));
            }
            out
        }
        "ledger.verify" => {
            let rows: Vec<Vec<String>> = v
                .as_array()
                .into_iter()
                .flatten()
                .map(|l| {
                    vec![
                        s(&l["system"]),
                        if l["ok"].as_bool() == Some(true) { "OK".into() } else { "NG".into() },
                        s(&l["entries"]),
                        if l["error"].is_null() {
                            format!("{} {}", s(&l["last"]["op"]), s(&l["last"]["at"]))
                        } else {
                            s(&l["error"])
                        },
                    ]
                })
                .collect();
            table(&["SYSTEM", "CHAIN", "ENTRIES", "LAST / ERROR"], rows)
        }
        "project.update" | "system.create" | "system.update" | "system.delete" | "forge.create" | "forge.update"
        | "forge.delete" | "source.create" | "source.update" | "source.delete" | "env.create" | "env.update"
        | "env.order" | "env.delete" | "deploy.update" | "deploy.delete" | "registry.create" | "registry.update"
        | "registry.delete" | "channel.create" | "channel.update" | "channel.delete" | "line.create"
        | "line.update" | "line.delete" | "artifact.create" | "artifact.update" | "artifact.delete" => {
            let what = match op {
                "project.update" => dm_core::tr!(
                    "プロジェクト {} の設定を変更しました",
                    "Updated the settings of project {}",
                    s(&v["project"])
                ),
                "system.create" => dm_core::tr!(
                    "システム {} を追加しました（{}）",
                    "Added system {} ({})",
                    s(&v["system"]),
                    s(&v["path"])
                ),
                "system.update" => dm_core::tr!(
                    "システム {} の設定を変更しました",
                    "Updated the settings of system {}",
                    s(&v["system"])
                ),
                "system.delete" => dm_core::tr!("システム {} を削除しました", "Deleted system {}", s(&v["system"])),
                "forge.create" => {
                    dm_core::tr!(
                        "git ホスティングとの接続 {} を追加しました（{}）",
                        "Added git hosting connection {} ({})",
                        s(&v["forge"]),
                        s(&v["path"])
                    )
                }
                "forge.update" => dm_core::tr!(
                    "git ホスティングとの接続 {} を変更しました",
                    "Updated git hosting connection {}",
                    s(&v["forge"])
                ),
                "forge.delete" => dm_core::tr!(
                    "git ホスティングとの接続 {} を削除しました",
                    "Deleted git hosting connection {}",
                    s(&v["forge"])
                ),
                "source.create" => {
                    dm_core::tr!(
                        "システム {} のソース管理に {} を連携しました",
                        "Linked {1} to the source control of system {0}",
                        s(&v["system"]),
                        s(&v["source"])
                    )
                }
                "source.update" => {
                    dm_core::tr!(
                        "システム {} のソース {} の連携を変更しました",
                        "Updated source {1} of system {0}",
                        s(&v["system"]),
                        s(&v["source"])
                    )
                }
                "source.delete" => {
                    dm_core::tr!(
                        "システム {} のソース管理から {} を外しました",
                        "Unlinked {1} from the source control of system {0}",
                        s(&v["system"]),
                        s(&v["source"])
                    )
                }
                "env.create" => {
                    let mut t = dm_core::tr!(
                        "環境 {} を追加しました（並び: {}）",
                        "Added environment {} (order: {})",
                        s(&v["env"]),
                        join(&v["order"], " → ")
                    );
                    let skipped = join(&v["not_added_to"], ", ");
                    if !skipped.is_empty() {
                        t.push_str(&dm_core::tr!(
                            "。使う環境を指定しているシステム（{skipped}）には加えていません",
                            ". Not added to systems that specify their environments ({skipped})"
                        ));
                    }
                    t
                }
                "env.update" => {
                    dm_core::tr!("環境 {} の設定を変更しました", "Updated the settings of environment {}", s(&v["env"]))
                }
                "env.order" => dm_core::tr!(
                    "環境の並びを {} にしました",
                    "Set the environment order to {}",
                    join(&v["order"], " → ")
                ),
                "env.delete" => dm_core::tr!("環境 {} を削除しました", "Deleted environment {}", s(&v["env"])),
                "deploy.update" => dm_core::tr!(
                    "システム {} の環境 {} のデプロイ管理を{}しました",
                    "{2} the deployment of system {0} to environment {1}",
                    s(&v["system"]),
                    s(&v["env"]),
                    if v["created"].as_bool() == Some(true) {
                        dm_core::text!("設定", "Configured").get()
                    } else {
                        dm_core::text!("変更", "Updated").get()
                    }
                ),
                "deploy.delete" => {
                    dm_core::tr!(
                        "システム {} の環境 {} のデプロイ管理を外しました",
                        "Removed the deployment of system {} to environment {}",
                        s(&v["system"]),
                        s(&v["env"])
                    )
                }
                "registry.create" => dm_core::tr!(
                    "レジストリ {} を追加しました（{}）",
                    "Added registry {} ({})",
                    s(&v["registry"]),
                    s(&v["path"])
                ),
                "registry.update" => {
                    dm_core::tr!("レジストリ {} を変更しました", "Updated registry {}", s(&v["registry"]))
                }
                "registry.delete" => {
                    dm_core::tr!("レジストリ {} を削除しました", "Deleted registry {}", s(&v["registry"]))
                }
                "channel.create" => dm_core::tr!(
                    "Maven の置き場 {} を追加しました（{}）",
                    "Added Maven repository {} ({})",
                    s(&v["channel"]),
                    s(&v["path"])
                ),
                "channel.update" => {
                    dm_core::tr!("Maven の置き場 {} を変更しました", "Updated Maven repository {}", s(&v["channel"]))
                }
                "channel.delete" => {
                    dm_core::tr!("Maven の置き場 {} を削除しました", "Deleted Maven repository {}", s(&v["channel"]))
                }
                "line.create" => {
                    let mut t = dm_core::tr!(
                        "システム {} に系列 {} を追加しました",
                        "Added line {1} to system {0}",
                        s(&v["system"]),
                        s(&v["line"])
                    );
                    let replaced = join(&v["implicit_replaced"], ", ");
                    if !replaced.is_empty() {
                        t.push_str(&dm_core::tr!(
                            "。リポジトリごとの暗黙の系列（{replaced}）は使わなくなります",
                            ". The implicit per-repository lines ({replaced}) are no longer used"
                        ));
                    }
                    t
                }
                "line.update" => dm_core::tr!(
                    "システム {} の系列 {} を変更しました",
                    "Updated line {1} of system {0}",
                    s(&v["system"]),
                    s(&v["line"])
                ),
                "line.delete" => dm_core::tr!(
                    "システム {} から系列 {} を削除しました",
                    "Deleted line {1} from system {0}",
                    s(&v["system"]),
                    s(&v["line"])
                ),
                "artifact.create" => {
                    dm_core::tr!(
                        "系列 {} に成果物 {} を追加しました",
                        "Added artifact {1} to line {0}",
                        s(&v["line"]),
                        s(&v["artifact"])
                    )
                }
                "artifact.update" => {
                    dm_core::tr!(
                        "系列 {} の成果物 {} を変更しました",
                        "Updated artifact {1} of line {0}",
                        s(&v["line"]),
                        s(&v["artifact"])
                    )
                }
                _ => dm_core::tr!(
                    "系列 {} から成果物 {} を外しました",
                    "Removed artifact {1} from line {0}",
                    s(&v["line"]),
                    s(&v["artifact"])
                ),
            };
            let changed: Vec<String> = v["changed"].as_array().into_iter().flatten().map(s).collect();
            let mut out = if v.get("changed").is_some() && changed.is_empty() {
                dm_core::text!(
                    "変更はありません
",
                    "No changes\n"
                )
                .get()
                .to_string()
            } else if changed.is_empty() {
                format!(
                    "{what}
"
                )
            } else {
                format!(
                    "{what}: {}
",
                    changed.join(", ")
                )
            };
            let c = &v["commit"];
            if c["git"].as_bool() == Some(false) {
                let _ = writeln!(out, "  {}", s(&c["note"]));
            } else if let Some(id) = c["id"].as_str() {
                let _ = writeln!(out, "{}", dm_core::tr!("  コミット {}", "  commit {}", &id[..id.len().min(10)]));
            }
            out
        }
        "forge.test" | "source.test" | "deploy.test" => {
            let mut out = String::new();
            if op == "deploy.test" {
                let _ = writeln!(
                    out,
                    "{}",
                    dm_core::tr!(
                        "反映先: {}（{}）",
                        "Target: {} ({})",
                        s(&v["repo"]),
                        if v["mode"] == "tag" { format!("tag {}", s(&v["tag_pattern"])) } else { s(&v["mode"]) }
                    )
                );
            }
            let c = &v["credential"];
            let _ = writeln!(
                out,
                "{}",
                dm_core::tr!("資格情報（{}）: {}", "Credentials ({}): {}", s(&c["method"]), s(&c["message"]))
            );
            let r = if op == "forge.test" { &v["repository"] } else { v };
            if !r.is_null() {
                let _ = writeln!(out, "{}", dm_core::tr!("リポジトリ: {}", "Repository: {}", s(&r["url"])));
                if r["ok"].as_bool() == Some(true) {
                    let _ = writeln!(
                        out,
                        "{}",
                        dm_core::tr!(
                            "  読めました: 既定のブランチ {}、ブランチ {} 本、タグ {} 個",
                            "  Readable: default branch {}, {} branches, {} tags",
                            s(&r["default_branch"]),
                            s(&r["branches"]),
                            s(&r["tags"])
                        )
                    );
                    if r["branch"]["exists"].as_bool() == Some(false) {
                        let _ = writeln!(
                            out,
                            "{}",
                            dm_core::tr!(
                                "  ブランチ {} はありません",
                                "  Branch {} does not exist",
                                s(&r["branch"]["name"])
                            )
                        );
                    }
                } else {
                    let _ = writeln!(out, "{}", dm_core::tr!("  読めません: {}", "  Cannot read: {}", s(&r["error"])));
                }
                let pr = &r["pull_requests"];
                if let Some(n) = pr["open"].as_u64() {
                    let _ = writeln!(out, "{}", dm_core::tr!("  開いている PR {n} 件", "  {n} open PRs"));
                } else if !pr["error"].is_null() {
                    let _ = writeln!(
                        out,
                        "{}",
                        dm_core::tr!("  PR を読めません: {}", "  Cannot read PRs: {}", s(&pr["error"]))
                    );
                } else if !pr["message"].is_null() {
                    let _ = writeln!(out, "  {}", s(&pr["message"]));
                }
            }
            out
        }
        "registry.test" | "channel.test" => {
            let mut out = String::new();
            if !v["credential"].is_null() {
                let c = &v["credential"];
                let _ = writeln!(
                    out,
                    "{}",
                    dm_core::tr!("資格情報（{}）: {}", "Credentials ({}): {}", s(&c["method"]), s(&c["message"]))
                );
            }
            let _ = writeln!(out, "{}", dm_core::tr!("置き場: {}", "Store: {}", s(&v["url"])));
            if !v["message"].is_null() {
                let _ = writeln!(out, "  {}", s(&v["message"]));
            }
            let t = &v["artifact"];
            if !t.is_null() {
                if t["ok"].as_bool() == Some(true) {
                    let (n, names) = if op == "registry.test" {
                        (dm_core::tr!("タグ {} 個", "{} tags", s(&t["tags"])), &t["tag_names"])
                    } else {
                        (dm_core::tr!("版 {} 個", "{} versions", s(&t["versions"])), &t["version_names"])
                    };
                    let first: Vec<String> = names.as_array().into_iter().flatten().take(8).map(s).collect();
                    let _ = writeln!(
                        out,
                        "{}",
                        dm_core::tr!("  読めました: {n}（{} …）", "  Readable: {n} ({} …)", first.join(", "))
                    );
                } else {
                    let _ = writeln!(out, "{}", dm_core::tr!("  読めません: {}", "  Cannot read: {}", s(&t["error"])));
                }
            }
            out
        }
        "publish.run" if v["dry_run"].as_bool() == Some(true) => {
            let mut out = dm_core::tr!(
                "{} → {}: {}（承認 {} / {}）\n",
                "{} → {}: {} (approvals {} / {})\n",
                s(&v["change"]),
                s(&v["env"]),
                if v["ready"].as_bool() == Some(true) {
                    dm_core::text!("反映できます", "can be published").get()
                } else {
                    dm_core::text!("反映できません", "cannot be published").get()
                },
                s(&v["approvals"]),
                s(&v["required_approvals"])
            );
            for b in v["blockers"].as_array().into_iter().flatten() {
                let _ = writeln!(out, "  - {}", s(b));
            }
            out
        }
        _ => {
            let mut out = String::new();
            generic(v, 0, &mut out);
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_wide_characters() {
        assert_eq!(width("abc"), 3);
        assert_eq!(width("環境"), 4);
        assert_eq!(truncate("あいうえお", 6), "あい…");
        assert_eq!(pad("環", 4), "環  ");
    }

    #[test]
    fn renders_generic_values() {
        let v = serde_json::json!({ "a": 1, "b": { "c": [1, 2] }, "d": [{ "e": "x" }] });
        let out = render("unknown.op", &v);
        assert!(out.contains("a: 1"));
        assert!(out.contains("b:\n  c: 1, 2"));
        assert!(out.contains("- e: x"), "{out}");
    }
}
