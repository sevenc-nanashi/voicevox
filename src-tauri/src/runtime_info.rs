use crate::file_helper::write_file_safe;
use serde::Serialize;
use std::{io, path::Path};

#[derive(Serialize)]
pub(crate) struct RuntimeEngineInfo {
    pub uuid: String,
    pub url: String,
    pub name: String,
}

pub(crate) fn write_runtime_info(
    user_data_dir: &Path,
    app_version: &str,
    engine_infos: &[RuntimeEngineInfo],
) -> io::Result<()> {
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct RuntimeInfo<'a> {
        format_version: u8,
        app_version: &'a str,
        engine_infos: &'a [RuntimeEngineInfo],
    }

    write_file_safe(
        &user_data_dir.join("runtime-info.json"),
        &serde_json::to_vec(&RuntimeInfo {
            format_version: 1,
            app_version,
            engine_infos,
        })?,
    )
}
