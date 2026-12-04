//! Never brick (docs/design/never-brick.md): every bound on stored or signed state carries a
//! label that says its class and what frees it. This test reads the source files and fails when
//! a bound constant has no label, or when a label is malformed or names an unknown class or lane.
//!
//! A label is one doc-comment line in the doc block right above the constant:
//!
//! ```text
//! /// bound: <class> -- <what frees it, or why nothing accumulates>
//! ```
//!
//! with `<class>` one of `live`, `stranger`, `object`, `counter`, or
//! `history-pending:<lane>` for a history-bounded limit that a running lane removes.

use std::{
    fs,
    path::{Path, PathBuf},
};

/// Source trees whose bound constants guard stored or signed state.
const SCANNED_DIRS: &[&str] = &[
    "crates/hub-core/src",
    "crates/hub-store/src",
    "crates/hub-mailbox-store/src",
    "crates/hub-viewbase/src",
    "crates/hub-room/src",
];

/// Single files outside those trees that hold stored-state bounds.
const SCANNED_FILES: &[&str] = &[
    "crates/hub-app/src/short_codes.rs",
    "crates/hub-app/src/scoped_room/index.rs",
    "crates/hub-app/src/scoped_room/index/flood.rs",
    "crates/hub-app/src/friend_resync.rs",
    "crates/hub-app/src/account_restore.rs",
    "crates/hub-app/src/account_network_supervisor.rs",
];

/// Limits files: every numeric constant there is a bound unless its name says it is the shape
/// of one item (a size, a duration, a dimension).
const LIMITS_FILES: &[&str] = &[
    "crates/hub-core/src/limits.rs",
    "crates/hub-core/src/mailbox/limits.rs",
];

const SHAPE_SUFFIXES: &[&str] = &[
    "_BYTES",
    "_CHARS",
    "_MS",
    "_US",
    "_SECONDS",
    "_SECS",
    "_MINUTES",
    "_DAYS",
    "_DIMENSION",
    "_PIXELS",
    "_BITS",
    "_LEVEL",
    "_HZ",
    "_BPS",
    "_PERCENT",
    "_MULTIPLIER",
];

/// Name parts that mark an aggregate budget anywhere in the scanned files.
const AGGREGATE_PARTS: &[&str] = &["TOTAL", "BUDGET", "QUOTA", "PER_ACCOUNT"];
const NOT_AGGREGATE_SUFFIXES: &[&str] = &["_MS", "_VERSION", "_KEY_BYTES"];

const NUMERIC_TYPES: &[&str] = &[
    "usize", "u8", "u16", "u32", "u64", "u128", "isize", "i8", "i16", "i32", "i64", "i128",
];

const CLASSES: &[&str] = &["live", "stranger", "object", "counter"];

/// Lanes that own a history-bounded limit. When a lane lands, its labels change to a real
/// class and the lane leaves this list. `unowned` marks a history bound no lane removes yet; the
/// owner assigns one.
const PENDING_LANES: &[&str] = &["gov-checkpoint", "unowned"];

