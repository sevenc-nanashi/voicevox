use crate::{config::ConfigManager, dialogs::show_native_error, paths::Paths};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs, io,
    path::{Component, Path, PathBuf},
};
use tauri::AppHandle;
use url::Url;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EnvEngineInfo {
    pub uuid: String,
    pub name: String,
    host: String,
    execution_enabled: bool,
    execution_args: Vec<String>,
    #[serde(flatten)]
    pub source: EnvEngineSource,
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum EnvEngineSource {
    #[serde(rename_all = "camelCase")]
    Path {
        #[serde(rename = "type", default)]
        _kind: PathKind,
        execution_file_path: PathBuf,
        path: Option<PathBuf>,
    },
    #[serde(rename_all = "camelCase")]
    DownloadVvpp {
        #[serde(rename = "type")]
        _kind: DownloadVvppKind,
        latest_url: String,
        latest_update_infos_url: String,
    },
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) enum PathKind {
    #[default]
    Path,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum DownloadVvppKind {
    DownloadVvpp,
}

#[derive(Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum EngineType {
    Vvpp,
    Path,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EngineInfo {
    pub uuid: String,
    pub protocol: String,
    pub hostname: String,
    pub default_port: String,
    pub pathname: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    pub execution_enabled: bool,
    pub execution_file_path: PathBuf,
    pub execution_args: Vec<String>,
    #[serde(rename = "type")]
    pub kind: EngineType,
    pub is_default: bool,
    pub version: String,
}

#[derive(Deserialize)]
pub(crate) struct EngineManifest {
    pub name: String,
    pub uuid: String,
    pub command: String,
    pub port: serde_json::Number,
    pub version: String,
    #[serde(rename = "supported_features")]
    _supported_features: HashMap<String, SupportedFeature>,
}

#[derive(Deserialize)]
struct SupportedFeature {
    #[serde(rename = "type")]
    _kind: String,
    #[serde(rename = "value")]
    _value: bool,
    #[serde(rename = "name")]
    _name: String,
}

impl EngineManifest {
    pub fn read(dir: &Path) -> io::Result<Self> {
        Ok(serde_json::from_slice(&fs::read(
            dir.join("engine_manifest.json"),
        )?)?)
    }

    pub fn split_command(&self) -> io::Result<(String, Vec<String>)> {
        let mut words = shlex::split(&self.command).unwrap_or_default().into_iter();
        let executable = words
            .next()
            .filter(|word| !word.is_empty())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Invalid engine manifest command",
                )
            })?;
        Ok((executable, words.collect()))
    }
}

pub(crate) fn is_default_engine(paths: &Paths, engine_id: &str) -> bool {
    paths
        .default_engine_infos
        .iter()
        .any(|info| info.uuid == engine_id)
}

pub(crate) struct DownloadableDefaultEngine<'a> {
    pub uuid: &'a str,
    pub name: &'a str,
    pub latest_url: &'a str,
    pub latest_update_infos_url: &'a str,
}

pub(crate) fn downloadable_default_engines(
    paths: &Paths,
) -> impl Iterator<Item = DownloadableDefaultEngine<'_>> {
    paths.default_engine_infos.iter().filter_map(|info| {
        let EnvEngineSource::DownloadVvpp {
            latest_url,
            latest_update_infos_url,
            ..
        } = &info.source
        else {
            return None;
        };
        Some(DownloadableDefaultEngine {
            uuid: &info.uuid,
            name: &info.name,
            latest_url,
            latest_update_infos_url,
        })
    })
}

pub(crate) fn downloadable_default_engine<'a>(
    paths: &'a Paths,
    engine_id: &str,
) -> Result<DownloadableDefaultEngine<'a>, String> {
    downloadable_default_engines(paths)
        .find(|info| info.uuid == engine_id)
        .ok_or_else(|| format!("Engine info not found for engineId: {engine_id}"))
}

pub(crate) fn get_downloadable_default_engine_package_ids(paths: &Paths) -> Vec<String> {
    downloadable_default_engines(paths)
        .map(|info| info.uuid.to_owned())
        .collect()
}

pub(crate) fn get_engine_package_update_infos_url(
    paths: &Paths,
    engine_id: &str,
) -> Result<String, String> {
    Ok(downloadable_default_engine(paths, engine_id)?
        .latest_update_infos_url
        .to_owned())
}

