//! 環境ごとの設定（docs/design.md 5.3、5.4）。
//!
//! - `systems/<system>/config/base/` に `config/overlays/<env>/` を重ねて、環境の設定を作る
//! - キーの属性（`config.schema.toml`）で、環境依存（`env_specific`）・シークレット（`secret`）・
//!   一致すべき環境（`must_equal`）を判定する
//! - 環境差分を「素の差分」「正規化差分（環境依存とシークレットを除く）」で返す
//!
//! シークレットの値は返さない。参照（`aws-sm://` など）はそのまま、平文は伏せ字にして指摘する。

pub mod parse;

use dm_core::model::{KeyAttr, SchemaFile};
use dm_core::project::App;
use dm_core::{Error, Result};
use parse::Format;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

/// シークレットの参照として扱う接頭辞（docs/design.md 5.4）。
pub const SECRET_REF_SCHEMES: &[&str] = &["aws-sm://", "aws-ssm://", "azure-kv://", "sops://", "vault://", "env://"];

const MASK: &str = "********";

/// 設定の 1 項目の位置（ファイル + キー）。テキストとして扱うファイルのキーは空文字列。
#[derive(Serialize, Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct KeyPath {
    pub file: String,
    pub key: String,
}

impl KeyPath {
    pub fn display(&self) -> String {
        if self.key.is_empty() {
            dm_core::tr!("{}（内容）", "{} (content)", self.file)
        } else {
            format!("{}:{}", self.file, self.key)
        }
    }
}

#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct Value {
    pub value: String,
    /// `base` / `overlay`
    pub origin: &'static str,
}

/// 環境の設定（重ね合わせた結果）。
#[derive(Debug, Clone, Default)]
pub struct ConfigSet {
    pub entries: BTreeMap<KeyPath, Value>,
    /// 読み込みの注意（構造化形式で読めずテキストとして扱った、など）
    pub warnings: Vec<String>,
}

/// キーの分類。
#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum KeyClass {
    Normal,
    EnvSpecific,
    Secret,
}

/// ディレクトリ配下の設定ファイルを読む（`origin` を付ける）。
fn load_dir(dir: &Path, origin: &'static str, out: &mut ConfigSet) -> Result<()> {
    if !dir.is_dir() {
        return Ok(());
    }
    let mut files = Vec::new();
    collect_files(dir, dir, &mut files)?;
    files.sort();
    for rel in files {
        let path = dir.join(&rel);
        let text = fs::read_to_string(&path).map_err(|e| Error::io_at(&path, e))?;
        let mut format = Format::detect(&rel);
        let map = match parse::parse(format, &text) {
            Ok(m) => m,
            Err(e) => {
                out.warnings
                    .push(dm_core::tr!("{rel}: {e}（テキストとして比較します）", "{rel}: {e} (compared as text)"));
                format = Format::Text;
                parse::parse(Format::Text, &text).unwrap_or_default()
            }
        };
        if format.is_structured() {
            // 構造化形式は同じファイルのキー単位で上書きする
            for (key, value) in map {
                out.entries.insert(KeyPath { file: rel.clone(), key }, Value { value, origin });
            }
        } else {
            // テキストはファイル全体を置き換える
            out.entries.retain(|k, _| k.file != rel);
            for (key, value) in map {
                out.entries.insert(KeyPath { file: rel.clone(), key }, Value { value, origin });
            }
        }
    }
    Ok(())
}

