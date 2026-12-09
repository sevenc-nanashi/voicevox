use crate::{
    config::ConfigManager,
    dialogs::{confirm_native, show_native_error},
    engine_and_vvpp::EngineAndVvppController,
    logger,
    paths::Paths,
    vvpp::is_vvpp_file,
    window_state::{WindowState, MAIN, WELCOME},
};
use serde_json::json;
use std::{
    env,
    path::{Path, PathBuf},
    sync::Mutex,
};
use tauri::{
    App, AppHandle, Emitter, Manager, RunEvent, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
    Window, WindowEvent,
};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
use tokio::sync::{Mutex as AsyncMutex, MutexGuard as AsyncMutexGuard};

#[derive(Clone, Copy, PartialEq, Eq)]
enum QuitState {
    Unconfirmed,
    Dirty,
    Done,
    Switch,
}

struct Session {
    quit_state: QuitState,
    active_window: &'static str,
    main_ready: bool,
    pending_project_files: Vec<PathBuf>,
}

pub(crate) struct AppState {
    pub paths: Paths,
    pub config: ConfigManager,
    pub windows: WindowState,
    pub engine_and_vvpp: EngineAndVvppController,
    pub initial_project_file_path: Option<PathBuf>,
    session: Mutex<Session>,
    lifecycle: AsyncMutex<()>,
}

pub(crate) fn setup(app: &mut App) -> Result<(), Box<dyn std::error::Error>> {
    let paths = Paths::load(app.config().product_name.as_deref().unwrap_or("VOICEVOX"))?;
    logger::init(&paths.logs_dir)?;
    let config = ConfigManager::load(&paths).map_err(|error| {
        format!(
            "Could not load {}: {error}",
            paths.user_data_dir.join("config.json").display()
        )
    })?;
    let windows = WindowState::load(&paths.user_data_dir);
    let cwd = env::current_dir()?;
    let arguments = env::args_os()
        .skip(1)
        .map(|path| cwd.join(path))
        .collect::<Vec<_>>();
    let initial_project_file_path = arguments.iter().find(|path| is_project_file(path)).cloned();
    let vvpp = arguments.into_iter().find(|path| is_vvpp_file(path));
    app.manage(AppState {
        paths,
        config,
        windows,
        engine_and_vvpp: EngineAndVvppController::new()?,
        initial_project_file_path,
        session: Mutex::new(Session {
            quit_state: QuitState::Switch,
            active_window: MAIN,
            main_ready: false,
            pending_project_files: Vec::new(),
        }),
        lifecycle: AsyncMutex::default(),
    });
    let app = app.handle().clone();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        if let Err(error) = state.startup(&app, vvpp.as_deref()).await {
            log::error!("Could not start VOICEVOX: {error}");
            state.shutdown(&app, 1);
        }
    });
    Ok(())
}

impl AppState {
    async fn startup(&self, app: &AppHandle, vvpp: Option<&Path>) -> tauri::Result<()> {
        let _lifecycle = self.lifecycle.lock().await;
        if let Some(path) = vvpp {
            if self.confirm_vvpp(app, MAIN).await {
                self.install_external_vvpp(app, path).await;
            }
        }
        let label = if self
            .engine_and_vvpp
            .should_open_welcome(app, &self.paths, &self.config)
        {
            WELCOME
        } else {
            self.launch_engines(app).await;
            MAIN
        };
        self.session.lock().unwrap().active_window = label;
        let result = self.create_window(app, label);
        self.session.lock().unwrap().quit_state = QuitState::Unconfirmed;
        result.map(|_| ())
    }

    fn create_window(&self, app: &AppHandle, label: &str) -> tauri::Result<WebviewWindow> {
        let mut config = app
            .config()
            .app
            .windows
            .iter()
            .find(|window| window.label == label)
            .expect("missing VOICEVOX window configuration")
            .clone();
        if label == MAIN {
            self.windows.apply_main_geometry(app, &mut config);
            config.url = WebviewUrl::App("index.html?isMultiEngineOffMode=false".into());
        }
        WebviewWindowBuilder::from_config(app, &config)?.build()
    }

    async fn launch_engines(&self, app: &AppHandle) {
        self.engine_and_vvpp
            .launch_engines(app, &self.paths, &self.config)
            .await;
    }

    async fn cleanup_engines(&self, app: &AppHandle) {
        self.engine_and_vvpp.cleanup_engines(app, &self.paths).await;
    }

