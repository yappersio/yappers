//! Audio tags out of MP3, FLAC and Ogg Vorbis/Opus before a file is sent:
//! ID3v1 and ID3v2 in MP3, Vorbis comments in FLAC and Ogg, Opus tags in
//! Ogg. The audio frames or packets are copied as they are; only the tag
//! bytes are dropped or, for Ogg, the comment packet is rewritten in place
//! of the old one and the pages after it are renumbered.
//!
//! An MP4/M4A audio file is ISO-BMFF and goes through the video walk
//! (`photo_metadata_bmff.rs`) instead.

/// A tag larger than this, or an Ogg stream with more pages or packets than
/// this, is not read: a real tag is small, and the stream must stay bounded.
const MAX_TAG_BYTES: usize = 32 * 1024 * 1024;
const MAX_OGG_PAGES: usize = 1_000_000;
const MAX_OGG_PACKETS: usize = 1_000_000;

/// Whether `bytes` opens an audio format this module strips.
pub(super) fn is_audio(bytes: &[u8]) -> bool {
    bytes.starts_with(b"ID3")
        || bytes.starts_with(b"fLaC")
        || bytes.starts_with(b"OggS")
        || mp3_frame_start(bytes)
}

/// Whether the extension names an audio or video container whose metadata
/// cannot be left behind, so a damaged header is refused rather than sent.
pub(super) fn is_audio_name(extension: &str) -> bool {
    matches!(
        extension,
        "mp3"
            | "flac"
            | "ogg"
            | "oga"
            | "opus"
            | "m4a"
            | "m4b"
            | "mp4"
            | "m4v"
            | "mov"
            | "3gp"
            | "3g2"
    )
}

/// `bytes` without tags (see the module doc): `Some(None)` when there was
/// nothing to drop, `None` when the format cannot be read safely.
pub(super) fn strip_audio(bytes: &[u8]) -> Option<Option<Vec<u8>>> {
    if bytes.starts_with(b"ID3") || mp3_frame_start(bytes) {
        strip_mp3(bytes)
    } else if bytes.starts_with(b"fLaC") {
        strip_flac(bytes)
    } else if bytes.starts_with(b"OggS") {
        strip_ogg(bytes)
    } else {
        Some(None)
    }
}

/// Whether `bytes` begins with an MPEG audio frame header (11 set sync bits
/// and a version/layer pair that is defined).
fn mp3_frame_start(bytes: &[u8]) -> bool {
    bytes.len() >= 2 && bytes[0] == 0xff && bytes[1] & 0xe0 == 0xe0 && bytes[1] & 0x18 != 0x08
}

fn syncsafe(bytes: &[u8]) -> Option<usize> {
    let header: [u8; 4] = bytes.get(..4)?.try_into().ok()?;
    if header.iter().any(|byte| byte & 0x80 != 0) {
        return None;
    }
    Some(
        (usize::from(header[0]) << 21)
            | (usize::from(header[1]) << 14)
            | (usize::from(header[2]) << 7)
            | usize::from(header[3]),
    )
}

/// `None` when an ID3 tag's declared size does not fit; `Some(None)` when
/// the file has no tag.
fn strip_mp3(bytes: &[u8]) -> Option<Option<Vec<u8>>> {
    let mut start = 0;
    let mut stripped = false;
    while bytes
        .get(start..)
        .is_some_and(|rest| rest.starts_with(b"ID3"))
    {
        let header = bytes.get(start..start + 10)?;
        if !(2..=4).contains(&header[3]) || header[4] == 0xff {
            return None;
        }
        let size = syncsafe(&header[6..10])?;
        let footer = if header[3] == 4 && header[5] & 0x10 != 0 {
            10
        } else {
            0
        };
        let end = start
            .checked_add(10)?
            .checked_add(size)?
            .checked_add(footer)?;
        if end > bytes.len() || size > MAX_TAG_BYTES {
            return None;
        }
        start = end;
        stripped = true;
    }
    let mut end = bytes.len();
    if end >= 128 && bytes.get(end - 128..end - 125) == Some(b"TAG") {
        end -= 128;
        stripped = true;
        if end >= 227 && bytes.get(end - 227..end - 224) == Some(b"TAG+") {
            end -= 227;
        }
    }
    if !stripped {
        return Some(None);
    }
    Some(Some(bytes[start..end].to_vec()))
}

