use crate::{
    config::ConfigManager,
    downloader::{
        fetch_latest_engine_package_info, EnginePackageLatestInfo, MultiDownloader,
        ThrottledProgress,
    },
    engine_info::{
        downloadable_default_engine, downloadable_default_engines, fetch_engine_infos, EngineInfo,
        EngineType,
    },
    engine_process::{report_engine_error, EngineProcesses},
    paths::Paths,
    runtime_info::{write_runtime_info, RuntimeEngineInfo},
    vvpp::{InstallMode, VvppManager},
    window_state::WELCOME,
};
use serde_json::{json, Value};
use std::{collections::HashMap, path::Path, time::Duration};
use tauri::{AppHandle, Emitter};
use tokio::sync::Mutex;
use url::Url;

pub(crate) struct EngineAndVvppController {
    processes: Mutex<EngineProcesses>,
    vvpp: VvppManager,
    client: reqwest::Client,
}

impl EngineAndVvppController {
    pub fn new() -> reqwest::Result<Self> {
        Ok(Self {
            processes: Mutex::default(),
            vvpp: VvppManager::default(),
            client: reqwest::Client::builder()
                .read_timeout(Duration::from_secs(30))
                .build()?,
        })
    }

    pub fn should_open_welcome(
        &self,
        app: &AppHandle,
        paths: &Paths,
        config: &ConfigManager,
    ) -> bool {
        let downloadable = downloadable_default_engines(paths).collect::<Vec<_>>();
        if downloadable.is_empty() {
            return false;
        }
        let installed = fetch_engine_infos(app, paths, config);
        !downloadable
            .iter()
            .any(|engine| installed.iter().any(|info| info.uuid == engine.uuid))
    }

    pub async fn launch_engines(&self, app: &AppHandle, paths: &Paths, config: &ConfigManager) {
        let mut processes = self.processes.lock().await;
        processes.alt_port_infos.clear();
        let infos = fetch_engine_infos(app, paths, config);
        let settings = initialize_engine_settings(config, &infos).unwrap_or_else(|error| {
            log::error!("Could not initialize engine settings: {error}");
            Value::Null
        });
        for engine in &infos {
            if let Err(error) = processes
                .launch_engine(app, engine, use_gpu(&settings, engine))
                .await
            {
                report_engine_error(app, &engine.uuid, &engine.name, &error);
            }
        }
        export_runtime_info(paths, &infos, &processes.alt_port_infos);
    }

    pub async fn cleanup_engines(&self, app: &AppHandle, paths: &Paths) {
        let mut processes = self.processes.lock().await;
        processes.kill_all_engines().await;
        self.vvpp.apply_pending_operations(app, paths).await;
    }

    pub async fn alt_port_infos(&self) -> HashMap<String, String> {
        self.processes.lock().await.alt_port_infos.clone()
    }

    pub async fn restart_engine(
        &self,
        app: &AppHandle,
        paths: &Paths,
        config: &ConfigManager,
        engine_id: &str,
    ) -> Result<(), String> {
        let mut processes = self.processes.lock().await;
        let infos = fetch_engine_infos(app, paths, config);
        let engine = find_engine(&infos, engine_id)?;
        let settings = initialize_engine_settings(config, &infos)?;
        processes.kill_engine(engine_id).await?;
        let result = processes
            .launch_engine(app, engine, use_gpu(&settings, engine))
            .await;
        if let Err(error) = &result {
            report_engine_error(app, engine_id, &engine.name, error);
        }
        export_runtime_info(paths, &infos, &processes.alt_port_infos);
        result
    }

    pub async fn install_vvpp_engine(&self, paths: &Paths, path: &Path) -> Result<(), String> {
        self.vvpp
            .install(paths, path, InstallMode::ThirdParty, |_| {})
            .await
    }

    pub async fn uninstall_vvpp_engine(
        &self,
        app: &AppHandle,
        paths: &Paths,
        config: &ConfigManager,
        engine_id: &str,
    ) -> Result<(), String> {
        let infos = fetch_engine_infos(app, paths, config);
        let engine = find_engine(&infos, engine_id)?;
        if engine.kind != EngineType::Vvpp || engine.is_default {
            return Err(format!("{engine_id} をアンインストールできませんでした。"));
        }
        self.vvpp
            .uninstall(paths, engine_id)
            .await
            .map_err(|error| format!("{engine_id} をアンインストールできませんでした。\n{error}"))
    }