pub(crate) fn fetch_engine_infos(
    app: &AppHandle,
    paths: &Paths,
    config: &ConfigManager,
) -> Vec<EngineInfo> {
    let mut infos = Vec::new();
    for env in &paths.default_engine_infos {
        match load_env_engine(paths, env) {
            Ok(Some(info)) => infos.push(info),
            Ok(None) => (),
            Err(error) => log::error!("Could not load default engine {}: {error}", env.uuid),
        }
    }
    match fs::read_dir(&paths.vvpp_engines_dir) {
        Ok(entries) => {
            for entry in entries {
                let result = entry.and_then(|entry| {
                    if entry.file_name() == ".tmp" || !entry.file_type()?.is_dir() {
                        return Ok(None);
                    }
                    load_manifest_engine(paths, entry.path(), EngineType::Vvpp).map(Some)
                });
                match result {
                    Ok(Some(info)) => infos.push(info),
                    Ok(None) => (),
                    Err(error) => log::warn!("Could not load a VVPP engine: {error}"),
                }
            }
        }
        Err(error) => log::error!("Could not read VVPP directory: {error}"),
    }
    match config.registered_engine_dirs() {
        Ok(dirs) => {
            let mut invalid = Vec::new();
            for dir in dirs {
                match load_manifest_engine(paths, PathBuf::from(&dir), EngineType::Path) {
                    Ok(info) => infos.push(info),
                    Err(error) => {
                        log::error!("Could not load registered engine {dir}: {error}");
                        show_native_error(
                            app,
                            "エンジンの読み込みに失敗しました。",
                            format!("{dir}を読み込めませんでした。このエンジンは削除されます。"),
                        );
                        invalid.push(dir);
                    }
                }
            }
            if !invalid.is_empty() {
                if let Err(error) = config.remove_registered_engine_dirs(&invalid) {
                    log::error!("Could not remove invalid engine registrations: {error}");
                }
            }
        }
        Err(error) => log::error!("Could not read registered engines: {error}"),
    }
    infos
}

fn load_env_engine(paths: &Paths, env: &EnvEngineInfo) -> Result<Option<EngineInfo>, String> {
    let EnvEngineSource::Path {
        execution_file_path,
        path,
        ..
    } = &env.source
    else {
        return Ok(None);
    };
    let url = Url::parse(&env.host).map_err(|error| error.to_string())?;
    let hostname = url
        .host_str()
        .ok_or_else(|| format!("No hostname in {}", env.host))?;
    Ok(Some(EngineInfo {
        uuid: env.uuid.clone(),
        protocol: format!("{}:", url.scheme()),
        hostname: hostname.into(),
        default_port: url.port().map(|port| port.to_string()).unwrap_or_default(),
        pathname: if url.path() == "/" {
            String::new()
        } else {
            url.path().into()
        },
        name: env.name.clone(),
        path: path
            .as_ref()
            .map(|path| normalize_absolute(&paths.app_dir.join(path)))
            .transpose()
            .map_err(|error| error.to_string())?,
        execution_enabled: env.execution_enabled,
        execution_file_path: normalize_absolute(execution_file_path)
            .map_err(|error| error.to_string())?,
        execution_args: env.execution_args.clone(),
        kind: EngineType::Path,
        is_default: true,
        version: "999.999.999".into(),
    }))
}

fn normalize_absolute(path: &Path) -> io::Result<PathBuf> {
    let path = if path.as_os_str().is_empty() {
        Path::new(".")
    } else {
        path
    };
    let mut normalized = PathBuf::new();
    for component in std::path::absolute(path)?.components() {
        match component {
            Component::ParentDir => {
                normalized.pop();
            }
            component => normalized.push(component.as_os_str()),
        }
    }
    Ok(normalized)
}

fn load_manifest_engine(paths: &Paths, dir: PathBuf, kind: EngineType) -> io::Result<EngineInfo> {
    let manifest = EngineManifest::read(&dir)?;
    let (executable, execution_args) = manifest.split_command()?;
    let is_default = is_default_engine(paths, &manifest.uuid);
    Ok(EngineInfo {
        uuid: manifest.uuid,
        protocol: "http:".into(),
        hostname: "127.0.0.1".into(),
        default_port: manifest.port.as_f64().unwrap_or_default().to_string(),
        pathname: String::new(),
        name: manifest.name,
        execution_file_path: dir.join(executable),
        path: Some(dir),
        execution_enabled: true,
        execution_args,
        kind,
        is_default,
        version: manifest.version,
    })
}

pub(crate) fn validate_engine_dir(
    app: &AppHandle,
    paths: &Paths,
    config: &ConfigManager,
    dir: &Path,
) -> &'static str {
    if !dir.exists() {
        return "directoryNotFound";
    }
    if !dir.is_dir() {
        return "notADirectory";
    }
    if !dir.join("engine_manifest.json").exists() {
        return "manifestNotFound";
    }
    let Ok(manifest) = EngineManifest::read(dir) else {
        return "invalidManifest";
    };
    if fetch_engine_infos(app, paths, config)
        .iter()
        .any(|info| info.uuid == manifest.uuid)
    {
        "alreadyExists"
    } else {
        "ok"
    }
}
