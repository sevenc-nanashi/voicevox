use crate::{
    dialogs::show_native_error, engine_info::EngineInfo, port_helper::find_alt_port,
    window_state::MAIN,
};
use futures_util::future::join_all;
use serde_json::json;
use std::{collections::HashMap, io, process::Stdio};
use tauri::{AppHandle, Emitter, Manager};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::{Child, Command},
    sync::oneshot,
    task::JoinHandle,
};

struct RunningEngine {
    stop: oneshot::Sender<()>,
    monitor: JoinHandle<io::Result<()>>,
    port: u16,
}

#[derive(Default)]
pub(crate) struct EngineProcesses {
    running: HashMap<String, RunningEngine>,
    pub alt_port_infos: HashMap<String, String>,
}

impl EngineProcesses {
    pub async fn launch_engine(
        &mut self,
        app: &AppHandle,
        engine: &EngineInfo,
        use_gpu: bool,
    ) -> Result<(), String> {
        if !engine.execution_enabled {
            return Ok(());
        }
        if self
            .running
            .get(&engine.uuid)
            .is_some_and(|running| !running.monitor.is_finished())
        {
            log::warn!("ENGINE {}: Process already running", engine.uuid);
            return Ok(());
        }
        self.running.remove(&engine.uuid);
        self.alt_port_infos.remove(&engine.uuid);
        let default_port = if engine.default_port.is_empty() {
            0
        } else {
            engine
                .default_port
                .parse::<u16>()
                .map_err(|error| error.to_string())?
        };
        // A sequentially spawned engine may not have bound its chosen port yet.
        let alt_port = find_alt_port(&engine.hostname, default_port, |port| {
            self.running
                .values()
                .any(|running| running.port == port && !running.monitor.is_finished())
        })
        .await
        .map_err(|error| format!("Could not find a port for {}: {error}", engine.name))?;
        let port_arg = alt_port.clone().unwrap_or_else(|| default_port.to_string());
        let port = port_arg.parse::<u16>().map_err(|error| error.to_string())?;
        if let Some(port) = alt_port {
            log::warn!(
                "ENGINE {}: Applied alternative port: {default_port} -> {port}",
                engine.uuid
            );
            self.alt_port_infos.insert(engine.uuid.clone(), port);
        }

        let mut command = Command::new(&engine.execution_file_path);
        command.args(&engine.execution_args);
        if use_gpu {
            command.arg("--use_gpu");
        }
        command
            .args(["--host", &engine.hostname, "--port", &port_arg])
            .env("VV_OUTPUT_LOG_UTF8", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(parent) = engine.execution_file_path.parent() {
            command.current_dir(parent);
        }
        #[cfg(unix)]
        command.process_group(0);
        #[cfg(windows)]
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
        log::info!("ENGINE {}: Starting {command:?}", engine.uuid);
        let mut child = command.spawn().map_err(|error| error.to_string())?;
        if let Some(stdout) = child.stdout.take() {
            tokio::spawn(log_output(stdout, engine.uuid.clone(), log::Level::Info));
        }
        if let Some(stderr) = child.stderr.take() {
            tokio::spawn(log_output(stderr, engine.uuid.clone(), log::Level::Error));
        }
        let (stop, stop_request) = oneshot::channel();
        let monitor = tokio::spawn(monitor_engine(
            app.clone(),
            engine.uuid.clone(),
            engine.name.clone(),
            child,
            stop_request,
        ));
        self.running.insert(
            engine.uuid.clone(),
            RunningEngine {
                stop,
                monitor,
                port,
            },
        );
        Ok(())
    }

    pub async fn kill_engine(&mut self, engine_id: &str) -> Result<(), String> {
        if let Some(running) = self.running.remove(engine_id) {
            stop_engine(running).await?;
        }
        Ok(())
    }

    pub async fn kill_all_engines(&mut self) {
        join_all(self.running.drain().map(|(engine_id, running)| async move {
            if let Err(error) = stop_engine(running).await {
                log::error!("ENGINE {engine_id}: Could not kill engine: {error}");
            }
        }))
        .await;
        self.alt_port_infos.clear();
    }
}

async fn stop_engine(running: RunningEngine) -> Result<(), String> {
    let _ = running.stop.send(());
    running
        .monitor
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}

async fn monitor_engine(
    app: AppHandle,
    engine_id: String,
    name: String,
    mut child: Child,
    stop: oneshot::Receiver<()>,
) -> io::Result<()> {
    let (will_quit, status) = tokio::select! {
        biased;
        _ = stop => (true, kill_process_tree(&mut child).await),
        status = child.wait() => (false, status),
    };
    if !will_quit {
        let detail = match status {
            Ok(status) => status.to_string(),
            Err(error) => error.to_string(),
        };
        report_engine_error(&app, &engine_id, &name, &detail);
        return Ok(());
    }
    log::info!("ENGINE {engine_id}: Stopped: {status:?}");
    status.map(|_| ())
}

pub(crate) fn report_engine_error(app: &AppHandle, engine_id: &str, name: &str, detail: &str) {
    log::error!("ENGINE {engine_id}: {detail}");
    if let Some(window) = app.get_webview_window(MAIN) {
        if let Err(error) = window.emit_to(
            MAIN,
            "voicevox://detected-engine-error",
            json!({"engineId": engine_id}),
        ) {
            log::error!("Could not emit engine error: {error}");
        }
    }
    show_native_error(
        app,
        "音声合成エンジンエラー",
        format!("{name}が異常終了しました。エンジンを再起動してください。\n{detail}"),
    );
}

async fn log_output(mut output: impl AsyncRead + Unpin, engine_id: String, level: log::Level) {
    let mut buffer = [0; 8192];
    loop {
        match output.read(&mut buffer).await {
            Ok(0) => break,
            Ok(len) => log::log!(
                level,
                "ENGINE {engine_id}: {}",
                String::from_utf8_lossy(&buffer[..len]).trim_end()
            ),
            Err(error) => {
                log::warn!("ENGINE {engine_id}: Could not read process output: {error}");
                break;
            }
        }
    }
}

async fn kill_process_tree(child: &mut Child) -> io::Result<std::process::ExitStatus> {
    let tree_result = match child.id() {
        Some(pid) => signal_process_tree(pid).await,
        None => Ok(()),
    };
    if let Err(error) = tree_result {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        // Reap the root even if the OS could not stop its entire tree.
        child.kill().await?;
        return Err(error);
    }
    child.wait().await
}

#[cfg(unix)]
async fn signal_process_tree(pid: u32) -> io::Result<()> {
    let pgid = i32::try_from(pid)
        .ok()
        .filter(|pid| *pid > 0)
        .ok_or_else(|| io::Error::other("Invalid engine process group"))?;
    // SAFETY: the child was spawned in its own group; pgid is its positive PID.
    if unsafe { libc::killpg(pgid, libc::SIGKILL) } == 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::ESRCH) {
        Ok(())
    } else {
        Err(error)
    }
}

#[cfg(windows)]
async fn signal_process_tree(pid: u32) -> io::Result<()> {
    let output = Command::new("taskkill.exe")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .creation_flags(0x08000000) // CREATE_NO_WINDOW
        .output()
        .await?;
    if output.status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "taskkill failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        )))
    }
}
