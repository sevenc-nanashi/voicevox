#[cfg(target_os = "linux")]
pub(crate) fn is_available_gpu_mode() -> bool {
    use std::{fs, path::Path};

    Path::new("/dev/nvidia0").exists()
        || fs::read_dir("/sys/bus/pci/devices")
            .into_iter()
            .flatten()
            .flatten()
            .any(|device| {
                let path = device.path();
                fs::read_to_string(path.join("vendor")).is_ok_and(|value| value.trim() == "0x10de")
                    && fs::read_to_string(path.join("class"))
                        .is_ok_and(|value| value.starts_with("0x03"))
            })
}

#[cfg(windows)]
pub(crate) fn is_available_gpu_mode() -> bool {
    use std::{os::windows::process::CommandExt, process::Command};

    Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "(Get-CimInstance Win32_VideoController).PNPDeviceID",
        ])
        .creation_flags(0x08000000) // CREATE_NO_WINDOW
        .output()
        .is_ok_and(|output| {
            output.status.success()
                && String::from_utf8_lossy(&output.stdout).lines().any(|id| {
                    let id = id.trim().to_ascii_uppercase();
                    id.starts_with("PCI\\VEN_") && !id.starts_with("PCI\\VEN_1414")
                })
        })
}

#[cfg(not(any(target_os = "linux", windows)))]
pub(crate) fn is_available_gpu_mode() -> bool {
    false
}