fn flac_len(header: &[u8]) -> Option<usize> {
    let bytes: [u8; 3] = header.get(1..4)?.try_into().ok()?;
    Some((usize::from(bytes[0]) << 16) | (usize::from(bytes[1]) << 8) | usize::from(bytes[2]))
}

/// `None` when the FLAC metadata chain does not add up; `Some(None)` when
/// there is no Vorbis comment block.
fn strip_flac(bytes: &[u8]) -> Option<Option<Vec<u8>>> {
    let mut out = Vec::with_capacity(bytes.len());
    out.extend_from_slice(b"fLaC");
    let mut at = 4;
    let mut first = true;
    let mut stripped = false;
    let mut last_kept_header = None;
    loop {
        let header = bytes.get(at..at + 4)?;
        let is_last = header[0] & 0x80 != 0;
        let kind = header[0] & 0x7f;
        let length = flac_len(header)?;
        if length > MAX_TAG_BYTES {
            return None;
        }
        let end = at.checked_add(4)?.checked_add(length)?;
        let block = bytes.get(at..end)?;
        if first && (kind != 0 || length != 34) {
            return None;
        }
        first = false;
        if kind == 4 {
            stripped = true;
        } else {
            last_kept_header = Some(out.len());
            out.extend_from_slice(block);
        }
        at = end;
        if is_last {
            break;
        }
    }
    let audio = bytes.get(at..)?;
    if !stripped {
        return Some(None);
    }
    let last = last_kept_header?;
    out[last] |= 0x80;
    out.extend_from_slice(audio);
    Some(Some(out))
}

/// One Ogg page: where its raw bytes are, its header fields and its lacing
/// table.
struct Page {
    start: usize,
    end: usize,
    flags: u8,
    serial: u32,
    sequence: u32,
    body: Vec<u8>,
    segments: Vec<u8>,
}

/// A completed Ogg packet and the page and lacing slot it ended on.
struct Packet {
    data: Vec<u8>,
    end_page: usize,
    end_segment: usize,
}

fn le_u32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

/// Ogg's CRC: polynomial 0x04c11db7, not reflected, no final xor.
fn ogg_crc_update(mut crc: u32, bytes: &[u8]) -> u32 {
    for byte in bytes {
        crc ^= u32::from(*byte) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 {
                (crc << 1) ^ 0x04c1_1db7
            } else {
                crc << 1
            };
        }
    }
    crc
}

fn ogg_crc(bytes: &[u8]) -> u32 {
    ogg_crc_update(0, bytes)
}

fn ogg_pages(bytes: &[u8]) -> Option<Vec<Page>> {
    let mut pages = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        if pages.len() >= MAX_OGG_PAGES {
            return None;
        }
        let header = bytes.get(at..at + 27)?;
        if &header[..4] != b"OggS" || header[4] != 0 {
            return None;
        }
        let flags = header[5];
        let serial = le_u32(header, 14)?;
        let sequence = le_u32(header, 18)?;
        let checksum = le_u32(header, 22)?;
        let count = usize::from(header[26]);
        let table = bytes.get(at + 27..at + 27 + count)?;
        let body_len = table
            .iter()
            .try_fold(0_usize, |sum, value| sum.checked_add(usize::from(*value)))?;
        let body_start = at + 27 + count;
        let end = body_start.checked_add(body_len)?;
        let page = bytes.get(at..end)?;
        let mut header = page.get(..27)?.to_vec();
        header[22..26].fill(0);
        let crc = ogg_crc_update(ogg_crc(&header), page.get(27..)?);
        if crc != checksum {
            return None;
        }
        pages.push(Page {
            start: at,
            end,
            flags,
            serial,
            sequence,
            body: bytes.get(body_start..end)?.to_vec(),
            segments: table.to_vec(),
        });
        at = end;
    }
    Some(pages)
}

