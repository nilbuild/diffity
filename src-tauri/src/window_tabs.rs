#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};

#[cfg(target_os = "macos")]
use tauri::Manager;
use tauri::{Runtime, Window};

pub const TABS_EVENT: &str = "native-tabs";

enum Placement {
    TabOf(String),
    OwnWindow,
}

static PLACEMENTS: LazyLock<Mutex<HashMap<String, Placement>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static TABBED: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

fn place_next(label: String, placement: Placement) {
    if let Ok(mut placements) = PLACEMENTS.lock() {
        placements.insert(label, placement);
    }
}

#[tauri::command]
pub fn open_as_tab(window: Window, label: String) {
    place_next(label, Placement::TabOf(window.label().to_string()));
}

#[tauri::command]
pub fn open_as_window(label: String) {
    place_next(label, Placement::OwnWindow);
}

#[tauri::command]
pub fn native_tabs_showing(window: Window) -> bool {
    TABBED.lock().is_ok_and(|tabbed| tabbed.contains(window.label()))
}

#[tauri::command]
pub fn show_window(window: Window) {
    show(&window);
}

#[tauri::command]
pub fn select_tab(window: Window, previous: bool) {
    #[cfg(target_os = "macos")]
    {
        let target = window.clone();
        let _ = window.run_on_main_thread(move || {
            let Some(ns) = crate::traffic_lights::ns_window(&target) else {
                return;
            };
            if previous {
                ns.selectPreviousTab(None);
            } else {
                ns.selectNextTab(None);
            }
        });
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (window, previous);
}

pub fn record_tabbed(label: &str, tabbed: bool) {
    let Ok(mut set) = TABBED.lock() else {
        return;
    };
    if tabbed {
        set.insert(label.to_string());
    } else {
        set.remove(label);
    }
}

pub fn forget(label: &str) {
    record_tabbed(label, false);
    if let Ok(mut placements) = PLACEMENTS.lock() {
        placements.remove(label);
    }
}

pub fn show<R: Runtime>(window: &Window<R>) {
    let placement = PLACEMENTS.lock().ok().and_then(|mut placements| placements.remove(window.label()));
    let Some(placement) = placement else {
        if !window.is_visible().unwrap_or(false) {
            let _ = window.show();
        }
        return;
    };
    #[cfg(target_os = "macos")]
    {
        let child = window.clone();
        let shown = match placement {
            Placement::TabOf(parent) => {
                let parent = window.app_handle().get_webview_window(&parent).map(|w| w.as_ref().window());
                window.run_on_main_thread(move || match parent {
                    Some(parent) => attach(&parent, &child),
                    None => show_untabbed(&child),
                })
            }
            Placement::OwnWindow => window.run_on_main_thread(move || show_untabbed(&child)),
        };
        if shown.is_err() {
            let _ = window.show();
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = placement;
        let _ = window.show();
    }
}

#[cfg(target_os = "macos")]
fn attach<R: Runtime>(parent: &Window<R>, child: &Window<R>) {
    use objc2_app_kit::NSWindowOrderingMode;

    let (Some(parent_ns), Some(child_ns)) = (crate::traffic_lights::ns_window(parent), crate::traffic_lights::ns_window(child)) else {
        show_untabbed(child);
        return;
    };
    let group = parent_ns.tabbedWindows();
    let shown = parent_ns.isVisible() || group.as_ref().is_some_and(|windows| windows.iter().any(|w| w.isVisible()));
    if !shown {
        show_untabbed(child);
        return;
    }
    let last = group.and_then(|windows| windows.lastObject()).unwrap_or(parent_ns);
    last.addTabbedWindow_ordered(&child_ns, NSWindowOrderingMode::Above);
    child_ns.makeKeyAndOrderFront(None);
}

#[cfg(target_os = "macos")]
fn show_untabbed<R: Runtime>(window: &Window<R>) {
    use objc2_app_kit::NSWindowTabbingMode;

    let Some(ns) = crate::traffic_lights::ns_window(window) else {
        let _ = window.show();
        return;
    };
    if ns.isVisible() {
        return;
    }
    ns.setTabbingMode(NSWindowTabbingMode::Disallowed);
    ns.makeKeyAndOrderFront(None);
    ns.setTabbingMode(NSWindowTabbingMode::Automatic);
}
