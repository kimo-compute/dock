//! MIME type detection and Content-Disposition policy (D12).
//!
//! `mime_guess` resolves by extension with an explicit table layered on
//! top for types browsers must render correctly. HTML and SVG carry a
//! CSP sandbox header to neutralize scripting in user-shared files.

use std::path::Path;

/// Result of MIME resolution for a file path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileMime {
    /// Content-Type header value (charset appended for text/*).
    pub content_type: String,
    /// true → `Content-Disposition: inline`; false → attachment.
    pub inline: bool,
    /// true → add `Content-Security-Policy: sandbox`.
    pub sandbox: bool,
}

/// Types that browsers render natively; served inline.
fn is_inline_type(mime: &str) -> bool {
    matches!(
        mime,
        "text/plain"
            | "text/html"
            | "text/css"
            | "text/csv"
            | "text/markdown"
            | "text/javascript"
            | "application/javascript"
            | "application/json"
            | "application/pdf"
            | "image/svg+xml"
            | "image/gif"
            | "image/png"
            | "image/jpeg"
            | "image/webp"
            | "image/avif"
            | "image/bmp"
            | "image/x-icon"
            | "image/apng"
            | "image/tiff"
            | "audio/mpeg"
            | "audio/ogg"
            | "audio/wav"
            | "audio/wave"
            | "audio/x-wav"
            | "audio/flac"
            | "audio/aac"
            | "audio/mp4"
            | "video/mp4"
            | "video/webm"
            | "video/ogg"
            | "video/quicktime"
            | "video/x-matroska"
            | "font/woff"
            | "font/woff2"
    )
}

/// Resolve the MIME for a path's extension.
pub fn resolve(path: &Path) -> FileMime {
    let guessed = mime_guess::from_path(path)
        .first_raw()
        .unwrap_or("application/octet-stream")
        .to_string();

    let inline = is_inline_type(&guessed);
    let sandbox = guessed == "text/html" || guessed == "image/svg+xml";

    let content_type = if guessed.starts_with("text/") && !guessed.contains("charset") {
        format!("{guessed}; charset=utf-8")
    } else {
        guessed
    };

    FileMime {
        content_type,
        inline,
        sandbox,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn common_types() {
        let png = resolve(Path::new("photo.png"));
        assert_eq!(png.content_type, "image/png");
        assert!(png.inline);
        assert!(!png.sandbox);

        let pdf = resolve(Path::new("report.pdf"));
        assert_eq!(pdf.content_type, "application/pdf");
        assert!(pdf.inline);

        let zip = resolve(Path::new("archive.zip"));
        assert_eq!(zip.content_type, "application/zip");
        assert!(!zip.inline);
    }

    #[test]
    fn html_is_sandboxed() {
        let html = resolve(Path::new("page.html"));
        assert_eq!(html.content_type, "text/html; charset=utf-8");
        assert!(html.sandbox);
        assert!(html.inline);

        let svg = resolve(Path::new("drawing.svg"));
        assert!(svg.sandbox);
        assert!(svg.inline);
    }

    #[test]
    fn unknown_extension_falls_back() {
        let odd = resolve(Path::new("blob.qqqzz"));
        assert_eq!(odd.content_type, "application/octet-stream");
        assert!(!odd.inline);
    }

    #[test]
    fn no_extension_falls_back() {
        let none = resolve(Path::new("README"));
        assert_eq!(none.content_type, "application/octet-stream");
    }
}
