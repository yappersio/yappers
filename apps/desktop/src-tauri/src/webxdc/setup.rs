//! Yapp setup fields (ADR 0069): the typed values a Yapp asks its sender for before it goes out.
//!
//! A Yapp declares `[[yappers.setup]]` tables in `manifest.toml`. The picker shows a form built
//! from them; the host checks the sender's values here against the bundle's own fields and sends
//! them as the sender's first signed update of the new instance, payload
//! `{"yappersSetup": {"<id>": value, ...}}`. The app reads it from the normal update stream and
//! trusts it only from `webxdc.yappers.deployer`, the instance's sender. Nothing on the wire
//! changes: it is an ordinary update.
//!
//! Every manifest value is hostile text: bounded, checked and never markup. A declaration this
//! host cannot read whole (an unknown type, a bad bound, too many fields) refuses the Yapp as
//! "needs a newer version" instead of sending something that waits forever for its setup.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use serde_json::{Map, Value};

/// The most setup fields one Yapp declares.
///
/// bound: object -- the shape of one manifest; nothing accumulates.
pub(crate) const MAX_SETUP_FIELDS: usize = 16;
/// The most choices one `choice` field offers.
///
/// bound: object -- the shape of one manifest.
pub(crate) const MAX_SETUP_OPTIONS: usize = 16;
/// The most items a `list` field may allow.
///
/// bound: object -- the shape of one manifest.
pub(crate) const MAX_SETUP_LIST_ITEMS: u32 = 32;
/// The longest `text` value, in characters.
pub(crate) const MAX_SETUP_TEXT_CHARS: u32 = 1_000;
/// The longest `multiline` value, in characters.
pub(crate) const MAX_SETUP_MULTILINE_CHARS: u32 = 4_000;
/// The longest `list` item, in characters.
pub(crate) const MAX_SETUP_ITEM_CHARS: u32 = 500;
/// The largest magnitude a `number` bound or value may have (exact in an `f64` and in JSON).
const MAX_SETUP_NUMBER: f64 = 1e15;
const MAX_ID_BYTES: usize = 32;
const MAX_LABEL_CHARS: usize = 80;
const MAX_LABEL_BYTES: usize = 240;
const MAX_LANGUAGES: usize = 16;

/// The key of the setup update's payload.
pub(crate) const SETUP_PAYLOAD_KEY: &str = "yappersSetup";

/// One declared setup field, as the picker's form reads it.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SetupField {
    pub(crate) id: String,
    pub(crate) label: String,
    /// Translated labels by language tag; the form falls back to `label`.
    pub(crate) l10n: BTreeMap<String, String>,
    pub(crate) required: bool,
    #[serde(flatten)]
    pub(crate) kind: SetupKind,
}

/// A field's type and its bounds.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub(crate) enum SetupKind {
    Text {
        #[serde(rename = "maxLength")]
        max_length: u32,
    },
    Multiline {
        #[serde(rename = "maxLength")]
        max_length: u32,
    },
    Number {
        min: f64,
        max: f64,
        integer: bool,
        default: Option<f64>,
    },
    Bool {
        default: bool,
    },
    Choice {
        options: Vec<SetupOption>,
        default: Option<String>,
    },
    List {
        #[serde(rename = "minItems")]
        min_items: u32,
        #[serde(rename = "maxItems")]
        max_items: u32,
        #[serde(rename = "maxLength")]
        max_length: u32,
    },
}

/// One choice of a `choice` field.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SetupOption {
    pub(crate) id: String,
    pub(crate) label: String,
    pub(crate) l10n: BTreeMap<String, String>,
}

/// The manifest's setup declaration could not be read whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct InvalidSetupDeclaration;

/// The sender's values do not fit the fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum SetupValueError {
    #[error("a required setup value is missing")]
    Missing,
    #[error("a setup value does not fit its field")]
    Invalid,
    #[error("a setup value names no declared field")]
    Unknown,
    #[error("the setup values exceed one update")]
    TooLarge,
}

impl SetupValueError {
    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::Missing => "webxdc_setup_required",
            Self::Invalid | Self::Unknown | Self::TooLarge => "webxdc_setup_invalid",
        }
    }
}

