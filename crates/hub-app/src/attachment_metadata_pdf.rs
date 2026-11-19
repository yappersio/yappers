//! Document metadata out of a PDF before it is sent: the Info dictionary
//! (author, creator, producer, title, dates, custom keys) and the document
//! XMP metadata stream. The file is rewritten whole: only objects reachable
//! from the catalog are copied, so an incremental update's old revisions,
//! their Info dictionaries and their XMP streams do not survive either.
//!
//! The rewrite is deliberately conservative. Classic xref tables and xref
//! streams are read; objects inside an object stream are unpacked and written
//! as ordinary objects; a stream is copied byte for byte. An encrypted PDF,
//! a hybrid xref, an unsupported filter or any structure that does not add up
//! is `CannotStrip`, never a guess. Embedded files and JavaScript stay: they
//! are content, not metadata.

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    io::Read,
};

const MAX_OBJECTS: usize = 1_000_000;
const MAX_DEPTH: usize = 64;
const MAX_DECODED_STREAM: usize = 64 * 1024 * 1024;
const MAX_REVISIONS: usize = 128;

/// Whether `bytes` opens a PDF.
pub(super) fn is_pdf(bytes: &[u8]) -> bool {
    bytes.starts_with(b"%PDF-")
}

pub(super) fn is_pdf_name(extension: &str) -> bool {
    extension == "pdf"
}

type Dict = BTreeMap<Vec<u8>, Value>;

#[derive(Clone, Debug)]
enum Value {
    Null,
    Bool(bool),
    /// The token as written: a PDF number stays a number.
    Number(Vec<u8>),
    Name(Vec<u8>),
    String(Vec<u8>),
    Array(Vec<Value>),
    Dict(Dict),
    Ref(u32, u16),
    Stream(Dict, Vec<u8>),
}

#[derive(Clone, Copy)]
enum XrefEntry {
    Free,
    InUse { offset: usize, generation: u16 },
    Compressed { stream: u32 },
}

struct Document {
    bytes: Vec<u8>,
    header: Vec<u8>,
    xref: BTreeMap<u32, XrefEntry>,
    cache: RefCell<BTreeMap<u32, Value>>,
    loading: RefCell<BTreeSet<u32>>,
    object_streams: RefCell<BTreeMap<u32, BTreeMap<u32, Value>>>,
    root: (u32, u16),
    info: Option<(u32, u16)>,
    id: Option<Value>,
    revisions: usize,
}

struct Trailer {
    root: (u32, u16),
    info: Option<(u32, u16)>,
    id: Option<Value>,
    revisions: usize,
}

struct XrefChain {
    entries: BTreeMap<u32, XrefEntry>,
    root: (u32, u16),
    info: Option<(u32, u16)>,
    id: Option<Value>,
    revisions: usize,
}

/// `None` when the PDF cannot be read safely; `Some(None)` when it has no
/// document metadata to remove.
pub(super) fn strip_pdf(bytes: &[u8]) -> Option<Option<Vec<u8>>> {
    let document = Document::new(bytes)?;
    let trailer = document.trailer()?;
    let mut reachable = BTreeSet::new();
    let mut stack = vec![trailer.root];
    let mut changed = trailer.info.is_some() || trailer.revisions > 1;
    let info = trailer.info.map(|(number, _)| number);
    while let Some((number, generation)) = stack.pop() {
        if info == Some(number) || !reachable.insert(number) {
            continue;
        }
        let value = document.load_checked(number, generation)?;
        if is_metadata_object(&value) {
            changed = true;
            reachable.remove(&number);
            continue;
        }
        collect(&value, 0, &mut stack, &mut changed)?;
    }
    if !matches!(
        document.load_checked(trailer.root.0, trailer.root.1),
        Some(Value::Dict(_))
    ) {
        return None;
    }
    if !changed {
        return Some(None);
    }
    let clean = document.write(&reachable, trailer.root, trailer.id.as_ref())?;
    Some(Some(clean))
}

impl Document {
    fn new(bytes: &[u8]) -> Option<Self> {
        let header = header(bytes)?;
        let start = startxref(bytes)?;
        let chain = read_xref_chain(bytes, start)?;
        let document = Self {
            bytes: bytes.to_vec(),
            header,
            xref: chain.entries,
            cache: RefCell::new(BTreeMap::new()),
            loading: RefCell::new(BTreeSet::new()),
            object_streams: RefCell::new(BTreeMap::new()),
            root: chain.root,
            info: chain.info,
            id: chain.id,
            revisions: chain.revisions,
        };
        if !matches!(
            document.load_checked(chain.root.0, chain.root.1)?,
            Value::Dict(_)
        ) {
            return None;
        }
        Some(document)
    }

