use std::fmt::Write as FmtWrite;
use std::io::Write;

use flate2::write::ZlibEncoder;
use flate2::Compression;
use image::imageops::FilterType;
use image::RgbaImage;

use crate::db::CaptureItem;

/// Standard A4 portrait page dimensions in PDF points (72 pt = 1 inch).
const PAGE_W: f32 = 595.28;
const PAGE_H: f32 = 841.89;
const MARGIN_X: f32 = 40.0;
const MARGIN_TOP: f32 = 42.0;
const MARGIN_BOTTOM: f32 = 42.0;
const CONTENT_W: f32 = PAGE_W - (MARGIN_X * 2.0);
const MAX_PDF_IMG_EDGE: u32 = 1600;

/// Standard Adobe Type1 Helvetica character widths (1/1000 em) for ASCII 0x20..=0x7E.
const HELVETICA_WIDTHS: [u16; 95] = [
    278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, // 0x20..0x2F
    556, 556, 556, 556, 556, 556, 556, 556, 556, 556, // 0x30..0x39
    278, 278, 584, 584, 584, 556, 1015, // 0x3A..0x40
    667, 667, 722, 722, 667, 611, 778, 722, 278, 500, 667, 556, 833, 722, 778, 667, 778, 722, 667,
    611, 722, 667, 944, 667, 667, 611, // A..Z
    278, 278, 278, 469, 556, 333, // 0x5B..0x60
    556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500, 222, 833, 556, 556, 556, 556, 333, 500,
    278, 556, 500, 722, 500, 500, 500, // a..z
    334, 260, 334, 584, // 0x7B..0x7E
];

/// Standard Adobe Type1 Helvetica-Bold character widths (1/1000 em) for ASCII 0x20..=0x7E.
const HELVETICA_BOLD_WIDTHS: [u16; 95] = [
    278, 333, 474, 556, 556, 889, 722, 238, 333, 333, 389, 584, 278, 333, 278, 278, // 0x20..0x2F
    556, 556, 556, 556, 556, 556, 556, 556, 556, 556, // 0x30..0x39
    333, 333, 584, 584, 584, 611, 975, // 0x3A..0x40
    722, 722, 722, 722, 667, 611, 778, 722, 278, 556, 722, 611, 833, 722, 778, 667, 778, 722, 667,
    611, 722, 667, 944, 667, 667, 611, // A..Z
    333, 278, 333, 584, 556, 333, // 0x5B..0x60
    556, 611, 556, 611, 556, 333, 611, 611, 278, 278, 556, 278, 889, 611, 611, 611, 611, 389, 556,
    333, 611, 556, 778, 556, 556, 500, // a..z
    389, 280, 389, 584, // 0x7B..0x7E
];

/// Measures exact rendered width in PDF points for Type1 Helvetica / Helvetica-Bold.
pub fn measure_helvetica_pt(text: &str, font_size: f32, bold: bool) -> f32 {
    let table = if bold {
        &HELVETICA_BOLD_WIDTHS
    } else {
        &HELVETICA_WIDTHS
    };
    let units: u32 = text
        .chars()
        .map(|ch| {
            let code = ch as u32;
            if (0x20..=0x7E).contains(&code) {
                table[(code - 0x20) as usize] as u32
            } else {
                556
            }
        })
        .sum();
    (units as f32 / 1000.0) * font_size
}

