use tauri::{AppHandle, Runtime};
use tauri_plugin_opener::OpenerExt;

use crate::core::error::AppError;

fn web_url(url: &str) -> bool {
    ["https://", "http://", "mailto:"].iter().any(|scheme| url.starts_with(scheme))
}

pub fn open_url<R: Runtime>(app: &AppHandle<R>, url: &str) -> Result<(), AppError> {
    if !web_url(url) {
        return Err(AppError::new("open_failed", format!("{url} isn't a web link")));
    }
    if !crate::host_process::in_appimage() {
        return app.opener().open_url(url, None::<&str>).map_err(|e| AppError::new("open_failed", e.to_string()));
    }
    let mut child = crate::host_process::command("xdg-open")
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| AppError::new("open_failed", format!("could not run xdg-open: {e}")))?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

#[tauri::command]
pub fn open_link(app: AppHandle, url: String) -> Result<(), AppError> {
    open_url(&app, &url)
}

#[cfg(test)]
mod tests {
    use super::web_url;

    #[test]
    fn opens_only_web_links() {
        assert!(web_url("https://github.com/nilbuild/diffity"));
        assert!(web_url("mailto:a@b.c"));
        assert!(!web_url("file:///etc/passwd"));
        assert!(!web_url("/usr/bin/xterm"));
    }
}
