//! File safety G10: whether a received zip-family archive (zip and the Office
//! and OpenDocument zip formats) holds entries that can run programs.
//!
//! Only the entry names of the central directory are read, from the last
//! [`ARCHIVE_SCAN_TAIL_BYTES`] of the authenticated plaintext; nothing is
//! ever decompressed or extracted. The scan is bounded: at most
//! [`ARCHIVE_SCAN_MAX_ENTRIES`] entries and a central directory of at most
//! [`ARCHIVE_SCAN_MAX_DIRECTORY_BYTES`]. An archive past either bound, or one
//! whose directory cannot be read, counts as risky: it was not checked.
//!
//! The `zip` crate's reader is not used: it needs seekable access to the
//! whole file, scans the whole file backwards for directory candidates and
//! retries each one, and reserves memory for the entry count a directory
//! claims before reading any entry, so it cannot be held to these bounds.

/// The most entries a scanned archive may list.
pub const ARCHIVE_SCAN_MAX_ENTRIES: u64 = 10_000;
/// The largest central directory a scan reads.
pub const ARCHIVE_SCAN_MAX_DIRECTORY_BYTES: u64 = 1024 * 1024;
/// How much of the file's end a scan needs: the central directory, the zip64
/// end record and locator, and the end record with its longest comment.
pub const ARCHIVE_SCAN_TAIL_BYTES: usize =
    ARCHIVE_SCAN_MAX_DIRECTORY_BYTES as usize + ZIP64_END_MAX + ZIP64_LOCATOR + END_MIN + 0xffff;

const END_MIN: usize = 22;
const ZIP64_LOCATOR: usize = 20;
const ZIP64_END_MIN: usize = 56;
/// A zip64 end record with more extensible data than this is not scanned.
const ZIP64_END_MAX: usize = 4096;
const CENTRAL_HEADER: usize = 46;
/// The Info-ZIP Unicode path extra field: a second name extractors may use.
const UNICODE_PATH_EXTRA: u16 = 0x7075;

/// Whether `file_prefix`, a file's first bytes, opens a zip-family archive.
pub fn is_zip_family(file_prefix: &[u8]) -> bool {
    file_prefix.starts_with(b"PK\x03\x04") || file_prefix.starts_with(b"PK\x05\x06")
}

/// Whether a zip-family archive of `file_bytes` bytes, whose last bytes are
/// `tail` (at most [`ARCHIVE_SCAN_TAIL_BYTES`] are read), lists an entry
/// that can run a program, a nested archive or a path that leaves its
/// folder -- or could not be checked within the bounds.
pub fn archive_tail_has_risky_entries(tail: &[u8], file_bytes: u64) -> bool {
    let tail = &tail[tail.len().saturating_sub(ARCHIVE_SCAN_TAIL_BYTES)..];
    match entry_names(tail, file_bytes) {
        Some(names) => names.iter().any(|name| risky_entry_name(name)),
        None => true,
    }
}

/// [`archive_tail_has_risky_entries`] over a whole file held in memory;
/// `false` for anything that is not a zip-family archive.
pub fn archive_bytes_have_risky_entries(file: &[u8]) -> bool {
    is_zip_family(file) && archive_tail_has_risky_entries(file, file.len() as u64)
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(bytes.get(at..at + 8)?.try_into().ok()?))
}

