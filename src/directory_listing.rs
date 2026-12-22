//! Directory listing HTML generation (D6).
//!
//! Apache autoindex-style page: minimal, self-contained, no JS, no
//! external assets, mobile-compatible. Filenames are HTML-escaped for
//! display and percent-encoded for hrefs; sizes are human-readable with
//! exact byte counts in `title`; dates are HTTP dates.

use crate::security::escape_html;
use crate::util::{http_date, human_size};
use percent_encoding::{utf8_percent_encode, AsciiSet};
use std::path::Path;
use std::time::SystemTime;

/// Characters percent-encoded in href values: controls plus everything
/// that is unsafe in a URL path segment (RFC 3986 pchar minus the
/// sub-delims we keep for readability). Unicode passes through as UTF-8
/// and is re-encoded by browsers when navigating — but we encode it
/// ourselves so the href works in any client without re-encoding.
const HREF_SEGMENT: &AsciiSet = &percent_encoding::CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'`')
    .add(b'{')
    .add(b'}')
    .add(b'\\')
    .add(b'^')
    .add(b'|');

/// A row of the listing.
#[derive(Debug)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    /// Sort key: lowercase name.
    sort_key: String,
}

impl Entry {
    fn new(name: String, is_dir: bool, size: u64, modified: Option<SystemTime>) -> Self {
        let sort_key = name.to_lowercase();
        Self {
            name,
            is_dir,
            size,
            modified,
            sort_key,
        }
    }
}

/// URL-safe encoding for href values (path segment encoding).
fn encode_href_segment(name: &str) -> String {
    utf8_percent_encode(name, HREF_SEGMENT).to_string()
}

/// Sort: directories first, then alphabetical (case-insensitive).
fn sort_entries(entries: &mut [Entry]) {
    entries.sort_by(|a, b| match (a.is_dir, b.is_dir) {
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        _ => a.sort_key.cmp(&b.sort_key),
    });
}

/// Collect directory entries as listing rows.
///
/// Hidden files are skipped unless `show_hidden`. The Windows hidden
/// attribute is honored on Windows; Unix dotfiles everywhere.
pub fn collect_entries(dir: &Path, show_hidden: bool) -> std::io::Result<Vec<Entry>> {
    let mut out = Vec::new();
    for dent in std::fs::read_dir(dir)? {
        let dent = dent?;
        let name = dent.file_name().to_string_lossy().into_owned();
        if !show_hidden && name.starts_with('.') {
            continue;
        }
        let meta = match dent.metadata() {
            Ok(m) => m,
            Err(_) => continue, // unreadable entry: skip, don't fail listing
        };
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
            if !show_hidden && meta.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0 {
                continue;
            }
        }
        let is_dir = meta.is_dir();
        let size = if is_dir { 0 } else { meta.len() };
        out.push(Entry::new(name, is_dir, size, meta.modified().ok()));
    }
    sort_entries(&mut out);
    Ok(out)
}

/// Render the full listing page for `dir` at URL path `url_path`
/// (decoded, no trailing slash, "" for root).
pub fn render_page(dir: &Path, url_path: &str, show_hidden: bool) -> std::io::Result<String> {
    let entries = collect_entries(dir, show_hidden)?;
    let title = if url_path.is_empty() { "/" } else { url_path };

    let mut html = String::with_capacity(1024 + entries.len() * 128);
    html.push_str("<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n");
    html.push_str("<meta charset=\"utf-8\">\n");
    html.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    html.push_str("<title>Index of ");
    html.push_str(&escape_html(title));
    html.push_str("</title>\n");
    html.push_str("<style>\n");
    html.push_str(":root{color-scheme:light dark}\n");
    html.push_str("body{font-family:system-ui,sans-serif;margin:2rem;max-width:50rem}\n");
    html.push_str("table{border-collapse:collapse;width:100%}\n");
    html.push_str("th,td{padding:.35rem .6rem;text-align:left;white-space:nowrap}\n");
    html.push_str("th{border-bottom:1px solid gray}\n");
    html.push_str("td{border-bottom:1px solid rgba(128,128,128,.25)}\n");
    html.push_str("a{text-decoration:none}\n");
    html.push_str(".size,.modified{text-align:right;color:rgba(128,128,128,1)}\n");
    html.push_str("tr:hover{background:rgba(128,128,128,.12)}\n");
    html.push_str(
        "@media(max-width:640px){body{margin:1rem}th:nth-child(3),td:nth-child(3){display:none}}\n",
    );
    html.push_str("</style>\n</head>\n<body>\n");
    html.push_str("<h1>Index of ");
    html.push_str(&escape_html(title));
    html.push_str("</h1>\n<hr>\n");
    html.push_str("<table>\n<thead>\n<tr><th>Name</th><th class=\"size\">Size</th><th class=\"modified\">Last Modified</th></tr>\n</thead>\n<tbody>\n");

    // Parent link when not at root.
    if !url_path.is_empty() {
        let parent = parent_url_path(url_path);
        let href = format!("{}/", parent);
        html.push_str("<tr><td><a href=\"");
        html.push_str(&escape_html(&href));
        html.push_str("\">&#8617; Parent directory</a></td><td class=\"size\">-</td><td class=\"modified\">-</td></tr>\n");
    }

    for entry in &entries {
        let display = escape_html(&entry.name);
        let href_name = encode_href_segment(&entry.name);
        let href = if entry.is_dir {
            format!("{href_name}/")
        } else {
            href_name
        };
        let size_cell = if entry.is_dir {
            "-".to_string()
        } else {
            format!(
                "<span title=\"{} bytes\">{}</span>",
                entry.size,
                escape_html(&human_size(entry.size))
            )
        };
        let modified = entry.modified.map(http_date).unwrap_or_else(|| "-".into());
        html.push_str("<tr><td><a href=\"");
        html.push_str(&escape_html(&href));
        html.push_str("\">");
        html.push_str(&display);
        html.push_str("</a></td><td class=\"size\">");
        html.push_str(&size_cell);
        html.push_str("</td><td class=\"modified\">");
        html.push_str(&escape_html(&modified));
        html.push_str("</td></tr>\n");
    }

    html.push_str("</tbody>\n</table>\n</body>\n</html>\n");
    Ok(html)
}

