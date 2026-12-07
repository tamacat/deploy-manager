//! コンテナイメージのビルド・スキャン・反映（P3。docs/design.md 5.5、docs/adr/0011）。
//!
//! ```text
//! change.validate: podman / docker でビルド → OCI のアーカイブに保存 → trivy でスキャン（digest を記録）
//! publish.run:     最初の環境で blob とマニフェストを送る。以降の環境は同じ digest にタグを付けるだけ
//! change.verify:   タグが記録した digest を指しているかを確かめる
//! ```
//!
//! ビルドは提案の作業コピーから行う。digest はアーカイブのマニフェストのものを使い、レジストリでも変えない。

use crate::Context;
use dm_core::change::{ChangeRequest, ImageBuild, ImageRecord};
use dm_core::finding::Severity;
use dm_core::model::{ImageDef, ImageTarget};
use dm_core::project::{App, Project};
use dm_core::{Error, Result};
use dm_exec::Tool;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// コンテナエンジンに渡す環境変数（接続先・設定の場所）
const ENGINE_ENV: &[&str] = &[
    "CONTAINER_HOST",
    "CONTAINER_CONNECTION",
    "CONTAINERS_CONF",
    "DOCKER_HOST",
    "DOCKER_CONFIG",
    "DOCKER_CONTEXT",
    "XDG_RUNTIME_DIR",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
];
/// trivy に渡す環境変数（キャッシュ・脆弱性 DB の取得元）
const TRIVY_ENV: &[&str] = &[
    "TRIVY_CACHE_DIR",
    "TRIVY_DB_REPOSITORY",
    "TRIVY_JAVA_DB_REPOSITORY",
    "TRIVY_SKIP_DB_UPDATE",
    "TRIVY_OFFLINE_SCAN",
    "XDG_CACHE_HOME",
];
const BUILD_TIMEOUT: Duration = Duration::from_secs(60 * 60);
const SCAN_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// 使うコンテナエンジン（workspace.toml の `[tools.podman]` / `[tools.docker]`、無ければ PATH の podman → docker）。
fn engine(ctx: &Context) -> Result<(Tool, &'static str)> {
    let base = ctx.ws.dir();
    let pick = |name: &'static str| {
        let mut t = Tool::from_def(name, ctx.ws.tool(name), &base);
        if ctx.ws.tool(name).and_then(|d| d.timeout_secs).is_none() {
            t = t.with_timeout(BUILD_TIMEOUT);
        }
        t.extra_env = ENGINE_ENV.iter().map(|s| s.to_string()).collect();
        (t, name)
    };
    for name in ["podman", "docker"] {
        if ctx.ws.tool(name).is_some() {
            return Ok(pick(name));
        }
    }
    for name in ["podman", "docker"] {
        if dm_exec::which(name).is_some() {
            return Ok(pick(name));
        }
    }
    Err(Error::not_found(
        dm_core::text!("コンテナエンジン（podman / docker）が見つかりません（PATH に置くか、workspace.toml の [tools.podman] で指定してください）", "No container engine (podman / docker) found (put it on PATH, or set it in [tools.podman] of workspace.toml)").get(),
    ))
}

fn trivy(ctx: &Context) -> Tool {
    let name = dm_scan::trivy::TOOL_NAME;
    let mut t = Tool::from_def(name, ctx.ws.tool(name), &ctx.ws.dir());
    if ctx.ws.tool(name).and_then(|d| d.timeout_secs).is_none() {
        t = t.with_timeout(SCAN_TIMEOUT);
    }
    t.extra_env = TRIVY_ENV.iter().map(|s| s.to_string()).collect();
    t
}

fn args(list: &[&str]) -> Vec<OsString> {
    list.iter().map(OsString::from).collect()
}

fn tail(s: &str) -> String {
    let lines: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(5)..].join(" / ")
}

