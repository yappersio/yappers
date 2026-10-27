//! Namespace hints shape scheduling only; every store operation rechecks actual authority.

use super::{super::protocol::Operation, admission::Class};
use hub_core::mailbox_next::{
    grants::GrantKind,
    ids::AllocationId,
    work::{AdmissionKind, WorkPurpose},
};
use hub_mailbox_store::{Actor, Store, StoreError};

impl Operation {
    pub(super) fn grant_scope(
        &self,
    ) -> Result<Option<(GrantKind, hub_core::mailbox_next::ids::GrantId)>, StoreError> {
        let grant = match self {
            Self::Put(body) => Some((
                GrantKind::WRITE,
                body.copy.decode()?.header.decode()?.grant_id,
            )),
            Self::Status(body) => Some((GrantKind::WRITE, body.grant_id)),
            Self::RecordGet(body) => body
                .read_proof
                .as_ref()
                .map(|proof| {
                    Ok::<_, StoreError>((GrantKind::AUTHORITY_READ, proof.decode()?.grant_id))
                })
                .transpose()?,
            _ => None,
        };
        Ok(grant.filter(|(_, id)| !id.is_zero()))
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
    pub(super) fn scope(
        &self,
        store: &Store,
        actor: Option<&Actor>,
    ) -> Result<Option<AllocationId>, StoreError> {
        Ok(match self {
            Self::Describe(body) => body
                .signup
                .as_ref()
                .map(|bytes| bytes.decode().map(|signup| signup.allocation))
                .transpose()?,
            Self::Auth(body) => Some(body.allocation),
            Self::Allocate(body) | Self::SlotSet(body) => Some(body.roster.decode()?.allocation),
            Self::Reset(body) => Some(body.roster.decode()?.allocation),
            Self::Plan(body) => Some(body.roster.decode()?.allocation),
            Self::Put(body) => {
                let id = body.copy.decode()?.header.decode()?.grant_id;
                if id.is_zero() {
                    actor.map(Actor::allocation)
                } else {
                    store.scheduling_allocation(GrantKind::WRITE, id)?
                }
            }
            Self::Status(body) => {
                if body.grant_id.is_zero() {
                    actor.map(Actor::allocation)
                } else {
                    store.scheduling_allocation(GrantKind::WRITE, body.grant_id)?
                }
            }
            Self::RecordGet(body) => match &body.read_proof {
                Some(proof) => store
                    .scheduling_allocation(GrantKind::AUTHORITY_READ, proof.decode()?.grant_id)?,
                None => actor.map(Actor::allocation),
            },
            Self::Request(body) => store
                .request_allocation(body.copy.decode()?.header.decode()?.grant_id.into_bytes())?,
            Self::Challenge(body) => {
                if body.purpose == WorkPurpose::SIGNUP {
                    Some(AllocationId::from_bytes(body.subject))
                } else {
                    store.request_allocation(body.entry_id)?
                }
            }
            _ => actor.map(Actor::allocation),
        })
    }
}
