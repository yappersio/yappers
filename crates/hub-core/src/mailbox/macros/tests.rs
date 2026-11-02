//! Signature omission is explicit and rejected at compile time when misplaced.

#![allow(clippy::unwrap_used)]

use crate::{
    codec::{CanonicalWireError, OpaqueExtensions, encode_canonical_body},
    wire::Ed25519Signature,
};
use std::{fs, process::Command};

mailbox_body! {
    /// Renaming the signature has no effect on its omission rule.
    RenamedSignature, max=131, ext=64, {
        /// A visible scalar in the signature preimage.
        number: u16,
        /// Deliberately not one of the historically recognized field names.
        proof: Ed25519Signature,
    }; signature = proof
}

mailbox_body! {
    /// A signature-shaped field remains signed unless explicitly selected.
    IncludedSignature, max=130, ext=64, {
        /// A signature-shaped payload included in this body's own signed bytes.
        signature: Ed25519Signature,
    }
}

#[test]
fn selected_signature_omission_is_independent_of_its_name() -> Result<(), CanonicalWireError> {
    let body = RenamedSignature {
        number: 300,
        proof: Ed25519Signature::from_bytes([9; 64]),
        ext: postcard::from_bytes(&[3, 2, 1, 7]).unwrap(),
    };
    assert_eq!(body.unsigned_bytes()?, [0xac, 2, 3, 2, 1, 7]);
    assert_eq!(RenamedSignature::STRUCTURAL_MAX_BYTES, 131);
    let included = IncludedSignature {
        signature: body.proof,
        ext: OpaqueExtensions::empty(),
    };
    assert_eq!(
        included.unsigned_bytes()?,
        encode_canonical_body(&included)?
    );
    assert_eq!(IncludedSignature::STRUCTURAL_MAX_BYTES, 128);
    Ok(())
}

#[test]
fn actual_marker_macro_accepts_renames_and_rejects_nonfinal_or_missing_fields() {
    let directory =
        std::env::temp_dir().join(format!("hub-signature-marker-{}", std::process::id()));
    fs::create_dir_all(&directory).unwrap();
    let helper = include_str!("signature_marker.rs");
    for (case, marker, success) in [
        ("renamed", "proof", true),
        ("nonfinal", "number", false),
        ("missing", "absent", false),
    ] {
        let source = format!(
            "#![deny(warnings)]\nmod mailbox {{ pub(crate) mod macros {{\n{helper}\n}} }}\ncrate::mailbox::macros::require_final_signature!({marker}; number, proof);\n"
        );
        let path = directory.join(format!("{case}.rs"));
        fs::write(&path, source).unwrap();
        let result = Command::new("rustc")
            .args([
                "--edition",
                "2024",
                "--crate-type",
                "lib",
                "--emit",
                "metadata",
            ])
            .arg("--out-dir")
            .arg(&directory)
            .arg(path)
            .output()
            .unwrap();
        assert_eq!(
            result.status.success(),
            success,
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        if !success {
            assert!(
                String::from_utf8_lossy(&result.stderr)
                    .contains("signature marker must name the final core field")
            );
        }
        fs::remove_file(directory.join(format!("{case}.rs"))).unwrap();
        let metadata = directory.join(format!("lib{case}.rmeta"));
        if metadata.is_file() {
            fs::remove_file(metadata).unwrap();
        }
    }
    fs::remove_dir(directory).unwrap();
}
