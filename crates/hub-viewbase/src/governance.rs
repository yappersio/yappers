//! One bounded governance reducer with adapters for the prepared account format.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Arc,
};

#[cfg(test)]
use std::cell::Cell;

use hub_core::{
    codec::{CanonicalBody, decode_canonical_body, encode_canonical_body},
    governance::{
        DeviceActivatedPayload, DeviceAuthorizedPayload, DeviceRevokedWithLanesPayload,
        GovernanceCheckpointSeenPayload, GovernanceEnvelope, GovernanceSemantics,
    },
    ids::{AccountId, DeviceId, GovernanceOpId, ManifestId, OperationId},
    limits::{ACTIVE_DEVICES, GOVERNANCE_HEADS_PARENTS},
    manifest::{ActiveDeviceEntry, ActiveDevices, DeviceManifest},
    wire::{GovernanceActionKind, SparseMerkleRoot, WireVersion},
};
use hub_crypto::verify_governance_operation_crypto;

use crate::{
    error::{
        GovernanceBufferReason, GovernanceReduceError, GovernanceRejectionReason, ManifestError,
    },
    manifest_catalog::MAX_MANIFEST_GOVERNANCE_OPERATIONS,
};

#[path = "governance/checkpoint.rs"]
mod checkpoint;
#[path = "governance/current.rs"]
mod current;
pub use current::{MailboxAuthorityError, ValidatedMailboxAuthority};
#[path = "governance/ancestry.rs"]
mod ancestry;
#[path = "governance/devices.rs"]
mod devices;
#[path = "governance/engine.rs"]
mod engine;
#[path = "governance/family.rs"]
mod family;
#[path = "governance/history.rs"]
mod history;
#[path = "governance/ignorable.rs"]
mod ignorable;
#[path = "governance/input.rs"]
mod input;
#[path = "governance/manifest.rs"]
mod manifest;
#[path = "governance/reduce.rs"]
pub(crate) mod reduce;
#[path = "governance/types.rs"]
mod types;

use ancestry::*;
use checkpoint::*;
pub use checkpoint::{
    GOVERNANCE_CHECKPOINT_CADENCE, GovernanceCheckpointError, governance_checkpoint_due,
    governance_checkpoint_payloads, sign_governance_checkpoint,
};
use devices::*;
use engine::*;
use family::*;
pub use history::{MAX_DERIVED_MANIFESTS, historical_manifests};
use ignorable::*;
pub(crate) use input::complete_governance_envelope_digest;
use input::*;
use manifest::*;
use reduce::GovernanceAdmission;
pub(crate) use reduce::reduce_trusted_governance;
pub use reduce::{reduce_governance, validate_complete_governance};
pub use types::*;

#[cfg(test)]
#[path = "governance/limit_tests.rs"]
mod limit_tests;

#[cfg(test)]
#[path = "governance/checkpoint_tests.rs"]
mod checkpoint_tests;

#[cfg(test)]
#[path = "governance/test_support.rs"]
pub(crate) mod test_support;