fn truncate_to_width(text: &str, font_size: f32, bold: bool, max_pt: f32) -> String {
    if max_pt <= 8.0 {
        return String::new();
    }
    if measure_helvetica_pt(text, font_size, bold) <= max_pt {
        return text.to_string();
    }
    let ellipsis = "...";
    let ellipsis_w = measure_helvetica_pt(ellipsis, font_size, bold);
    let budget = (max_pt - ellipsis_w).max(0.0);
    let mut out = String::new();
    let mut used = 0.0_f32;
    for ch in text.chars() {
        let mut buf = [0u8; 4];
        let cw = measure_helvetica_pt(ch.encode_utf8(&mut buf), font_size, bold);
        if used + cw > budget {
            break;
        }
        out.push(ch);
        used += cw;
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out.push_str(ellipsis);
    out
}

/// Input entry for Slate's offline QA Report PDF generator.
pub struct PdfCaptureEntry {
    pub item: CaptureItem,
    pub image: RgbaImage,
}

struct PreparedImage {
    pdf_obj_id: usize,
    name: String,
    width: u32,
    height: u32,
    zlib_rgb: Vec<u8>,
}

struct PageStream {
    content: String,
    image_refs: Vec<(String, usize)>,
}

/// Builds a 100% offline, self-contained **PDF 1.4** QA Report document in pure Rust
/// using FlateDecode lossless RGB image XObjects and standard PDF Type1 fonts (`Helvetica`,
/// `Helvetica-Bold`). Works identically for a single Capture Card or an entire Folder.
pub fn build_qa_report_pdf(
    report_title: &str,
    generated_label: &str,
    entries: &[PdfCaptureEntry],
) -> Result<Vec<u8>, String> {
    if entries.is_empty() {
        return Err("No screenshots available to export to PDF".to_string());
    }

    // Object ID layout:
    // 1 = Catalog
    // 2 = Pages tree
    // 3 = Font /F1 (Helvetica)
    // 4 = Font /F2 (Helvetica-Bold)
    // 5..5+N-1 = Image XObjects (one per entry)
    // Remaining pairs = (Content Stream, Page Dict) for each rendered page
    let first_img_obj = 5usize;
    let mut prepared_images: Vec<PreparedImage> = Vec::with_capacity(entries.len());

    for (idx, entry) in entries.iter().enumerate() {
        let (rgb_w, rgb_h, zlib_rgb) = compress_rgba_for_pdf(&entry.image)?;
        prepared_images.push(PreparedImage {
            pdf_obj_id: first_img_obj + idx,
            name: format!("Im{}", idx + 1),
            width: rgb_w,
            height: rgb_h,
            zlib_rgb,
        });
    }

    let is_single = entries.len() == 1;
    let max_img_h: f32 = if is_single { 430.0 } else { 275.0 };

    let mut pages: Vec<PageStream> = Vec::new();
    let mut current_stream = String::new();
    let mut current_refs: Vec<(String, usize)> = Vec::new();
    // Tracks whether any entry card (primary OR text-only continuation) has been rendered on
    // the active page. Starts false on Page 1 so Entry #1 always begins beneath the title banner.
    let mut page_has_content = false;

    // Draw clean top document header banner on Page 1
    let header_h = 56.0_f32;
    let header_bottom_y = PAGE_H - MARGIN_TOP - header_h;
    draw_filled_rect(
        &mut current_stream,
        MARGIN_X,
        header_bottom_y,
        CONTENT_W,
        header_h,
        (0.06, 0.07, 0.09),
    );
    draw_text(
        &mut current_stream,
        "F2",
        15.0,
        MARGIN_X + 14.0,
        header_bottom_y + 33.0,
        (0.96, 0.96, 0.98),
        &truncate_to_width(&sanitize_pdf_text(report_title, 120), 15.0, true, CONTENT_W - 28.0),
    );
    let summary_line = format!(
        "{} {}  |  {} UTC  |  Slate Offline Report",
        entries.len(),
        if entries.len() == 1 {
            "screenshot"
        } else {
            "screenshots"
        },
        generated_label
    );
    draw_text(
        &mut current_stream,
        "F1",
        9.0,
        MARGIN_X + 14.0,
        header_bottom_y + 14.0,
        (0.68, 0.69, 0.74),
        &truncate_to_width(&sanitize_pdf_text(&summary_line, 160), 9.0, false, CONTENT_W - 28.0),
    );

    let mut cursor_y = header_bottom_y - 16.0;
    let footer_guard_y = MARGIN_BOTTOM + 16.0;

    for (idx, (entry, img_obj)) in entries.iter().zip(prepared_images.iter()).enumerate() {
        let card_pad = 12.0_f32;
        let card_header_h = 24.0_f32;
        let inner_w = CONTENT_W - card_pad * 2.0;

        // Compute exact aspect-preserving image size inside the card (never distort!)
        let nat_w = img_obj.width.max(1) as f32;
        let nat_h = img_obj.height.max(1) as f32;
        let base_scale = (inner_w / nat_w).min(max_img_h / nat_h).min(1.0);
        let mut draw_w = nat_w * base_scale;
        let mut draw_h = nat_h * base_scale;

        let note_clean = entry.item.note.trim();
        let note_font_size = 10.0_f32;
        let note_lines = if note_clean.is_empty() {
            vec!["No note added.".to_string()]
        } else {
            wrap_pdf_lines_by_width(&sanitize_pdf_text(note_clean, 12_000), note_font_size, inner_w)
        };
        let note_line_h = 13.5_f32;
        let note_block_h = (note_lines.len() as f32 * note_line_h) + 14.0;
        let desired_card_h = card_header_h + 10.0 + draw_h + 10.0 + note_block_h;

        // Start a fresh page if the next card would collide with the bottom margin.
        // Uses `page_has_content` (not `!current_refs.is_empty()`) so text-only continuation
        // pages from a prior entry still flush cleanly instead of colliding with Entry N+1.
        if cursor_y - desired_card_h < footer_guard_y && page_has_content {
            pages.push(PageStream {
                content: std::mem::take(&mut current_stream),
                image_refs: std::mem::take(&mut current_refs),
            });
            cursor_y = PAGE_H - MARGIN_TOP;
        }

        // If a single card's image + long note exceeds the available height on this page,
        // first shrink the image (preserving exact aspect ratio, down to 140pt tall) so both fit.
        let avail_h = (cursor_y - footer_guard_y).max(120.0);
        if desired_card_h > avail_h {
            let overhead = card_header_h + 10.0 + 10.0 + note_block_h;
            let room_for_img = (avail_h - overhead).max(draw_h.min(140.0));
            if room_for_img < draw_h {
                let shrink = (room_for_img / draw_h).clamp(0.15, 1.0);
                draw_w *= shrink;
                draw_h *= shrink;
            }
        }

        // Determine how many note lines fit cleanly on the card's primary page;
        // any remaining lines continue onto subsequent page(s) instead of being dropped!
        // Include tiny +0.01pt float tolerance so an exact-fit card never spawns a 1-line orphan page.
        let fixed_above_notes = card_header_h + 10.0 + draw_h + 10.0 + 14.0;
        let max_lines_here =
            (((avail_h - fixed_above_notes + 0.01) / note_line_h).floor() as usize).max(1);
        let first_chunk_len = note_lines.len().min(max_lines_here);
        let first_chunk = &note_lines[..first_chunk_len];
        let remaining_lines = &note_lines[first_chunk_len..];

        let actual_card_h = card_header_h
            + 10.0
            + draw_h
            + 10.0
            + (first_chunk.len() as f32 * note_line_h)
            + 14.0;
        let card_top = cursor_y;
        let card_bottom = (card_top - actual_card_h).max(footer_guard_y);
        let drawn_card_h = card_top - card_bottom;

        // Outer card subtle white card body + crisp hairline border
        draw_filled_rect(
            &mut current_stream,
            MARGIN_X,
            card_bottom,
            CONTENT_W,
            drawn_card_h,
            (0.985, 0.986, 0.99),
        );
        draw_stroked_rect(
            &mut current_stream,
            MARGIN_X,
            card_bottom,
            CONTENT_W,
            drawn_card_h,
            (0.84, 0.85, 0.88),
            0.75,
        );

        // Card header strip
        let strip_y = card_top - card_header_h;
        draw_filled_rect(
            &mut current_stream,
            MARGIN_X,
            strip_y,
            CONTENT_W,
            card_header_h,
            (0.93, 0.94, 0.96),
        );

        let left_meta_raw = if entry.item.tag.is_empty() {
            format!("#{}  |  {}", idx + 1, entry.item.folder)
        } else {
            format!("#{}  |  {}  |  #{}", idx + 1, entry.item.folder, entry.item.tag)
        };
        let right_meta_raw = format!(
            "{} x {} px  |  {} UTC",
            entry.item.width,
            entry.item.height,
            format_utc_timestamp(entry.item.created_at_ms)
        );

        let right_sanitized = sanitize_pdf_text(&right_meta_raw, 48);
        let right_w = measure_helvetica_pt(&right_sanitized, 8.5, false);
        let right_x = (MARGIN_X + CONTENT_W - card_pad - right_w).max(MARGIN_X + card_pad + 160.0);
        let left_budget = (right_x - 14.0) - (MARGIN_X + card_pad);
        let left_fitted =
            truncate_to_width(&sanitize_pdf_text(&left_meta_raw, 96), 9.5, true, left_budget);

        draw_text(
            &mut current_stream,
            "F2",
            9.5,
            MARGIN_X + card_pad,
            strip_y + 8.0,
            (0.11, 0.12, 0.16),
            &left_fitted,
        );
        draw_text(
            &mut current_stream,
            "F1",
            8.5,
            right_x,
            strip_y + 8.0,
            (0.40, 0.42, 0.48),
            &right_sanitized,
        );

        // Centered lossless RGB screenshot inside crisp hairline frame
        let img_x = MARGIN_X + (CONTENT_W - draw_w) * 0.5;
        let img_y = strip_y - 10.0 - draw_h;

        draw_stroked_rect(
            &mut current_stream,
            img_x - 0.5,
            img_y - 0.5,
            draw_w + 1.0,
            draw_h + 1.0,
            (0.78, 0.80, 0.84),
            0.5,
        );

        let _ = writeln!(
            current_stream,
            "q {:.2} 0 0 {:.2} {:.2} {:.2} cm /{} Do Q",
            draw_w, draw_h, img_x, img_y, img_obj.name
        );
        current_refs.push((img_obj.name.clone(), img_obj.pdf_obj_id));

        // Note description right beneath the screenshot
        let mut text_y = img_y - 18.0;
        let note_color = if note_clean.is_empty() {
            (0.52, 0.54, 0.60)
        } else {
            (0.10, 0.11, 0.15)
        };
        for line in first_chunk {
            draw_text(
                &mut current_stream,
                "F1",
                note_font_size,
                MARGIN_X + card_pad,
                text_y,
                note_color,
                line,
            );
            text_y -= note_line_h;
        }

        page_has_content = true;
        cursor_y = card_bottom - 14.0;

        // Paginate any remaining note lines onto clean continuation page(s) with ZERO text loss.
        if !remaining_lines.is_empty() {
            let mut offset = 0usize;
            while offset < remaining_lines.len() {
                pages.push(PageStream {
                    content: std::mem::take(&mut current_stream),
                    image_refs: std::mem::take(&mut current_refs),
                });
                cursor_y = PAGE_H - MARGIN_TOP;

                let cont_avail = (cursor_y - footer_guard_y).max(120.0);
                let cont_max_lines =
                    (((cont_avail - card_header_h - 24.0 + 0.01) / note_line_h).floor() as usize)
                        .max(1);
                let take = (remaining_lines.len() - offset).min(cont_max_lines);
                let slice = &remaining_lines[offset..offset + take];
                offset += take;

                let cont_card_h = card_header_h + (slice.len() as f32 * note_line_h) + 20.0;
                let cont_bottom = (cursor_y - cont_card_h).max(footer_guard_y);
                let cont_drawn_h = cursor_y - cont_bottom;

                draw_filled_rect(
                    &mut current_stream,
                    MARGIN_X,
                    cont_bottom,
                    CONTENT_W,
                    cont_drawn_h,
                    (0.985, 0.986, 0.99),
                );
                draw_stroked_rect(
                    &mut current_stream,
                    MARGIN_X,
                    cont_bottom,
                    CONTENT_W,
                    cont_drawn_h,
                    (0.84, 0.85, 0.88),
                    0.75,
                );
                let cont_strip_y = cursor_y - card_header_h;
                draw_filled_rect(
                    &mut current_stream,
                    MARGIN_X,
                    cont_strip_y,
                    CONTENT_W,
                    card_header_h,
                    (0.93, 0.94, 0.96),
                );
                let cont_title = format!("#{}  |  {} (continued)", idx + 1, entry.item.folder);
                draw_text(
                    &mut current_stream,
                    "F2",
                    9.5,
                    MARGIN_X + card_pad,
                    cont_strip_y + 8.0,
                    (0.11, 0.12, 0.16),
                    &truncate_to_width(&sanitize_pdf_text(&cont_title, 96), 9.5, true, inner_w),
                );

                let mut cy = cont_strip_y - 16.0;
                for line in slice {
                    draw_text(
                        &mut current_stream,
                        "F1",
                        note_font_size,
                        MARGIN_X + card_pad,
                        cy,
                        note_color,
                        line,
                    );
                    cy -= note_line_h;
                }

                page_has_content = true;
                cursor_y = cont_bottom - 14.0;
            }
        }
    }

    if !current_stream.is_empty() || pages.is_empty() {
        pages.push(PageStream {
            content: current_stream,
            image_refs: current_refs,
        });
    }

    // Stamp crisp "Page X of Y" footer onto every page using exact Helvetica glyph width
    let total_pages = pages.len();
    for (p_idx, page) in pages.iter_mut().enumerate() {
        draw_text(
            &mut page.content,
            "F1",
            8.0,
            MARGIN_X,
            22.0,
            (0.48, 0.50, 0.56),
            "Slate -- 100% Offline Screenshot Studio",
        );
        let page_label = format!("Page {} of {}", p_idx + 1, total_pages);
        let right_x = PAGE_W - MARGIN_X - measure_helvetica_pt(&page_label, 8.0, false);
        draw_text(
            &mut page.content,
            "F1",
            8.0,
            right_x,
            22.0,
            (0.48, 0.50, 0.56),
            &page_label,
        );
    }

    assemble_pdf_bytes(&prepared_images, &pages)
}

fn assemble_pdf_bytes(
    images: &[PreparedImage],
    pages: &[PageStream],
) -> Result<Vec<u8>, String> {
    let first_page_pair_obj = 5 + images.len();
    let total_objects = 4 + images.len() + pages.len() * 2;
    let mut offsets: Vec<usize> = vec![0; total_objects + 1];

    let mut pdf: Vec<u8> = Vec::with_capacity(64 * 1024);
    pdf.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");

    // 1: Catalog
    offsets[1] = pdf.len();
    pdf.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");

    // 2: Pages tree
    let page_obj_ids: Vec<usize> = (0..pages.len())
        .map(|i| first_page_pair_obj + i * 2 + 1)
        .collect();
    let kids_str: String = page_obj_ids
        .iter()
        .map(|id| format!("{id} 0 R"))
        .collect::<Vec<_>>()
        .join(" ");

    offsets[2] = pdf.len();
    pdf.extend_from_slice(
        format!(
            "2 0 obj\n<< /Type /Pages /Kids [ {kids_str} ] /Count {} >>\nendobj\n",
            pages.len()
        )
        .as_bytes(),
    );

    // 3 & 4: Standard Type1 Fonts (WinAnsiEncoding)
    offsets[3] = pdf.len();
    pdf.extend_from_slice(
        b"3 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>\nendobj\n",
    );
    offsets[4] = pdf.len();
    pdf.extend_from_slice(
        b"4 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>\nendobj\n",
    );

    // 5..: FlateDecode RGB Image XObjects
    for img in images {
        offsets[img.pdf_obj_id] = pdf.len();
        let header = format!(
            "{} 0 obj\n<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode /Length {} >>\nstream\n",
            img.pdf_obj_id,
            img.width,
            img.height,
            img.zlib_rgb.len()
        );
        pdf.extend_from_slice(header.as_bytes());
        pdf.extend_from_slice(&img.zlib_rgb);
        pdf.extend_from_slice(b"\nendstream\nendobj\n");
    }

    // Content stream + Page dictionary pairs
    for (idx, page) in pages.iter().enumerate() {
        let content_obj_id = first_page_pair_obj + idx * 2;
        let page_obj_id = content_obj_id + 1;

        let compressed_stream = zlib_compress(page.content.as_bytes())?;
        offsets[content_obj_id] = pdf.len();
        pdf.extend_from_slice(
            format!(
                "{content_obj_id} 0 obj\n<< /Filter /FlateDecode /Length {} >>\nstream\n",
                compressed_stream.len()
            )
            .as_bytes(),
        );
        pdf.extend_from_slice(&compressed_stream);
        pdf.extend_from_slice(b"\nendstream\nendobj\n");

        let xobj_entries: String = page
            .image_refs
            .iter()
            .map(|(name, id)| format!("/{name} {id} 0 R"))
            .collect::<Vec<_>>()
            .join(" ");

        offsets[page_obj_id] = pdf.len();
        pdf.extend_from_slice(
            format!(
                "{page_obj_id} 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {PAGE_W:.2} {PAGE_H:.2}] /Resources << /Font << /F1 3 0 R /F2 4 0 R >> /XObject << {xobj_entries} >> >> /Contents {content_obj_id} 0 R >>\nendobj\n"
            )
            .as_bytes(),
        );
    }

    // Cross-reference table
    let xref_offset = pdf.len();
    pdf.extend_from_slice(format!("xref\n0 {}\n", total_objects + 1).as_bytes());
    pdf.extend_from_slice(b"0000000000 65535 f \n");
    for offset in offsets.iter().skip(1) {
        pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }

    // Trailer
    pdf.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n",
            total_objects + 1
        )
        .as_bytes(),
    );

    Ok(pdf)
}

