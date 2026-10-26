//! One bounded governance reducer with adapters for the prepared account format.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Arc,
};

#[cfg(test)]
use std::cell::Cell;

use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    governance::{
        DeviceActivatedPayload, DeviceAuthorizedPayload, DeviceRevokedWithLanesPayload,
        GovernanceEnvelope,
    },
    ids::{AccountId, DeviceId, GovernanceOpId, MailboxInboxId, ManifestId, OperationId},
    limits::{ACTIVE_DEVICES, GOVERNANCE_HEADS_PARENTS},
    manifest::{
        ActiveDeviceEntry, ActiveDevices, DeviceManifest, ManifestIdBody, derive_manifest_id,
    },
    wire::{GovernanceActionKind, SparseMerkleRoot, WireVersion},
};
use hub_crypto::verify_governance_operation_crypto;

use crate::{
    error::{
        GovernanceBufferReason, GovernanceReduceError, GovernanceRejectionReason, ManifestError,
    },
    manifest_catalog::MAX_MANIFEST_GOVERNANCE_OPERATIONS,
};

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
#[path = "governance/input.rs"]
mod input;
#[path = "governance/legacy.rs"]
pub(crate) mod legacy;
#[path = "governance/manifest.rs"]
mod manifest;
#[path = "governance/types.rs"]
mod types;

use ancestry::*;
use devices::*;
use engine::*;
use family::*;
pub use history::{MAX_DERIVED_MANIFESTS, historical_manifests};
pub(crate) use input::complete_governance_envelope_digest;
use input::*;
use legacy::GovernanceAdmission;
pub(crate) use legacy::reduce_trusted_governance;
pub use legacy::{reduce_governance, validate_complete_governance};
use manifest::*;
pub use types::*;

#[cfg(test)]
#[path = "governance/limit_tests.rs"]
mod limit_tests;
