//! Go の依存が、ビルドの対象（`GOOS/GOARCH`）でバイナリに入るかを確かめる（docs/design.md 8.1）。
//!
//! go.mod には、すべての OS のビルドとテストで使うモジュールが並ぶ。どれがバイナリに入るかは、
//! OS ごとのビルドの条件（`_linux.go`・`//go:build`）と import をたどらないと分からない。
//! Go のツールがあれば、main パッケージから `go list -deps` でたどり、出てこないモジュールの Finding を
//! 成果物に入らない範囲（`not-linked`）にする。Go が無いとき・失敗したときは、Finding を変えない。
//!
//! `go list` は、モジュールのソースが手元に無ければ取得する（GOPROXY。vendor/ があればそれを使う）。

use dm_core::finding::{ComponentRef, Finding, LINKED, NOT_LINKED, NOT_SHIPPED_PRIORITY};
use dm_core::workspace::Workspace;
use dm_core::{Error, Result};
use dm_exec::Tool;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::Path;

pub const TOOL_NAME: &str = "go";

/// ビルドの対象の既定（コンテナのイメージ・サーバー）
pub const DEFAULT_TARGET: &str = "linux/amd64";

/// Go に渡す環境変数（モジュールの取得先・キャッシュ・ツールチェーン）
const GO_ENV: &[&str] = &[
    "GOPATH",
    "GOMODCACHE",
    "GOCACHE",
    "GOENV",
    "GOROOT",
    "GOFLAGS",
    "GOPROXY",
    "GONOPROXY",
    "GOSUMDB",
    "GONOSUMDB",
    "GOPRIVATE",
    "GOINSECURE",
    "GOTOOLCHAIN",
    "XDG_CACHE_HOME",
    "XDG_CONFIG_HOME",
];

/// 1 つの go.mod について確かめた結果（スキャンの結果の入力ごとに残す）。
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct GoBuild {
    /// `GOOS/GOARCH`（どれかに入ればバイナリに入るとみなす）
    #[serde(default, alias = "target", deserialize_with = "dm_core::model::one_or_many")]
    pub targets: Vec<String>,
    /// ビルドタグ
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// たどった main パッケージ
    #[serde(default)]
    pub packages: Vec<String>,
    /// どれかの対象でバイナリに入るモジュールの数（メインのモジュールを除く）
    #[serde(default)]
    pub linked: usize,
    /// go.mod にあるが、バイナリに入らないモジュール（Finding のあるものだけ）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_linked: Vec<String>,
    /// 確かめられなかった理由（このときは Finding を変えない）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

pub fn tool(ws: &Workspace) -> Tool {
    let mut t = Tool::from_def(TOOL_NAME, ws.tool(TOOL_NAME), &ws.dir());
    t.extra_env = GO_ENV.iter().map(|s| s.to_string()).collect();
    t
}

/// `GOOS/GOARCH` を分ける。
pub fn parse_target(s: &str) -> Option<(&str, &str)> {
    let (os, arch) = s.trim().split_once('/')?;
    let ok = |x: &str| !x.is_empty() && x.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    (ok(os) && ok(arch)).then_some((os, arch))
}

/// `go list -json` の 1 パッケージ（使う項目だけ）。
#[derive(Deserialize, Debug, Default)]
#[serde(rename_all = "PascalCase")]
pub struct Package {
    #[serde(default)]
    pub import_path: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub standard: bool,
    pub module: Option<Module>,
    pub error: Option<PackageError>,
}

#[derive(Deserialize, Debug, Default)]
#[serde(rename_all = "PascalCase")]
pub struct Module {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub main: bool,
    pub replace: Option<Box<Module>>,
}

#[derive(Deserialize, Debug, Default)]
#[serde(rename_all = "PascalCase")]
pub struct PackageError {
    #[serde(default)]
    pub err: String,
}

/// `go list -json` の出力（JSON のオブジェクトが続いたもの）を読む。
pub fn parse_list(stdout: &str) -> Result<Vec<Package>> {
    serde_json::Deserializer::from_str(stdout).into_iter::<Package>().collect::<std::result::Result<_, _>>().map_err(
        |e| Error::tool(dm_core::tr!("go list の出力を読めません: {e}", "Cannot read the go list output: {e}")),
    )
}

/// たどったパッケージから、バイナリに入るモジュールのパスを集める（置き換え先も含む。メインのモジュールは除く）。
/// どのモジュールのものか分からないパッケージ（取得できなかったもの）があれば、結果が欠けるのでエラーにする。
pub fn linked_modules(pkgs: &[Package]) -> Result<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    for p in pkgs {
        match &p.module {
            Some(m) => {
                if !m.main {
                    out.insert(m.path.clone());
                    if let Some(r) = &m.replace {
                        out.insert(r.path.clone());
                    }
                }
            }
            None if p.standard => {}
            None => {
                let why = p.error.as_ref().map(|e| e.err.trim()).unwrap_or_default();
                return Err(Error::tool(dm_core::tr!(
                    "パッケージ {} のモジュールが分かりません: {why}",
                    "Cannot tell which module package {} belongs to: {why}",
                    p.import_path
                )));
            }
        }
    }
    Ok(out)
}

