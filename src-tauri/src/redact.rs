use std::sync::OnceLock;

use image::RgbaImage;
use regex::Regex;
use serde::Serialize;

use crate::ocr::{OcrExtraction, OcrLineBox, OcrWordBox};

/// Pixel-space rectangle detected as containing a secret or PII value.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RedactionRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub kind: String,
}

/// Summary returned by 1-click Auto-Blur so the UI can give crisp feedback without leaking secrets.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RedactionPlan {
    pub rects: Vec<RedactionRect>,
    pub matched_kinds: Vec<String>,
}

struct SecretPatterns {
    email: Regex,
    api_token: Regex,
    jwt: Regex,
    bearer_token: Regex,
    url_credentials: Regex,
    key_value_secret: Regex,
    card_candidate: Regex,
    phone_intl: Regex,
    phone_us: Regex,
    ssn: Regex,
    pan_in: Regex,
    aadhaar_in: Regex,
}

fn patterns() -> &'static SecretPatterns {
    static PATTERNS: OnceLock<SecretPatterns> = OnceLock::new();
    PATTERNS.get_or_init(|| SecretPatterns {
        email: Regex::new(r"(?i)\b[A-Z0-9._%+\-]+@[A-Z0-9.\-]+\.[A-Z]{2,}\b").unwrap(),
        api_token: Regex::new(
            r"\b(?:(?:sk|pk|rk)_(?:live|test|proj)_[A-Za-z0-9._\-]{4,}|sk-(?:proj|ant|svcacct|admin)-[A-Za-z0-9_\-]{10,}|sk-[A-Za-z0-9]{20,}|rzp_(?:live|test)_[A-Za-z0-9]{8,}|SG\.[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{10,}|(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{10,}|github_pat_[A-Za-z0-9_]{12,}|AKIA[0-9A-Z]{16}|AIza[0-9A-Za-z\-_]{18,}|xox[baprs]-[0-9A-Za-z\-]{10,}|glpat-[A-Za-z0-9_\-]{12,}|npm_[A-Za-z0-9]{16,})\b",
        )
        .unwrap(),
        jwt: Regex::new(r"\beyJ[A-Za-z0-9_\-]{6,}\.[A-Za-z0-9_\-]{6,}(?:\.[A-Za-z0-9_\-]*)?\b")
            .unwrap(),
        bearer_token: Regex::new(r"(?i)\bBearer\s+([A-Za-z0-9._\-~+/=]{8,})").unwrap(),
        url_credentials: Regex::new(
            r"(?i)\b(?:https?|postgres(?:ql)?|mysql|mongodb(?:\+srv)?|redis|amqp|ftp|sftp)://[^/\s:@]+:([^/\s@]{2,})@",
        )
        .unwrap(),
        key_value_secret: Regex::new(
            r#"(?i)\b(?:api[_\-\s]?key|secret[_\-\s]?key|access[_\-\s]?token|auth[_\-\s]?token|refresh[_\-\s]?token|client[_\-\s]?secret|private[_\-\s]?key|signing[_\-\s]?secret|webhook[_\-\s]?secret|password|passwd|pwd|passcode|otp|cvv)\s*["']?\s*[:=]\s*["']?([^\s,;'"}\]]{3,})"#,
        )
        .unwrap(),
        card_candidate: Regex::new(r"\b(?:\d[ \-]?){13,19}\b").unwrap(),
        phone_intl: Regex::new(r"(?:\+\d{1,3}[\s\-]?(?:\(?\d{2,5}\)?[\s\-]?){2,4}\d{2,5})").unwrap(),
        phone_us: Regex::new(r"(?:\(\d{3}\)\s*\d{3}[\-\s]\d{4}|\b\d{3}[\-]\d{3}[\-]\d{4}\b)")
            .unwrap(),
        ssn: Regex::new(r"\b\d{3}-\d{2}-\d{4}\b").unwrap(),
        pan_in: Regex::new(r"\b[A-Z]{5}\d{4}[A-Z]\b").unwrap(),
        aadhaar_in: Regex::new(r"\b\d{4}[\s\-]\d{4}[\s\-]\d{4}\b").unwrap(),
    })
}

