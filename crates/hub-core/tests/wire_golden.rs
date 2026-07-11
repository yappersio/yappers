mod support;

use std::{collections::BTreeMap, fmt::Write as _};

use support::golden_vectors;

const GOLDEN_VECTORS: &str = include_str!("../../../testdata/wire-v1/golden-vectors.txt");

#[test]
fn checked_in_wire_golden_vectors_are_exact() {
    let expected = parse_vectors(GOLDEN_VECTORS);
    let actual = golden_vectors();

    assert_eq!(actual.len(), 86);
    assert_eq!(expected.len(), actual.len(), "golden vector count changed");
    for (name, bytes) in actual {
        let golden = expected
            .get(name)
            .unwrap_or_else(|| panic!("missing checked-in vector {name}"));
        assert_eq!(golden, &bytes, "golden bytes changed for {name}");
    }
}

#[test]
#[ignore = "manual golden fixture regeneration"]
fn print_wire_golden_vectors() {
    let rendered = render_vectors();
    if let Some(path) = std::env::var_os("HUB_GOLDEN_OUTPUT") {
        std::fs::write(path, rendered).expect("write requested golden output");
    } else {
        print!("{rendered}");
    }
}

fn parse_vectors(input: &str) -> BTreeMap<&str, Vec<u8>> {
    let mut vectors = BTreeMap::new();
    for line in input.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (name, hex) = line.split_once('=').expect("golden NAME=HEX line");
        assert!(!name.is_empty(), "golden vector name must not be empty");
        assert_eq!(hex.len() % 2, 0, "golden vector {name} has half a byte");
        let bytes = (0..hex.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).unwrap())
            .collect();
        assert!(
            vectors.insert(name, bytes).is_none(),
            "duplicate vector {name}"
        );
    }
    vectors
}

fn render_vectors() -> String {
    let mut output = String::new();
    output.push_str("# Hub V1 canonical golden vectors. Names and bytes are protocol contracts.\n");
    for (name, bytes) in golden_vectors() {
        write!(output, "{name}=").unwrap();
        for byte in bytes {
            write!(output, "{byte:02x}").unwrap();
        }
        output.push('\n');
    }
    output
}