fn rel_path(base: &Path, rel: &str) -> PathBuf {
    rel.split(['/', '\\']).filter(|p| !p.is_empty() && *p != ".").fold(base.to_path_buf(), |acc, p| acc.join(p))
}

/// この提案でビルドするイメージ（提案のリポジトリから作るもの）。
pub(crate) fn images_for<'a>(app: &'a App, cr: &ChangeRequest) -> Vec<&'a ImageDef> {
    app.def.images.iter().filter(|i| i.repo == cr.repo).collect()
}

/// イメージをビルドしてアーカイブに保存し、trivy でスキャンする。
pub(crate) fn build_and_scan(
    ctx: &Context,
    app: &App,
    cr: &ChangeRequest,
    im: &ImageDef,
    out_dir: &Path,
) -> Result<ImageBuild> {
    let (engine, engine_name) = engine(ctx)?;
    let workdir = PathBuf::from(&cr.workdir);
    let context = rel_path(&workdir, im.context.as_deref().unwrap_or("."));
    let dockerfile = rel_path(&workdir, im.dockerfile.as_deref().unwrap_or("Dockerfile"));
    if !dockerfile.is_file() {
        return Err(Error::not_found(dm_core::tr!("{} がありません", "{} does not exist", dockerfile.display())));
    }
    std::fs::create_dir_all(out_dir).map_err(|e| Error::io_at(out_dir, e))?;
    let archive = out_dir.join(format!("{}.oci.tar", im.id));
    let _ = std::fs::remove_file(&archive);
    let tag = format!("localhost/deploy-manager/{}-{}:{}", app.id, im.id, cr.id.to_ascii_lowercase());
    let revision = format!("org.opencontainers.image.revision={}", cr.head_commit.as_deref().unwrap_or(""));

    let mut build = args(&["build", "--file"]);
    build.push(dockerfile.into_os_string());
    build.extend(args(&["--tag", &tag, "--label", &revision]));
    build.push(context.into_os_string());
    let out = dm_exec::run(&engine, &build, Some(&workdir))?;
    if !out.success() {
        return Err(Error::tool(dm_core::tr!(
            "{engine_name} build に失敗しました: {}",
            "{engine_name} build failed: {}",
            tail(&out.stderr)
        )));
    }
    let mut save = if engine_name == "podman" {
        args(&["save", "--format", "oci-archive", "--output"])
    } else {
        args(&["save", "--output"])
    };
    save.push(archive.clone().into_os_string());
    save.push(tag.clone().into());
    let out = dm_exec::run(&engine, &save, Some(&workdir));
    let _ = dm_exec::run(&engine, &args(&["rmi", &tag]), None); // 手元のエンジンにタグを残さない
    let out = out?;
    if !out.success() {
        return Err(Error::tool(dm_core::tr!(
            "{engine_name} save に失敗しました: {}",
            "{engine_name} save failed: {}",
            tail(&out.stderr)
        )));
    }
    let img = dm_oci::archive::Archive::open(&archive)?.image()?;

    let mut built = ImageBuild {
        image: im.id.clone(),
        digest: img.digest.clone(),
        size: img.size(),
        archive: archive.to_string_lossy().into_owned(),
        engine: engine_name.into(),
        vulnerabilities: Default::default(),
        blocking: Vec::new(),
    };
    scan(ctx, app, im, &archive, &mut built)?;
    Ok(built)
}

