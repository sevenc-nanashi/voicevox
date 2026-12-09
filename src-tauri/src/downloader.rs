use crate::engine_info::DownloadableDefaultEngine;
use futures_util::future::try_join_all;
use indexmap::IndexMap;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::{
    env,
    path::{Component, Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};
use tempfile::TempDir;
use tokio::{fs::OpenOptions, io::AsyncWriteExt};

#[derive(Deserialize, Serialize)]
pub(crate) struct RemoteFileInfo {
    url: String,
    name: String,
    size: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    hash: Option<String>,
}

#[derive(Deserialize, Serialize)]
struct DisplayInfo {
    label: String,
    hint: String,
    order: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    default: Option<bool>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PackageInfo {
    version: String,
    display_info: DisplayInfo,
    pub files: Vec<RemoteFileInfo>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RuntimeTargetInfo {
    pub target: String,
    pub package_info: PackageInfo,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EnginePackageLatestInfo {
    pub available_runtime_targets: Vec<RuntimeTargetInfo>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LatestEngineMetadata {
    format_version: f64,
    packages: IndexMap<String, PackageInfo>,
}

pub(crate) async fn fetch_latest_engine_package_info(
    client: &Client,
    engine: DownloadableDefaultEngine<'_>,
) -> Result<EnginePackageLatestInfo, String> {
    async fn fetch(client: &Client, url: &str) -> reqwest::Result<LatestEngineMetadata> {
        client
            .get(url)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await
    }
    let metadata = fetch(client, engine.latest_url).await.map_err(|error| {
        log::error!(
            "Could not fetch latest engine metadata for {}: {error}",
            engine.uuid
        );
        metadata_network_error()
    })?;
    if metadata.format_version != 1.0 {
        return Err("エンジン情報の形式がこのバージョンのVOICEVOXに対応していません。VOICEVOXをアップデートしてください。".into());
    }
    let mut available_runtime_targets = Vec::new();
    for (target, package_info) in metadata.packages {
        let (os, arch) = parse_target(&target).ok_or_else(metadata_network_error)?;
        if os == env::consts::OS
            && matches!(
                (arch, env::consts::ARCH),
                ("x64", "x86_64") | ("arm64", "aarch64")
            )
        {
            available_runtime_targets.push(RuntimeTargetInfo {
                target,
                package_info,
            });
        }
    }
    available_runtime_targets.sort_by(|a, b| {
        a.package_info
            .display_info
            .order
            .total_cmp(&b.package_info.display_info.order)
    });
    if available_runtime_targets.is_empty() {
        return Err(format!(
            "No supported runtime targets were found for {}",
            engine.name
        ));
    }
    Ok(EnginePackageLatestInfo {
        available_runtime_targets,
    })
}

fn metadata_network_error() -> String {
    "ネットワークエラーにより最新のエンジン情報を取得できませんでした。インターネット接続を確認して、再試行してください。".into()
}

fn parse_target(target: &str) -> Option<(&str, &str)> {
    let mut fields = target.split('-');
    let os = fields.next().filter(|field| !field.is_empty())?;
    let arch = fields.next().filter(|field| !field.is_empty())?;
    fields.next().filter(|field| !field.is_empty())?;
    fields.next().is_none().then_some((os, arch))
}

pub(crate) struct ThrottledProgress<F> {
    report: F,
    last: Option<Instant>,
}

impl<F: FnMut(f64)> ThrottledProgress<F> {
    pub fn new(report: F) -> Self {
        Self { report, last: None }
    }

    pub fn update(&mut self, progress: f64) {
        let now = Instant::now();
        if progress == 100.0
            || self
                .last
                .is_none_or(|last| now.duration_since(last) >= Duration::from_millis(100))
        {
            self.last = Some(now);
            (self.report)(progress);
        }
    }
}

pub(crate) struct MultiDownloader {
    directory: TempDir,
}

impl MultiDownloader {
    pub fn new() -> std::io::Result<Self> {
        Ok(Self {
            directory: tempfile::Builder::new()
                .prefix("voicevox-download-")
                .tempdir()?,
        })
    }

    pub async fn download(
        &self,
        client: &Client,
        files: &[RemoteFileInfo],
        progress: impl FnMut(f64) + Send,
    ) -> Result<Vec<PathBuf>, String> {
        if files.is_empty() {
            return Err("No packages to download".into());
        }
        let total_bytes = files.iter().map(|file| file.size).sum::<f64>();
        let mut progress = ThrottledProgress::new(progress);
        progress.update(0.0);
        let received = Mutex::new((0u64, progress));
        let downloads = files.iter().map(|remote| {
            let received = &received;
            async move {
                let name = &remote.name;
                if !valid_file_name(name) {
                    return Err(format!("Invalid package filename: {name}"));
                }
                let path = self.directory.path().join(name);
                download_file(client, remote, &path, |chunk_bytes| {
                    let (bytes, progress) = &mut *received.lock().unwrap();
                    *bytes += chunk_bytes as u64;
                    if total_bytes > 0.0 {
                        // Reserve 100% for completion of all downloads.
                        progress.update((*bytes as f64 / total_bytes * 100.0).min(99.99));
                    }
                })
                .await
                .map_err(|error| format!("Failed to download {name}: {error}"))?;
                Ok(path)
            }
        });
        // Dropping the other futures on the first failure cancels their HTTP streams.
        let paths = try_join_all(downloads).await?;
        received.into_inner().unwrap().1.update(100.0);
        Ok(paths)
    }
}

fn valid_file_name(name: &str) -> bool {
    Path::new(name)
        .components()
        .eq([Component::Normal(name.as_ref())])
        && !name.chars().any(|ch| {
            ch.is_control() || matches!(ch, '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*')
        })
        && !name.ends_with(['.', ' '])
}

async fn download_file(
    client: &Client,
    remote: &RemoteFileInfo,
    path: &Path,
    mut received: impl FnMut(usize),
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    log::info!("Downloading {}", remote.name);
    let mut response = client.get(&remote.url).send().await?.error_for_status()?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .await?;
    while let Some(chunk) = response.chunk().await? {
        file.write_all(&chunk).await?;
        received(chunk.len());
    }
    file.flush().await?;
    Ok(())
}