/// Inspects OCR lines + word bounding boxes completely offline and returns merged pixel
/// rectangles covering detected emails, API keys, JWTs, passwords/tokens, payment cards (Luhn),
/// phone numbers, and government IDs.
pub fn detect_secret_rects(
    extraction: &OcrExtraction,
    img_width: u32,
    img_height: u32,
) -> RedactionPlan {
    if img_width == 0 || img_height == 0 || extraction.lines.is_empty() {
        return RedactionPlan {
            rects: Vec::new(),
            matched_kinds: Vec::new(),
        };
    }

    let mut raw_rects: Vec<RedactionRect> = Vec::new();

    for line in &extraction.lines {
        detect_secrets_in_line(line, img_width, img_height, &mut raw_rects);
    }

    // Collect matched kinds BEFORE merging so two overlapping secret kinds both remain reported.
    let mut kinds: Vec<String> = Vec::new();
    for r in &raw_rects {
        if !kinds.iter().any(|k| k == &r.kind) {
            kinds.push(r.kind.clone());
        }
    }

    let merged = merge_overlapping_rects(raw_rects);

    RedactionPlan {
        rects: merged,
        matched_kinds: kinds,
    }
}

fn detect_secrets_in_line(
    line: &OcrLineBox,
    img_w: u32,
    img_h: u32,
    out: &mut Vec<RedactionRect>,
) {
    if line.words.is_empty() {
        return;
    }

    // Reconstruct the line string from words while tracking exact UTF-8 byte spans per word
    // so multi-word matches (like "+91 98765 43210" or "4532 1488 0343 6467") map cleanly
    // back to the exact union of their OCR word bounding boxes.
    let mut joined = String::new();
    let mut word_spans: Vec<(usize, usize, &OcrWordBox)> = Vec::with_capacity(line.words.len());

    for (idx, word) in line.words.iter().enumerate() {
        if idx > 0 {
            joined.push(' ');
        }
        let start = joined.len();
        joined.push_str(&word.text);
        let end = joined.len();
        word_spans.push((start, end, word));
    }

    let pat = patterns();

    // 1. Emails
    for m in pat.email.find_iter(&joined) {
        if let Some(r) = span_to_rect(m.start(), m.end(), &word_spans, img_w, img_h, "email") {
            out.push(r);
        }
    }

    // 2. API keys & tokens (Stripe/OpenAI/GitHub/AWS/Google/Slack/GitLab/npm)
    for m in pat.api_token.find_iter(&joined) {
        if let Some(r) = span_to_rect(m.start(), m.end(), &word_spans, img_w, img_h, "api-key") {
            out.push(r);
        }
    }

    // 3. JWT tokens & HTTP Authorization Bearer tokens
    for m in pat.jwt.find_iter(&joined) {
        if let Some(r) = span_to_rect(m.start(), m.end(), &word_spans, img_w, img_h, "token") {
            out.push(r);
        }
    }
    for cap in pat.bearer_token.captures_iter(&joined) {
        if let Some(val) = cap.get(1) {
            if let Some(r) =
                span_to_rect(val.start(), val.end(), &word_spans, img_w, img_h, "token")
            {
                out.push(r);
            }
        }
    }

    // 3b. Embedded URL credentials (e.g. postgres://user:pass@host)
    for cap in pat.url_credentials.captures_iter(&joined) {
        if let Some(val) = cap.get(1) {
            if let Some(r) =
                span_to_rect(val.start(), val.end(), &word_spans, img_w, img_h, "secret")
            {
                out.push(r);
            }
        }
    }

    // 4. Explicit key=value / key: value / JSON "key": "value" secrets (blur only the value!)
    for cap in pat.key_value_secret.captures_iter(&joined) {
        if let Some(val) = cap.get(1) {
            if let Some(r) =
                span_to_rect(val.start(), val.end(), &word_spans, img_w, img_h, "secret")
            {
                out.push(r);
            }
        }
    }

    // 5. Two-column UI labels (e.g. "API Key    sk_live_..." or "Password    hunter2")
    detect_tabular_label_value(&line.words, img_w, img_h, out);

    // 6. Payment cards (strict Luhn check to avoid false positives on order numbers)
    for m in pat.card_candidate.find_iter(&joined) {
        if is_valid_luhn_card(m.as_str()) {
            if let Some(r) = span_to_rect(m.start(), m.end(), &word_spans, img_w, img_h, "card") {
                out.push(r);
            }
        }
    }

    // 7. Phone numbers (international + US formatted)
    for m in pat.phone_intl.find_iter(&joined) {
        let digit_count = m.as_str().bytes().filter(|b| b.is_ascii_digit()).count();
        if (10..=15).contains(&digit_count) {
            if let Some(r) = span_to_rect(m.start(), m.end(), &word_spans, img_w, img_h, "phone") {
                out.push(r);
            }
        }
    }
    for m in pat.phone_us.find_iter(&joined) {
        if let Some(r) = span_to_rect(m.start(), m.end(), &word_spans, img_w, img_h, "phone") {
            out.push(r);
        }
    }

    // 8. Sensitive government IDs (SSN / PAN / Aadhaar)
    for m in pat.ssn.find_iter(&joined) {
        if let Some(r) = span_to_rect(m.start(), m.end(), &word_spans, img_w, img_h, "id") {
            out.push(r);
        }
    }
    for m in pat.pan_in.find_iter(&joined) {
        if let Some(r) = span_to_rect(m.start(), m.end(), &word_spans, img_w, img_h, "id") {
            out.push(r);
        }
    }
    for m in pat.aadhaar_in.find_iter(&joined) {
        // Ensure this 12-digit match isn't a slice of a longer 16-digit card/account number.
        let before = joined[..m.start()].trim_end();
        let after = joined[m.end()..].trim_start();
        let part_of_longer_digits = before.ends_with(|c: char| c.is_ascii_digit())
            || after.starts_with(|c: char| c.is_ascii_digit());
        if !part_of_longer_digits {
            if let Some(r) = span_to_rect(m.start(), m.end(), &word_spans, img_w, img_h, "id") {
                out.push(r);
            }
        }
    }
}

