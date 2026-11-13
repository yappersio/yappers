//! Location and time out of an ISO-BMFF video (MP4, MOV, M4V, 3GP) before it
//! is sent (M11), without moving a byte: every box a phone or camera puts a
//! place, a date or free tags in is overwritten in place as a `free` box with
//! a zeroed body, and the creation and modification times of the movie, its
//! tracks and their media become 0. The file keeps its size and every
//! offset, so the sample tables still point at the same media data, and a
//! player skips `free` boxes.
//!
//! What goes: `udta` (the QuickTime `©xyz` location, the 3GPP `loci` box,
//! `©day`, the maker tags), `meta` (the QuickTime keys such as
//! `com.apple.quicktime.location.ISO6709` and `creationdate`, iTunes tags)
//! and `uuid` (XMP) wherever they sit: at the top level, in `moov` and in each
//! `trak`. A file whose boxes do not add up is not walked, and the sender is
//! asked.

/// One box: where it starts and ends, the length of its header and its type.
struct BmffBox {
    start: usize,
    header: usize,
    end: usize,
    kind: [u8; 4],
}

/// The boxes in `bytes[start..end]`, or `None` when their sizes do not add up.
fn boxes(bytes: &[u8], start: usize, end: usize) -> Option<Vec<BmffBox>> {
    let mut found = Vec::new();
    let mut at = start;
    while at < end {
        let size32 = u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?);
        let kind: [u8; 4] = bytes.get(at + 4..at + 8)?.try_into().ok()?;
        let (size, header) = match size32 {
            0 => (end - at, 8),
            1 => {
                let large = u64::from_be_bytes(bytes.get(at + 8..at + 16)?.try_into().ok()?);
                (usize::try_from(large).ok()?, 16)
            }
            size => (usize::try_from(size).ok()?, 8),
        };
        let box_end = at.checked_add(size)?;
        if size < header || box_end > end {
            return None;
        }
        found.push(BmffBox {
            start: at,
            header,
            end: box_end,
            kind,
        });
        at = box_end;
    }
    Some(found)
}

/// Whether a box of `kind` holds tags, a place or a time to drop whole.
fn tag_box(kind: &[u8; 4]) -> bool {
    matches!(kind, b"udta" | b"meta" | b"uuid")
}

/// Turns `found` into a `free` box with a zeroed body.
fn blank(out: &mut [u8], found: &BmffBox) {
    out[found.start + 4..found.start + 8].copy_from_slice(b"free");
    out[found.start + found.header..found.end].fill(0);
}

/// Zeroes the creation and modification times of an `mvhd`, `tkhd` or
/// `mdhd`; whether there were any. `None` when the box is too short.
fn zero_times(out: &mut [u8], found: &BmffBox) -> Option<bool> {
    let body = found.start + found.header;
    let width = match *out.get(body)? {
        0 => 4,
        1 => 8,
        _ => return None,
    };
    let times = out.get_mut(body + 4..body + 4 + 2 * width)?;
    let had = times.iter().any(|byte| *byte != 0);
    times.fill(0);
    Some(had)
}

/// Walks the children of a `moov`, `trak` or `mdia` in `start..end`.
fn clean_container(out: &mut [u8], start: usize, end: usize) -> Option<bool> {
    let mut changed = false;
    for child in boxes(out, start, end)? {
        changed |= match &child.kind {
            kind if tag_box(kind) => {
                blank(out, &child);
                true
            }
            b"trak" | b"mdia" => clean_container(out, child.start + child.header, child.end)?,
            b"mvhd" | b"tkhd" | b"mdhd" => zero_times(out, &child)?,
            _ => false,
        };
    }
    Some(changed)
}

/// Whether `bytes` opens an ISO-BMFF file: a `ftyp` box first.
pub(super) fn is_bmff(bytes: &[u8]) -> bool {
    bytes.get(4..8) == Some(b"ftyp")
}

