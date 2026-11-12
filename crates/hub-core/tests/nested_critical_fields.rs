//! Every canonical body that embeds a child carrying an extension region, or a child that checks
//! nested regions of its own, must check that child too: otherwise a critical field the build does
//! not know rides inside a signed or hashed body unread (P-FORWARD-COMPAT D2).
//!
//! This walks the crate's sources, so a new body cannot skip the check unnoticed. A child counts as
//! checked when the parent's nested validator names its field, or when the parent forwards that
//! child's region as its own (the region then ends the parent's encoding and the codec reads it).
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

struct Body {
    /// Whether the body carries an extension region (its own or a forwarded one).
    region: bool,
    /// The text of its nested-region validator; `None` when it has none.
    nested: Option<String>,
    /// The field whose region the body forwards as its own.
    forwarded: Option<String>,
}

fn sources(dir: &Path, out: &mut Vec<String>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs")
            && !path.file_name().unwrap().to_string_lossy().contains("test")
        {
            out.push(fs::read_to_string(&path).unwrap());
        }
    }
}

/// The text inside the braces that open at or after `from`.
fn braced(text: &str, from: usize) -> &str {
    let open = from + text[from..].find('{').unwrap();
    let mut depth = 0_usize;
    for (offset, byte) in text[open..].bytes().enumerate() {
        match byte {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return &text[open + 1..open + offset];
                }
            }
            _ => {}
        }
    }
    ""
}

/// The text from the start up to the parenthesis that closes the first one opened.
fn parenthesized(text: &str) -> &str {
    let mut depth = 0_usize;
    for (offset, byte) in text.bytes().enumerate() {
        match byte {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return &text[..offset];
                }
            }
            _ => {}
        }
    }
    text
}

fn identifier_after<'a>(text: &'a str, marker: &str) -> Option<&'a str> {
    let rest = &text[text.find(marker)? + marker.len()..];
    let end = rest
        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .unwrap_or(rest.len());
    (end > 0).then(|| &rest[..end])
}

fn positions<'a>(text: &'a str, marker: &'a str) -> impl Iterator<Item = usize> + 'a {
    text.match_indices(marker).map(|(at, _)| at)
}

fn type_names(ty: &str) -> BTreeSet<&str> {
    ty.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|word| word.starts_with(|c: char| c.is_ascii_uppercase()))
        .collect()
}

#[test]
fn every_body_checks_each_child_that_carries_a_region() {
    let mut files = Vec::new();
    sources(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut files,
    );
    let text = files.join("\n");

    let mut structs = BTreeMap::new();
    for marker in ["pub struct ", "pub(crate) struct "] {
        for at in positions(&text, marker) {
            let Some(name) = identifier_after(&text[at..], marker) else {
                continue;
            };
            let header_end = at + text[at..].find(['{', ';', '(']).unwrap();
            if text.as_bytes()[header_end] == b'{' {
                structs.insert(name.to_owned(), braced(&text, at).to_owned());
            }
        }
    }

    let mut bodies = BTreeMap::new();
    for at in positions(&text, "canonical_body!(") {
        let args = parenthesized(&text[at..]);
        let name = args["canonical_body!(".len()..]
            .trim_start()
            .split([',', ' ', '\n'])
            .next()
            .unwrap()
            .rsplit("::")
            .next()
            .unwrap()
            .to_owned();
        if name.starts_with('$') {
            continue;
        }
        bodies.insert(
            name,
            Body {
                region: args.contains("ext =") || args.contains("forward_ext ="),
                nested: args
                    .split_once("nested =")
                    .map(|(_, nested)| nested.to_owned()),
                forwarded: identifier_after(args, "forward_ext = ").map(str::to_owned),
            },
        );
    }
    for at in positions(&text, "CanonicalBody for ") {
        let Some(name) = identifier_after(&text[at..], "CanonicalBody for ") else {
            continue;
        };
        let block = braced(&text, at);
        let region = block
            .split_once("fn extensions")
            .map(|(_, rest)| &rest[..rest.len().min(200)]);
        bodies.insert(
            name.to_owned(),
            Body {
                region: region.is_some_and(|rest| !rest.contains("None")),
                nested: block
                    .find("fn validate_nested_regions")
                    .map(|nested| braced(block, nested).to_owned()),
                forwarded: region
                    .and_then(|rest| identifier_after(rest, "self.").map(str::to_owned)),
            },
        );
    }
    assert!(bodies.len() > 300, "the source walk found too few bodies");

    let checked_by_parent: BTreeSet<&str> = bodies
        .iter()
        .filter(|(_, body)| body.region || body.nested.is_some())
        .map(|(name, _)| name.as_str())
        .collect();
    let mut unchecked = Vec::new();
    for (name, body) in &bodies {
        let Some(fields) = structs.get(name) else {
            continue;
        };
        for line in fields.lines().map(str::trim) {
            let Some((field, ty)) = line.split_once(':') else {
                continue;
            };
            if line.starts_with("//") || ty.contains("CanonicalBytes") {
                continue;
            }
            let field = field
                .trim_start_matches("pub(crate)")
                .trim_start_matches("pub");
            let field = field.trim();
            if body.forwarded.as_deref() == Some(field)
                || body
                    .nested
                    .as_deref()
                    .is_some_and(|nested| nested.contains(&format!(".{field}")))
            {
                continue;
            }
            for child in type_names(ty) {
                if child != name && checked_by_parent.contains(child) {
                    unchecked.push(format!("{name}.{field}: {child}"));
                }
            }
        }
    }
    assert!(
        unchecked.is_empty(),
        "bodies embed a region-carrying child without checking it: {unchecked:#?}"
    );
}
