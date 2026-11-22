//! Refreshable signed descriptions and signup outcomes share the service's stable identities.

use super::Shared;
use crate::mailbox::{ServiceConfig, policy::DESCRIPTOR_REFRESH_MARGIN_MS, preparation::Prepared};
use hub_core::{
    codec::CanonicalBytes,
    mailbox::{
        replies::DescribeReply,
        requests::Describe,
        service::{Descriptor, OPTIONAL_PUSH, OPTIONAL_WORK, StoreIntroduction},
    },
    wire::Ed25519Signature,
};
use hub_crypto::mailbox::DESCRIPTOR_LIFETIME_MS;
use hub_mailbox_store::{ClockSample, RequestContext, Store, StoreError};

impl Shared {
    pub(in crate::mailbox) fn describe(
        &self,
        context: &RequestContext,
        request: &Describe,
        sample: ClockSample,
        prepared: Prepared,
    ) -> Result<DescribeReply, StoreError> {
        let server_time_ms = self.store()?.time_for_reply(sample)?;
        let certificate = if request.signup.is_some() {
            let (mut options, verified, source) = prepared.signup()?;
            options.require_work |= self.work_bits(
                hub_core::mailbox::work::WorkPurpose::SIGNUP,
                server_time_ms.ok_or(StoreError::Clock)?,
            )? > 0;
            Some(CanonicalBytes::from_value(
                &self
                    .store()?
                    .signup_verified(
                        context,
                        request,
                        &self.config.service_key,
                        options,
                        sample,
                        verified.as_ref(),
                    )
                    .inspect(|_| self.signals.record_signup(source, sample.wall_ms))?
                    .into_outcome(),
            )?)
        } else {
            None
        };
        self.description_reply(server_time_ms, certificate)
    }

    pub(super) fn description_reply(
        &self,
        server_time_ms: Option<u64>,
        certificate: Option<
            CanonicalBytes<hub_core::mailbox::provisioning::AllocationCertificate, 355>,
        >,
    ) -> Result<DescribeReply, StoreError> {
        let mut description = self.description.lock().map_err(|_| StoreError::Poisoned)?;
        if server_time_ms.is_some_and(|now| {
            now < description.0.issued_at
                || now
                    >= description
                        .0
                        .expires_at
                        .saturating_sub(DESCRIPTOR_REFRESH_MARGIN_MS)
        }) {
            *description = describe_pair(
                self.store()?.as_ref(),
                &self.config,
                server_time_ms.ok_or(StoreError::Clock)?,
            )?;
        }
        Ok(DescribeReply {
            descriptor: CanonicalBytes::from_value(&description.0)?,
            introduction: CanonicalBytes::from_value(&description.1)?,
            server_time_ms,
            certificate,
            ext: Default::default(),
        })
    }
}

pub(super) fn describe_pair(
    store: &Store,
    config: &ServiceConfig,
    now: u64,
) -> Result<(Descriptor, StoreIntroduction), StoreError> {
    Ok(config.service_key.sign_service_description(
        Descriptor {
            store_id: store.config().store_id,
            endpoint: config.endpoint_key.public_key().into_bytes(),
            service_key: config.service_key.public_key().into_bytes(),
            region: config.region.clone(),
            relays: config.relays.clone(),
            issued_at: now,
            expires_at: now
                .checked_add(DESCRIPTOR_LIFETIME_MS)
                .ok_or(StoreError::Clock)?,
            optional_flags: OPTIONAL_WORK
                | if config.push_enabled {
                    OPTIONAL_PUSH
                } else {
                    0
                },
            plan: CanonicalBytes::from_value(&store.config().supported_plan)?,
            signature: Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        },
        config.relay_hint.clone(),
    )?)
}
