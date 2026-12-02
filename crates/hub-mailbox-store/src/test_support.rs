//! Integration fixtures use production signup, roster publication, authentication and grant transactions.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use crate::{Actor, ClockSample, RequestContext, Store, StoreConfig, signup::SignupOptions};
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalBytes, encode_canonical_body},
    mailbox::{
        grants::{Grant, GrantKind, GrantState, GrantUpdate},
        ids::{AllocationId, GrantId, SlotId, StoreId},
        ops::FrameKind,
        provisioning::{Plan, RootSlotRoster, RosterSlot, SignupRequest},
        requests::{Auth, AuthRole, ControlMutation, Describe, GrantBatch, PlanSet},
    },
    wire::Ed25519Signature,
};
use hub_crypto::mailbox::{MailboxRootSecrets, MailboxSigningKey, slot_id};
use std::path::PathBuf;
use tempfile::TempDir;

pub(crate) struct Fixture {
    pub(crate) store: Store,
    pub(crate) dir: TempDir,
    pub(crate) allocation: AllocationId,
    pub(crate) recovery: MailboxRootSecrets,
    pub(crate) service: MailboxSigningKey,
    pub(crate) endpoint: MailboxSigningKey,
    pub(crate) slot_keys: Vec<MailboxSigningKey>,
    pub(crate) slots: Vec<SlotId>,
    pub(crate) actors: Vec<Actor>,
    pub(crate) contexts: Vec<RequestContext>,
    pub(crate) roster: RootSlotRoster,
    pub(crate) writer: MailboxSigningKey,
    pub(crate) grant_id: GrantId,
    pub(crate) clock: ClockSample,
}

impl Fixture {
    pub(crate) fn new(slots: usize) -> Self {
        Self::with_config(slots, |_| {})
    }

    pub(crate) fn with_config(slots: usize, edit: impl FnOnce(&mut StoreConfig)) -> Self {
        Self::build(
            slots,
            Plan::DEFAULT_CERTIFICATE,
            edit,
            TempDir::new().unwrap(),
            None,
        )
    }

    pub(crate) fn with_plan(slots: usize, plan: Plan) -> Self {
        Self::build(slots, plan, |_| {}, TempDir::new().unwrap(), None)
    }

    pub(crate) fn in_directory(dir: TempDir, slots: usize) -> Self {
        Self::build(slots, Plan::DEFAULT_CERTIFICATE, |_| {}, dir, None)
    }

    pub(crate) fn private(count: usize, account: &hub_crypto::RootSigningKey) -> Self {
        Self::build(
            count,
            Plan::DEFAULT_CERTIFICATE,
            |config| {
                config.allowed_accounts.insert(account.account_id());
            },
            TempDir::new().unwrap(),
            Some(account),
        )
    }