/// `[[yappers.setup]]`: absent is no fields; anything present must read whole.
pub(crate) fn parse_setup(
    value: Option<&toml::Value>,
) -> Result<Vec<SetupField>, InvalidSetupDeclaration> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let tables = value.as_array().ok_or(InvalidSetupDeclaration)?;
    if tables.len() > MAX_SETUP_FIELDS {
        return Err(InvalidSetupDeclaration);
    }
    let mut ids = BTreeSet::new();
    let mut fields = Vec::with_capacity(tables.len());
    for table in tables {
        let field = parse_field(table.as_table().ok_or(InvalidSetupDeclaration)?)?;
        if !ids.insert(field.id.clone()) {
            return Err(InvalidSetupDeclaration);
        }
        fields.push(field);
    }
    Ok(fields)
}

fn parse_field(table: &toml::Table) -> Result<SetupField, InvalidSetupDeclaration> {
    const COMMON: &[&str] = &["id", "type", "label", "l10n", "required"];
    let id = plain_id(table.get("id"))?;
    let label = label(table.get("label"))?;
    let l10n = labels(table.get("l10n"))?;
    let required = match table.get("required") {
        None => false,
        Some(value) => value.as_bool().ok_or(InvalidSetupDeclaration)?,
    };
    let kind_name = table
        .get("type")
        .and_then(toml::Value::as_str)
        .ok_or(InvalidSetupDeclaration)?;
    let (kind, keys): (SetupKind, &[&str]) = match kind_name {
        "text" => (
            SetupKind::Text {
                max_length: bound(table.get("max_length"), 1, MAX_SETUP_TEXT_CHARS, 200)?,
            },
            &["max_length"],
        ),
        "multiline" => (
            SetupKind::Multiline {
                max_length: bound(table.get("max_length"), 1, MAX_SETUP_MULTILINE_CHARS, 1_000)?,
            },
            &["max_length"],
        ),
        "number" => {
            let min = number(table.get("min"))?.unwrap_or(-MAX_SETUP_NUMBER);
            let max = number(table.get("max"))?.unwrap_or(MAX_SETUP_NUMBER);
            let integer = match table.get("integer") {
                None => false,
                Some(value) => value.as_bool().ok_or(InvalidSetupDeclaration)?,
            };
            let default = number(table.get("default"))?;
            if min > max
                || default.is_some_and(|value| {
                    value < min || value > max || (integer && value.fract() != 0.0)
                })
            {
                return Err(InvalidSetupDeclaration);
            }
            (
                SetupKind::Number {
                    min,
                    max,
                    integer,
                    default,
                },
                &["min", "max", "integer", "default"],
            )
        }
        "bool" => (
            SetupKind::Bool {
                default: match table.get("default") {
                    None => false,
                    Some(value) => value.as_bool().ok_or(InvalidSetupDeclaration)?,
                },
            },
            &["default"],
        ),
        "choice" => {
            let options = choice_options(table.get("options"))?;
            let default = match table.get("default") {
                None => None,
                Some(value) => {
                    let id = value.as_str().ok_or(InvalidSetupDeclaration)?;
                    if !options.iter().any(|option| option.id == id) {
                        return Err(InvalidSetupDeclaration);
                    }
                    Some(id.to_owned())
                }
            };
            (
                SetupKind::Choice { options, default },
                &["options", "default"],
            )
        }
        "list" => {
            let max_items = bound(table.get("max_items"), 1, MAX_SETUP_LIST_ITEMS, 10)?;
            let min_items = bound(table.get("min_items"), 0, max_items, 0)?;
            (
                SetupKind::List {
                    min_items,
                    max_items,
                    max_length: bound(table.get("max_length"), 1, MAX_SETUP_ITEM_CHARS, 200)?,
                },
                &["min_items", "max_items", "max_length"],
            )
        }
        _ => return Err(InvalidSetupDeclaration),
    };
    // A key this host does not know may change what a value means: refuse rather than guess.
    if table
        .keys()
        .any(|key| !COMMON.contains(&key.as_str()) && !keys.contains(&key.as_str()))
    {
        return Err(InvalidSetupDeclaration);
    }
    Ok(SetupField {
        id,
        label,
        l10n,
        required,
        kind,
    })
}