/// trivy でアーカイブをスキャンし、件数と、検証を失敗にする脆弱性を記録する。
fn scan(ctx: &Context, app: &App, im: &ImageDef, archive: &Path, built: &mut ImageBuild) -> Result<()> {
    let tool = trivy(ctx);
    // trivy の --input は docker-archive の tar か OCI Image Layout のディレクトリを読むため、ディレクトリに展開する。
    // OCI の入力は `<パス>:<タグ>` として `:` で分けられるため、Windows のドライブ名（`C:`）を含まない相対パスで渡す
    let parent = archive
        .parent()
        .ok_or_else(|| Error::invalid(dm_core::tr!("{} を扱えません", "Cannot handle {}", archive.display())))?;
    let name = format!("{}.layout", im.id);
    let layout = parent.join(&name);
    let _ = std::fs::remove_dir_all(&layout);
    dm_oci::archive::Archive::open(archive)?.extract_layout(&layout)?;
    let out = dm_exec::run(
        &tool,
        &dm_scan::trivy::image_args(&name).iter().map(OsString::from).collect::<Vec<_>>(),
        Some(parent),
    );
    let _ = std::fs::remove_dir_all(&layout);
    let out = out?;
    if !out.success() {
        return Err(Error::tool(dm_core::tr!("trivy に失敗しました: {}", "trivy failed: {}", tail(&out.stderr))));
    }
    let report: serde_json::Value = serde_json::from_str(&out.stdout)
        .map_err(|e| Error::tool(dm_core::tr!("trivy の出力を読めません: {e}", "Cannot read the trivy output: {e}")))?;
    // イメージはどの系列のものか決まらないので、システム全体の判断だけを使う
    let ignored = dm_scan::vex::Vex::load(app)?.system_wide_resolved();
    let threshold = match im.fail_on.as_deref() {
        Some("none") => None,
        Some(s) => Some(Severity::parse(s).ok_or_else(|| {
            Error::invalid(dm_core::tr!("fail_on {s:?} は使えません", "fail_on {s:?} cannot be used"))
        })?),
        None => Some(Severity::Critical),
    };
    let mut blocking = std::collections::BTreeSet::new();
    for v in dm_scan::trivy::image_vulns(&report) {
        if ignored.contains(&v.id) {
            continue;
        }
        *built.vulnerabilities.entry(v.severity.as_str().to_string()).or_insert(0) += 1;
        if threshold.is_some_and(|t| v.severity >= t) && !v.fixed.is_empty() {
            blocking.insert(format!("{} ({} {} → {})", v.id, v.package, v.installed, v.fixed));
        }
    }
    built.blocking = blocking.into_iter().collect();
    Ok(())
}

/// タグの形を展開する。
pub(crate) fn render_tags(t: &ImageTarget, app: &str, env: &str, cr: &ChangeRequest) -> Result<Vec<String>> {
    let date: String = dm_core::time::now_utc().chars().filter(|c| c.is_ascii_digit()).take(8).collect();
    let commit = cr.head_commit.as_deref().unwrap_or("");
    let patterns = if t.tags.is_empty() { vec!["{env}".to_string()] } else { t.tags.clone() };
    patterns
        .iter()
        .map(|p| {
            let tag = p
                .replace("{env}", env)
                .replace("{app}", app)
                .replace("{cr}", &cr.id)
                .replace("{date}", &date)
                .replace("{commit}", &commit[..commit.len().min(12)]);
            if dm_oci::valid_tag(&tag) {
                Ok(tag)
            } else {
                Err(Error::invalid(dm_core::tr!(
                    "タグ {tag:?} は使えません（tags を確認してください）",
                    "Tag {tag:?} cannot be used (check tags)"
                )))
            }
        })
        .collect()
}

/// 反映の可否（イメージの分）。
pub(crate) fn blockers(p: &Project, app: &App, cr: &ChangeRequest, env: &str, t: &ImageTarget) -> Vec<String> {
    let mut out = Vec::new();
    let Some(im) = app.def.images.iter().find(|i| i.id == t.image) else {
        return vec![dm_core::tr!(
            "イメージ {} は systems/{}/system.toml にありません",
            "Image {} is not in systems/{}/system.toml",
            t.image,
            app.id
        )];
    };
    if !p.registries.contains_key(&im.registry) {
        out.push(dm_core::tr!("レジストリ {} がありません", "Registry {} does not exist", im.registry));
    }
    if build_of(cr, &im.id).is_none() {
        out.push(dm_core::tr!(
            "イメージ {} は検証でビルドされていません（change.validate を実行してください）",
            "Image {} was not built during validation (run change.validate)",
            im.id
        ));
    }
    if let Err(e) = render_tags(t, &app.id, env, cr) {
        out.push(e.message);
    }
    out
}

