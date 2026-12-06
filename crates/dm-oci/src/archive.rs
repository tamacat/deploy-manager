//! OCI イメージのアーカイブ（`podman save --format oci-archive`、`docker save`（25 以降））を読む。
//!
//! アーカイブは OCI Image Layout を tar にしたもの（`index.json` と `blobs/sha256/<hex>`）。
//! 大きなレイヤーを丸ごと読み込まないよう、最初に各エントリの位置だけを調べ、必要な blob をその場で読む。

use crate::{Descriptor, MEDIA_DOCKER_LIST, MEDIA_DOCKER_MANIFEST, MEDIA_OCI_INDEX, MEDIA_OCI_MANIFEST, sha256_digest};
use dm_core::{Error, Result};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const BLOCK: u64 = 512;

/// 開いたアーカイブ（エントリの名前 → (データの位置, 大きさ)）。
pub struct Archive {
    path: PathBuf,
    entries: BTreeMap<String, (u64, u64)>,
}

/// アーカイブの中のイメージ 1 つ（単一プラットフォームのマニフェスト）。
#[derive(Debug, Clone)]
pub struct Image {
    /// マニフェストの本文（push するときはこのバイト列をそのまま送る。digest が変わらないように）
    pub manifest: Vec<u8>,
    pub media_type: String,
    /// マニフェストの digest（= イメージの digest）
    pub digest: String,
    pub config: Descriptor,
    pub layers: Vec<Descriptor>,
}

impl Image {
    /// push する blob（設定とレイヤー）。
    pub fn blobs(&self) -> impl Iterator<Item = &Descriptor> {
        std::iter::once(&self.config).chain(self.layers.iter())
    }
    /// 圧縮後の大きさの合計（マニフェストを除く）。
    pub fn size(&self) -> u64 {
        self.blobs().map(|d| d.size).sum()
    }
}

impl Archive {
    pub fn open(path: &Path) -> Result<Archive> {
        let mut f = File::open(path).map_err(|e| Error::io_at(path, e))?;
        let len = f.metadata().map_err(|e| Error::io_at(path, e))?.len();
        let mut entries = BTreeMap::new();
        let mut pos = 0u64;
        let mut long_name: Option<String> = None;
        let mut header = [0u8; BLOCK as usize];
        let bad = |m: &str| {
            Error::invalid(dm_core::tr!(
                "{}: tar として読めません（{m}）",
                "{}: cannot be read as tar ({m})",
                path.display()
            ))
        };
        while pos + BLOCK <= len {
            f.seek(SeekFrom::Start(pos)).map_err(|e| Error::io_at(path, e))?;
            f.read_exact(&mut header).map_err(|e| Error::io_at(path, e))?;
            if header.iter().all(|b| *b == 0) {
                break; // 終端
            }
            let size = parse_size(&header[124..136]).ok_or_else(|| bad(dm_core::text!("大きさ", "size").get()))?;
            let data = pos + BLOCK;
            if data + size > len {
                return Err(bad(dm_core::text!("途中で切れています", "truncated").get()));
            }
            let kind = header[156];
            match kind {
                // GNU の長い名前（次のエントリの名前）
                b'L' => long_name = Some(read_string(&mut f, data, size, path)?),
                // PAX の拡張ヘッダー（path だけを使う）
                b'x' => {
                    let text = read_string(&mut f, data, size, path)?;
                    long_name = pax_path(&text).or(long_name);
                }
                b'0' | 0 | b'7' => {
                    let name = long_name.take().unwrap_or_else(|| ustar_name(&header));
                    entries.insert(normalize(&name), (data, size));
                }
                _ => long_name = None, // ディレクトリ・リンクなどは使わない
            }
            pos = data + size.div_ceil(BLOCK) * BLOCK;
        }
        Ok(Archive { path: path.to_path_buf(), entries })
    }