/// `module_dir` の go.mod について、`targets` のどれかでビルドしたときにバイナリに入るモジュールを求める
/// （対象ごとの結果を合わせる。1 つでも失敗すれば、結果が欠けるのでエラー）。
/// `packages` が空なら、対象ごとにモジュールのすべての main パッケージからたどる。たどった main パッケージも返す。
pub fn resolve(
    tool: &Tool,
    module_dir: &Path,
    targets: &[String],
    packages: &[String],
    tags: &[String],
) -> Result<(Vec<String>, BTreeSet<String>)> {
    let mut mains = BTreeSet::new();
    let mut modules = BTreeSet::new();
    for target in targets {
        let (m, linked) = resolve_one(tool, module_dir, target, packages, tags)
            .map_err(|e| Error::tool(format!("{target}: {}", e.message)))?;
        mains.extend(m);
        modules.extend(linked);
    }
    Ok((mains.into_iter().collect(), modules))
}

fn resolve_one(
    tool: &Tool,
    module_dir: &Path,
    target: &str,
    packages: &[String],
    tags: &[String],
) -> Result<(Vec<String>, BTreeSet<String>)> {
    let (os, arch) = parse_target(target).ok_or_else(|| {
        Error::invalid(dm_core::tr!(
            "Go のビルドの対象 {target:?} は使えません（GOOS/GOARCH の形。例 linux/amd64）",
            "Go build target {target:?} cannot be used (GOOS/GOARCH, e.g. linux/amd64)"
        ))
    })?;
    let mut tool = tool.clone();
    // cgo のファイルも数える（別の OS 向けに list すると、既定では cgo が無効になる）
    tool.set_env.extend(
        [("GOOS", os), ("GOARCH", arch), ("CGO_ENABLED", "1"), ("GOWORK", "off")]
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string())),
    );
    let tag_arg = format!("-tags={}", tags.join(","));
    let list = |args: &[&str]| -> Result<Vec<Package>> {
        let mut argv: Vec<OsString> = vec!["list".into(), "-e".into()];
        if !tags.is_empty() {
            argv.push(tag_arg.clone().into());
        }
        argv.extend(args.iter().map(OsString::from));
        let out = dm_exec::run(&tool, &argv, Some(module_dir))?;
        if !out.success() {
            return Err(Error::tool(dm_core::tr!(
                "go list に失敗しました: {}",
                "go list failed: {}",
                out.stderr.trim()
            )));
        }
        parse_list(&out.stdout)
    };
    let mains: Vec<String> = if packages.is_empty() {
        list(&["-json=ImportPath,Name", "./..."])?
            .into_iter()
            .filter(|p| p.name == "main")
            .map(|p| p.import_path)
            .collect()
    } else {
        packages.to_vec()
    };
    if mains.is_empty() {
        return Err(Error::not_found(dm_core::text!("main パッケージがありません", "There is no main package").get()));
    }
    let mut args = vec!["-deps", "-json=ImportPath,Standard,Module,Error"];
    args.extend(mains.iter().map(String::as_str));
    let modules = linked_modules(&list(&args)?)?;
    Ok((mains, modules))
}

/// Go の部品のモジュールのパス（purl `pkg:golang/<path>@<version>` から）。
pub fn module_of(c: &ComponentRef) -> Option<String> {
    let rest = c.purl.as_deref()?.strip_prefix("pkg:golang/")?;
    let end = rest.find(['@', '?', '#']).unwrap_or(rest.len());
    Some(rest[..end].replace("%2F", "/").replace("%2f", "/"))
}

