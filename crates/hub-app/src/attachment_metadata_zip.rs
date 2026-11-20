//! OOXML (docx, xlsx, pptx and their macro, template and add-in variants) and
//! ODF (odt, ods, odp, master and chart documents) metadata out of a zip
//! package, entry by entry. The document parts keep their bytes; only the
//! metadata parts are emptied, neutralised or dropped, and the package is
//! written again with the same names, compression, times and permissions.
//!
//! OOXML: `docProps/core.xml` and `docProps/app.xml` become empty roots,
//! `docProps/custom.xml`, `docProps/thumbnail.*` and unreferenced `customXml`
//! parts go with their relationships and content-type overrides, comment and
//! tracked-change authors/dates are removed, and the people list is emptied.
//!
//! ODF: `meta.xml` becomes an empty `office:meta`; `content.xml` keeps its
//! text and tracked changes but loses their creators and dates.
//!
//! A package whose extension and content disagree, or that mixes both
//! package families, is not guessed at: it is refused so the sender is asked.

use std::collections::BTreeSet;
use std::io::{Cursor, Read, Write};

use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, Writer};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipArchive, ZipWriter};

/// The metadata parts are small, but a package may hold a large embedded
/// video. Past this uncompressed total the package is not rewritten.
const MAX_UNCOMPRESSED_BYTES: u64 = 256 * 1024 * 1024;
/// A package larger than this is not a chat attachment worth stripping.
const MAX_PACKAGE_BYTES: usize = 256 * 1024 * 1024;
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
    bytes.starts_with(b"PK\x03\x04")
        || bytes.starts_with(b"PK\x05\x06")
        || bytes.starts_with(b"PK\x07\x08")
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
            | "xlam"
            | "pptx"
            | "pptm"
            | "potx"
            | "potm"
            | "ppsx"
            | "ppsm"
            | "ppam"
            | "sldx"
            | "sldm"
    )
}

