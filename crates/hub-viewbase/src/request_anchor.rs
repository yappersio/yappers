//! Canonical request activation anchors prove history; current authority remains with the caller.
#![deny(missing_docs, warnings)]
use crate::{CompleteGovernance, manifest_catalog::MAX_MANIFEST_GOVERNANCE_OPERATIONS};
use hub_core::{
    codec::decode_canonical_body,
    governance::{DeviceActivatedPayload, DeviceAuthorizedPayload, GovernanceEnvelope},
    ids::GovernanceOpId,
    mailbox::ticket::DeviceCertificate,
    manifest::DeviceManifest,
    wire::GovernanceActionKind,
};
use std::collections::BTreeMap;
mod derivation;
mod frontiers;
/// Historical author evidence that is missing or contradicts the certified identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestAnchorError {
    /// The complete union lacks its authorization or resolved generation.
    GovernanceUnavailable,
    /// A schema-2 authorization has no accepted activation frontier yet.
    MissingActivation,
    /// No exact match exists within the canonical frontier/budget limits.
    MissingManifest,
    /// The accepted authorization's identity or keys differ from the certificate.
    Unauthorized,
}
/// Checks the certified authorization binding without selecting or reducing an activation frontier.
pub fn validate_request_authorization(
    operations: &[GovernanceEnvelope],
    current: &CompleteGovernance,
    certificate: &DeviceCertificate,
) -> Result<(), RequestAnchorError> {
    let accepted = current
        .reduction()
        .accepted
        .iter()
        .map(|node| node.governance_op_id)
        .collect();
    frontiers::authorized(operations, &accepted, current, certificate).map(|_| ())
}

/// Shared ancestry and reduction charge across all candidates of one author/frontier tuple.
#[derive(Clone, Default)]
pub struct RequestAnchorWork {
    steps: usize,
    reductions: usize,
    frontiers: usize,
}
impl RequestAnchorWork {
    /// Aggregate charged ancestry/reduction operations.
    pub fn steps(&self) -> usize {
        self.steps
    }
    /// Number of candidate reductions, never more than four.
    pub fn reductions(&self) -> usize {
        self.reductions
    }
    /// Canonical frontiers already examined, never more than four.
    pub fn frontiers(&self) -> usize {
        self.frontiers
    }
    fn spend(&mut self, count: usize) -> bool {
        if count > MAX_MANIFEST_GOVERNANCE_OPERATIONS.saturating_sub(self.steps) {
            return false;
        }
        self.steps += count;
        true
    }
}
/// One bounded search per certified author and complete governance frontier.
/// Retain it across requests to reuse examined candidates and the same aggregate budget.
#[derive(Clone)]
pub struct RequestAnchorSearch {
    account: hub_core::ids::AccountId,
    certificate: DeviceCertificate,
    frontiers: Vec<GovernanceOpId>,
    manifests: Vec<DeviceManifest>,
    complete: bool,
    work: RequestAnchorWork,
}
impl RequestAnchorSearch {
    /// Validates authorization/activation existence without ancestry traversal or reduction.
    /// Callers separately verify signatures and every current permission against the latest union.
    pub fn new(
        operations: &[GovernanceEnvelope],
        current: &CompleteGovernance,
        certificate: &DeviceCertificate,
    ) -> Result<Self, RequestAnchorError> {
        Ok(Self {
            account: current.reduction().account_id,
            certificate: certificate.clone(),
            frontiers: frontiers::select(operations, current, certificate)?,
            manifests: Vec::new(),
            complete: false,
            work: RequestAnchorWork::default(),
        })
    }
    /// Derives only the lowest canonical frontier for sender composition.
    pub fn canonical(
        &mut self,
        operations: &[GovernanceEnvelope],
    ) -> Result<DeviceManifest, RequestAnchorError> {
        let first = self
            .frontiers
            .first()
            .copied()
            .ok_or(RequestAnchorError::MissingActivation)?;
        if self.work.frontiers == 0 {
            self.advance(&index(operations)?);
        }
        self.manifests
            .iter()
            .find(|manifest| manifest.id_body.governance_heads.as_slice() == [first])
            .cloned()
            .ok_or(RequestAnchorError::MissingManifest)
    }
    /// Stops at the first exact signed-anchor match; never repeats an examined frontier.
    pub fn matching(
        &mut self,
        operations: &[GovernanceEnvelope],
        anchor: hub_core::ids::ManifestId,
    ) -> Result<DeviceManifest, RequestAnchorError> {
        if let Some(manifest) = self
            .manifests
            .iter()
            .find(|manifest| manifest.manifest_id == anchor)
        {
            return Ok(manifest.clone());
        }
        if self.complete {
            return Err(RequestAnchorError::MissingManifest);
        }
        let index = index(operations)?;
        while !self.complete {
            if let Some(manifest) = self.advance(&index)
                && manifest.manifest_id == anchor
            {
                return Ok(manifest);
            }
        }
        Err(RequestAnchorError::MissingManifest)
    }
    /// Aggregate work already spent, including earlier requests for this author/frontier tuple.
    pub fn work(&self) -> &RequestAnchorWork {
        &self.work
    }
    fn advance(
        &mut self,
        index: &BTreeMap<GovernanceOpId, &GovernanceEnvelope>,
    ) -> Option<DeviceManifest> {
        let Some(candidate) = self.frontiers.get(self.work.frontiers).copied() else {
            self.complete = true;
            return None;
        };
        self.work.frontiers += 1;
        self.complete = self.work.frontiers == self.frontiers.len();
        match derivation::frontier(
            candidate,
            index,
            self.account,
            &self.certificate,
            &mut self.work,
        ) {
            Ok(manifest) => {
                self.manifests.push(manifest.clone());
                Some(manifest)
            }
            Err(derivation::Failure::Budget) => {
                self.complete = true;
                None
            }
            Err(derivation::Failure::Invalid) => None,
        }
    }
}
fn index(
    operations: &[GovernanceEnvelope],
) -> Result<BTreeMap<GovernanceOpId, &GovernanceEnvelope>, RequestAnchorError> {
    if operations.len() > MAX_MANIFEST_GOVERNANCE_OPERATIONS {
        return Err(RequestAnchorError::GovernanceUnavailable);
    }
    Ok(operations
        .iter()
        .map(|operation| (operation.unsigned.governance_op_id, operation))
        .collect())
}
#[cfg(test)]
mod tests;
