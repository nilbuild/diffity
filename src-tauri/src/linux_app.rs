#![allow(dead_code)]

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

pub const APPIMAGE_PATH_FILE: &str = "appimage-path";

const APP_SETTLES: Duration = Duration::from_secs(2);
const HANDLER_SETTLES: Duration = Duration::from_secs(5);

pub type Exit = Receiver<Result<(), String>>;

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

pub fn start(program: &Path, args: &[&str]) -> Result<Exit, String> {
    let name = program.display().to_string();
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|e| format!("could not run {name}: {e}"))?;
    let (sender, exit) = mpsc::channel();
    std::thread::spawn(move || {
        let outcome = match child.wait() {
            Ok(status) if status.success() => Ok(()),
            Ok(status) => Err(format!("{name} quit with {status}")),
            Err(e) => Err(format!("{name}: {e}")),
        };
        let _ = sender.send(outcome);
    });
    Ok(exit)
}

fn settle(exit: Exit, limit: Duration) -> Result<(), String> {
    exit.recv_timeout(limit).unwrap_or(Ok(()))
}

fn has_display() -> bool {
    ["DISPLAY", "WAYLAND_DISPLAY"].iter().any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
}

fn in_container() -> bool {
    ["/run/.containerenv", "/.dockerenv"].iter().any(|marker| Path::new(marker).exists())
}

fn has_link_handler(runner: &[&str], url: &str) -> bool {
    let scheme = url.split(':').next().unwrap_or_default();
    let mime = format!("x-scheme-handler/{scheme}");
    let command = [runner, &["xdg-mime", "query", "default", &mime]].concat();
    let query = Command::new(command[0]).args(&command[1..]).stdin(Stdio::null()).stderr(Stdio::null()).output();
    let Ok(answer) = query else {
        return true;
    };
    !answer.stdout.trim_ascii().is_empty()
}

fn run_handler(runner: &[&str], url: &str) -> Result<(), String> {
    if !has_link_handler(runner, url) {
        return Err("no app is registered for Diffity links".into());
    }
    let command = [runner, &["xdg-open", url]].concat();
    settle(start(Path::new(command[0]), &command[1..])?, HANDLER_SETTLES)
}

fn open_with_handler(url: &str) -> Result<(), String> {
    if in_container() && run_handler(&["flatpak-spawn", "--host"], url).is_ok() {
        return Ok(());
    }
    if !has_display() {
        return Err("there is no display to open Diffity on".into());
    }
    run_handler(&[], url)
}

pub fn open_link(app: Option<&Path>, url: &str) -> Result<(), String> {
    let Some(app) = app else {
        return open_with_handler(url);
    };
    let Err(reason) = start(app, &[url]).and_then(|exit| settle(exit, APP_SETTLES)) else {
        return Ok(());
    };
    open_with_handler(url).map_err(|fallback| format!("{reason}; {fallback}"))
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

    fn run(script: &str) -> Result<(), String> {
        settle(start(Path::new("/bin/sh"), &["-c", script])?, Duration::from_secs(1))
    }

    #[test]
    fn reports_an_app_that_quits_with_an_error() {
        assert_eq!(run("exit 0"), Ok(()));
        assert!(run("exit 3").unwrap_err().contains("quit with"));
        assert!(start(Path::new("/nonexistent/diffity-desktop"), &[]).is_err());
    }

    #[test]
    fn counts_an_app_that_keeps_running_as_started() {
        assert_eq!(run("sleep 3; exit 1"), Ok(()));
    }
}
