use crate::{file_helper::write_file_safe, paths::Paths};
use semver::Version;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::Mutex,
};

type Settings = Map<String, Value>;

const DEFAULT_TOOLBAR_SETTING: [&str; 6] = [
    "PLAY_CONTINUOUSLY",
    "STOP",
    "EXPORT_AUDIO_SELECTED",
    "EMPTY",
    "UNDO",
    "REDO",
];

#[derive(Deserialize)]
pub(crate) struct HotkeySetting {
    action: String,
    combination: String,
}

pub(crate) struct ConfigManager {
    path: PathBuf,
    settings: Mutex<Settings>,
}

impl ConfigManager {
    pub fn load(paths: &Paths) -> io::Result<Self> {
        let path = paths.user_data_dir.join("config.json");
        if !cfg!(debug_assertions) {
            if let Err(error) =
                migrate_config_directory(&paths.legacy_user_data_dir.join("config.json"), &path)
            {
                log::warn!("Could not migrate the pre-0.14 config directory: {error}");
            }
        }
        let mut settings: Settings = match fs::read(&path) {
            Ok(bytes) => {
                let mut settings = serde_json::from_slice(&bytes)?;
                let version = migration_version(&settings)?;
                migrate(
                    &mut settings,
                    &version,
                    paths
                        .default_engine_infos
                        .first()
                        .map(|engine| engine.uuid.as_str()),
                )?;
                settings
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Map::new(),
            Err(error) => return Err(error),
        };
        fill_defaults(&mut settings, &default_config());
        if let Some(engine_settings) = object_mut(&mut settings, "engineSettings") {
            for engine in engine_settings
                .values_mut()
                .filter_map(Value::as_object_mut)
            {
                fill_defaults(engine, &default_engine_setting());
            }
        }
        if let Some(styles) = settings
            .get_mut("defaultStyleIds")
            .and_then(Value::as_array_mut)
        {
            for style in styles.iter_mut().filter_map(Value::as_object_mut) {
                style
                    .entry("engineId")
                    .or_insert_with(|| json!("00000000-0000-0000-0000-000000000000"));
            }
        }
        let loaded_hotkeys = settings
            .get("hotkeySettings")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        settings.insert(
            "hotkeySettings".into(),
            Value::Array(reconcile_hotkeys(loaded_hotkeys)),
        );

        let internal = settings.entry("__internal__").or_insert_with(|| json!({}));
        let migrations = internal
            .as_object_mut()
            .ok_or_else(invalid_metadata)?
            .entry("migrations")
            .or_insert_with(|| json!({}));
        migrations
            .as_object_mut()
            .ok_or_else(invalid_metadata)?
            .insert("version".into(), json!(paths.app_version));
        let manager = Self {
            path,
            settings: Mutex::new(settings),
        };
        manager.ensure_saved()?;
        Ok(manager)
    }

    pub fn get_setting(&self, key: &str) -> io::Result<Value> {
        Ok(self
            .settings
            .lock()
            .map_err(lock_error)?
            .get(key)
            .cloned()
            .unwrap_or(Value::Null))
    }

    pub fn set_setting(&self, key: String, value: Value) -> io::Result<Value> {
        if key == "__internal__" {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Migration metadata is read-only",
            ));
        }
        self.update(|settings| {
            if value.is_null()
                && matches!(
                    key.as_str(),
                    "skipUpdateVersion" | "skipEngineUpdateVersion"
                )
            {
                settings.remove(&key);
            } else {
                settings.insert(key, value.clone());
            }
            Ok(value)
        })
    }

    pub fn set_engine_setting(&self, engine_id: String, engine_setting: Value) -> io::Result<()> {
        let mut new_setting = engine_setting.as_object().cloned().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "engineSetting must be an object",
            )
        })?;
        fill_defaults(&mut new_setting, &default_engine_setting());
        self.update(|settings| {
            let engines = object_mut(settings, "engineSettings").ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "engineSettings is not an object",
                )
            })?;
            let entry = engines.entry(engine_id).or_insert_with(|| json!({}));
            let existing = entry.as_object_mut().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Engine setting is not an object",
                )
            })?;
            existing.extend(new_setting);
            Ok(())
        })
    }

    pub fn initialize_engine_settings<'a>(
        &self,
        engine_ids: impl IntoIterator<Item = &'a str>,
    ) -> io::Result<()> {
        self.update(|settings| {
            let engines = object_mut(settings, "engineSettings").ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "engineSettings is not an object",
                )
            })?;
            for id in engine_ids {
                engines
                    .entry(id)
                    .or_insert_with(|| Value::Object(default_engine_setting()));
            }
            Ok(())
        })
    }

    pub fn registered_engine_dirs(&self) -> io::Result<Vec<String>> {
        Ok(serde_json::from_value(
            self.get_setting("registeredEngineDirs")?,
        )?)
    }

    pub fn remove_registered_engine_dirs(&self, dirs: &[String]) -> io::Result<()> {
        self.update(|settings| {
            let registered = settings
                .get_mut("registeredEngineDirs")
                .and_then(Value::as_array_mut)
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        "registeredEngineDirs is not an array",
                    )
                })?;
            registered.retain(|dir| {
                !dir.as_str()
                    .is_some_and(|dir| dirs.iter().any(|invalid| invalid == dir))
            });
            Ok(())
        })
    }

    pub fn hotkey_settings(&self, new_data: Option<HotkeySetting>) -> io::Result<Vec<Value>> {
        let read = |settings: &Settings| {
            settings
                .get("hotkeySettings")
                .and_then(Value::as_array)
                .cloned()
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "hotkeySettings is not an array")
                })
        };
        if let Some(new_data) = new_data {
            self.update(|settings| {
                let mut hotkeys = read(settings)?;
                if let Some(old) = hotkeys
                    .iter_mut()
                    .find(|key| key["action"] == new_data.action)
                {
                    old["combination"] = json!(new_data.combination);
                }
                settings.insert("hotkeySettings".into(), Value::Array(hotkeys.clone()));
                Ok(hotkeys)
            })
        } else {
            let settings = self.settings.lock().map_err(lock_error)?;
            read(&settings)
        }
    }

    pub fn get_default_toolbar_setting() -> [&'static str; 6] {
        DEFAULT_TOOLBAR_SETTING
    }

    pub fn ensure_saved(&self) -> io::Result<()> {
        let settings = self.settings.lock().map_err(lock_error)?;
        self.save(&settings)
    }

    fn update<T>(&self, apply: impl FnOnce(&mut Settings) -> io::Result<T>) -> io::Result<T> {
        let mut settings = self.settings.lock().map_err(lock_error)?;
        let mut next = settings.clone();
        let result = apply(&mut next)?;
        if next != *settings {
            self.save(&next)?;
            *settings = next;
        }
        Ok(result)
    }

    fn save(&self, settings: &Settings) -> io::Result<()> {
        write_file_safe(&self.path, &serde_json::to_vec_pretty(settings)?)
    }
}