fn compress_rgba_for_pdf(image: &RgbaImage) -> Result<(u32, u32, Vec<u8>), String> {
    let (w, h) = image.dimensions();
    if w == 0 || h == 0 {
        return Err("Cannot embed empty 0x0 screenshot in PDF".to_string());
    }
    let resized_storage;
    let source: &RgbaImage = if w > MAX_PDF_IMG_EDGE || h > MAX_PDF_IMG_EDGE {
        let scale = (MAX_PDF_IMG_EDGE as f32 / w as f32).min(MAX_PDF_IMG_EDGE as f32 / h as f32);
        let tw = ((w as f32 * scale).round() as u32).max(1);
        let th = ((h as f32 * scale).round() as u32).max(1);
        resized_storage = image::imageops::resize(image, tw, th, FilterType::Triangle);
        &resized_storage
    } else {
        image
    };

    let (sw, sh) = source.dimensions();
    let mut rgb = Vec::with_capacity((sw as usize) * (sh as usize) * 3);
    // Composite alpha over white so any transparent areas stay crisp on paper
    for px in source.as_raw().chunks_exact(4) {
        let a = px[3] as u32;
        if a == 255 {
            rgb.push(px[0]);
            rgb.push(px[1]);
            rgb.push(px[2]);
        } else {
            let inv = 255 - a;
            rgb.push(((px[0] as u32 * a + 255 * inv) / 255) as u8);
            rgb.push(((px[1] as u32 * a + 255 * inv) / 255) as u8);
            rgb.push(((px[2] as u32 * a + 255 * inv) / 255) as u8);
        }
    }

    let compressed = zlib_compress(&rgb)?;
    Ok((sw, sh, compressed))
}

