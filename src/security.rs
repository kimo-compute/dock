//! Shared path-component security rules.
//!
//! Every request path is percent-decoded and split on `/`, then each
//! component passes through [`validate_component`] before any filesystem
//! call. These rules are platform-independent: Windows reserved device
//! names, backslashes, and NUL bytes are rejected everywhere so the
//! behavior is identical on every OS.

use crate::error::RequestError;

/// Rejects a component that must never reach the filesystem layer.
///
/// Rules (all platforms):
/// * empty (this covers `//`, trailing `/` interior doubles)
/// * `.` or `..`
/// * contains a NUL byte (`%00` decoded)
/// * contains a backslash (`%5C` decoded) — Windows separator injection
/// * contains a drive/UNC prefix (`C:`) or Windows reserved device name
///   (`CON`, `PRN`, `AUX`, `NUL`, `COM1`-`COM9`, `LPT1`-`LPT9`)
/// * starts with a space or ends with a dot/space (Windows rules, applied
///   uniformly for consistency)
pub fn validate_component(component: &str) -> Result<(), RequestError> {
    if component.is_empty() {
        // Empty components are skipped by the walker; a standalone empty
        // component (path "//") never reaches this function. Defensive.
        return Err(RequestError::InvalidPath);
    }
    if component == "." || component == ".." {
        return Err(RequestError::Traversal);
    }
    if component.contains('\0') {
        return Err(RequestError::InvalidPath);
    }
    if component.contains('\\') {
        // URL paths use '/' exclusively; a decoded backslash is a
        // Windows-separator injection attempt (also catches UNC `\\server`).
        return Err(RequestError::InvalidPath);
    }
    if is_windows_device_name(component) {
        return Err(RequestError::InvalidPath);
    }
    if component.starts_with(' ') || component.ends_with('.') || component.ends_with(' ') {
        // Windows forbids these trailing/leading characters; we reject
        // them uniformly so all platforms behave identically.
        return Err(RequestError::InvalidPath);
    }
    if is_drive_prefix(component) {
        return Err(RequestError::InvalidPath);
    }
    Ok(())
}

/// `C:` / `c:` anywhere at position 1 (covers `C:`, `C:foo`, `D:\x`).
fn is_drive_prefix(component: &str) -> bool {
    let bytes = component.as_bytes();
    if bytes.len() < 2 {
        return false;
    }
    let b0 = bytes[0];
    let is_alpha = b0.is_ascii_alphabetic();
    is_alpha && bytes[1] == b':'
}

/// Windows reserved device names, with or without an extension
/// (`NUL`, `NUL.txt`, `com1.dat`, ...).
fn is_windows_device_name(component: &str) -> bool {
    // Strip one extension if present (device names may carry one).
    let stem = match component.find('.') {
        Some(pos) if pos > 0 => &component[..pos],
        _ => component,
    };
    if stem.len() != 3 && stem.len() != 4 {
        return false;
    }
    let upper: String = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Percent-decodes a raw request path (the part after the host, before `?`).
///
/// Decoding failures (bad `%xx` escapes) are invalid paths. The result is
/// used *only* to obtain path components; it is never used as a filename
/// string passed to the OS directly (the walker opens components one at a
/// time via openat).
pub fn decode_path(raw: &str) -> Result<String, RequestError> {
    percent_encoding::percent_decode_str(raw)
        .decode_utf8()
        .map(|s| s.into_owned())
        .map_err(|_| RequestError::InvalidPath)
}

/// Splits a decoded path into validated components.
///
/// Leading `/`, trailing `/`, and interior `//` are tolerated (collapsed);
/// `.`,`..`, and other forbidden components are rejected. The returned
/// components are the *only* thing the filesystem layer ever sees.
pub fn split_components(decoded: &str) -> Result<Vec<String>, RequestError> {
    let mut components = Vec::new();
    for raw_component in decoded.split('/') {
        if raw_component.is_empty() {
            continue; // collapse `//`, tolerate leading/trailing `/`
        }
        validate_component(raw_component)?;
        components.push(raw_component.to_owned());
    }
    Ok(components)
}

/// Escapes text for safe inclusion in HTML text and attribute context.
///
/// Covers `&`, `<`, `>`, `"`, `'` — the five characters that matter for
/// text and double/single-quoted attribute values.
pub fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_dot_components() {
        assert!(matches!(
            validate_component("."),
            Err(RequestError::Traversal)
        ));
        assert!(matches!(
            validate_component(".."),
            Err(RequestError::Traversal)
        ));
    }

    #[test]
    fn rejects_windows_devices() {
        for name in [
            "CON", "con", "NUL", "nul.txt", "COM1", "com7.dat", "AUX", "LPT3",
        ] {
            assert!(
                is_windows_device_name(name),
                "{name} should be a device name"
            );
        }
        assert!(!is_windows_device_name("controller"));
        assert!(!is_windows_device_name("nulls"));
    }

    #[test]
    fn rejects_drive_prefixes() {
        assert!(matches!(
            validate_component("C:"),
            Err(RequestError::InvalidPath)
        ));
        assert!(matches!(
            validate_component("c:whatever"),
            Err(RequestError::InvalidPath)
        ));
        assert!(validate_component("a").is_ok());
    }

    #[test]
    fn rejects_backslash_and_nul() {
        assert!(matches!(
            validate_component("a\\b"),
            Err(RequestError::InvalidPath)
        ));
        assert!(matches!(
            validate_component("a\0b"),
            Err(RequestError::InvalidPath)
        ));
    }

    #[test]
    fn decode_rejects_bad_utf8() {
        // %FF is not valid UTF-8 alone
        let r = decode_path("/%FF");
        assert!(matches!(r, Err(RequestError::InvalidPath)));
    }

    #[test]
    fn decode_handles_unicode_and_spaces() {
        let d = decode_path("/%E6%96%87%E4%BB%B6%20name.txt").unwrap();
        assert_eq!(d, "/文件 name.txt");
    }

    #[test]
    fn split_collapses_slashes() {
        let c = split_components("/a//b/").unwrap();
        assert_eq!(c.len(), 2);
        assert_eq!(c[0], "a");
        assert_eq!(c[1], "b");
    }

    #[test]
    fn split_rejects_traversal() {
        assert!(split_components("/a/../b").is_err());
        assert!(split_components("/../etc/passwd").is_err());
    }

    #[test]
    fn escape_html_entities() {
        assert_eq!(escape_html("a<b>&\"c'"), "a&lt;b&gt;&amp;&quot;c&#39;");
        assert_eq!(escape_html("文件名"), "文件名");
    }

    #[test]
    fn traversal_vectors() {
        // A representative set of the OWASP-style path traversal vectors.
        let vectors = [
            "..",
            "../",
            "../../etc/passwd",
            "..%2F..%2Fetc%2Fpasswd",
            "%2e%2e%2f%2e%2e%2fetc%2fpasswd",
            "%2e%2e/",
        ];
        for v in vectors {
            let decoded = decode_path(v).unwrap_or_default();
            assert!(
                split_components(&decoded).is_err(),
                "vector {v} must be rejected"
            );
        }
    }
}