const TAG_PREFIX: &str = "/// bound:";

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("workspace root")
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .unwrap_or_else(|error| panic!("read {}: {error}", dir.display()))
        .map(|entry| entry.expect("dir entry").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn is_test_file(rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    rel.contains("/tests/")
        || rel.contains("/test_support/")
        || rel.contains("/model_tests/")
        || rel.contains("/crash_tests/")
        || matches!(name, "tests.rs" | "test_support.rs" | "test_hooks.rs")
        || name.ends_with("_tests.rs")
}

/// `(name, type)` of a `const NAME: Type =` line, any visibility.
fn parse_const(line: &str) -> Option<(&str, &str)> {
    let mut rest = line.trim_start();
    if let Some(after) = rest.strip_prefix("pub") {
        let after = after.trim_start();
        rest = if let Some(scoped) = after.strip_prefix('(') {
            scoped.split_once(')')?.1.trim_start()
        } else {
            after
        };
    }
    let rest = rest.strip_prefix("const ")?.trim_start();
    let (name, rest) = rest.split_once(':')?;
    let name = name.trim();
    let starts_upper = name.chars().next().is_some_and(|c| c.is_ascii_uppercase());
    if !starts_upper
        || !name
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
    {
        return None;
    }
    let (ty, _) = rest.split_once('=')?;
    Some((name, ty.trim()))
}

fn is_max(name: &str) -> bool {
    name.starts_with("MAX_") || name.contains("_MAX_") || name.ends_with("_MAX")
}

/// A `*_CAP` or `*_LIMIT` name (review of 671950835), not a duration.
fn is_cap(name: &str) -> bool {
    (name.ends_with("_CAP")
        || name.contains("_CAP_")
        || name.ends_with("_LIMIT")
        || name.contains("_LIMIT_"))
        && !SHAPE_SUFFIXES.iter().any(|suffix| name.ends_with(suffix))
}

fn needs_label(rel: &str, name: &str, ty: &str) -> bool {
    if !NUMERIC_TYPES.contains(&ty) {
        return false;
    }
    if is_max(name) || is_cap(name) {
        return true;
    }
    if AGGREGATE_PARTS.iter().any(|part| name.contains(part))
        && !NOT_AGGREGATE_SUFFIXES
            .iter()
            .any(|suffix| name.ends_with(suffix))
    {
        return true;
    }
    LIMITS_FILES.contains(&rel) && !SHAPE_SUFFIXES.iter().any(|suffix| name.ends_with(suffix))
}

/// Checks one label line; `None` when it is well formed.
fn label_error(tag: &str) -> Option<String> {
    let body = tag.strip_prefix(TAG_PREFIX)?.trim();
    let Some((class, text)) = body.split_once(" -- ") else {
        return Some(format!("label `{tag}` lacks ` -- <what frees it>`"));
    };
    if text.trim().is_empty() {
        return Some(format!("label `{tag}` says nothing about what frees it"));
    }
    let class = class.trim();
    if CLASSES.contains(&class) {
        return None;
    }
    if let Some(lane) = class.strip_prefix("history-pending:") {
        if PENDING_LANES.contains(&lane) {
            return None;
        }
        return Some(format!("label `{tag}` names unknown lane `{lane}`"));
    }
    if class.starts_with("history") {
        return Some(format!(
            "label `{tag}`: a history-bounded limit is forbidden; fix it or name the lane fixing it \
             as `history-pending:<lane>`"
        ));
    }
    Some(format!("label `{tag}` has unknown class `{class}`"))
}

/// The doc block (doc comments and attributes) directly above line `index`.
fn doc_block(lines: &[&str], index: usize) -> Vec<String> {
    let mut block = Vec::new();
    let mut at = index;
    while at > 0 {
        let line = lines[at - 1].trim();
        if line.starts_with("///") || line.starts_with("#[") {
            block.push(line.to_owned());
            at -= 1;
        } else {
            break;
        }
    }
    block
}

fn scan_file(root: &Path, path: &Path, problems: &mut Vec<String>, labelled: &mut usize) {
    let rel = relative(root, path);
    if is_test_file(&rel) {
        return;
    }
    let source =
        fs::read_to_string(path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    let lines: Vec<&str> = source.lines().collect();
    for (index, line) in lines.iter().enumerate() {
        // An inline test module at the end of the file ends the scan.
        if line.starts_with("#[cfg(test)]")
            && lines.get(index + 1).is_some_and(|next| {
                let next = next.trim_start();
                let next = next.strip_prefix("pub ").unwrap_or(next);
                next.starts_with("mod ") && next.trim_end().ends_with('{')
            })
        {
            break;
        }
        if line.trim_start().starts_with(TAG_PREFIX) {
            if let Some(error) = label_error(line.trim()) {
                problems.push(format!("{rel}:{}: {error}", index + 1));
            }
            continue;
        }
        let Some((name, ty)) = parse_const(line) else {
            continue;
        };
        let block = doc_block(&lines, index);
        let tags = block
            .iter()
            .filter(|line| line.starts_with(TAG_PREFIX))
            .count();
        if tags > 1 {
            problems.push(format!("{rel}:{}: `{name}` has {tags} labels", index + 1));
        }
        if tags > 0 {
            *labelled += 1;
        } else if needs_label(&rel, name, ty) {
            problems.push(format!(
                "{rel}:{}: bound `{name}` has no `/// bound: <class> -- <what frees it>` label \
                 (docs/design/never-brick.md)",
                index + 1
            ));
        }
    }
}

#[test]
fn every_bound_on_stored_or_signed_state_is_labelled() {
    let root = workspace_root();
    let mut files = Vec::new();
    for dir in SCANNED_DIRS {
        rust_files(&root.join(dir), &mut files);
    }
    files.extend(SCANNED_FILES.iter().map(|file| root.join(file)));
    let mut problems = Vec::new();
    let mut labelled = 0;
    for file in &files {
        scan_file(&root, file, &mut problems, &mut labelled);
    }
    assert!(
        problems.is_empty(),
        "{} bound label problem(s):\n{}",
        problems.len(),
        problems.join("\n")
    );
    // Guards against the scan silently matching nothing (a moved tree, a changed layout).
    assert!(labelled > 800, "only {labelled} labelled bounds found");
}

#[test]
fn label_checker_accepts_and_refuses_what_the_rule_says() {
    assert_eq!(
        label_error("/// bound: live -- freed when a device is removed."),
        None
    );
    assert_eq!(
        label_error("/// bound: history-pending:gov-checkpoint -- A1."),
        None
    );
    // L11 landed: its lane takes no label any more.
    assert!(label_error("/// bound: history-pending:retired-peers -- L11.").is_some());
    assert!(label_error("/// bound: live").is_some());
    assert!(label_error("/// bound: live -- ").is_some());
    assert!(label_error("/// bound: history -- grows forever.").is_some());
    assert!(label_error("/// bound: history-pending:nobody -- x.").is_some());
    assert!(label_error("/// bound: history-pending:spaces -- a landed lane.").is_some());
    assert!(label_error("/// bound: history-pending:m19-epochs -- a landed lane.").is_some());
    assert!(label_error("/// bound: forever -- x.").is_some());
    assert!(needs_label(
        "crates/hub-store/src/x.rs",
        "MAX_ROWS",
        "usize"
    ));
    assert!(needs_label(
        "crates/hub-store/src/x.rs",
        "ROWS_TOTAL",
        "u64"
    ));
    assert!(!needs_label("crates/hub-store/src/x.rs", "ROWS", "usize"));
    assert!(needs_label(
        "crates/hub-store/src/x.rs",
        "REF_LOG_CAP",
        "u16"
    ));
    assert!(needs_label(
        "crates/hub-store/src/x.rs",
        "ROW_LIMIT",
        "usize"
    ));
    assert!(!needs_label(
        "crates/hub-store/src/x.rs",
        "RETRY_CAP_MS",
        "u64"
    ));
    assert!(!needs_label(
        "crates/hub-store/src/x.rs",
        "MAX_NAME",
        "&str"
    ));
    assert!(needs_label(
        "crates/hub-core/src/limits.rs",
        "ROOM_HEADS",
        "usize"
    ));
    assert!(!needs_label(
        "crates/hub-core/src/limits.rs",
        "ROOM_BODY_BYTES",
        "usize"
    ));
    assert_eq!(
        parse_const("    pub(in crate::x) const MAX_A: u64 = 3;"),
        Some(("MAX_A", "u64"))
    );
    assert_eq!(parse_const("const _: () = assert!(true);"), None);
}