fn collect_files(root: &Path, dir: &Path, out: &mut Vec<String>) -> Result<()> {
    for entry in fs::read_dir(dir).map_err(|e| Error::io_at(dir, e))? {
        let entry = entry.map_err(|e| Error::io_at(dir, e))?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if matches!(name.as_str(), ".git" | ".gitkeep" | ".DS_Store") {
            continue;
        }
        if path.is_dir() {
            collect_files(root, &path, out)?;
        } else if let Ok(rel) = path.strip_prefix(root) {
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
    Ok(())
}

/// システムの環境の設定を作る（base + overlay）。
pub fn resolve(app: &App, env: &str) -> Result<ConfigSet> {
    if !app.envs.iter().any(|e| e == env) {
        return Err(Error::not_found(dm_core::tr!(
            "システム {} に環境 {env} はありません",
            "System {} has no environment {env}",
            app.id
        )));
    }
    let mut set = ConfigSet::default();
    load_dir(&app.config_base_dir(), "base", &mut set)?;
    load_dir(&app.config_overlay_dir(env), "overlay", &mut set)?;
    Ok(set)
}

/// `*` だけを使うワイルドカード一致。
fn wildcard(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti, mut star, mut mark) = (0, 0, None, 0);
    while ti < t.len() {
        if pi < p.len() && p[pi] != '*' && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

/// キーの属性を引く（複数のパターンに一致した場合は属性を合わせる）。
pub fn attrs_for(schema: &SchemaFile, kp: &KeyPath) -> KeyAttr {
    let mut out = KeyAttr::default();
    for (pattern, attr) in &schema.keys {
        let hit = match pattern.split_once(':') {
            Some((file, key)) => wildcard(file, &kp.file) && wildcard(key, &kp.key),
            None => wildcard(pattern, &kp.key),
        };
        if hit {
            out.env_specific |= attr.env_specific;
            out.secret |= attr.secret;
            for e in &attr.must_equal {
                if !out.must_equal.contains(e) {
                    out.must_equal.push(e.clone());
                }
            }
        }
    }
    out
}

pub fn classify(attr: &KeyAttr) -> KeyClass {
    if attr.secret {
        KeyClass::Secret
    } else if attr.env_specific {
        KeyClass::EnvSpecific
    } else {
        KeyClass::Normal
    }
}

pub fn is_secret_ref(value: &str) -> bool {
    SECRET_REF_SCHEMES.iter().any(|s| value.starts_with(s))
}

/// 表示用の値。シークレットは参照ならそのまま、平文なら伏せ字。長いテキストは要約する。
pub fn display_value(kp: &KeyPath, value: &str, class: KeyClass) -> String {
    if class == KeyClass::Secret && !is_secret_ref(value) {
        return MASK.to_string();
    }
    if kp.key.is_empty() {
        let lines = value.lines().count();
        let hash = dm_core::id::sha256_hex(value.as_bytes());
        return dm_core::tr!("sha256:{}（{lines} 行）", "sha256:{} ({lines} lines)", &hash[..12]);
    }
    value.to_string()
}

/// 環境の設定の表示用の一覧。
#[derive(Serialize, Debug, Clone)]
pub struct ShownEntry {
    pub file: String,
    pub key: String,
    pub value: String,
    pub origin: &'static str,
    pub class: KeyClass,
}

pub fn show(app: &App, env: &str) -> Result<(Vec<ShownEntry>, Vec<String>)> {
    let set = resolve(app, env)?;
    let entries = set
        .entries
        .iter()
        .map(|(kp, v)| {
            let class = classify(&attrs_for(&app.schema, kp));
            ShownEntry {
                file: kp.file.clone(),
                key: kp.key.clone(),
                value: display_value(kp, &v.value, class),
                origin: v.origin,
                class,
            }
        })
        .collect();
    Ok((entries, set.warnings))
}

/// 差分のビュー。
#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum View {
    /// 環境間の全差分
    Raw,
    /// 環境依存とシークレットを除いた差分（意図しない環境差の検出）
    Normalized,
}

impl View {
    pub fn parse(s: &str) -> Option<View> {
        match s {
            "raw" => Some(View::Raw),
            "normalized" => Some(View::Normalized),
            _ => None,
        }
    }
}

#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct DiffEntry {
    pub file: String,
    pub key: String,
    /// `added`（to にだけある）/ `removed`（from にだけある）/ `changed`
    pub status: &'static str,
    pub from: Option<String>,
    pub to: Option<String>,
    pub class: KeyClass,
}

#[derive(Serialize, Debug, Clone)]
pub struct EnvDiff {
    #[serde(rename = "system", alias = "app")]
    pub app: String,
    pub from: String,
    pub to: String,
    pub view: View,
    pub entries: Vec<DiffEntry>,
    /// 正規化で除いた差分の数（環境依存・シークレット）
    pub excluded: usize,
    pub warnings: Vec<String>,
}

/// 2 つの環境の設定の差分。
pub fn diff(app: &App, from: &str, to: &str, view: View) -> Result<EnvDiff> {
    let a = resolve(app, from)?;
    let b = resolve(app, to)?;
    let keys: BTreeSet<&KeyPath> = a.entries.keys().chain(b.entries.keys()).collect();
    let mut entries = Vec::new();
    let mut excluded = 0;
    for kp in keys {
        let va = a.entries.get(kp).map(|v| v.value.as_str());
        let vb = b.entries.get(kp).map(|v| v.value.as_str());
        if va == vb {
            continue;
        }
        let class = classify(&attrs_for(&app.schema, kp));
        if view == View::Normalized && class != KeyClass::Normal {
            excluded += 1;
            continue;
        }
        let status = match (va, vb) {
            (None, Some(_)) => "added",
            (Some(_), None) => "removed",
            _ => "changed",
        };
        entries.push(DiffEntry {
            file: kp.file.clone(),
            key: kp.key.clone(),
            status,
            from: va.map(|v| display_value(kp, v, class)),
            to: vb.map(|v| display_value(kp, v, class)),
            class,
        });
    }
    let mut warnings: Vec<String> = a.warnings.iter().map(|w| format!("{from}: {w}")).collect();
    warnings.extend(b.warnings.iter().map(|w| format!("{to}: {w}")));
    Ok(EnvDiff { app: app.id.clone(), from: from.into(), to: to.into(), view, entries, excluded, warnings })
}

/// 設定の検査で見つかった問題。
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct CheckIssue {
    /// `must_equal` / `plain_secret`
    pub rule: &'static str,
    pub file: String,
    pub key: String,
    pub message: String,
    /// 環境 → 表示用の値
    pub values: BTreeMap<String, String>,
}

/// 設定の検査: 一致すべき環境間の不一致、シークレットの平文。
pub fn check(app: &App) -> Result<Vec<CheckIssue>> {
    let mut sets = BTreeMap::new();
    for env in &app.envs {
        sets.insert(env.clone(), resolve(app, env)?);
    }
    let keys: BTreeSet<&KeyPath> = sets.values().flat_map(|s| s.entries.keys()).collect();
    let mut issues = Vec::new();
    for kp in keys {
        let attr = attrs_for(&app.schema, kp);
        let class = classify(&attr);
        if attr.secret {
            for (env, set) in &sets {
                if let Some(v) = set.entries.get(kp)
                    && !v.value.is_empty()
                    && !is_secret_ref(&v.value)
                {
                    issues.push(CheckIssue {
                        rule: "plain_secret",
                        file: kp.file.clone(),
                        key: kp.key.clone(),
                        message: dm_core::tr!(
                            "{env}: シークレットが参照ではなく値で書かれています（{} などの参照にしてください）",
                            "{env}: a secret is written as a value, not a reference (use a reference such as {})",
                            SECRET_REF_SCHEMES[0]
                        ),
                        values: BTreeMap::from([(env.clone(), MASK.to_string())]),
                    });
                }
            }
        }
        if attr.must_equal.len() >= 2 {
            let values: BTreeMap<String, Option<&str>> = attr
                .must_equal
                .iter()
                .map(|e| (e.clone(), sets.get(e).and_then(|s| s.entries.get(kp)).map(|v| v.value.as_str())))
                .collect();
            let distinct: BTreeSet<Option<&str>> = values.values().copied().collect();
            if distinct.len() > 1 {
                issues.push(CheckIssue {
                    rule: "must_equal",
                    file: kp.file.clone(),
                    key: kp.key.clone(),
                    message: dm_core::tr!(
                        "{} で値が一致していません",
                        "Values do not match in {}",
                        attr.must_equal.join(" / ")
                    ),
                    values: values
                        .into_iter()
                        .map(|(e, v)| {
                            (
                                e,
                                v.map(|v| display_value(kp, v, class))
                                    .unwrap_or_else(|| dm_core::text!("（なし）", "(none)").get().into()),
                            )
                        })
                        .collect(),
                });
            }
        }
    }
    Ok(issues)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dm_core::project::Project;
    use std::path::PathBuf;

    fn write(root: &Path, rel: &str, text: &str) {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn fixture(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("dm-config-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        write(&root, "project.toml", "id = \"demo\"\nenvironments = [\"dev\", \"stage\", \"prod\"]\n");
        write(&root, "systems/api/system.toml", "");
        write(
            &root,
            "systems/api/config.schema.toml",
            r#"
[keys."db.url"]
env_specific = true
[keys."db.password"]
secret = true
[keys."feature.*"]
must_equal = ["stage", "prod"]
[keys."nginx.conf:"]
env_specific = false
"#,
        );
        write(
            &root,
            "systems/api/config/base/app.properties",
            "db.url=jdbc:dev\ndb.password=aws-sm://dev/db\nfeature.x=on\npool=10\n",
        );
        write(&root, "systems/api/config/base/nginx.conf", "worker 1;\n");
        write(&root, "systems/api/config/overlays/stage/app.properties", "db.url=jdbc:stage\nfeature.x=off\n");
        write(
            &root,
            "systems/api/config/overlays/prod/app.properties",
            "db.url=jdbc:prod\ndb.password=hunter2\npool=50\nextra=1\n",
        );
        write(&root, "systems/api/config/overlays/prod/nginx.conf", "worker 8;\n");
        root
    }

    #[test]
    fn wildcard_matches() {
        assert!(wildcard("feature.*", "feature.x"));
        assert!(wildcard("*", ""));
        assert!(wildcard("a*b*c", "aXbYc"));
        assert!(!wildcard("a*b", "aXc"));
        assert!(wildcard("db.url", "db.url"));
        assert!(!wildcard("db.url", "db.urls"));
    }

    #[test]
    fn diffs_and_checks() {
        let root = fixture("diff");
        let p = Project::load(&root).unwrap();
        let app = p.app("api").unwrap();

        let raw = diff(app, "stage", "prod", View::Raw).unwrap();
        let keys: Vec<String> = raw.entries.iter().map(|e| format!("{}:{}:{}", e.status, e.file, e.key)).collect();
        assert_eq!(
            keys,
            [
                "changed:app.properties:db.password",
                "changed:app.properties:db.url",
                "added:app.properties:extra",
                "changed:app.properties:feature.x",
                "changed:app.properties:pool",
                "changed:nginx.conf:",
            ]
        );
        // 平文のシークレットは伏せ字、参照はそのまま
        let pw = &raw.entries[0];
        assert_eq!(pw.from.as_deref(), Some("aws-sm://dev/db"));
        assert_eq!(pw.to.as_deref(), Some(MASK));
        assert!(raw.entries[5].to.as_deref().unwrap().starts_with("sha256:"));

        let norm = diff(app, "stage", "prod", View::Normalized).unwrap();
        assert_eq!(norm.excluded, 2);
        assert!(norm.entries.iter().all(|e| e.class == KeyClass::Normal));
        assert_eq!(norm.entries.len(), 4);

        let issues = check(app).unwrap();
        let rules: Vec<(&str, &str)> = issues.iter().map(|i| (i.rule, i.key.as_str())).collect();
        assert!(rules.contains(&("plain_secret", "db.password")), "{rules:?}");
        assert!(rules.contains(&("must_equal", "feature.x")), "{rules:?}");
        assert_eq!(issues.iter().filter(|i| i.rule == "plain_secret").count(), 1);

        let (shown, _) = show(app, "prod").unwrap();
        let pw = shown.iter().find(|e| e.key == "db.password").unwrap();
        assert_eq!(pw.value, MASK);
        assert_eq!(pw.origin, "overlay");
        fs::remove_dir_all(&root).ok();
    }
}
