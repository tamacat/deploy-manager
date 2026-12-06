//! M2: スナップショット間の差（更新の履歴）。
//!
//! 2 つのスナップショットを比べ、系列の HEAD・リリース・CI・PR・上流の版・成果物（Maven の最新、
//! イメージの最新の版のタグ、動くタグの向き先）と、リポジトリのブランチ・タグの変化を並べる。

use serde_json::{Value, json};
use std::collections::BTreeMap;

/// 一覧に挙げる数
const LIST_LIMIT: usize = 10;

fn str_of(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

fn short(s: &str) -> &str {
    s.get(..8).unwrap_or(s)
}

fn change(
    app: &Value,
    line: Option<&Value>,
    repo: Option<&Value>,
    kind: &str,
    message: String,
    from: Value,
    to: Value,
) -> Value {
    let mut v = json!({ "system": app, "kind": kind, "message": message, "from": from, "to": to });
    if let Some(l) = line {
        v["line"] = l.clone();
    }
    if let Some(r) = repo {
        v["repo"] = r.clone();
    }
    v
}

fn index<'a>(snap: &'a Value, list: &str, key: &str) -> BTreeMap<(String, String), &'a Value> {
    snap[list]
        .as_array()
        .into_iter()
        .flatten()
        .map(|x| ((str_of(&x["system"]).to_string(), str_of(&x[key]).to_string()), x))
        .collect()
}

/// `from` から `to` への変化。
pub fn diff(from: &Value, to: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    let (la, lb) = (index(from, "lines", "line"), index(to, "lines", "line"));
    for (k, b) in &lb {
        let Some(a) = la.get(k) else {
            out.push(change(
                &b["system"],
                Some(&b["line"]),
                None,
                "line_added",
                dm_core::text!("系列が増えました", "Line added").get().into(),
                Value::Null,
                Value::Null,
            ));
            continue;
        };
        diff_line(a, b, &mut out);
    }
    for (k, a) in &la {
        if !lb.contains_key(k) {
            out.push(change(
                &a["system"],
                Some(&a["line"]),
                None,
                "line_removed",
                dm_core::text!("系列が無くなりました", "Line removed").get().into(),
                Value::Null,
                Value::Null,
            ));
        }
    }
    let (ra, rb) = (index(from, "repos", "repo"), index(to, "repos", "repo"));
    for (k, b) in &rb {
        if let Some(a) = ra.get(k) {
            diff_repo(a, b, &mut out);
        }
    }
    out
}

