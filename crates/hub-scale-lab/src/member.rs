//! Generated members: real accounts with one device each, signed governance
//! and a current manifest, derived from deterministic seeds and held in
//! memory only. A member never needs a store of its own: it joins a Space
//! by signing its own invite acceptance, exactly as a first-time joiner's
//! device does (`hub_app::ScopedRoomUseCases::sign_target_invite_acceptance`
//! with no local Space state), and the inviting device admits it.
//!
//! One process-wide pool serves every Space of every test: an account can
//! join any number of Spaces, and a pool member costs no disk.

use std::sync::{Arc, Mutex, PoisonError};

use hub_app::ScopedInviteTicket;
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::encode_canonical_body,
    governance::{GovernanceEnvelope, GovernanceRefs},
    ids::{AccountId, IrohEndpointId, MailboxInboxId, ManifestId, RoomId},
    manifest_authority::ManifestAuthorityCommitment,
    room_operation::RoomOperationKind,
    room_scope::{RoomScopeGenerationIdBody, RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    room_scope_frontier::{build_room_scope_frontier, derive_room_scope_frontier_commitment},
    room_scoped_control::{RoomScopedControlAction, RoomTargetInviteAcceptanceAction},
    room_scoped_governance::GovernanceRecord,
    room_scoped_operation::{
        RoomScopeProofReference, RoomScopedGrantKind, RoomScopedGrantReference,
        RoomScopedOperationAuthority, RoomScopedOperationIdBody, RoomScopedOperationUnsigned,
        SignedRoomScopedOperation, derive_room_scoped_operation_id,
    },
    room_target_join::RoomTargetJoinRequestUnsigned,
    wire::WireVersion,
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle};
use hub_room::{AcceptedRoomAccountAuthority, GovernanceDraft, GovernanceInput, acceptance_header};

use crate::{LabContext, LabEntropy, LabResult};

/// One generated member.
pub struct PoolMember {
    account_id: AccountId,
    device: DeviceKeyBundle,
    manifest_id: ManifestId,
    commitment: ManifestAuthorityCommitment,
    envelopes: Vec<GovernanceEnvelope>,
}

impl PoolMember {
    /// The member of seed `seed`: the same account in every run.
    pub fn generate(seed: u64) -> LabResult<Self> {
        let mut entropy = LabEntropy::new("pool member", seed);
        let root = AccountMnemonic::generate(&mut entropy)
            .lab("generate a member mnemonic")?
            .derive_root_signing_key()
            .lab("derive a member root key")?;
        let device = DeviceKeyBundle::generate(1, &mut entropy).lab("generate a member device")?;
        let endpoint = iroh::SecretKey::from_bytes(&entropy.bytes::<32>()).public();
        let authorization = root
            .authorize_device(
                &device,
                IrohEndpointId::from_bytes(*endpoint.as_bytes()),
                MailboxInboxId::from_bytes(entropy.bytes::<32>()),
                GovernanceRefs::new(Vec::new()).lab("empty governance refs")?,
                0,
            )
            .lab("authorize a member device")?;
        let envelopes = vec![authorization];
        let governance = hub_viewbase::validate_complete_governance(root.account_id(), &envelopes)
            .lab("validate a member's governance")?;
        let manifest = governance
            .authority_snapshot()
            .lab("reduce a member's manifest")?
            .manifest()
            .clone();
        let commitment =
            ManifestAuthorityCommitment::from_manifest_and_envelopes(&manifest, &envelopes)
                .lab("commit a member's authority")?;
        Ok(Self {
            account_id: root.account_id(),
            device,
            manifest_id: manifest.manifest_id,
            commitment,
            envelopes,
        })
    }

    #[must_use]
    pub const fn account_id(&self) -> AccountId {
        self.account_id
    }

    /// The member's accepted authority in `room_id`, as a device that
    /// admits its operations registers it.
    pub fn authority(&self, room_id: RoomId) -> LabResult<Arc<AcceptedRoomAccountAuthority>> {
        AcceptedRoomAccountAuthority::new(
            room_id,
            self.account_id,
            self.commitment.clone(),
            self.envelopes.clone(),
            Vec::new(),
        )
        .map(Arc::new)
        .lab("build a member's room authority")
    }