fn zlib_compress(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
    encoder
        .write_all(bytes)
        .map_err(|e| format!("PDF stream compression write error: {e}"))?;
    encoder
        .finish()
        .map_err(|e| format!("PDF stream compression finish error: {e}"))
}

fn draw_filled_rect(
    out: &mut String,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    rgb: (f32, f32, f32),
) {
    let _ = writeln!(
        out,
        "q {:.3} {:.3} {:.3} rg {:.2} {:.2} {:.2} {:.2} re f Q",
        rgb.0, rgb.1, rgb.2, x, y, w, h
    );
}

fn draw_stroked_rect(
    out: &mut String,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    rgb: (f32, f32, f32),
    line_width: f32,
) {
    let _ = writeln!(
        out,
        "q {:.3} {:.3} {:.3} RG {:.2} w {:.2} {:.2} {:.2} {:.2} re S Q",
        rgb.0, rgb.1, rgb.2, line_width, x, y, w, h
    );
}

fn draw_text(
    out: &mut String,
    font: &str,
    size: f32,
    x: f32,
    y: f32,
    rgb: (f32, f32, f32),
    text: &str,
) {
    let escaped = escape_pdf_literal(text);
    let _ = writeln!(
        out,
        "BT /{font} {size:.1} Tf {:.3} {:.3} {:.3} rg 1 0 0 1 {x:.2} {y:.2} Tm ({escaped}) Tj ET",
        rgb.0, rgb.1, rgb.2
    );
}