    fn build(
        count: usize,
        plan: Plan,
        edit: impl FnOnce(&mut StoreConfig),
        dir: TempDir,
        account: Option<&hub_crypto::RootSigningKey>,
    ) -> Self {
        assert!((1..=32).contains(&count));
        let service = MailboxSigningKey::from_seed([80; 32].into());
        let endpoint = MailboxSigningKey::from_seed([81; 32].into());
        let writer = MailboxSigningKey::from_seed([82; 32].into());
        let store_id = StoreId::from_bytes([1; 16]);
        let recovery = MailboxRootSecrets::derive(&[2; 64], store_id).unwrap();
        let allocation = recovery.allocation();
        let mut config =
            StoreConfig::reference(store_id, service.public_key(), endpoint.public_key());
        config.cache_bytes = 8 * 1024 * 1024;
        config.capacity_probe = Some(std::sync::Arc::new(|_| Ok(64 * 1024 * 1024 * 1024)));
        // Fixtures sign up without solving work; tests of the public signup
        // floor set it back (`signup/tests.rs`).
        config.signup_min_bits = 0;
        edit(&mut config);
        let clock = ClockSample {
            wall_ms: 1_800_000_000_000,
            monotonic_ms: 1000,
        };
        let store = Store::open(
            dir.path().join("messages.redb"),
            dir.path().join("ledger.redb"),
            config,
            clock,
            [9; 16],
        )
        .unwrap();
        let slot_keys = (0..count)
            .map(|index| {
                MailboxSigningKey::from_seed([u8::try_from(index).unwrap() + 20; 32].into())
            })
            .collect::<Vec<_>>();
        let slots = slot_keys
            .iter()
            .map(|key| slot_id(key.public_key(), store_id).unwrap())
            .collect::<Vec<_>>();
        let contexts = (0..count)
            .map(|index| RequestContext {
                exporter: [u8::try_from(index).unwrap() + 50; 32],
                request_id: [1; 16],
                remote_endpoint: [u8::try_from(index).unwrap() + 100; 32],
            })
            .collect::<Vec<_>>();
        let mut signup_body = SignupRequest {
            allocation,
            recovery_key: recovery.recovery_signing().public_key().into_bytes(),
            recovery_encryption_key: recovery.recovery_encryption().public_key().into_bytes(),
            requested_plan: None,
            work: None,
            signature: Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        };
        if let Some(account) = account {
            account
                .bind_mailbox_signup(store_id, service.public_key(), &mut signup_body)
                .unwrap();
        }
        let signup = recovery
            .recovery_signing()
            .sign_signup_describe(
                Describe {
                    signup: Some(CanonicalBytes::from_value(&signup_body).unwrap()),
                    ext: Default::default(),
                },
                &contexts[0].exporter,
                &contexts[0].request_id,
            )
            .unwrap();
        // The fixture's own enrollment comes from an endpoint no test uses,
        // so a test's first signup is its endpoint's first of the day.
        let mut enrollment = contexts[0].clone();
        enrollment.remote_endpoint = [250; 32];
        let certificate = store
            .signup(
                &enrollment,
                &signup,
                &service,
                SignupOptions {
                    certificate_id: [1; 16],
                    require_work: false,
                },
                clock,
            )
            .unwrap()
            .into_outcome();
        let mut bindings = slots
            .iter()
            .zip(&slot_keys)
            .map(|(slot, key)| {
                CanonicalBytes::from_value(&RosterSlot {
                    slot: *slot,
                    slot_key: key.public_key().into_bytes(),
                    pending: false,
                    activation_rule: None,
                    ext: Default::default(),
                })
                .unwrap()
            })
            .collect::<Vec<_>>();
        bindings.sort_by_key(|bytes| bytes.decode().unwrap().slot);
        let roster = recovery
            .recovery_signing()
            .sign_root_slot_roster(
                service.public_key(),
                RootSlotRoster {
                    store_id,
                    allocation,
                    recovery_key: certificate.recovery_key,
                    recovery_encryption_key: certificate.recovery_encryption_key,
                    plan: CanonicalBytes::from_value(&plan).unwrap(),
                    certificate: CanonicalBytes::from_value(&certificate).unwrap(),
                    revision: 1,
                    epoch: 1,
                    slots: BoundedVec::new(bindings).unwrap(),
                    signature: Ed25519Signature::from_bytes([0; 64]),
                    ext: Default::default(),
                },
            )
            .unwrap();
        let mut install = ControlMutation {
            roster: CanonicalBytes::from_value(&roster).unwrap(),
            actor_slot: slots[0],
            activation: None,
            signature: Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        };
        let mut context = contexts[0].clone();
        context.request_id = [2; 16];
        install.signature = slot_keys[0]
            .sign_command(
                &context.exporter,
                &context.request_id,
                FrameKind::ALLOCATE.code(),
                &install.unsigned_bytes().unwrap(),
            )
            .unwrap();
        store
            .allocate(&context, &install, clock)
            .unwrap()
            .into_outcome();
        let actors = slots
            .iter()
            .enumerate()
            .map(|(index, slot)| {
                let mut context = contexts[index].clone();
                context.request_id = [3; 16];
                let mut request = Auth {
                    role: AuthRole::SLOT,
                    allocation,
                    slot: *slot,
                    activation: None,
                    signature: Ed25519Signature::from_bytes([0; 64]),
                    ext: Default::default(),
                };
                request.signature = slot_keys[index]
                    .sign_command(
                        &context.exporter,
                        &context.request_id,
                        FrameKind::AUTH.code(),
                        &request.unsigned_bytes().unwrap(),
                    )
                    .unwrap();
                store.authenticate(&context, &request, clock).unwrap().0
            })
            .collect::<Vec<_>>();
        let grant_id =
            hub_core::mailbox::allocation_binding::grant_id(allocation, &[77; 32]).unwrap();
        if plan.max_grants > 0 {
            let grant = Grant {
                id: grant_id,
                write_key: writer.public_key().into_bytes(),
                revision: 1,
                max_items: 2500,
                max_bytes: 4 * 1024 * 1024,
                message_wakes_per_hour: 120,
                call_wakes_per_hour: 30,
                state: GrantState::ACTIVE,
                ext: Default::default(),
            };
            let update = GrantUpdate {
                kind: GrantKind::WRITE,
                id: grant_id,
                payload: BoundedBytes::new(encode_canonical_body(&grant).unwrap()).unwrap(),
                ext: hub_core::mailbox::allocation_binding::AllocationBindingExtensions::new(
                    [77; 32],
                ),
            };
            store
                .grant_batch(
                    &actors[0],
                    &contexts[0],
                    &GrantBatch {
                        grants: BoundedVec::new(vec![CanonicalBytes::from_value(&update).unwrap()])
                            .unwrap(),
                        ext: Default::default(),
                    },
                    clock,
                )
                .unwrap()
                .into_outcome();
        }
        Self {
            dir,
            store,
            allocation,
            recovery,
            service,
            endpoint,
            slot_keys,
            slots,
            actors,
            contexts,
            roster,
            writer,
            grant_id,
            clock,
        }
    }

