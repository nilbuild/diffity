use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use tauri::utils::config::BundleType;
use tauri::utils::platform::bundle_type;
use tauri::{AppHandle, Manager, Runtime};

use crate::linux_app::APPIMAGE_PATH_FILE;

static SHIM_DIR: OnceLock<PathBuf> = OnceLock::new();

pub fn running() -> bool {
    bundle_type() == Some(BundleType::AppImage) && std::env::var_os("APPIMAGE").is_some()
}

fn image() -> Option<PathBuf> {
    if !running() {
        return None;
    }
    std::env::var_os("APPIMAGE").map(PathBuf::from)
}

pub fn forget_foreign() {
    if bundle_type() == Some(BundleType::AppImage) {
        return;
    }
    std::env::remove_var("APPIMAGE");
    std::env::remove_var("APPDIR");
}

pub fn shim_dir() -> Option<&'static Path> {
    SHIM_DIR.get().map(PathBuf::as_path)
}

pub fn prepare_shims(data_dir: &Path) {
    let Some(image) = image() else {
        return;
    };
    let dir = data_dir.join("bin");
    match write_shims(&dir, &image) {
        Ok(()) => {
            let _ = SHIM_DIR.set(dir);
        }
        Err(e) => tracing::warn!("could not copy the diffity command and MCP server out of the AppImage: {e}"),
    }
}

fn write_shims(dir: &Path, image: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let exe = std::env::current_exe()?;
    let bundled = exe.parent().ok_or_else(|| std::io::Error::other("no executable folder"))?;
    for name in ["diffity-cli", "diffity-mcp"] {
        let bytes = std::fs::read(bundled.join(name))?;
        replace_if_changed(&dir.join(name), &bytes, 0o755)?;
    }
    replace_if_changed(&dir.join(APPIMAGE_PATH_FILE), image.as_os_str().as_encoded_bytes(), 0o644)
}

fn replace_if_changed(target: &Path, bytes: &[u8], mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if std::fs::read(target).is_ok_and(|current| current == bytes) {
        return Ok(());
    }
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let temp = target.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    std::fs::write(&temp, bytes)?;
    std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(mode))?;
    std::fs::rename(&temp, target).inspect_err(|_| {
        let _ = std::fs::remove_file(&temp);
    })
}

fn desktop_exec_arg(path: &str) -> String {
    let plain = path.chars().all(|c| c.is_ascii_alphanumeric() || "/._-+,:@".contains(c));
    if plain {
        return path.to_string();
    }
    let mut quoted = String::from("\"");
    for c in path.chars() {
        match c {
            '"' | '`' | '$' => {
                quoted.push_str("\\\\");
                quoted.push(c);
            }
            '\\' => quoted.push_str("\\\\\\\\"),
            '%' => quoted.push_str("%%"),
            _ => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted
}

fn handler_entry(name: &str, image: &Path, scheme: &str) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName={name}\nExec={} %u\nTerminal=false\nNoDisplay=true\nMimeType=x-scheme-handler/{scheme};\n",
        desktop_exec_arg(&image.to_string_lossy())
    )
}

pub fn register_link_handler<R: Runtime>(app: &AppHandle<R>) {
    let Some(image) = image() else {
        return;
    };
    let Ok(data) = app.path().data_dir() else {
        return;
    };
    let scheme = if crate::dev_build() { "diffity-dev" } else { "diffity" };
    let file_name = format!("{}-handler.desktop", app.config().identifier);
    let entry = handler_entry(&app.package_info().name, &image, scheme);
    std::thread::spawn(move || {
        let dir = data.join("applications");
        let path = dir.join(&file_name);
        let changed = std::fs::read_to_string(&path).ok().as_deref() != Some(entry.as_str());
        if changed {
            let written = std::fs::create_dir_all(&dir).and_then(|()| replace_if_changed(&path, entry.as_bytes(), 0o644));
            if let Err(e) = written {
                tracing::warn!("could not write {}: {e}", path.display());
                return;
            }
        }
        let mime = format!("x-scheme-handler/{scheme}");
        let current = crate::host_process::command("xdg-mime").args(["query", "default", &mime]).output();
        let registered = current.as_ref().is_ok_and(|out| String::from_utf8_lossy(&out.stdout).trim() == file_name);
        if !changed && registered {
            return;
        }
        let _ = crate::host_process::command("update-desktop-database").arg(&dir).output();
        let set = crate::host_process::command("xdg-mime").args(["default", &file_name, &mime]).output();
        if !set.is_ok_and(|out| out.status.success()) {
            tracing::warn!("could not register Diffity for {scheme}:// links (is xdg-mime installed?)");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_the_exec_path() {
        assert_eq!(desktop_exec_arg("/home/u/Diffity_1.2.0_amd64.AppImage"), "/home/u/Diffity_1.2.0_amd64.AppImage");
        assert_eq!(desktop_exec_arg("/a b/it's \"x\"$`%\\"), r#""/a b/it's \\"x\\"\\$\\`%%\\\\""#);
    }

    #[test]
    fn writes_a_hidden_handler_entry() {
        let entry = handler_entry("Diffity", Path::new("/home/u/Apps/Diffity.AppImage"), "diffity");
        assert!(entry.contains("Exec=/home/u/Apps/Diffity.AppImage %u\n"));
        assert!(entry.contains("MimeType=x-scheme-handler/diffity;\n"));
        assert!(entry.contains("NoDisplay=true\n"));
    }

    #[test]
    fn replaces_files_only_when_they_change() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("diffity-mcp");
        replace_if_changed(&target, b"one", 0o755).unwrap();
        let first = std::fs::metadata(&target).unwrap();
        replace_if_changed(&target, b"one", 0o755).unwrap();
        assert_eq!(std::fs::metadata(&target).unwrap().modified().unwrap(), first.modified().unwrap());
        replace_if_changed(&target, b"two", 0o755).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"two");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
