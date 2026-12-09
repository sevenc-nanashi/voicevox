use crate::engine_info::EnvEngineInfo;
use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

pub(crate) struct Paths {
    pub app_name: String,
    pub app_version: String,
    pub app_dir: PathBuf,
    pub user_data_dir: PathBuf,
    pub legacy_user_data_dir: PathBuf,
    pub logs_dir: PathBuf,
    pub vvpp_engines_dir: PathBuf,
    pub seven_zip_bin_path: PathBuf,
    pub default_engine_infos: Vec<EnvEngineInfo>,
}

impl Paths {
    pub fn load(electron_product_name: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let dev = cfg!(debug_assertions);
        let app_dir = if dev {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .ok_or("missing workspace directory")?
                .to_owned()
        } else {
            env::current_exe()?
                .parent()
                .ok_or("missing executable directory")?
                .to_owned()
        };
        let settings = if dev {
            match fs::read_to_string(app_dir.join(".env")) {
                Ok(text) => text,
                Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
                Err(error) => return Err(error.into()),
            }
        } else {
            String::new()
        };
        // Vite's dotenv also accepts backtick-quoted JSON, unlike dotenvy.
        let settings = normalize_engine_info_quotes(&settings);
        let settings = dotenvy::from_read_iter(settings.as_bytes())
            .collect::<Result<std::collections::HashMap<_, _>, _>>()?;
        let setting = |key, embedded: Option<&str>| {
            env::var(key)
                .ok()
                .or_else(|| settings.get(key).cloned())
                .or_else(|| embedded.map(str::to_owned))
        };

        let app_name = setting("VITE_APP_NAME", option_env!("VITE_APP_NAME"))
            .unwrap_or_else(|| "voicevox".into());
        let app_name = if dev {
            format!("{app_name}-dev")
        } else {
            app_name
        };
        let app_version = setting("VITE_APP_VERSION", option_env!("VITE_APP_VERSION"))
            .unwrap_or_else(|| "999.999.999".into());
        let default_engine_infos = match setting(
            "VITE_DEFAULT_ENGINE_INFOS",
            option_env!("VITE_DEFAULT_ENGINE_INFOS"),
        ) {
            Some(json) => serde_json::from_str(json.trim().trim_matches('`'))?,
            None => Vec::new(),
        };
        let app_data = dirs::config_dir().ok_or("missing OS app data directory")?;
        let user_data_dir = app_data.join(&app_name);
        let legacy_user_data_dir = app_data.join(electron_product_name);
        let logs_dir = if cfg!(target_os = "macos") {
            dirs::home_dir()
                .ok_or("missing home directory")?
                .join("Library/Logs")
                .join(&app_name)
        } else {
            user_data_dir.join("logs")
        };
        let vvpp_engines_dir = user_data_dir.join("vvpp-engines");
        let seven_zip_dir = if dev {
            app_dir.join("vendored/7z")
        } else {
            app_dir.clone()
        };
        let seven_zip_bin_path = seven_zip_dir.join(
            setting("VITE_7Z_BIN_NAME", option_env!("VITE_7Z_BIN_NAME")).unwrap_or_else(|| {
                match env::consts::OS {
                    "windows" => "7za.exe",
                    "macos" => "7zz",
                    _ => "7zzs",
                }
                .into()
            }),
        );

        fs::create_dir_all(&vvpp_engines_dir)?;
        fs::create_dir_all(&logs_dir)?;
        Ok(Self {
            app_name,
            app_version,
            app_dir,
            user_data_dir,
            legacy_user_data_dir,
            logs_dir,
            vvpp_engines_dir,
            seven_zip_bin_path,
            default_engine_infos,
        })
    }
}

fn normalize_engine_info_quotes(text: &str) -> String {
    let mut result = String::new();
    let mut in_engine_info = false;
    for line in text.lines() {
        let line = if in_engine_info {
            line
        } else if let Some(value) = line.trim_start().strip_prefix("VITE_DEFAULT_ENGINE_INFOS=") {
            if let Some(value) = value.trim_start().strip_prefix('`') {
                in_engine_info = true;
                result.push_str("VITE_DEFAULT_ENGINE_INFOS=\"");
                value
            } else {
                line
            }
        } else {
            line
        };
        if in_engine_info {
            let (json, ending) = match line.split_once('`') {
                Some((json, rest)) => (json, Some(rest)),
                None => (line, None),
            };
            for ch in json.chars() {
                if matches!(ch, '\\' | '"' | '$') {
                    result.push('\\');
                }
                result.push(ch);
            }
            if let Some(rest) = ending {
                in_engine_info = false;
                result.push('"');
                result.push_str(rest);
            }
        } else {
            result.push_str(line);
        }
        result.push('\n');
    }
    result
}
