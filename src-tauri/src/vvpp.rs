use crate::{
    dialogs::show_native_error,
    engine_info::{is_default_engine, EngineManifest},
    paths::Paths,
};
use std::{
    collections::BTreeSet,
    fs as std_fs,
    future::Future,
    io,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tauri::AppHandle;
use tempfile::TempDir;
use tokio::{
    fs,
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::Command,
    sync::Mutex,
};

#[derive(Clone, Copy)]
pub(crate) enum InstallMode<'a> {
    Default { engine_id: &'a str },
    ThirdParty,
}

struct ExtractedEngine {
    staging: TempDir,
    manifest: EngineManifest,
}

#[derive(Default)]
struct PendingOperations {
    deletions: BTreeSet<String>,
    replacements: Vec<ExtractedEngine>,
}

#[derive(Default)]
pub(crate) struct VvppManager {
    pending: Mutex<PendingOperations>,
}

impl VvppManager {
    pub async fn install(
        &self,
        paths: &Paths,
        path: &Path,
        mode: InstallMode<'_>,
        progress: impl FnMut(f64) + Send,
    ) -> Result<(), String> {
        self.install_inner(paths, path, mode, progress)
            .await
            .map_err(|error| {
                format!(
                    "{} をインストールできませんでした。\n{error}",
                    path.display()
                )
            })
    }

    async fn install_inner(
        &self,
        paths: &Paths,
        path: &Path,
        mode: InstallMode<'_>,
        progress: impl FnMut(f64) + Send,
    ) -> io::Result<()> {
        let mut pending = self.pending.lock().await;
        let extracted = extract(paths, path, progress).await?;
        let engine_id = &extracted.manifest.uuid;
        let is_default = is_default_engine(paths, engine_id);
        match mode {
            InstallMode::Default {
                engine_id: expected,
            } if !is_default || engine_id != expected => {
                return Err(io::Error::other(
                    "これは指定されたデフォルトエンジンではありません。",
                ));
            }
            InstallMode::ThirdParty if is_default => {
                return Err(io::Error::other(
                    "デフォルトエンジンと同じエンジンはインストールできません。",
                ));
            }
            _ => (),
        }
        let installed = installed_engine_dir(&paths.vvpp_engines_dir, engine_id).await?;
        if matches!(mode, InstallMode::ThirdParty) && installed.is_some() {
            pending.replacements.push(extracted);
        } else {
            commit_install(&paths.vvpp_engines_dir, extracted, installed.as_deref()).await?;
        }
        Ok(())
    }

    pub async fn uninstall(&self, paths: &Paths, engine_id: &str) -> io::Result<()> {
        let mut pending = self.pending.lock().await;
        if is_default_engine(paths, engine_id)
            || installed_engine_dir(&paths.vvpp_engines_dir, engine_id)
                .await?
                .is_none()
        {
            return Err(io::Error::other(format!(
                "Cannot uninstall: engineId == {engine_id}"
            )));
        }
        pending.deletions.insert(engine_id.into());
        Ok(())
    }

    pub async fn apply_pending_operations(&self, app: &AppHandle, paths: &Paths) {
        let mut pending = self.pending.lock().await;
        let root = &paths.vvpp_engines_dir;
        for engine_id in std::mem::take(&mut pending.deletions) {
            let result = match installed_engine_dir(root, &engine_id).await {
                Ok(Some(dir)) => remove_dir_with_retry(&dir)
                    .await
                    .map_err(|error| format!("{}: {error}", dir.display())),
                Ok(None) => Ok(()),
                Err(error) => Err(error.to_string()),
            };
            if let Err(error) = result {
                log::error!("Could not delete VVPP engine {engine_id}: {error}");
                show_native_error(app, "エンジン削除エラー", format!("エンジンの削除に失敗しました。エンジンのフォルダを手動で削除してください。\n{error}"));
            }
        }
        for extracted in std::mem::take(&mut pending.replacements) {
            let engine_id = extracted.manifest.uuid.clone();
            let result = match installed_engine_dir(root, &engine_id).await {
                Ok(installed) => commit_install(root, extracted, installed.as_deref()).await,
                Err(error) => Err(error),
            };
            if let Err(error) = result {
                log::error!("Could not replace VVPP engine {engine_id}: {error}");
                show_native_error(
                    app,
                    "エンジン追加エラー",
                    format!("{engine_id} の追加に失敗しました。\n{error}"),
                );
            }
        }
    }
}

pub(crate) fn is_vvpp_file(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext == "vvpp" || ext == "vvppp")
}

