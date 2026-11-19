//! Document metadata out of a PDF before it is sent: the Info dictionary
//! (author, creator, producer, title, dates, custom keys) and the document
//! XMP metadata stream. The file is rewritten whole by `lopdf`, so an
//! incremental update's old revisions, their Info dictionaries and their XMP
//! streams do not survive either.
//!
//! The rewrite is deliberately conservative. It runs on its own thread with a
//! fixed stack, a total input budget, a decoded-object budget and an object
//! bound; a panic or any parse doubt is `CannotStrip`, never a guess. An
//! encrypted or signed PDF is refused: a rewrite would invalidate the
//! signature. Embedded files and JavaScript stay: they are content, not
//! metadata.

use std::{
    cell::RefCell,
    collections::BTreeSet,
    io::{self, Write},
    panic::{AssertUnwindSafe, catch_unwind},
    thread,
};

use lopdf::{Dictionary, Document, LoadOptions, Object, ObjectId};

/// Larger inputs are refused: a PDF this large is not a chat attachment.
const MAX_INPUT_BYTES: usize = 256 * 1024 * 1024;
/// The object bound covers the xref table and every packed object.
const MAX_OBJECTS: usize = 200_000;
/// Real documents pack objects into a few dozen streams; thousands of them
/// is a crafted `/Length` chain, not a document.
const MAX_OBJECT_STREAMS: usize = 1024;
/// One object or xref stream may not decode to more than this.
const MAX_DECODED_STREAM: usize = 16 * 1024 * 1024;
/// All decoded object data together may not exceed this, so many streams
/// cannot each spend the per-stream bound.
const MAX_DECODED_TOTAL: usize = 64 * 1024 * 1024;
/// A rewritten file may grow by this much beyond four times its input.
const MAX_OUTPUT_OVERHEAD: usize = 16 * 1024 * 1024;
const MAX_DEPTH: usize = 128;
/// `lopdf` bounds its own parser depth; the explicit stack leaves room for
/// its object and page-tree walks on top.
const STACK_BYTES: usize = 16 * 1024 * 1024;

/// Whether `bytes` opens a PDF.
pub(super) fn is_pdf(bytes: &[u8]) -> bool {
    bytes.starts_with(b"%PDF-")
}

pub(super) fn is_pdf_name(extension: &str) -> bool {
    extension == "pdf"
}

/// `None` when the PDF cannot be read safely; `Some(None)` when it has no
/// document metadata to remove.
pub(super) fn strip_pdf(bytes: &[u8]) -> Option<Option<Vec<u8>>> {
    if bytes.len() > MAX_INPUT_BYTES || !within_object_stream_bound(bytes) {
        return None;
    }
    let input = bytes.to_vec();
    let worker = thread::Builder::new()
        .name("pdf-strip".to_owned())
        .stack_size(STACK_BYTES)
        .spawn(move || {
            catch_unwind(AssertUnwindSafe(|| strip_inner(&input)))
                .ok()
                .flatten()
        })
        .ok()?;
    worker.join().ok()?
}

/// Counts the `/ObjStm` markers before the parser sees the file, so a crafted
/// chain of thousands of object streams is refused up front.
fn within_object_stream_bound(bytes: &[u8]) -> bool {
    let marker: &[u8] = b"/ObjStm";
    bytes
        .windows(marker.len())
        .filter(|window| *window == marker)
        .take(MAX_OBJECT_STREAMS + 1)
        .count()
        <= MAX_OBJECT_STREAMS
}

fn strip_inner(bytes: &[u8]) -> Option<Option<Vec<u8>>> {
    let mut document = load(bytes)?;
    if document.xref_recovery.is_some()
        || document.is_encrypted()
        || document.was_encrypted()
        || document.trailer.has(b"Encrypt")
    {
        return None;
    }
    if document.objects.len() > MAX_OBJECTS || contains_signature(&document) {
        return None;
    }

    let mut changed = document.revision_count() > 1;
    changed |= remove_info(&mut document)?;
    changed |= remove_metadata_objects(&mut document)?;
    if !changed {
        return Some(None);
    }

    for key in [b"Prev".as_slice(), b"XRefStm".as_slice()] {
        document.trailer.remove(key);
    }
    document.prune_objects();
    if document.objects.len() > MAX_OBJECTS {
        return None;
    }
    let pages = page_stream_hashes(&document)?;
    let limit = bytes
        .len()
        .saturating_mul(4)
        .saturating_add(MAX_OUTPUT_OVERHEAD);
    let mut writer = LimitedWriter::new(limit);
    document.save_to(&mut writer).ok()?;
    let clean = writer.into_inner();
    let written = load(&clean)?;
    if written.objects.len() > MAX_OBJECTS
        || written.is_encrypted()
        || written.was_encrypted()
        || page_stream_hashes(&written)? != pages
    {
        return None;
    }
    Some(Some(clean))
}

fn load_options() -> LoadOptions {
    LoadOptions {
        strict: true,
        max_decompressed_size: Some(MAX_DECODED_STREAM),
        filter: Some(count_object),
        ..LoadOptions::default()
    }
}

fn load(bytes: &[u8]) -> Option<Document> {
    begin_budget();
    let document = Document::load_mem_with_options(bytes, load_options()).ok();
    let exceeded = budget_exceeded();
    end_budget();
    if exceeded {
        return None;
    }
    let document = document?;
    (document.objects.len() <= MAX_OBJECTS).then_some(document)
}

