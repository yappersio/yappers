#![no_main]
mod bounded;
use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    control::MailboxCommand,
    frame::decode_frame,
    mailbox::{
        DecodedMailboxIntent, DecodedMailboxRecord, MailboxAuthorizedRequest, MailboxBlockIntent,
        MailboxDeleteIntent, MailboxDeviceCommand, MailboxDeviceCommandUnsigned,
        MailboxFetchIntent, MailboxItemAuthority, MailboxLeaseAckIntent, MailboxMutationAuthority,
        MailboxRecord, MailboxRefreshIntent, MailboxRequestPolicyIntent, MailboxResolveRequest,
        MailboxResolverGovernancePage, MailboxResolverUpdateIntent, MailboxSubmitRequest,
    },
    sender_authority::{
        ArtifactAuthorityCarrier, ArtifactAuthorityEvidenceSlots, ArtifactAuthorityPage,
        proofless_artifact_authority_page_wire_allowance,
    },
};
// The mailbox server's request read (hub-net `protocols::mailbox::read_request`): the outer
// `MailboxCommand` carrier, its record, the record's payload by role and operation (recovery
// read, resolve, submit and every authorized operation), an authorized request's intent,
// the authority a submit or mutation carries, and the authority and resolver-governance
// pages that follow it. Every body is also tried bare and framed on its own.
libfuzzer_sys::fuzz_target!(|data: &[u8]| bounded::input(data, |bytes| {
    bounded::body::<MailboxCommand>(bytes);
    bounded::body::<MailboxRecord>(bytes);
    bounded::body::<MailboxResolveRequest>(bytes);
    bounded::body::<MailboxSubmitRequest>(bytes);
    bounded::body::<MailboxAuthorizedRequest>(bytes);
    bounded::body::<MailboxDeviceCommandUnsigned>(bytes);
    bounded::body::<MailboxDeviceCommand>(bytes);
    bounded::body::<MailboxResolverUpdateIntent>(bytes);
    bounded::body::<MailboxFetchIntent>(bytes);
    bounded::body::<MailboxLeaseAckIntent>(bytes);
    bounded::body::<MailboxBlockIntent>(bytes);
    bounded::body::<MailboxRequestPolicyIntent>(bytes);
    bounded::body::<MailboxRefreshIntent>(bytes);
    bounded::body::<MailboxDeleteIntent>(bytes);
    bounded::body::<MailboxItemAuthority>(bytes);
    bounded::body::<MailboxMutationAuthority>(bytes);
    bounded::body::<ArtifactAuthorityCarrier>(bytes);
    bounded::body::<ArtifactAuthorityPage>(bytes);
    bounded::body::<MailboxResolverGovernancePage>(bytes);
    for body in [
        Some(bytes),
        decode_frame(bytes).ok().map(|frame| frame.body),
    ]
    .into_iter()
    .flatten()
    {
        if let Ok(carrier) = decode_canonical_body::<MailboxCommand>(body) {
            request(&carrier);
        }
    }
}));

/// What `read_request` does with a carrier before it reads any further frame.
fn request(carrier: &MailboxCommand) {
    let Ok(record) = carrier.decode_record() else {
        return;
    };
    assert_eq!(
        encode_canonical_body(&record).expect("an accepted record re-encodes"),
        carrier.payload.as_slice()
    );
    let Ok(payload) = record.decode_payload() else {
        return;
    };
    match payload {
        DecodedMailboxRecord::SubmitRequest(submit) => {
            let _ = proofless_artifact_authority_page_wire_allowance(&submit.authority.carrier);
            let _ = submit
                .authority
                .validate_for_item(submit.item_kind, submit.item_id);
        }
        DecodedMailboxRecord::AuthorizedRequest(authorized) => {
            let mutation = match authorized.decode_intent() {
                Ok(DecodedMailboxIntent::Refresh(intent)) => intent
                    .authority
                    .validate_for_item(intent.item_kind, intent.item_id)
                    .ok()
                    .map(|()| intent.authority),
                Ok(DecodedMailboxIntent::Delete(intent)) => intent
                    .authority
                    .validate_for_item(intent.item_kind, intent.item_id)
                    .ok()
                    .map(|()| intent.authority),
                _ => None,
            };
            // As `mutation_authority_carrier` rebuilds it for the paged authority read.
            if let Some(authority) = mutation
                && let Ok(evidence) = ArtifactAuthorityEvidenceSlots::new(vec![authority.evidence])
            {
                let carrier = ArtifactAuthorityCarrier {
                    version: authority.version,
                    subject: authority.subject,
                    historical_evidence_ref: 0,
                    current: Some(authority.current),
                    evidence,
                };
                let _ = proofless_artifact_authority_page_wire_allowance(&carrier);
            }
        }
        _ => {}
    }
}