    fn read(&self, name: &str) -> Result<Vec<u8>> {
        let &(offset, size) = self.entries.get(name).ok_or_else(|| {
            Error::invalid(dm_core::tr!("{}: {name} がありません", "{}: {name} is missing", self.path.display()))
        })?;
        let mut f = File::open(&self.path).map_err(|e| Error::io_at(&self.path, e))?;
        f.seek(SeekFrom::Start(offset)).map_err(|e| Error::io_at(&self.path, e))?;
        let mut buf = vec![0u8; size as usize];
        f.read_exact(&mut buf).map_err(|e| Error::io_at(&self.path, e))?;
        Ok(buf)
    }

    /// blob を読み、digest を確かめる。
    pub fn blob(&self, digest: &str) -> Result<Vec<u8>> {
        let hex = digest.strip_prefix("sha256:").filter(|h| crate::valid_digest(digest) && !h.is_empty()).ok_or_else(
            || Error::invalid(dm_core::tr!("digest {digest:?} は使えません", "digest {digest:?} cannot be used")),
        )?;
        let data = self.read(&format!("blobs/sha256/{hex}"))?;
        if sha256_digest(&data) != digest {
            return Err(Error::invalid(dm_core::tr!(
                "{}: blob {digest} の内容が digest と一致しません",
                "{}: the content of blob {digest} does not match its digest",
                self.path.display()
            )));
        }
        Ok(data)
    }

    pub fn has_blob(&self, digest: &str) -> bool {
        digest.strip_prefix("sha256:").is_some_and(|h| self.entries.contains_key(&format!("blobs/sha256/{h}")))
    }

    /// OCI Image Layout のディレクトリに展開する（ディレクトリを入力にするツール（trivy）のため）。
    /// 展開するのは `oci-layout`、`index.json`、`blobs/sha256/<64 桁>` だけ（それ以外の名前はディレクトリの外に
    /// 書かないよう無視する）。
    pub fn extract_layout(&self, dir: &Path) -> Result<()> {
        let blobs = dir.join("blobs").join("sha256");
        std::fs::create_dir_all(&blobs).map_err(|e| Error::io_at(&blobs, e))?;
        let mut f = File::open(&self.path).map_err(|e| Error::io_at(&self.path, e))?;
        for (name, &(offset, size)) in &self.entries {
            let dest = match name.as_str() {
                "oci-layout" | "index.json" => dir.join(name),
                n => match n.strip_prefix("blobs/sha256/") {
                    Some(h) if crate::valid_digest(&format!("sha256:{h}")) => blobs.join(h),
                    _ => continue,
                },
            };
            f.seek(SeekFrom::Start(offset)).map_err(|e| Error::io_at(&self.path, e))?;
            let mut out = File::create(&dest).map_err(|e| Error::io_at(&dest, e))?;
            std::io::copy(&mut (&mut f).take(size), &mut out).map_err(|e| Error::io_at(&dest, e))?;
        }
        Ok(())
    }