/// The trailer `/Info` dictionary leaves no author behind. When the same
/// object is also part of the document's structure (`/Pages`, `/Root`, a
/// page), removing it would break the file, so the whole strip is refused.
fn remove_info(document: &mut Document) -> Option<bool> {
    let Some(info) = document.trailer.get(b"Info").ok().cloned() else {
        return Some(false);
    };
    document.trailer.remove(b"Info");
    let Object::Reference(id) = info else {
        return Some(true);
    };
    if reachable_from_catalog(document, id)? {
        return None;
    }
    match document.objects.get_mut(&id) {
        Some(Object::Dictionary(dict)) => *dict = Dictionary::new(),
        Some(_) => return None,
        None => {}
    }
    Some(true)
}

/// Every object whose `/Type` is `/Metadata` is removed, and every reference
/// to one (including an inline dictionary under a custom key) becomes null,
/// so no dangling reference or XMP bytes are written.
fn remove_metadata_objects(document: &mut Document) -> Option<bool> {
    let metadata: BTreeSet<ObjectId> = document
        .objects
        .iter()
        .filter(|(_, object)| is_metadata_object(object))
        .map(|(id, _)| *id)
        .collect();
    let mut changed = false;
    for object in document.objects.values_mut() {
        strip_metadata_refs(object, &metadata, 0, &mut changed)?;
    }
    for id in &metadata {
        document.objects.remove(id);
        changed = true;
    }
    Some(changed)
}

fn is_metadata_object(object: &Object) -> bool {
    match object {
        Object::Dictionary(dict) => dict.has_type(b"Metadata"),
        Object::Stream(stream) => stream.dict.has_type(b"Metadata"),
        _ => false,
    }
}

fn strip_metadata_refs(
    object: &mut Object,
    metadata: &BTreeSet<ObjectId>,
    depth: usize,
    changed: &mut bool,
) -> Option<()> {
    if depth > MAX_DEPTH {
        return None;
    }
    if is_metadata_object(object) {
        *object = Object::Null;
        *changed = true;
        return Some(());
    }
    match object {
        Object::Reference(id) if metadata.contains(id) => {
            *object = Object::Null;
            *changed = true;
        }
        Object::Array(items) => {
            for item in items {
                strip_metadata_refs(item, metadata, depth + 1, changed)?;
            }
        }
        Object::Dictionary(dict) => {
            for (key, value) in dict.iter_mut() {
                if key.as_slice() == b"Metadata" {
                    if !matches!(value, Object::Null) {
                        *value = Object::Null;
                        *changed = true;
                    }
                    continue;
                }
                strip_metadata_refs(value, metadata, depth + 1, changed)?;
            }
        }
        Object::Stream(stream) => {
            for (key, value) in stream.dict.iter_mut() {
                if key.as_slice() == b"Metadata" {
                    if !matches!(value, Object::Null) {
                        *value = Object::Null;
                        *changed = true;
                    }
                    continue;
                }
                strip_metadata_refs(value, metadata, depth + 1, changed)?;
            }
        }
        _ => {}
    }
    Some(())
}

/// Whether `target` is reachable from the catalog through any key. The
/// trailer `/Info` is not part of the walk.
fn reachable_from_catalog(document: &Document, target: ObjectId) -> Option<bool> {
    let root = document.trailer.get(b"Root").ok()?.as_reference().ok()?;
    let mut seen = BTreeSet::new();
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        if id == target {
            return Some(true);
        }
        if !seen.insert(id) {
            continue;
        }
        let Some(object) = document.objects.get(&id) else {
            continue;
        };
        collect_refs(object, 0, &mut stack)?;
    }
    Some(false)
}

fn collect_refs(object: &Object, depth: usize, stack: &mut Vec<ObjectId>) -> Option<()> {
    if depth > MAX_DEPTH {
        return None;
    }
    match object {
        Object::Reference(id) => stack.push(*id),
        Object::Array(items) => {
            for item in items {
                collect_refs(item, depth + 1, stack)?;
            }
        }
        Object::Dictionary(dict) => {
            for value in dict.iter().map(|(_, value)| value) {
                collect_refs(value, depth + 1, stack)?;
            }
        }
        Object::Stream(stream) => {
            for value in stream.dict.iter().map(|(_, value)| value) {
                collect_refs(value, depth + 1, stack)?;
            }
        }
        _ => {}
    }
    Some(())
}

/// Any signature field, signature dictionary, `/ByteRange` or certification
/// `/Perms` means a rewrite would invalidate a signature: refuse.
fn contains_signature(document: &Document) -> bool {
    signature_value(&Object::Dictionary(document.trailer.clone()), 0)
        || document
            .objects
            .values()
            .any(|object| signature_value(object, 0))
}

fn signature_value(object: &Object, depth: usize) -> bool {
    if depth > MAX_DEPTH {
        return true;
    }
    match object {
        Object::Dictionary(dict) => {
            signed_dictionary(dict)
                || dict
                    .iter()
                    .any(|(_, value)| signature_value(value, depth + 1))
        }
        Object::Stream(stream) => {
            signed_dictionary(&stream.dict)
                || stream
                    .dict
                    .iter()
                    .any(|(_, value)| signature_value(value, depth + 1))
        }
        Object::Array(items) => items.iter().any(|item| signature_value(item, depth + 1)),
        _ => false,
    }
}