fn lock_error<T>(_: std::sync::PoisonError<T>) -> io::Error {
    io::Error::other("Config lock poisoned")
}

fn invalid_metadata() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Invalid config migration metadata",
    )
}

fn migration_version(settings: &Settings) -> io::Result<Version> {
    let version = settings
        .get("__internal__")
        .and_then(|v| v["migrations"]["version"].as_str())
        .ok_or_else(invalid_metadata)?;
    Version::parse(version).map_err(io::Error::other)
}

fn migrate_config_directory(old: &Path, new: &Path) -> io::Result<()> {
    let current = match fs::read(new) {
        Ok(bytes) => {
            let settings = serde_json::from_slice(&bytes)?;
            let version = migration_version(&settings)?;
            // The Electron directory migration uses includePrerelease for >= 0.14.
            if (version.major, version.minor, version.patch) >= (0, 14, 0) {
                return Ok(());
            }
            if old.canonicalize().ok().as_deref() == Some(new.canonicalize()?.as_path()) {
                return Ok(());
            }
            Some(bytes)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    match fs::read(old) {
        Ok(bytes) => {
            if let Some(current) = current {
                write_file_safe(&new.with_file_name("config-backup.json"), &current)?;
            }
            write_file_safe(new, &bytes)?;
            log::info!(
                "Migrated config from {} to {}",
                old.display(),
                new.display()
            );
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn migrate(
    config: &mut Settings,
    version: &Version,
    default_engine_id: Option<&str>,
) -> io::Result<()> {
    let needs = |minor, patch| {
        // npm semver ranges used for content migrations exclude prerelease versions.
        !version.pre.is_empty() || *version < Version::new(0, minor, patch)
    };
    if needs(13, 0) {
        rename(config, "acceptTems", "acceptTerms");
    }
    if needs(14, 0) {
        let has_styles = config
            .get("defaultStyleIds")
            .and_then(Value::as_array)
            .is_some_and(|styles| !styles.is_empty());
        let has_sampling_rate = config
            .get("savingSetting")
            .is_some_and(|saving| saving.get("outputSamplingRate").is_some());
        if has_styles || has_sampling_rate || config.contains_key("useGpu") {
            let engine_id = default_engine_id.ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData,
                "VITE_DEFAULT_ENGINE_INFOS must supply an engine UUID to migrate pre-0.14 settings")
            })?;
            if let Some(styles) = config
                .get_mut("defaultStyleIds")
                .and_then(Value::as_array_mut)
            {
                for style in styles.iter_mut().filter_map(Value::as_object_mut) {
                    style.entry("engineId").or_insert_with(|| json!(engine_id));
                }
            }
            let use_gpu = config.remove("useGpu");
            let output_rate = object_mut(config, "savingSetting")
                .and_then(|saving| saving.remove("outputSamplingRate"));
            if use_gpu.is_some() || output_rate.is_some() {
                let mut migrated = default_engine_setting();
                if let Some(value) = use_gpu {
                    migrated.insert("useGpu".into(), value);
                }
                if let Some(value) = output_rate {
                    let value = if value.as_f64() == Some(24000.0) {
                        json!("engineDefault")
                    } else {
                        value
                    };
                    migrated.insert("outputSamplingRate".into(), value);
                }
                let engines = config.entry("engineSettings").or_insert_with(|| json!({}));
                if let Some(engines) = engines.as_object_mut() {
                    let engine = engines.entry(engine_id).or_insert_with(|| json!({}));
                    if let Some(engine) = engine.as_object_mut() {
                        fill_defaults(engine, &migrated);
                    }
                }
            }
        }
    }
    if needs(14, 9) {
        promote_experimental(config, "enableMultiEngine");
    }
    if needs(15, 0) {
        rename_hotkey(config, "一つだけ書き出し", "選択音声を書き出し");
        if let Some(toolbar) = config
            .get_mut("toolbarSetting")
            .and_then(Value::as_array_mut)
        {
            for tag in toolbar.iter_mut().filter(|tag| **tag == "EXPORT_AUDIO_ONE") {
                *tag = json!("EXPORT_AUDIO_SELECTED");
            }
        }
    }
    if needs(17, 0) {
        if let Some(saving) = object_mut(config, "savingSetting") {
            if saving.get("fixedExportEnabled") == Some(&Value::Bool(true))
                && saving.get("fixedExportDir").and_then(Value::as_str) == Some("")
            {
                saving.insert("fixedExportEnabled".into(), Value::Bool(false));
            }
        }
    }
    if needs(19, 0) {
        if let Some(experimental) = object_mut(config, "experimentalSetting") {
            if experimental
                .get("showPitchInSongEditor")
                .is_some_and(Value::is_boolean)
            {
                rename(
                    experimental,
                    "showPitchInSongEditor",
                    "enablePitchEditInSongEditor",
                );
            }
        }
    }
    if needs(20, 0) {
        rename_hotkey(config, "プロジェクト読み込み", "プロジェクトを読み込む");
        rename_hotkey(config, "テキスト読み込む", "テキストを読み込む");
        remove_song_presets(config);
        if let Some(experimental) = object_mut(config, "experimentalSetting") {
            if experimental
                .get("enablePitchEditInSongEditor")
                .is_some_and(Value::is_boolean)
            {
                experimental.remove("enablePitchEditInSongEditor");
            }
        }
    }
    if needs(21, 0) {
        promote_experimental(config, "enablePreset");
        promote_experimental(config, "shouldApplyDefaultPresetOnVoiceChanged");
        if let Some(saving) = object_mut(config, "savingSetting") {
            if let Some(pattern) = saving.get("fileNamePattern").and_then(Value::as_str) {
                saving.insert(
                    "fileNamePattern".into(),
                    json!(pattern.replacen(".wav", "", 1)),
                );
            }
        }
        if let Some(experimental) = object_mut(config, "experimentalSetting") {
            experimental.remove("enableMultiTrack");
        }
    }
    if needs(22, 0) {
        if let Some(items) =
            object_mut(config, "presets").and_then(|presets| object_mut(presets, "items"))
        {
            for preset in items.values_mut().filter_map(Value::as_object_mut) {
                preset.entry("pauseLengthScale").or_insert(json!(1));
            }
        }
    }
    if needs(26, 0) {
        rename_hotkey(config, "テキストを読み込む", "テキストを繋げて書き出す");
        config.remove("enableMultiSelect");
    }
    if needs(27, 0) {
        rename(
            config,
            "showSingCharacterPortrait",
            "showSongCharacterPortrait",
        );
    }
    Ok(())
}

fn object_mut<'a>(config: &'a mut Settings, key: &str) -> Option<&'a mut Settings> {
    config.get_mut(key).and_then(Value::as_object_mut)
}