    /// Grants the fixture writer a second contact tag `tag`: another friend.
    pub(crate) fn add_grant(&self, tag: u8, request: u8) -> GrantId {
        self.set_grant(tag, request, 1, GrantState::ACTIVE)
    }

    /// Writes revision `revision` of the contact grant `tag` in `state`.
    pub(crate) fn set_grant(
        &self,
        tag: u8,
        request: u8,
        revision: u32,
        state: GrantState,
    ) -> GrantId {
        let id =
            hub_core::mailbox::allocation_binding::grant_id(self.allocation, &[tag; 32]).unwrap();
        let grant = Grant {
            id,
            write_key: self.writer.public_key().into_bytes(),
            revision,
            max_items: 2500,
            max_bytes: 4 * 1024 * 1024,
            message_wakes_per_hour: 120,
            call_wakes_per_hour: 100,
            state,
            ext: Default::default(),
        };
        let update = GrantUpdate {
            kind: GrantKind::WRITE,
            id,
            payload: BoundedBytes::new(encode_canonical_body(&grant).unwrap()).unwrap(),
            ext: hub_core::mailbox::allocation_binding::AllocationBindingExtensions::new([tag; 32]),
        };
        self.store
            .grant_batch(
                &self.actors[0],
                &self.context(0, request),
                &GrantBatch {
                    grants: BoundedVec::new(vec![CanonicalBytes::from_value(&update).unwrap()])
                        .unwrap(),
                    ext: Default::default(),
                },
                self.clock,
            )
            .unwrap()
            .into_outcome();
        id
    }

    /// Makes the fixture allocation established until service day 119: its
    /// own devices were active on day 30 after installing on day 0.
    pub(crate) fn establish(&self) {
        let standing = crate::standing::Standing {
            active: crate::standing::ESTABLISHED_AGE_DAYS,
            active_days: crate::standing::ACTIVE_DAY_COUNT,
            ..crate::standing::Standing::new(0)
        };
        self.store
            .write(self.clock, false, |tx, _| {
                crate::standing::set_for_test(tx, self.allocation, standing)
            })
            .unwrap()
            .into_outcome();
    }

    pub(crate) fn context(&self, slot: usize, request: u8) -> RequestContext {
        let mut value = self.contexts[slot].clone();
        value.request_id = [request; 16];
        value
    }

    pub(crate) fn message_path(&self) -> PathBuf {
        self.dir.path().join("messages.redb")
    }
    pub(crate) fn ledger_path(&self) -> PathBuf {
        self.dir.path().join("ledger.redb")
    }

    pub(crate) fn reopen(mut self) -> Self {
        let config = self.store.config().clone();
        let message = self.message_path();
        let ledger = self.ledger_path();
        drop(self.store);
        self.store = Store::open(message, ledger, config, self.clock, [10; 16]).unwrap();
        self
    }

    pub(crate) fn set_plan(&mut self, plan: Plan) {
        let mut roster = self.roster.clone();
        roster.revision += 1;
        roster.plan = CanonicalBytes::from_value(&plan).unwrap();
        roster = self
            .recovery
            .recovery_signing()
            .sign_root_slot_roster(self.service.public_key(), roster)
            .unwrap();
        let context = self.context(0, 5);
        let mut request = PlanSet {
            roster: CanonicalBytes::from_value(&roster).unwrap(),
            actor_slot: self.slots[0],
            signature: Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        };
        request.signature = self.slot_keys[0]
            .sign_command(
                &context.exporter,
                &context.request_id,
                FrameKind::PLAN_SET.code(),
                &request.unsigned_bytes().unwrap(),
            )
            .unwrap();
        self.store
            .plan_set(&context, &request, self.clock)
            .unwrap()
            .into_outcome();
        self.roster = roster;
    }
}