fn escape_pdf_literal(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for ch in input.chars() {
        match ch {
            '\\' => out.push_str(r"\\"),
            '(' => out.push_str(r"\("),
            ')' => out.push_str(r"\)"),
            '\r' | '\n' | '\t' => out.push(' '),
            c if (0x20..=0x7E).contains(&(c as u32)) => out.push(c),
            _ => out.push('?'),
        }
    }
    out
}

/// Converts common Unicode typography and accented Latin characters into clean ASCII
/// equivalents compatible with built-in PDF Type1 Helvetica (zero missing-glyph boxes!).
pub fn sanitize_pdf_text(input: &str, max_chars: usize) -> String {
    let mut out = String::with_capacity(input.len().min(max_chars));
    let mut count = 0usize;
    for ch in input.chars() {
        if count >= max_chars {
            break;
        }
        match ch {
            '—' | '–' => {
                out.push_str(" - ");
                count += 3;
            }
            '·' | '•' => {
                out.push_str(" | ");
                count += 3;
            }
            '‘' | '’' => {
                out.push('\'');
                count += 1;
            }
            '“' | '”' => {
                out.push('"');
                count += 1;
            }
            '…' => {
                out.push_str("...");
                count += 3;
            }
            '₹' => {
                out.push_str("Rs.");
                count += 3;
            }
            '€' => {
                out.push_str("EUR ");
                count += 4;
            }
            '£' => {
                out.push_str("GBP ");
                count += 4;
            }
            '×' => {
                out.push('x');
                count += 1;
            }
            '→' => {
                out.push_str("->");
                count += 2;
            }
            '←' => {
                out.push_str("<-");
                count += 2;
            }
            '\n' => {
                out.push('\n');
                count += 1;
            }
            '\r' => {}
            '\t' => {
                out.push(' ');
                count += 1;
            }
            c if (0x20..=0x7E).contains(&(c as u32)) => {
                out.push(c);
                count += 1;
            }
            c => {
                if let Some(ascii) = transliterate_latin(c) {
                    out.push_str(ascii);
                    count += ascii.len();
                }
            }
        }
    }
    out.trim().to_string()
}

fn transliterate_latin(ch: char) -> Option<&'static str> {
    Some(match ch {
        'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' => "A",
        'Æ' => "AE",
        'Ç' => "C",
        'È' | 'É' | 'Ê' | 'Ë' => "E",
        'Ì' | 'Í' | 'Î' | 'Ï' => "I",
        'Ñ' => "N",
        'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' | 'Ø' => "O",
        'Ù' | 'Ú' | 'Û' | 'Ü' => "U",
        'Ý' => "Y",
        'ß' => "ss",
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => "a",
        'æ' => "ae",
        'ç' => "c",
        'è' | 'é' | 'ê' | 'ë' => "e",
        'ì' | 'í' | 'î' | 'ï' => "i",
        'ñ' => "n",
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' => "o",
        'ù' | 'ú' | 'û' | 'ü' => "u",
        'ý' | 'ÿ' => "y",
        '©' => "(c)",
        '®' => "(R)",
        '™' => "(TM)",
        '°' => " deg",
        _ => return None,
    })
}

fn wrap_pdf_lines_by_width(text: &str, font_size: f32, max_pt: f32) -> Vec<String> {
    let mut lines = Vec::new();
    let safe_max = max_pt.max(60.0);

    for para in text.split('\n') {
        let trimmed = para.trim();
        if trimmed.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut current = String::new();
        for word in trimmed.split_whitespace() {
            let candidate = if current.is_empty() {
                word.to_string()
            } else {
                format!("{current} {word}")
            };

            if measure_helvetica_pt(&candidate, font_size, false) <= safe_max {
                current = candidate;
            } else {
                if !current.is_empty() {
                    lines.push(std::mem::take(&mut current));
                }
                if measure_helvetica_pt(word, font_size, false) <= safe_max {
                    current.push_str(word);
                } else {
                    // Break oversized unspaced token (URL/hash/stack frame) by exact glyph width
                    let mut chunk = String::new();
                    for ch in word.chars() {
                        chunk.push(ch);
                        if measure_helvetica_pt(&chunk, font_size, false) > safe_max
                            && chunk.len() > 1
                        {
                            let overflow_ch = chunk.pop().unwrap();
                            lines.push(std::mem::take(&mut chunk));
                            chunk.push(overflow_ch);
                        }
                    }
                    if !chunk.is_empty() {
                        current = chunk;
                    }
                }
            }
        }
        if !current.is_empty() {
            lines.push(current);
        }
    }
    if lines.is_empty() {
        lines.push("No note added.".to_string());
    }
    lines
}