/// Every name the archive's central directory gives its entries (a Unicode
/// path field adds a second name), or `None` past the bounds or when the
/// directory cannot be read. `tail` is the end of a file of `file_bytes`.
fn entry_names(tail: &[u8], file_bytes: u64) -> Option<Vec<String>> {
    let tail_start = file_bytes.checked_sub(tail.len() as u64)?;
    // The end record whose comment ends the file exactly, nearest the end.
    let search_from = tail.len().saturating_sub(END_MIN + 0xffff);
    let end = (search_from..=tail.len().checked_sub(END_MIN)?)
        .rev()
        .find(|&at| {
            tail[at..].starts_with(b"PK\x05\x06")
                && u16_at(tail, at + 20)
                    .is_some_and(|comment| at + END_MIN + usize::from(comment) == tail.len())
        })?;
    let (disk, directory_disk) = (u16_at(tail, end + 4)?, u16_at(tail, end + 6)?);
    let (disk_entries, entries) = (u16_at(tail, end + 8)?, u16_at(tail, end + 10)?);
    let (size, offset) = (u32_at(tail, end + 12)?, u32_at(tail, end + 16)?);
    let zip64 = entries == 0xffff || size == u32::MAX || offset == u32::MAX;
    let (directory_end, entries, size) = if zip64 {
        let locator = end.checked_sub(ZIP64_LOCATOR)?;
        if !tail[locator..].starts_with(b"PK\x06\x07") || u32_at(tail, locator + 16)? != 1 {
            return None;
        }
        let record = usize::try_from(u64_at(tail, locator + 8)?.checked_sub(tail_start)?).ok()?;
        let record_size = u64_at(tail, record + 4)?;
        if !tail.get(record..)?.starts_with(b"PK\x06\x06")
            || record_size > (ZIP64_END_MAX - 12) as u64
            || record + 12 + record_size as usize != locator
            || record + ZIP64_END_MIN > locator
            || u32_at(tail, record + 16)? != 0
            || u32_at(tail, record + 20)? != 0
            || u64_at(tail, record + 24)? != u64_at(tail, record + 32)?
        {
            return None;
        }
        (
            record,
            u64_at(tail, record + 32)?,
            u64_at(tail, record + 40)?,
        )
    } else {
        if disk != 0 || directory_disk != 0 || disk_entries != entries {
            return None;
        }
        (end, u64::from(entries), u64::from(size))
    };
    if entries > ARCHIVE_SCAN_MAX_ENTRIES || size > ARCHIVE_SCAN_MAX_DIRECTORY_BYTES {
        return None;
    }
    // The directory ends where the end records begin; data prepended to the
    // archive moves the recorded offset, so it is not trusted.
    let directory = &tail[directory_end.checked_sub(usize::try_from(size).ok()?)?..directory_end];
    let mut names = Vec::new();
    let mut at = 0;
    for _ in 0..entries {
        let header = directory.get(at..at + CENTRAL_HEADER)?;
        if !header.starts_with(b"PK\x01\x02") {
            return None;
        }
        let flags = u16_at(header, 8)?;
        let name_len = usize::from(u16_at(header, 28)?);
        let extra_len = usize::from(u16_at(header, 30)?);
        let comment_len = usize::from(u16_at(header, 32)?);
        let name_start = at + CENTRAL_HEADER;
        let name = directory.get(name_start..name_start + name_len)?;
        let extra = directory.get(name_start + name_len..name_start + name_len + extra_len)?;
        let mut entry = if flags & 0x0800 != 0 {
            String::from_utf8_lossy(name).into_owned()
        } else {
            // CP437: its upper half is never ASCII, which is all a check reads.
            name.iter()
                .map(|&byte| {
                    if byte.is_ascii() {
                        char::from(byte)
                    } else {
                        '\u{fffd}'
                    }
                })
                .collect()
        };
        // A Unix symbolic link can point an extraction outside its folder.
        let unix = u16_at(header, 4)? >> 8 == 3;
        if unix && (u32_at(header, 38)? >> 16) & 0o170000 == 0o120000 {
            entry.insert_str(0, "../");
        }
        names.push(entry);
        let mut field = 0;
        while field + 4 <= extra.len() {
            let id = u16_at(extra, field)?;
            let len = usize::from(u16_at(extra, field + 2)?);
            let data = extra.get(field + 4..field + 4 + len)?;
            if id == UNICODE_PATH_EXTRA && data.len() > 5 {
                names.push(String::from_utf8_lossy(&data[5..]).into_owned());
            }
            field += 4 + len;
        }
        at = name_start + name_len + extra_len + comment_len;
    }
    Some(names)
}

