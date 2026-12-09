use crate::{
    app_state::AppState,
    config::{ConfigManager, HotkeySetting},
    device,
    downloader::EnginePackageLatestInfo,
    engine_and_vvpp::find_engine,
    engine_info::{self, EngineInfo},
    file_helper::{self, FileResult},
    logger::renderer_log,
    window_state::{MAIN, WELCOME},
};
use log::Level;
use serde_json::Value;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};
use tauri::{AppHandle, State, Theme, WebviewWindow};
use tauri_plugin_opener::OpenerExt;

type IpcResult<T = ()> = Result<T, String>;

fn ipc_result<T>(result: Result<T, impl std::fmt::Display>) -> IpcResult<T> {
    result.map_err(|error| error.to_string())
}

#[tauri::command]
pub(crate) async fn get_alt_port_infos(
    state: State<'_, AppState>,
) -> IpcResult<HashMap<String, String>> {
    Ok(state.engine_and_vvpp.alt_port_infos().await)
}

#[tauri::command]
pub(crate) fn get_initial_project_file_path(state: State<'_, AppState>) -> Option<String> {
    state
        .initial_project_file_path
        .as_ref()
        .map(|path| path.to_string_lossy().into_owned())
}

#[tauri::command]
pub(crate) async fn write_file(file_path: PathBuf, buffer: Vec<u8>) -> IpcResult<FileResult<()>> {
    ipc_result(
        tauri::async_runtime::spawn_blocking(move || {
            file_helper::write_file_result(&file_path, &buffer)
        })
        .await,
    )
}

#[tauri::command]
pub(crate) async fn read_file(file_path: PathBuf) -> IpcResult<FileResult<Vec<u8>>> {
    ipc_result(
        tauri::async_runtime::spawn_blocking(move || file_helper::read_file_result(&file_path))
            .await,
    )
}

#[tauri::command]
pub(crate) async fn is_available_gpu_mode() -> bool {
    tauri::async_runtime::spawn_blocking(device::is_available_gpu_mode)
        .await
        .unwrap_or(false)
}

#[tauri::command]
pub(crate) fn is_maximized_window(window: WebviewWindow) -> IpcResult<bool> {
    ipc_result(window.is_maximized())
}

#[tauri::command]
pub(crate) fn close_window(app: AppHandle, state: State<'_, AppState>) {
    state.shutdown(&app, 0);
}

#[tauri::command]
pub(crate) async fn launch_welcome_window(app: AppHandle, state: State<'_, AppState>) -> IpcResult {
    state.switch_window(&app, WELCOME).await
}

#[tauri::command]
pub(crate) fn minimize_window(window: WebviewWindow) -> IpcResult {
    ipc_result(window.minimize())
}