/// Formats epoch milliseconds as clean `YYYY-MM-DD HH:MM UTC` without pulling in `chrono`.
pub fn format_utc_timestamp(epoch_ms: u64) -> String {
    let secs = (epoch_ms / 1000) as i64;
    let days = secs.div_euclid(86_400);
    let secs_of_day = secs.rem_euclid(86_400);
    let hour = secs_of_day / 3600;
    let minute = (secs_of_day % 3600) / 60;

    // Howard Hinnant's civil-from-days algorithm (accurate for all Gregorian dates)
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };

    format!("{year:04}-{m:02}-{d:02} {hour:02}:{minute:02}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::CaptureMode;
    use image::Rgba;

    fn sample_entry(id: &str, note: &str, w: u32, h: u32) -> PdfCaptureEntry {
        PdfCaptureEntry {
            item: CaptureItem {
                id: id.to_string(),
                file_name: format!("{id}.png"),
                thumb_path: format!("thumb/{id}.png"),
                image_path: format!("image/{id}.png"),
                has_original: false,
                folder: "QA Round 2".to_string(),
                note: note.to_string(),
                tag: "bug".to_string(),
                width: w,
                height: h,
                mode: CaptureMode::Crop,
                has_blur: false,
                beautify_preset: String::new(),
                annotations_json: None,
                ocr_text: String::new(),
                created_at_ms: 1_765_000_000_000,
                expires_at_ms: None,
                updated_at_ms: 1_765_000_000_000,
                pixel_revision: 0,
            },
            image: RgbaImage::from_pixel(w, h, Rgba([28, 34, 48, 255])),
        }
    }

    #[test]
    fn generates_valid_single_and_multipage_pdf_structure() {
        use flate2::read::ZlibDecoder;
        use std::io::Read;

        let entries = vec![
            sample_entry("shot_1", "Checkout (GST ₹4,720) — Pay Now overlaps total", 800, 500),
            sample_entry("shot_2", "OTP screen stuck at 00:00", 800, 500),
            sample_entry("shot_3", "Footer clipped at 1280px \\ edge case", 800, 500),
        ];

        let pdf = build_qa_report_pdf("QA Round 2", "2026-12-09 10:00", &entries)
            .expect("build multi-page pdf");

        assert!(pdf.starts_with(b"%PDF-1.4\n"));
        assert!(pdf.ends_with(b"%%EOF\n"));

        // Verify startxref points directly to the `xref` table and EVERY object offset points to `<id> 0 obj`
        let startxref_pos = find_subslice(&pdf, b"startxref\n").expect("startxref marker");
        let after_startxref = String::from_utf8_lossy(&pdf[startxref_pos + 10..]);
        let xref_offset_str = after_startxref
            .lines()
            .next()
            .expect("xref offset line")
            .trim();
        let xref_offset: usize = xref_offset_str.parse().expect("numeric xref offset");
        assert!(pdf[xref_offset..].starts_with(b"xref\n"));

        let xref_block = String::from_utf8_lossy(&pdf[xref_offset..startxref_pos]);
        let mut obj_id = 0usize;
        for line in xref_block.lines().skip(2) {
            if line.starts_with("trailer") {
                break;
            }
            if obj_id >= 1 {
                let offset: usize = line[0..10].parse().expect("10-digit xref offset");
                let expected_prefix = format!("{obj_id} 0 obj\n");
                assert!(
                    pdf[offset..].starts_with(expected_prefix.as_bytes()),
                    "xref offset {offset} for obj {obj_id} did not point to {expected_prefix:?}"
                );
            }
            obj_id += 1;
        }
        assert!(obj_id >= 10, "expected catalog+pages+fonts+3 images+2 pages, got {obj_id}");

        // Verify every FlateDecode stream in the generated PDF decompresses cleanly
        let mut search_from = 0usize;
        let mut stream_count = 0usize;
        while let Some(rel) = find_subslice(&pdf[search_from..], b"stream\n") {
            let data_start = search_from + rel + b"stream\n".len();
            let end_rel = find_subslice(&pdf[data_start..], b"\nendstream")
                .expect("matching endstream");
            let compressed = &pdf[data_start..data_start + end_rel];
            let mut decoder = ZlibDecoder::new(compressed);
            let mut out = Vec::new();
            decoder
                .read_to_end(&mut out)
                .expect("every PDF FlateDecode stream must decompress cleanly");
            assert!(!out.is_empty());
            stream_count += 1;
            search_from = data_start + end_rel + b"\nendstream".len();
        }
        // 3 RGB images + >= 2 page content streams
        assert!(stream_count >= 5, "expected >= 5 compressed streams, got {stream_count}");
    }

    fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack.windows(needle.len()).position(|w| w == needle)
    }

    #[test]
    fn rejects_empty_entries_cleanly() {
        let err = build_qa_report_pdf("Empty", "2026-12-09", &[]).unwrap_err();
        assert!(err.contains("No screenshots"));
    }

    #[test]
    fn sanitizes_unicode_and_formats_utc_date() {
        assert_eq!(
            sanitize_pdf_text("Checkout — ₹4,720 · Pay → Done", 80),
            "Checkout  -  Rs.4,720  |  Pay -> Done"
        );
        assert_eq!(sanitize_pdf_text("Café résumé naïve", 80), "Cafe resume naive");
        // 2026-01-01 00:00:00 UTC = 1767225600000 ms
        assert_eq!(format_utc_timestamp(1_767_225_600_000), "2026-01-01 00:00");
    }

    #[test]
    fn rejects_zero_dimension_image_and_paginates_long_notes_without_dropping_lines() {
        use flate2::read::ZlibDecoder;
        use std::io::Read;

        let bad = vec![sample_entry("empty_img", "bad", 0, 0)];
        assert!(build_qa_report_pdf("Bad", "2026-12-09 10:00", &bad).is_err());

        // 55-line QA note with a distinctive final sentinel line + wide uppercase line
        let mut long_note = (1..=55)
            .map(|i| format!("Step {i:02}: Verify checkout GST rounding and receipt layout"))
            .collect::<Vec<_>>()
            .join("\n");
        long_note.push_str("\nFINAL_SENTINEL_LINE_56");

        let entries = vec![sample_entry("long_1", &long_note, 900, 900)];
        let pdf = build_qa_report_pdf("Long Note QA", "2026-12-09 10:00", &entries)
            .expect("build paginated long-note pdf");

        // Decompress all content streams and confirm the final line was NOT truncated!
        let mut search_from = 0usize;
        let mut combined_streams = String::new();
        while let Some(rel) = find_subslice(&pdf[search_from..], b"stream\n") {
            let data_start = search_from + rel + b"stream\n".len();
            let end_rel =
                find_subslice(&pdf[data_start..], b"\nendstream").expect("matching endstream");
            let compressed = &pdf[data_start..data_start + end_rel];
            let mut decoder = ZlibDecoder::new(compressed);
            let mut out = Vec::new();
            decoder.read_to_end(&mut out).expect("valid zlib stream");
            if let Ok(text) = String::from_utf8(out) {
                combined_streams.push_str(&text);
            }
            search_from = data_start + end_rel + b"\nendstream".len();
        }

        assert!(
            combined_streams.contains("FINAL_SENTINEL_LINE_56"),
            "long note must paginate cleanly instead of dropping trailing lines"
        );
        assert!(
            combined_streams.contains("Page 2 of"),
            "expected multi-page continuation for 56-line note"
        );

        // Verify exact width-based wrapping never exceeds card width even for all-uppercase 'W's
        let wide_lines = wrap_pdf_lines_by_width(&"W".repeat(120), 10.0, 490.0);
        assert!(wide_lines.len() >= 2);
        for line in &wide_lines {
            assert!(
                measure_helvetica_pt(line, 10.0, false) <= 490.5,
                "wrapped line exceeded card width: {}",
                line
            );
        }
    }

    #[test]
    fn flushes_text_only_continuation_page_before_next_entry_when_space_is_tight() {
        use flate2::read::ZlibDecoder;
        use std::io::Read;

        // Entry #1 has ~72 lines so ~33 lines sit on Page 1 and ~39 lines fill most of Page 2
        // (leaving < 200pt on Page 2, which is NOT enough for Entry #2's ~350pt card).
        let mut long_note = (1..=71)
            .map(|i| format!("QA check item {i:02}: Verify invoice GST total and settlement split"))
            .collect::<Vec<_>>()
            .join("\n");
        long_note.push_str("\nENTRY1_CONTINUATION_TAIL");

        let entries = vec![
            sample_entry("shot_long_1", &long_note, 800, 500),
            sample_entry("shot_next_2", "ENTRY2_FRESH_PAGE_SENTINEL", 800, 500),
        ];

        let pdf = build_qa_report_pdf("Multi Entry Continuation QA", "2026-12-09 10:00", &entries)
            .expect("build multi-entry continuation pdf");

        // Collect every text content stream (UTF-8 streams correspond to page streams in page order)
        let mut page_streams: Vec<String> = Vec::new();
        let mut search_from = 0usize;
        while let Some(rel) = find_subslice(&pdf[search_from..], b"stream\n") {
            let data_start = search_from + rel + b"stream\n".len();
            let end_rel =
                find_subslice(&pdf[data_start..], b"\nendstream").expect("matching endstream");
            let compressed = &pdf[data_start..data_start + end_rel];
            let mut decoder = ZlibDecoder::new(compressed);
            let mut out = Vec::new();
            decoder.read_to_end(&mut out).expect("valid zlib stream");
            if let Ok(text) = String::from_utf8(out) {
                if text.contains("Page ") && text.contains(" of ") {
                    page_streams.push(text);
                }
            }
            search_from = data_start + end_rel + b"\nendstream".len();
        }

        assert_eq!(
            page_streams.len(),
            3,
            "Entry #1 (Page 1 + Page 2 continuation) + Entry #2 (Page 3) should produce 3 clean pages"
        );
        assert!(page_streams[0].contains("/Im1 Do"), "Page 1 must contain Entry #1 image");
        assert!(
            page_streams[1].contains(r"\(continued\)")
                && page_streams[1].contains("ENTRY1_CONTINUATION_TAIL"),
            "Page 2 must contain Entry #1 continuation lines"
        );
        assert!(
            !page_streams[1].contains("/Im2 Do")
                && !page_streams[1].contains("ENTRY2_FRESH_PAGE_SENTINEL"),
            "Entry #2 must NOT be crammed onto Page 2 beneath a tall continuation card"
        );
        assert!(
            page_streams[2].contains("/Im2 Do")
                && page_streams[2].contains("ENTRY2_FRESH_PAGE_SENTINEL"),
            "Entry #2 must flow cleanly onto Page 3"
        );

        // Verify every drawn card rectangle across all pages has strictly positive height and stays above footer
        let footer_guard_y = MARGIN_BOTTOM + 16.0;
        for (p_idx, stream) in page_streams.iter().enumerate() {
            for line in stream.lines() {
                if line.ends_with(" re f Q") || line.ends_with(" re S Q") {
                    let tokens: Vec<&str> = line.split_whitespace().collect();
                    // Rectangle coords are the 4 numbers right before `re`
                    if let Some(re_pos) = tokens.iter().position(|&t| t == "re") {
                        assert!(re_pos >= 4);
                        let y: f32 = tokens[re_pos - 3].parse().expect("rect y");
                        let w: f32 = tokens[re_pos - 2].parse().expect("rect w");
                        let h: f32 = tokens[re_pos - 1].parse().expect("rect h");
                        assert!(w > 0.0 && h > 0.0, "Page {} had non-positive rect: {line}", p_idx + 1);
                        assert!(
                            y >= footer_guard_y - 1.0,
                            "Page {} rect collided with footer (y={y} < {footer_guard_y}): {line}",
                            p_idx + 1
                        );
                    }
                }
            }
        }

        // Also verify that when Entry #1 spills only 2 lines onto Page 2, a short Entry #2 fits
        // cleanly right underneath it on Page 2 without wasting a page or colliding with the footer.
        let mut short_spill_note = (1..=36)
            .map(|i| format!("Short spill step {i:02}: Confirm checkout flow"))
            .collect::<Vec<_>>()
            .join("\n");
        short_spill_note.push_str("\nSHORT_SPILL_TAIL");

        let compact_entries = vec![
            sample_entry("spill_1", &short_spill_note, 800, 500),
            sample_entry("spill_2", "FITS_UNDER_SHORT_CONTINUATION", 400, 200),
        ];
        let compact_pdf =
            build_qa_report_pdf("Short Spill Fit QA", "2026-12-09 10:00", &compact_entries)
                .expect("build compact continuation pdf");

        let mut compact_pages: Vec<String> = Vec::new();
        let mut pos = 0usize;
        while let Some(rel) = find_subslice(&compact_pdf[pos..], b"stream\n") {
            let start = pos + rel + b"stream\n".len();
            let end_rel = find_subslice(&compact_pdf[start..], b"\nendstream").expect("endstream");
            let mut dec = ZlibDecoder::new(&compact_pdf[start..start + end_rel]);
            let mut out = Vec::new();
            dec.read_to_end(&mut out).expect("valid zlib");
            if let Ok(text) = String::from_utf8(out) {
                if text.contains("Page ") && text.contains(" of ") {
                    compact_pages.push(text);
                }
            }
            pos = start + end_rel + b"\nendstream".len();
        }
        assert_eq!(compact_pages.len(), 2, "short continuation + Entry #2 should fit on Page 2");
        assert!(compact_pages[1].contains("SHORT_SPILL_TAIL"));
        assert!(compact_pages[1].contains("/Im2 Do"));
        assert!(compact_pages[1].contains("FITS_UNDER_SHORT_CONTINUATION"));

        // Multi-page (3-page) Entry #1 continuation (120 lines -> Page 1 + full Page 2 + ~35 lines Page 3)
        // followed by a long Entry #2 (70 lines) and compact Entry #3:
        // verifies multiple chained text-only continuation pages flush cleanly with zero overlaps or footer collisions.
        let mut mega_note_1 = (1..=119)
            .map(|i| format!("Mega entry 1 line {i:03}: Verify settlement ledger and PDF page breaks"))
            .collect::<Vec<_>>()
            .join("\n");
        mega_note_1.push_str("\nMEGA_ENTRY1_FINAL_LINE");

        let mut long_note_2 = (1..=69)
            .map(|i| format!("Mega entry 2 line {i:02}: Confirm follow-up continuation page breaks"))
            .collect::<Vec<_>>()
            .join("\n");
        long_note_2.push_str("\nMEGA_ENTRY2_FINAL_LINE");

        let chained_entries = vec![
            sample_entry("mega_1", &mega_note_1, 800, 500),
            sample_entry("mega_2", &long_note_2, 800, 500),
            sample_entry("mega_3", "MEGA_ENTRY3_SENTINEL", 800, 500),
        ];
        let chained_pdf =
            build_qa_report_pdf("Chained Multi-Page QA", "2026-12-09 10:00", &chained_entries)
                .expect("build chained multi-page pdf");

        let mut chained_pages: Vec<String> = Vec::new();
        let mut cpos = 0usize;
        while let Some(rel) = find_subslice(&chained_pdf[cpos..], b"stream\n") {
            let start = cpos + rel + b"stream\n".len();
            let end_rel =
                find_subslice(&chained_pdf[start..], b"\nendstream").expect("endstream");
            let mut dec = ZlibDecoder::new(&chained_pdf[start..start + end_rel]);
            let mut out = Vec::new();
            dec.read_to_end(&mut out).expect("valid zlib");
            if let Ok(text) = String::from_utf8(out) {
                if text.contains("Page ") && text.contains(" of ") {
                    chained_pages.push(text);
                }
            }
            cpos = start + end_rel + b"\nendstream".len();
        }
        assert_eq!(
            chained_pages.len(),
            6,
            "Entry #1 (3p) + Entry #2 (2p) + Entry #3 (1p) should produce 6 clean pages"
        );
        assert!(chained_pages[0].contains("/Im1 Do"));
        assert!(chained_pages[2].contains("MEGA_ENTRY1_FINAL_LINE"));
        assert!(!chained_pages[2].contains("/Im2 Do"));
        assert!(chained_pages[3].contains("/Im2 Do"));
        assert!(chained_pages[4].contains("MEGA_ENTRY2_FINAL_LINE"));
        assert!(!chained_pages[4].contains("/Im3 Do"));
        assert!(chained_pages[5].contains("/Im3 Do"));
        assert!(chained_pages[5].contains("MEGA_ENTRY3_SENTINEL"));

        for (p_idx, stream) in chained_pages.iter().enumerate() {
            for line in stream.lines() {
                if line.ends_with(" re f Q") || line.ends_with(" re S Q") {
                    let tokens: Vec<&str> = line.split_whitespace().collect();
                    if let Some(re_pos) = tokens.iter().position(|&t| t == "re") {
                        let y: f32 = tokens[re_pos - 3].parse().expect("rect y");
                        let w: f32 = tokens[re_pos - 2].parse().expect("rect w");
                        let h: f32 = tokens[re_pos - 1].parse().expect("rect h");
                        assert!(w > 0.0 && h > 0.0, "Chained Page {} bad rect: {line}", p_idx + 1);
                        assert!(
                            y >= footer_guard_y - 1.0,
                            "Chained Page {} rect collided with footer: {line}",
                            p_idx + 1
                        );
                    }
                }
            }
        }
    }
}