/// Catches clean UI rows like `API Key     my-secret-value` or `Password     p@ss1234`
/// where a sensitive label is aligned in the left column and its value sits to the right
/// without an explicit `:` or `=`.
fn detect_tabular_label_value(
    words: &[OcrWordBox],
    img_w: u32,
    img_h: u32,
    out: &mut Vec<RedactionRect>,
) {
    if words.len() < 2 {
        return;
    }

    let mut i = 0;
    while i < words.len() {
        let lower = words[i]
            .text
            .trim_matches(|c: char| !c.is_alphanumeric())
            .to_ascii_lowercase()
            .replace(['_', '-'], "");

        let (matched_label, value_start) = if matches!(
            lower.as_str(),
            "password"
                | "passwd"
                | "secret"
                | "secretkey"
                | "token"
                | "accesstoken"
                | "authtoken"
                | "refreshtoken"
                | "clientsecret"
                | "privatekey"
                | "apikey"
                | "passcode"
                | "otp"
                | "cvv"
        ) {
            (true, i + 1)
        } else if i + 1 < words.len() {
            let next_lower = words[i + 1]
                .text
                .trim_matches(|c: char| !c.is_alphanumeric())
                .to_ascii_lowercase()
                .replace(['_', '-'], "");
            let pair = (lower.as_str(), next_lower.as_str());
            if matches!(
                pair,
                ("api", "key")
                    | ("secret", "key")
                    | ("access", "token")
                    | ("auth", "token")
                    | ("refresh", "token")
                    | ("client", "secret")
                    | ("private", "key")
                    | ("bearer", "token")
            ) {
                (true, i + 2)
            } else {
                (false, i + 1)
            }
        } else {
            (false, i + 1)
        };

        if matched_label && value_start < words.len() {
            let value_words = &words[value_start..];
            // Avoid blurring plain button/header labels like "Password Reset" or "API Key Docs"
            let first_val = value_words[0]
                .text
                .trim_matches(|c: char| !c.is_alphanumeric())
                .to_ascii_lowercase();
            let looks_like_ui_word = matches!(
                first_val.as_str(),
                "reset"
                    | "forgot"
                    | "change"
                    | "update"
                    | "docs"
                    | "documentation"
                    | "settings"
                    | "required"
                    | "optional"
                    | "manager"
                    | "policy"
                    | "rules"
            );
            if looks_like_ui_word {
                // Skip past this UI label pair and keep scanning the rest of the line!
                i = value_start + 1;
                continue;
            }
            if let Some(rect) = union_word_boxes(value_words, img_w, img_h, "secret") {
                out.push(rect);
            }
            break;
        }

        i += 1;
    }
}

fn span_to_rect(
    start: usize,
    end: usize,
    word_spans: &[(usize, usize, &OcrWordBox)],
    img_w: u32,
    img_h: u32,
    kind: &str,
) -> Option<RedactionRect> {
    let matching: Vec<OcrWordBox> = word_spans
        .iter()
        .filter(|(ws, we, _)| *ws < end && *we > start)
        .map(|(_, _, w)| (*w).clone())
        .collect();
    union_word_boxes(&matching, img_w, img_h, kind)
}

