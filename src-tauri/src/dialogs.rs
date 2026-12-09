use crate::{app_state::AppState, file_helper::is_path_within, paths::Paths};
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager, State, WebviewWindow};
use tauri_plugin_dialog::{
    DialogExt, FileDialogBuilder, MessageDialogButtons, MessageDialogKind, MessageDialogResult,
};
use tokio::sync::oneshot;

type FileDialog = FileDialogBuilder<tauri::DynRuntime>;

pub(crate) fn show_native_error(app: &AppHandle, title: &str, message: String) {
    app.dialog()
        .message(message)
        .title(title)
        .kind(MessageDialogKind::Error)
        .show(|_| {});
}

pub(crate) async fn confirm_native(
    app: &AppHandle,
    parent_label: &str,
    kind: MessageDialogKind,
    title: &str,
    message: &str,
    confirm: &str,
) -> bool {
    let (send, receive) = oneshot::channel();
    let mut dialog = app
        .dialog()
        .message(message)
        .title(title)
        .kind(kind)
        .buttons(MessageDialogButtons::OkCancelCustom(
            confirm.into(),
            "キャンセル".into(),
        ));
    if let Some(window) = app.get_webview_window(parent_label) {
        dialog = dialog.parent(&window);
    }
    dialog.show_with_result(|answer| {
        let _ = send.send(answer);
    });
    matches!(receive.await, Ok(MessageDialogResult::Custom(label)) if label == confirm)
}

#[derive(Clone, Copy)]
enum Pick {
    Directory,
    OpenFile,
    SaveFile,
}

#[tauri::command]
pub(crate) async fn show_save_directory_dialog(
    window: WebviewWindow,
    state: State<'_, AppState>,
    title: String,
) -> Result<Option<String>, String> {
    choose_save_location(&window, &state.paths, Pick::Directory, || {
        dialog(&window, &title)
    })
    .await
}

#[tauri::command]
pub(crate) async fn show_open_directory_dialog(
    window: WebviewWindow,
    title: String,
) -> Result<Option<String>, String> {
    pick_path(Pick::Directory, dialog(&window, &title)).await
}

#[tauri::command]
pub(crate) async fn show_open_file_dialog(
    window: WebviewWindow,
    title: String,
    name: String,
    mime_type: String,
    extensions: Vec<String>,
    default_path: Option<PathBuf>,
) -> Result<Option<String>, String> {
    // As in Electron, the native filter uses filename extensions rather than MIME types.
    let _ = mime_type;
    pick_path(
        Pick::OpenFile,
        file_dialog(&window, &title, &name, &extensions, default_path.as_deref()),
    )
    .await
}

#[tauri::command]
pub(crate) async fn show_save_file_dialog(
    window: WebviewWindow,
    state: State<'_, AppState>,
    title: String,
    name: String,
    extensions: Vec<String>,
    default_path: Option<PathBuf>,
) -> Result<Option<String>, String> {
    choose_save_location(&window, &state.paths, Pick::SaveFile, || {
        file_dialog(&window, &title, &name, &extensions, default_path.as_deref())
    })
    .await
}

fn dialog(window: &WebviewWindow, title: &str) -> FileDialog {
    window
        .dialog()
        .file()
        .set_parent(window)
        .set_title(title)
        .set_can_create_directories(true)
}

fn file_dialog(
    window: &WebviewWindow,
    title: &str,
    name: &str,
    extensions: &[String],
    default_path: Option<&Path>,
) -> FileDialog {
    let extensions = extensions.iter().map(String::as_str).collect::<Vec<_>>();
    let mut dialog = dialog(window, title).add_filter(name, &extensions);
    if let Some(path) = default_path {
        if path.is_dir() {
            dialog = dialog.set_directory(path);
        } else {
            if let Some(parent) = path.parent().filter(|path| !path.as_os_str().is_empty()) {
                dialog = dialog.set_directory(parent);
            }
            if let Some(name) = path.file_name() {
                dialog = dialog.set_file_name(name.to_string_lossy());
            }
        }
    }
    dialog
}

async fn pick_path(pick: Pick, dialog: FileDialog) -> Result<Option<String>, String> {
    let (send, receive) = oneshot::channel();
    let resolve = |choice| {
        let _ = send.send(choice);
    };
    match pick {
        Pick::Directory => dialog.pick_folder(resolve),
        Pick::OpenFile => dialog.pick_file(resolve),
        Pick::SaveFile => dialog.save_file(resolve),
    }
    receive
        .await
        .map_err(|error| error.to_string())?
        .map(|path| {
            path.into_path()
                .map(|path| path.to_string_lossy().into_owned())
                .map_err(|error| error.to_string())
        })
        .transpose()
}

async fn choose_save_location(
    window: &WebviewWindow,
    paths: &Paths,
    pick: Pick,
    dialog: impl Fn() -> FileDialog,
) -> Result<Option<String>, String> {
    const OVERRIDE: &str = "無視して保存";
    const RETRY: &str = "保存場所を変更";
    loop {
        let Some(choice) = pick_path(pick, dialog()).await? else {
            return Ok(None);
        };
        let path = Path::new(&choice);
        if ![&paths.app_dir, &paths.user_data_dir]
            .into_iter()
            .any(|dir| is_path_within(dir, path))
        {
            return Ok(Some(choice));
        }
        let (send, receive) = oneshot::channel();
        let message = format!("指定された保存先は{}により自動的に削除される可能性があります。\n他の場所に保存することをおすすめします。", paths.app_name.to_uppercase());
        // Map both cancel and closing the warning to retry, never to the override.
        window
            .dialog()
            .message(message)
            .parent(window)
            .title("警告")
            .kind(MessageDialogKind::Warning)
            .buttons(MessageDialogButtons::OkCancelCustom(
                OVERRIDE.into(),
                RETRY.into(),
            ))
            .show_with_result(|answer| {
                let _ = send.send(answer);
            });
        if matches!(receive.await.map_err(|error| error.to_string())?, MessageDialogResult::Custom(label) if label == OVERRIDE)
        {
            return Ok(Some(choice));
        }
    }
}
