use tauri::AppHandle;

#[cfg(target_os = "linux")]
const LAYOUT_EVENT: &str = "window-button-layout";

#[cfg(target_os = "linux")]
fn read() -> String {
    use gtk::prelude::*;
    gtk::Settings::default()
        .and_then(|settings| settings.gtk_decoration_layout())
        .map(|layout| layout.to_string())
        .unwrap_or_default()
}

#[cfg(target_os = "linux")]
#[tauri::command]
pub async fn window_button_layout(app: AppHandle) -> String {
    let (tx, rx) = tokio::sync::oneshot::channel();
    if app.run_on_main_thread(move || {
        let _ = tx.send(read());
    }).is_err() {
        return String::new();
    }
    rx.await.unwrap_or_default()
}

#[cfg(not(target_os = "linux"))]
#[tauri::command]
pub async fn window_button_layout(_app: AppHandle) -> String {
    String::new()
}

#[cfg(target_os = "linux")]
pub fn watch(app: &AppHandle) {
    use gtk::prelude::*;
    use tauri::Emitter;
    let Some(settings) = gtk::Settings::default() else {
        return;
    };
    let app = app.clone();
    settings.connect_gtk_decoration_layout_notify(move |_| {
        let _ = app.emit(LAYOUT_EVENT, read());
    });
}