    pub async fn engine_operation(&self, window: &str) -> Result<AsyncMutexGuard<'_, ()>, String> {
        let lifecycle = self.lifecycle.lock().await;
        let session = self.session.lock().unwrap();
        if session.quit_state != QuitState::Unconfirmed || session.active_window != window {
            return Err("The window is no longer active".into());
        }
        Ok(lifecycle)
    }

    pub async fn switch_window(&self, app: &AppHandle, target: &'static str) -> Result<(), String> {
        let _lifecycle = self.lifecycle.lock().await;
        let previous = {
            let mut session = self.session.lock().unwrap();
            if session.quit_state != QuitState::Unconfirmed {
                return Err("Window transition already in progress".into());
            }
            let previous = session.active_window;
            if previous == target {
                return Ok(());
            }
            session.quit_state = QuitState::Switch;
            previous
        };
        let result = self.switch_window_inner(app, previous, target).await;
        self.session.lock().unwrap().quit_state = QuitState::Unconfirmed;
        if result.is_err() && app.get_webview_window(previous).is_none() {
            self.shutdown(app, 1);
        }
        result.map_err(|error| error.to_string())
    }

    async fn switch_window_inner(
        &self,
        app: &AppHandle,
        previous: &str,
        target: &'static str,
    ) -> tauri::Result<()> {
        if previous == MAIN {
            self.save_window_state(app);
        }
        if let Some(window) = app.get_webview_window(previous) {
            window.destroy()?;
        }
        {
            let mut session = self.session.lock().unwrap();
            session.active_window = target;
            session.main_ready = false;
        }
        if previous == MAIN {
            self.cleanup_engines(app).await;
        }
        if target == MAIN {
            self.launch_engines(app).await;
        }
        self.create_window(app, target)?;
        Ok(())
    }

    pub fn main_ready(&self, window: &WebviewWindow) -> tauri::Result<()> {
        self.windows.show_ready(window)?;
        let mut session = self.session.lock().unwrap();
        session.main_ready = true;
        for path in session.pending_project_files.drain(..) {
            emit_load_project(window.app_handle(), &path);
        }
        Ok(())
    }

    pub async fn reload_main(
        &self,
        window: &WebviewWindow,
        is_multi_engine_off_mode: bool,
    ) -> Result<(), String> {
        let _lifecycle = self.lifecycle.lock().await;
        let current = window.url().map_err(|error| error.to_string())?;
        let mut next = current.clone();
        next.set_query(None);
        next.query_pairs_mut().append_pair(
            "isMultiEngineOffMode",
            if is_multi_engine_off_mode {
                "true"
            } else {
                "false"
            },
        );
        {
            let mut session = self.session.lock().unwrap();
            if session.quit_state != QuitState::Unconfirmed || session.active_window != MAIN {
                return Err("The window is no longer active".into());
            }
            session.quit_state = QuitState::Switch;
        }
        if let Err(error) = window.hide() {
            self.session.lock().unwrap().quit_state = QuitState::Unconfirmed;
            return Err(error.to_string());
        }
        self.session.lock().unwrap().main_ready = false;
        let app = window.app_handle();
        self.cleanup_engines(app).await;
        self.launch_engines(app).await;
        let result = if current == next {
            window.reload()
        } else {
            window.navigate(next)
        };
        self.session.lock().unwrap().quit_state = QuitState::Unconfirmed;
        if result.is_err() {
            let _ = self.main_ready(window);
        } else {
            window.show().map_err(|error| error.to_string())?;
        }
        result.map_err(|error| error.to_string())
    }

    fn save_window_state(&self, app: &AppHandle) {
        if let Err(error) = self.windows.save_main(app, &self.paths.user_data_dir) {
            log::warn!("Could not save window-state.json: {error}");
        }
    }

    pub fn shutdown(&self, app: &AppHandle, exit_code: i32) {
        {
            let mut session = self.session.lock().unwrap();
            if session.quit_state != QuitState::Unconfirmed {
                return;
            }
            session.quit_state = QuitState::Dirty;
        }
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let state = app.state::<AppState>();
            let _lifecycle = state.lifecycle.lock().await;
            if app.get_webview_window(MAIN).is_some() {
                state.save_window_state(&app);
            }
            state.cleanup_engines(&app).await;
            if let Err(error) = state.config.ensure_saved() {
                log::error!("Could not save config at shutdown: {error}");
            }
            state.session.lock().unwrap().quit_state = QuitState::Done;
            app.exit(exit_code);
        });
    }

    fn request_quit(&self, app: &AppHandle, prevent_quit: impl FnOnce()) {
        let (quit_state, active_window) = {
            let session = self.session.lock().unwrap();
            (session.quit_state, session.active_window)
        };
        if quit_state == QuitState::Done {
            return;
        }
        prevent_quit();
        if quit_state != QuitState::Unconfirmed {
            return;
        }
        if active_window == MAIN && app.get_webview_window(MAIN).is_some() {
            if let Err(error) = app.emit_to(
                MAIN,
                "voicevox://check-edited-and-not-save",
                json!({"nextAction": "close"}),
            ) {
                log::error!("Could not ask the main window to check for unsaved changes: {error}");
            }
        } else {
            self.shutdown(app, 0);
        }
    }

    fn forward_project(&self, app: &AppHandle, path: PathBuf) {
        let mut session = self.session.lock().unwrap();
        if session.main_ready {
            emit_load_project(app, &path);
        } else {
            session.pending_project_files.push(path);
        }
    }

    async fn confirm_vvpp(&self, app: &AppHandle, label: &str) -> bool {
        match self.config.get_setting("enableMultiEngine") {
            Ok(value) if value.as_bool() == Some(true) => (),
            Ok(_) => {
                app.dialog()
                    .message("マルチエンジン機能が無効です。vvppファイルを使用するには設定からマルチエンジン機能を有効にしてください。")
                    .title("マルチエンジン機能が無効です")
                    .show(|_| {});
                return false;
            }
            Err(error) => {
                log::error!("Could not read enableMultiEngine: {error}");
                return false;
            }
        }
        confirm_native(app, label, MessageDialogKind::Warning, "エンジン追加の確認", "この操作はコンピュータに損害を与える可能性があります。エンジンの配布元が信頼できない場合は追加しないでください。", "追加").await
    }

    async fn install_external_vvpp(&self, app: &AppHandle, path: &Path) -> bool {
        if let Err(error) = self
            .engine_and_vvpp
            .install_vvpp_engine(&self.paths, path)
            .await
        {
            log::warn!("Could not install {}: {error}", path.display());
            show_native_error(app, "インストールエラー", error);
            return false;
        }
        true
    }

    async fn forward_vvpp(&self, app: &AppHandle, path: &Path) {
        let label = self.session.lock().unwrap().active_window;
        if !self.confirm_vvpp(app, label).await {
            return;
        }
        let Ok(lifecycle) = self.engine_operation(label).await else {
            return;
        };
        let installed = self.install_external_vvpp(app, path).await;
        drop(lifecycle);
        if installed && app.get_webview_window(MAIN).is_some()
            && confirm_native(app, MAIN, MessageDialogKind::Info, "再読み込みが必要です", "VVPPファイルを読み込みました。反映には再読み込みが必要です。今すぐ再読み込みしますか？", "再読み込み").await
        {
            if let Err(error) = app.emit_to(MAIN, "voicevox://check-edited-and-not-save", json!({"nextAction": "reload"})) {
                log::warn!("Could not request a reload after VVPP installation: {error}");
            }
        }
    }
}