fn union_word_boxes(
    words: &[OcrWordBox],
    img_w: u32,
    img_h: u32,
    kind: &str,
) -> Option<RedactionRect> {
    if words.is_empty() {
        return None;
    }

    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;

    for w in words {
        min_x = min_x.min(w.x);
        min_y = min_y.min(w.y);
        max_x = max_x.max(w.x + w.width);
        max_y = max_y.max(w.y + w.height);
    }

    if !min_x.is_finite() || !min_y.is_finite() {
        return None;
    }

    // Slight padding ensures descenders & edge glyphs are fully scrubbed cleanly.
    let pad_x = 5.0_f32;
    let pad_y = 3.0_f32;
    let left = (min_x - pad_x).max(0.0).floor() as u32;
    let top = (min_y - pad_y).max(0.0).floor() as u32;
    let right = (max_x + pad_x).min(img_w as f32).ceil() as u32;
    let bottom = (max_y + pad_y).min(img_h as f32).ceil() as u32;

    let width = right.saturating_sub(left);
    let height = bottom.saturating_sub(top);
    if width < 2 || height < 2 {
        return None;
    }

    Some(RedactionRect {
        x: left,
        y: top,
        width,
        height,
        kind: kind.to_string(),
    })
}

fn merge_overlapping_rects(mut rects: Vec<RedactionRect>) -> Vec<RedactionRect> {
    if rects.len() <= 1 {
        return rects;
    }

    // Fixed-point transitive merge so bridging rects (A, B, C overlapping both A and B)
    // collapse into one clean rectangle regardless of detection order.
    let mut changed = true;
    while changed {
        changed = false;
        let mut next: Vec<RedactionRect> = Vec::with_capacity(rects.len());
        for rect in rects.drain(..) {
            if let Some(existing) = next.iter_mut().find(|m| rects_overlap_or_touch(m, &rect)) {
                let left = existing.x.min(rect.x);
                let top = existing.y.min(rect.y);
                let right = (existing.x + existing.width).max(rect.x + rect.width);
                let bottom = (existing.y + existing.height).max(rect.y + rect.height);
                existing.x = left;
                existing.y = top;
                existing.width = right.saturating_sub(left);
                existing.height = bottom.saturating_sub(top);
                changed = true;
            } else {
                next.push(rect);
            }
        }
        rects = next;
    }

    rects
}

fn rects_overlap_or_touch(a: &RedactionRect, b: &RedactionRect) -> bool {
    let ax2 = a.x.saturating_add(a.width);
    let ay2 = a.y.saturating_add(a.height);
    let bx2 = b.x.saturating_add(b.width);
    let by2 = b.y.saturating_add(b.height);
    a.x <= bx2.saturating_add(2)
        && ax2.saturating_add(2) >= b.x
        && a.y <= by2.saturating_add(2)
        && ay2.saturating_add(2) >= b.y
}

/// Validates a payment card digit sequence using the Luhn checksum algorithm.
pub fn is_valid_luhn_card(candidate: &str) -> bool {
    let digits: Vec<u32> = candidate
        .chars()
        .filter_map(|c| c.to_digit(10))
        .collect();
    if !(13..=19).contains(&digits.len()) {
        return false;
    }
    // Reject all-zero or trivially repeated strings like 0000 0000 0000 0000
    if digits.iter().all(|&d| d == digits[0]) {
        return false;
    }

    let mut sum = 0u32;
    let mut double = false;
    for &digit in digits.iter().rev() {
        let mut val = digit;
        if double {
            val *= 2;
            if val > 9 {
                val -= 9;
            }
        }
        sum += val;
        double = !double;
    }
    sum % 10 == 0
}