/// A name that runs a program, holds another archive, or leaves the folder
/// it is extracted into.
fn risky_entry_name(name: &str) -> bool {
    let separators = ['/', '\\'];
    let leaves_folder = name.contains('\0')
        || name.starts_with(separators)
        || name.as_bytes().get(1) == Some(&b':')
        || name
            .split(separators)
            .any(|part| part.trim_end_matches(' ') == "..");
    let last = name.rsplit(separators).next().unwrap_or("");
    leaves_folder || (!last.is_empty() && crate::attachment_safety::runnable_or_archive_name(last))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A stored zip of `entries` (name, data), built by hand: local headers,
    /// central directory, end record.
    pub(crate) fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut file = Vec::new();
        let mut directory = Vec::new();
        for (name, data) in entries {
            let offset = file.len() as u32;
            file.extend_from_slice(b"PK\x03\x04");
            file.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            file.extend_from_slice(&[0; 4]);
            file.extend_from_slice(&(data.len() as u32).to_le_bytes());
            file.extend_from_slice(&(data.len() as u32).to_le_bytes());
            file.extend_from_slice(&(name.len() as u16).to_le_bytes());
            file.extend_from_slice(&[0, 0]);
            file.extend_from_slice(name.as_bytes());
            file.extend_from_slice(data);
            directory.extend_from_slice(b"PK\x01\x02");
            directory.extend_from_slice(&[20, 0, 20, 0, 0, 0x08, 0, 0, 0, 0, 0, 0]);
            directory.extend_from_slice(&[0; 4]);
            directory.extend_from_slice(&(data.len() as u32).to_le_bytes());
            directory.extend_from_slice(&(data.len() as u32).to_le_bytes());
            directory.extend_from_slice(&(name.len() as u16).to_le_bytes());
            directory.extend_from_slice(&[0; 12]);
            directory.extend_from_slice(&offset.to_le_bytes());
            directory.extend_from_slice(name.as_bytes());
        }
        let start = file.len() as u32;
        file.extend_from_slice(&directory);
        file.extend_from_slice(b"PK\x05\x06\0\0\0\0");
        file.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        file.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        file.extend_from_slice(&(directory.len() as u32).to_le_bytes());
        file.extend_from_slice(&start.to_le_bytes());
        file.extend_from_slice(&[0, 0]);
        file
    }

    #[test]
    fn plain_documents_pass_and_programs_nested_archives_and_escapes_are_risky() {
        let docx = zip(&[
            ("[Content_Types].xml", b"<x/>"),
            ("word/document.xml", b"<w/>"),
            ("word/media/image1.png", b"png"),
        ]);
        assert!(!archive_bytes_have_risky_entries(&docx));
        assert!(!archive_bytes_have_risky_entries(&zip(&[
            ("photos/", b""),
            ("photos/a.jpg", b"j")
        ])));
        for risky in [
            "setup.exe",
            "docs/run.bat",
            "inner.zip",
            "tools\\x.ps1",
            "../evil.txt",
            "a/../../b.txt",
            "/etc/passwd",
            "C:\\Windows\\x.txt",
            "app.apk",
            "invoice\u{202e}fdp.txt",
        ] {
            assert!(
                archive_bytes_have_risky_entries(&zip(&[("readme.txt", b"hi"), (risky, b"x")])),
                "{risky}"
            );
        }
    }

    #[test]
    fn only_the_tail_is_read_and_the_bounds_flag_unchecked_archives() {
        // A large stored entry: the directory still sits in the last bytes.
        let big = vec![7u8; 3 * 1024 * 1024];
        let file = zip(&[("video.mp4", &big), ("run.exe", b"MZ")]);
        let tail = &file[file.len() - ARCHIVE_SCAN_TAIL_BYTES..];
        assert!(archive_tail_has_risky_entries(tail, file.len() as u64));
        let clean = zip(&[("video.mp4", &big)]);
        let tail = &clean[clean.len() - ARCHIVE_SCAN_TAIL_BYTES..];
        assert!(!archive_tail_has_risky_entries(tail, clean.len() as u64));

        let names: Vec<String> = (0..=ARCHIVE_SCAN_MAX_ENTRIES)
            .map(|n| format!("{n}.txt"))
            .collect();
        let many: Vec<(&str, &[u8])> = names.iter().map(|name| (name.as_str(), &b""[..])).collect();
        assert!(archive_bytes_have_risky_entries(&zip(&many)));
        assert!(!archive_bytes_have_risky_entries(&zip(&many[..100])));

        // Garbage after the end record, a truncated directory, a lying count.
        let mut trailing = zip(&[("a.txt", b"a")]);
        trailing.extend_from_slice(b"junk");
        assert!(archive_bytes_have_risky_entries(&trailing));
        let mut lying = zip(&[("a.txt", b"a")]);
        let at = lying.len() - 12;
        lying[at..at + 2].copy_from_slice(&5u16.to_le_bytes());
        assert!(archive_bytes_have_risky_entries(&lying));
        assert!(!archive_bytes_have_risky_entries(b"plain text"));
        assert!(!archive_bytes_have_risky_entries(&zip(&[])));
    }
}
