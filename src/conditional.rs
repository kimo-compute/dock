//! HTTP conditional request handling (D5).
//!
//! Weak ETag derived from (size, mtime); If-None-Match / If-Modified-Since
//! evaluation per RFC 9110 §13.

use crate::util;
use std::time::SystemTime;

/// A weak entity tag derived from file metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ETag(pub String);

impl ETag {
    /// Build the validator for (size, mtime). Falls back to a mtime-less
    /// form when the filesystem does not provide modification times.
    pub fn for_file(size: u64, modified: Option<SystemTime>) -> Self {
        let secs = modified
            .and_then(|m| m.duration_since(SystemTime::UNIX_EPOCH).ok())
            .map(|d| d.as_nanos());
        ETag(match secs {
            Some(ns) => format!("W\"{size:x}-{ns:x}\""),
            None => format!("W\"{size:x}\""),
        })
    }

    /// The `ETag` header value (with the W/ prefix).
    pub fn header_value(&self) -> String {
        self.0.clone()
    }
}

/// Outcome of conditional evaluation.
#[derive(Debug, PartialEq, Eq)]
pub enum Conditional {
    /// No conditional headers, or no match: serve the full response.
    Serve,
    /// Validators matched: return 304 Not Modified.
    NotModified,
}

/// Evaluate `If-None-Match` / `If-Modified-Since` for a resource.
pub fn evaluate(
    if_none_match: Option<&str>,
    if_modified_since: Option<&str>,
    etag: &ETag,
    modified: Option<SystemTime>,
) -> Conditional {
    if let Some(inm) = if_none_match {
        // `*` matches any representation.
        if inm.trim() == "*" {
            return Conditional::NotModified;
        }
        // List of tags; ours is weak — RFC 9110 §13.1.2: weak comparison
        // for If-None-Match (strong/weak distinction ignored).
        for candidate in inm.split(',') {
            let candidate = candidate.trim();
            let normalized = candidate.trim_start_matches("W/").trim_matches('"');
            let ours = etag.0.trim_start_matches("W/").trim_matches('"');
            if !normalized.is_empty() && normalized == ours {
                return Conditional::NotModified;
            }
        }
        // No match: If-None-Match takes precedence over If-Modified-Since;
        // serve the representation.
        return Conditional::Serve;
    }

    if let (Some(ims), Some(mtime)) = (if_modified_since, modified) {
        // Convert mtime to seconds precision for the comparison (the
        // header only carries seconds).
        let m_secs = mtime
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let h_secs = util::parse_http_date(ims).unwrap_or(0);
        if h_secs > 0 && m_secs > 0 && h_secs >= m_secs {
            return Conditional::NotModified;
        }
    }

    Conditional::Serve
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn mtime(secs: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(secs)
    }

    #[test]
    fn etag_is_deterministic() {
        let a = ETag::for_file(1024, Some(mtime(1_700_000_000)));
        let b = ETag::for_file(1024, Some(mtime(1_700_000_000)));
        assert_eq!(a, b);
        let c = ETag::for_file(1025, Some(mtime(1_700_000_000)));
        assert_ne!(a, c);
    }

    #[test]
    fn inm_exact_match() {
        let etag = ETag::for_file(1024, Some(mtime(1_700_000_000)));
        let v = etag.header_value();
        assert_eq!(
            evaluate(Some(&v), None, &etag, Some(mtime(1_700_000_000))),
            Conditional::NotModified
        );
    }

    #[test]
    fn inm_star_matches() {
        let etag = ETag::for_file(1, None);
        assert_eq!(
            evaluate(Some("*"), None, &etag, None),
            Conditional::NotModified
        );
    }

    #[test]
    fn inm_list() {
        let etag = ETag::for_file(1024, Some(mtime(1_700_000_000)));
        let ours = etag.0.clone();
        let list = format!("\"zzz\", {ours}");
        assert_eq!(
            evaluate(Some(&list), None, &etag, None),
            Conditional::NotModified
        );
    }

    #[test]
    fn inm_no_match_serves() {
        let etag = ETag::for_file(1024, Some(mtime(1_700_000_000)));
        assert_eq!(
            evaluate(Some("\"nope\""), None, &etag, None),
            Conditional::Serve
        );
    }

    #[test]
    fn ims_equality_is_304() {
        let etag = ETag::for_file(1024, Some(mtime(1_700_000_000)));
        let when = util::http_date(mtime(1_700_000_000));
        assert_eq!(
            evaluate(None, Some(&when), &etag, Some(mtime(1_700_000_000))),
            Conditional::NotModified
        );
    }

    #[test]
    fn ims_older_serves() {
        let etag = ETag::for_file(1024, Some(mtime(1_700_000_000)));
        let when = util::http_date(mtime(1_600_000_000));
        assert_eq!(
            evaluate(None, Some(&when), &etag, Some(mtime(1_700_000_000))),
            Conditional::Serve
        );
    }

    #[test]
    fn inm_overrides_ims() {
        // If-None-Match present but not matching: serve, even if IMS
        // would have said 304.
        let etag = ETag::for_file(1024, Some(mtime(1_700_000_000)));
        let when = util::http_date(mtime(1_700_000_000));
        assert_eq!(
            evaluate(
                Some("\"nope\""),
                Some(&when),
                &etag,
                Some(mtime(1_700_000_000))
            ),
            Conditional::Serve
        );
    }
}