fn signed_dictionary(dict: &Dictionary) -> bool {
    if dict.has(b"ByteRange") || dict.has(b"Sig") {
        return true;
    }
    if [b"Type".as_slice(), b"FT".as_slice(), b"Subtype".as_slice()]
        .iter()
        .any(|key| dict.get(key).ok().and_then(|object| object.as_name().ok()) == Some(b"Sig"))
    {
        return true;
    }
    dict.get(b"Perms")
        .ok()
        .and_then(|object| object.as_dict().ok())
        .is_some_and(|perms| perms.has(b"DocMDP"))
}

/// The raw bytes of every page content stream, in page order. A rewrite must
/// keep them byte for byte.
fn page_stream_hashes(document: &Document) -> Option<Vec<[u8; 32]>> {
    let mut hashes = Vec::new();
    for (_, page) in document.get_pages() {
        for id in document.get_page_contents(page) {
            let stream = document.get_object(id).ok()?.as_stream().ok()?;
            hashes.push(*blake3::hash(&stream.content).as_bytes());
        }
    }
    Some(hashes)
}

/// Counts objects and the decoded object data the loader keeps. `FilterFunc`
/// is a plain function pointer, so the budget lives on the worker thread.
struct Budget {
    remaining: usize,
    objects: usize,
    exceeded: bool,
}

thread_local! {
    static BUDGET: RefCell<Option<Budget>> = const { RefCell::new(None) };
}

fn begin_budget() {
    BUDGET.with(|budget| {
        *budget.borrow_mut() = Some(Budget {
            remaining: MAX_DECODED_TOTAL,
            objects: 0,
            exceeded: false,
        });
    });
}

fn budget_exceeded() -> bool {
    BUDGET.with(|budget| {
        budget
            .borrow()
            .as_ref()
            .is_none_or(|budget| budget.exceeded)
    })
}

fn end_budget() {
    BUDGET.with(|budget| *budget.borrow_mut() = None);
}

fn count_object(id: ObjectId, object: &mut Object) -> Option<(ObjectId, Object)> {
    // The reader keeps the mutated object for ordinary objects but uses the
    // returned object for members of an object stream. A stream is never an
    // object-stream member, so returning null for one avoids copying a large
    // payload the ordinary-object path ignores anyway.
    let returned = if matches!(&*object, Object::Stream(_)) {
        Object::Null
    } else {
        object.clone()
    };
    let exceeded = BUDGET.with(|budget| {
        let mut budget = budget.borrow_mut();
        let Some(budget) = budget.as_mut() else {
            return false;
        };
        budget.objects += 1;
        if budget.objects > MAX_OBJECTS {
            budget.exceeded = true;
            return true;
        }
        // Stream payloads are input bytes, not decoded output; object and
        // xref stream members are counted as the objects they decode to.
        let packed = matches!(
            &*object,
            Object::Stream(stream)
                if stream.dict.has_type(b"ObjStm") || stream.dict.has_type(b"XRef")
        );
        let size = if packed { 0 } else { object_size(object, 0) };
        if size > budget.remaining {
            budget.exceeded = true;
            return true;
        }
        budget.remaining -= size;
        false
    });
    if exceeded { None } else { Some((id, returned)) }
}

fn object_size(object: &Object, depth: usize) -> usize {
    if depth > MAX_DEPTH {
        return usize::MAX / 2;
    }
    match object {
        Object::Null | Object::Boolean(_) => 1,
        Object::Integer(_) | Object::Real(_) | Object::Reference(_) => 16,
        Object::Name(name) | Object::String(name, _) => name.len(),
        Object::Array(items) => items.iter().fold(8, |sum, item| {
            sum.saturating_add(object_size(item, depth + 1))
        }),
        Object::Dictionary(dict) => dict.iter().fold(0, |sum, (key, value)| {
            sum.saturating_add(key.len())
                .saturating_add(object_size(value, depth + 1))
        }),
        Object::Stream(stream) => stream.dict.iter().fold(0, |sum, (key, value)| {
            sum.saturating_add(key.len())
                .saturating_add(object_size(value, depth + 1))
        }),
    }
}

/// A writer that refuses to build a document past `limit` bytes instead of
/// allocating it first and checking afterwards.
struct LimitedWriter {
    bytes: Vec<u8>,
    limit: usize,
}

impl LimitedWriter {
    fn new(limit: usize) -> Self {
        Self {
            bytes: Vec::new(),
            limit,
        }
    }

    fn into_inner(self) -> Vec<u8> {
        self.bytes
    }
}