    fn trailer(&self) -> Option<Trailer> {
        Some(Trailer {
            root: self.root,
            info: self.info,
            id: self.id.clone(),
            revisions: self.revisions,
        })
    }

    fn load_checked(&self, number: u32, generation: u16) -> Option<Value> {
        match *self.xref.get(&number)? {
            XrefEntry::Free => None,
            XrefEntry::InUse {
                generation: found, ..
            } if found != generation => None,
            _ => self.load(number),
        }
    }

    fn load(&self, number: u32) -> Option<Value> {
        if let Some(value) = self.cache.borrow().get(&number) {
            return Some(value.clone());
        }
        if !self.loading.borrow_mut().insert(number) {
            return None;
        }
        let result = self.load_uncached(number);
        self.loading.borrow_mut().remove(&number);
        let value = result?;
        self.cache.borrow_mut().insert(number, value.clone());
        Some(value)
    }

    fn load_uncached(&self, number: u32) -> Option<Value> {
        match *self.xref.get(&number)? {
            XrefEntry::Free => None,
            XrefEntry::InUse { offset, generation } => {
                let (found, version, value) = parse_object(&self.bytes, offset, Some(self))?;
                if found != number || version != generation {
                    return None;
                }
                Some(value)
            }
            XrefEntry::Compressed { stream } => {
                self.load_object_stream(stream)?.get(&number).cloned()
            }
        }
    }

    /// The objects packed into an `/ObjStm`, decoded and parsed once.
    fn load_object_stream(&self, stream: u32) -> Option<BTreeMap<u32, Value>> {
        if let Some(objects) = self.object_streams.borrow().get(&stream) {
            return Some(objects.clone());
        }
        let value = self.load(stream)?;
        let Value::Stream(dict, data) = value else {
            return None;
        };
        let count = usize::try_from(dict_number(&dict, b"N")?).ok()?;
        let first = usize::try_from(dict_number(&dict, b"First")?).ok()?;
        if count > MAX_OBJECTS {
            return None;
        }
        let decoded = decode_stream(&dict, &data)?;
        let mut header = Parser::new(decoded.get(..first)?, 0);
        let mut pairs = Vec::with_capacity(count);
        for _ in 0..count {
            pairs.push((header.unsigned()?, header.unsigned()?));
        }
        let mut objects = BTreeMap::new();
        for (number, offset) in pairs {
            let at = first.checked_add(usize::try_from(offset).ok()?)?;
            let value = Parser::new(&decoded, at).value(0)?;
            if objects.insert(number, value).is_some() {
                return None;
            }
        }
        self.object_streams
            .borrow_mut()
            .insert(stream, objects.clone());
        Some(objects)
    }

    /// Writes every reachable object again, then a classic xref table and
    /// a trailer without `/Info`.
    fn write(
        &self,
        reachable: &BTreeSet<u32>,
        root: (u32, u16),
        id: Option<&Value>,
    ) -> Option<Vec<u8>> {
        let mut out = self.header.clone();
        let mut offsets: BTreeMap<u32, (usize, u16)> = BTreeMap::new();
        for number in reachable {
            let (generation, value) = self.load_with_generation(*number)?;
            if is_metadata_object(&value) {
                continue;
            }
            if matches!(&value, Value::Stream(dict, _) if is_type(dict, b"ObjStm")) {
                return None;
            }
            let offset = out.len();
            offsets.insert(*number, (offset, generation));
            out.extend_from_slice(format!("{number} {generation} obj\n").as_bytes());
            write_value(&mut out, &value, 0)?;
            out.extend_from_slice(b"\nendobj\n");
        }
        let max = *offsets.keys().max()?;
        if max >= MAX_OBJECTS as u32 {
            return None;
        }
        let xref_at = out.len();
        write_xref(&mut out, &offsets)?;
        let mut trailer = Dict::new();
        trailer.insert(
            b"Size".to_vec(),
            Value::Number((max + 1).to_string().into_bytes()),
        );
        trailer.insert(b"Root".to_vec(), Value::Ref(root.0, root.1));
        if let Some(id) = id {
            if !matches!(id, Value::Array(items) if items.len() == 2 && items.iter().all(|item| matches!(item, Value::String(_))))
            {
                return None;
            }
            trailer.insert(b"ID".to_vec(), id.clone());
        }
        out.extend_from_slice(b"trailer\n");
        write_value(&mut out, &Value::Dict(trailer), 0)?;
        out.extend_from_slice(format!("\nstartxref\n{xref_at}\n%%EOF\n").as_bytes());
        Some(out)
    }