fn choice_options(
    value: Option<&toml::Value>,
) -> Result<Vec<SetupOption>, InvalidSetupDeclaration> {
    let values = value
        .and_then(toml::Value::as_array)
        .ok_or(InvalidSetupDeclaration)?;
    if !(2..=MAX_SETUP_OPTIONS).contains(&values.len()) {
        return Err(InvalidSetupDeclaration);
    }
    let mut ids = BTreeSet::new();
    let mut options = Vec::with_capacity(values.len());
    for value in values {
        let table = value.as_table().ok_or(InvalidSetupDeclaration)?;
        if table
            .keys()
            .any(|key| !matches!(key.as_str(), "id" | "label" | "l10n"))
        {
            return Err(InvalidSetupDeclaration);
        }
        let option = SetupOption {
            id: plain_id(table.get("id"))?,
            label: label(table.get("label"))?,
            l10n: labels(table.get("l10n"))?,
        };
        if !ids.insert(option.id.clone()) {
            return Err(InvalidSetupDeclaration);
        }
        options.push(option);
    }
    Ok(options)
}

/// An id is `[a-z][a-z0-9_]*`, at most 32 bytes: a JSON key no app can confuse.
fn plain_id(value: Option<&toml::Value>) -> Result<String, InvalidSetupDeclaration> {
    let id = value
        .and_then(toml::Value::as_str)
        .ok_or(InvalidSetupDeclaration)?;
    let bytes = id.as_bytes();
    if bytes.is_empty()
        || bytes.len() > MAX_ID_BYTES
        || !bytes[0].is_ascii_lowercase()
        || !bytes
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'_')
    {
        return Err(InvalidSetupDeclaration);
    }
    Ok(id.to_owned())
}

/// HUNT-apps-9: a label the host shows is plain, clipped text with no control or direction
/// characters; one that is empty after that is refused.
fn label(value: Option<&toml::Value>) -> Result<String, InvalidSetupDeclaration> {
    let text = value
        .and_then(toml::Value::as_str)
        .ok_or(InvalidSetupDeclaration)?;
    plain_label(text).ok_or(InvalidSetupDeclaration)
}

fn plain_label(text: &str) -> Option<String> {
    let mut out = String::new();
    for (index, character) in text
        .chars()
        .filter(|character| crate::yapp_notify::shown_in_a_name(*character))
        .enumerate()
    {
        if index >= MAX_LABEL_CHARS || out.len() + character.len_utf8() > MAX_LABEL_BYTES {
            break;
        }
        out.push(character);
    }
    let out = out.trim().to_owned();
    (!out.is_empty()).then_some(out)
}

fn labels(
    value: Option<&toml::Value>,
) -> Result<BTreeMap<String, String>, InvalidSetupDeclaration> {
    let Some(value) = value else {
        return Ok(BTreeMap::new());
    };
    let table = value.as_table().ok_or(InvalidSetupDeclaration)?;
    if table.len() > MAX_LANGUAGES {
        return Err(InvalidSetupDeclaration);
    }
    let mut labels = BTreeMap::new();
    for (language, text) in table {
        if !super::archive::manifest_language(language) {
            return Err(InvalidSetupDeclaration);
        }
        labels.insert(language.clone(), label(Some(text))?);
    }
    Ok(labels)
}

fn bound(
    value: Option<&toml::Value>,
    min: u32,
    max: u32,
    default: u32,
) -> Result<u32, InvalidSetupDeclaration> {
    let Some(value) = value else {
        return Ok(default.clamp(min, max));
    };
    value
        .as_integer()
        .and_then(|number| u32::try_from(number).ok())
        .filter(|number| (min..=max).contains(number))
        .ok_or(InvalidSetupDeclaration)
}

