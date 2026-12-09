use tauri::http::{header, Response, StatusCode};
use tauri::{Manager, Runtime, UriSchemeContext};

use crate::capture::CaptureState;
use crate::storage::{AssetKind, LibraryStore};

/// Custom URI protocol handler (`slate://`) that streams:
/// - `/capture/<session_id>/<monitor_index>.bmp` -> live frozen monitor bitmap from RAM
/// - `/thumb/<capture_id>.png`                   -> 280px thumbnail from private app data
/// - `/image/<capture_id>.png`                   -> active display PNG from private app data
/// - `/original/<capture_id>.png`                -> untouched raw capture PNG (for non-destructive re-blur)
///
/// Using a custom protocol avoids slow base64 IPC transfers and keeps all files
/// strictly scoped inside Slate's private local storage.
pub fn handle_slate_protocol<R: Runtime>(
    ctx: UriSchemeContext<'_, R>,
    request: tauri::http::Request<Vec<u8>>,
) -> Response<Vec<u8>> {
    let raw_path = request.uri().path();
    let segments: Vec<&str> = raw_path
        .trim_start_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();

    let app = ctx.app_handle();

    match segments.as_slice() {
        ["capture", session_id, monitor_file] => {
            let Some(idx_str) = monitor_file.strip_suffix(".bmp") else {
                return plain_response(StatusCode::BAD_REQUEST, "Expected .bmp capture asset");
            };
            let Ok(monitor_index) = idx_str.parse::<usize>() else {
                return plain_response(StatusCode::BAD_REQUEST, "Invalid monitor index");
            };

            let state = app.state::<CaptureState>();
            let bytes = state.session.lock().ok().and_then(|guard| {
                let session = guard.as_ref()?;
                if session.session_id != *session_id {
                    return None;
                }
                session
                    .monitors
                    .get(monitor_index)
                    .map(|mon| mon.bmp_bytes.clone())
            });

            match bytes {
                Some(data) => binary_response("image/bmp", "no-store", data),
                None => plain_response(StatusCode::NOT_FOUND, "Capture session not found"),
            }
        }
        ["thumb", file_name] => serve_stored_asset(app, AssetKind::Thumb, file_name),
        ["image", file_name] => serve_stored_asset(app, AssetKind::Image, file_name),
        ["original", file_name] => serve_stored_asset(app, AssetKind::Original, file_name),
        ["prebeautify", file_name] => serve_stored_asset(app, AssetKind::PreBeautify, file_name),
        _ => plain_response(StatusCode::NOT_FOUND, "Unknown Slate asset route"),
    }
}

fn serve_stored_asset<R: Runtime>(
    app: &tauri::AppHandle<R>,
    kind: AssetKind,
    file_name: &str,
) -> Response<Vec<u8>> {
    let Some(id) = file_name.strip_suffix(".png") else {
        return plain_response(StatusCode::BAD_REQUEST, "Expected .png asset");
    };

    let store = app.state::<LibraryStore>();
    match store.read_asset_bytes(kind, id) {
        // Use `no-cache` so non-destructive blur/unblur edits always paint fresh pixels.
        Some(bytes) => binary_response("image/png", "no-cache", bytes),
        None => plain_response(StatusCode::NOT_FOUND, "Stored capture not found"),
    }
}

fn binary_response(content_type: &str, cache_control: &str, body: Vec<u8>) -> Response<Vec<u8>> {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CACHE_CONTROL, cache_control)
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .body(body)
        .unwrap_or_else(|_| plain_response(StatusCode::INTERNAL_SERVER_ERROR, "Response error"))
}

fn plain_response(status: StatusCode, msg: &str) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .body(msg.as_bytes().to_vec())
        .expect("static plain response should always build")
}
