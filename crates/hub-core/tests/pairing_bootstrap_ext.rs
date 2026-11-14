//! W2 (AP-5): the pairing bootstrap extension's `anchor_core_generation` golden bytes.
//!
//! The extension is the last element of `PairingBootstrapBundle`, so these are exactly the bytes
//! that follow the bundle's fixed fields: the region length, field 1 (critical), the value length
//! and the Postcard `u32`.

use std::{collections::BTreeMap, fmt::Write as _};

use hub_core::pairing_bootstrap::PairingBootstrapBundleExt;

const GOLDEN: &str =
    include_str!("../../../testdata/wire-protocol/pairing-bootstrap-ext-vectors.txt");

fn ext(generation: Option<u32>) -> PairingBootstrapBundleExt {
    PairingBootstrapBundleExt {
        anchor_core_generation: generation,
        ..Default::default()
    }
}

fn vectors() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        (
            "anchor-core-generation",
            postcard::to_allocvec(&ext(Some(1_234))).unwrap(),
        ),
        (
            "anchor-core-generation-absent",
            postcard::to_allocvec(&ext(None)).unwrap(),
        ),
    ]
}

#[test]
fn checked_in_pairing_bootstrap_ext_vectors_are_exact() {
    let expected = parse_vectors(GOLDEN);
    let actual = vectors();
    assert_eq!(expected.len(), actual.len());
    for (name, bytes) in actual {
        assert_eq!(
            expected.get(name).unwrap(),
            &bytes,
            "vector changed: {name}"
        );
    }
}

#[test]
fn the_anchor_core_generation_round_trips() {
    for generation in [1, 4, 1_234, u32::MAX] {
        let bytes = postcard::to_allocvec(&ext(Some(generation))).unwrap();
        let decoded: PairingBootstrapBundleExt = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(decoded.anchor_core_generation, Some(generation));
    }
    let absent: PairingBootstrapBundleExt =
        postcard::from_bytes(&postcard::to_allocvec(&ext(None)).unwrap()).unwrap();
    assert_eq!(absent.anchor_core_generation, None);
}

#[test]
#[ignore = "manual pairing bootstrap extension vector regeneration"]
fn print_pairing_bootstrap_ext_vectors() {
    let mut output = String::from("# Hub pairing bootstrap extension vectors.\n");
    for (name, bytes) in vectors() {
        write!(output, "{name}=").unwrap();
        for byte in bytes {
            write!(output, "{byte:02x}").unwrap();
        }
        output.push('\n');
    }
    if let Some(path) = std::env::var_os("HUB_GOLDEN_OUTPUT") {
        std::fs::write(path, output).unwrap();
    } else {
        print!("{output}");
    }
}

fn parse_vectors(input: &str) -> BTreeMap<&str, Vec<u8>> {
    input
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let (name, value) = line.split_once('=').unwrap();
            let bytes = (0..value.len())
                .step_by(2)
                .map(|index| u8::from_str_radix(&value[index..index + 2], 16).unwrap())
                .collect();
            (name, bytes)
        })
        .collect()
}
