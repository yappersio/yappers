//! OOXML (docx, xlsx, pptx and their macro and template variants) and ODF
//! (odt, ods, odp) metadata out of a zip package, entry by entry. The
//! document parts keep their bytes; only the metadata parts are emptied or
//! dropped, and the package is written again with the same names,
//! compression, times and permissions.
//!
//! OOXML: `docProps/core.xml` and `docProps/app.xml` become empty roots,
//! `docProps/custom.xml` and its relationship go, and `customXml` parts go
//! only when no relationship or content control refers to them.
//!
//! ODF: `meta.xml` becomes an empty `office:meta`; every other part,
//! including `content.xml`, is copied.

use std::collections::BTreeSet;
use std::io::{Cursor, Read, Write};

use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, Writer};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipArchive, ZipWriter};

/// The metadata parts are small, but a package may hold a large embedded
/// video. Past this uncompressed total the package is not rewritten.
const MAX_UNCOMPRESSED_BYTES: u64 = 256 * 1024 * 1024;
const MAX_ENTRIES: usize = 50_000;
/// A rewritten package may add xref overhead but never doubles without bound.
const MAX_OUTPUT_OVERHEAD: usize = 16 * 1024 * 1024;

const CORE_PROPERTIES: &[u8] = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:dcterms="http://purl.org/dc/terms/" xmlns:dcmitype="http://purl.org/dc/dcmitype/" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"/>"#;

const EXTENDED_PROPERTIES: &[u8] = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties" xmlns:vt="http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes"/>"#;

const ODF_META: &[u8] = br#"<?xml version="1.0" encoding="UTF-8"?>
<office:document-meta xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:meta="urn:oasis:names:tc:opendocument:xmlns:meta:1.0" xmlns:dc="http://purl.org/dc/elements/1.1/" office:version="1.2"><office:meta/></office:document-meta>"#;

/// Whether `bytes` opens a zip package.
pub(super) fn is_zip(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06")
}

/// The extensions whose packages this module strips.
pub(super) fn is_ooxml_name(extension: &str) -> bool {
    matches!(
        extension,
        "docx"
            | "docm"
            | "dotx"
            | "dotm"
            | "xlsx"
            | "xlsm"
            | "xltx"
            | "xltm"
            | "pptx"
            | "pptm"
            | "potx"
            | "potm"
            | "ppsx"
            | "ppsm"
    )
}

pub(super) fn is_odf_name(extension: &str) -> bool {
    matches!(
        extension,
        "odt" | "ods" | "odp" | "odg" | "odf" | "ott" | "ots" | "otp" | "otg"
    )
}

/// Whether the extension names either kind of package, so a damaged zip is
/// refused instead of sent silently.
pub(super) fn is_document_name(extension: Option<&str>) -> bool {
    extension.is_some_and(|extension| is_ooxml_name(extension) || is_odf_name(extension))
}

/// The entries a package rewrite keeps, with everything needed to write them
/// again.
struct Entry {
    name: String,
    data: Vec<u8>,
    compression: CompressionMethod,
    modified: DateTime,
    mode: Option<u32>,
}

