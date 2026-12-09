# Tauri v3 alpha (CEF) IPC contract

`pnpm run tauri:serve` runs the Tauri development shell; `pnpm run tauri:build`
builds the renderer and packages the shell. On Linux, CEF uses GTK4 and native
file dialogs use the XDG desktop portal.

The backend creates either the main or welcome window at startup. Each starts
hidden and is shown after its renderer has registered its IPC listeners and
signaled readiness (`vuex_ready` or `welcome_display_ready`).

## Commands

Command names are snake_case; JSON argument keys and payload fields are
camelCase. Return types follow [`Sandbox`](../../type/preload.ts) and
[`WelcomeSandbox`](../../welcome/preloadType.ts). Commands with no return value
resolve to JSON `null`, which callers ignore. Cancellation of a dialog and an
absent initial project path return `null` (the loader returns `undefined`).
Optional object fields should be omitted; an absent top-level setting value is
represented by `null`.

### Main window

| Command | Top-level arguments |
| --- | --- |
| `get_alt_port_infos` | — |
| `get_initial_project_file_path` | — |
| `show_save_directory_dialog` | `title` |
| `show_open_directory_dialog` | `title` |
| `show_open_file_dialog` | `title`, `name`, `mimeType`, `extensions`, `defaultPath?` |
| `show_save_file_dialog` | `title`, `name`, `extensions`, `defaultPath?` |
| `write_file` | `filePath`, `buffer` (byte array) |
| `read_file` | `filePath` |
| `is_available_gpu_mode` | — |
| `is_maximized_window` | — |
| `close_window` | — |
| `launch_welcome_window` | — |
| `minimize_window` | — |
| `toggle_maximize_window` | — |
| `toggle_fullscreen` | — |
| `zoom_in` | — |
| `zoom_out` | — |
| `zoom_reset` | — |
| `log_error`, `log_warn`, `log_info` | `params` (JSON array; JS `Error`s become stack/message strings) |
| `open_log_directory` | — |
| `engine_infos` | — |
| `restart_engine` | `engineId` |
| `open_engine_directory` | `engineId` |
| `hotkey_settings` | `newData?` |
| `check_file_exists` | `file` |
| `change_pin_window` | — |
| `get_default_toolbar_setting` | — |
| `set_native_theme` | `source` |
| `vuex_ready` | — |
| `get_setting` | `key` |
| `set_setting` | `key`, `newValue` |
| `set_engine_setting` | `engineId`, `engineSetting` |
| `install_vvpp_engine` | `path` |
| `uninstall_vvpp_engine` | `engineId` |
| `validate_engine_dir` | `engineDir` |
| `reload_app` | `isMultiEngineOffMode?` |
| `get_downloadable_default_engine_package_ids` | — |
| `get_engine_package_update_infos_url` | `engineId` |

`write_file` returns `{ ok: true }`. `read_file` returns
`{ ok: true, value: number[] }`. Both return
`{ ok: false, error: string, code?: string | null }` on file I/O failure. The
loader restores `Error` instances, and restores a `Uint8Array` for successful reads.

`getPathForFile` is local to the renderer: it returns `""` because a WebView DOM
`File` has no native path. The main window uses HTML5 drag-and-drop rather than
`tauri://drag-drop`; the editor reads the dropped `File` directly.

### Welcome window

| Command | Top-level arguments |
| --- | --- |
| `welcome_install_engine` | `engineId`, `target` |
| `welcome_get_downloadable_default_engine_package_ids` | — |
| `welcome_get_engine_package_embedded_info` | `engineId` |
| `welcome_get_engine_package_current_info` | `engineId` |
| `welcome_get_engine_package_latest_info` | `engineId` |
| `welcome_launch_main_window` | — |
| `welcome_get_current_theme` | — |
| `welcome_display_ready` | — |
| `welcome_is_maximized_window` | — |
| `welcome_minimize_window` | — |
| `welcome_toggle_maximize_window` | — |
| `welcome_close_window` | — |
| `welcome_log_error`, `welcome_log_warn`, `welcome_log_info` | `params` (same as main) |

## Events

Target the corresponding `main` or `welcome` window label when emitting. Events
marked `—` have no payload. Payloads are single objects, not positional arrays.

| Target | Event | Payload |
| --- | --- | --- |
| `main` | `voicevox://load-project-file` | `{ filePath: string }` |
| `main` | `voicevox://detect-maximized` | — |
| `main` | `voicevox://detect-unmaximized` | — |
| `main` | `voicevox://detected-engine-error` | `{ engineId: EngineId }` |
| `main` | `voicevox://detect-pinned` | — |
| `main` | `voicevox://detect-unpinned` | — |
| `main` | `voicevox://detect-enter-fullscreen` | — |
| `main` | `voicevox://detect-leave-fullscreen` | — |
| `main` | `voicevox://check-edited-and-not-save` | `{ nextAction: "close" or "reload" or "switchToWelcome", isMultiEngineOffMode?: boolean }` |
| `main` | `voicevox://detect-resized` | `{ width: number, height: number }` |
| `welcome` | `voicevox-welcome://update-engine-download-progress` | `{ engineId: EngineId, progress: number, type: "download" or "install" }` |
| `welcome` | `voicevox-welcome://detect-maximized` | — |
| `welcome` | `voicevox-welcome://detect-unmaximized` | — |
| `welcome` | `voicevox-welcome://detect-enter-fullscreen` | — |
| `welcome` | `voicevox-welcome://detect-leave-fullscreen` | — |