/// The packets in page order. A page that starts a continuation without one
/// before it, or ends one without a following page, is refused.
fn ogg_packets(pages: &[Page]) -> Option<Vec<Packet>> {
    let mut packets = Vec::new();
    let mut current = Vec::new();
    let mut continuing = false;
    for (page_index, page) in pages.iter().enumerate() {
        let page_continues = page.flags & 0x01 != 0;
        if page_continues != continuing {
            return None;
        }
        let mut body_at = 0;
        for (segment, lacing) in page.segments.iter().enumerate() {
            let length = usize::from(*lacing);
            current.extend_from_slice(page.body.get(body_at..body_at + length)?);
            body_at += length;
            if *lacing < 255 {
                if packets.len() >= MAX_OGG_PACKETS {
                    return None;
                }
                packets.push(Packet {
                    data: std::mem::take(&mut current),
                    end_page: page_index,
                    end_segment: segment,
                });
                continuing = false;
            } else {
                continuing = true;
            }
        }
        if body_at != page.body.len() {
            return None;
        }
    }
    if continuing || !current.is_empty() {
        return None;
    }
    Some(packets)
}

fn append_page(
    out: &mut Vec<u8>,
    flags: u8,
    serial: u32,
    sequence: u32,
    segments: &[u8],
    body: &[u8],
) -> Option<()> {
    let start = out.len();
    out.extend_from_slice(b"OggS");
    out.push(0);
    out.push(flags);
    out.extend_from_slice(&0_u64.to_le_bytes());
    out.extend_from_slice(&serial.to_le_bytes());
    out.extend_from_slice(&sequence.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.push(u8::try_from(segments.len()).ok()?);
    out.extend_from_slice(segments);
    out.extend_from_slice(body);
    let crc = ogg_crc(out.get(start..)?);
    out[start + 22..start + 26].copy_from_slice(&crc.to_le_bytes());
    Some(())
}

/// Writes one packet as one or more pages, with `bos` on its first page.
fn append_packet(
    out: &mut Vec<u8>,
    packet: &[u8],
    serial: u32,
    sequence: &mut u32,
    bos: bool,
) -> Option<()> {
    let mut laces = Vec::new();
    let mut at = 0;
    while packet.len() - at >= 255 {
        laces.push((255_u8, at));
        at += 255;
    }
    laces.push((u8::try_from(packet.len() - at).ok()?, at));
    let mut index = 0;
    let mut first = true;
    while index < laces.len() {
        let take = (laces.len() - index).min(255);
        let mut segments = Vec::with_capacity(take);
        let mut body = Vec::new();
        for (length, start) in &laces[index..index + take] {
            segments.push(*length);
            body.extend_from_slice(packet.get(*start..*start + usize::from(*length))?);
        }
        let flags =
            (if bos && first { 0x02 } else { 0x00 }) | (if index > 0 { 0x01 } else { 0x00 });
        append_page(out, flags, serial, *sequence, &segments, &body)?;
        *sequence = sequence.checked_add(1)?;
        index += take;
        first = false;
    }
    Some(())
}

/// The tag packet of a Vorbis comment header, emptied, or `None` when its
/// layout does not add up. `Some(None)` means it has no user comments.
fn clean_vorbis_comment(packet: &[u8]) -> Option<Option<Vec<u8>>> {
    let mut at = 7;
    let vendor_len = usize::try_from(le_u32(packet, at)?).ok()?;
    at += 4;
    let vendor = packet.get(at..at + vendor_len)?;
    at += vendor_len;
    let count = usize::try_from(le_u32(packet, at)?).ok()?;
    at += 4;
    if count > 100_000 {
        return None;
    }
    for _ in 0..count {
        let length = usize::try_from(le_u32(packet, at)?).ok()?;
        at += 4;
        packet.get(at..at + length)?;
        at += length;
    }
    if packet.get(at) != Some(&1) || at + 1 != packet.len() {
        return None;
    }
    if count == 0 {
        return Some(None);
    }
    let mut clean = packet.get(..7)?.to_vec();
    clean.extend_from_slice(&u32::try_from(vendor_len).ok()?.to_le_bytes());
    clean.extend_from_slice(vendor);
    clean.extend_from_slice(&0_u32.to_le_bytes());
    clean.push(1);
    Some(Some(clean))
}

/// The OpusTags packet with its comments and trailing binary metadata gone.
fn clean_opus_tags(packet: &[u8]) -> Option<Option<Vec<u8>>> {
    let mut at = 8;
    let vendor_len = usize::try_from(le_u32(packet, at)?).ok()?;
    at += 4;
    let vendor = packet.get(at..at + vendor_len)?;
    at += vendor_len;
    let count = usize::try_from(le_u32(packet, at)?).ok()?;
    at += 4;
    if count > 100_000 {
        return None;
    }
    for _ in 0..count {
        let length = usize::try_from(le_u32(packet, at)?).ok()?;
        at += 4;
        packet.get(at..at + length)?;
        at += length;
    }
    if count == 0 && at == packet.len() {
        return Some(None);
    }
    let mut clean = packet.get(..8)?.to_vec();
    clean.extend_from_slice(&u32::try_from(vendor_len).ok()?.to_le_bytes());
    clean.extend_from_slice(vendor);
    clean.extend_from_slice(&0_u32.to_le_bytes());
    Some(Some(clean))
}

/// Copies the audio pages, renumbering them after the rewritten header pages.
fn copy_audio_pages(
    out: &mut Vec<u8>,
    bytes: &[u8],
    pages: &[Page],
    from: usize,
    first_sequence: u32,
) -> Option<()> {
    for (index, page) in pages.iter().enumerate().skip(from) {
        let mut raw = bytes.get(page.start..page.end)?.to_vec();
        if raw.get(5)? & 0x01 != 0 {
            return None;
        }
        let sequence = first_sequence.checked_add(u32::try_from(index - from).ok()?)?;
        raw[18..22].copy_from_slice(&sequence.to_le_bytes());
        raw[22..26].fill(0);
        let crc = ogg_crc(&raw);
        raw[22..26].copy_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&raw);
    }
    Some(())
}

