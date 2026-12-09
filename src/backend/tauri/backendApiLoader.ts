import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  invokeNotification,
  invokeVoid,
  listenForPayload,
  logToBackend,
  reportTauriIpcError,
} from "./ipc";
import { SandboxKey, type ConfigType, type Sandbox } from "@/type/preload";
import { failure, success } from "@/type/result";
import { assertNonNullable } from "@/type/utility";

type FileFailure = { ok: false; code?: string | null; error: string };
type ReadFileResult = { ok: true; value: number[] } | FileFailure;
type WriteFileResult = { ok: true } | FileFailure;

let ipcListenersReady: Promise<unknown> = Promise.resolve();

function settingValueFromJson<Key extends keyof ConfigType>(
  key: Key,
  value: ConfigType[Key] | null,
): ConfigType[Key] {
  if (key !== "skipUpdateVersion" && key !== "skipEngineUpdateVersion") {
    assertNonNullable(value);
  }
  return (value ?? undefined) as ConfigType[Key];
}

const api: Sandbox = {
  getAltPortInfos: () => invoke("get_alt_port_infos"),
  getInitialProjectFilePath: async () =>
    (await invoke<string | null>("get_initial_project_file_path")) ?? undefined,
  showSaveDirectoryDialog: async (args) =>
    (await invoke<string | null>("show_save_directory_dialog", args)) ??
    undefined,
  showOpenDirectoryDialog: async (args) =>
    (await invoke<string | null>("show_open_directory_dialog", args)) ??
    undefined,
  showOpenFileDialog: async (args) =>
    (await invoke<string | null>("show_open_file_dialog", args)) ?? undefined,
  showSaveFileDialog: async (args) =>
    (await invoke<string | null>("show_save_file_dialog", args)) ?? undefined,
  writeFile: async ({ filePath, buffer }) => {
    const result = await invoke<WriteFileResult>("write_file", {
      filePath,
      buffer: Array.from(
        buffer instanceof Uint8Array ? buffer : new Uint8Array(buffer),
      ),
    });
    return result.ok
      ? success(undefined)
      : failure(result.code ?? undefined, new Error(result.error));
  },
  readFile: async ({ filePath }) => {
    const result = await invoke<ReadFileResult>("read_file", { filePath });
    return result.ok
      ? success(Uint8Array.from(result.value))
      : failure(result.code ?? undefined, new Error(result.error));
  },
  isAvailableGPUMode: () => invoke("is_available_gpu_mode"),
  isMaximizedWindow: () => invoke("is_maximized_window"),
  registerIpcHandler: (listeners) => {
    const options = { target: "main" };
    ipcListenersReady = Promise.all([
      ipcListenersReady,
      listenForPayload(
        "main",
        "voicevox://load-project-file",
        listeners.loadProjectFile,
      ),
      listen(
        "voicevox://detect-maximized",
        () => listeners.detectMaximized(),
        options,
      ),
      listen(
        "voicevox://detect-unmaximized",
        () => listeners.detectUnmaximized(),
        options,
      ),
      listenForPayload(
        "main",
        "voicevox://detected-engine-error",
        listeners.detectedEngineError,
      ),
      listen(
        "voicevox://detect-pinned",
        () => listeners.detectPinned(),
        options,
      ),
      listen(
        "voicevox://detect-unpinned",
        () => listeners.detectUnpinned(),
        options,
      ),
      listen(
        "voicevox://detect-enter-fullscreen",
        () => listeners.detectEnterFullscreen(),
        options,
      ),
      listen(
        "voicevox://detect-leave-fullscreen",
        () => listeners.detectLeaveFullscreen(),
        options,
      ),
      listenForPayload(
        "main",
        "voicevox://check-edited-and-not-save",
        listeners.checkEditedAndNotSave,
      ),
      listenForPayload(
        "main",
        "voicevox://detect-resized",
        listeners.detectResized,
      ),
    ]);
    void ipcListenersReady.catch(reportTauriIpcError);
  },
  closeWindow: () => invokeNotification("close_window"),
  launchWelcomeWindow: () => invokeNotification("launch_welcome_window"),
  minimizeWindow: () => invokeNotification("minimize_window"),
  toggleMaximizeWindow: () => invokeNotification("toggle_maximize_window"),
  toggleFullScreen: () => invokeNotification("toggle_fullscreen"),
  zoomIn: () => invokeNotification("zoom_in"),
  zoomOut: () => invokeNotification("zoom_out"),
  zoomReset: () => invokeNotification("zoom_reset"),
  logError: (...params) => logToBackend("log_error", "error", params),
  logWarn: (...params) => logToBackend("log_warn", "warn", params),
  logInfo: (...params) => logToBackend("log_info", "info", params),
  openLogDirectory: () => invokeNotification("open_log_directory"),
  engineInfos: () => invoke("engine_infos"),
  restartEngine: (engineId) => invokeVoid("restart_engine", { engineId }),
  openEngineDirectory: (engineId) =>
    invokeNotification("open_engine_directory", { engineId }),
  hotkeySettings: (newData) => invoke("hotkey_settings", { newData }),
  checkFileExists: (file) => invoke("check_file_exists", { file }),
  changePinWindow: () => invokeNotification("change_pin_window"),
  getDefaultToolbarSetting: () => invoke("get_default_toolbar_setting"),
  setNativeTheme: (source) =>
    invokeNotification("set_native_theme", { source }),
  vuexReady: () => {
    void ipcListenersReady.then(
      () => invokeNotification("vuex_ready"),
      () => {
        // 登録時にエラーをログに出しているので、準備完了通知だけ抑止する。
      },
    );
  },
  getSetting: async <Key extends keyof ConfigType>(key: Key) =>
    settingValueFromJson(
      key,
      await invoke<ConfigType[Key] | null>("get_setting", { key }),
    ),
  setSetting: async <Key extends keyof ConfigType>(
    key: Key,
    newValue: ConfigType[Key],
  ) =>
    settingValueFromJson(
      key,
      await invoke<ConfigType[Key] | null>("set_setting", {
        key,
        newValue: newValue ?? null,
      }),
    ),
  setEngineSetting: (engineId, engineSetting) =>
    invokeVoid("set_engine_setting", { engineId, engineSetting }),
  installVvppEngine: (path) => invokeVoid("install_vvpp_engine", { path }),
  uninstallVvppEngine: (engineId) =>
    invokeVoid("uninstall_vvpp_engine", { engineId }),
  validateEngineDir: (engineDir) =>
    invoke("validate_engine_dir", { engineDir }),
  reloadApp: (args) => invokeVoid("reload_app", args),
  // WebViewのDOM Fileにはネイティブのパスがないため、呼び出し元でFileを直接読み込む。
  getPathForFile: async () => "",
  getDownloadableDefaultEnginePackageIds: () =>
    invoke("get_downloadable_default_engine_package_ids"),
  getEnginePackageUpdateInfosUrl: (engineId) =>
    invoke("get_engine_package_update_infos_url", { engineId }),
};

// @ts-expect-error readonlyになっているが、初期化処理はここで行うので問題ない
window[SandboxKey] = api;
