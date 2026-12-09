use crate::file_helper::write_file_safe;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, fs, io, path::Path, sync::Mutex};
use tauri::{AppHandle, Emitter, Manager, WebviewWindow, Window, WindowEvent};

pub(crate) const MAIN: &str = "main";
pub(crate) const WELCOME: &str = "welcome";
const WINDOW_STATE_FILE: &str = "window-state.json";

// Match electron-window-state's logical bounds and `isMaximized` field.
#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct Geometry {
    #[serde(skip_serializing_if = "Option::is_none")]
    x: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    y: Option<i32>,
    width: u32,
    height: u32,
    is_maximized: bool,
}

impl Default for Geometry {
    fn default() -> Self {
        Self {
            x: None,
            y: None,
            width: 1024,
            height: 630,
            is_maximized: false,
        }
    }
}

#[derive(Default)]
struct WindowFlags {
    maximized: bool,
    fullscreen: bool,
}

pub(crate) struct WindowState {
    geometry: Mutex<Geometry>,
    flags: Mutex<HashMap<String, WindowFlags>>,
    zoom: Mutex<HashMap<String, f64>>,
}

impl WindowState {
    pub fn load(user_data_dir: &Path) -> Self {
        let geometry = match fs::read(user_data_dir.join(WINDOW_STATE_FILE)) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|error| {
                log::warn!("Ignoring invalid saved window bounds: {error}");
                Geometry::default()
            }),
            Err(error) => {
                if error.kind() != io::ErrorKind::NotFound {
                    log::warn!("Could not read saved window bounds: {error}");
                }
                Geometry::default()
            }
        };
        Self {
            geometry: Mutex::new(geometry),
            flags: Mutex::default(),
            zoom: Mutex::default(),
        }
    }

    pub fn apply_main_geometry(
        &self,
        app: &AppHandle,
        config: &mut tauri::utils::config::WindowConfig,
    ) {
        let mut geometry = *self.geometry.lock().unwrap();
        if let (Some(x), Some(y)) = (geometry.x, geometry.y) {
            if let Ok(monitors) = app.available_monitors() {
                let visible = monitors.iter().any(|monitor| {
                    let position = monitor.position().to_logical::<f64>(monitor.scale_factor());
                    let size = monitor.size().to_logical::<f64>(monitor.scale_factor());
                    let (x, y) = (f64::from(x), f64::from(y));
                    x >= position.x
                        && y >= position.y
                        && x + f64::from(geometry.width) <= position.x + size.width
                        && y + f64::from(geometry.height) <= position.y + size.height
                });
                if !monitors.is_empty() && !visible {
                    geometry = Geometry::default();
                    *self.geometry.lock().unwrap() = geometry;
                }
            }
        }
        config.width = f64::from(geometry.width.max(320));
        config.height = f64::from(if geometry.height == 0 {
            630
        } else {
            geometry.height
        });
        config.x = geometry.x.map(f64::from);
        config.y = geometry.y.map(f64::from);
        config.maximized = geometry.is_maximized;
    }

    pub fn save_main(&self, app: &AppHandle, user_data_dir: &Path) -> io::Result<()> {
        if let Some(main) = app.get_webview_window(MAIN) {
            self.capture_geometry(&main.as_ref().window());
        }
        let geometry = self.geometry.lock().unwrap();
        write_file_safe(
            &user_data_dir.join(WINDOW_STATE_FILE),
            &serde_json::to_vec(&*geometry)?,
        )
    }

    pub fn show_ready(&self, window: &WebviewWindow) -> tauri::Result<()> {
        window.show()?;
        self.emit_window_flags(&window.as_ref().window(), true);
        Ok(())
    }

    pub fn handle_window_event(&self, window: &Window, event: &WindowEvent) {
        match event {
            WindowEvent::Resized(_)
            | WindowEvent::Moved(_)
            | WindowEvent::ScaleFactorChanged { .. }
            | WindowEvent::Focused(_) => {
                self.emit_window_flags(window, false);
                if window.label() == MAIN {
                    self.capture_geometry(window);
                }
                if window.label() == MAIN
                    && matches!(
                        event,
                        WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. }
                    )
                {
                    if let (Ok(size), Ok(scale)) = (window.outer_size(), window.scale_factor()) {
                        let size = size.to_logical::<u32>(scale);
                        emit(
                            window,
                            "voicevox://detect-resized",
                            serde_json::json!({ "width": size.width, "height": size.height }),
                        );
                    }
                }
            }
            WindowEvent::Destroyed => {
                self.flags.lock().unwrap().remove(window.label());
                self.zoom.lock().unwrap().remove(window.label());
            }
            _ => {}
        }
    }

    pub fn toggle_maximize(&self, window: &WebviewWindow) -> tauri::Result<()> {
        if window.is_fullscreen()? {
            window.set_fullscreen(false)?;
        } else if window.is_maximized()? {
            window.unmaximize()?;
        } else {
            window.maximize()?;
        }
        self.emit_window_flags(&window.as_ref().window(), false);
        Ok(())
    }

    pub fn toggle_fullscreen(&self, window: &WebviewWindow) -> tauri::Result<()> {
        window.set_fullscreen(!window.is_fullscreen()?)?;
        self.emit_window_flags(&window.as_ref().window(), false);
        Ok(())
    }

    pub fn toggle_pin(&self, window: &WebviewWindow) -> tauri::Result<()> {
        let pinned = !window.is_always_on_top()?;
        window.set_always_on_top(pinned)?;
        emit(
            &window.as_ref().window(),
            if pinned {
                "voicevox://detect-pinned"
            } else {
                "voicevox://detect-unpinned"
            },
            (),
        );
        Ok(())
    }

    pub fn change_zoom(&self, window: &WebviewWindow, delta: Option<f64>) -> tauri::Result<()> {
        let mut zoom = self.zoom.lock().unwrap();
        let factor = zoom.entry(window.label().into()).or_insert(1.0);
        let next = delta
            .map_or(1.0, |delta| ((*factor + delta) * 10.0).round() / 10.0)
            .clamp(0.5, 3.0);
        window.set_zoom(next)?;
        *factor = next;
        Ok(())
    }

    fn capture_geometry(&self, window: &Window) {
        let (Ok(maximized), Ok(fullscreen), Ok(minimized)) = (
            window.is_maximized(),
            window.is_fullscreen(),
            window.is_minimized(),
        ) else {
            return;
        };
        let bounds = if !maximized && !fullscreen && !minimized {
            match (
                window.outer_position(),
                window.inner_size(),
                window.scale_factor(),
            ) {
                (Ok(position), Ok(size), Ok(scale)) if size.width > 0 && size.height > 0 => Some((
                    position.to_logical::<i32>(scale),
                    size.to_logical::<u32>(scale),
                )),
                _ => None,
            }
        } else {
            None
        };
        let mut geometry = self.geometry.lock().unwrap();
        if !fullscreen && !minimized {
            geometry.is_maximized = maximized;
        }
        if let Some((position, size)) = bounds {
            (geometry.x, geometry.y) = (Some(position.x), Some(position.y));
            (geometry.width, geometry.height) = (size.width, size.height);
        }
    }

    fn emit_window_flags(&self, window: &Window, ready: bool) {
        let (Ok(maximized), Ok(fullscreen)) = (window.is_maximized(), window.is_fullscreen())
        else {
            return;
        };
        let (changed_maximized, changed_fullscreen) = {
            let mut flags = self.flags.lock().unwrap();
            let previous = flags.entry(window.label().to_owned()).or_default();
            let changed = (
                previous.maximized != maximized,
                previous.fullscreen != fullscreen,
            );
            *previous = WindowFlags {
                maximized,
                fullscreen,
            };
            changed
        };
        let prefix = if window.label() == WELCOME {
            "voicevox-welcome"
        } else {
            "voicevox"
        };
        if changed_maximized || (ready && maximized) {
            emit(
                window,
                &format!(
                    "{prefix}://detect-{}",
                    if maximized {
                        "maximized"
                    } else {
                        "unmaximized"
                    }
                ),
                (),
            );
        }
        if changed_fullscreen || (ready && fullscreen) {
            emit(
                window,
                &format!(
                    "{prefix}://detect-{}-fullscreen",
                    if fullscreen { "enter" } else { "leave" }
                ),
                (),
            );
        }
    }
}

fn emit(window: &Window, event: &str, payload: impl Serialize + Clone) {
    if let Err(error) = window.emit_to(window.label(), event, payload) {
        log::warn!("Could not emit {event}: {error}");
    }
}