async fn installed_engine_dir(root: &Path, engine_id: &str) -> io::Result<Option<PathBuf>> {
    let suffix = format!("+{engine_id}");
    let mut entries = fs::read_dir(root).await?;
    let mut installed = None;
    while let Some(entry) = entries.next_entry().await? {
        if entry.file_name().to_string_lossy().ends_with(&suffix)
            && entry.file_type().await?.is_dir()
        {
            if installed.is_some() {
                return Err(io::Error::other(format!(
                    "Multiple installed engine directories found for {engine_id}"
                )));
            }
            installed = Some(entry.path());
        }
    }
    Ok(installed)
}

async fn commit_install(
    root: &Path,
    extracted: ExtractedEngine,
    installed: Option<&Path>,
) -> io::Result<()> {
    let target = root.join(engine_dir_name(&extracted.manifest));
    if let Some(dir) = installed {
        remove_dir_with_retry(dir).await?;
    }
    retry(|| fs::rename(extracted.staging.path(), &target)).await?;
    log::info!("Installed VVPP engine in {}", target.display());
    Ok(())
}

fn engine_dir_name(manifest: &EngineManifest) -> String {
    let mut name = String::new();
    let mut replacing = false;
    for ch in manifest.name.chars() {
        if ch.is_whitespace()
            || ch.is_control()
            || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
        {
            if !replacing {
                name.push('_');
            }
            replacing = true;
        } else {
            name.push(ch);
            replacing = false;
        }
    }
    format!("{name}+{}", manifest.uuid)
}

