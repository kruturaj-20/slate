use std::path::PathBuf;

use tauri::WebviewWindow;

/// Starts a native OS file drag-and-drop session (Win32 OLE `DoDragDrop`, macOS `NSDraggingSession`,
/// Linux GTK) on the OS UI thread so users can drag shelf thumbnails straight into Slack, WhatsApp,
/// Teams, Jira, browsers, or File Explorer as real `.png` files.
pub fn start_file_drag(
    window: WebviewWindow,
    png_path: PathBuf,
    icon_path: PathBuf,
) -> Result<(), String> {
    let win_for_drag = window.clone();

    window
        .run_on_main_thread(move || {
            let item = drag::DragItem::Files(vec![png_path]);
            let preview = drag::Image::File(icon_path);

            #[cfg(target_os = "linux")]
            let drag_result = match win_for_drag.gtk_window() {
                Ok(gtk_win) => drag::start_drag(
                    &gtk_win,
                    item,
                    preview,
                    |_res, _pos| {},
                    drag::Options::default(),
                ),
                Err(err) => {
                    eprintln!("[slate] Failed to fetch GTK window for drag: {err}");
                    return;
                }
            };

            #[cfg(not(target_os = "linux"))]
            let drag_result = drag::start_drag(
                &win_for_drag,
                item,
                preview,
                |_res, _pos| {},
                drag::Options::default(),
            );

            if let Err(err) = drag_result {
                eprintln!("[slate] Native drag-out ended with warning: {err}");
            }
        })
        .map_err(|e| format!("Failed dispatching drag onto main thread: {e}"))?;

    Ok(())
}
