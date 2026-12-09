import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  invokeVoid,
  listenForPayload,
  logToBackend,
  reportTauriIpcError,
} from "./ipc";
import { welcomeSandboxKey, type WelcomeSandbox } from "@/welcome/preloadType";

let ipcListenersReady: Promise<unknown> = Promise.resolve();

const api: WelcomeSandbox = {
  installEngine: (args) => invokeVoid("welcome_install_engine", args),
  getDownloadableDefaultEnginePackageIds: () =>
    invoke("welcome_get_downloadable_default_engine_package_ids"),
  getEnginePackageEmbeddedInfo: (engineId) =>
    invoke("welcome_get_engine_package_embedded_info", { engineId }),
  getEnginePackageCurrentInfo: (engineId) =>
    invoke("welcome_get_engine_package_current_info", { engineId }),
  getEnginePackageLatestInfo: (engineId) =>
    invoke("welcome_get_engine_package_latest_info", { engineId }),
  launchMainWindow: () => invokeVoid("welcome_launch_main_window"),
  getCurrentTheme: () => invoke("welcome_get_current_theme"),
  displayReady: async () => {
    await ipcListenersReady;
    await invoke("welcome_display_ready");
  },
  registerIpcHandler: ({
    updateEngineDownloadProgress,
    detectMaximized,
    detectUnmaximized,
    detectEnterFullscreen,
    detectLeaveFullscreen,
  }) => {
    const options = { target: "welcome" };
    ipcListenersReady = Promise.all([
      ipcListenersReady,
      updateEngineDownloadProgress &&
        listenForPayload(
          "welcome",
          "voicevox-welcome://update-engine-download-progress",
          updateEngineDownloadProgress,
        ),
      detectMaximized &&
        listen(
          "voicevox-welcome://detect-maximized",
          () => detectMaximized(),
          options,
        ),
      detectUnmaximized &&
        listen(
          "voicevox-welcome://detect-unmaximized",
          () => detectUnmaximized(),
          options,
        ),
      detectEnterFullscreen &&
        listen(
          "voicevox-welcome://detect-enter-fullscreen",
          () => detectEnterFullscreen(),
          options,
        ),
      detectLeaveFullscreen &&
        listen(
          "voicevox-welcome://detect-leave-fullscreen",
          () => detectLeaveFullscreen(),
          options,
        ),
    ]);
    void ipcListenersReady.catch(reportTauriIpcError);
  },
  isMaximizedWindow: () => invoke("welcome_is_maximized_window"),
  minimizeWindow: () => invokeVoid("welcome_minimize_window"),
  toggleMaximizeWindow: () => invokeVoid("welcome_toggle_maximize_window"),
  closeWindow: () => invokeVoid("welcome_close_window"),
  logError: (...params) => logToBackend("welcome_log_error", "error", params),
  logWarn: (...params) => logToBackend("welcome_log_warn", "warn", params),
  logInfo: (...params) => logToBackend("welcome_log_info", "info", params),
};

// @ts-expect-error readonlyになっているが、初期化処理はここで行うので問題ない
window[welcomeSandboxKey] = api;
