//! Cached activation comes only from accepted authority, never a raw proof's arrival.
#![allow(clippy::unwrap_used)]
use super::*;
use hub_core::mailbox::{provisioning::ActivationRule, records::RecordKind};

fn rule(p: &Pending) -> ActivationRule {
    let row = p
        .store
        .mailbox()
        .store_control(p.account, Fixture::stores()[0])
        .unwrap()
        .unwrap();
    let roster = row.roster.decode().unwrap();
    let signer = p
        .device
        .derive_mailbox_slot(roster.store_id, roster.allocation)
        .unwrap();
    let slot = slot_id(signer.public_key(), roster.store_id).unwrap();
    roster
        .slots
        .as_slice()
        .iter()
        .map(|value| value.decode().unwrap())
        .find(|entry| entry.slot == slot)
        .unwrap()
        .activation_rule
        .unwrap()
        .decode()
        .unwrap()
}
fn cached(
    p: &Pending,
    rule: &ActivationRule,
) -> MailboxResult<Option<CanonicalBytes<GovernanceEnvelope, 2048>>> {
    let read = p.store.database().begin_read().unwrap();
    super::super::super::activation::accepted(p.account, p.account, rule, &mut |table, key| {
        Ok(read
            .open_table(table)?
            .get(key)?
            .map(|value| value.value().to_vec()))
    })
}

#[test]
fn accepted_activation_point_index_matches_the_original_rule_without_root_online() {
    let p = Pending::new();
    let rule = rule(&p);
    assert!(cached(&p, &rule).unwrap().as_ref() == Some(&p.activation));
    let mut wrong = rule.clone();
    wrong.authorization_id = [99; 32];
    assert!(cached(&p, &wrong).unwrap().is_none());
    let mut wrong = rule.clone();
    wrong.generation += 1;
    assert!(cached(&p, &wrong).is_err());
    let mut wrong = rule.clone();
    wrong.signing_key = [99; 32];
    assert!(cached(&p, &wrong).is_err());
    let mut wrong = rule;
    wrong.account = AccountId::from_bytes([99; 32]);
    assert!(cached(&p, &wrong).is_err());
    // The accepted proof does not bypass the separate catalog/identity gate.
    let service = Fixture::stores()[0];
    let row = p
        .store
        .mailbox()
        .store_control(p.account, service)
        .unwrap()
        .unwrap();
    let signer = p
        .device
        .derive_mailbox_slot(service, row.roster.decode().unwrap().allocation)
        .unwrap();
    assert!(matches!(
        p.store.mailbox().publication_authority(
            p.account,
            service,
            &p.device,
            slot_id(signer.public_key(), service).unwrap(),
            RecordKind::ACCOUNT_AUTHORITY
        ),
        Err(MailboxError::PendingAuthority)
    ));
}

#[test]
fn a_valid_raw_activation_does_not_become_accepted_authority_by_arriving_in_storage() {
    let p = Pending::before_activation();
    let rule = rule(&p);
    assert!(cached(&p, &rule).unwrap().is_none());
    let operation = p.activation.decode().unwrap();
    hub_crypto::mailbox::verify_activation(&rule, &operation).unwrap();
    let key = [
        prefix(1, p.account, p.account).as_slice(),
        operation.unsigned.governance_op_id.as_bytes(),
    ]
    .concat();
    let tx = crate::durable_write(&p.store.database()).unwrap();
    crate::mailbox::control::persistence::put(
        &tx,
        schema::MAILBOX_AUTHORITIES,
        &key,
        p.activation.as_bytes(),
    )
    .unwrap();
    tx.commit().unwrap();
    assert!(cached(&p, &rule).unwrap().is_none());
}