fn number(value: Option<&toml::Value>) -> Result<Option<f64>, InvalidSetupDeclaration> {
    let Some(value) = value else {
        return Ok(None);
    };
    #[allow(clippy::cast_precision_loss)]
    let number = match value {
        toml::Value::Integer(number) => *number as f64,
        toml::Value::Float(number) => *number,
        _ => return Err(InvalidSetupDeclaration),
    };
    (number.is_finite() && number.abs() <= MAX_SETUP_NUMBER)
        .then_some(Some(number))
        .ok_or(InvalidSetupDeclaration)
}

/// The setup update's payload for `values`, checked against `fields`: every required field has a
/// value, every value fits its field, nothing else is named. Text is trimmed; an empty optional
/// value is left out.
pub(crate) fn setup_payload(
    fields: &[SetupField],
    values: &Map<String, Value>,
) -> Result<String, SetupValueError> {
    if values
        .keys()
        .any(|key| !fields.iter().any(|field| &field.id == key))
    {
        return Err(SetupValueError::Unknown);
    }
    let mut out = Map::new();
    for field in fields {
        match checked_value(field, values.get(&field.id))? {
            Some(value) => {
                out.insert(field.id.clone(), value);
            }
            None if field.required => return Err(SetupValueError::Missing),
            None => {}
        }
    }
    let payload = serde_json::json!({ SETUP_PAYLOAD_KEY: Value::Object(out) }).to_string();
    if payload.len() > hub_core::webxdc::WEBXDC_MAX_UPDATE_BYTES {
        return Err(SetupValueError::TooLarge);
    }
    Ok(payload)
}

fn checked_value(
    field: &SetupField,
    value: Option<&Value>,
) -> Result<Option<Value>, SetupValueError> {
    let Some(value) = value.filter(|value| !value.is_null()) else {
        return Ok(None);
    };
    match &field.kind {
        SetupKind::Text { max_length } => {
            let text = value.as_str().ok_or(SetupValueError::Invalid)?;
            Ok(plain_text(text, *max_length, false)?.map(Value::String))
        }
        SetupKind::Multiline { max_length } => {
            let text = value.as_str().ok_or(SetupValueError::Invalid)?;
            Ok(plain_text(text, *max_length, true)?.map(Value::String))
        }
        SetupKind::Number {
            min, max, integer, ..
        } => {
            let number = value.as_f64().ok_or(SetupValueError::Invalid)?;
            if !number.is_finite()
                || number < *min
                || number > *max
                || (*integer && number.fract() != 0.0)
            {
                return Err(SetupValueError::Invalid);
            }
            Ok(Some(value.clone()))
        }
        SetupKind::Bool { .. } => value
            .as_bool()
            .map(|flag| Some(Value::Bool(flag)))
            .ok_or(SetupValueError::Invalid),
        SetupKind::Choice { options, .. } => {
            let id = value.as_str().ok_or(SetupValueError::Invalid)?;
            if !options.iter().any(|option| option.id == id) {
                return Err(SetupValueError::Invalid);
            }
            Ok(Some(Value::String(id.to_owned())))
        }
        SetupKind::List {
            min_items,
            max_items,
            max_length,
        } => {
            let items = value.as_array().ok_or(SetupValueError::Invalid)?;
            if items.len() > *max_items as usize {
                return Err(SetupValueError::Invalid);
            }
            let mut kept: Vec<String> = Vec::with_capacity(items.len());
            for item in items {
                let text = item.as_str().ok_or(SetupValueError::Invalid)?;
                if let Some(text) = plain_text(text, *max_length, false)? {
                    if kept.contains(&text) {
                        return Err(SetupValueError::Invalid);
                    }
                    kept.push(text);
                }
            }
            if kept.is_empty() {
                return Ok(None);
            }
            if kept.len() < *min_items as usize {
                return Err(if field.required {
                    SetupValueError::Missing
                } else {
                    SetupValueError::Invalid
                });
            }
            Ok(Some(Value::Array(
                kept.into_iter().map(Value::String).collect(),
            )))
        }
    }
}