    /// `index.json` から単一プラットフォームのイメージを取り出す。
    pub fn image(&self) -> Result<Image> {
        let index: Value = serde_json::from_slice(&self.read("index.json")?).map_err(|e| {
            Error::invalid(dm_core::tr!(
                "{}: index.json を読めません: {e}",
                "{}: cannot read index.json: {e}",
                self.path.display()
            ))
        })?;
        let mut desc = pick_manifest(&index, &self.path)?;
        // 入れ子の index（docker の containerd ストアなど）は 1 段だけたどる
        if matches!(desc.media_type.as_str(), MEDIA_OCI_INDEX | MEDIA_DOCKER_LIST) {
            let inner: Value = serde_json::from_slice(&self.blob(&desc.digest)?).map_err(|e| {
                Error::invalid(dm_core::tr!("index {} を読めません: {e}", "Cannot read index {}: {e}", desc.digest))
            })?;
            desc = pick_manifest(&inner, &self.path)?;
            if matches!(desc.media_type.as_str(), MEDIA_OCI_INDEX | MEDIA_DOCKER_LIST) {
                return Err(Error::invalid(
                    dm_core::text!("index の入れ子が深すぎます", "The index is nested too deeply").get(),
                ));
            }
        }
        let manifest = self.blob(&desc.digest)?;
        let m: Value = serde_json::from_slice(&manifest).map_err(|e| {
            Error::invalid(dm_core::tr!(
                "マニフェスト {} を読めません: {e}",
                "Cannot read manifest {}: {e}",
                desc.digest
            ))
        })?;
        let media_type = m["mediaType"].as_str().map(str::to_string).unwrap_or(desc.media_type.clone());
        if !matches!(media_type.as_str(), MEDIA_OCI_MANIFEST | MEDIA_DOCKER_MANIFEST) {
            return Err(Error::invalid(dm_core::tr!(
                "マニフェストの種類 {media_type} は扱えません",
                "Manifest type {media_type} is not supported"
            )));
        }
        let config = Descriptor::from_json(&m["config"]).ok_or_else(|| {
            Error::invalid(dm_core::text!("マニフェストに config がありません", "The manifest has no config").get())
        })?;
        let layers = m["layers"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|l| {
                Descriptor::from_json(l).ok_or_else(|| {
                    Error::invalid(
                        dm_core::text!("マニフェストの layers が読めません", "Cannot read the layers of the manifest")
                            .get(),
                    )
                })
            })
            .collect::<Result<Vec<_>>>()?;
        for d in std::iter::once(&config).chain(layers.iter()) {
            if !self.has_blob(&d.digest) {
                return Err(Error::invalid(dm_core::tr!(
                    "{}: blob {} がありません",
                    "{}: blob {} is missing",
                    self.path.display(),
                    d.digest
                )));
            }
        }
        Ok(Image { manifest, media_type, digest: desc.digest, config, layers })
    }
}

/// index の manifests から 1 つを選ぶ（証明書・SBOM の添付（platform が unknown）は除く）。
fn pick_manifest(index: &Value, path: &Path) -> Result<Descriptor> {
    let all: Vec<Descriptor> = index["manifests"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| m["platform"]["os"].as_str() != Some("unknown"))
        .filter_map(Descriptor::from_json)
        .collect();
    match all.len() {
        0 => Err(Error::invalid(dm_core::tr!(
            "{}: index.json にマニフェストがありません",
            "{}: index.json has no manifest",
            path.display()
        ))),
        1 => Ok(all.into_iter().next().unwrap_or_else(|| unreachable!())),
        n => Err(Error::invalid(dm_core::tr!(
            "{}: マニフェストが {n} 個あります（複数プラットフォームのイメージは未対応です）",
            "{}: there are {n} manifests (multi-platform images are not supported)",
            path.display()
        ))),
    }
}

fn read_string(f: &mut File, offset: u64, size: u64, path: &Path) -> Result<String> {
    if size > 1024 * 1024 {
        return Err(Error::invalid(dm_core::tr!(
            "{}: 拡張ヘッダーが大きすぎます",
            "{}: the extended header is too large",
            path.display()
        )));
    }
    f.seek(SeekFrom::Start(offset)).map_err(|e| Error::io_at(path, e))?;
    let mut buf = vec![0u8; size as usize];
    f.read_exact(&mut buf).map_err(|e| Error::io_at(path, e))?;
    Ok(String::from_utf8_lossy(&buf).trim_end_matches('\0').trim_end_matches('\n').to_string())
}

/// PAX の `<len> path=<value>\n` から path を取り出す。
fn pax_path(text: &str) -> Option<String> {
    text.lines().find_map(|l| l.split_once(' ').and_then(|(_, kv)| kv.strip_prefix("path=")).map(str::to_string))
}

fn cstr(b: &[u8]) -> String {
    let end = b.iter().position(|c| *c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).to_string()
}

fn ustar_name(h: &[u8]) -> String {
    let name = cstr(&h[0..100]);
    if &h[257..262] == b"ustar" {
        let prefix = cstr(&h[345..500]);
        if !prefix.is_empty() {
            return format!("{prefix}/{name}");
        }
    }
    name
}

fn normalize(name: &str) -> String {
    name.trim_start_matches("./").to_string()
}

/// 8 進数（または GNU の base-256）の大きさ。
fn parse_size(b: &[u8]) -> Option<u64> {
    if b[0] & 0x80 != 0 {
        return Some(b[1..].iter().fold(0u64, |acc, x| (acc << 8) | *x as u64));
    }
    let s = cstr(b);
    let s = s.trim();
    if s.is_empty() { Some(0) } else { u64::from_str_radix(s, 8).ok() }
}