    fn load_with_generation(&self, number: u32) -> Option<(u16, Value)> {
        let generation = match *self.xref.get(&number)? {
            XrefEntry::InUse { generation, .. } => generation,
            XrefEntry::Compressed { .. } => 0,
            XrefEntry::Free => return None,
        };
        Some((generation, self.load(number)?))
    }
}

fn header(bytes: &[u8]) -> Option<Vec<u8>> {
    if !bytes.starts_with(b"%PDF-") {
        return None;
    }
    let end = bytes
        .iter()
        .position(|byte| *byte == b'\n' || *byte == b'\r')?;
    if end > 32 {
        return None;
    }
    let mut header = bytes.get(..end)?.to_vec();
    header.push(b'\n');
    header.extend_from_slice(b"%\xe2\xe3\xcf\xd3\n");
    Some(header)
}

fn startxref(bytes: &[u8]) -> Option<usize> {
    let marker = b"startxref";
    let at = bytes
        .windows(marker.len())
        .rposition(|window| window == marker)?;
    let mut parser = Parser::new(bytes, at + marker.len());
    let offset = usize::try_from(parser.unsigned()?).ok()?;
    while parser
        .bytes
        .get(parser.at)
        .is_some_and(|byte| is_space(*byte))
    {
        parser.at += 1;
    }
    if !parser.starts_with(b"%%EOF") {
        return None;
    }
    Some(offset)
}

fn read_xref_chain(bytes: &[u8], start: usize) -> Option<XrefChain> {
    let mut entries = BTreeMap::new();
    let mut root = None;
    let mut info = None;
    let mut id = None;
    let mut seen = BTreeSet::new();
    let mut revisions = 0;
    let mut at = start;
    loop {
        if !seen.insert(at) || revisions >= MAX_REVISIONS {
            return None;
        }
        revisions += 1;
        let (current, trailer, previous) = read_xref_at(bytes, at)?;
        for (number, entry) in current {
            if number != 0 && !entries.contains_key(&number) {
                entries.insert(number, entry);
            }
        }
        if trailer.contains_key(b"Encrypt".as_slice())
            || trailer.contains_key(b"XRefStm".as_slice())
        {
            return None;
        }
        if root.is_none() {
            root = match trailer.get(b"Root".as_slice()) {
                Some(Value::Ref(number, generation)) => Some((*number, *generation)),
                Some(_) => return None,
                None => None,
            };
        }
        if info.is_none() {
            info = match trailer.get(b"Info".as_slice()) {
                Some(Value::Ref(number, generation)) => Some((*number, *generation)),
                Some(_) => return None,
                None => None,
            };
        }
        if id.is_none() {
            id = trailer.get(b"ID".as_slice()).cloned();
        }
        let Some(previous) = previous else {
            break;
        };
        at = previous;
    }
    Some(XrefChain {
        entries,
        root: root?,
        info,
        id,
        revisions,
    })
}

fn read_xref_at(
    bytes: &[u8],
    at: usize,
) -> Option<(BTreeMap<u32, XrefEntry>, Dict, Option<usize>)> {
    let mut parser = Parser::new(bytes, at);
    parser.skip_space();
    if parser.starts_with(b"xref") {
        return read_classic_xref(bytes, parser.at);
    }
    let (_, _, value) = parse_object_direct(bytes, at)?;
    let Value::Stream(dict, data) = value else {
        return None;
    };
    if !is_type(&dict, b"XRef") {
        return None;
    }
    let entries = read_xref_stream(&dict, &data)?;
    let previous = dict_number(&dict, b"Prev").map(|value| value as usize);
    Some((entries, dict, previous))
}

