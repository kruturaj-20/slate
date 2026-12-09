use image::RgbaImage;
use serde::{Deserialize, Serialize};

/// Pixel-space bounding box of a single OCR-recognized word (relative to the input image).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct OcrWordBox {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// A horizontal text line recognized by the native OS offline OCR engine.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct OcrLineBox {
    pub text: String,
    pub words: Vec<OcrWordBox>,
}

/// Complete offline OCR result containing both clean newline-joined text (for Copy Text & FTS5)
/// and per-word pixel bounding boxes (for 1-click Auto-Blur secrets).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct OcrExtraction {
    pub full_text: String,
    pub lines: Vec<OcrLineBox>,
}

/// Runs 100% offline, OS-native OCR on an in-memory RGBA screenshot:
/// - **Windows 10/11**: built-in `Windows.Media.Ocr.OcrEngine` (WinRT)
/// - **macOS**: built-in Apple Vision (`VNRecognizeTextRequest`)
/// - **Linux**: local `tesseract` CLI fallback if installed
///
/// Zero network requests, zero cloud APIs, zero external model downloads.
pub fn extract_text_from_rgba(image: &RgbaImage) -> Result<OcrExtraction, String> {
    if image.width() == 0 || image.height() == 0 {
        return Ok(OcrExtraction::default());
    }

    #[cfg(target_os = "windows")]
    {
        extract_windows_winrt(image)
    }

    #[cfg(target_os = "macos")]
    {
        extract_macos_vision(image)
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        extract_linux_tesseract(image)
    }
}

