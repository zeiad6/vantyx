//! Bounded reads for persisted AI state and ingested documents.
//!
//! A metadata length check alone is a time-of-check/time-of-use race: a file
//! can grow after the check, and a special file can report zero bytes while
//! yielding unbounded data. These helpers enforce the cap on the bytes
//! actually read, so a caller's declared limit always bounds allocation.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

/// Reads at most `limit` bytes from `path`.
///
/// Returns `Ok(None)` when the file contains more than `limit` bytes. Callers
/// add their own path and limit to the error because the right code and
/// wording differ by format.
pub(crate) fn read_bytes_bounded(path: &Path, limit: usize) -> io::Result<Option<Vec<u8>>> {
    read_bytes_bounded_from(File::open(path)?, limit)
}

/// Reads at most `limit` bytes of UTF-8 text from `path`.
///
/// Invalid UTF-8 is an `InvalidData` error, matching `fs::read_to_string`.
pub(crate) fn read_to_string_bounded(path: &Path, limit: usize) -> io::Result<Option<String>> {
    read_to_string_bounded_from(File::open(path)?, limit)
}

fn read_to_string_bounded_from(reader: impl Read, limit: usize) -> io::Result<Option<String>> {
    let Some(bytes) = read_bytes_bounded_from(reader, limit)? else {
        return Ok(None);
    };
    match String::from_utf8(bytes) {
        Ok(text) => Ok(Some(text)),
        Err(error) => Err(io::Error::new(io::ErrorKind::InvalidData, error)),
    }
}

fn read_bytes_bounded_from(reader: impl Read, limit: usize) -> io::Result<Option<Vec<u8>>> {
    let limit = u64::try_from(limit).unwrap_or(u64::MAX);
    let mut bytes = Vec::new();
    let mut limited = reader.take(limit.saturating_add(1));
    limited.read_to_end(&mut bytes)?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > limit {
        Ok(None)
    } else {
        Ok(Some(bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn accepts_input_at_the_limit() {
        let bytes = read_bytes_bounded_from(Cursor::new(vec![b'a'; 8]), 8)
            .unwrap()
            .expect("input at the limit must be accepted");
        assert_eq!(bytes.len(), 8);
        assert_eq!(
            read_to_string_bounded_from(Cursor::new(b"abcd".to_vec()), 4).unwrap(),
            Some("abcd".to_string())
        );
    }

    #[test]
    fn stops_an_endless_reader_at_the_limit() {
        // `repeat` never ends. The helper must return after limit + 1 bytes
        // instead of reading forever.
        assert_eq!(read_bytes_bounded_from(io::repeat(b'a'), 16).unwrap(), None);
        assert_eq!(
            read_to_string_bounded_from(io::repeat(b'a'), 16).unwrap(),
            None
        );
    }

    #[test]
    fn rejects_invalid_utf8() {
        let error = read_to_string_bounded_from(Cursor::new(vec![0xff]), 16).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn a_zero_limit_accepts_only_empty_input() {
        assert_eq!(
            read_bytes_bounded_from(Cursor::new(Vec::new()), 0).unwrap(),
            Some(Vec::new())
        );
        assert_eq!(
            read_bytes_bounded_from(Cursor::new(vec![b'x']), 0).unwrap(),
            None
        );
    }
}