impl Write for LimitedWriter {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        if self.bytes.len().saturating_add(buffer.len()) > self.limit {
            return Err(io::Error::other("PDF output exceeds its budget"));
        }
        self.bytes.extend_from_slice(buffer);
        Ok(buffer.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    const SECRET: &[u8] = b"SWARM-DOC-AUTHOR";

    fn holds(bytes: &[u8], needle: &[u8]) -> bool {
        bytes.windows(needle.len()).any(|window| window == needle)
    }

    fn stream(dict: &[u8], data: &[u8]) -> Vec<u8> {
        let mut object = b"<< ".to_vec();
        object.extend_from_slice(dict);
        object.extend_from_slice(format!("/Length {}\n>>\nstream\n", data.len()).as_bytes());
        object.extend_from_slice(data);
        object.extend_from_slice(b"\nendstream");
        object
    }

    fn build_pdf() -> Vec<u8> {
        let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
        let page = b"BT /F1 12 Tf (Hello) Tj ET";
        let xmp = b"<x:xmpmeta>SWARM-DOC-AUTHOR</x:xmpmeta>";
        let objects: [(u32, Vec<u8>); 6] = [
            (1, b"<< /Type /Catalog /Pages 2 0 R /Metadata 6 0 R >>".to_vec()),
            (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
            (
                3,
                b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R >>"
                    .to_vec(),
            ),
            (4, stream(b"", page)),
            (
                5,
                b"<< /Author (SWARM-DOC-AUTHOR) /Creator (SWARM-DOC-AUTHOR) /Title (SWARM-DOC-AUTHOR) /Producer (SWARM-DOC-AUTHOR) >>"
                    .to_vec(),
            ),
            (6, stream(b"/Type /Metadata /Subtype /XML ", xmp)),
        ];
        let mut offsets = BTreeMap::new();
        for (number, body) in objects {
            offsets.insert(number, out.len());
            out.extend_from_slice(format!("{number} 0 obj\n").as_bytes());
            out.extend_from_slice(&body);
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref = out.len();
        out.extend_from_slice(b"xref\n0 7\n0000000000 65535 f \n");
        for number in 1..=6 {
            out.extend_from_slice(format!("{:010} 00000 n \n", offsets[&number]).as_bytes());
        }
        out.extend_from_slice(
            format!("trailer\n<< /Size 7 /Root 1 0 R /Info 5 0 R >>\nstartxref\n{xref}\n%%EOF\n")
                .as_bytes(),
        );
        out
    }

    #[test]
    fn a_pdf_loses_info_and_xmp_and_keeps_its_page_stream() {
        let source = build_pdf();
        assert!(holds(&source, SECRET));
        let clean = strip_pdf(&source).unwrap().unwrap();
        assert!(!holds(&clean, SECRET));
        assert!(!holds(&clean, b"xmpmeta"));
        assert!(!holds(&clean, b"/Info"));
        assert!(holds(&clean, b"BT /F1 12 Tf (Hello) Tj ET"));
        assert!(holds(&clean, b"/Catalog"));
        assert_eq!(strip_pdf(&clean), Some(None));
        let written = Document::load_mem(&clean).unwrap();
        assert_eq!(written.get_pages().len(), 1);
    }

    #[test]
    fn a_pdf_whose_xref_does_not_point_at_its_object_is_refused() {
        let mut broken = build_pdf();
        let at = broken
            .windows(9)
            .position(|window| window == b"startxref")
            .unwrap();
        let digits = at
            + 9
            + broken[at + 9..]
                .iter()
                .position(|byte| byte.is_ascii_digit())
                .unwrap();
        let end = broken[digits..]
            .iter()
            .position(|byte| !byte.is_ascii_digit())
            .unwrap()
            + digits;
        broken[digits..end].fill(b'9');
        assert_eq!(strip_pdf(&broken), None);
        assert_eq!(strip_pdf(b"%PDF-1.7\nno xref"), None);
    }

    #[test]
    fn a_pdf_with_no_metadata_is_left_alone() {
        let source = build_pdf();
        let clean = strip_pdf(&source).unwrap().unwrap();
        assert_eq!(strip_pdf(&clean), Some(None));
    }

    #[test]
    fn an_incremental_update_drops_both_its_old_and_new_info() {
        let mut source = build_pdf();
        let previous = startxref_of(&source);
        let object_at = source.len();
        source.extend_from_slice(b"7 0 obj\n<< /Author (SWARM-DOC-AUTHOR NEW) >>\nendobj\n");
        let xref = source.len();
        source.extend_from_slice(
            format!(
                "xref\n7 1\n{object_at:010} 00000 n \ntrailer\n<< /Size 8 /Root 1 0 R /Info 7 0 R /Prev {previous} >>\nstartxref\n{xref}\n%%EOF\n"
            )
            .as_bytes(),
        );
        let clean = strip_pdf(&source).unwrap().unwrap();
        assert!(!holds(&clean, SECRET));
        assert!(!holds(&clean, b"/Info"));
        assert!(holds(&clean, b"BT /F1 12 Tf (Hello) Tj ET"));
        assert_eq!(strip_pdf(&clean), Some(None));
    }

    fn startxref_of(bytes: &[u8]) -> usize {
        let at = bytes
            .windows(9)
            .rposition(|window| window == b"startxref")
            .unwrap();
        let start = at
            + 9
            + bytes[at + 9..]
                .iter()
                .position(|byte| byte.is_ascii_digit())
                .unwrap();
        let end = bytes[start..]
            .iter()
            .position(|byte| !byte.is_ascii_digit())
            .unwrap()
            + start;
        std::str::from_utf8(&bytes[start..end])
            .unwrap()
            .parse()
            .unwrap()
    }

    fn stream_object(dict: &[u8], data: &[u8]) -> Vec<u8> {
        let mut object = b"<< ".to_vec();
        object.extend_from_slice(dict);
        object.extend_from_slice(format!("/Length {}\n>>\nstream\n", data.len()).as_bytes());
        object.extend_from_slice(data);
        object.extend_from_slice(b"\nendstream");
        object
    }

    fn xref_entry(kind: u8, first: u32, second: u16, row: &mut Vec<u8>) {
        row.push(kind);
        row.extend_from_slice(&first.to_be_bytes());
        row.extend_from_slice(&second.to_be_bytes());
    }

    /// A PDF 1.5 file: its catalog, pages and Info live in an `/ObjStm`, its
    /// page content and XMP are streams, and its cross-reference is an
    /// uncompressed xref stream.
    fn object_stream_pdf() -> Vec<u8> {
        let mut out = b"%PDF-1.5\n%\xe2\xe3\xcf\xd3\n".to_vec();
        let page_data = b"BT /F1 12 Tf (Hello) Tj ET";
        let page_stream = stream_object(b"", page_data);
        let content_at = out.len();
        out.extend_from_slice(b"4 0 obj\n");
        out.extend_from_slice(&page_stream);
        out.extend_from_slice(b"\nendobj\n");

        let xmp_data = b"<x:xmpmeta>SWARM-DOC-AUTHOR</x:xmpmeta>";
        let xmp = stream_object(b"/Type /Metadata /Subtype /XML ", xmp_data);
        let xmp_at = out.len();
        out.extend_from_slice(b"6 0 obj\n");
        out.extend_from_slice(&xmp);
        out.extend_from_slice(b"\nendobj\n");

        let bodies: [(u32, &[u8]); 4] = [
            (1, b"<< /Type /Catalog /Pages 2 0 R /Metadata 6 0 R >>\n"),
            (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>\n"),
            (
                3,
                b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R >>\n",
            ),
            (5, b"<< /Author (SWARM-DOC-AUTHOR) >>\n"),
        ];
        let mut header = Vec::new();
        let mut offset = 0_usize;
        for (number, body) in bodies {
            header.extend_from_slice(format!("{number} {offset} ").as_bytes());
            offset += body.len();
        }
        let first = header.len();
        let mut object_stream = header;
        for (_, body) in bodies {
            object_stream.extend_from_slice(body);
        }
        let object_stream = stream_object(
            format!("/Type /ObjStm /N 4 /First {first} ").as_bytes(),
            &object_stream,
        );

        let xref_at = out.len();
        let mut object_stream_at = 0_usize;
        let mut xref = Vec::new();
        for _ in 0..4 {
            let mut rows = Vec::new();
            xref_entry(0, 0, 0, &mut rows);
            for index in 0_u16..3 {
                xref_entry(2, 8, index, &mut rows);
            }
            xref_entry(1, content_at as u32, 0, &mut rows);
            xref_entry(2, 8, 3, &mut rows);
            xref_entry(1, xmp_at as u32, 0, &mut rows);
            xref_entry(1, xref_at as u32, 0, &mut rows);
            xref_entry(1, object_stream_at as u32, 0, &mut rows);
            xref = stream_object(
                b"/Type /XRef /Size 9 /Root 1 0 R /Info 5 0 R /W [1 4 2] /Index [0 9] ",
                &rows,
            );
            let next = xref_at + b"7 0 obj\n".len() + xref.len() + b"\nendobj\n".len();
            if next == object_stream_at {
                break;
            }
            object_stream_at = next;
        }
        out.extend_from_slice(b"7 0 obj\n");
        out.extend_from_slice(&xref);
        out.extend_from_slice(b"\nendobj\n");
        out.extend_from_slice(b"8 0 obj\n");
        out.extend_from_slice(&object_stream);
        out.extend_from_slice(b"\nendobj\n");
        out.extend_from_slice(format!("startxref\n{xref_at}\n%%EOF\n").as_bytes());
        out
    }

    #[test]
    fn objects_in_an_object_stream_and_an_xref_stream_are_read_and_rewritten() {
        let source = object_stream_pdf();
        assert!(holds(&source, SECRET));
        let clean = strip_pdf(&source).unwrap().unwrap();
        assert!(!holds(&clean, SECRET));
        assert!(!holds(&clean, b"xmpmeta"));
        assert!(!holds(&clean, b"/ObjStm"));
        assert!(holds(&clean, b"BT /F1 12 Tf (Hello) Tj ET"));
        assert!(holds(&clean, b"/Catalog"));
        assert_eq!(strip_pdf(&clean), Some(None));
    }

    fn deflate(data: &[u8]) -> Vec<u8> {
        use std::io::Write as _;
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap()
    }

    type PackedMember = (u32, Vec<u8>);
    type PackedStream = (u32, Vec<PackedMember>);

    /// A PDF whose cross-reference is an uncompressed `/XRef` stream, so it
    /// can address objects packed in `/ObjStm` streams.
    fn xref_stream_pdf(
        normal: &[(u32, Vec<u8>)],
        compressed: &[PackedStream],
        xref_number: u32,
        root: u32,
        info: Option<u32>,
    ) -> Vec<u8> {
        let mut out = b"%PDF-1.5\n%\xe2\xe3\xcf\xd3\n".to_vec();
        let mut offsets: BTreeMap<u32, u32> = BTreeMap::new();
        for (number, body) in normal {
            offsets.insert(*number, u32::try_from(out.len()).unwrap());
            out.extend_from_slice(format!("{number} 0 obj\n").as_bytes());
            out.extend_from_slice(body);
            out.extend_from_slice(b"\nendobj\n");
        }
        let mut packed: BTreeMap<u32, (u32, usize)> = BTreeMap::new();
        for (container, members) in compressed {
            let mut header = Vec::new();
            let mut body = Vec::new();
            for (index, (number, value)) in members.iter().enumerate() {
                header.extend_from_slice(format!("{number} {} ", body.len()).as_bytes());
                body.extend_from_slice(value);
                body.push(b'\n');
                packed.insert(*number, (*container, index));
            }
            let first = header.len();
            let mut data = header;
            data.extend_from_slice(&body);
            let encoded = deflate(&data);
            let object = stream_object(
                format!(
                    "/Type /ObjStm /N {} /First {first} /Filter /FlateDecode ",
                    members.len()
                )
                .as_bytes(),
                &encoded,
            );
            offsets.insert(*container, u32::try_from(out.len()).unwrap());
            out.extend_from_slice(format!("{container} 0 obj\n").as_bytes());
            out.extend_from_slice(&object);
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref_at = u32::try_from(out.len()).unwrap();
        let size = offsets
            .keys()
            .chain(packed.keys())
            .chain([&xref_number])
            .copied()
            .max()
            .unwrap()
            + 1;
        let mut rows = Vec::new();
        for number in 0..size {
            if number == 0 {
                rows.push(0);
                rows.extend_from_slice(&0_u32.to_be_bytes());
                rows.extend_from_slice(&0_u16.to_be_bytes());
            } else if number == xref_number {
                rows.push(1);
                rows.extend_from_slice(&xref_at.to_be_bytes());
                rows.extend_from_slice(&0_u16.to_be_bytes());
            } else if let Some(offset) = offsets.get(&number) {
                rows.push(1);
                rows.extend_from_slice(&offset.to_be_bytes());
                rows.extend_from_slice(&0_u16.to_be_bytes());
            } else if let Some((container, index)) = packed.get(&number) {
                rows.push(2);
                rows.extend_from_slice(&container.to_be_bytes());
                rows.extend_from_slice(&u16::try_from(*index).unwrap().to_be_bytes());
            } else {
                rows.push(0);
                rows.extend_from_slice(&0_u32.to_be_bytes());
                rows.extend_from_slice(&0_u16.to_be_bytes());
            }
        }
        let info = info.map_or_else(String::new, |info| format!("/Info {info} 0 R "));
        let xref = stream_object(
            format!("/Type /XRef /Size {size} /Root {root} 0 R {info}/W [1 4 2] ").as_bytes(),
            &rows,
        );
        out.extend_from_slice(format!("{xref_number} 0 obj\n").as_bytes());
        out.extend_from_slice(&xref);
        out.extend_from_slice(b"\nendobj\n");
        out.extend_from_slice(format!("startxref\n{xref_at}\n%%EOF\n").as_bytes());
        out
    }

    /// A PDF with a classic xref table; object numbers must be contiguous.
    fn xref_table_pdf(objects: &[(u32, Vec<u8>)], root: u32, info: Option<u32>) -> Vec<u8> {
        let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
        let mut offsets: BTreeMap<u32, u32> = BTreeMap::new();
        for (number, body) in objects {
            offsets.insert(*number, u32::try_from(out.len()).unwrap());
            out.extend_from_slice(format!("{number} 0 obj\n").as_bytes());
            out.extend_from_slice(body);
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref = out.len();
        let size = objects.iter().map(|(number, _)| *number).max().unwrap() + 1;
        out.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f \n").as_bytes());
        for number in 1..size {
            match offsets.get(&number) {
                Some(offset) => {
                    out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes())
                }
                None => out.extend_from_slice(b"0000000000 00000 f \n"),
            }
        }
        let info = info.map_or_else(String::new, |info| format!("/Info {info} 0 R "));
        out.extend_from_slice(
            format!(
                "trailer\n<< /Size {size} /Root {root} 0 R {info}>>\nstartxref\n{xref}\n%%EOF\n"
            )
            .as_bytes(),
        );
        out
    }

    fn page_stream_hashes_of(bytes: &[u8]) -> Vec<String> {
        let document = Document::load_mem(bytes).unwrap();
        let mut hashes = Vec::new();
        for (_, page) in document.get_pages() {
            for id in document.get_page_contents(page) {
                let stream = document.get_object(id).unwrap().as_stream().unwrap();
                hashes.push(blake3::hash(&stream.content).to_hex().to_string());
            }
        }
        hashes
    }

    fn plain_page(number: u32) -> Vec<u8> {
        format!("BT /F1 12 Tf (page {number}) Tj ET").into_bytes()
    }

    /// A `/Length` that lives in one `/ObjStm` whose own `/Length` lives in
    /// the next one, and so on.
    fn indirect_length_chain(links: u32) -> Vec<u8> {
        let content = b"BT (chain stays) Tj ET          ";
        assert_eq!(content.len(), 32);
        let mut normal = vec![
            (
                1,
                b"<< /Type /Catalog /Pages 2 0 R /Chain 200 0 R >>".to_vec(),
            ),
            (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
            (
                3,
                b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>".to_vec(),
            ),
            (
                4,
                [
                    b"<< /Length 200 0 R >>\nstream\n".to_vec(),
                    content.to_vec(),
                    b"\nendstream".to_vec(),
                ]
                .concat(),
            ),
        ];
        let mut compressed = Vec::new();
        for index in 0..links {
            let container = 1000 + index;
            let holder = 200 + index;
            let length = if index + 1 == links {
                b"/Length 32".to_vec()
            } else {
                format!("/Length {} 0 R", 201 + index).into_bytes()
            };
            let mut dict = b"/Type /ObjStm /N 1 /First 9 ".to_vec();
            dict.extend_from_slice(&length);
            let mut data = format!("{holder:06} 0 000032").into_bytes();
            assert_eq!(data.len(), 15);
            data.resize(32, b' ');
            normal.push((
                container,
                [dict, b"\nstream\n".to_vec(), data, b"\nendstream".to_vec()].concat(),
            ));
            compressed.push((container, vec![(holder, b"000032".to_vec())]));
        }
        xref_stream_pdf(&normal, &compressed, 60_000, 1, None)
    }

    #[test]
    fn a_long_indirect_length_chain_does_not_grow_the_stack() {
        let source = indirect_length_chain(3000);
        match strip_pdf(&source) {
            None => {}
            Some(Some(clean)) => {
                assert!(Document::load_mem(&clean).is_ok());
                assert_eq!(
                    page_stream_hashes_of(&clean),
                    page_stream_hashes_of(&source)
                );
            }
            Some(None) => panic!("a chain this deep is not clean"),
        }
    }

    /// Five object streams of 15 MiB each: more decoded object data than the
    /// whole strip may hold, though every single stream is under the
    /// per-stream bound.
    fn object_streams_over_the_total_budget() -> Vec<u8> {
        let string = |byte: u8| {
            let mut value = vec![b'('];
            value.extend(std::iter::repeat_n(byte, 15 * 1024 * 1024));
            value.push(b')');
            value
        };
        let normal = vec![
            (
                1,
                b"<< /Type /Catalog /Pages 2 0 R /Big [100 0 R 101 0 R 102 0 R 103 0 R 104 0 R] >>"
                    .to_vec(),
            ),
            (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
            (
                3,
                b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>".to_vec(),
            ),
            (4, stream(b"", b"BT (budget stays) Tj ET")),
        ];
        let compressed = (0..5_u32)
            .map(|index| (10 + index, vec![(100 + index, string(b'A' + index as u8))]))
            .collect::<Vec<_>>();
        xref_stream_pdf(&normal, &compressed, 50, 1, None)
    }

    #[test]
    fn one_object_stream_over_the_per_stream_bound_is_refused() {
        let normal = vec![
            (
                1,
                b"<< /Type /Catalog /Pages 2 0 R /Big 100 0 R >>".to_vec(),
            ),
            (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
            (
                3,
                b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>".to_vec(),
            ),
            (4, stream(b"", b"BT (stream stays) Tj ET")),
        ];
        let mut value = vec![b'('];
        value.extend(std::iter::repeat_n(b'Q', 17 * 1024 * 1024));
        value.push(b')');
        let source = xref_stream_pdf(&normal, &[(10, vec![(100, value)])], 20, 1, None);
        assert!(
            strip_pdf(&source).is_none(),
            "one object stream over the per-stream bound was accepted"
        );
    }

    #[test]
    fn decoded_object_streams_over_the_total_budget_are_refused() {
        let source = object_streams_over_the_total_budget();
        assert_eq!(strip_pdf(&source), None);
    }

    /// Two object streams of 10 MiB each: every stream is under the
    /// per-stream bound and their total is under the decoded budget, but
    /// writing both strings back exceeds the output budget.
    fn object_stream_past_the_output_budget() -> Vec<u8> {
        let normal = vec![
            (
                1,
                b"<< /Type /Catalog /Pages 2 0 R /Extra [100 0 R 101 0 R] >>".to_vec(),
            ),
            (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
            (
                3,
                b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>".to_vec(),
            ),
            (4, stream(b"", b"BT (output stays) Tj ET")),
            (5, b"<< /Author (SWARM-DOC-AUTHOR) >>".to_vec()),
        ];
        let string = |byte: u8| {
            let mut value = vec![b'('];
            value.extend(std::iter::repeat_n(byte, 10 * 1024 * 1024));
            value.push(b')');
            value
        };
        xref_stream_pdf(
            &normal,
            &[
                (10, vec![(100, string(b'Y'))]),
                (11, vec![(101, string(b'Z'))]),
            ],
            20,
            1,
            Some(5),
        )
    }

    #[test]
    fn an_output_past_its_budget_is_refused() {
        let source = object_stream_past_the_output_budget();
        assert_eq!(strip_pdf(&source), None);
    }

    #[test]
    fn a_signed_pdf_is_refused() {
        let objects = vec![
            (
                1,
                b"<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [7 0 R] >> >>".to_vec(),
            ),
            (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
            (
                3,
                b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Annots [7 0 R] >>".to_vec(),
            ),
            (4, stream(b"", b"BT (signed content stays) Tj ET")),
            (5, b"<< /Author (SWARM-DOC-AUTHOR) >>".to_vec()),
            (
                6,
                b"<< /Type /Sig /Filter /Adobe.PPKLite /ByteRange [0 100 200 300] /Contents <00> >>"
                    .to_vec(),
            ),
            (
                7,
                b"<< /Type /Annot /Subtype /Widget /FT /Sig /T (Signature1) /V 6 0 R >>".to_vec(),
            ),
        ];
        let source = xref_table_pdf(&objects, 1, Some(5));
        assert_eq!(strip_pdf(&source), None);
    }

    #[test]
    fn metadata_references_never_dangle() {
        // The Info target is also the page tree: neutralising or skipping it
        // would leave the catalog's /Pages pointing at nothing.
        let aliased = xref_table_pdf(
            &[
                (1, b"<< /Type /Catalog /Pages 2 0 R /Info 2 0 R >>".to_vec()),
                (
                    2,
                    b"<< /Type /Pages /Kids [] /Count 0 /Author (SWARM-DOC-AUTHOR) >>".to_vec(),
                ),
            ],
            1,
            Some(2),
        );
        assert!(
            strip_pdf(&aliased).is_none(),
            "the Info alias produced a broken page tree"
        );

        // A custom key to the XMP stream must not be left dangling.
        let referenced = xref_table_pdf(
            &[
                (
                    1,
                    b"<< /Type /Catalog /Pages 2 0 R /MyXmp 6 0 R >>".to_vec(),
                ),
                (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
                (
                    3,
                    b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>".to_vec(),
                ),
                (4, stream(b"", b"BT (xmp stays) Tj ET")),
                (5, b"<< /Author (SWARM-DOC-AUTHOR) >>".to_vec()),
                (
                    6,
                    stream(
                        b"/Type /Metadata /Subtype /XML ",
                        b"<x>SWARM-DOC-AUTHOR</x>",
                    ),
                ),
            ],
            1,
            Some(5),
        );
        let clean = strip_pdf(&referenced).unwrap().unwrap();
        assert!(!holds(&clean, SECRET));
        assert_eq!(strip_pdf(&clean), Some(None));

        // An inline /Type /Metadata dictionary under a custom key.
        let inline = xref_table_pdf(
            &[
                (
                    1,
                    b"<< /Type /Catalog /Pages 2 0 R /MyXmp << /Type /Metadata /Author (SWARM-DOC-AUTHOR) >> >>"
                        .to_vec(),
                ),
                (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
                (
                    3,
                    b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>".to_vec(),
                ),
                (4, stream(b"", b"BT (inline stays) Tj ET")),
                (5, b"<< /Author (SWARM-DOC-AUTHOR) >>".to_vec()),
            ],
            1,
            Some(5),
        );
        let clean = strip_pdf(&inline).unwrap().unwrap();
        assert!(!holds(&clean, SECRET));
        assert_eq!(strip_pdf(&clean), Some(None));
    }

    #[test]
    fn deep_nesting_a_lying_length_and_a_truncated_file_are_refused() {
        let deep = xref_table_pdf(
            &[
                (1, b"<< /Type /Catalog /Pages 2 0 R /Deep 5 0 R >>".to_vec()),
                (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
                (
                    3,
                    b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>".to_vec(),
                ),
                (4, stream(b"", b"BT (deep stays) Tj ET")),
                (5, [vec![b'['; 1000], vec![b']'; 1000]].concat()),
            ],
            1,
            None,
        );
        assert!(strip_pdf(&deep).is_none(), "deep nesting was accepted");

        let lying = xref_table_pdf(
            &[
                (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
                (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
                (
                    3,
                    b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>".to_vec(),
                ),
                (
                    4,
                    b"<< /Length 999999999 >>\nstream\nshort\nendstream".to_vec(),
                ),
            ],
            1,
            None,
        );
        assert!(strip_pdf(&lying).is_none(), "a lying length was accepted");

        let source = build_pdf();
        assert!(
            strip_pdf(&source[..source.len() / 2]).is_none(),
            "a truncated PDF was accepted"
        );
    }

    #[test]
    fn every_page_content_stream_hash_is_kept() {
        let first = plain_page(1);
        let second = plain_page(2);
        let objects = vec![
            (
                1,
                b"<< /Type /Catalog /Pages 2 0 R /Metadata 8 0 R >>".to_vec(),
            ),
            (
                2,
                b"<< /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 >>".to_vec(),
            ),
            (
                3,
                b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>".to_vec(),
            ),
            (4, stream(b"", &first)),
            (
                5,
                b"<< /Type /Page /Parent 2 0 R /Contents 6 0 R >>".to_vec(),
            ),
            (6, stream(b"", &second)),
            (7, b"<< /Author (SWARM-DOC-AUTHOR) >>".to_vec()),
            (
                8,
                stream(
                    b"/Type /Metadata /Subtype /XML ",
                    b"<x>SWARM-DOC-AUTHOR</x>",
                ),
            ),
        ];
        let source = xref_table_pdf(&objects, 1, Some(7));
        let before = page_stream_hashes_of(&source);
        assert_eq!(before.len(), 2);
        let clean = strip_pdf(&source).unwrap().unwrap();
        assert_eq!(page_stream_hashes_of(&clean), before);
    }
}