/// `None` when the package cannot be read or written safely; `Some(None)`
/// when it is not an OOXML or ODF package, or has no metadata to remove.
pub(super) fn strip_package(bytes: &[u8], extension: Option<&str>) -> Option<Option<Vec<u8>>> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).ok()?;
    if archive.len() > MAX_ENTRIES {
        return None;
    }
    let names = (0..archive.len())
        .map(|index| {
            archive
                .name_for_index(index)?
                .ok()
                .map(|name| name.into_owned())
        })
        .collect::<Option<Vec<_>>>()?;
    let mimetype = read_mimetype(&mut archive)?;
    let odf = mimetype
        .as_deref()
        .is_some_and(|mimetype| mimetype.starts_with(b"application/vnd.oasis.opendocument."));
    let ooxml = !odf
        && names.iter().any(|name| name == "[Content_Types].xml")
        && names.iter().any(|name| {
            matches!(
                name.as_str(),
                "word/document.xml" | "xl/workbook.xml" | "ppt/presentation.xml"
            )
        });
    if !odf && !ooxml {
        let named =
            extension.is_some_and(|extension| is_ooxml_name(extension) || is_odf_name(extension));
        return if named { None } else { Some(None) };
    }
    let mut entries = read_entries(&mut archive)?;
    let mut changed = false;
    if odf {
        changed |= replace(&mut entries, "meta.xml", ODF_META);
    } else {
        changed |= replace(&mut entries, "docProps/core.xml", CORE_PROPERTIES);
        changed |= replace(&mut entries, "docProps/app.xml", EXTENDED_PROPERTIES);
        changed |= drop_entry(&mut entries, "docProps/custom.xml");
        let drop_custom_xml = !custom_xml_referenced(&entries)?;
        if drop_custom_xml {
            let before = entries.len();
            entries.retain(|entry| !entry.name.starts_with("customXml/"));
            changed |= entries.len() != before;
        }
        for entry in &mut entries {
            if !entry.name.ends_with(".rels") {
                continue;
            }
            let mentions = contains(&entry.data, b"custom-properties")
                || contains(&entry.data, b"docProps/custom.xml")
                || (drop_custom_xml && contains(&entry.data, b"customXml"));
            if !mentions {
                continue;
            }
            if let Some(rewritten) = rewrite_relationships(&entry.data, drop_custom_xml)? {
                changed = true;
                entry.data = rewritten;
            }
        }
    }
    if !changed {
        return Some(None);
    }
    let clean = write_package(entries, bytes.len())?;
    Some(Some(clean))
}

fn read_mimetype<R: Read + std::io::Seek>(archive: &mut ZipArchive<R>) -> Option<Option<Vec<u8>>> {
    match archive.by_name("mimetype") {
        Ok(mut file) => {
            if file.size() > 1024 {
                return None;
            }
            let mut data = Vec::new();
            (&mut file).take(1025).read_to_end(&mut data).ok()?;
            Some(Some(data))
        }
        Err(zip::result::ZipError::FileNotFound) => Some(None),
        Err(_) => None,
    }
}

fn read_entries<R: Read + std::io::Seek>(archive: &mut ZipArchive<R>) -> Option<Vec<Entry>> {
    let mut entries = Vec::new();
    let mut seen = BTreeSet::new();
    let mut total = 0_u64;
    for index in 0..archive.len() {
        let mut file = archive.by_index(index).ok()?;
        if file.is_dir() {
            continue;
        }
        let name = file.name().ok()?.into_owned();
        if !seen.insert(name.clone()) {
            return None;
        }
        let size = file.size();
        if size > MAX_UNCOMPRESSED_BYTES - total {
            return None;
        }
        let mut data = Vec::with_capacity(usize::try_from(size.min(1024 * 1024)).ok()?);
        let allowed = MAX_UNCOMPRESSED_BYTES - total;
        if (&mut file)
            .take(allowed + 1)
            .read_to_end(&mut data)
            .is_err()
            || u64::try_from(data.len()).ok()? != size
        {
            return None;
        }
        total += size;
        entries.push(Entry {
            name,
            data,
            compression: file.compression(),
            modified: file.last_modified().unwrap_or_default(),
            mode: file.unix_mode(),
        });
    }
    Some(entries)
}

/// Replaces `name`'s data, keeping the entry's other properties. Returns
/// whether the entry exists.
fn replace(entries: &mut [Entry], name: &str, data: &[u8]) -> bool {
    let Some(entry) = entries.iter_mut().find(|entry| entry.name == name) else {
        return false;
    };
    if entry.data != data {
        entry.data = data.to_vec();
    }
    true
}