#[tauri::command]
pub(crate) fn toggle_maximize_window(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> IpcResult {
    ipc_result(state.windows.toggle_maximize(&window))
}

#[tauri::command]
pub(crate) fn toggle_fullscreen(window: WebviewWindow, state: State<'_, AppState>) -> IpcResult {
    ipc_result(state.windows.toggle_fullscreen(&window))
}

#[tauri::command]
pub(crate) fn zoom_in(window: WebviewWindow, state: State<'_, AppState>) -> IpcResult {
    ipc_result(state.windows.change_zoom(&window, Some(0.1)))
}

#[tauri::command]
pub(crate) fn zoom_out(window: WebviewWindow, state: State<'_, AppState>) -> IpcResult {
    ipc_result(state.windows.change_zoom(&window, Some(-0.1)))
}

#[tauri::command]
pub(crate) fn zoom_reset(window: WebviewWindow, state: State<'_, AppState>) -> IpcResult {
    ipc_result(state.windows.change_zoom(&window, None))
}

#[tauri::command]
pub(crate) fn log_error(params: Vec<Value>) {
    renderer_log(Level::Error, MAIN, params);
}

#[tauri::command]
pub(crate) fn log_warn(params: Vec<Value>) {
    renderer_log(Level::Warn, MAIN, params);
}

#[tauri::command]
pub(crate) fn log_info(params: Vec<Value>) {
    renderer_log(Level::Info, MAIN, params);
}

#[tauri::command]
pub(crate) fn open_log_directory(app: AppHandle, state: State<'_, AppState>) -> IpcResult {
    open_directory(&app, &state.paths.logs_dir)
}

fn open_directory(app: &AppHandle, path: &Path) -> IpcResult {
    let path = ipc_result(std::path::absolute(path))?;
    ipc_result(app.opener().open_path(path.to_string_lossy(), None::<&str>))
}

#[tauri::command]
pub(crate) fn engine_infos(app: AppHandle, state: State<'_, AppState>) -> Vec<EngineInfo> {
    engine_info::fetch_engine_infos(&app, &state.paths, &state.config)
}

#[tauri::command]
pub(crate) async fn restart_engine(
    app: AppHandle,
    state: State<'_, AppState>,
    engine_id: String,
) -> IpcResult {
    let _operation = state.engine_operation(MAIN).await?;
    state
        .engine_and_vvpp
        .restart_engine(&app, &state.paths, &state.config, &engine_id)
        .await
}

#[tauri::command]
pub(crate) fn open_engine_directory(
    app: AppHandle,
    state: State<'_, AppState>,
    engine_id: String,
) -> IpcResult {
    let infos = engine_info::fetch_engine_infos(&app, &state.paths, &state.config);
    let path = find_engine(&infos, &engine_id)?
        .path
        .as_deref()
        .ok_or_else(|| format!("Engine directory not found: {engine_id}"))?;
    open_directory(&app, path)
}

#[tauri::command]
pub(crate) fn hotkey_settings(
    state: State<'_, AppState>,
    new_data: Option<HotkeySetting>,
) -> IpcResult<Vec<Value>> {
    ipc_result(state.config.hotkey_settings(new_data))
}

#[tauri::command]
pub(crate) fn check_file_exists(file: PathBuf) -> bool {
    file_helper::check_file_exists(&file)
}

#[tauri::command]
pub(crate) fn change_pin_window(window: WebviewWindow, state: State<'_, AppState>) -> IpcResult {
    ipc_result(state.windows.toggle_pin(&window))
}

#[tauri::command]
pub(crate) fn get_default_toolbar_setting() -> [&'static str; 6] {
    ConfigManager::get_default_toolbar_setting()
}

#[tauri::command]
pub(crate) fn set_native_theme(app: AppHandle, source: String) -> IpcResult {
    let theme = match source.as_str() {
        "system" => None,
        "light" => Some(Theme::Light),
        "dark" => Some(Theme::Dark),
        _ => return Err(format!("Unknown native theme: {source}")),
    };
    app.set_theme(theme);
    Ok(())
}

#[tauri::command]
pub(crate) fn vuex_ready(window: WebviewWindow, state: State<'_, AppState>) -> IpcResult {
    ipc_result(state.main_ready(&window))
}

#[tauri::command]
pub(crate) fn get_setting(state: State<'_, AppState>, key: String) -> IpcResult<Value> {
    ipc_result(state.config.get_setting(&key))
}

#[tauri::command]
pub(crate) fn set_setting(
    state: State<'_, AppState>,
    key: String,
    new_value: Value,
) -> IpcResult<Value> {
    ipc_result(state.config.set_setting(key, new_value))
}

#[tauri::command]
pub(crate) fn set_engine_setting(
    state: State<'_, AppState>,
    engine_id: String,
    engine_setting: Value,
) -> IpcResult {
    ipc_result(state.config.set_engine_setting(engine_id, engine_setting))
}

#[tauri::command]
pub(crate) async fn install_vvpp_engine(state: State<'_, AppState>, path: PathBuf) -> IpcResult {
    let _operation = state.engine_operation(MAIN).await?;
    state
        .engine_and_vvpp
        .install_vvpp_engine(&state.paths, &path)
        .await
}

#[tauri::command]
pub(crate) async fn uninstall_vvpp_engine(
    app: AppHandle,
    state: State<'_, AppState>,
    engine_id: String,
) -> IpcResult {
    let _operation = state.engine_operation(MAIN).await?;
    state
        .engine_and_vvpp
        .uninstall_vvpp_engine(&app, &state.paths, &state.config, &engine_id)
        .await
}

#[tauri::command]
pub(crate) fn validate_engine_dir(
    app: AppHandle,
    state: State<'_, AppState>,
    engine_dir: PathBuf,
) -> &'static str {
    engine_info::validate_engine_dir(&app, &state.paths, &state.config, &engine_dir)
}