fn rename(config: &mut Settings, old: &str, new: &str) {
    if let Some(value) = config.remove(old) {
        config.insert(new.into(), value);
    }
}

fn rename_hotkey(config: &mut Settings, old: &str, new: &str) {
    if let Some(hotkeys) = config
        .get_mut("hotkeySettings")
        .and_then(Value::as_array_mut)
    {
        for hotkey in hotkeys.iter_mut().filter(|hotkey| hotkey["action"] == old) {
            hotkey["action"] = json!(new);
        }
    }
}

fn promote_experimental(config: &mut Settings, key: &str) {
    if let Some(value) =
        object_mut(config, "experimentalSetting").and_then(|experimental| experimental.remove(key))
    {
        config.insert(key.into(), value);
    }
}

fn remove_song_presets(config: &mut Settings) {
    let mut removed = Vec::new();
    if let Some(keys) = object_mut(config, "defaultPresetKeys") {
        keys.retain(|voice_id, preset| {
            let style = voice_id
                .split(':')
                .nth(2)
                .and_then(|id| id.parse::<u32>().ok());
            if matches!(style, Some(3000..=3085 | 6000)) {
                removed.push(preset.clone());
                false
            } else {
                true
            }
        });
    }
    if let Some(presets) = object_mut(config, "presets") {
        if let Some(items) = object_mut(presets, "items") {
            for key in removed.iter().filter_map(Value::as_str) {
                items.remove(key);
            }
        }
        if let Some(keys) = presets.get_mut("keys").and_then(Value::as_array_mut) {
            keys.retain(|key| !removed.contains(key));
        }
    }
}