fn drop_entry(entries: &mut Vec<Entry>, name: &str) -> bool {
    let before = entries.len();
    entries.retain(|entry| entry.name != name);
    entries.len() != before
}

fn contains(bytes: &[u8], needle: &[u8]) -> bool {
    bytes.windows(needle.len()).any(|window| window == needle)
}

/// A relationship read from a `.rels` part.
struct Relationship {
    kind: String,
    target: String,
}

fn relationships(xml: &[u8]) -> Option<Vec<Relationship>> {
    let mut reader = Reader::from_reader(xml);
    let mut buffer = Vec::new();
    let mut found = Vec::new();
    loop {
        match reader.read_event_into(&mut buffer) {
            Ok(Event::Empty(element)) | Ok(Event::Start(element)) => {
                if element.name().as_ref() == b"Relationship" {
                    let mut kind = None;
                    let mut target = None;
                    for attribute in element.attributes() {
                        let attribute = attribute.ok()?;
                        let value = attribute
                            .normalized_value(quick_xml::XmlVersion::Explicit1_0)
                            .ok()?
                            .into_owned();
                        match attribute.key.as_ref() {
                            b"Type" => kind = Some(value),
                            b"Target" => target = Some(value),
                            _ => {}
                        }
                    }
                    found.push(Relationship {
                        kind: kind?,
                        target: target?,
                    });
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => return None,
            _ => {}
        }
        buffer.clear();
    }
    Some(found)
}

fn is_custom_xml_relationship(relationship: &Relationship) -> bool {
    relationship.kind.ends_with("/customXml") || relationship.target.contains("customXml/")
}

/// Whether a custom XML part is referenced by a package relationship or a
/// content control. A package with no such part is not referenced.
fn custom_xml_referenced(entries: &[Entry]) -> Option<bool> {
    if !entries
        .iter()
        .any(|entry| entry.name.starts_with("customXml/"))
    {
        return Some(false);
    }
    for entry in entries {
        if entry.name.starts_with("customXml/") {
            continue;
        }
        if entry.name.ends_with(".rels")
            && contains(&entry.data, b"customXml")
            && relationships(&entry.data)?
                .iter()
                .any(is_custom_xml_relationship)
        {
            return Some(true);
        }
        if !entry.name.ends_with(".rels") && contains(&entry.data, b"storeItemID") {
            return Some(true);
        }
    }
    Some(false)
}

fn drop_relationship(relationship: &Relationship, drop_custom_xml: bool) -> bool {
    relationship.kind.ends_with("/custom-properties")
        || relationship.kind.ends_with("/customProperties")
        || relationship.target.ends_with("docProps/custom.xml")
        || (drop_custom_xml && is_custom_xml_relationship(relationship))
}

/// `None` when the relationship XML cannot be read; `Some(None)` when no
/// relationship is dropped; `Some(Some(bytes))` with the rewritten part.
fn rewrite_relationships(xml: &[u8], drop_custom_xml: bool) -> Option<Option<Vec<u8>>> {
    let mut reader = Reader::from_reader(xml);
    let mut buffer = Vec::new();
    let mut writer = Writer::new(Vec::with_capacity(xml.len()));
    let mut skipping = 0_usize;
    let mut dropped = false;
    loop {
        let event = reader.read_event_into(&mut buffer).ok()?;
        match event {
            Event::Start(element) if element.name().as_ref() == b"Relationship" => {
                if let Some(relationship) = relationship_of(&element)? {
                    if drop_relationship(&relationship, drop_custom_xml) {
                        dropped = true;
                        skipping = 1;
                    } else {
                        writer.write_event(Event::Start(element)).ok()?;
                    }
                } else {
                    writer.write_event(Event::Start(element)).ok()?;
                }
            }
            Event::Empty(element) if element.name().as_ref() == b"Relationship" => {
                if let Some(relationship) = relationship_of(&element)?
                    && drop_relationship(&relationship, drop_custom_xml)
                {
                    dropped = true;
                } else {
                    writer.write_event(Event::Empty(element)).ok()?;
                }
            }
            Event::Eof => break,
            event => {
                if skipping > 0 {
                    match event {
                        Event::Start(_) => skipping += 1,
                        Event::End(_) => skipping -= 1,
                        Event::Eof => break,
                        _ => {}
                    }
                } else {
                    writer.write_event(event).ok()?;
                }
            }
        }
        buffer.clear();
    }
    if !dropped {
        return Some(None);
    }
    Some(Some(writer.into_inner()))
}

fn relationship_of(element: &BytesStart<'_>) -> Option<Option<Relationship>> {
    let mut kind = None;
    let mut target = None;
    for attribute in element.attributes() {
        let attribute = attribute.ok()?;
        let value = attribute
            .normalized_value(quick_xml::XmlVersion::Explicit1_0)
            .ok()?
            .into_owned();
        match attribute.key.as_ref() {
            b"Type" => kind = Some(value),
            b"Target" => target = Some(value),
            _ => {}
        }
    }
    Some(
        kind.zip(target)
            .map(|(kind, target)| Relationship { kind, target }),
    )
}

fn write_package(entries: Vec<Entry>, source_len: usize) -> Option<Vec<u8>> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut cursor);
        for entry in entries {
            let options = SimpleFileOptions::default()
                .compression_method(entry.compression)
                .last_modified_time(entry.modified);
            let options = match entry.mode {
                Some(mode) => options.unix_permissions(mode),
                None => options,
            };
            writer.start_file(&entry.name, options).ok()?;
            writer.write_all(&entry.data).ok()?;
        }
        writer.finish().ok()?;
    }
    let bytes = cursor.into_inner();
    if bytes.len()
        > source_len
            .saturating_mul(2)
            .saturating_add(MAX_OUTPUT_OVERHEAD)
    {
        return None;
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &[u8] = b"SWARM-DOC-AUTHOR";

    fn zip(parts: &[(&str, &[u8])]) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = ZipWriter::new(&mut cursor);
            for (name, data) in parts {
                writer
                    .start_file(*name, SimpleFileOptions::default())
                    .unwrap();
                writer.write_all(data).unwrap();
            }
            writer.finish().unwrap();
        }
        cursor.into_inner()
    }

    fn unzip(bytes: &[u8]) -> std::collections::BTreeMap<String, Vec<u8>> {
        let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut parts = std::collections::BTreeMap::new();
        for index in 0..archive.len() {
            let mut file = archive.by_index(index).unwrap();
            let name = file.name().unwrap().into_owned();
            let mut data = Vec::new();
            file.read_to_end(&mut data).unwrap();
            parts.insert(name, data);
        }
        parts
    }

    fn rels(target: &str, kind: &str) -> String {
        format!(r#"<Relationship Id="rId1" Type="{kind}" Target="{target}"/>"#)
    }

    fn package_rels(relationships: &[String]) -> Vec<u8> {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{}</Relationships>"#,
            relationships.concat()
        )
        .into_bytes()
    }

    fn docx() -> Vec<u8> {
        let document = br#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>the document text stays</w:t></w:r></w:p></w:body></w:document>"#;
        let core = format!(
            r#"<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:creator>{}</dc:creator><cp:lastModifiedBy>{}</cp:lastModifiedBy></cp:coreProperties>"#,
            String::from_utf8_lossy(SECRET),
            String::from_utf8_lossy(SECRET)
        )
        .into_bytes();
        let app = br#"<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties"><Company>SWARM-DOC-AUTHOR</Company><Manager>SWARM-DOC-AUTHOR</Manager></Properties>"#;
        let package = package_rels(&[
            rels(
                "docProps/core.xml",
                "http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties",
            ),
            rels(
                "docProps/custom.xml",
                "http://schemas.openxmlformats.org/officeDocument/2006/relationships/custom-properties",
            ),
        ]);
        zip(&[
            (
                "[Content_Types].xml",
                br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/></Types>"#,
            ),
            ("_rels/.rels", &package),
            ("word/document.xml", document),
            ("docProps/core.xml", &core),
            ("docProps/app.xml", app),
            ("docProps/custom.xml", br#"<Properties><property name="SWARM-DOC-AUTHOR"/></Properties>"#),
            ("customXml/item1.xml", b"<secret>SWARM-DOC-AUTHOR</secret>"),
        ])
    }

    #[test]
    fn docx_loses_core_app_custom_and_unreferenced_custom_xml_and_keeps_its_text() {
        let source = docx();
        let original = unzip(&source);
        assert!(contains(original.get("docProps/core.xml").unwrap(), SECRET));
        let clean = strip_package(&source, Some("docx")).unwrap().unwrap();
        let parts = unzip(&clean);
        assert_eq!(
            parts.get("word/document.xml").unwrap(),
            &br#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>the document text stays</w:t></w:r></w:p></w:body></w:document>"#[..]
        );
        assert!(!parts.contains_key("docProps/custom.xml"));
        assert!(!parts.contains_key("customXml/item1.xml"));
        assert!(
            parts
                .get("docProps/core.xml")
                .unwrap()
                .windows(SECRET.len())
                .all(|window| window != SECRET)
        );
        assert!(
            parts
                .get("docProps/app.xml")
                .unwrap()
                .windows(SECRET.len())
                .all(|window| window != SECRET)
        );
        assert!(!contains(
            parts.get("_rels/.rels").unwrap(),
            b"custom-properties"
        ));
        assert!(!contains(parts.get("_rels/.rels").unwrap(), b"customXml"));
        let again = strip_package(&clean, Some("docx")).unwrap().unwrap();
        let parts = unzip(&again);
        assert_eq!(
            parts.get("word/document.xml").unwrap(),
            &br#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>the document text stays</w:t></w:r></w:p></w:body></w:document>"#[..]
        );
        assert!(!contains(parts.get("docProps/core.xml").unwrap(), SECRET));
    }

    #[test]
    fn a_referenced_custom_xml_part_stays() {
        // The same package with a content control bound to the part.
        let document = br#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:sdt><w:sdtPr><w:dataBinding w:storeItemID="{SWARM-DOC-AUTHOR}"/></w:sdtPr></w:sdt></w:body></w:document>"#;
        let parts = unzip(&docx());
        let mut rows: Vec<(&str, &[u8])> = Vec::new();
        for (name, data) in &parts {
            if name == "word/document.xml" {
                rows.push((name, document));
            } else {
                rows.push((name, data));
            }
        }
        let source = zip(&rows);
        let clean = strip_package(&source, Some("docx")).unwrap().unwrap();
        let parts = unzip(&clean);
        assert!(parts.contains_key("customXml/item1.xml"));
        assert!(!parts.contains_key("docProps/custom.xml"));
    }

    #[test]
    fn odt_loses_meta_and_keeps_content() {
        let content = br#"<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"><office:body>the text stays</office:body></office:document-content>"#;
        let meta = br#"<office:document-meta xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:dc="http://purl.org/dc/elements/1.1/"><office:meta><dc:creator>SWARM-DOC-AUTHOR</dc:creator></office:meta></office:document-meta>"#;
        let source = zip(&[
            ("mimetype", b"application/vnd.oasis.opendocument.text"),
            ("content.xml", content),
            ("meta.xml", meta),
            ("META-INF/manifest.xml", b"<manifest/>"),
        ]);
        let original = unzip(&source);
        assert!(contains(original.get("meta.xml").unwrap(), SECRET));
        let clean = strip_package(&source, Some("odt")).unwrap().unwrap();
        let parts = unzip(&clean);
        assert_eq!(parts.get("content.xml").unwrap(), &content[..]);
        assert!(!contains(parts.get("meta.xml").unwrap(), SECRET));
        assert!(contains(parts.get("meta.xml").unwrap(), b"office:meta"));
        let again = strip_package(&clean, Some("odt")).unwrap().unwrap();
        let parts = unzip(&again);
        assert_eq!(parts.get("content.xml").unwrap(), &content[..]);
        assert!(!contains(parts.get("meta.xml").unwrap(), SECRET));
    }

    #[test]
    fn every_office_main_part_and_macro_extension_is_recognized() {
        let core = br#"<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:creator>SWARM-DOC-AUTHOR</dc:creator></cp:coreProperties>"#;
        for (extension, main, content) in [
            ("docx", "word/document.xml", b"the document".as_slice()),
            (
                "docm",
                "word/document.xml",
                b"the macro document".as_slice(),
            ),
            ("xlsx", "xl/workbook.xml", b"the workbook".as_slice()),
            ("xlsm", "xl/workbook.xml", b"the macro workbook".as_slice()),
            ("pptx", "ppt/presentation.xml", b"the slides".as_slice()),
            (
                "pptm",
                "ppt/presentation.xml",
                b"the macro slides".as_slice(),
            ),
        ] {
            let source = zip(&[
                (
                    "[Content_Types].xml",
                    br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"/>"#,
                ),
                (main, content),
                ("docProps/core.xml", core),
            ]);
            let clean = strip_package(&source, Some(extension))
                .unwrap_or_else(|| panic!("{extension} was not recognized"))
                .unwrap_or_else(|| panic!("{extension} was already clean"));
            let original = unzip(&source);
            assert!(contains(original.get("docProps/core.xml").unwrap(), SECRET));
            let parts = unzip(&clean);
            assert_eq!(parts.get(main).unwrap().as_slice(), content, "{extension}");
            assert!(!contains(parts.get("docProps/core.xml").unwrap(), SECRET));
        }
    }

    #[test]
    fn ods_and_odp_are_recognized_by_their_mimetype() {
        for (extension, mimetype, content) in [
            (
                "ods",
                b"application/vnd.oasis.opendocument.spreadsheet".as_slice(),
                b"the sheet".as_slice(),
            ),
            (
                "odp",
                b"application/vnd.oasis.opendocument.presentation".as_slice(),
                b"the slides".as_slice(),
            ),
        ] {
            let meta = br#"<office:document-meta xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:dc="http://purl.org/dc/elements/1.1/"><office:meta><dc:creator>SWARM-DOC-AUTHOR</dc:creator></office:meta></office:document-meta>"#;
            let source = zip(&[
                ("mimetype", mimetype),
                ("content.xml", content),
                ("meta.xml", meta),
            ]);
            let original = unzip(&source);
            assert!(contains(original.get("meta.xml").unwrap(), SECRET));
            let clean = strip_package(&source, Some(extension))
                .unwrap_or_else(|| panic!("{extension} was not recognized"))
                .unwrap_or_else(|| panic!("{extension} was already clean"));
            let parts = unzip(&clean);
            assert_eq!(parts.get("content.xml").unwrap().as_slice(), content);
            assert!(!contains(parts.get("meta.xml").unwrap(), SECRET));
        }
    }

    #[test]
    fn a_damaged_or_mislabelled_package_is_refused_and_a_plain_zip_is_not() {
        let mut broken = docx();
        broken.truncate(broken.len() / 2);
        assert_eq!(strip_package(&broken, Some("docx")), None);
        let plain = zip(&[("notes.txt", b"plain")]);
        assert_eq!(strip_package(&plain, Some("zip")), Some(None));
        assert_eq!(strip_package(&plain, Some("docx")), None);
        // A package whose size declaration lies: a docx that is not a zip.
        assert_eq!(strip_package(b"PK\x03\x04not a zip", Some("pptx")), None);
    }
}
