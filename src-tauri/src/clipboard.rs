use std::borrow::Cow;

use arboard::{Clipboard, ImageData};
use image::RgbaImage;

/// Copies an in-memory RGBA screenshot directly to the native OS clipboard.
///
/// Uses `Cow::Borrowed` so the raw pixel buffer is handed to `arboard` without
/// allocating an extra full-resolution copy in RAM.
pub fn copy_rgba_image(image: &RgbaImage) -> Result<(), String> {
    let mut clipboard =
        Clipboard::new().map_err(|err| format!("Failed to access OS clipboard: {err}"))?;

    let img_data = ImageData {
        width: image.width() as usize,
        height: image.height() as usize,
        bytes: Cow::Borrowed(image.as_raw().as_slice()),
    };

    clipboard
        .set_image(img_data)
        .map_err(|err| format!("Failed to write screenshot to clipboard: {err}"))
}

/// Copies plain UTF-8 text (e.g. offline OCR extracted text) directly to the native OS clipboard.
pub fn copy_text(text: &str) -> Result<(), String> {
    let mut clipboard =
        Clipboard::new().map_err(|err| format!("Failed to access OS clipboard: {err}"))?;

    clipboard
        .set_text(text.to_string())
        .map_err(|err| format!("Failed to write text to clipboard: {err}"))
}