async fn remove_dir_with_retry(dir: &Path) -> io::Result<()> {
    retry(|| async {
        match fs::remove_dir_all(dir).await {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    })
    .await
}

async fn retry<F: Future<Output = io::Result<()>>>(
    mut operation: impl FnMut() -> F,
) -> io::Result<()> {
    for attempt in 1..5 {
        match operation().await {
            Ok(()) => return Ok(()),
            Err(error) => {
                log::warn!("VVPP operation failed (attempt {attempt}/5), retrying: {error}");
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }
    operation().await
}

async fn extract(
    paths: &Paths,
    path: &Path,
    mut progress: impl FnMut(f64) + Send,
) -> io::Result<ExtractedEngine> {
    if !is_vvpp_file(path) {
        return Err(invalid_data("Expected a .vvpp or .vvppp file"));
    }
    let tmp = paths.vvpp_engines_dir.join(".tmp");
    fs::create_dir_all(&tmp).await?;
    if !is_plain_dir(&fs::symlink_metadata(&tmp).await?) {
        return Err(invalid_data("Invalid VVPP staging directory"));
    }
    let staging = tempfile::Builder::new()
        .prefix(&format!("{}-", chrono::Utc::now().timestamp_millis()))
        .tempdir_in(&tmp)?;
    // Snapshot the input so listing and extracting operate on the same archive, even for a local VVPP.
    let archive = tempfile::Builder::new()
        .prefix("archive-")
        .tempdir_in(&tmp)?;
    let archive_path = archive.path().join("package");
    let mut file = fs::File::create(&archive_path).await?;
    for part in archive_parts(path).await? {
        let mut part = fs::File::open(part).await?;
        tokio::io::copy(&mut part, &mut file).await?;
    }
    file.flush().await?;
    drop(file);
    let format = archive_format(&archive_path).await?;
    check_archive_paths(&paths.seven_zip_bin_path, &archive_path, format).await?;
    progress(0.0);
    extract_archive(
        &paths.seven_zip_bin_path,
        &archive_path,
        format,
        staging.path(),
        &mut progress,
    )
    .await?;
    let staging_path = staging.path().to_owned();
    let manifest =
        tokio::task::spawn_blocking(move || validate_extracted_engine(&staging_path)).await??;
    progress(100.0);
    Ok(ExtractedEngine { staging, manifest })
}

async fn archive_parts(path: &Path) -> io::Result<Vec<PathBuf>> {
    let path = std::path::absolute(path)?;
    let Some((name, _)) = path.file_name().and_then(|name| split_part(name.to_str()?)) else {
        return Ok(vec![path]);
    };
    let mut entries = fs::read_dir(
        path.parent()
            .ok_or_else(|| invalid_data("Missing archive directory"))?,
    )
    .await?;
    let mut parts = Vec::new();
    while let Some(entry) = entries.next_entry().await? {
        let entry_name = entry.file_name();
        if let Some((base, index)) = entry_name.to_str().and_then(split_part) {
            if base == name && entry.file_type().await?.is_file() {
                parts.push((index, entry.path()));
            }
        }
    }
    parts.sort_unstable_by_key(|part| part.0);
    if !parts.iter().any(|(_, part)| *part == path)
        || parts.windows(2).any(|pair| pair[0].0 == pair[1].0)
    {
        return Err(invalid_data("Missing or duplicate split VVPP part"));
    }
    Ok(parts.into_iter().map(|(_, part)| part).collect())
}

fn split_part(name: &str) -> Option<(&str, u64)> {
    let (base, part) = name.strip_suffix(".vvppp")?.rsplit_once('.')?;
    if part.chars().all(|ch| ch.is_ascii_digit()) {
        Some((base, part.parse().ok()?))
    } else {
        None
    }
}

async fn archive_format(path: &Path) -> io::Result<&'static str> {
    let mut header = [0; 6];
    fs::File::open(path).await?.read_exact(&mut header).await?;
    if header.starts_with(b"PK\x03\x04") {
        Ok("zip")
    } else if header == *b"7z\xBC\xAF\x27\x1C" {
        Ok("7z")
    } else {
        Err(invalid_data("Unknown VVPP archive format"))
    }
}

fn seven_zip(executable: &Path) -> Command {
    let mut command = Command::new(executable);
    command.stdin(Stdio::null()).kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    command
}

async fn check_archive_paths(executable: &Path, archive: &Path, format: &str) -> io::Result<()> {
    let listed = seven_zip(executable)
        .args([
            "l",
            "-slt",
            "-ba",
            "-sccUTF-8",
            &format!("-t{format}"),
            "--",
        ])
        .arg(archive)
        .output()
        .await?;
    if !listed.status.success() {
        return Err(io::Error::other(format!(
            "7z could not list the archive ({}): {}",
            listed.status,
            String::from_utf8_lossy(&listed.stderr)
        )));
    }
    let listing = String::from_utf8(listed.stdout).map_err(io::Error::other)?;
    for line in listing.lines().filter(|line| !line.is_empty()) {
        let (field, value) = line
            .split_once(" = ")
            .ok_or_else(|| invalid_data("Invalid 7z archive listing"))?;
        let unsafe_entry = match field {
            "Path" => !safe_archive_path(value),
            "Attributes" => value.split_ascii_whitespace().any(|attribute| {
                attribute.len() == 10
                    && attribute
                        .as_bytes()
                        .first()
                        .is_some_and(|ch| matches!(ch, b'l' | b'b' | b'c' | b'p' | b's'))
            }),
            "Symbolic Link" | "Hard Link" | "Reparse Point" => !value.is_empty(),
            "Alternate Stream" | "Encrypted" => value == "+",
            _ => false,
        };
        if unsafe_entry {
            return Err(invalid_data(format!("Unsafe VVPP archive entry: {line}")));
        }
    }
    Ok(())
}

fn safe_archive_path(path: &str) -> bool {
    let path = path.trim_end_matches(['/', '\\']);
    !path.is_empty()
        && path.split(['/', '\\']).all(|part| {
            !part.is_empty()
                && part != ".."
                && (part == "." || !part.ends_with(['.', ' ']))
                && !part.chars().any(|ch| {
                    ch.is_control() || matches!(ch, ':' | '<' | '>' | '"' | '|' | '?' | '*')
                })
        })
}

async fn extract_archive(
    executable: &Path,
    archive: &Path,
    format: &str,
    target: &Path,
    progress: &mut (impl FnMut(f64) + Send),
) -> io::Result<()> {
    let mut output_arg = std::ffi::OsString::from("-o");
    output_arg.push(target);
    let mut child = seven_zip(executable)
        .args([
            "x",
            "-y",
            "-bso0",
            "-bsp1",
            "-snl-",
            "-snh-",
            "-sns-",
            &format!("-t{format}"),
        ])
        .arg(output_arg)
        .arg("--")
        .arg(archive)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdout = child.stdout.take().expect("7z stdout was piped");
    let mut stderr = child.stderr.take().expect("7z stderr was piped");
    let mut errors = Vec::new();
    let (status, (), _) = tokio::try_join!(
        child.wait(),
        read_progress(stdout, progress),
        stderr.read_to_end(&mut errors)
    )?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "7z extraction failed ({status}): {}",
            String::from_utf8_lossy(&errors)
        )))
    }
}

