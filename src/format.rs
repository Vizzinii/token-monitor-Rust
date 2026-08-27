//! Shared display formatting and the quiet palette for TUI / GUI / charts.

use eframe::egui;

/// Error accent (status dot, error text).
pub const ERROR_RED: egui::Color32 = egui::Color32::from_rgb(224, 67, 67);
const ACCENT_DARK: egui::Color32 = egui::Color32::from_rgb(129, 199, 132);
const ACCENT_LIGHT: egui::Color32 = egui::Color32::from_rgb(46, 125, 50);

/// The single accent green (money, highlights) that reads on both themes.
pub fn accent(dark: bool) -> egui::Color32 {
    if dark {
        ACCENT_DARK
    } else {
        ACCENT_LIGHT
    }
}

/// Hairline separators (~10% ink), subtle enough to structure without boxing.
pub fn hairline(dark: bool) -> egui::Color32 {
    if dark {
        egui::Color32::from_rgba_premultiplied(230, 230, 230, 28)
    } else {
        egui::Color32::from_rgba_premultiplied(40, 40, 40, 36)
    }
}

/// Hover wash for table rows, quieter than the hairline.
pub fn hover_wash(dark: bool) -> egui::Color32 {
    if dark {
        egui::Color32::from_rgba_premultiplied(255, 255, 255, 12)
    } else {
        egui::Color32::from_rgba_premultiplied(0, 0, 0, 14)
    }
}

/// Thousands-separated token count, e.g. `49,339,887`.
pub fn fmt_tokens(n: i64) -> String {
    let sign = if n < 0 { "-" } else { "" };
    let digits = n.abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    format!("{sign}{out}")
}

/// Human age of an ISO timestamp against `now_ms`: "5s ago" / "42m ago" /
/// "3h ago" / "7d ago" / "?" when the timestamp cannot be parsed.
pub fn age_str(updated_at: &str, now_ms: i64) -> String {
    let Some(ms) = chrono::DateTime::parse_from_rfc3339(updated_at)
        .ok()
        .map(|dt| dt.timestamp_millis())
    else {
        return "?".to_string();
    };
    let secs = (now_ms - ms).max(0) / 1000;
    if secs < 60 {
        format!("{secs}s ago")
    } else if secs < 3600 {
        format!("{}m ago", secs / 60)
    } else if secs < 86400 {
        format!("{}h ago", secs / 3600)
    } else {
        format!("{}d ago", secs / 86400)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_formatting_uses_thousands_separators() {
        assert_eq!(fmt_tokens(0), "0");
        assert_eq!(fmt_tokens(999), "999");
        assert_eq!(fmt_tokens(1_000), "1,000");
        assert_eq!(fmt_tokens(49_339_887), "49,339,887");
        assert_eq!(fmt_tokens(-12_345), "-12,345");
    }

    #[test]
    fn age_uses_largest_unit() {
        // 09:59 -> 10:01 (1_787_652_060_000) is two minutes.
        assert_eq!(age_str("2026-08-25T09:59:00.000Z", 1_787_652_060_000), "2m ago");
        assert_eq!(age_str("2026-08-25T08:00:00.000Z", 1_787_652_000_000), "2h ago");
        assert_eq!(age_str("2026-08-20T09:00:00.000Z", 1_787_652_000_000), "5d ago");
        assert_eq!(age_str("not-a-date", 1_787_652_000_000), "?");
    }
}