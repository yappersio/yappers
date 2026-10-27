//! Restrictive grant classification never exempts another member of a group.

#![allow(clippy::unwrap_used)]

use super::*;
use crate::{schema, tables, test_support::Fixture};

#[test]
fn restrictive_grants_only_exempt_current_grant_rows_and_preserve_explicit_growth() {
    let f = Fixture::new(1);
    let tx = WriteTransaction::new(f.store.db.begin_write().unwrap()).unwrap();
    tx.put(schema::GRANTS, b"grant", Some(vec![1])).unwrap();
    assert!(tx.protects_headroom().unwrap());
    tx.allow_restrictive_grants().unwrap();
    assert!(!tx.protects_headroom().unwrap());
    tx.mark_control_growth().unwrap();
    tx.allow_restrictive_grants().unwrap();
    assert!(tx.protects_headroom().unwrap());
    tx.reject_request().unwrap();
    tx.put(schema::ACTIVATIONS, b"activation", Some(vec![2]))
        .unwrap();
    tx.put(schema::GRANTS, b"grant", Some(vec![3])).unwrap();
    tx.allow_restrictive_grants().unwrap();
    assert!(tx.protects_headroom().unwrap());
}

#[test]
fn accepted_growth_stays_protected_even_when_a_later_member_revokes_the_same_grant() {
    let f = Fixture::new(1);
    let tx = WriteTransaction::new(f.store.db.begin_write().unwrap()).unwrap();
    tx.put(schema::GRANTS, b"grant", Some(vec![1])).unwrap();
    tx.accept_request().unwrap();
    tx.put(schema::GRANTS, b"grant", Some(vec![2])).unwrap();
    tx.allow_restrictive_grants().unwrap();
    assert!(tx.protects_headroom().unwrap());
    tx.accept_request().unwrap();
    assert!(tx.protects_headroom().unwrap());
}

#[test]
fn later_growth_overwrites_a_restrictive_classification() {
    let f = Fixture::new(1);
    let tx = WriteTransaction::new(f.store.db.begin_write().unwrap()).unwrap();
    tx.put(schema::GRANTS, b"grant", Some(vec![1])).unwrap();
    tx.allow_restrictive_grants().unwrap();
    tx.accept_request().unwrap();
    assert!(!tx.protects_headroom().unwrap());
    tx.put(schema::GRANTS, b"grant", Some(vec![2])).unwrap();
    assert!(tx.protects_headroom().unwrap());
    tx.reject_request().unwrap();
    assert!(!tx.protects_headroom().unwrap());
}

#[test]
fn ranged_overlay_scan_preserves_cursor_table_isolation_and_current_request_precedence() {
    let f = Fixture::new(1);
    f.store
        .write(f.clock, false, |tx, _| {
            for key in [b"probe-a".as_slice(), b"probe-aa", b"probe-ab", b"probe-b"] {
                tx.put(schema::USAGE, key, Some(vec![1]))?;
            }
            tx.accept_request()?;
            tx.put(schema::USAGE, b"probe-aa", Some(vec![2]))?;
            tx.put(schema::USAGE, b"probe-ab", None)?;
            tx.put(schema::RATES, b"probe-aa", Some(vec![9]))?;
            assert_eq!(
                tables::scan_prefix(tx, schema::USAGE, b"probe-a", Some(b"probe-a"), 10, 1024)?,
                vec![(b"probe-aa".to_vec(), vec![2])]
            );
            Ok(())
        })
        .unwrap()
        .into_outcome();
    assert_eq!(
        f.store
            .read(|tx| tables::raw_get(tx, schema::USAGE, b"probe-aa"))
            .unwrap(),
        Some(vec![2])
    );
    assert!(
        f.store
            .read(|tx| tables::raw_get(tx, schema::USAGE, b"probe-ab"))
            .unwrap()
            .is_none()
    );
}