pub(crate) fn on_window_event(window: &Window, event: &WindowEvent) {
    let Some(state) = window.try_state::<AppState>() else {
        return;
    };
    if let WindowEvent::CloseRequested { api, .. } = event {
        state.request_quit(window.app_handle(), || api.prevent_close());
    } else {
        state.windows.handle_window_event(window, event);
    }
}

pub(crate) fn on_run_event(app: &AppHandle, event: RunEvent) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    match event {
        RunEvent::ExitRequested { api, .. } => state.request_quit(app, || api.prevent_exit()),
        #[cfg(target_os = "macos")]
        RunEvent::Opened { urls } => forward_files(
            app,
            &state,
            urls.into_iter().filter_map(|url| url.to_file_path().ok()),
        ),
        _ => {}
    }
}

pub(crate) fn on_second_instance(app: &AppHandle, args: Vec<String>, cwd: String) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let cwd = PathBuf::from(cwd);
    forward_files(
        app,
        &state,
        args.into_iter().skip(1).map(|path| cwd.join(path)),
    );
    let label = state.session.lock().unwrap().active_window;
    if let Some(window) = app.get_webview_window(label) {
        if let Err(error) = window.unminimize().and_then(|()| window.set_focus()) {
            log::warn!("Could not focus the existing window: {error}");
        }
    }
}

fn forward_files(app: &AppHandle, state: &AppState, paths: impl IntoIterator<Item = PathBuf>) {
    let mut vvpp = None;
    for path in paths {
        if is_project_file(&path) {
            state.forward_project(app, path);
        } else if vvpp.is_none() && is_vvpp_file(&path) {
            vvpp = Some(path);
        }
    }
    if let Some(path) = vvpp {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            app.state::<AppState>().forward_vvpp(&app, &path).await;
        });
    }
}

fn is_project_file(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension == "vvproj")
}

fn emit_load_project(app: &AppHandle, path: &Path) {
    if let Err(error) = app.emit_to(
        MAIN,
        "voicevox://load-project-file",
        json!({"filePath": path.to_string_lossy()}),
    ) {
        log::warn!(
            "Could not forward {} to the main window: {error}",
            path.display()
        );
    }
}