/// Irreversibly applies a real pixel-block mosaic redaction directly onto an `RgbaImage`
/// inside each detected `RedactionRect`.
pub fn apply_pixelate_rects(image: &mut RgbaImage, rects: &[RedactionRect], block_size: u32) {
    let img_w = image.width();
    let img_h = image.height();
    let step = block_size.max(6);

    for rect in rects {
        let x0 = rect.x.min(img_w);
        let y0 = rect.y.min(img_h);
        let x1 = rect.x.saturating_add(rect.width).min(img_w);
        let y1 = rect.y.saturating_add(rect.height).min(img_h);
        if x1 <= x0 || y1 <= y0 {
            continue;
        }

        let mut by = y0;
        while by < y1 {
            let bh = (by + step).min(y1);
            let mut bx = x0;
            while bx < x1 {
                let bw = (bx + step).min(x1);
                let mut r_sum = 0u64;
                let mut g_sum = 0u64;
                let mut b_sum = 0u64;
                let mut a_sum = 0u64;
                let mut count = 0u64;

                for py in by..bh {
                    for px in bx..bw {
                        let p = image.get_pixel(px, py).0;
                        r_sum += p[0] as u64;
                        g_sum += p[1] as u64;
                        b_sum += p[2] as u64;
                        a_sum += p[3] as u64;
                        count += 1;
                    }
                }

                if count > 0 {
                    let avg = image::Rgba([
                        (r_sum / count) as u8,
                        (g_sum / count) as u8,
                        (b_sum / count) as u8,
                        (a_sum / count) as u8,
                    ]);
                    for py in by..bh {
                        for px in bx..bw {
                            image.put_pixel(px, py, avg);
                        }
                    }
                }

                bx += step;
            }
            by += step;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn word(text: &str, x: f32, y: f32, width: f32) -> OcrWordBox {
        OcrWordBox {
            text: text.to_string(),
            x,
            y,
            width,
            height: 18.0,
        }
    }

    #[test]
    fn detects_emails_api_keys_cards_and_tabular_secrets_without_false_positives() {
        let extraction = OcrExtraction {
            full_text: String::new(),
            lines: vec![
                OcrLineBox {
                    text: "Customer rohan.qa@company.io".to_string(),
                    words: vec![
                        word("Customer", 10.0, 10.0, 60.0),
                        word("rohan.qa@company.io", 120.0, 10.0, 140.0),
                    ],
                },
                OcrLineBox {
                    text: "API Key sk_live_98xK41mZ99".to_string(),
                    words: vec![
                        word("API", 10.0, 40.0, 28.0),
                        word("Key", 42.0, 40.0, 28.0),
                        word("sk_live_98xK41mZ99", 120.0, 40.0, 150.0),
                    ],
                },
                OcrLineBox {
                    text: "Total ₹4,720.00 Order 12345678".to_string(),
                    words: vec![
                        word("Total", 10.0, 70.0, 40.0),
                        word("₹4,720.00", 60.0, 70.0, 70.0),
                        word("Order", 140.0, 70.0, 40.0),
                        word("12345678", 190.0, 70.0, 65.0),
                    ],
                },
                OcrLineBox {
                    text: "Card 4242 4242 4242 4242".to_string(),
                    words: vec![
                        word("Card", 10.0, 100.0, 36.0),
                        word("4242", 60.0, 100.0, 36.0),
                        word("4242", 100.0, 100.0, 36.0),
                        word("4242", 140.0, 100.0, 36.0),
                        word("4242", 180.0, 100.0, 36.0),
                    ],
                },
                OcrLineBox {
                    text: "Invalid 4242 4242 4242 4243".to_string(),
                    words: vec![
                        word("Invalid", 10.0, 125.0, 50.0),
                        word("4242", 65.0, 125.0, 36.0),
                        word("4242", 105.0, 125.0, 36.0),
                        word("4242", 145.0, 125.0, 36.0),
                        word("4243", 185.0, 125.0, 36.0),
                    ],
                },
                OcrLineBox {
                    text: "Password Reset".to_string(),
                    words: vec![
                        word("Password", 10.0, 150.0, 65.0),
                        word("Reset", 80.0, 150.0, 40.0),
                    ],
                },
            ],
        };

        let plan = detect_secret_rects(&extraction, 400, 200);
        // Should detect: email, api-key (merged with tabular secret), and valid Luhn card = 3 rects
        // Must NOT blur "Total ₹4,720.00 Order 12345678", invalid card "4242...4243", or "Password Reset"
        assert_eq!(plan.rects.len(), 3, "got rects: {:?}", plan.rects);
        assert!(plan.matched_kinds.iter().any(|k| k == "email"));
        assert!(plan.matched_kinds.iter().any(|k| k == "api-key"));
        assert!(plan.matched_kinds.iter().any(|k| k == "card"));
    }

    #[test]
    fn pixelate_rects_modifies_only_target_region() {
        let mut img = RgbaImage::new(40, 40);
        for y in 0..40 {
            for x in 0..40 {
                // Checkerboard inside [0..40, 0..40]
                let v = if (x + y) % 2 == 0 { 250 } else { 10 };
                img.put_pixel(x, y, Rgba([v, v, v, 255]));
            }
        }

        let rects = vec![RedactionRect {
            x: 10,
            y: 10,
            width: 12,
            height: 12,
            kind: "email".to_string(),
        }];

        apply_pixelate_rects(&mut img, &rects, 6);

        // Inside redacted region, checkerboard should now be averaged to ~130
        let inside = img.get_pixel(11, 11).0[0];
        assert!((120..=140).contains(&inside), "expected averaged pixel, got {inside}");
        // Outside redacted region must stay untouched
        assert_eq!(img.get_pixel(0, 0).0[0], 250);
        assert_eq!(img.get_pixel(1, 0).0[0], 10);
    }

    #[test]
    fn luhn_validation_rejects_invalid_and_all_zero_cards() {
        assert!(is_valid_luhn_card("4242 4242 4242 4242"));
        assert!(is_valid_luhn_card("4532 1488 0343 6464"));
        assert!(!is_valid_luhn_card("4242 4242 4242 4243"));
        assert!(!is_valid_luhn_card("0000 0000 0000 0000"));
        assert!(!is_valid_luhn_card("12345"));
    }

    #[test]
    fn detects_json_bearer_url_hyphenated_keys_and_post_ui_word_secrets() {
        let extraction = OcrExtraction {
            full_text: String::new(),
            lines: vec![
                // Quoted JSON key-value secret
                OcrLineBox {
                    text: r#""api_key": "prod_secret_8842""#.to_string(),
                    words: vec![
                        word(r#""api_key":"#, 10.0, 10.0, 75.0),
                        word(r#""prod_secret_8842""#, 95.0, 10.0, 140.0),
                    ],
                },
                // HTTP Authorization Bearer opaque token
                OcrLineBox {
                    text: "Authorization: Bearer tok_opaque_session_9941".to_string(),
                    words: vec![
                        word("Authorization:", 10.0, 40.0, 90.0),
                        word("Bearer", 105.0, 40.0, 48.0),
                        word("tok_opaque_session_9941", 160.0, 40.0, 180.0),
                    ],
                },
                // Database connection URL password
                OcrLineBox {
                    text: "postgres://admin:SuperSecret123@db.internal:5432/app".to_string(),
                    words: vec![word(
                        "postgres://admin:SuperSecret123@db.internal:5432/app",
                        10.0,
                        70.0,
                        320.0,
                    )],
                },
                // Modern OpenAI / Anthropic / Razorpay keys
                OcrLineBox {
                    text: "sk-proj-abc1234567890XYZ9876 rzp_live_1234567890ab".to_string(),
                    words: vec![
                        word("sk-proj-abc1234567890XYZ9876", 10.0, 100.0, 180.0),
                        word("rzp_live_1234567890ab", 210.0, 100.0, 150.0),
                    ],
                },
                // UI label ("Password Reset") followed on SAME line by real tabular secret
                OcrLineBox {
                    text: "Password Reset Secret myTopSecret99".to_string(),
                    words: vec![
                        word("Password", 10.0, 130.0, 60.0),
                        word("Reset", 75.0, 130.0, 40.0),
                        word("Secret", 150.0, 130.0, 45.0),
                        word("myTopSecret99", 210.0, 130.0, 110.0),
                    ],
                },
            ],
        };

        let plan = detect_secret_rects(&extraction, 420, 180);
        // Must detect all 6 distinct secret regions:
        // 1) JSON api_key value, 2) Bearer token, 3) DB URL, 4) sk-proj, 5) rzp_live, 6) myTopSecret99
        assert_eq!(plan.rects.len(), 6, "got rects: {:?}", plan.rects);
        assert!(plan.matched_kinds.iter().any(|k| k == "secret"));
        assert!(plan.matched_kinds.iter().any(|k| k == "token"));
        assert!(plan.matched_kinds.iter().any(|k| k == "api-key"));
    }

    #[test]
    fn merge_overlapping_rects_is_transitive() {
        let rects = vec![
            RedactionRect { x: 10, y: 10, width: 20, height: 15, kind: "a".into() },
            RedactionRect { x: 50, y: 10, width: 20, height: 15, kind: "b".into() },
            // Bridges [10..30] and [50..70]
            RedactionRect { x: 28, y: 10, width: 24, height: 15, kind: "c".into() },
        ];
        let merged = merge_overlapping_rects(rects);
        assert_eq!(merged.len(), 1, "bridging rects must collapse into 1: {:?}", merged);
        assert_eq!(merged[0].x, 10);
        assert_eq!(merged[0].width, 60);
    }
}
