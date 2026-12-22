//! HTTP Range request handling (D4).
//!
//! Parses `Range: bytes=<spec>` per RFC 9110 §14.1.2, resolving against
//! the file's size. Only the first range is served (single-range 206);
//! multipart/byteranges is deliberately not implemented (see the
//! architecture record, D4).

/// A resolved, satisfiable byte range (inclusive bounds).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByteRange {
    pub start: u64,
    /// Inclusive end, always <= size-1.
    pub end: u64,
    /// Total size the range resolved against.
    pub size: u64,
}

impl ByteRange {
    pub fn len(&self) -> u64 {
        self.end - self.start + 1
    }
    pub fn is_empty(&self) -> bool {
        false
    }

    /// `Content-Range: bytes start-end/size` value.
    pub fn content_range(&self) -> String {
        format!("bytes {}-{}/{}", self.start, self.end, self.size)
    }
}

/// Outcome of parsing a Range header against a file size.
#[derive(Debug, PartialEq, Eq)]
pub enum RangeOutcome {
    /// No Range header, empty, or syntactically malformed → full 200.
    None,
    /// Parsed but unsatisfiable for this size → 416.
    Unsatisfiable,
    /// Satisfiable: serve 206 with this window.
    Satisfiable(ByteRange),
}

/// Parse and resolve a `Range` header value.
///
/// * `raw` — the header value (e.g. `bytes=0-1023`), already trimmed.
/// * `size` — total file size in bytes.
///
/// Malformed values → `None` (RFC 9110 §14.2: ignore the header). A
/// syntactically valid but unsatisfiable spec → `Unsatisfiable`. Multiple
/// ranges: the first is served (documented decision D4).
pub fn parse(raw: &str, size: u64) -> RangeOutcome {
    let spec = match raw.strip_prefix("bytes=") {
        Some(s) => s,
        None => return RangeOutcome::None,
    };

    let mut ranges = spec.split(',');
    let first = match ranges.next() {
        Some(r) if !r.is_empty() => r.trim(),
        _ => return RangeOutcome::None,
    };

    let (start_s, end_s) = match first.split_once('-') {
        Some(pair) => pair,
        None => return RangeOutcome::None,
    };

    // Case 1: suffix range `bytes=-N` (last N bytes).
    if start_s.is_empty() {
        let suffix: u64 = match end_s.parse() {
            Ok(v) if !end_s.is_empty() => v,
            _ => return RangeOutcome::None,
        };
        if size == 0 {
            return RangeOutcome::Unsatisfiable;
        }
        if suffix == 0 {
            // `bytes=-0`: explicitly unsatisfiable per RFC.
            return RangeOutcome::Unsatisfiable;
        }
        let len = suffix.min(size);
        return RangeOutcome::Satisfiable(ByteRange {
            start: size - len,
            end: size - 1,
            size,
        });
    }

    // Case 2: `bytes=N-` or `bytes=N-M`.
    let start: u64 = match start_s.parse() {
        Ok(v) => v,
        Err(_) => return RangeOutcome::None,
    };
    if start >= size {
        // Start beyond EOF: unsatisfiable (416 with bytes */size).
        return RangeOutcome::Unsatisfiable;
    }
    let end = match end_s.parse::<u64>() {
        Ok(v) if !end_s.is_empty() => v,
        _ => {
            // Open-ended `N-` (also bare `N` without dash is malformed,
            // treated as `N-` by lenient parsing of empty end).
            size - 1
        }
    };
    let end = end.min(size - 1);
    if end < start {
        // `bytes=10-5` malformed: ignore per RFC.
        return RangeOutcome::None;
    }
    RangeOutcome::Satisfiable(ByteRange { start, end, size })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn satisfiable(raw: &str, size: u64) -> ByteRange {
        match parse(raw, size) {
            RangeOutcome::Satisfiable(r) => r,
            other => panic!("{raw} on size {size}: expected satisfiable, got {other:?}"),
        }
    }

    #[test]
    fn basic_range() {
        let r = satisfiable("bytes=0-1023", 10_000);
        assert_eq!(r.start, 0);
        assert_eq!(r.end, 1023);
        assert_eq!(r.len(), 1024);
    }

    #[test]
    fn open_ended() {
        let r = satisfiable("bytes=500-", 1000);
        assert_eq!(r.start, 500);
        assert_eq!(r.end, 999);
    }

    #[test]
    fn suffix_range() {
        let r = satisfiable("bytes=-500", 1000);
        assert_eq!(r.start, 500);
        assert_eq!(r.end, 999);
        // Larger than file: whole file.
        let r = satisfiable("bytes=-5000", 1000);
        assert_eq!(r.start, 0);
        assert_eq!(r.end, 999);
    }

    #[test]
    fn end_clamped_to_eof() {
        let r = satisfiable("bytes=900-999999", 1000);
        assert_eq!(r.start, 900);
        assert_eq!(r.end, 999);
    }

    #[test]
    fn first_of_multi_range_served() {
        let r = satisfiable("bytes=0-99,200-299", 1000);
        assert_eq!(r.start, 0);
        assert_eq!(r.end, 99);
    }

    #[test]
    fn start_past_eof_is_416() {
        assert_eq!(parse("bytes=1000-", 1000), RangeOutcome::Unsatisfiable);
        assert_eq!(parse("bytes=2000-3000", 1000), RangeOutcome::Unsatisfiable);
    }

    #[test]
    fn zero_suffix_is_416() {
        assert_eq!(parse("bytes=-0", 1000), RangeOutcome::Unsatisfiable);
    }

    #[test]
    fn empty_file_ranges_unsatisfiable() {
        assert_eq!(parse("bytes=0-", 0), RangeOutcome::Unsatisfiable);
        assert_eq!(parse("bytes=-1", 0), RangeOutcome::Unsatisfiable);
    }

    #[test]
    fn malformed_ignored() {
        assert_eq!(parse("bytes=abc-def", 1000), RangeOutcome::None);
        assert_eq!(parse("chunks=0-10", 1000), RangeOutcome::None);
        assert_eq!(parse("bytes=", 1000), RangeOutcome::None);
        assert_eq!(parse("bytes=5-2", 1000), RangeOutcome::None);
        assert_eq!(parse("bytes=-12-34", 1000), RangeOutcome::None);
        assert_eq!(parse("", 1000), RangeOutcome::None);
    }

    #[test]
    fn zero_length_range_valid() {
        // `bytes=5-5` is one byte (inclusive), never zero-length.
        let r = satisfiable("bytes=5-5", 1000);
        assert_eq!(r.len(), 1);
    }

    #[test]
    fn content_range_format() {
        let r = ByteRange {
            start: 0,
            end: 1023,
            size: 10_000,
        };
        assert_eq!(r.content_range(), "bytes 0-1023/10000");
    }
}
