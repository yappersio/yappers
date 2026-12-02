//! Small values a device keeps across restarts in a file of its own: one line of decimal
//! numbers and a checksum keyed by the value's context, written atomically (a staged file
//! renamed over the old one). A missing, damaged, edited or implausible file reads as nothing
//! kept, never as an error: these are device-local conveniences (the time floor, elapsed
//! counters), and every reader has a default.

use std::{
    fs,
    io::{self, Write},
    path::Path,
};

/// The checksum of `values` in `context`: the first 8 bytes of their keyed BLAKE3, as hex.
fn checksum(context: &str, values: &[u64]) -> String {
    let mut hasher = blake3::Hasher::new_derive_key(context);
    for value in values {
        hasher.update(&value.to_be_bytes());
    }
    data_encoding::HEXLOWER.encode(&hasher.finalize().as_bytes()[..8])
}

/// The `len` values kept at `path` in `context`, when the file holds exactly that many with a
/// matching checksum and `sane` accepts them.
#[must_use]
pub fn read(
    path: &Path,
    context: &str,
    len: usize,
    sane: impl Fn(&[u64]) -> bool,
) -> Option<Vec<u64>> {
    let text = fs::read_to_string(path).ok()?;
    let mut fields: Vec<&str> = text.split_whitespace().collect();
    let kept_checksum = fields.pop()?;
    if fields.len() != len {
        return None;
    }
    let values = fields
        .into_iter()
        .map(|field| field.parse::<u64>().ok())
        .collect::<Option<Vec<u64>>>()?;
    (checksum(context, &values) == kept_checksum && sane(&values)).then_some(values)
}

/// Keeps `values` at `path` in `context`: written to a staged file beside it, flushed, and
/// renamed over the old one, so a crash leaves the old value or the new, never half of one.
pub fn write(path: &Path, context: &str, values: &[u64]) -> io::Result<()> {
    let mut text = values
        .iter()
        .map(u64::to_string)
        .collect::<Vec<_>>()
        .join(" ");
    text.push(' ');
    text.push_str(&checksum(context, values));
    let staged = path.with_extension(format!("tmp-{}", std::process::id()));
    {
        let mut file = fs::File::create(&staged)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
    }
    fs::rename(&staged, path).inspect_err(|_| {
        let _ = fs::remove_file(&staged);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONTEXT: &str = "hub.persisted-test.v1";

    #[test]
    fn a_kept_value_round_trips_and_a_damaged_one_reads_as_nothing() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("value");
        assert_eq!(read(&path, CONTEXT, 2, |_| true), None, "nothing kept yet");
        write(&path, CONTEXT, &[7, 9]).unwrap();
        assert_eq!(read(&path, CONTEXT, 2, |_| true), Some(vec![7, 9]));
        write(&path, CONTEXT, &[8, 9]).unwrap();
        assert_eq!(
            read(&path, CONTEXT, 2, |_| true),
            Some(vec![8, 9]),
            "replaced whole"
        );
        assert_eq!(read(&path, CONTEXT, 1, |_| true), None, "a wrong length");
        assert_eq!(
            read(&path, "hub.other.v1", 2, |_| true),
            None,
            "another context"
        );
        assert_eq!(
            read(&path, CONTEXT, 2, |values| values[0] < 8),
            None,
            "insane"
        );
        let text = fs::read_to_string(&path).unwrap().replacen('8', "9", 1);
        fs::write(&path, text).unwrap();
        assert_eq!(read(&path, CONTEXT, 2, |_| true), None, "edited");
        fs::write(&path, "not numbers").unwrap();
        assert_eq!(read(&path, CONTEXT, 2, |_| true), None, "garbage");
        assert!(
            fs::read_dir(directory.path()).unwrap().all(|entry| !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains("tmp-")),
            "no staged file left"
        );
    }
}