/// `source`（go.mod）の Finding に、バイナリに入るかを当てはめる。入らないものは範囲を `not-linked` にして
/// 優先度を後ろへ回す。入らないモジュールのパスを返す。
pub fn apply(findings: &mut [Finding], source: &str, modules: &BTreeSet<String>) -> Vec<String> {
    let mut not_linked = BTreeSet::new();
    for f in findings.iter_mut().filter(|f| f.source == source) {
        let Some(m) = module_of(&f.component) else { continue };
        if modules.contains(&m) {
            f.component.scope.get_or_insert_with(|| LINKED.to_string());
        } else {
            let was_shipped = f.component.shipped();
            f.component.scope = Some(NOT_LINKED.to_string());
            if was_shipped {
                f.priority += NOT_SHIPPED_PRIORITY;
            }
            not_linked.insert(m);
        }
    }
    not_linked.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use dm_core::finding::{FindingKind, Severity};

    #[test]
    fn reads_go_list_and_collects_linked_modules() {
        let out = r#"{"ImportPath":"zabbix.com/cmd/zabbix_agent2","Module":{"Path":"zabbix.com","Main":true}}
{"ImportPath":"fmt","Standard":true}
{"ImportPath":"github.com/go-sql-driver/mysql","Module":{"Path":"github.com/go-sql-driver/mysql","Version":"v1.5.0"}}
{"ImportPath":"example.com/old/lib","Module":{"Path":"example.com/old","Version":"v1.0.0","Replace":{"Path":"example.com/new","Version":"v1.2.0"}}}
{"ImportPath":"zabbix.com/pkg/zbxlib","Module":{"Path":"zabbix.com","Main":true},"Error":{"Err":"cgo header missing"}}
"#;
        let pkgs = parse_list(out).unwrap();
        assert_eq!(pkgs.len(), 5);
        let m = linked_modules(&pkgs).unwrap();
        assert_eq!(
            m.into_iter().collect::<Vec<_>>(),
            vec!["example.com/new", "example.com/old", "github.com/go-sql-driver/mysql"]
        );
        // どのモジュールか分からないパッケージがあれば、欠けた結果を使わない
        let bad =
            parse_list(r#"{"ImportPath":"github.com/x/y","Error":{"Err":"no required module provides package"}}"#)
                .unwrap();
        let e = linked_modules(&bad).unwrap_err();
        assert!(e.message.contains("github.com/x/y"), "{e}");
        assert_eq!(parse_target("linux/amd64"), Some(("linux", "amd64")));
        assert_eq!(parse_target("linux"), None);
        assert_eq!(parse_target("Linux/amd64"), None);
    }

    #[test]
    fn marks_findings_not_in_the_binary() {
        let f = |id: &str, purl: &str, source: &str| Finding {
            id: id.into(),
            kind: FindingKind::Vulnerability,
            severity: Severity::High,
            priority: 3000,
            title: String::new(),
            project: "p".into(),
            app: "a".into(),
            repo: "r".into(),
            line: None,
            source: source.into(),
            component: ComponentRef {
                ecosystem: "golang".into(),
                group: None,
                name: String::new(),
                version: None,
                purl: Some(purl.into()),
                direct: None,
                scope: None,
                optional: false,
            },
            vulnerability: None,
            fix: None,
            latest: None,
            update_kind: None,
            detected_by: String::new(),
            detected_at: String::new(),
        };
        let mut findings = vec![
            f("a", "pkg:golang/github.com/example/dbdriver/v4@v4.0.0", "src/go/go.mod"),
            f("b", "pkg:golang/github.com/go-sql-driver/mysql@v1.5.0", "src/go/go.mod"),
            f("c", "pkg:golang/github.com/example/dbdriver/v4@v4.0.0", "other/go.mod"),
        ];
        let modules: BTreeSet<String> = ["github.com/go-sql-driver/mysql".to_string()].into();
        let gone = apply(&mut findings, "src/go/go.mod", &modules);
        assert_eq!(gone, vec!["github.com/example/dbdriver/v4"]);
        assert_eq!((findings[0].component.scope.as_deref(), findings[0].priority), (Some(NOT_LINKED), 13000));
        assert!(!findings[0].component.shipped());
        assert_eq!((findings[1].component.scope.as_deref(), findings[1].priority), (Some(LINKED), 3000));
        assert!(findings[1].component.shipped());
        assert_eq!(findings[2].component.scope, None, "ほかの go.mod の Finding は変えない");
    }
}
