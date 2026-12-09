mod app_state;
mod commands;
mod config;
mod device;
mod dialogs;
mod downloader;
mod engine_and_vvpp;
mod engine_info;
mod engine_process;
mod file_helper;
mod logger;
mod paths;
mod port_helper;
mod runtime_info;
mod vvpp;
mod window_state;

pub fn run() {
    use commands::*;
    use dialogs::*;

    tauri::Builder::default()
        .runtime(tauri_runtime_cef::Cef::default())
        .plugin(tauri_plugin_single_instance::init(
            app_state::on_second_instance,
        ))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(app_state::setup)
        .on_window_event(app_state::on_window_event)
        .invoke_handler(tauri::generate_handler![
            get_alt_port_infos,
            get_initial_project_file_path,
            show_save_directory_dialog,
            show_open_directory_dialog,
            show_open_file_dialog,
            show_save_file_dialog,
            write_file,
            read_file,
            is_available_gpu_mode,
            is_maximized_window,
            close_window,
            launch_welcome_window,
            minimize_window,
            toggle_maximize_window,
            toggle_fullscreen,
            zoom_in,
            zoom_out,
            zoom_reset,
            log_error,
            log_warn,
            log_info,
            open_log_directory,
            engine_infos,
            restart_engine,
            open_engine_directory,
            hotkey_settings,
            check_file_exists,
            change_pin_window,
            get_default_toolbar_setting,
            set_native_theme,
            vuex_ready,
            get_setting,
            set_setting,
            set_engine_setting,
            install_vvpp_engine,
            uninstall_vvpp_engine,
            validate_engine_dir,
            reload_app,
            get_downloadable_default_engine_package_ids,
            get_engine_package_update_infos_url,
            welcome_install_engine,
            welcome_get_downloadable_default_engine_package_ids,
            welcome_get_engine_package_embedded_info,
            welcome_get_engine_package_current_info,
            welcome_get_engine_package_latest_info,
            welcome_launch_main_window,
            welcome_get_current_theme,
            welcome_display_ready,
            welcome_is_maximized_window,
            welcome_minimize_window,
            welcome_toggle_maximize_window,
            welcome_close_window,
            welcome_log_error,
            welcome_log_warn,
            welcome_log_info,
        ])
        .build(tauri::generate_context!())
        .expect("failed to initialize VOICEVOX with Tauri")
        .run(app_state::on_run_event);
}