    /// The member's own `TARGET_INVITE_ACCEPTED` for `ticket`, with its
    /// join request inline: a first-time joiner's operation, `author_seq` 1
    /// with no predecessor and the invite as its one causal parent.
    pub fn accept(
        &self,
        ticket: &ScopedInviteTicket,
        now_ms: u64,
    ) -> LabResult<SignedRoomScopedOperation> {
        let room_id = ticket.room_id;
        let invite_operation_id = ticket.invite_operation.unsigned.operation_id;
        let mut entropy = LabEntropy::new("join request", now_ms);
        let request = self
            .device
            .sign_room_target_join_request(RoomTargetJoinRequestUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                room_id,
                invite_operation_id,
                requester_account_id: self.account_id,
                requester_device_id: self.device.device_id(),
                requester_device_generation: self.device.generation(),
                requester_manifest_id: self.manifest_id,
                request_nonce: entropy.bytes::<32>(),
                requested_at_ms: now_ms,
            })
            .lab("sign a member's join request")?;
        let control =
            RoomScopedControlAction::target_invite_accepted(&RoomTargetInviteAcceptanceAction {
                version: WireVersion::new(),
                invite_operation_id,
                target_account_id: self.account_id,
                request,
                ext: Default::default(),
            })
            .lab("encode a member's acceptance")?;
        let invite = GovernanceInput::from_operation(Arc::new(ticket.invite_operation.clone()))
            .lab("read the invite's governance header")?;
        let decoded = control.decode().lab("decode a member's acceptance")?;
        let space = space_scope(room_id);
        let header = acceptance_header(
            invite_operation_id,
            &invite.operation.unsigned.id_body,
            &invite.header,
            &GovernanceDraft {
                scope: space,
                author_account_id: self.account_id,
                author_device_id: self.device.device_id(),
                author_device_generation: self.device.generation(),
                author_seq: 1,
                action: &decoded,
            },
        )
        .lab("draft a member's acceptance header")?;
        let record = GovernanceRecord {
            header,
            action: control,
        };
        let id_body = RoomScopedOperationIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            scope: space,
            author_account_id: self.account_id,
            author_device_id: self.device.device_id(),
            author_device_generation: self.device.generation(),
            author_manifest_id: self.manifest_id,
            author_seq: 1,
            previous_operation_id: None,
            causal_parents: BoundedVec::new(vec![invite_operation_id])
                .lab("bound the acceptance's parents")?,
            authority: space_authority(room_id)?,
            created_at_ms: now_ms,
            operation_kind: RoomOperationKind::GOVERNANCE,
            operation_body: BoundedBytes::new(
                encode_canonical_body(&record).lab("encode a member's governance record")?,
            )
            .lab("bound a member's governance record")?,
        };
        let operation_id =
            derive_room_scoped_operation_id(&id_body).lab("derive the acceptance's id")?;
        self.device
            .sign_room_scoped_operation(RoomScopedOperationUnsigned {
                version: WireVersion::new(),
                operation_id,
                id_body,
            })
            .lab("sign a member's acceptance")
    }
}

/// `room_id`'s Space governance scope.
#[must_use]
pub fn space_scope(room_id: RoomId) -> RoomScopeIdBody {
    RoomScopeIdBody {
        version: WireVersion::new(),
        kind: RoomScopeKind::SPACE_GOVERNANCE,
        room_id,
        channel_id: None,
        subject_account_id: None,
        authority_grant_id: None,
    }
}

/// `scope`'s genesis generation, the empty frontier's.
pub fn genesis_generation(scope: &RoomScopeIdBody) -> LabResult<RoomScopeGenerationIdBody> {
    let scope_id = derive_room_scope_id(scope).lab("derive a scope id")?;
    let (manifest, _pages) =
        build_room_scope_frontier(scope_id, &[]).lab("build the empty scope frontier")?;
    Ok(RoomScopeGenerationIdBody {
        version: WireVersion::new(),
        scope_id,
        frontier_commitment: derive_room_scope_frontier_commitment(&manifest)
            .lab("commit the empty scope frontier")?,
    })
}

/// The envelope authority of a Space-scope governance record: the genesis
/// scope proof and the public genesis grant.
fn space_authority(room_id: RoomId) -> LabResult<RoomScopedOperationAuthority> {
    let scope = space_scope(room_id);
    Ok(RoomScopedOperationAuthority {
        space_proof: RoomScopeProofReference {
            scope,
            generation: genesis_generation(&scope)?,
        },
        channel_proof: None,
        authorizing_grant: RoomScopedGrantReference {
            kind: RoomScopedGrantKind::PUBLIC_GENESIS,
            operation_id: None,
        },
    })
}

static POOL: Mutex<Vec<Arc<PoolMember>>> = Mutex::new(Vec::new());

/// The first `count` pool members, generating the missing ones on every
/// core at once.
pub fn pool(count: usize) -> LabResult<Vec<Arc<PoolMember>>> {
    let mut members = POOL.lock().unwrap_or_else(PoisonError::into_inner);
    let first = members.len();
    if first < count {
        let workers = std::thread::available_parallelism().map_or(4, usize::from);
        let seeds: Vec<u64> = (first..count).map(|seed| seed as u64).collect();
        let chunk = seeds.len().div_ceil(workers).max(1);
        let generated: Vec<LabResult<Vec<PoolMember>>> = std::thread::scope(|scope| {
            let handles: Vec<_> = seeds
                .chunks(chunk)
                .map(|part| {
                    scope.spawn(move || {
                        part.iter()
                            .map(|seed| PoolMember::generate(*seed))
                            .collect::<LabResult<Vec<_>>>()
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|handle| handle.join().expect("a pool worker panicked"))
                .collect()
        });
        for part in generated {
            members.extend(part?.into_iter().map(Arc::new));
        }
    }
    Ok(members[..count].to_vec())
}