fn read_classic_xref(
    bytes: &[u8],
    at: usize,
) -> Option<(BTreeMap<u32, XrefEntry>, Dict, Option<usize>)> {
    let mut parser = Parser::new(bytes, at);
    parser.keyword(b"xref")?;
    let mut entries = BTreeMap::new();
    loop {
        parser.skip_space();
        if parser.starts_with(b"trailer") {
            parser.keyword(b"trailer")?;
            break;
        }
        let start = parser.unsigned()?;
        let count = parser.unsigned()?;
        if count > MAX_OBJECTS as u32 || start > MAX_OBJECTS as u32 {
            return None;
        }
        for index in 0..count {
            let number = start.checked_add(index)?;
            let offset = parser.unsigned()?;
            let generation = parser.unsigned()?;
            parser.skip_space();
            let kind = *parser.bytes.get(parser.at)?;
            parser.at += 1;
            let entry = match kind {
                b'n' => XrefEntry::InUse {
                    offset: offset as usize,
                    generation: u16::try_from(generation).ok()?,
                },
                b'f' => XrefEntry::Free,
                _ => return None,
            };
            if entries.insert(number, entry).is_some() {
                return None;
            }
        }
    }
    let trailer = match parser.value(0)? {
        Value::Dict(dict) => dict,
        _ => return None,
    };
    let previous = dict_number(&trailer, b"Prev").map(|value| value as usize);
    Some((entries, trailer, previous))
}