/// テスト用のアーカイブを作る（他のクレートのテストからも使う。本番の処理では使わない）。
pub mod sample {
    use super::*;

    /// テスト用に tar を作る（ustar、通常ファイルのみ）。
    pub fn tar(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        for (name, data) in files {
            let mut h = [0u8; 512];
            h[..name.len()].copy_from_slice(name.as_bytes());
            h[100..107].copy_from_slice(b"0000644");
            h[124..135].copy_from_slice(format!("{:011o}", data.len()).as_bytes());
            h[156] = b'0';
            h[257..263].copy_from_slice(b"ustar\0");
            h[148..156].copy_from_slice(b"        ");
            let sum: u32 = h.iter().map(|b| *b as u32).sum();
            h[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
            out.extend_from_slice(&h);
            out.extend_from_slice(data);
            out.resize(out.len().div_ceil(512) * 512, 0);
        }
        out.extend_from_slice(&[0u8; 1024]);
        out
    }

    /// 設定 1 つとレイヤー 1 つのイメージのアーカイブ（OCI Image Layout）。
    pub fn image_archive(dir: &Path, layer: &[u8]) -> (PathBuf, String) {
        let config = br#"{"architecture":"amd64","os":"linux","created":"2026-12-01T00:00:00Z","config":{"Labels":{"org.opencontainers.image.revision":"0123456789abcdef"}},"rootfs":{"type":"layers","diff_ids":[]}}"#.to_vec();
        let cd = sha256_digest(&config);
        let ld = sha256_digest(layer);
        let manifest = serde_json::to_vec(&serde_json::json!({
            "schemaVersion": 2, "mediaType": MEDIA_OCI_MANIFEST,
            "config": { "mediaType": "application/vnd.oci.image.config.v1+json", "digest": cd, "size": config.len() },
            "layers": [{ "mediaType": "application/vnd.oci.image.layer.v1.tar+gzip", "digest": ld, "size": layer.len() }],
        }))
        .unwrap();
        let md = sha256_digest(&manifest);
        let index = serde_json::to_vec(&serde_json::json!({
            "schemaVersion": 2,
            "manifests": [{ "mediaType": MEDIA_OCI_MANIFEST, "digest": md, "size": manifest.len() }],
        }))
        .unwrap();
        let p = |d: &str| format!("blobs/sha256/{}", d.trim_start_matches("sha256:"));
        let (pc, pl, pm) = (p(&cd), p(&ld), p(&md));
        let bytes = tar(&[
            ("oci-layout", br#"{"imageLayoutVersion":"1.0.0"}"#),
            ("index.json", &index),
            (&pc, &config),
            (&pl, layer),
            (&pm, &manifest),
        ]);
        std::fs::create_dir_all(dir).unwrap();
        let path = dir.join("image.oci.tar");
        std::fs::write(&path, bytes).unwrap();
        (path, md)
    }
}

#[cfg(test)]
mod tests {
    use super::sample::image_archive;
    use super::*;

    #[test]
    fn reads_an_oci_archive() {
        let dir = std::env::temp_dir().join(format!("dm-oci-archive-{}", std::process::id()));
        let (path, digest) = image_archive(&dir, b"layer-bytes");
        let a = Archive::open(&path).unwrap();
        let img = a.image().unwrap();
        assert_eq!(img.digest, digest);
        assert_eq!(sha256_digest(&img.manifest), digest);
        assert_eq!(img.layers.len(), 1);
        assert_eq!(a.blob(&img.layers[0].digest).unwrap(), b"layer-bytes");
        assert!(a.blob("sha256:../../x").is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn tar_details() {
        assert_eq!(parse_size(b"00000000012\0"), Some(10));
        assert_eq!(parse_size(&[0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]), Some(256));
        assert_eq!(pax_path("30 path=blobs/sha256/abc\n"), Some("blobs/sha256/abc".into()));
        assert_eq!(normalize("./index.json"), "index.json");
    }
}