#[cfg(target_os = "windows")]
fn extract_windows_winrt(image: &RgbaImage) -> Result<OcrExtraction, String> {
    use image::imageops::FilterType;
    use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
    use windows::Media::Ocr::OcrEngine;
    use windows::Storage::Streams::DataWriter;
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe {
                    CoUninitialize();
                }
            }
        }
    }

    // Initialize COM/WinRT on this worker thread and pair with CoUninitialize on exit
    // (RPC_E_CHANGED_MODE returns Err/failed HRESULT and must NOT call CoUninitialize).
    let _com_guard = ComGuard(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() });

    // Inner scope guarantees all WinRT COM interfaces drop BEFORE `_com_guard` runs CoUninitialize.
    {
        // Create the offline OCR engine using the user's installed Windows language packs.
        let engine = match OcrEngine::TryCreateFromUserProfileLanguages() {
            Ok(eng) => eng,
            Err(_) => {
                let langs = OcrEngine::AvailableRecognizerLanguages()
                    .map_err(|e| format!("Windows offline OCR languages unavailable: {e}"))?;
                let first = langs
                    .GetAt(0)
                    .map_err(|_| "No Windows offline OCR language pack installed".to_string())?;
                OcrEngine::TryCreateFromLanguage(&first)
                    .map_err(|e| format!("Failed initializing Windows offline OCR engine: {e}"))?
            }
        };

        let max_dim = OcrEngine::MaxImageDimension().unwrap_or(2600).max(512);
        let orig_w = image.width();
        let orig_h = image.height();

        // Scale very large 4K+ screenshots down to fit `MaxImageDimension`, OR lightly upscale
        // tiny UI snippets / short single-line strips so Windows.Media.Ocr reads small UI text reliably.
        let scale_factor: f32 = if orig_w > max_dim || orig_h > max_dim {
            let sx = max_dim as f32 / orig_w as f32;
            let sy = max_dim as f32 / orig_h as f32;
            sx.min(sy)
        } else if (orig_w < 360 || orig_h < 96) && orig_w * 2 <= max_dim && orig_h * 2 <= max_dim {
            2.0
        } else {
            1.0
        };

        let scaled_buf;
        let working: &RgbaImage = if (scale_factor - 1.0).abs() > 0.01 {
            let tw = ((orig_w as f32 * scale_factor).round() as u32).clamp(1, max_dim);
            let th = ((orig_h as f32 * scale_factor).round() as u32).clamp(1, max_dim);
            scaled_buf = image::imageops::resize(image, tw, th, FilterType::Triangle);
            &scaled_buf
        } else {
            image
        };

        let work_w = working.width();
        let work_h = working.height();

        let writer = DataWriter::new().map_err(|e| format!("OCR buffer init failed: {e}"))?;
        writer
            .WriteBytes(working.as_raw())
            .map_err(|e| format!("OCR pixel copy failed: {e}"))?;
        let buffer = writer
            .DetachBuffer()
            .map_err(|e| format!("OCR buffer detach failed: {e}"))?;

        let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
            &buffer,
            BitmapPixelFormat::Rgba8,
            work_w as i32,
            work_h as i32,
            BitmapAlphaMode::Straight,
        )
        .map_err(|e| format!("OCR SoftwareBitmap creation failed: {e}"))?;

        let ocr_result = engine
            .RecognizeAsync(&bitmap)
            .map_err(|e| format!("Windows OCR launch failed: {e}"))?
            .join()
            .map_err(|e| format!("Windows OCR recognition failed: {e}"))?;

        let inv_x = orig_w as f32 / work_w.max(1) as f32;
        let inv_y = orig_h as f32 / work_h.max(1) as f32;

        let mut lines = Vec::new();
        let mut line_strings = Vec::new();

        if let Ok(win_lines) = ocr_result.Lines() {
            let line_count = win_lines.Size().unwrap_or(0);
            for i in 0..line_count {
                let Ok(win_line) = win_lines.GetAt(i) else {
                    continue;
                };
                let line_text = win_line
                    .Text()
                    .map(|h| h.to_string_lossy().trim().to_string())
                    .unwrap_or_default();

                let mut words = Vec::new();
                if let Ok(win_words) = win_line.Words() {
                    let word_count = win_words.Size().unwrap_or(0);
                    for j in 0..word_count {
                        let Ok(win_word) = win_words.GetAt(j) else {
                            continue;
                        };
                        let text = win_word
                            .Text()
                            .map(|h| h.to_string_lossy())
                            .unwrap_or_default();
                        if text.trim().is_empty() {
                            continue;
                        }
                        if let Ok(rect) = win_word.BoundingRect() {
                            words.push(OcrWordBox {
                                text,
                                x: (rect.X * inv_x).clamp(0.0, orig_w as f32),
                                y: (rect.Y * inv_y).clamp(0.0, orig_h as f32),
                                width: (rect.Width * inv_x).max(1.0),
                                height: (rect.Height * inv_y).max(1.0),
                            });
                        }
                    }
                }

                if !line_text.is_empty() {
                    line_strings.push(line_text.clone());
                    lines.push(OcrLineBox {
                        text: line_text,
                        words,
                    });
                }
            }
        }

        let full_text = if !line_strings.is_empty() {
            line_strings.join("\n")
        } else {
            ocr_result
                .Text()
                .map(|h| h.to_string_lossy().trim().to_string())
                .unwrap_or_default()
        };

        Ok(OcrExtraction { full_text, lines })
    }
}