fn fill_defaults(settings: &mut Settings, defaults: &Settings) {
    for (key, default) in defaults {
        let value = settings.entry(key).or_insert_with(|| default.clone());
        if let (Some(object), Some(default)) = (value.as_object_mut(), default.as_object()) {
            fill_defaults(object, default);
        }
    }
}

fn default_engine_setting() -> Settings {
    Map::from_iter([
        ("useGpu".into(), json!(false)),
        ("outputSamplingRate".into(), json!("engineDefault")),
    ])
}

fn default_config() -> Settings {
    let Value::Object(defaults) = json!({
        "inheritAudioInfo": true,
        "activePointScrollMode": "OFF",
        "savingSetting": {
            "fileEncoding": "UTF-8", "fileNamePattern": "", "fixedExportEnabled": false,
            "avoidOverwrite": false, "fixedExportDir": "", "exportLab": false, "exportText": false,
            "outputStereo": false, "audioOutputDevice": "", "songTrackFileNamePattern": ""
        },
        "toolbarSetting": DEFAULT_TOOLBAR_SETTING,
        "engineSettings": {},
        "userCharacterOrder": [],
        "defaultStyleIds": [],
        "presets": { "items": {}, "keys": [] },
        "defaultPresetKeys": {},
        "currentTheme": "Default",
        "experimentalSetting": {
            "enableInterrogativeUpspeak": false, "enableMorphing": false,
            "shouldKeepTuningOnTextChange": false, "showSongParameterPanel": false
        },
        "acceptRetrieveTelemetry": "Unconfirmed",
        "acceptTerms": "Unconfirmed",
        "confirmedTips": {
            "tweakableSliderByScroll": false, "engineStartedOnAltPort": false,
            "notifyOnGenerate": false, "streamingUnrecommended": false
        },
        "registeredEngineDirs": [],
        "recentlyUsedProjects": [],
        "openedEditor": "talk",
        "editorFont": "default",
        "showTextLineNumber": false,
        "showAddAudioItemButton": true,
        "splitTextWhenPaste": "PERIOD_AND_NEW_LINE",
        "splitterPosition": {},
        "enablePreset": false,
        "shouldApplyDefaultPresetOnVoiceChanged": false,
        "enableMultiEngine": false,
        "enableMemoNotation": false,
        "enableRubyNotation": false,
        "undoableTrackOperations": { "soloAndMute": true, "panAndGain": true },
        "showSongCharacterPortrait": true,
        "defaultLyricMode": "doremi",
        "playheadPositionDisplayFormat": "MINUTES_SECONDS",
        "enableKatakanaEnglish": true,
        "showAudioLength": false,
        "streamingMode": "STABLE"
    }) else {
        unreachable!()
    };
    defaults
}