    pub async fn install_engine_package(
        &self,
        app: &AppHandle,
        paths: &Paths,
        engine_id: &str,
        target: &str,
    ) -> Result<(), String> {
        let mut latest = self.engine_package_latest_info(paths, engine_id).await?;
        let package = latest
            .available_runtime_targets
            .drain(..)
            .find(|package| package.target == target)
            .ok_or_else(|| {
                format!("Runtime target not found for engineId: {engine_id}, target: {target}")
            })?;
        let emit_progress = |kind, progress| {
            if let Err(error) = app.emit_to(
                WELCOME,
                "voicevox-welcome://update-engine-download-progress",
                json!({
                    "engineId": engine_id, "progress": progress, "type": kind,
                }),
            ) {
                log::warn!("Could not emit engine package progress: {error}");
            }
        };
        let download = MultiDownloader::new().map_err(|error| error.to_string())?;
        let downloaded = download
            .download(&self.client, &package.package_info.files, |progress| {
                emit_progress("download", progress)
            })
            .await?;
        let archive = downloaded.first().ok_or("No packages to install")?;
        let mut install_progress =
            ThrottledProgress::new(|progress| emit_progress("install", progress));
        self.vvpp
            .install(
                paths,
                archive,
                InstallMode::Default { engine_id },
                |progress| install_progress.update(progress),
            )
            .await
    }

    pub fn engine_package_embedded_info(
        &self,
        paths: &Paths,
        engine_id: &str,
    ) -> Result<Value, String> {
        let engine = downloadable_default_engine(paths, engine_id)?;
        Ok(json!({"engineName": engine.name}))
    }

    pub fn engine_package_current_info(
        &self,
        app: &AppHandle,
        paths: &Paths,
        config: &ConfigManager,
        engine_id: &str,
    ) -> Result<Value, String> {
        downloadable_default_engine(paths, engine_id)?;
        let infos = fetch_engine_infos(app, paths, config);
        Ok(match find_engine(&infos, engine_id) {
            Ok(engine) => json!({"status": "installed", "installedVersion": engine.version}),
            Err(_) => json!({"status": "notInstalled"}),
        })
    }

    pub async fn engine_package_latest_info(
        &self,
        paths: &Paths,
        engine_id: &str,
    ) -> Result<EnginePackageLatestInfo, String> {
        fetch_latest_engine_package_info(
            &self.client,
            downloadable_default_engine(paths, engine_id)?,
        )
        .await
    }
}

pub(crate) fn find_engine<'a>(
    infos: &'a [EngineInfo],
    engine_id: &str,
) -> Result<&'a EngineInfo, String> {
    infos
        .iter()
        .find(|engine| engine.uuid == engine_id)
        .ok_or_else(|| format!("No such engineInfo registered: engineId == {engine_id}"))
}

fn initialize_engine_settings(
    config: &ConfigManager,
    infos: &[EngineInfo],
) -> Result<Value, String> {
    config
        .initialize_engine_settings(infos.iter().map(|info| info.uuid.as_str()))
        .map_err(|error| error.to_string())?;
    config
        .get_setting("engineSettings")
        .map_err(|error| error.to_string())
}

fn use_gpu(settings: &Value, engine: &EngineInfo) -> bool {
    settings[&engine.uuid]["useGpu"].as_bool().unwrap_or(false)
}

fn export_runtime_info(paths: &Paths, infos: &[EngineInfo], alt_ports: &HashMap<String, String>) {
    let infos = infos
        .iter()
        .map(|engine| {
            let port = alt_ports.get(&engine.uuid).unwrap_or(&engine.default_port);
            let port = if port.is_empty() {
                String::new()
            } else {
                format!(":{port}")
            };
            let base = format!("{}//{}{port}", engine.protocol, engine.hostname);
            let origin = Url::parse(&base).map_or(base, |url| url.origin().ascii_serialization());
            RuntimeEngineInfo {
                uuid: engine.uuid.clone(),
                url: format!("{origin}{}", engine.pathname),
                name: engine.name.clone(),
            }
        })
        .collect::<Vec<_>>();
    if let Err(error) = write_runtime_info(&paths.user_data_dir, &paths.app_version, &infos) {
        log::error!("Could not write runtime-info.json: {error}");
    }
}