#[cfg(target_os = "macos")]
fn extract_macos_vision(image: &RgbaImage) -> Result<OcrExtraction, String> {
    use std::fs;
    use std::process::Command;

    let tmp_path = std::env::temp_dir().join(format!(
        "slate_ocr_{}_{}.png",
        std::process::id(),
        crate::storage::now_epoch_ms()
    ));
    image
        .save_with_format(&tmp_path, image::ImageFormat::Png)
        .map_err(|e| format!("Failed writing temporary OCR PNG: {e}"))?;

    let swift_script = r#"
import Foundation
import Vision
import AppKit

let args = CommandLine.arguments
guard args.count > 1,
      let nsImg = NSImage(contentsOfFile: args[1]),
      let cgImg = nsImg.cgImage(forProposedRect: nil, context: nil, hints: nil) else {
    print("{\"fullText\":\"\",\"lines\":[]}")
    exit(0)
}

let imgW = Double(cgImg.width)
let imgH = Double(cgImg.height)
let request = VNRecognizeTextRequest()
request.recognitionLevel = .accurate
request.usesLanguageCorrection = true

let handler = VNImageRequestHandler(cgImage: cgImg, options: [:])
try? handler.perform([request])

var linesOut: [[String: Any]] = []
var fullLines: [String] = []

for obs in (request.results ?? []) {
    guard let top = obs.topCandidates(1).first else { continue }
    let text = top.string.trimmingCharacters(in: .whitespacesAndNewlines)
    if text.isEmpty { continue }
    fullLines.append(text)
    var wordItems: [[String: Any]] = []
    let nsText = text as NSString
    let parts = text.split(separator: " ")
    var searchStart = text.startIndex
    for part in parts {
        let sub = String(part)
        if let range = text.range(of: sub, range: searchStart..<text.endIndex) {
            searchStart = range.upperBound
            if let box = try? top.boundingBox(for: range)?.boundingBox {
                wordItems.append([
                    "text": sub,
                    "x": box.origin.x * imgW,
                    "y": (1.0 - box.origin.y - box.size.height) * imgH,
                    "width": box.size.width * imgW,
                    "height": box.size.height * imgH
                ])
            }
        }
    }
    if wordItems.isEmpty {
        let box = obs.boundingBox
        wordItems.append([
            "text": text,
            "x": box.origin.x * imgW,
            "y": (1.0 - box.origin.y - box.size.height) * imgH,
            "width": box.size.width * imgW,
            "height": box.size.height * imgH
        ])
    }
    linesOut.append(["text": text, "words": wordItems])
}

let payload: [String: Any] = ["fullText": fullLines.joined(separator: "\n"), "lines": linesOut]
if let data = try? JSONSerialization.data(withJSONObject: payload),
   let out = String(data: data, encoding: .utf8) {
    print(out)
}
"#;

    let output = Command::new("swift")
        .arg("-e")
        .arg(swift_script)
        .arg(&tmp_path)
        .output();

    let _ = fs::remove_file(&tmp_path);

    let output = output.map_err(|e| format!("macOS Vision OCR invocation failed: {e}"))?;
    if !output.status.success() {
        return Err("macOS Vision OCR failed to run".to_string());
    }

    serde_json::from_slice::<OcrExtraction>(&output.stdout)
        .map_err(|e| format!("Failed parsing macOS Vision OCR output: {e}"))
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn extract_linux_tesseract(image: &RgbaImage) -> Result<OcrExtraction, String> {
    use std::fs;
    use std::process::Command;

    let tmp_path = std::env::temp_dir().join(format!(
        "slate_ocr_{}_{}.png",
        std::process::id(),
        crate::storage::now_epoch_ms()
    ));
    image
        .save_with_format(&tmp_path, image::ImageFormat::Png)
        .map_err(|e| format!("Failed writing temporary OCR PNG: {e}"))?;

    let output = Command::new("tesseract")
        .arg(&tmp_path)
        .arg("stdout")
        .arg("--psm")
        .arg("6")
        .output();

    let _ = fs::remove_file(&tmp_path);

    let output = output
        .map_err(|_| "Offline OCR requires local tesseract installed on Linux".to_string())?;
    let full_text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    Ok(OcrExtraction {
        full_text,
        lines: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn handles_empty_and_blank_images_without_panicking() {
        let empty = RgbaImage::new(0, 0);
        let res = extract_text_from_rgba(&empty).expect("empty image ok");
        assert!(res.full_text.is_empty());

        let blank = RgbaImage::from_pixel(160, 80, Rgba([18, 20, 26, 255]));
        match extract_text_from_rgba(&blank) {
            Ok(res_blank) => assert!(res_blank.full_text.trim().is_empty()),
            #[cfg(target_os = "linux")]
            Err(err) if err.contains("tesseract") => {}
            Err(err) => panic!("blank image ocr unexpectedly failed: {err}"),
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_offline_ocr_reads_real_rendered_text_and_detects_secrets() {
        use std::fs;
        use std::process::Command;

        let png_path = std::env::temp_dir().join(format!(
            "slate_real_ocr_test_{}_{}.png",
            std::process::id(),
            crate::storage::now_epoch_ms()
        ));
        let path_escaped = png_path.to_string_lossy().replace('\'', "''");
        let ps = format!(
            "Add-Type -AssemblyName System.Drawing; \
             $bmp = New-Object System.Drawing.Bitmap(900, 260); \
             $g = [System.Drawing.Graphics]::FromImage($bmp); \
             $g.Clear([System.Drawing.Color]::White); \
             $g.TextRenderingHint = [System.Drawing.Text.TextRenderingHint]::AntiAliasGridFit; \
             $font = New-Object System.Drawing.Font('Segoe UI', 24, [System.Drawing.FontStyle]::Regular); \
             $brush = [System.Drawing.Brushes]::Black; \
             $g.DrawString('Customer rohan.qa@company.io', $font, $brush, 30, 40); \
             $g.DrawString('API Key sk_live_98xK41mZ99', $font, $brush, 30, 110); \
             $g.DrawString('Total 4720 Checkout Screen', $font, $brush, 30, 180); \
             $bmp.Save('{path_escaped}', [System.Drawing.Imaging.ImageFormat]::Png); \
             $g.Dispose(); $bmp.Dispose();"
        );

        let status = Command::new("powershell")
            .args(["-NoProfile", "-Command", &ps])
            .status()
            .expect("spawn powershell System.Drawing");
        assert!(status.success(), "failed rendering test text PNG");

        let img = image::open(&png_path)
            .expect("open rendered test PNG")
            .to_rgba8();
        let _ = fs::remove_file(&png_path);

        let extraction = extract_text_from_rgba(&img).expect("Windows OCR extraction");
        let lower = extraction.full_text.to_ascii_lowercase();
        assert!(
            lower.contains("rohan.qa@company.io"),
            "expected OCR to read email, got: {:?}",
            extraction.full_text
        );
        assert!(
            lower.contains("checkout"),
            "expected OCR to read checkout, got: {:?}",
            extraction.full_text
        );
        assert!(
            !extraction.lines.is_empty(),
            "expected non-empty OCR word boxes"
        );

        let plan = crate::redact::detect_secret_rects(&extraction, img.width(), img.height());
        assert!(
            plan.rects.len() >= 2,
            "expected Auto-Blur to detect email + API key from real OCR output, got: {:?} (text={:?})",
            plan,
            extraction.full_text
        );
        assert!(plan.matched_kinds.iter().any(|k| k == "email"));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_offline_ocr_reads_short_wide_single_line_strip() {
        use std::fs;
        use std::process::Command;

        let png_path = std::env::temp_dir().join(format!(
            "slate_strip_ocr_test_{}_{}.png",
            std::process::id(),
            crate::storage::now_epoch_ms()
        ));
        let path_escaped = png_path.to_string_lossy().replace('\'', "''");
        let ps = format!(
            "Add-Type -AssemblyName System.Drawing; \
             $bmp = New-Object System.Drawing.Bitmap(620, 48); \
             $g = [System.Drawing.Graphics]::FromImage($bmp); \
             $g.Clear([System.Drawing.Color]::White); \
             $g.TextRenderingHint = [System.Drawing.Text.TextRenderingHint]::AntiAliasGridFit; \
             $font = New-Object System.Drawing.Font('Segoe UI', 14, [System.Drawing.FontStyle]::Regular); \
             $g.DrawString('Email: dev.ops@slate.local  Bearer tok_live_88429100', $font, [System.Drawing.Brushes]::Black, 12, 10); \
             $bmp.Save('{path_escaped}', [System.Drawing.Imaging.ImageFormat]::Png); \
             $g.Dispose(); $bmp.Dispose();"
        );

        let status = Command::new("powershell")
            .args(["-NoProfile", "-Command", &ps])
            .status()
            .expect("spawn powershell System.Drawing");
        assert!(status.success(), "failed rendering strip test PNG");

        let img = image::open(&png_path).expect("open strip PNG").to_rgba8();
        let _ = fs::remove_file(&png_path);

        let extraction = extract_text_from_rgba(&img).expect("strip OCR extraction");
        let lower = extraction.full_text.to_ascii_lowercase();
        assert!(
            lower.contains("dev.ops@slate.local"),
            "expected OCR to read email in short wide strip, got: {:?}",
            extraction.full_text
        );
        let plan = crate::redact::detect_secret_rects(&extraction, img.width(), img.height());
        assert!(
            plan.rects.len() >= 2,
            "expected email + bearer token redacted in strip, got: {:?}",
            plan
        );
    }
}