fn read_xref_stream(dict: &Dict, data: &[u8]) -> Option<BTreeMap<u32, XrefEntry>> {
    let widths = match dict.get(b"W".as_slice())? {
        Value::Array(items) if items.len() == 3 => items
            .iter()
            .map(|item| match item {
                Value::Number(raw) => parse_usize(raw),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()?,
        _ => return None,
    };
    if widths.iter().any(|width| *width > 8) {
        return None;
    }
    let row = widths.iter().sum::<usize>();
    if row == 0 {
        return None;
    }
    let size = usize::try_from(dict_number(dict, b"Size")?).ok()?;
    let sections: Vec<(usize, usize)> = match dict.get(b"Index".as_slice()) {
        None => vec![(0, size)],
        Some(Value::Array(items)) if items.len() % 2 == 0 => items
            .chunks_exact(2)
            .map(|pair| {
                Some((
                    usize::try_from(number_value(&pair[0])?).ok()?,
                    usize::try_from(number_value(&pair[1])?).ok()?,
                ))
            })
            .collect::<Option<Vec<_>>>()?,
        _ => return None,
    };
    let decoded = decode_stream(dict, data)?;
    let mut at = 0;
    let mut entries = BTreeMap::new();
    for (start, count) in sections {
        if count > MAX_OBJECTS || start > MAX_OBJECTS {
            return None;
        }
        for index in 0..count {
            let number = start.checked_add(index)?;
            let mut fields = [0_u64; 3];
            for (field, width) in fields.iter_mut().zip(&widths) {
                for _ in 0..*width {
                    let shifted = field.checked_shl(8)?;
                    *field = shifted | u64::from(*decoded.get(at)?);
                    at += 1;
                }
            }
            let kind = if widths[0] == 0 { 1 } else { fields[0] };
            let entry = match kind {
                0 => XrefEntry::Free,
                1 => XrefEntry::InUse {
                    offset: usize::try_from(fields[1]).ok()?,
                    generation: u16::try_from(fields[2]).ok()?,
                },
                2 => XrefEntry::Compressed {
                    stream: u32::try_from(fields[1]).ok()?,
                },
                _ => return None,
            };
            if entries.insert(u32::try_from(number).ok()?, entry).is_some() {
                return None;
            }
        }
    }
    if decoded.get(at..)?.iter().any(|byte| *byte != 0) {
        return None;
    }
    Some(entries)
}

fn decode_stream(dict: &Dict, data: &[u8]) -> Option<Vec<u8>> {
    let filter = match dict.get(b"Filter".as_slice()) {
        None => return Some(data.to_vec()),
        Some(Value::Name(name)) => name.clone(),
        Some(Value::Array(items)) if items.len() == 1 => match &items[0] {
            Value::Name(name) => name.clone(),
            _ => return None,
        },
        _ => return None,
    };
    if filter.as_slice() != b"FlateDecode" && filter.as_slice() != b"Fl" {
        return None;
    }
    let decoder = flate2::read::ZlibDecoder::new(data);
    let mut out = Vec::new();
    decoder
        .take((MAX_DECODED_STREAM + 1) as u64)
        .read_to_end(&mut out)
        .ok()?;
    if out.len() > MAX_DECODED_STREAM {
        return None;
    }
    let parms = match dict.get(b"DecodeParms".as_slice()) {
        None | Some(Value::Null) => None,
        Some(Value::Dict(dict)) => Some(dict.clone()),
        Some(Value::Array(items)) if items.len() == 1 => match &items[0] {
            Value::Dict(dict) => Some(dict.clone()),
            Value::Null => None,
            _ => return None,
        },
        _ => return None,
    };
    let predictor = parms
        .as_ref()
        .and_then(|parms| dict_number(parms, b"Predictor"))
        .unwrap_or(1);
    if predictor == 1 {
        return Some(out);
    }
    if !(10..=15).contains(&predictor) {
        return None;
    }
    let columns = parms
        .as_ref()
        .and_then(|parms| dict_number(parms, b"Columns"))
        .unwrap_or(1) as usize;
    if columns == 0 || columns > 1 << 20 {
        return None;
    }
    png_unpredict(&out, columns)
}

fn png_unpredict(data: &[u8], columns: usize) -> Option<Vec<u8>> {
    if columns == 0 {
        return None;
    }
    let row = columns.checked_add(1)?;
    if !data.len().is_multiple_of(row) {
        return None;
    }
    let mut out = Vec::with_capacity(data.len() / row * columns);
    let mut previous = vec![0_u8; columns];
    for chunk in data.chunks_exact(row) {
        let filter = chunk[0];
        let raw = &chunk[1..];
        let mut current = vec![0_u8; columns];
        for index in 0..columns {
            let left = if index == 0 { 0 } else { current[index - 1] };
            let up = previous[index];
            let up_left = if index == 0 { 0 } else { previous[index - 1] };
            current[index] = match filter {
                0 => raw[index],
                1 => raw[index].wrapping_add(left),
                2 => raw[index].wrapping_add(up),
                3 => raw[index].wrapping_add(((u16::from(left) + u16::from(up)) / 2) as u8),
                4 => raw[index].wrapping_add(paeth(left, up, up_left)),
                _ => return None,
            };
        }
        out.extend_from_slice(&current);
        previous = current;
    }
    Some(out)
}

fn paeth(left: u8, up: u8, up_left: u8) -> u8 {
    let prediction = i32::from(left) + i32::from(up) - i32::from(up_left);
    let left_distance = (prediction - i32::from(left)).abs();
    let up_distance = (prediction - i32::from(up)).abs();
    let up_left_distance = (prediction - i32::from(up_left)).abs();
    if left_distance <= up_distance && left_distance <= up_left_distance {
        left
    } else if up_distance <= up_left_distance {
        up
    } else {
        up_left
    }
}

fn is_type(dict: &Dict, kind: &[u8]) -> bool {
    matches!(dict.get(b"Type".as_slice()), Some(Value::Name(name)) if name.as_slice() == kind)
}

fn is_metadata_object(value: &Value) -> bool {
    match value {
        Value::Dict(dict) | Value::Stream(dict, _) => is_type(dict, b"Metadata"),
        _ => false,
    }
}

fn collect(
    value: &Value,
    depth: usize,
    stack: &mut Vec<(u32, u16)>,
    changed: &mut bool,
) -> Option<()> {
    if depth > MAX_DEPTH {
        return None;
    }
    match value {
        Value::Ref(number, generation) => stack.push((*number, *generation)),
        Value::Array(items) => {
            for item in items {
                collect(item, depth + 1, stack, changed)?;
            }
        }
        Value::Dict(dict) | Value::Stream(dict, _) => {
            if is_type(dict, b"Metadata") {
                *changed = true;
                return Some(());
            }
            for (key, value) in dict {
                if key.as_slice() == b"Metadata" {
                    *changed = true;
                    continue;
                }
                collect(value, depth + 1, stack, changed)?;
            }
        }
        _ => {}
    }
    Some(())
}

fn dict_number(dict: &Dict, key: &[u8]) -> Option<u32> {
    number_value(dict.get(key)?)
}

fn number_value(value: &Value) -> Option<u32> {
    match value {
        Value::Number(raw) => std::str::from_utf8(raw).ok()?.parse().ok(),
        _ => None,
    }
}

fn parse_usize(raw: &[u8]) -> Option<usize> {
    std::str::from_utf8(raw).ok()?.parse().ok()
}

fn write_xref(out: &mut Vec<u8>, offsets: &BTreeMap<u32, (usize, u16)>) -> Option<()> {
    out.extend_from_slice(b"xref\n0 1\n0000000000 65535 f \n");
    let numbers: Vec<u32> = offsets.keys().copied().collect();
    let mut index = 0;
    while index < numbers.len() {
        let start = numbers[index];
        let mut end = index + 1;
        while end < numbers.len() && numbers[end] == numbers[end - 1] + 1 {
            end += 1;
        }
        out.extend_from_slice(format!("{start} {}\n", end - index).as_bytes());
        for number in &numbers[index..end] {
            let (offset, generation) = offsets[number];
            out.extend_from_slice(format!("{offset:010} {generation:05} n \n").as_bytes());
        }
        index = end;
    }
    Some(())
}

fn write_value(out: &mut Vec<u8>, value: &Value, depth: usize) -> Option<()> {
    if depth > MAX_DEPTH {
        return None;
    }
    match value {
        Value::Null => out.extend_from_slice(b"null"),
        Value::Bool(true) => out.extend_from_slice(b"true"),
        Value::Bool(false) => out.extend_from_slice(b"false"),
        Value::Number(raw) => {
            if !valid_number(raw) {
                return None;
            }
            out.extend_from_slice(raw);
        }
        Value::Name(name) => write_name(out, name),
        Value::String(bytes) => {
            out.push(b'<');
            for byte in bytes {
                out.extend_from_slice(format!("{byte:02X}").as_bytes());
            }
            out.push(b'>');
        }
        Value::Array(items) => {
            out.push(b'[');
            for item in items {
                write_value(out, item, depth + 1)?;
                out.push(b' ');
            }
            out.push(b']');
        }
        Value::Dict(dict) => write_dict(out, dict, depth)?,
        Value::Ref(number, generation) => {
            out.extend_from_slice(format!("{number} {generation} R").as_bytes());
        }
        Value::Stream(dict, data) => {
            let mut dict = dict.clone();
            dict.insert(
                b"Length".to_vec(),
                Value::Number(data.len().to_string().into_bytes()),
            );
            write_dict(out, &dict, depth)?;
            out.extend_from_slice(b"\nstream\n");
            out.extend_from_slice(data);
            out.extend_from_slice(b"\nendstream");
        }
    }
    Some(())
}

fn write_dict(out: &mut Vec<u8>, dict: &Dict, depth: usize) -> Option<()> {
    out.extend_from_slice(b"<<");
    for (key, value) in dict {
        if key.as_slice() == b"Metadata" {
            continue;
        }
        out.push(b' ');
        write_name(out, key);
        out.push(b' ');
        write_value(out, value, depth + 1)?;
    }
    out.extend_from_slice(b" >>");
    Some(())
}

fn write_name(out: &mut Vec<u8>, name: &[u8]) {
    out.push(b'/');
    for &byte in name {
        if (0x21..=0x7e).contains(&byte)
            && !matches!(
                byte,
                b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%' | b'#'
            )
        {
            out.push(byte);
        } else {
            out.extend_from_slice(format!("#{byte:02X}").as_bytes());
        }
    }
}

fn valid_number(raw: &[u8]) -> bool {
    if raw.is_empty() {
        return false;
    }
    let mut digits = 0;
    let mut dots = 0;
    for (index, byte) in raw.iter().enumerate() {
        match *byte {
            b'+' | b'-' if index == 0 => {}
            b'.' => {
                dots += 1;
                if dots > 1 {
                    return false;
                }
            }
            b'0'..=b'9' => digits += 1,
            _ => return false,
        }
    }
    digits > 0
}

/// Parses one indirect object. `document` is present except while reading
/// the xref stream itself, whose `/Length` must be direct.
fn parse_object(bytes: &[u8], at: usize, document: Option<&Document>) -> Option<(u32, u16, Value)> {
    let mut parser = Parser::new(bytes, at);
    let number = parser.unsigned()?;
    let generation = u16::try_from(parser.unsigned()?).ok()?;
    parser.keyword(b"obj")?;
    let value = parser.value(0)?;
    parser.skip_space();
    let dict = match value {
        Value::Dict(dict) => dict,
        other => {
            parser.keyword(b"endobj")?;
            return Some((number, generation, other));
        }
    };
    if parser.keyword(b"stream").is_none() {
        parser.keyword(b"endobj")?;
        return Some((number, generation, Value::Dict(dict)));
    }
    match parser.bytes.get(parser.at) {
        Some(b'\r') => {
            parser.at += 1;
            if parser.bytes.get(parser.at) == Some(&b'\n') {
                parser.at += 1;
            }
        }
        Some(b'\n') => parser.at += 1,
        _ => return None,
    }
    let length = match dict.get(b"Length".as_slice()) {
        Some(Value::Number(raw)) => parse_usize(raw)?,
        Some(Value::Ref(number, _)) => match document?.load(*number)? {
            Value::Number(raw) => parse_usize(&raw)?,
            _ => return None,
        },
        _ => return None,
    };
    let data = bytes
        .get(parser.at..parser.at.checked_add(length)?)?
        .to_vec();
    let mut rest = Parser::new(bytes, parser.at + length);
    rest.skip_space();
    rest.keyword(b"endstream")?;
    rest.skip_space();
    rest.keyword(b"endobj")?;
    Some((number, generation, Value::Stream(dict, data)))
}

fn parse_object_direct(bytes: &[u8], at: usize) -> Option<(u32, u16, Value)> {
    parse_object(bytes, at, None)
}

struct Parser<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Parser<'a> {
    fn new(bytes: &'a [u8], at: usize) -> Self {
        Self { bytes, at }
    }

    fn skip_space(&mut self) {
        loop {
            match self.bytes.get(self.at) {
                Some(b'\0' | b'\t' | b'\n' | b'\x0c' | b'\r' | b' ') => self.at += 1,
                Some(b'%') => {
                    while let Some(byte) = self.bytes.get(self.at) {
                        self.at += 1;
                        if *byte == b'\n' || *byte == b'\r' {
                            break;
                        }
                    }
                }
                _ => return,
            }
        }
    }

    fn starts_with(&self, needle: &[u8]) -> bool {
        self.bytes.get(self.at..self.at + needle.len()) == Some(needle)
    }

    fn keyword(&mut self, word: &[u8]) -> Option<()> {
        self.skip_space();
        if !self.starts_with(word) {
            return None;
        }
        let after = self.at + word.len();
        if let Some(next) = self.bytes.get(after)
            && !is_space(*next)
            && !is_delimiter(*next)
        {
            return None;
        }
        self.at = after;
        Some(())
    }

    fn unsigned(&mut self) -> Option<u32> {
        self.skip_space();
        let start = self.at;
        while self
            .bytes
            .get(self.at)
            .is_some_and(|byte| byte.is_ascii_digit())
        {
            self.at += 1;
        }
        std::str::from_utf8(self.bytes.get(start..self.at)?)
            .ok()?
            .parse()
            .ok()
    }

    fn value(&mut self, depth: usize) -> Option<Value> {
        if depth > MAX_DEPTH {
            return None;
        }
        self.skip_space();
        match *self.bytes.get(self.at)? {
            b'/' => Some(Value::Name(self.name()?)),
            b'(' => Some(Value::String(self.literal_string()?)),
            b'<' if self.starts_with(b"<<") => Some(Value::Dict(self.dict(depth)?)),
            b'<' => Some(Value::String(self.hex_string()?)),
            b'[' => Some(Value::Array(self.array(depth)?)),
            b'+' | b'-' | b'.' | b'0'..=b'9' => self.number_or_reference(),
            b't' if self.keyword(b"true").is_some() => Some(Value::Bool(true)),
            b'f' if self.keyword(b"false").is_some() => Some(Value::Bool(false)),
            b'n' if self.keyword(b"null").is_some() => Some(Value::Null),
            _ => None,
        }
    }

    fn name(&mut self) -> Option<Vec<u8>> {
        if self.bytes.get(self.at) != Some(&b'/') {
            return None;
        }
        self.at += 1;
        let mut name = Vec::new();
        while let Some(byte) = self.bytes.get(self.at) {
            if is_space(*byte) || is_delimiter(*byte) {
                break;
            }
            if *byte == b'#' {
                let high = hex(self.bytes.get(self.at + 1).copied()?)?;
                let low = hex(self.bytes.get(self.at + 2).copied()?)?;
                name.push(high << 4 | low);
                self.at += 3;
            } else {
                name.push(*byte);
                self.at += 1;
            }
        }
        Some(name)
    }

    fn literal_string(&mut self) -> Option<Vec<u8>> {
        if self.bytes.get(self.at) != Some(&b'(') {
            return None;
        }
        self.at += 1;
        let mut depth = 1_usize;
        let mut out = Vec::new();
        while let Some(byte) = self.bytes.get(self.at) {
            self.at += 1;
            match *byte {
                b'\\' => {
                    let escaped = *self.bytes.get(self.at)?;
                    self.at += 1;
                    match escaped {
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'(' | b')' | b'\\' => out.push(escaped),
                        b'\r' => {
                            if self.bytes.get(self.at) == Some(&b'\n') {
                                self.at += 1;
                            }
                        }
                        b'\n' => {}
                        b'0'..=b'7' => {
                            let mut value = u16::from(escaped - b'0');
                            for _ in 0..2 {
                                let Some(next) = self.bytes.get(self.at).copied() else {
                                    break;
                                };
                                if !(b'0'..=b'7').contains(&next) {
                                    break;
                                }
                                value = value * 8 + u16::from(next - b'0');
                                self.at += 1;
                            }
                            out.push(u8::try_from(value).ok()?);
                        }
                        other => out.push(other),
                    }
                }
                b'(' => {
                    depth += 1;
                    out.push(b'(');
                }
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(out);
                    }
                    out.push(b')');
                }
                b'\r' => {
                    out.push(b'\n');
                    if self.bytes.get(self.at) == Some(&b'\n') {
                        self.at += 1;
                    }
                }
                other => out.push(other),
            }
        }
        None
    }

    fn hex_string(&mut self) -> Option<Vec<u8>> {
        if self.bytes.get(self.at) != Some(&b'<') {
            return None;
        }
        self.at += 1;
        let mut out = Vec::new();
        let mut high = None;
        loop {
            let byte = *self.bytes.get(self.at)?;
            self.at += 1;
            match byte {
                b'>' => {
                    if let Some(high) = high {
                        out.push(high << 4);
                    }
                    return Some(out);
                }
                b'0'..=b'9' | b'a'..=b'f' | b'A'..=b'F' => {
                    let value = hex(byte)?;
                    if let Some(high) = high.take() {
                        out.push(high << 4 | value);
                    } else {
                        high = Some(value);
                    }
                }
                byte if is_space(byte) => {}
                _ => return None,
            }
        }
    }

    fn dict(&mut self, depth: usize) -> Option<Dict> {
        if !self.starts_with(b"<<") {
            return None;
        }
        self.at += 2;
        let mut dict = BTreeMap::new();
        loop {
            self.skip_space();
            if self.starts_with(b">>") {
                self.at += 2;
                return Some(dict);
            }
            let key = self.name()?;
            let value = self.value(depth + 1)?;
            if dict.insert(key, value).is_some() {
                return None;
            }
        }
    }

    fn array(&mut self, depth: usize) -> Option<Vec<Value>> {
        if self.bytes.get(self.at) != Some(&b'[') {
            return None;
        }
        self.at += 1;
        let mut items = Vec::new();
        loop {
            self.skip_space();
            if self.bytes.get(self.at) == Some(&b']') {
                self.at += 1;
                return Some(items);
            }
            items.push(self.value(depth + 1)?);
        }
    }

    fn number_or_reference(&mut self) -> Option<Value> {
        let raw = self.number_token()?;
        let after = self.at;
        if let Some(reference) = self.reference(raw) {
            return Some(reference);
        }
        self.at = after;
        Some(Value::Number(raw.to_vec()))
    }

    fn number_token(&mut self) -> Option<&'a [u8]> {
        let start = self.at;
        while let Some(byte) = self.bytes.get(self.at) {
            if matches!(byte, b'+' | b'-' | b'.' | b'0'..=b'9') {
                self.at += 1;
            } else {
                break;
            }
        }
        let raw = self.bytes.get(start..self.at)?;
        valid_number(raw).then_some(raw)
    }

    fn reference(&mut self, raw: &[u8]) -> Option<Value> {
        let number: u32 = std::str::from_utf8(raw).ok()?.parse().ok()?;
        let after = self.at;
        self.skip_space();
        let generation = self.number_token()?;
        if generation.contains(&b'.') {
            self.at = after;
            return None;
        }
        let generation: u16 = std::str::from_utf8(generation).ok()?.parse().ok()?;
        self.skip_space();
        if self.bytes.get(self.at) != Some(&b'R') {
            self.at = after;
            return None;
        }
        self.at += 1;
        Some(Value::Ref(number, generation))
    }
}

fn is_space(byte: u8) -> bool {
    matches!(byte, b'\0' | b'\t' | b'\n' | b'\x0c' | b'\r' | b' ')
}

fn is_delimiter(byte: u8) -> bool {
    matches!(
        byte,
        b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
    )
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(holds(&clean, b"/Type /Catalog"));
        assert_eq!(strip_pdf(&clean), Some(None));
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
        let previous = startxref(&source).unwrap();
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

        // The xref stream's own offset is known; the object stream's follows it.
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
    fn png_predictor_rows_are_undone() {
        // Two Up-filtered rows of three bytes.
        let data = [2, 1, 2, 3, 2, 3, 3, 3];
        assert_eq!(png_unpredict(&data, 3), Some(vec![1, 2, 3, 4, 5, 6]));
        assert_eq!(png_unpredict(&data, 0), None);
        assert_eq!(png_unpredict(&[1, 1], 2), None);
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
        assert!(holds(&clean, b"/Type /Catalog"));
        assert_eq!(strip_pdf(&clean), Some(None));
    }
}