/// `bytes` with its tags, place and times gone (see the module doc):
/// `Some(None)` when there was nothing to drop, `None` when the walk cannot
/// read it or it has no movie.
pub(super) fn strip_bmff(bytes: &[u8]) -> Option<Option<Vec<u8>>> {
    let mut out = bytes.to_vec();
    let mut changed = false;
    let mut movie = false;
    for top in boxes(bytes, 0, bytes.len())? {
        match &top.kind {
            b"moov" => {
                movie = true;
                changed |= clean_container(&mut out, top.start + top.header, top.end)?;
            }
            kind if tag_box(kind) => {
                blank(&mut out, &top);
                changed = true;
            }
            _ => {}
        }
    }
    if !movie {
        return None;
    }
    Some(changed.then_some(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bmff_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = u32::try_from(body.len() + 8)
            .unwrap()
            .to_be_bytes()
            .to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
        out
    }

    /// A version-0 `mvhd`/`tkhd`/`mdhd` body with set times.
    fn timed(extra: usize) -> Vec<u8> {
        let mut body = vec![0, 0, 0, 0];
        body.extend_from_slice(&0xd5aa_0001_u32.to_be_bytes());
        body.extend_from_slice(&0xd5aa_0002_u32.to_be_bytes());
        body.extend(std::iter::repeat_n(7, extra));
        body
    }

    /// A small MP4 with a location and a date in `moov/udta`, QuickTime keys
    /// in `moov/meta`, XMP at the top level, a track `udta` and set times,
    /// its `moov` before the media data.
    fn tagged_mp4() -> Vec<u8> {
        let place = b"\xa9xyz+52.5200+013.4050/SWARM-GPS-PRIVATE";
        let udta = bmff_box(
            b"udta",
            &[
                bmff_box(b"\xa9xyz", place),
                bmff_box(b"\xa9day", b"2026-11-12"),
            ]
            .concat(),
        );
        let meta = bmff_box(
            b"meta",
            b"com.apple.quicktime.location.ISO6709 SWARM-GPS-PRIVATE",
        );
        let mdia = bmff_box(b"mdia", &bmff_box(b"mdhd", &timed(12)));
        let trak = bmff_box(
            b"trak",
            &[
                bmff_box(b"tkhd", &timed(72)),
                mdia,
                bmff_box(b"udta", b"track SWARM-GPS-PRIVATE"),
            ]
            .concat(),
        );
        let moov = bmff_box(
            b"moov",
            &[bmff_box(b"mvhd", &timed(88)), trak, udta, meta].concat(),
        );
        [
            bmff_box(b"ftyp", b"isom\0\0\x02\0isomiso2mp41"),
            moov,
            bmff_box(b"uuid", b"XMP SWARM-GPS-PRIVATE"),
            bmff_box(b"mdat", b"the media data stays"),
        ]
        .concat()
    }

    fn holds(bytes: &[u8], needle: &[u8]) -> bool {
        bytes.windows(needle.len()).any(|window| window == needle)
    }

    #[test]
    fn a_video_loses_its_place_tags_and_times_and_keeps_every_offset() {
        let source = tagged_mp4();
        let clean = strip_bmff(&source).unwrap().unwrap();
        assert_eq!(clean.len(), source.len(), "no byte moves");
        for secret in [
            &b"SWARM-GPS-PRIVATE"[..],
            b"\xa9xyz",
            b"2026-11-12",
            b"ISO6709",
        ] {
            assert!(holds(&source, secret));
            assert!(!holds(&clean, secret), "{secret:?} stayed");
        }
        assert!(!holds(&clean, &0xd5aa_0001_u32.to_be_bytes()));
        assert!(!holds(&clean, &0xd5aa_0002_u32.to_be_bytes()));
        assert!(holds(&clean, b"the media data stays"));
        let mdat = source.len() - 28;
        assert_eq!(clean[mdat..], source[mdat..], "the media data is untouched");
        // The result still walks, and a second pass finds nothing left.
        assert_eq!(strip_bmff(&clean), Some(None));
    }

    #[test]
    fn a_video_whose_boxes_do_not_add_up_is_not_walked() {
        let mut broken = tagged_mp4();
        broken[3] = 0xff;
        assert_eq!(strip_bmff(&broken), None);
        // No movie at all.
        let no_movie = bmff_box(b"ftyp", b"isom\0\0\x02\0isom");
        assert_eq!(strip_bmff(&no_movie), None);
    }
}