pub(super) fn is_odf_name(extension: &str) -> bool {
    matches!(
        extension,
        "odt" | "ods" | "odp" | "odg" | "odf" | "odm" | "odc" | "ott" | "ots" | "otp" | "otg"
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Ooxml,
    Odf,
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
    let ooxml = names.iter().any(|name| name == "[Content_Types].xml")
        && names.iter().any(|name| {
            matches!(
                name.as_str(),
                "word/document.xml" | "xl/workbook.xml" | "ppt/presentation.xml"
            )
        });
    if !odf && !ooxml {
        return if is_document_name(extension) {
            None
        } else {
            Some(None)
        };
    }
    // Both markers: the package family is ambiguous, never "clean".
    if odf && ooxml {
        return None;
    }
    let kind = if odf { Kind::Odf } else { Kind::Ooxml };
    let agrees = match kind {
        Kind::Ooxml => extension.is_some_and(is_ooxml_name),
        Kind::Odf => extension.is_some_and(is_odf_name),
    };
    if !agrees || bytes.len() > MAX_PACKAGE_BYTES {
        return None;
    }
    let mut entries = read_entries(&mut archive)?;
    let mut changed = false;
    let mut dropped: BTreeSet<String> = BTreeSet::new();
    if kind == Kind::Odf {
        changed |= replace(&mut entries, "meta.xml", ODF_META);
        for entry in &mut entries {
            if entry.name == "content.xml"
                && let Some(rewritten) = rewrite_odf_content(&entry.data)?
            {
                changed = true;
                entry.data = rewritten;
            }
        }
    } else {
        changed |= replace(&mut entries, "docProps/core.xml", CORE_PROPERTIES);
        changed |= replace(&mut entries, "docProps/app.xml", EXTENDED_PROPERTIES);
        let drop_custom_xml = !custom_xml_referenced(&entries)?;
        for entry in &entries {
            if entry.name == "docProps/custom.xml"
                || entry.name == "word/commentsExtended.xml"
                || entry.name == "word/commentsIds.xml"
                || entry.name.starts_with("docProps/thumbnail.")
                || (drop_custom_xml && entry.name.starts_with("customXml/"))
            {
                dropped.insert(entry.name.clone());
            }
        }
        for entry in &mut entries {
            let rewrite = match entry.name.as_str() {
                "word/comments.xml" | "word/document.xml" => {
                    neutralize_attributes(&entry.data, &[b"author", b"date", b"initials"])?
                }
                "word/people.xml" => drop_elements(&entry.data, &[b"person"])?,
                "xl/persons/person.xml" => {
                    neutralize_attributes(&entry.data, &[b"displayName", b"userId", b"providerId"])?
                }
                "ppt/commentAuthors.xml" => {
                    neutralize_attributes(&entry.data, &[b"name", b"initials", b"userId"])?
                }
                name if name.starts_with("xl/comments") && name.ends_with(".xml") => {
                    empty_element_text(&entry.data, &[b"author"])?
                }
                _ => None,
            };
            if let Some(rewritten) = rewrite {
                changed = true;
                entry.data = rewritten;
            }
        }
        let before = entries.len();
        entries.retain(|entry| !dropped.contains(&entry.name));
        changed |= entries.len() != before;
        if !dropped.is_empty() {
            for entry in entries
                .iter_mut()
                .filter(|entry| entry.name.ends_with(".rels"))
            {
                if let Some(rewritten) = rewrite_relationships(&entry.data, drop_custom_xml)? {
                    changed = true;
                    entry.data = rewritten;
                }
            }
            if let Some(entry) = entries
                .iter_mut()
                .find(|entry| entry.name == "[Content_Types].xml")
                && let Some(rewritten) = remove_overrides(&entry.data, &dropped)?
            {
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
        if !safe_part_name(&name) {
            return None;
        }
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

/// Package part names are relative and never leave the package tree.
fn safe_part_name(name: &str) -> bool {
    !name.starts_with('/')
        && !name.starts_with('\\')
        && !name.contains(':')
        && !name.split(['/', '\\']).any(|component| component == "..")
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
                if element.local_name().as_ref() == b"Relationship" {
                    found.push(relationship_of(&element)?);
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => return None,
            _ => {}
        }
        buffer.clear();
    }
    Some(found.into_iter().flatten().collect())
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
        if entry.name.ends_with(".rels") {
            if relationships(&entry.data)?
                .iter()
                .any(is_custom_xml_relationship)
            {
                return Some(true);
            }
        } else if contains(&entry.data, b"storeItemID") {
            return Some(true);
        }
    }
    Some(false)
}

fn drop_relationship(relationship: &Relationship, drop_custom_xml: bool) -> bool {
    relationship.kind.ends_with("/custom-properties")
        || relationship.kind.ends_with("/customProperties")
        || relationship.kind.ends_with("/thumbnail")
        || relationship.kind.ends_with("/commentsExtended")
        || relationship.kind.ends_with("/commentsIds")
        || relationship.target.ends_with("docProps/custom.xml")
        || relationship.target.ends_with("docProps/thumbnail.jpeg")
        || relationship.target.ends_with("docProps/thumbnail.wmf")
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
            Event::Start(element) if element.local_name().as_ref() == b"Relationship" => {
                if let Some(relationship) = relationship_of(&element)?
                    && drop_relationship(&relationship, drop_custom_xml)
                {
                    dropped = true;
                    skipping = 1;
                } else {
                    writer.write_event(Event::Start(element)).ok()?;
                }
            }
            Event::Empty(element) if element.local_name().as_ref() == b"Relationship" => {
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
        match attribute.key.local_name().as_ref() {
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

/// The normalized `PartName` of an `Override` element.
fn override_part(element: &BytesStart<'_>) -> Option<String> {
    element
        .attributes()
        .filter_map(|attribute| attribute.ok())
        .find(|attribute| attribute.key.local_name().as_ref() == b"PartName")
        .and_then(|attribute| {
            attribute
                .normalized_value(quick_xml::XmlVersion::Explicit1_0)
                .ok()
                .map(|value| value.trim_start_matches('/').to_owned())
        })
}

/// Removes `[Content_Types].xml` overrides that name a dropped part, so the
/// package does not keep pointing at a part it no longer holds.
fn remove_overrides(xml: &[u8], dropped: &BTreeSet<String>) -> Option<Option<Vec<u8>>> {
    let mut reader = Reader::from_reader(xml);
    let mut buffer = Vec::new();
    let mut writer = Writer::new(Vec::with_capacity(xml.len()));
    let mut skipping = 0_usize;
    let mut changed = false;
    loop {
        let event = reader.read_event_into(&mut buffer).ok()?;
        match event {
            Event::Start(element) if element.local_name().as_ref() == b"Override" => {
                if override_part(&element).is_some_and(|part| dropped.contains(&part)) {
                    changed = true;
                    skipping = 1;
                } else {
                    writer.write_event(Event::Start(element)).ok()?;
                }
            }
            Event::Empty(element) if element.local_name().as_ref() == b"Override" => {
                if override_part(&element).is_some_and(|part| dropped.contains(&part)) {
                    changed = true;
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
    if !changed {
        Some(None)
    } else {
        Some(Some(writer.into_inner()))
    }
}

/// Removes the listed attributes (by local name) from every element. The
/// visible text and all other markup stay byte-for-byte as they were.
fn neutralize_attributes(xml: &[u8], attributes: &[&[u8]]) -> Option<Option<Vec<u8>>> {
    let mut reader = Reader::from_reader(xml);
    let mut buffer = Vec::new();
    let mut writer = Writer::new(Vec::with_capacity(xml.len()));
    let mut changed = false;
    loop {
        match reader.read_event_into(&mut buffer) {
            Ok(Event::Start(element)) => {
                let (element, removed) = without_attributes(&element, attributes)?;
                changed |= removed;
                writer.write_event(Event::Start(element)).ok()?;
            }
            Ok(Event::Empty(element)) => {
                let (element, removed) = without_attributes(&element, attributes)?;
                changed |= removed;
                writer.write_event(Event::Empty(element)).ok()?;
            }
            Ok(Event::Eof) => break,
            Ok(event) => writer.write_event(event).ok()?,
            Err(_) => return None,
        }
        buffer.clear();
    }
    if !changed {
        Some(None)
    } else {
        Some(Some(writer.into_inner()))
    }
}

fn without_attributes(
    element: &BytesStart<'_>,
    attributes: &[&[u8]],
) -> Option<(BytesStart<'static>, bool)> {
    let mut kept = element.to_owned();
    let mut removed = false;
    let mut remaining = Vec::new();
    for attribute in element.attributes() {
        let attribute = attribute.ok()?;
        if attributes
            .iter()
            .any(|name| *name == attribute.key.local_name().as_ref())
        {
            removed = true;
            continue;
        }
        remaining.push((attribute.key.as_ref().to_vec(), attribute.value.to_vec()));
    }
    if !removed {
        return Some((kept, false));
    }
    kept.clear_attributes();
    for (key, value) in remaining {
        kept.push_attribute((key.as_slice(), value.as_slice()));
    }
    Some((kept, true))
}

/// Drops every listed element (by local name) with its whole subtree.
fn drop_elements(xml: &[u8], elements: &[&[u8]]) -> Option<Option<Vec<u8>>> {
    let mut reader = Reader::from_reader(xml);
    let mut buffer = Vec::new();
    let mut writer = Writer::new(Vec::with_capacity(xml.len()));
    let mut skipping = 0_usize;
    let mut changed = false;
    loop {
        let event = reader.read_event_into(&mut buffer).ok()?;
        match event {
            Event::Start(element) => {
                if skipping > 0 {
                    skipping += 1;
                } else if elements
                    .iter()
                    .any(|name| *name == element.local_name().as_ref())
                {
                    skipping = 1;
                    changed = true;
                } else {
                    writer.write_event(Event::Start(element)).ok()?;
                }
            }
            Event::End(element) => {
                if skipping > 0 {
                    skipping -= 1;
                } else {
                    writer.write_event(Event::End(element)).ok()?;
                }
            }
            Event::Empty(element) => {
                if skipping == 0 {
                    if elements
                        .iter()
                        .any(|name| *name == element.local_name().as_ref())
                    {
                        changed = true;
                    } else {
                        writer.write_event(Event::Empty(element)).ok()?;
                    }
                }
            }
            Event::Eof => break,
            event => {
                if skipping == 0 {
                    writer.write_event(event).ok()?;
                }
            }
        }
        buffer.clear();
    }
    if !changed {
        Some(None)
    } else {
        Some(Some(writer.into_inner()))
    }
}

/// Blanks the text of the listed elements (by local name), keeping their
/// markup, so an author name or account id is no longer visible.
fn empty_element_text(xml: &[u8], elements: &[&[u8]]) -> Option<Option<Vec<u8>>> {
    let mut reader = Reader::from_reader(xml);
    let mut buffer = Vec::new();
    let mut writer = Writer::new(Vec::with_capacity(xml.len()));
    let mut emptying = 0_usize;
    let mut changed = false;
    loop {
        let event = reader.read_event_into(&mut buffer).ok()?;
        match event {
            Event::Start(element) => {
                if emptying > 0 {
                    emptying += 1;
                } else if elements
                    .iter()
                    .any(|name| *name == element.local_name().as_ref())
                {
                    emptying = 1;
                }
                writer.write_event(Event::Start(element)).ok()?;
            }
            Event::End(element) => {
                emptying = emptying.saturating_sub(1);
                writer.write_event(Event::End(element)).ok()?;
            }
            Event::Text(_) | Event::CData(_) if emptying > 0 => {
                changed = true;
            }
            Event::Eof => break,
            event => writer.write_event(event).ok()?,
        }
        buffer.clear();
    }
    if !changed {
        Some(None)
    } else {
        Some(Some(writer.into_inner()))
    }
}

/// Empties ODF creators and the dates inside `office:change-info` while
/// keeping the tracked-change text and every other element.
fn rewrite_odf_content(xml: &[u8]) -> Option<Option<Vec<u8>>> {
    let mut reader = Reader::from_reader(xml);
    let mut buffer = Vec::new();
    let mut writer = Writer::new(Vec::with_capacity(xml.len()));
    let mut in_change_info = 0_usize;
    let mut emptying = 0_usize;
    let mut changed = false;
    loop {
        let event = reader.read_event_into(&mut buffer).ok()?;
        match event {
            Event::Start(element) => {
                let local = element.local_name();
                if local.as_ref() == b"change-info" {
                    in_change_info += 1;
                }
                if emptying > 0 {
                    emptying += 1;
                } else if local.as_ref() == b"creator"
                    || local.as_ref() == b"initial-creator"
                    || (local.as_ref() == b"date" && in_change_info > 0)
                {
                    emptying = 1;
                }
                writer.write_event(Event::Start(element)).ok()?;
            }
            Event::End(element) => {
                let local = element.local_name();
                emptying = emptying.saturating_sub(1);
                if local.as_ref() == b"change-info" {
                    in_change_info = in_change_info.saturating_sub(1);
                }
                writer.write_event(Event::End(element)).ok()?;
            }
            Event::Text(_) | Event::CData(_) if emptying > 0 => {
                changed = true;
            }
            Event::Eof => break,
            event => writer.write_event(event).ok()?,
        }
        buffer.clear();
    }
    if !changed {
        Some(None)
    } else {
        Some(Some(writer.into_inner()))
    }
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
            ("xlam", "xl/workbook.xml", b"the add-in".as_slice()),
            (
                "ppam",
                "ppt/presentation.xml",
                b"the add-in slides".as_slice(),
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
    fn ods_odp_and_odf_master_and_chart_documents_are_recognized_by_their_mimetype() {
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
            (
                "odm",
                b"application/vnd.oasis.opendocument.text-master".as_slice(),
                b"the master".as_slice(),
            ),
            (
                "odc",
                b"application/vnd.oasis.opendocument.chart".as_slice(),
                b"the chart".as_slice(),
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

    fn prefixed_package_rels(relationships: &[String]) -> Vec<u8> {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><pr:Relationships xmlns:pr="http://schemas.openxmlformats.org/package/2006/relationships">{}</pr:Relationships>"#,
            relationships.concat()
        )
        .into_bytes()
    }

    fn prefixed_rels(target: &str, kind: &str) -> String {
        format!(r#"<pr:Relationship Id="rId1" Type="{kind}" Target="{target}"/>"#)
    }

    fn docx_with_author_history() -> Vec<u8> {
        let document = br#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>the document text stays</w:t></w:r><w:ins w:id="1" w:author="SWARM-DOC-AUTHOR" w:date="2026-01-02T03:04:05Z"><w:r><w:t>inserted text stays</w:t></w:r></w:ins><w:del w:id="2" w:author="SWARM-DOC-AUTHOR" w:date="2026-01-02T03:04:05Z"><w:r><w:delText>deleted text stays</w:delText></w:r></w:del></w:p></w:body></w:document>"#;
        let comments = br#"<w:comments xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:comment w:id="1" w:author="SWARM-DOC-AUTHOR" w:initials="SD" w:date="2026-01-02T03:04:05Z"><w:p><w:r><w:t>the comment text stays</w:t></w:r></w:p></w:comment></w:comments>"#;
        let people = br#"<w15:people xmlns:w15="http://schemas.microsoft.com/office/word/2012/wordml"><w15:person w15:author="SWARM-DOC-AUTHOR"><w15:presenceInfo w15:providerId="None" w15:userId="SWARM-DOC-AUTHOR"/></w15:person></w15:people>"#;
        let comments_extended = br#"<w15:commentsEx xmlns:w15="http://schemas.microsoft.com/office/word/2012/wordml"><w15:commentEx w15:paraId="00000001" w15:done="0"/></w15:commentsEx>"#;
        let types = br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="jpeg" ContentType="image/jpeg"/><Override PartName="/docProps/custom.xml" ContentType="application/vnd.openxmlformats-officedocument.custom-properties+xml"/><Override PartName="/docProps/thumbnail.jpeg" ContentType="image/jpeg"/><Override PartName="/word/commentsExtended.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.commentsExtended+xml"/></Types>"#;
        let package = package_rels(&[
            rels(
                "docProps/core.xml",
                "http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties",
            ),
            rels(
                "docProps/custom.xml",
                "http://schemas.openxmlformats.org/officeDocument/2006/relationships/custom-properties",
            ),
            rels(
                "docProps/thumbnail.jpeg",
                "http://schemas.openxmlformats.org/package/2006/relationships/metadata/thumbnail",
            ),
        ]);
        let document_rels = package_rels(&[
            rels(
                "comments.xml",
                "http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments",
            ),
            rels(
                "people.xml",
                "http://schemas.microsoft.com/office/2011/relationships/people",
            ),
            rels(
                "commentsExtended.xml",
                "http://schemas.microsoft.com/office/2011/relationships/commentsExtended",
            ),
        ]);
        let core = br#"<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:creator>SWARM-DOC-AUTHOR</dc:creator></cp:coreProperties>"#;
        zip(&[
            ("[Content_Types].xml", types),
            ("_rels/.rels", &package),
            ("word/document.xml", document),
            ("word/_rels/document.xml.rels", &document_rels),
            ("word/comments.xml", comments),
            ("word/people.xml", people),
            ("word/commentsExtended.xml", comments_extended),
            ("docProps/core.xml", core),
            (
                "docProps/custom.xml",
                br#"<Properties><property name="SWARM-DOC-AUTHOR"/></Properties>"#,
            ),
            (
                "docProps/thumbnail.jpeg",
                b"\xff\xd8SWARM-DOC-AUTHOR\xff\xd9",
            ),
        ])
    }

    #[test]
    fn docx_comment_and_tracked_change_authors_and_the_thumbnail_go() {
        let source = docx_with_author_history();
        let clean = strip_package(&source, Some("docx"))
            .expect("docx was refused")
            .expect("docx was already clean");
        let parts = unzip(&clean);
        for (name, data) in &parts {
            assert!(!contains(data, SECRET), "{name} kept the author");
        }
        assert!(contains(
            parts.get("word/document.xml").unwrap(),
            b"the document text stays"
        ));
        assert!(contains(
            parts.get("word/document.xml").unwrap(),
            b"inserted text stays"
        ));
        assert!(contains(
            parts.get("word/comments.xml").unwrap(),
            b"the comment text stays"
        ));
        assert!(!parts.contains_key("docProps/thumbnail.jpeg"));
        assert!(!parts.contains_key("docProps/custom.xml"));
        assert!(!contains(
            parts.get("[Content_Types].xml").unwrap(),
            b"thumbnail.jpeg"
        ));
        assert!(!contains(
            parts.get("[Content_Types].xml").unwrap(),
            b"custom.xml"
        ));
        assert!(!contains(parts.get("_rels/.rels").unwrap(), b"thumbnail"));
        assert!(!contains(
            parts.get("_rels/.rels").unwrap(),
            b"custom-properties"
        ));
        let again = strip_package(&clean, Some("docx"))
            .expect("clean docx was refused")
            .expect("clean docx changed again");
        assert_eq!(unzip(&again).len(), parts.len());
    }

    #[test]
    fn odf_change_info_creators_are_neutralised_and_content_is_kept() {
        let content = br#"<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:dc="http://purl.org/dc/elements/1.1/"><office:body><text:tracked-changes><text:changed-region text:id="ct1"><office:change-info><dc:creator>SWARM-DOC-AUTHOR</dc:creator><dc:date>2026-01-02T03:04:05</dc:date></office:change-info><text:insertion><text:p>the inserted text stays</text:p></text:insertion></text:changed-region></text:tracked-changes><text:p>the text stays</text:p></office:body></office:document-content>"#;
        let meta = br#"<office:document-meta xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:dc="http://purl.org/dc/elements/1.1/"><office:meta><dc:creator>SWARM-DOC-AUTHOR</dc:creator></office:meta></office:document-meta>"#;
        let source = zip(&[
            ("mimetype", b"application/vnd.oasis.opendocument.text"),
            ("content.xml", content),
            ("meta.xml", meta),
            ("META-INF/manifest.xml", b"<manifest/>"),
        ]);
        let clean = strip_package(&source, Some("odt"))
            .expect("odt was refused")
            .expect("odt was already clean");
        let parts = unzip(&clean);
        assert!(!contains(parts.get("content.xml").unwrap(), SECRET));
        assert!(contains(
            parts.get("content.xml").unwrap(),
            b"the inserted text stays"
        ));
        assert!(contains(
            parts.get("content.xml").unwrap(),
            b"the text stays"
        ));
        assert!(!contains(parts.get("meta.xml").unwrap(), SECRET));
    }

    #[test]
    fn a_package_with_a_different_extension_or_both_markers_is_refused() {
        let docx = docx();
        assert!(matches!(strip_package(&docx, Some("docx")), Some(Some(_))));
        assert_eq!(strip_package(&docx, Some("zip")), None);
        assert_eq!(strip_package(&docx, Some("txt")), None);
        assert_eq!(strip_package(&docx, None), None);

        let odt = zip(&[
            ("mimetype", b"application/vnd.oasis.opendocument.text"),
            ("content.xml", b"the text stays"),
            ("meta.xml", b"<office:meta/>"),
        ]);
        assert!(matches!(strip_package(&odt, Some("odt")), Some(Some(_))));
        assert_eq!(strip_package(&odt, Some("docx")), None);
        assert_eq!(strip_package(&odt, Some("zip")), None);

        let mut ambiguous = unzip(&odt);
        ambiguous.insert(
            "[Content_Types].xml".to_owned(),
            br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"/>"#
                .to_vec(),
        );
        ambiguous.insert(
            "word/document.xml".to_owned(),
            br#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"/>"#
                .to_vec(),
        );
        let rows = ambiguous
            .iter()
            .map(|(name, data)| (name.as_str(), data.as_slice()))
            .collect::<Vec<_>>();
        assert_eq!(strip_package(&zip(&rows), Some("odt")), None);
        assert_eq!(strip_package(&zip(&rows), Some("docx")), None);
    }

    #[test]
    fn a_prefixed_relationship_is_understood() {
        let document =
            br#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>the text stays</w:body></w:document>"#;
        let types = br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Override PartName="/docProps/custom.xml" ContentType="application/vnd.openxmlformats-officedocument.custom-properties+xml"/></Types>"#;
        let package = prefixed_package_rels(&[
            prefixed_rels(
                "docProps/core.xml",
                "http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties",
            ),
            prefixed_rels(
                "docProps/custom.xml",
                "http://schemas.openxmlformats.org/officeDocument/2006/relationships/custom-properties",
            ),
            prefixed_rels(
                "customXml/item1.xml",
                "http://schemas.openxmlformats.org/officeDocument/2006/relationships/customXml",
            ),
        ]);
        let core = br#"<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:creator>SWARM-DOC-AUTHOR</dc:creator></cp:coreProperties>"#;
        let source = zip(&[
            ("[Content_Types].xml", types),
            ("_rels/.rels", &package),
            ("word/document.xml", document),
            ("docProps/core.xml", core),
            (
                "docProps/custom.xml",
                br#"<Properties><property name="SWARM-DOC-AUTHOR"/></Properties>"#,
            ),
            ("customXml/item1.xml", b"<data>the data store stays</data>"),
        ]);
        let clean = strip_package(&source, Some("docx"))
            .expect("docx was refused")
            .expect("docx was already clean");
        let parts = unzip(&clean);
        assert!(parts.contains_key("customXml/item1.xml"));
        assert!(!parts.contains_key("docProps/custom.xml"));
        assert!(!contains(
            parts.get("_rels/.rels").unwrap(),
            b"custom-properties"
        ));
        assert!(!contains(
            parts.get("[Content_Types].xml").unwrap(),
            b"custom.xml"
        ));
        assert!(!contains(parts.get("docProps/core.xml").unwrap(), SECRET));
    }

    #[test]
    fn a_package_with_an_entry_outside_its_tree_is_refused() {
        let source = zip(&[
            (
                "[Content_Types].xml",
                br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"/>"#,
            ),
            ("word/document.xml", b"the document"),
            ("../escaped.xml", b"SWARM-DOC-AUTHOR"),
        ]);
        assert_eq!(strip_package(&source, Some("docx")), None);
    }

    #[test]
    fn a_package_over_the_declared_size_bound_is_refused() {
        let source = zip(&[
            (
                "[Content_Types].xml",
                br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"/>"#,
            ),
            ("word/document.xml", b"the document"),
            ("word/huge.bin", b"x"),
        ]);
        let mut patched = source.clone();
        let huge = u32::try_from(MAX_UNCOMPRESSED_BYTES).unwrap();
        let mut at = 0;
        while let Some(found) = patched[at..]
            .windows(4)
            .position(|window| window == b"PK\x03\x04")
        {
            let header = at + found;
            if patched.get(header + 30..header + 38) == Some(b"word/hug".as_slice()) {
                patched[header + 22..header + 26].copy_from_slice(&huge.to_le_bytes());
            }
            at = header + 4;
        }
        let mut at = 0;
        while let Some(found) = patched[at..]
            .windows(4)
            .position(|window| window == b"PK\x01\x02")
        {
            let header = at + found;
            let name_len = usize::from(u16::from_le_bytes(
                patched[header + 28..header + 30].try_into().unwrap(),
            ));
            let name = patched.get(header + 46..header + 46 + name_len);
            if name == Some(b"word/huge.bin".as_slice()) {
                patched[header + 24..header + 28].copy_from_slice(&huge.to_le_bytes());
            }
            at = header + 4;
        }
        assert_eq!(strip_package(&patched, Some("docx")), None);
    }

    #[test]
    fn a_package_over_the_entry_bound_is_refused() {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = ZipWriter::new(&mut cursor);
            for index in 0..=MAX_ENTRIES {
                writer
                    .start_file(
                        format!("word/part{index}.xml"),
                        SimpleFileOptions::default(),
                    )
                    .unwrap();
            }
            writer.finish().unwrap();
        }
        assert_eq!(strip_package(&cursor.into_inner(), Some("docx")), None);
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
