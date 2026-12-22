//! RFC 6266 Content-Disposition filename parameters.
//!
//! Builds `filename="<quoted ASCII>"` plus `filename*=UTF-8''<pct-encoded>`
//! when the name is non-ASCII or contains characters unsafe inside a
//! quoted string. The ASCII fallback uses a percent-decoded, sanitized
//! form so old clients still see a usable name.

/// Percent-encode set for the `filename*` (RFC 5987) value: attribute
/// chars must be encoded; safe chars are ALPHA / DIGIT / `!#$&+-.^_`|~`.
fn is_attr_char(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'!' | b'#' | b'$' | b'&' | b'+' | b'-' | b'.' | b'^' | b'_' | b'|' | b'~'
        )
}

/// Build the Content-Disposition header value for a download.
///
/// `disposition` is `inline` or `attachment`; `filename` is the decoded
/// UTF-8 name. Falls back to `lanserve-download` if the name is empty.
pub fn content_disposition(disposition: &str, filename: &str) -> String {
    let name = if filename.is_empty() {
        "lanserve-download"
    } else {
        filename
    };

    // ASCII fallback: printable ASCII with `"` and `\` replaced by `_`,
    // truncated so old clients see a usable name.
    let ascii_fallback: String = name
        .chars()
        .map(|c| if c == '"' || c == '\\' { '_' } else { c })
        .filter(|c| c.is_ascii() && !c.is_control())
        .take(120)
        .collect();
    let ascii_fallback = if ascii_fallback.is_empty() {
        "lanserve-download".to_string()
    } else {
        ascii_fallback
    };

    let needs_extended = name
        .chars()
        .any(|c| !c.is_ascii() || c.is_control() || matches!(c, '"' | '\\' | '\n' | '\r'));

    if needs_extended {
        let mut encoded = String::with_capacity(name.len());
        for b in name.bytes() {
            if is_attr_char(b) {
                encoded.push(b as char);
            } else {
                encoded.push_str(&format!("%{b:02X}"));
            }
        }
        format!("{disposition}; filename=\"{ascii_fallback}\"; filename*=UTF-8''{encoded}")
    } else {
        format!("{disposition}; filename=\"{ascii_fallback}\"")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_ascii() {
        assert_eq!(
            content_disposition("attachment", "report.pdf"),
            "attachment; filename=\"report.pdf\""
        );
    }

    #[test]
    fn unicode_uses_extended() {
        let cd = content_disposition("attachment", "年度报告.pdf");
        assert!(cd.contains("filename*=UTF-8''"));
        assert!(cd.contains("%E5%B9%B4"));
    }

    #[test]
    fn quotes_escaped() {
        let name = "a\"b.txt".to_string();
        let cd = content_disposition("attachment", &name);
        // The quoted-string must not contain a raw inner quote; the
        // extended (RFC 5987) form carries the exact name percent-encoded.
        assert!(cd.contains("attachment; filename=\"a_b.txt\""));
        assert!(cd.contains("filename*=UTF-8''a%22b.txt"));
    }

    #[test]
    fn empty_name_falls_back() {
        assert_eq!(
            content_disposition("attachment", ""),
            "attachment; filename=\"lanserve-download\""
        );
    }
}