#[tauri::command]
pub(crate) async fn reload_app(
    window: WebviewWindow,
    state: State<'_, AppState>,
    is_multi_engine_off_mode: Option<bool>,
) -> IpcResult {
    state
        .reload_main(&window, is_multi_engine_off_mode.unwrap_or(false))
        .await
}

#[tauri::command]
pub(crate) fn get_downloadable_default_engine_package_ids(
    state: State<'_, AppState>,
) -> Vec<String> {
    engine_info::get_downloadable_default_engine_package_ids(&state.paths)
}

#[tauri::command]
pub(crate) fn get_engine_package_update_infos_url(
    state: State<'_, AppState>,
    engine_id: String,
) -> IpcResult<String> {
    engine_info::get_engine_package_update_infos_url(&state.paths, &engine_id)
}

#[tauri::command]
pub(crate) async fn welcome_install_engine(
    app: AppHandle,
    state: State<'_, AppState>,
    engine_id: String,
    target: String,
) -> IpcResult {
    let _operation = state.engine_operation(WELCOME).await?;
    state
        .engine_and_vvpp
        .install_engine_package(&app, &state.paths, &engine_id, &target)
        .await
}

#[tauri::command]
pub(crate) fn welcome_get_downloadable_default_engine_package_ids(
    state: State<'_, AppState>,
) -> Vec<String> {
    get_downloadable_default_engine_package_ids(state)
}

#[tauri::command]
pub(crate) fn welcome_get_engine_package_embedded_info(
    state: State<'_, AppState>,
    engine_id: String,
) -> IpcResult<Value> {
    state
        .engine_and_vvpp
        .engine_package_embedded_info(&state.paths, &engine_id)
}

#[tauri::command]
pub(crate) fn welcome_get_engine_package_current_info(
    app: AppHandle,
    state: State<'_, AppState>,
    engine_id: String,
) -> IpcResult<Value> {
    state
        .engine_and_vvpp
        .engine_package_current_info(&app, &state.paths, &state.config, &engine_id)
}

#[tauri::command]
pub(crate) async fn welcome_get_engine_package_latest_info(
    state: State<'_, AppState>,
    engine_id: String,
) -> IpcResult<EnginePackageLatestInfo> {
    state
        .engine_and_vvpp
        .engine_package_latest_info(&state.paths, &engine_id)
        .await
}

#[tauri::command]
pub(crate) async fn welcome_launch_main_window(
    app: AppHandle,
    state: State<'_, AppState>,
) -> IpcResult {
    state.switch_window(&app, MAIN).await
}

#[tauri::command]
pub(crate) fn welcome_get_current_theme(state: State<'_, AppState>) -> IpcResult<String> {
    ipc_result(serde_json::from_value(ipc_result(
        state.config.get_setting("currentTheme"),
    )?))
}

#[tauri::command]
pub(crate) fn welcome_display_ready(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> IpcResult {
    ipc_result(state.windows.show_ready(&window))
}

#[tauri::command]
pub(crate) fn welcome_is_maximized_window(window: WebviewWindow) -> IpcResult<bool> {
    is_maximized_window(window)
}

#[tauri::command]
pub(crate) fn welcome_minimize_window(window: WebviewWindow) -> IpcResult {
    minimize_window(window)
}

#[tauri::command]
pub(crate) fn welcome_toggle_maximize_window(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> IpcResult {
    toggle_maximize_window(window, state)
}

#[tauri::command]
pub(crate) fn welcome_close_window(app: AppHandle, state: State<'_, AppState>) {
    close_window(app, state);
}

#[tauri::command]
pub(crate) fn welcome_log_error(params: Vec<Value>) {
    renderer_log(Level::Error, WELCOME, params);
}

#[tauri::command]
pub(crate) fn welcome_log_warn(params: Vec<Value>) {
    renderer_log(Level::Warn, WELCOME, params);
}

#[tauri::command]
pub(crate) fn welcome_log_info(params: Vec<Value>) {
    renderer_log(Level::Info, WELCOME, params);
}