/// Text a person typed: no control characters (a newline only in `multiline`, `\r\n` read as
/// one), trimmed, within `max_chars`. Empty is no value.
fn plain_text(
    text: &str,
    max_chars: u32,
    multiline: bool,
) -> Result<Option<String>, SetupValueError> {
    let text = if multiline {
        text.replace("\r\n", "\n")
    } else {
        text.to_owned()
    };
    if text
        .chars()
        .any(|character| character.is_control() && !(multiline && character == '\n'))
    {
        return Err(SetupValueError::Invalid);
    }
    let text = text.trim();
    if text.chars().count() > max_chars as usize {
        return Err(SetupValueError::Invalid);
    }
    Ok((!text.is_empty()).then(|| text.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn declared(manifest: &str) -> Result<Vec<SetupField>, InvalidSetupDeclaration> {
        let value: toml::Value = toml::from_str(manifest).expect("test manifest parses");
        parse_setup(
            value
                .get("yappers")
                .and_then(|yappers| yappers.get("setup")),
        )
    }

    const POLL: &str = r#"
[[yappers.setup]]
id = "question"
type = "text"
label = "Question"
l10n = { tr = "Soru" }
required = true
max_length = 300

[[yappers.setup]]
id = "options"
type = "list"
label = "Options"
required = true
min_items = 2
max_items = 10
max_length = 120

[[yappers.setup]]
id = "mode"
type = "choice"
label = "Answers"
default = "single"
options = [
  { id = "single", label = "One answer", l10n = { tr = "Tek cevap" } },
  { id = "multiple", label = "Several answers" },
]
"#;

    fn values(json: serde_json::Value) -> Map<String, Value> {
        json.as_object()
            .cloned()
            .expect("test values are an object")
    }

    #[test]
    fn a_declaration_reads_with_its_bounds_and_labels() {
        let fields = declared(POLL).expect("the poll declaration reads");
        assert_eq!(fields.len(), 3);
        assert_eq!(fields[0].id, "question");
        assert_eq!(fields[0].l10n.get("tr").map(String::as_str), Some("Soru"));
        assert_eq!(fields[0].kind, SetupKind::Text { max_length: 300 });
        assert_eq!(
            fields[1].kind,
            SetupKind::List {
                min_items: 2,
                max_items: 10,
                max_length: 120
            }
        );
        let SetupKind::Choice { options, default } = &fields[2].kind else {
            panic!("a choice field");
        };
        assert_eq!(options.len(), 2);
        assert_eq!(default.as_deref(), Some("single"));
        let json = serde_json::to_value(&fields[1]).expect("serializes");
        assert_eq!(json["type"], "list");
        assert_eq!(json["minItems"], 2);
        assert!(declared("name = \"x\"\n").expect("no setup").is_empty());
    }

    #[test]
    fn a_declaration_this_host_cannot_read_whole_is_refused() {
        for manifest in [
            "[[yappers.setup]]\nid = \"a\"\ntype = \"color\"\nlabel = \"A\"\n",
            "[[yappers.setup]]\nid = \"A\"\ntype = \"text\"\nlabel = \"A\"\n",
            "[[yappers.setup]]\nid = \"a\"\ntype = \"text\"\nlabel = \"\u{202E}\"\n",
            "[[yappers.setup]]\nid = \"a\"\ntype = \"text\"\n",
            "[[yappers.setup]]\nid = \"a\"\ntype = \"text\"\nlabel = \"A\"\nmax_length = 100000\n",
            "[[yappers.setup]]\nid = \"a\"\ntype = \"text\"\nlabel = \"A\"\npattern = \".*\"\n",
            "[[yappers.setup]]\nid = \"a\"\ntype = \"list\"\nlabel = \"A\"\nmin_items = 5\nmax_items = 2\n",
            "[[yappers.setup]]\nid = \"a\"\ntype = \"number\"\nlabel = \"A\"\nmin = 3\nmax = 1\n",
            "[[yappers.setup]]\nid = \"a\"\ntype = \"choice\"\nlabel = \"A\"\noptions = [{ id = \"x\", label = \"X\" }]\n",
            "[[yappers.setup]]\nid = \"a\"\ntype = \"bool\"\nlabel = \"A\"\n[[yappers.setup]]\nid = \"a\"\ntype = \"bool\"\nlabel = \"B\"\n",
            "[yappers]\nsetup = \"question\"\n",
        ] {
            assert!(declared(manifest).is_err(), "{manifest}");
        }
        let many: String = (0..=MAX_SETUP_FIELDS)
            .map(|index| {
                format!("[[yappers.setup]]\nid = \"f{index}\"\ntype = \"bool\"\nlabel = \"F\"\n")
            })
            .collect();
        assert!(declared(&many).is_err());
    }

    #[test]
    fn values_are_checked_against_the_fields_and_trimmed() {
        let fields = declared(POLL).expect("reads");
        let payload = setup_payload(
            &fields,
            &values(serde_json::json!({
                "question": "  Lunch?  ",
                "options": ["Pizza", " ", "Salad"],
                "mode": "multiple",
            })),
        )
        .expect("fits");
        let parsed: Value = serde_json::from_str(&payload).expect("JSON");
        assert_eq!(
            parsed,
            serde_json::json!({ "yappersSetup": {
                "question": "Lunch?",
                "options": ["Pizza", "Salad"],
                "mode": "multiple",
            }})
        );
    }

    #[test]
    fn values_that_do_not_fit_are_refused() {
        let fields = declared(POLL).expect("reads");
        let cases = [
            (
                serde_json::json!({ "options": ["a", "b"] }),
                SetupValueError::Missing,
            ),
            (
                serde_json::json!({ "question": "Q", "options": ["a"] }),
                SetupValueError::Missing,
            ),
            (
                serde_json::json!({ "question": "Q", "options": ["a", "a"] }),
                SetupValueError::Invalid,
            ),
            (
                serde_json::json!({ "question": "Q\u{0007}", "options": ["a", "b"] }),
                SetupValueError::Invalid,
            ),
            (
                serde_json::json!({ "question": "Q\nR", "options": ["a", "b"] }),
                SetupValueError::Invalid,
            ),
            (
                serde_json::json!({ "question": "x".repeat(301), "options": ["a", "b"] }),
                SetupValueError::Invalid,
            ),
            (
                serde_json::json!({ "question": "Q", "options": ["a", "b"], "mode": "all" }),
                SetupValueError::Invalid,
            ),
            (
                serde_json::json!({ "question": "Q", "options": ["a", "b"], "extra": 1 }),
                SetupValueError::Unknown,
            ),
            (
                serde_json::json!({ "question": 5, "options": ["a", "b"] }),
                SetupValueError::Invalid,
            ),
        ];
        for (json, expected) in cases {
            assert_eq!(
                setup_payload(&fields, &values(json.clone())),
                Err(expected),
                "{json}"
            );
        }
        let eleven: Vec<String> = (0..11).map(|index| format!("o{index}")).collect();
        assert_eq!(
            setup_payload(
                &fields,
                &values(serde_json::json!({ "question": "Q", "options": eleven }))
            ),
            Err(SetupValueError::Invalid)
        );
    }

    #[test]
    fn numbers_and_multiline_keep_their_rules() {
        let fields = declared(
            "[[yappers.setup]]\nid = \"rounds\"\ntype = \"number\"\nlabel = \"Rounds\"\nmin = 1\nmax = 9\ninteger = true\n\
             [[yappers.setup]]\nid = \"notes\"\ntype = \"multiline\"\nlabel = \"Notes\"\nmax_length = 20\n",
        )
        .expect("reads");
        assert!(
            setup_payload(
                &fields,
                &values(serde_json::json!({ "rounds": 3, "notes": "a\r\nb" }))
            )
            .is_ok_and(|payload| payload.contains("a\\nb"))
        );
        assert_eq!(
            setup_payload(&fields, &values(serde_json::json!({ "rounds": 2.5 }))),
            Err(SetupValueError::Invalid)
        );
        assert_eq!(
            setup_payload(&fields, &values(serde_json::json!({ "rounds": 10 }))),
            Err(SetupValueError::Invalid)
        );
        assert_eq!(
            setup_payload(&fields, &values(serde_json::json!({ "notes": "a\tb" }))),
            Err(SetupValueError::Invalid)
        );
        assert_eq!(
            setup_payload(&fields, &Map::new()),
            Ok("{\"yappersSetup\":{}}".to_owned())
        );
    }
}