/// `None` when the Ogg stream cannot be read; `Some(None)` when it is not
/// Vorbis or Opus, or has no comments.
fn strip_ogg(bytes: &[u8]) -> Option<Option<Vec<u8>>> {
    let pages = ogg_pages(bytes)?;
    if pages.is_empty() || pages[0].flags & 0x02 == 0 || pages.last()?.flags & 0x04 == 0 {
        return None;
    }
    let serial = pages[0].serial;
    for (index, page) in pages.iter().enumerate() {
        if page.serial != serial
            || page.sequence != u32::try_from(index).ok()?
            || (index > 0 && page.flags & 0x02 != 0)
        {
            return None;
        }
    }
    let packets = ogg_packets(&pages)?;
    let first = packets.first()?.data.as_slice();
    let header_count = if first.starts_with(b"\x01vorbis") {
        if !packets.get(1)?.data.starts_with(b"\x03vorbis")
            || !packets.get(2)?.data.starts_with(b"\x05vorbis")
        {
            return None;
        }
        3
    } else if first.starts_with(b"OpusHead") {
        if !packets.get(1)?.data.starts_with(b"OpusTags") {
            return None;
        }
        2
    } else {
        return Some(None);
    };
    if packets.len() < header_count {
        return None;
    }
    let last_header = &pages[packets[header_count - 1].end_page];
    if packets[header_count - 1].end_segment + 1 != last_header.segments.len() {
        return None;
    }
    let comment = if header_count == 3 {
        clean_vorbis_comment(&packets[1].data)?
    } else {
        clean_opus_tags(&packets[1].data)?
    };
    let Some(comment) = comment else {
        return Some(None);
    };
    let mut out = Vec::with_capacity(bytes.len());
    let mut sequence = 0_u32;
    for (index, packet) in packets.iter().take(header_count).enumerate() {
        let packet = if index == 1 { &comment } else { &packet.data };
        append_packet(&mut out, packet, serial, &mut sequence, index == 0)?;
    }
    copy_audio_pages(
        &mut out,
        bytes,
        &pages,
        packets[header_count - 1].end_page + 1,
        sequence,
    )?;
    Some(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &[u8] = b"SWARM-AUDIO-AUTHOR";

    fn holds(bytes: &[u8], needle: &[u8]) -> bool {
        bytes.windows(needle.len()).any(|window| window == needle)
    }

    fn frames() -> Vec<u8> {
        let mut audio = b"\xff\xfb\x90\x64the audio frames stay".to_vec();
        audio.extend_from_slice(b"SWARM-AUDIO-FRAME-DATA");
        audio
    }

    fn id3v2() -> Vec<u8> {
        let mut body = b"TIT2\x00\x00\x00\x13\x00\x00".to_vec();
        body.extend_from_slice(SECRET);
        let size = body.len();
        let mut tag = b"ID3\x04\x00\x00".to_vec();
        tag.extend_from_slice(&[
            ((size >> 21) & 0x7f) as u8,
            ((size >> 14) & 0x7f) as u8,
            ((size >> 7) & 0x7f) as u8,
            (size & 0x7f) as u8,
        ]);
        tag.extend_from_slice(&body);
        tag
    }

    #[test]
    fn mp3_loses_its_id3_tags_and_keeps_every_audio_byte() {
        let audio = frames();
        let mut tagged = id3v2();
        tagged.extend_from_slice(&audio);
        let mut v1 = b"TAG".to_vec();
        v1.extend_from_slice(SECRET);
        v1.resize(128, 0);
        tagged.extend_from_slice(&v1);
        assert!(holds(&tagged, SECRET));
        let clean = strip_mp3(&tagged).unwrap().unwrap();
        assert_eq!(clean, audio);
        assert!(!holds(&clean, SECRET));
        assert_eq!(strip_mp3(&audio), Some(None));
    }

    #[test]
    fn an_mp3_tag_size_past_the_file_is_refused() {
        let mut broken = id3v2();
        broken[6] = 0x7f;
        broken[7] = 0x7f;
        broken[8] = 0x7f;
        broken[9] = 0x7f;
        assert_eq!(strip_mp3(&broken), None);
    }

    fn flac_block(kind: u8, last: bool, body: &[u8]) -> Vec<u8> {
        let mut block = vec![(if last { 0x80 } else { 0 }) | kind];
        let length = body.len();
        block.extend_from_slice(&[
            ((length >> 16) & 0xff) as u8,
            ((length >> 8) & 0xff) as u8,
            (length & 0xff) as u8,
        ]);
        block.extend_from_slice(body);
        block
    }

    fn flac() -> Vec<u8> {
        let mut comment = 4_u32.to_le_bytes().to_vec();
        comment.extend_from_slice(b"test");
        comment.extend_from_slice(&1_u32.to_le_bytes());
        let entry = SECRET.to_vec();
        comment.extend_from_slice(&u32::try_from(entry.len()).unwrap().to_le_bytes());
        comment.extend_from_slice(&entry);
        let mut streaminfo = vec![0; 34];
        streaminfo[0..2].copy_from_slice(&4096_u16.to_be_bytes());
        [
            b"fLaC".to_vec(),
            flac_block(0, false, &streaminfo),
            flac_block(4, false, &comment),
            flac_block(1, true, b"padding stays"),
            frames(),
        ]
        .concat()
    }

    #[test]
    fn flac_loses_its_vorbis_comment_and_keeps_other_blocks_and_audio() {
        let source = flac();
        let clean = strip_flac(&source).unwrap().unwrap();
        assert!(!holds(&clean, SECRET));
        assert!(holds(&clean, b"padding stays"));
        assert!(clean.ends_with(&frames()));
        // The last kept block now carries the last-block flag and the audio
        // starts right after it.
        assert_eq!(clean[4] & 0x80, 0);
        assert_eq!(strip_flac(&clean), Some(None));
    }

    fn ogg_page(flags: u8, serial: u32, sequence: u32, segments: &[u8], body: &[u8]) -> Vec<u8> {
        let mut page = b"OggS\0".to_vec();
        page.push(flags);
        page.extend_from_slice(&0_u64.to_le_bytes());
        page.extend_from_slice(&serial.to_le_bytes());
        page.extend_from_slice(&sequence.to_le_bytes());
        page.extend_from_slice(&[0; 4]);
        page.push(u8::try_from(segments.len()).unwrap());
        page.extend_from_slice(segments);
        page.extend_from_slice(body);
        let crc = ogg_crc(&page);
        page[22..26].copy_from_slice(&crc.to_le_bytes());
        page
    }

    fn comment_packet() -> Vec<u8> {
        let mut packet = b"\x03vorbis".to_vec();
        packet.extend_from_slice(&4_u32.to_le_bytes());
        packet.extend_from_slice(b"test");
        packet.extend_from_slice(&1_u32.to_le_bytes());
        packet.extend_from_slice(&u32::try_from(SECRET.len()).unwrap().to_le_bytes());
        packet.extend_from_slice(SECRET);
        packet.push(1);
        packet
    }

    fn lacing(length: usize) -> Vec<u8> {
        let mut laces = vec![255; length / 255];
        laces.push((length % 255) as u8);
        laces
    }

    fn ogg_vorbis() -> Vec<u8> {
        let mut identification = b"\x01vorbis".to_vec();
        identification.resize(30, 0);
        let mut stream = ogg_page(0x02, 7, 0, &[30], &identification);
        let comment = comment_packet();
        stream.extend(ogg_page(0, 7, 1, &lacing(comment.len()), &comment));
        let setup = b"\x05vorbis\0\0\0".to_vec();
        stream.extend(ogg_page(0, 7, 2, &[setup.len() as u8], &setup));
        stream.extend(ogg_page(0x04, 7, 3, &[9], &frames()[..9]));
        stream
    }

    #[test]
    fn ogg_vorbis_loses_its_comments_and_keeps_the_audio_packet() {
        let source = ogg_vorbis();
        let clean = strip_ogg(&source).unwrap().unwrap();
        assert!(!holds(&clean, SECRET));
        let pages = ogg_pages(&clean).unwrap();
        let packets = ogg_packets(&pages).unwrap();
        assert_eq!(packets.len(), 4);
        assert_eq!(packets[3].data, frames()[..9].to_vec());
        assert!(packets[0].data.starts_with(b"\x01vorbis"));
        assert_eq!(strip_ogg(&clean), Some(None));
    }

    fn opus_tags() -> Vec<u8> {
        let mut packet = b"OpusTags".to_vec();
        packet.extend_from_slice(&4_u32.to_le_bytes());
        packet.extend_from_slice(b"test");
        packet.extend_from_slice(&1_u32.to_le_bytes());
        packet.extend_from_slice(&u32::try_from(SECRET.len()).unwrap().to_le_bytes());
        packet.extend_from_slice(SECRET);
        packet
    }

    #[test]
    fn opus_loses_its_tags_and_keeps_the_audio_packet() {
        let first = {
            let mut head = b"OpusHead".to_vec();
            head.extend_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]);
            head
        };
        let tags = opus_tags();
        let mut source = ogg_page(0x02, 9, 0, &[first.len() as u8], &first);
        source.extend(ogg_page(0, 9, 1, &[tags.len() as u8], &tags));
        source.extend(ogg_page(0x04, 9, 2, &[9], &frames()[..9]));
        let clean = strip_ogg(&source).unwrap().unwrap();
        assert!(!holds(&clean, SECRET));
        let packets = ogg_packets(&ogg_pages(&clean).unwrap()).unwrap();
        assert_eq!(packets.len(), 3);
        assert_eq!(packets[2].data, frames()[..9].to_vec());
        assert_eq!(strip_ogg(&clean), Some(None));
    }

    #[test]
    fn a_broken_ogg_page_or_a_comment_that_does_not_add_up_is_refused() {
        let mut broken = ogg_vorbis();
        broken[22] ^= 0xff;
        assert_eq!(strip_ogg(&broken), None);
        let mut short = ogg_vorbis();
        short.truncate(short.len() - 3);
        assert_eq!(strip_ogg(&short), None);
        // A Vorbis stream whose comment packet claims more bytes than it has.
        let mut bad = comment_packet();
        bad[10] = 0xff;
        let mut identification = b"\x01vorbis".to_vec();
        identification.resize(30, 0);
        let mut stream = ogg_page(0x02, 7, 0, &[30], &identification);
        stream.extend(ogg_page(0, 7, 1, &lacing(bad.len()), &bad));
        let setup = b"\x05vorbis\0\0\0".to_vec();
        stream.extend(ogg_page(0, 7, 2, &[setup.len() as u8], &setup));
        stream.extend(ogg_page(0x04, 7, 3, &[9], &frames()[..9]));
        assert_eq!(strip_ogg(&stream), None);
    }
}