fn reconcile_hotkeys(loaded: &[Value]) -> Vec<Value> {
    // Keep platform defaults in the order of getDefaultHotkeySettings in hotkeyAction.ts.
    let mac = cfg!(target_os = "macos");
    let mut defaults = [
        ("音声書き出し", "Ctrl E", "Meta E"),
        ("選択音声を書き出し", "E", "E"),
        ("音声を繋げて書き出し", "", ""),
        ("再生/停止", "Space", "Space"),
        ("連続再生/停止", "Shift Space", "Shift Space"),
        ("ｱｸｾﾝﾄ欄を表示", "1", "1"),
        ("ｲﾝﾄﾈｰｼｮﾝ欄を表示", "2", "2"),
        ("長さ欄を表示", "3", "3"),
        ("テキスト欄を追加", "Shift Enter", "Shift Enter"),
        ("テキスト欄を複製", "Ctrl D", "Meta D"),
        ("テキスト欄を削除", "Shift Delete", "Shift Delete"),
        ("テキスト欄からフォーカスを外す", "Escape", "Escape"),
        ("テキスト欄にフォーカスを戻す", "Enter", "Enter"),
        ("元に戻す", "Ctrl Z", "Meta Z"),
        ("やり直す", "Ctrl Y", "Shift Meta Z"),
        ("拡大", "", ""),
        ("縮小", "", ""),
        ("拡大率のリセット", "", ""),
        ("新規プロジェクト", "Ctrl N", "Meta N"),
        ("全画面表示を切り替え", "F11", "Ctrl Meta F"),
        ("プロジェクトを上書き保存", "Ctrl S", "Meta S"),
        (
            "プロジェクトを名前を付けて保存",
            "Ctrl Shift S",
            "Shift Meta S",
        ),
        ("プロジェクトの複製を保存", "Ctrl Alt S", "Alt Meta S"),
        ("プロジェクトを読み込む", "Ctrl O", "Meta O"),
        ("テキストを繋げて書き出す", "", ""),
        ("テキストを読み込む", "", ""),
        ("全体のイントネーションをリセット", "Ctrl G", "Meta G"),
        ("選択中のアクセント句のイントネーションをリセット", "R", "R"),
        ("コピー", "Ctrl C", "Meta C"),
        ("切り取り", "Ctrl X", "Meta X"),
        ("貼り付け", "Ctrl V", "Meta V"),
        ("すべて選択", "Ctrl A", "Meta A"),
        ("選択解除", "Escape", "Escape"),
    ]
    .into_iter()
    .map(|(action, ctrl, meta)| (action.to_owned(), if mac { meta } else { ctrl }.to_owned()))
    .collect::<Vec<_>>();
    let modifier = if mac { "Meta" } else { "Ctrl" };
    defaults.extend((1..=10).map(|i| {
        (
            format!("{i}番目のキャラクターを選択"),
            format!("{modifier} {}", i % 10),
        )
    }));

    let mut reconciled = defaults
        .iter()
        .map(|(action, default)| {
            if let Some(existing) = loaded.iter().find(|key| key["action"] == *action) {
                return existing.clone();
            }
            // Electron intentionally shares some defaults between different editor contexts.
            let combination = if loaded.iter().any(|key| key["combination"] == *default) {
                ""
            } else {
                default
            };
            json!({"action": action, "combination": combination})
        })
        .collect::<Vec<_>>();
    // Keep unrecognized actions from newer config files as well as per-action extra keys.
    reconciled.extend(
        loaded
            .iter()
            .filter(|key| !defaults.iter().any(|(action, _)| key["action"] == *action))
            .cloned(),
    );
    reconciled
}