async fn read_progress(
    mut stdout: impl AsyncRead + Unpin,
    progress: &mut (impl FnMut(f64) + Send),
) -> io::Result<()> {
    let mut bytes = [0; 4096];
    let mut number = None::<u16>;
    let mut last = 0;
    loop {
        let len = stdout.read(&mut bytes).await?;
        if len == 0 {
            return Ok(());
        }
        for &byte in &bytes[..len] {
            if byte.is_ascii_digit() {
                number = Some(
                    number
                        .unwrap_or(0)
                        .saturating_mul(10)
                        .saturating_add(u16::from(byte - b'0')),
                );
            } else if let Some(number) = number.take() {
                if byte == b'%' && number > last && number < 100 {
                    progress(f64::from(number));
                    last = number;
                }
            }
        }
    }
}

fn validate_extracted_engine(dir: &Path) -> io::Result<EngineManifest> {
    let mut dirs = vec![dir.to_owned()];
    while let Some(dir) = dirs.pop() {
        for entry in std_fs::read_dir(dir)? {
            let entry = entry?;
            let metadata = std_fs::symlink_metadata(entry.path())?;
            if is_plain_dir(&metadata) {
                dirs.push(entry.path());
            } else if !is_plain_file(&metadata) {
                return Err(invalid_data(format!(
                    "Unsafe extracted file: {}",
                    entry.path().display()
                )));
            }
        }
    }
    let manifest = EngineManifest::read(dir)?;
    // Engine IDs are strings in the renderer, but become part of a directory name here.
    if manifest.uuid.is_empty()
        || !manifest
            .uuid
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'))
    {
        return Err(invalid_data("Invalid VVPP engine ID"));
    }
    let (executable, _) = manifest.split_command()?;
    if !safe_archive_path(&executable) {
        return Err(invalid_data("Unsafe engine executable path"));
    }
    let executable = dir.join(executable).canonicalize()?;
    if !executable.starts_with(dir.canonicalize()?) || !executable.is_file() {
        return Err(invalid_data(
            "Engine executable must be a file within the extracted VVPP",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std_fs::set_permissions(executable, std_fs::Permissions::from_mode(0o755))?;
    }
    Ok(manifest)
}

fn is_plain_dir(metadata: &std_fs::Metadata) -> bool {
    metadata.is_dir() && !is_reparse_point(metadata)
}

fn is_plain_file(metadata: &std_fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.nlink() != 1 {
            return false;
        }
    }
    metadata.is_file() && !is_reparse_point(metadata)
}

#[cfg(windows)]
fn is_reparse_point(metadata: &std_fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    metadata.file_attributes() & 0x400 != 0 // FILE_ATTRIBUTE_REPARSE_POINT
}

#[cfg(not(windows))]
fn is_reparse_point(_: &std_fs::Metadata) -> bool {
    false
}

fn invalid_data(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}
