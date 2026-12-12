#![allow(dead_code)]

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};

pub const APPIMAGE_PATH_FILE: &str = "appimage-path";

pub fn app_in(dir: &Path) -> Option<PathBuf> {
    let sibling = dir.join("diffity-desktop");
    if sibling.exists() {
        return Some(sibling);
    }
    let recorded = std::fs::read(dir.join(APPIMAGE_PATH_FILE)).ok()?;
    Some(PathBuf::from(OsString::from_vec(recorded))).filter(|path| path.is_file())
}

pub fn installed_app() -> Option<PathBuf> {
    let exe = std::env::current_exe().and_then(std::fs::canonicalize).ok()?;
    app_in(exe.parent()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_the_installed_binary_then_the_recorded_appimage() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(app_in(dir.path()), None);

        let image = dir.path().join("My 'Diffity'.AppImage");
        std::fs::write(dir.path().join(APPIMAGE_PATH_FILE), image.as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(app_in(dir.path()), None);
        std::fs::write(&image, "").unwrap();
        assert_eq!(app_in(dir.path()), Some(image));

        std::fs::write(dir.path().join("diffity-desktop"), "").unwrap();
        assert_eq!(app_in(dir.path()), Some(dir.path().join("diffity-desktop")));
    }
}