fn diff_line(a: &Value, b: &Value, out: &mut Vec<Value>) {
    let (app, line) = (&b["system"], Some(&b["line"]));
    let mut push = |kind: &str, message: String, from: Value, to: Value| {
        out.push(change(app, line, None, kind, message, from, to))
    };

    let (ha, hb) = (str_of(&a["head"]["commit"]), str_of(&b["head"]["commit"]));
    if ha != hb && !hb.is_empty() {
        push(
            "head",
            dm_core::tr!(
                "HEAD が {} → {}（{}）",
                "HEAD {} → {} ({})",
                short(ha),
                short(hb),
                str_of(&b["head"]["subject"])
            ),
            json!(ha),
            json!(hb),
        );
    }
    let (ta, tb) = (&a["release"]["tag"], &b["release"]["tag"]);
    if ta != tb && !tb.is_null() {
        push(
            "release",
            dm_core::tr!(
                "リリース {}（前回 {}）",
                "Release {} (previously {})",
                str_of(tb),
                if ta.is_null() { dm_core::text!("なし", "none").get() } else { str_of(ta) }
            ),
            ta.clone(),
            tb.clone(),
        );
    }
    let (ca, cb) = (&a["ci"]["state"], &b["ci"]["state"]);
    if ca != cb && !ca.is_null() && !cb.is_null() {
        push("ci", dm_core::tr!("CI が {} → {}", "CI {} → {}", str_of(ca), str_of(cb)), ca.clone(), cb.clone());
    }

    // PR
    let prs = |v: &Value| -> BTreeMap<String, String> {
        v["pull_requests"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|p| (str_of(&p["id"]).to_string(), str_of(&p["title"]).to_string()))
            .collect()
    };
    let (pa, pb) = (prs(a), prs(b));
    // 前回が no_network などで PR を集めていない場合は比べない
    if a["pull_requests"].is_array() && b["pull_requests"].is_array() {
        for (id, title) in pb.iter().filter(|(id, _)| !pa.contains_key(*id)) {
            push(
                "pr_opened",
                dm_core::tr!("PR #{id} が開かれました（{title}）", "PR #{id} opened ({title})"),
                Value::Null,
                json!(id),
            );
        }
        for (id, title) in pa.iter().filter(|(id, _)| !pb.contains_key(*id)) {
            push(
                "pr_closed",
                dm_core::tr!("PR #{id} が閉じられました（{title}）", "PR #{id} closed ({title})"),
                json!(id),
                Value::Null,
            );
        }
    }

    // 上流の版
    let ups = |v: &Value| -> BTreeMap<String, Value> {
        v["upstream"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|u| Some((u["name"].as_str()?.to_string(), u.get("value")?.clone())))
            .collect()
    };
    let (ua, ub) = (ups(a), ups(b));
    for (name, vb) in &ub {
        if let Some(va) = ua.get(name)
            && va != vb
        {
            push(
                "upstream",
                dm_core::tr!("上流 {name} が {} → {}", "Upstream {name} {} → {}", str_of(va), str_of(vb)),
                va.clone(),
                vb.clone(),
            );
        }
    }
    // 上流で出た新しい版
    let latest = |v: &Value| -> BTreeMap<String, Value> {
        v["upstream"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|u| Some((u["name"].as_str()?.to_string(), u.get("latest")?.clone())))
            .collect()
    };
    let (xa, xb) = (latest(a), latest(b));
    for (name, vb) in &xb {
        if let Some(va) = xa.get(name)
            && va != vb
        {
            push(
                "upstream_release",
                dm_core::tr!(
                    "上流 {name} の新しい版 {}（前回 {}）",
                    "New version {} of upstream {name} (previously {})",
                    str_of(vb),
                    str_of(va)
                ),
                va.clone(),
                vb.clone(),
            );
        }
    }

    // 成果物
    let arts = |v: &Value| -> BTreeMap<String, Value> {
        v["artifacts"].as_array().into_iter().flatten().map(|x| (str_of(&x["id"]).to_string(), x.clone())).collect()
    };
    let (aa, ab) = (arts(a), arts(b));
    for (id, xb) in &ab {
        let Some(xa) = aa.get(id) else { continue };
        if xa.get("note").is_some() || xb.get("note").is_some() {
            continue;
        }
        let (va, vb) = match str_of(&xb["kind"]) {
            "maven" => (xa["latest"].clone(), xb["latest"].clone()),
            _ => (xa["version_tags"][0]["tag"].clone(), xb["version_tags"][0]["tag"].clone()),
        };
        if va != vb && !vb.is_null() {
            push(
                "artifact",
                dm_core::tr!("{id} の最新が {} → {}", "Latest of {id} {} → {}", str_of(&va), str_of(&vb)),
                va,
                vb,
            );
        }
        let moving = |x: &Value| -> BTreeMap<String, Value> {
            x["moving_tags"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|m| (str_of(&m["tag"]).to_string(), m.clone()))
                .collect()
        };
        let (ma, mb) = (moving(xa), moving(xb));
        for (tag, mb) in &mb {
            let Some(ma) = ma.get(tag) else { continue };
            if ma["digest"] != mb["digest"] && !mb["digest"].is_null() {
                let to = |m: &Value| {
                    m["points_to"]
                        .as_array()
                        .and_then(|p| p.first())
                        .map(|t| str_of(t).to_string())
                        .unwrap_or_else(|| short(str_of(&m["digest"]).trim_start_matches("sha256:")).to_string())
                };
                push(
                    "moving_tag",
                    dm_core::tr!("{id}:{tag} が {} → {}", "{id}:{tag} {} → {}", to(ma), to(mb)),
                    ma["digest"].clone(),
                    mb["digest"].clone(),
                );
            }
        }
    }
}

