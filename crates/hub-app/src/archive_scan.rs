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
    Some(u16::from_le_bytes(
        bytes.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

fn u64_at(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(
        bytes.get(at..at.checked_add(8)?)?.try_into().ok()?,
    ))
}

/// Every name the archive's central directory gives its entries (a Unicode
/// path field adds a second name), or `None` past the bounds or when the
/// directory cannot be read. `tail` is the end of a file of `file_bytes`.
fn entry_names(tail: &[u8], file_bytes: u64) -> Option<Vec<String>> {
    let tail_start = file_bytes.checked_sub(tail.len() as u64)?;
    // The end record whose comment ends the file exactly. A second record that
    // would also qualify (a fake one hidden in the comment) leaves it open
    // which directory an extractor reads: not checked.
    let search_from = tail.len().saturating_sub(END_MIN + 0xffff);
    let mut candidates = (search_from..=tail.len().checked_sub(END_MIN)?)
        .rev()
        .filter(|&at| {
            tail[at..].starts_with(b"PK\x05\x06")
                && u16_at(tail, at + 20).is_some_and(|comment| {
                    at.checked_add(END_MIN)
                        .and_then(|end| end.checked_add(usize::from(comment)))
                        == Some(tail.len())
                })
        });
    let end = candidates.next()?;
    if candidates.next().is_some() {
        return None;
    }
    let (disk, directory_disk) = (u16_at(tail, end + 4)?, u16_at(tail, end + 6)?);
    let (disk_entries, entries) = (u16_at(tail, end + 8)?, u16_at(tail, end + 10)?);
    let (size, offset) = (u32_at(tail, end + 12)?, u32_at(tail, end + 16)?);
    let zip64 = entries == 0xffff || size == u32::MAX || offset == u32::MAX;
    let (directory_end, entries, size, offset) = if zip64 {
        let locator = end.checked_sub(ZIP64_LOCATOR)?;
        if !tail[locator..].starts_with(b"PK\x06\x07")
            || u32_at(tail, locator + 4)? != 0
            || u32_at(tail, locator + 16)? != 1
            || disk != 0
            || directory_disk != 0
            || disk_entries != entries
        {
            return None;
        }
        // The locator's offset is the sender's: every sum on it is checked.
        let record = usize::try_from(u64_at(tail, locator + 8)?.checked_sub(tail_start)?).ok()?;
        if record > tail.len() || !tail[record..].starts_with(b"PK\x06\x06") {
            return None;
        }
        let at = |offset: usize| record.checked_add(offset);
        let record_size = u64_at(tail, at(4)?)?;
        if record_size > (ZIP64_END_MAX - 12) as u64
            || at(12)?.checked_add(usize::try_from(record_size).ok()?)? != locator
            || at(ZIP64_END_MIN)? > locator
            || u32_at(tail, at(16)?)? != 0
            || u32_at(tail, at(20)?)? != 0
            || u64_at(tail, at(24)?)? != u64_at(tail, at(32)?)?
        {
            return None;
        }
        (
            record,
            u64_at(tail, at(32)?)?,
            u64_at(tail, at(40)?)?,
            u64_at(tail, at(48)?)?,
        )
    } else {
        if disk != 0 || directory_disk != 0 || disk_entries != entries {
            return None;
        }
        (end, u64::from(entries), u64::from(size), u64::from(offset))
    };
    if entries > ARCHIVE_SCAN_MAX_ENTRIES || size > ARCHIVE_SCAN_MAX_DIRECTORY_BYTES {
        return None;
    }
    // The directory ends where the end records begin; data prepended to the
    // archive moves the recorded offset, so it is not trusted.
    let start = directory_end.checked_sub(usize::try_from(size).ok()?)?;
    if offset > tail_start.checked_add(start as u64)? {
        return None;
    }
    let directory = &tail[start..directory_end];
    let mut names = Vec::new();
    let mut at: usize = 0;
    for _ in 0..entries {
        let header = directory.get(at..at.checked_add(CENTRAL_HEADER)?)?;
        if !header.starts_with(b"PK\x01\x02") || u16_at(header, 34)? != 0 {
            return None;
        }
        let flags = u16_at(header, 8)?;
        let name_len = usize::from(u16_at(header, 28)?);
        let extra_len = usize::from(u16_at(header, 30)?);
        let comment_len = usize::from(u16_at(header, 32)?);
        let name_start = at.checked_add(CENTRAL_HEADER)?;
        let name_end = name_start.checked_add(name_len)?;
        let extra_end = name_end.checked_add(extra_len)?;
        let name = directory.get(name_start..name_end)?;
        let extra = directory.get(name_end..extra_end)?;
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
            let next = field.checked_add(4)?.checked_add(len)?;
            let data = extra.get(field + 4..next)?;
            if id == UNICODE_PATH_EXTRA {
                if data.len() <= 5 || data[0] != 1 {
                    return None;
                }
                names.push(String::from_utf8_lossy(&data[5..]).into_owned());
            }
            field = next;
        }
        if field != extra.len() {
            return None;
        }
        at = extra_end.checked_add(comment_len)?;
        if at > directory.len() {
            return None;
        }
    }
    (at == directory.len()).then_some(names)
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
    fn inconsistent_directory_counts_and_field_bounds_fail_closed() {
        let original = zip(&[("safe.txt", b"ok"), ("run.exe", b"bad")]);
        for count in [0_u16, 1] {
            let mut file = original.clone();
            let end = file.len() - END_MIN;
            file[end + 8..end + 10].copy_from_slice(&count.to_le_bytes());
            file[end + 10..end + 12].copy_from_slice(&count.to_le_bytes());
            assert!(archive_bytes_have_risky_entries(&file));
        }
        // ZIP64 has its own two entry counts; consuming the directory is
        // required there as well, independently of the EOCD sentinels.
        let end = original.len() - END_MIN;
        let size = u32_at(&original, end + 12).unwrap() as u64;
        let offset = u32_at(&original, end + 16).unwrap() as u64;
        let mut zip64 = original[..end].to_vec();
        zip64.extend_from_slice(b"PK\x06\x06");
        zip64.extend_from_slice(&44_u64.to_le_bytes());
        zip64.extend_from_slice(&[45, 0, 45, 0]);
        zip64.extend_from_slice(&[0; 8]);
        zip64.extend_from_slice(&2_u64.to_le_bytes());
        zip64.extend_from_slice(&2_u64.to_le_bytes());
        zip64.extend_from_slice(&size.to_le_bytes());
        zip64.extend_from_slice(&offset.to_le_bytes());
        zip64.extend_from_slice(b"PK\x06\x07");
        zip64.extend_from_slice(&0_u32.to_le_bytes());
        zip64.extend_from_slice(&(end as u64).to_le_bytes());
        zip64.extend_from_slice(&1_u32.to_le_bytes());
        let eocd = zip64.len();
        zip64.extend_from_slice(&original[end..]);
        zip64[eocd + 8..eocd + 12].fill(255);
        zip64[eocd + 12..eocd + 20].fill(255);
        for count in [0_u64, 1] {
            let mut file = zip64.clone();
            file[end + 24..end + 32].copy_from_slice(&count.to_le_bytes());
            file[end + 32..end + 40].copy_from_slice(&count.to_le_bytes());
            assert!(archive_bytes_have_risky_entries(&file));
        }
        let original = zip(&[("safe.txt", b"ok")]);
        let end = original.len() - END_MIN;
        let directory = u32_at(&original, end + 16).unwrap() as usize;
        for field in [28, 30, 32] {
            // name, extra, comment must fit the directory
            let mut file = original.clone();
            file[directory + field..directory + field + 2].copy_from_slice(&u16::MAX.to_le_bytes());
            assert!(archive_bytes_have_risky_entries(&file));
        }
        // A partial extra-field header is invalid even when its enclosing entry fits.
        let mut file = original;
        file[directory + 30..directory + 32].copy_from_slice(&1_u16.to_le_bytes());
        file.insert(end, 0);
        let size = u32_at(&file, end + 1 + 12).unwrap() + 1;
        file[end + 1 + 12..end + 1 + 16].copy_from_slice(&size.to_le_bytes());
        assert!(archive_bytes_have_risky_entries(&file));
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

    /// `zip(entries)` as a zip64 archive: a zip64 end record (claiming
    /// `record_size`), its locator (pointing at `record_offset`, or at the
    /// record when `None`) and an end record that defers to them.
    fn zip64(entries: &[(&str, &[u8])], record_size: u64, record_offset: Option<u64>) -> Vec<u8> {
        let plain = zip(entries);
        let end = plain.len() - END_MIN;
        let directory_size = u32::from_le_bytes(plain[end + 12..end + 16].try_into().unwrap());
        let directory_start = u32::from_le_bytes(plain[end + 16..end + 20].try_into().unwrap());
        let mut file = plain[..end].to_vec();
        let record = file.len() as u64;
        file.extend_from_slice(b"PK\x06\x06");
        file.extend_from_slice(&record_size.to_le_bytes());
        file.extend_from_slice(&[45, 0, 45, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        file.extend_from_slice(&(entries.len() as u64).to_le_bytes());
        file.extend_from_slice(&(entries.len() as u64).to_le_bytes());
        file.extend_from_slice(&u64::from(directory_size).to_le_bytes());
        file.extend_from_slice(&u64::from(directory_start).to_le_bytes());
        file.extend_from_slice(b"PK\x06\x07\0\0\0\0");
        file.extend_from_slice(&record_offset.unwrap_or(record).to_le_bytes());
        file.extend_from_slice(&1u32.to_le_bytes());
        file.extend_from_slice(b"PK\x05\x06\0\0\0\0\xff\xff\xff\xff");
        file.extend_from_slice(&[0xff; 8]);
        file.extend_from_slice(&[0, 0]);
        file
    }

    #[test]
    fn zip64_offsets_and_sizes_near_the_integer_limit_are_risky_never_a_panic() {
        let entries: &[(&str, &[u8])] = &[("a.txt", b"a")];
        assert!(!archive_bytes_have_risky_entries(&zip64(entries, 44, None)));
        assert!(archive_bytes_have_risky_entries(&zip64(
            &[("run.exe", b"MZ")],
            44,
            None
        )));
        for offset in [
            u64::MAX,
            u64::MAX - 3,
            u64::MAX - 40,
            (usize::MAX - 2) as u64,
        ] {
            assert!(
                archive_bytes_have_risky_entries(&zip64(entries, 44, Some(offset))),
                "{offset}"
            );
        }
        for size in [u64::MAX, u64::MAX - 11, 1 << 40, 4085] {
            assert!(
                archive_bytes_have_risky_entries(&zip64(entries, size, None)),
                "{size}"
            );
        }
    }

    /// `file` with its end record's comment set to `comment`.
    fn with_comment(mut file: Vec<u8>, comment: &[u8]) -> Vec<u8> {
        let length = file.len() - 2;
        file[length..].copy_from_slice(&(comment.len() as u16).to_le_bytes());
        file.extend_from_slice(comment);
        file
    }

    #[test]
    fn a_second_end_record_hidden_in_the_comment_makes_the_archive_risky() {
        // A fake, empty end record in the comment ends the file exactly as
        // well: an extractor may read either directory.
        let mut fake = b"PK\x05\x06".to_vec();
        fake.extend_from_slice(&[0; 18]);
        assert!(archive_bytes_have_risky_entries(&with_comment(
            zip(&[("run.exe", b"MZ")]),
            &fake
        )));
        assert!(archive_bytes_have_risky_entries(&with_comment(
            zip(&[("a.txt", b"a")]),
            &fake
        )));
        assert!(!archive_bytes_have_risky_entries(&with_comment(
            zip(&[("a.txt", b"a")]),
            b"note"
        )));
    }
}