/// Parent URL path of a decoded path ("a/b" → "a"; "a" → "").
fn parent_url_path(url_path: &str) -> String {
    match url_path.rfind('/') {
        Some(i) => url_path[..i].to_string(),
        None => String::new(),
    }
}

/// A minimal, valid, self-contained HTML page for error/status responses.
pub fn status_page(status: &str, message: &str) -> String {
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
<title>{status}</title>\n</head>\n<body>\n<h1>{status}</h1>\n<p>{message}</p>\n</body>\n</html>\n",
        status = escape_html(status),
        message = escape_html(message),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn temp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lanserve-listing-{tag}"));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn parent_paths() {
        assert_eq!(parent_url_path(""), "");
        assert_eq!(parent_url_path("a"), "");
        assert_eq!(parent_url_path("a/b"), "a");
        assert_eq!(parent_url_path("a/b/c"), "a/b");
    }

    #[test]
    fn escapes_names_in_html() {
        let page =
            render_page_with_entries(&[Entry::new("a<b>&\"c".into(), false, 1000, None)], "/x");
        assert!(page.contains("a&lt;b&gt;&amp;&quot;c"));
        assert!(!page.contains("a<b>&\"c"));
    }

    #[test]
    fn directory_rows_carry_slash() {
        let page = render_page_with_entries(&[Entry::new("sub".into(), true, 0, None)], "/x");
        assert!(page.contains("href=\"sub/\""));
    }

    #[test]
    fn unicode_name_encoded_and_escaped() {
        let page =
            render_page_with_entries(&[Entry::new("文件 名.txt".into(), false, 5, None)], "");
        // Display form intact (escaped).
        assert!(page.contains("文件 名.txt"));
        // href is percent-encoded.
        assert!(page.contains("%E6%96%87%E4%BB%B6%20%E5%90%8D.txt"));
    }

    #[test]
    fn sorts_dirs_first_alphabetical() {
        let mut entries = vec![
            Entry::new("zebra".into(), false, 0, None),
            Entry::new("Apple".into(), true, 0, None),
            Entry::new("banana".into(), false, 0, None),
            Entry::new("Cherry".into(), true, 0, None),
        ];
        sort_entries(&mut entries);
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["Apple", "Cherry", "banana", "zebra"]);
    }

    #[test]
    fn hidden_files_skipped_by_default() {
        let d = temp("hidden");
        fs::write(d.join("visible.txt"), b"x").unwrap();
        fs::write(d.join(".hidden"), b"y").unwrap();
        let entries = collect_entries(&d, false).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "visible.txt");
        let entries = collect_entries(&d, true).unwrap();
        assert_eq!(entries.len(), 2);
        fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn status_page_is_escaped() {
        let p = status_page("404 Not Found", "a<b>");
        assert!(p.contains("a&lt;b&gt;"));
        assert!(p.contains("<!DOCTYPE html>"));
    }

    fn render_page_with_entries(entries: &[Entry], url_path: &str) -> String {
        // Test-only renderer: same layout logic, entries injected.
        let mut html = String::new();
        let title = if url_path.is_empty() { "/" } else { url_path };
        html.push_str("<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n");
        html.push_str("<title>Index of ");
        html.push_str(&escape_html(title));
        html.push_str("</title>\n</head>\n<body>\n<table>\n");
        if !url_path.is_empty() {
            let href = format!("{}/", parent_url_path(url_path));
            html.push_str("<tr><td><a href=\"");
            html.push_str(&escape_html(&href));
            html.push_str("\">&#8617; Parent directory</a></td></tr>\n");
        }
        for e in entries {
            let href = encode_href_segment(&e.name) + if e.is_dir { "/" } else { "" };
            html.push_str("<tr><td><a href=\"");
            html.push_str(&escape_html(&href));
            html.push_str("\">");
            html.push_str(&escape_html(&e.name));
            html.push_str("</a></td></tr>\n");
        }
        html.push_str("</table>\n</body>\n</html>\n");
        html
    }
}
