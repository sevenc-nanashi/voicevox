use serde::Serialize;
use std::{
    ffi::OsString,
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Component, Path, PathBuf},
};
use uuid::Uuid;

pub(crate) fn write_file_safe(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut temporary = OsString::from(path.as_os_str());
    temporary.push(format!("-{}.tmp", Uuid::new_v4()));
    let temporary = PathBuf::from(temporary);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        // std::fs::rename replaces existing files on Windows as well as on Unix.
        fs::rename(&temporary, path)
    })();
    if result.is_err() {
        if let Err(error) = fs::remove_file(&temporary) {
            log::warn!("Could not remove {}: {error}", temporary.display());
        }
    }
    result
}

// The Tauri loader reconstructs Error from the message string; successful writes omit `value`.
#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum FileResult<T> {
    Success {
        ok: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        value: Option<T>,
    },
    Failure {
        ok: bool,
        error: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        code: Option<&'static str>,
    },
}

impl<T> FileResult<T> {
    fn failure(error: io::Error, path: &Path) -> Self {
        use io::ErrorKind::*;
        let code = match error.kind() {
            NotFound => Some("ENOENT"),
            PermissionDenied => Some("EACCES"),
            AlreadyExists => Some("EEXIST"),
            NotADirectory => Some("ENOTDIR"),
            IsADirectory => Some("EISDIR"),
            DirectoryNotEmpty => Some("ENOTEMPTY"),
            ReadOnlyFilesystem => Some("EROFS"),
            StorageFull => Some("ENOSPC"),
            QuotaExceeded => Some("EDQUOT"),
            FileTooLarge => Some("EFBIG"),
            InvalidInput => Some("EINVAL"),
            ResourceBusy => Some("EBUSY"),
            CrossesDevices => Some("EXDEV"),
            _ => None,
        };
        Self::Failure {
            ok: false,
            error: format!("{error}: {}", path.display()),
            code,
        }
    }
}

pub(crate) fn read_file_result(path: &Path) -> FileResult<Vec<u8>> {
    match fs::read(path) {
        Ok(bytes) => FileResult::Success {
            ok: true,
            value: Some(bytes),
        },
        Err(error) => FileResult::failure(error, path),
    }
}

pub(crate) fn write_file_result(path: &Path, bytes: &[u8]) -> FileResult<()> {
    match write_file_safe(path, bytes) {
        Ok(()) => FileResult::Success {
            ok: true,
            value: None,
        },
        Err(error) => FileResult::failure(error, path),
    }
}

pub(crate) fn check_file_exists(path: &Path) -> bool {
    path.exists()
}

pub(crate) fn is_path_within(directory: &Path, path: &Path) -> bool {
    // Like Node's path.relative, compare normalized components without following symlinks.
    let (Ok(directory), Ok(path)) = (std::path::absolute(directory), std::path::absolute(path))
    else {
        return false;
    };
    let directory = normalize(&directory);
    let path = normalize(&path);
    let mut path = path.components();
    directory.components().all(|component| {
        path.next().is_some_and(|actual| {
            if cfg!(windows) {
                actual.as_os_str().to_string_lossy().to_lowercase()
                    == component.as_os_str().to_string_lossy().to_lowercase()
            } else {
                actual == component
            }
        })
    })
}

fn normalize(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => (),
            Component::ParentDir => {
                normalized.pop();
            }
            _ => normalized.push(component),
        }
    }
    normalized
}
