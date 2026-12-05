//! Namespace hints shape scheduling only; every store operation rechecks actual authority.

use super::{super::protocol::Operation, admission::Class};
use hub_core::mailbox::{
    grants::GrantKind,
    ids::AllocationId,
    work::{AdmissionKind, WorkPurpose},
};
use hub_mailbox_store::{Actor, Store, StoreError};

/// The scheduling allocation, grant and observed copy identity from one decode pass.
pub(super) struct Scope {
    pub(super) allocation: Option<AllocationId>,
    pub(super) grant: Option<(GrantKind, hub_core::mailbox::ids::GrantId)>,
    pub(super) copy_id: Option<[u8; 32]>,
    /// `allocation` is only named by an unsigned frame (a sign-in, roster or signup frame from
    /// anyone but that allocation's own session), not proven before the store checks it.
    pub(super) claimed: bool,
}

impl Operation {
    pub(super) fn scope(&self, store: &Store, actor: Option<&Actor>) -> Result<Scope, StoreError> {
        let mut grant = None;
        let mut copy_id = None;
        let mut claimed = false;
        let allocation = match self {
            Self::Describe(body) => {
                claimed = true;
                body.signup
                    .as_ref()
                    .map(|bytes| bytes.decode().map(|signup| signup.allocation))
                    .transpose()?
            }
            Self::Auth(body) => {
                claimed = true;
                Some(body.allocation)
            }
            Self::Allocate(body) | Self::SlotSet(body) => {
                claimed = true;
                Some(body.roster.decode()?.allocation)
            }
            Self::Reset(body) => {
                claimed = true;
                Some(body.roster.decode()?.allocation)
            }
            Self::Plan(body) => {
                claimed = true;
                Some(body.roster.decode()?.allocation)
            }
            Self::Put(body) => {
                let header = body.copy.decode()?.header.decode()?;
                if !header.grant_id.is_zero() {
                    grant = Some((GrantKind::WRITE, header.grant_id));
                }
                copy_id = Some(*header.copy_id.as_bytes());
                if header.grant_id.is_zero() {
                    actor.map(Actor::allocation)
                } else {
                    store.scheduling_allocation(GrantKind::WRITE, header.grant_id)?
                }
            }
            Self::Status(body) => {
                if !body.grant_id.is_zero() {
                    grant = Some((GrantKind::WRITE, body.grant_id));
                }
                if body.grant_id.is_zero() {
                    actor.map(Actor::allocation)
                } else {
                    store.scheduling_allocation(GrantKind::WRITE, body.grant_id)?
                }
            }
            Self::RecordGet(body) => match &body.read_proof {
                Some(proof) => {
                    let id = proof.decode()?.grant_id;
                    grant = Some((GrantKind::AUTHORITY_READ, id));
                    store.scheduling_allocation(GrantKind::AUTHORITY_READ, id)?
                }
                None => actor.map(Actor::allocation),
            },
            Self::Request(body) => store
                .request_allocation(body.copy.decode()?.header.decode()?.grant_id.into_bytes())?,
            Self::Challenge(body) => {
                if body.purpose == WorkPurpose::SIGNUP {
                    claimed = true;
                    Some(AllocationId::from_bytes(body.subject))
                } else {
                    store.request_allocation(body.entry_id)?
                }
            }
            _ => actor.map(Actor::allocation),
        };
        // A frame naming the session's own allocation is proven by the session.
        let claimed = claimed && allocation.is_some() && allocation != actor.map(Actor::allocation);
        Ok(Scope {
            allocation,
            grant: grant.filter(|(_, id)| !id.is_zero()),
            copy_id,
            claimed,
        })
    }

    pub(super) fn class(&self) -> Class {
        match self {
            Self::Auth(_)
            | Self::Allocate(_)
            | Self::SlotSet(_)
            | Self::Reset(_)
            | Self::Plan(_)
            | Self::Ack(_)
            | Self::Grants(_) => Class::Control,
            Self::Describe(body) if body.signup.is_some() => Class::Signup,
            Self::Request(body)
                if body
                    .admission
                    .decode()
                    .is_ok_and(|admission| admission.kind == AdmissionKind::INVITATION) =>
            {
                Class::Invitation
            }
            Self::Request(_) => Class::Public,
            Self::Challenge(body) if body.purpose == WorkPurpose::SIGNUP => Class::Signup,
            Self::Challenge(_) => Class::Public,
            _ => Class::Ordinary,
        }
    }
}