fn build_of<'a>(cr: &'a ChangeRequest, image: &str) -> Option<&'a ImageBuild> {
    cr.validation.as_ref().and_then(|v| v.images.iter().find(|b| b.image == image))
}

/// イメージを反映する（レジストリに digest が無ければ送り、タグを付ける）。
pub(crate) fn publish(
    ctx: &Context,
    p: &Project,
    app: &App,
    cr: &ChangeRequest,
    env: &str,
    t: &ImageTarget,
) -> Result<ImageRecord> {
    let im = app.def.images.iter().find(|i| i.id == t.image).ok_or_else(|| {
        Error::not_found(dm_core::tr!("イメージ {} がありません", "Image {} does not exist", t.image))
    })?;
    let built = build_of(cr, &im.id).ok_or_else(|| {
        Error::invalid(dm_core::tr!(
            "イメージ {} は検証でビルドされていません",
            "Image {} was not built during validation",
            im.id
        ))
    })?;
    let tags = render_tags(t, &app.id, env, cr)?;
    let reg = crate::auth::registry(ctx, p, &im.registry)?;
    let exists = reg.manifest_digest(&im.repository, &built.digest)?.is_some();
    if exists {
        dm_oci::tag(&reg, &im.repository, &built.digest, &tags)?;
    } else {
        let path = Path::new(&built.archive);
        if !path.is_file() {
            return Err(Error::not_found(dm_core::tr!(
                "イメージ {} はレジストリになく、アーカイブ（{}）もありません。change.validate でビルドし直してください",
                "Image {} is neither in the registry nor in an archive ({}). Rebuild it with change.validate",
                im.id,
                path.display()
            )));
        }
        let archive = dm_oci::archive::Archive::open(path)?;
        let pushed = dm_oci::push(&reg, &im.repository, &archive, &tags)?;
        if pushed.digest != built.digest {
            return Err(Error::tool(dm_core::tr!(
                "アーカイブの digest が検証時と違います（{} / {}）",
                "The archive digest differs from the one at validation ({} / {})",
                pushed.digest,
                built.digest
            )));
        }
    }
    Ok(ImageRecord {
        image: im.id.clone(),
        registry: im.registry.clone(),
        repository: reg.reference(&im.repository, ""),
        digest: built.digest.clone(),
        tags,
        pushed: !exists,
    })
}

/// タグが記録した digest を指しているか。
pub(crate) fn verify(
    ctx: &Context,
    p: &Project,
    app: &App,
    rec: &ImageRecord,
) -> Result<(bool, Vec<serde_json::Value>)> {
    let im = app.def.images.iter().find(|i| i.id == rec.image).ok_or_else(|| {
        Error::not_found(dm_core::tr!("イメージ {} がありません", "Image {} does not exist", rec.image))
    })?;
    let reg = crate::auth::registry(ctx, p, &rec.registry)?;
    let mut ok = true;
    let mut results = Vec::new();
    for t in &rec.tags {
        let actual = reg.manifest_digest(&im.repository, t)?;
        let matched = actual.as_deref() == Some(rec.digest.as_str());
        ok &= matched;
        results.push(serde_json::json!({ "tag": t, "digest": actual, "matched": matched }));
    }
    Ok((ok, results))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_and_tail() {
        assert_eq!(rel_path(Path::new("/w"), "./docker/Dockerfile"), Path::new("/w").join("docker").join("Dockerfile"));
        assert_eq!(tail("a\n\nb\nc\nd\ne\nf\n"), "b / c / d / e / f");
    }
}