fn diff_repo(a: &Value, b: &Value, out: &mut Vec<Value>) {
    let names = |v: &Value| -> Vec<String> {
        v["branches"].as_array().into_iter().flatten().map(|x| str_of(&x["name"]).to_string()).collect()
    };
    if a.get("branches").is_none() || b.get("branches").is_none() {
        return;
    }
    let (na, nb) = (names(a), names(b));
    let added: Vec<&String> = nb.iter().filter(|n| !na.contains(n)).collect();
    let removed: Vec<&String> = na.iter().filter(|n| !nb.contains(n)).collect();
    let list = |v: &[&String]| {
        let mut s = v.iter().take(LIST_LIMIT).map(|x| x.as_str()).collect::<Vec<_>>().join(", ");
        if v.len() > LIST_LIMIT {
            s.push_str(" …");
        }
        s
    };
    if !added.is_empty() {
        out.push(change(
            &b["system"],
            None,
            Some(&b["repo"]),
            "branches_added",
            dm_core::tr!("ブランチが {} 本増えました: {}", "{} branches added: {}", added.len(), list(&added)),
            Value::Null,
            json!(added),
        ));
    }
    if !removed.is_empty() {
        out.push(change(
            &b["system"],
            None,
            Some(&b["repo"]),
            "branches_removed",
            dm_core::tr!(
                "ブランチが {} 本無くなりました: {}",
                "{} branches removed: {}",
                removed.len(),
                list(&removed)
            ),
            json!(removed),
            Value::Null,
        ));
    }
    if let (Some(ta), Some(tb)) = (a["tags"].as_u64(), b["tags"].as_u64())
        && ta != tb
    {
        out.push(change(
            &b["system"],
            None,
            Some(&b["repo"]),
            "tags",
            dm_core::tr!("タグが {ta} → {tb}", "Tags {ta} → {tb}"),
            json!(ta),
            json!(tb),
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diffs_lines_and_repos() {
        let a = json!({
            "lines": [
                { "system": "h", "line": "1.7", "head": { "commit": "aaaaaaaa1" }, "release": { "tag": "v1.7.0" },
                  "ci": { "state": "success" }, "pull_requests": [{ "id": "5", "title": "bump" }],
                  "upstream": [{ "name": "z", "value": "7.0.31", "latest": "7.0.31" }],
                  "artifacts": [
                    { "id": "jar", "kind": "maven", "latest": "1.7.0" },
                    { "id": "img", "kind": "image", "version_tags": [{ "tag": "1.7.0" }],
                      "moving_tags": [{ "tag": "latest", "digest": "d0", "points_to": ["1.7.0"] }] }
                  ] },
                { "system": "h", "line": "old" }
            ],
            "repos": [{ "system": "h", "repo": "r", "branches": [{ "name": "main" }, { "name": "dependabot/a" }], "tags": 3 }]
        });
        let b = json!({
            "lines": [
                { "system": "h", "line": "1.7", "head": { "commit": "bbbbbbbb2", "subject": "fix" }, "release": { "tag": "v1.7.1" },
                  "ci": { "state": "failure" }, "pull_requests": [{ "id": "6", "title": "docs" }],
                  "upstream": [{ "name": "z", "value": "7.0.32", "latest": "7.0.33" }],
                  "artifacts": [
                    { "id": "jar", "kind": "maven", "latest": "1.7.1" },
                    { "id": "img", "kind": "image", "version_tags": [{ "tag": "1.7.1" }],
                      "moving_tags": [{ "tag": "latest", "digest": "d1", "points_to": ["1.7.1"] }] }
                  ] },
                { "system": "h", "line": "2.0" }
            ],
            "repos": [{ "system": "h", "repo": "r", "branches": [{ "name": "main" }, { "name": "v2.0" }], "tags": 4 }]
        });
        let d = diff(&a, &b);
        let kinds: Vec<&str> = d.iter().map(|c| str_of(&c["kind"])).collect();
        for k in [
            "head",
            "release",
            "ci",
            "pr_opened",
            "pr_closed",
            "upstream",
            "upstream_release",
            "artifact",
            "moving_tag",
            "line_added",
            "line_removed",
            "branches_added",
            "branches_removed",
            "tags",
        ] {
            assert!(kinds.contains(&k), "{k} が無い: {kinds:?}");
        }
        assert_eq!(kinds.iter().filter(|k| **k == "artifact").count(), 2);
        let mv = d.iter().find(|c| c["kind"] == "moving_tag").unwrap();
        assert_eq!(mv["message"], "img:latest が 1.7.0 → 1.7.1");
        // 同じものどうしは差が無い
        assert!(diff(&b, &b).is_empty());
    }
}
