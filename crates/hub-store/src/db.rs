use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use crate::{DataDir, StoreError, StoreResult, data_dir::InstanceLock, schema_init};

const DATABASE_FILE: &str = "hub.redb";
const PRERELEASE_ARCHIVE_PREFIX: &str = "incompatible-data-";

pub struct Store {
    data_dir: DataDir,
    database: redb::Database,
    pub(crate) vault_guard: Mutex<()>,
    pub(crate) account_backup_guard: Mutex<()>,
    content_lease_clock: Instant,
    _lock: InstanceLock,
}

impl Store {
    pub fn open(data_dir: Option<&Path>) -> StoreResult<Self> {
        let data_dir = DataDir::resolve(data_dir)?;
        let instance_lock = data_dir.lock()?;
        let database = open_database(&data_dir)?;
        Self::finish_open(data_dir, database, instance_lock)
    }

    fn finish_open(
        data_dir: DataDir,
        database: redb::Database,
        instance_lock: InstanceLock,
    ) -> StoreResult<Self> {
        let store = Self {
            data_dir,
            database,
            vault_guard: Mutex::new(()),
            account_backup_guard: Mutex::new(()),
            content_lease_clock: Instant::now(),
            _lock: instance_lock,
        };
        crate::identity_init::recover_pending(&store)?;
        crate::identity_init::marker::audit(&store)?;
        crate::account_backup::reconcile(&store)?;
        crate::device_route::bootstrap_device_route_state(&store.database)?;
        crate::manifest::audit_trusted(&store.database)?;
        crate::manifest::audit_candidates(&store.database)?;
        crate::pairing_bootstrap::state::audit(&store.database)?;
        crate::pairing_bootstrap::audit_pairing_bootstraps(&store.database)?;
        crate::pairing_catch_up::audit_pairing_catch_up(&store.database)?;
        crate::relationship::audit(&store.database)?;
        crate::account_view::audit(&store.database)?;
        crate::activity_retention::audit(&store.database)?;
        crate::local_diagnostics::audit(&store.database)
            .map_err(|_| StoreError::Corrupt("local diagnostic audit failed"))?;
        crate::profile_cache::audit(&store)?;
        crate::peer_governance::audit(&store.database)?;
        crate::peer_governance_refresh::audit(&store.database)?;
        crate::documents::audit_documents(&store.database)?;
        crate::document_recovery::audit(&store.database)?;
        crate::outbox::audit_packet_evidence(&store.database)?;
        crate::outbox::audit_delivery_history(&store.database)
            .map_err(|_| StoreError::Corrupt("outbox delivery history audit failed"))?;
        crate::inbox::audit_inbox(&store.database)?;
        crate::mailbox_terminal::audit(&store.database)?;
        crate::mailbox_receipt_obligation::audit(&store.database)?;
        crate::hub_card::audit_hub_cards(&store.database)?;
        crate::device_route::audit_device_routes(&store.database)?;
        crate::hub_card::local_route::recover_stale_transport_routes(&store.database)?;
        crate::hub_card::local_route::audit(&store.database)?;
        crate::room_core::audit(&store.database)?;
        crate::room_core_generation::audit(&store)?;
        crate::room_joined_closure::audit(&store.database)?;
        match crate::room_branding::transaction::audit(&store.database) {
            Ok(()) => {}
            Err(crate::RoomBrandingStoreError::Store(error)) => return Err(error),
            Err(_) => return Err(StoreError::Corrupt("room branding audit failed")),
        }
        match crate::room_branding_provider_store::audit(&store.database) {
            Ok(()) => {}
            Err(crate::RoomBrandingProviderStoreError::Store(error)) => return Err(error),
            Err(_) => {
                return Err(StoreError::Corrupt("room branding provider audit failed"));
            }
        }
        crate::room_member_profile_cache::audit(&store.database)?;
        crate::room_genesis_freeze::audit(&store.database)?;
        crate::room_freeze::audit(&store.database)?;
        crate::room_segment::audit(&store.database)?;
        crate::room_channel_index::audit(&store.database)?;
        crate::room_retention_store::audit(&store.database)?;
        crate::room_peer_sync_state::audit(&store.database)?;
        match crate::room_provider_store::audit(&store.database) {
            Ok(()) => {}
            Err(crate::RoomProviderStoreError::Store(error)) => return Err(error),
            Err(_) => return Err(StoreError::Corrupt("room provider audit failed")),
        }
        crate::room_lifecycle_health::audit(&store.database)?;
        match crate::room_durability_store::audit(&store.database) {
            Ok(()) => {}
            Err(crate::RoomDurabilityStoreError::Store(error)) => return Err(error),
            Err(_) => return Err(StoreError::Corrupt("room durability audit failed")),
        }
        match crate::room_outbox_store::audit(&store.database) {
            Ok(()) => {}
            Err(crate::RoomOutboxStoreError::Store(error)) => return Err(error),
            Err(_) => return Err(StoreError::Corrupt("room outbox audit failed")),
        }
        crate::room_revision_audit::audit(&store.database)?;
        crate::room_join_request::audit(&store.database)?;
        crate::room_join_grant::audit(&store.database)?;
        match crate::room_approval_join_attempt::audit(&store.database) {
            Ok(()) => {}
            Err(crate::RoomApprovalJoinAttemptStoreError::Store(error)) => return Err(error),
            Err(_) => {
                return Err(StoreError::Corrupt(
                    "room approval join attempt audit failed",
                ));
            }
        }
        match crate::room_open_join_attempt::audit(&store.database) {
            Ok(()) => {}
            Err(crate::RoomOpenJoinAttemptStoreError::Store(error)) => return Err(error),
            Err(_) => return Err(StoreError::Corrupt("room open-join attempt audit failed")),
        }
        match crate::room_join_intake::audit(&store.database) {
            Ok(()) => {}
            Err(crate::RoomJoinIntakeStoreError::Store(error)) => return Err(error),
            Err(_) => return Err(StoreError::Corrupt("room join intake audit failed")),
        }
        crate::room_terminal_governance::audit(&store.database)?;
        crate::room_invite_delivery::audit(&store.database)?;
        crate::outbox::audit_room_invite_dispatch(&store.database)?;
        crate::outbox::audit_room_join_request_dispatch(&store.database)?;
        crate::outbox::audit_room_join_grant_dispatch(&store.database)?;
        crate::room_account_authority::audit(&store.database)?;
        crate::room_device_route::audit(&store.database)?;
        crate::room_sibling_completion::audit(&store.database)?;
        crate::content_meta::audit(&store.database)
            .map_err(|_| StoreError::Corrupt("content transfer audit failed"))?;
        crate::pins::persistence::recover_process_leases(&store.database, unix_now_ms())
            .map_err(|_| StoreError::Corrupt("content lease recovery failed"))?;
        crate::pins::persistence::audit(&store.database)
            .map_err(|_| StoreError::Corrupt("content pin audit failed"))?;
        crate::physical_blobs::gc::recover_process_leases(&store.database, unix_now_ms())
            .map_err(|_| StoreError::Corrupt("physical blob lease recovery failed"))?;
        crate::physical_blobs::gc::audit(&store.database)
            .map_err(|_| StoreError::Corrupt("physical blob audit failed"))?;
        crate::content_resource_policy::audit(&store.database)
            .map_err(|_| StoreError::Corrupt("content resource policy audit failed"))?;
        match crate::content_provider_store::audit(&store.database) {
            Ok(()) => {}
            Err(crate::ContentProviderStoreError::Store(error)) => return Err(error),
            Err(_) => return Err(StoreError::Corrupt("content provider audit failed")),
        }
        match crate::stream_session::audit(&store.database) {
            Ok(()) => {}
            Err(crate::StreamSessionStoreError::Store(error)) => return Err(error),
            Err(_) => return Err(StoreError::Corrupt("stream session audit failed")),
        }
        match crate::audio_session::audit(&store.database) {
            Ok(()) => {}
            Err(crate::AudioSessionStoreError::Store(error)) => return Err(error),
            Err(_) => return Err(StoreError::Corrupt("audio session audit failed")),
        }
        match crate::stream_resume::audit(&store.database) {
            Ok(()) => {}
            Err(crate::StreamResumeStoreError::Store(error)) => return Err(error),
            Err(_) => return Err(StoreError::Corrupt("stream resume audit failed")),
        }
        match crate::stream_resume_ticket::audit(&store.database) {
            Ok(()) => {}
            Err(crate::StreamResumeTicketStoreError::Store(error)) => return Err(error),
            Err(_) => return Err(StoreError::Corrupt("stream resume ticket audit failed")),
        }
        crate::message_archive::audit(&store.database)?;
        crate::space_read_marker::audit_structure(&store.database)
            .map_err(|_| StoreError::Corrupt("Space read-marker structural audit failed"))?;
        match crate::space_attachment::audit(&store.database) {
            Ok(()) => {}
            Err(crate::SpaceAttachmentStoreError::Store(error)) => return Err(error),
            Err(_) => return Err(StoreError::Corrupt("Space attachment audit failed")),
        }
        Ok(store)
    }

    /// Archives an unreleased incompatible schema before opening a fresh baseline.
    pub fn open_with_prerelease_recovery(
        data_dir: Option<&Path>,
    ) -> StoreResult<(Self, Option<PathBuf>)> {
        let data_dir = DataDir::resolve(data_dir)?;
        let instance_lock = data_dir.lock()?;
        match open_database(&data_dir) {
            Ok(database) => Ok((Self::finish_open(data_dir, database, instance_lock)?, None)),
            Err(error) if is_prerelease_schema_incompatible(&error) => {
                let archive = archive_incompatible_data(&data_dir)?;
                let database = open_database(&data_dir)?;
                let store = Self::finish_open(data_dir, database, instance_lock)?;
                Ok((store, Some(archive)))
            }
            Err(error) => Err(error),
        }
    }

    #[must_use]
    pub fn data_dir(&self) -> &Path {
        self.data_dir.path()
    }

    #[must_use]
    pub fn database_path(&self) -> PathBuf {
        self.data_dir.path().join(DATABASE_FILE)
    }

    pub fn schema_version(&self) -> StoreResult<u64> {
        schema_init::read_version(&self.database)
    }

    #[must_use]
    pub const fn supported_schema_version() -> u64 {
        schema_init::CURRENT_SCHEMA_VERSION
    }

    #[must_use]
    pub fn vault(&self) -> crate::VaultRepository<'_> {
        crate::VaultRepository::new(self)
    }

    #[must_use]
    pub fn account_backup(&self) -> crate::AccountBackupRepository<'_> {
        crate::AccountBackupRepository::new(self)
    }

    #[must_use]
    pub fn local_sources(&self) -> crate::LocalSourceRepository<'_> {
        crate::LocalSourceRepository::new(self)
    }

    #[must_use]
    pub fn governance(&self) -> crate::GovernanceRepository<'_> {
        crate::GovernanceRepository::new(self)
    }

    #[must_use]
    pub fn manifests(&self) -> crate::ManifestRepository<'_> {
        crate::ManifestRepository::new(self)
    }

    #[must_use]
    pub fn hub_cards(&self) -> crate::HubCardRepository<'_> {
        crate::HubCardRepository::new(self)
    }

    #[must_use]
    pub fn device_routes(&self) -> crate::DeviceRouteRepository<'_> {
        crate::DeviceRouteRepository::new(self)
    }

    #[must_use]
    pub fn peer_destinations(&self) -> crate::PeerDestinationRepository<'_> {
        crate::PeerDestinationRepository::new(self)
    }

    #[must_use]
    pub fn documents(&self) -> crate::DocumentRepository<'_> {
        crate::DocumentRepository::new(self)
    }

    #[must_use]
    pub fn document_recovery(&self) -> crate::DocumentRecoveryRepository<'_> {
        crate::DocumentRecoveryRepository::new(self)
    }

    #[must_use]
    pub fn peer_governance(&self) -> crate::PeerGovernanceRepository<'_> {
        crate::PeerGovernanceRepository::new(self)
    }

    #[must_use]
    pub fn peer_governance_refresh(&self) -> crate::PeerGovernanceRefreshRepository<'_> {
        crate::PeerGovernanceRefreshRepository::new(self)
    }

    #[must_use]
    pub fn relationships(&self) -> crate::RelationshipRepository<'_> {
        crate::RelationshipRepository::new(self)
    }

    #[must_use]
    pub fn account_views(&self) -> crate::AccountViewRepository<'_> {
        crate::AccountViewRepository::new(self)
    }

    #[must_use]
    pub fn local_diagnostics(&self) -> crate::LocalDiagnosticRepository<'_> {
        crate::LocalDiagnosticRepository::new(self)
    }

    #[must_use]
    pub fn profile_cache(&self) -> crate::ProfileCacheRepository<'_> {
        crate::ProfileCacheRepository::new(self)
    }

    #[must_use]
    pub fn activity_publications(&self) -> crate::ActivityPublicationRepository<'_> {
        crate::ActivityPublicationRepository::new(self)
    }

    #[must_use]
    pub fn activity_retention(&self) -> crate::ActivityRetentionRepository<'_> {
        crate::ActivityRetentionRepository::new(self)
    }

    #[must_use]
    pub fn inbox(&self) -> crate::InboxRepository<'_> {
        crate::InboxRepository::new(self)
    }

    #[must_use]
    pub fn mailbox_terminal(&self) -> crate::MailboxTerminalRepository<'_> {
        crate::MailboxTerminalRepository::new(self)
    }

    #[must_use]
    pub fn mailbox_receipt_obligations(&self) -> crate::MailboxReceiptObligationRepository<'_> {
        crate::MailboxReceiptObligationRepository::new(self)
    }

    #[must_use]
    pub fn outbox(&self) -> crate::OutboxRepository<'_> {
        crate::OutboxRepository::new(self)
    }

    #[must_use]
    pub fn message_archive(&self) -> crate::MessageArchiveRepository<'_> {
        crate::MessageArchiveRepository::new(self)
    }

    #[must_use]
    pub fn space_read_markers(&self) -> crate::SpaceReadMarkerRepository<'_> {
        crate::SpaceReadMarkerRepository::new(self)
    }

    #[must_use]
    pub fn space_attachments(&self) -> crate::SpaceAttachmentRepository<'_> {
        crate::SpaceAttachmentRepository::new(self)
    }

    #[must_use]
    pub fn pairing_bootstraps(&self) -> crate::PairingBootstrapRepository<'_> {
        crate::PairingBootstrapRepository::new(self)
    }

    #[must_use]
    pub fn pairing_catch_up(&self) -> crate::PairingCatchUpRepository<'_> {
        crate::PairingCatchUpRepository::new(self)
    }

    #[must_use]
    pub fn room_core(&self) -> crate::RoomCoreRepository<'_> {
        crate::RoomCoreRepository::new(self)
    }

    #[must_use]
    pub fn room_core_generations(&self) -> crate::RoomCoreGenerationHistoryRepository<'_> {
        crate::RoomCoreGenerationHistoryRepository::new(self)
    }

    #[must_use]
    pub fn room_open_join_results(&self) -> crate::RoomOpenJoinResultRepository<'_> {
        crate::RoomOpenJoinResultRepository::new(self)
    }

    #[must_use]
    pub fn room_open_join_attempts(&self) -> crate::RoomOpenJoinAttemptRepository<'_> {
        crate::RoomOpenJoinAttemptRepository::new(self)
    }

    #[must_use]
    pub fn room_branding(&self) -> crate::RoomBrandingRepository<'_> {
        crate::RoomBrandingRepository::new(self)
    }

    #[must_use]
    pub fn room_branding_fetches(&self) -> crate::RoomBrandingFetchRepository<'_> {
        crate::RoomBrandingFetchRepository::new(self)
    }

    #[must_use]
    pub fn room_member_profile_cache(&self) -> crate::RoomMemberProfileCacheRepository<'_> {
        crate::RoomMemberProfileCacheRepository::new(self)
    }

    #[must_use]
    pub fn room_freezes(&self) -> crate::RoomFreezeRepository<'_> {
        crate::RoomFreezeRepository::new(self)
    }

    #[must_use]
    pub fn room_genesis_freezes(&self) -> crate::RoomGenesisFreezeRepository<'_> {
        crate::RoomGenesisFreezeRepository::new(self)
    }

    #[must_use]
    pub fn room_segments(&self) -> crate::RoomSegmentRepository<'_> {
        crate::RoomSegmentRepository::new(self)
    }

    #[must_use]
    pub fn room_channel_indexes(&self) -> crate::RoomChannelIndexRepository<'_> {
        crate::RoomChannelIndexRepository::new(self)
    }

    #[must_use]
    pub fn room_retentions(&self) -> crate::RoomRetentionRepository<'_> {
        crate::RoomRetentionRepository::new(self)
    }

    #[must_use]
    pub fn room_channel_catch_up(&self) -> crate::RoomChannelCatchUpRepository<'_> {
        crate::RoomChannelCatchUpRepository::new(self)
    }

    #[must_use]
    pub fn room_existing_recovery(&self) -> crate::RoomExistingRecoveryRepository<'_> {
        crate::RoomExistingRecoveryRepository::new(self)
    }

    #[must_use]
    pub fn room_joined_closures(&self) -> crate::RoomJoinedClosureRepository<'_> {
        crate::RoomJoinedClosureRepository::new(self)
    }

    #[must_use]
    pub fn room_sibling_completions(&self) -> crate::RoomSiblingCompletionRepository<'_> {
        crate::RoomSiblingCompletionRepository::new(self)
    }

    #[must_use]
    pub fn room_peer_sync_states(&self) -> crate::RoomPeerSyncRepository<'_> {
        crate::RoomPeerSyncRepository::new(self)
    }

    #[must_use]
    pub fn room_providers(&self) -> crate::RoomProviderRepository<'_> {
        crate::RoomProviderRepository::new(self)
    }

    #[must_use]
    pub fn room_branding_providers(&self) -> crate::RoomBrandingProviderRepository<'_> {
        crate::RoomBrandingProviderRepository::new(self)
    }

    #[must_use]
    pub fn room_lifecycle_health(&self) -> crate::RoomLifecycleHealthRepository<'_> {
        crate::RoomLifecycleHealthRepository::new(self)
    }

    #[must_use]
    pub fn room_durability(&self) -> crate::RoomDurabilityRepository<'_> {
        crate::RoomDurabilityRepository::new(self)
    }

    #[must_use]
    pub fn room_outbox(&self) -> crate::RoomOutboxRepository<'_> {
        crate::RoomOutboxRepository::new(self)
    }

    #[must_use]
    pub fn room_join_requests(&self) -> crate::RoomJoinRequestRepository<'_> {
        crate::RoomJoinRequestRepository::new(self)
    }

    #[must_use]
    pub fn room_join_grants(&self) -> crate::RoomJoinGrantRepository<'_> {
        crate::RoomJoinGrantRepository::new(self)
    }

    #[must_use]
    pub fn room_approval_join_attempts(&self) -> crate::RoomApprovalJoinAttemptRepository<'_> {
        crate::RoomApprovalJoinAttemptRepository::new(self)
    }

    #[must_use]
    pub fn room_join_intake(&self) -> crate::RoomJoinIntakeRepository<'_> {
        crate::RoomJoinIntakeRepository::new(self)
    }

    #[must_use]
    pub fn room_terminal_governance(&self) -> crate::RoomTerminalGovernanceRepository<'_> {
        crate::RoomTerminalGovernanceRepository::new(self)
    }

    #[must_use]
    pub fn room_invite_deliveries(&self) -> crate::RoomInviteDeliveryRepository<'_> {
        crate::RoomInviteDeliveryRepository::new(self)
    }

    #[must_use]
    pub fn room_account_authorities(&self) -> crate::RoomAccountAuthorityRepository<'_> {
        crate::RoomAccountAuthorityRepository::new(self)
    }

    #[must_use]
    pub fn content_transfers(&self) -> crate::ContentTransferRepository<'_> {
        crate::ContentTransferRepository::new(self)
    }

    #[must_use]
    pub fn content_pins(&self) -> crate::ContentPinRepository<'_> {
        crate::ContentPinRepository::new(self)
    }

    #[must_use]
    pub fn content_gc(&self) -> crate::ContentGcRepository<'_> {
        crate::ContentGcRepository::new(self)
    }

    #[must_use]
    pub fn physical_blobs(&self) -> crate::PhysicalBlobRepository<'_> {
        crate::PhysicalBlobRepository::new(self)
    }

    #[must_use]
    pub fn content_providers(&self) -> crate::ContentProviderRepository<'_> {
        crate::ContentProviderRepository::new(self)
    }

    #[must_use]
    pub fn stream_sessions(&self) -> crate::StreamSessionRepository<'_> {
        crate::StreamSessionRepository::new(self)
    }

    #[must_use]
    pub fn audio_sessions(&self) -> crate::AudioSessionRepository<'_> {
        crate::AudioSessionRepository::new(self)
    }

    #[must_use]
    pub fn stream_resumes(&self) -> crate::StreamResumeRepository<'_> {
        crate::StreamResumeRepository::new(self)
    }

    #[must_use]
    pub fn stream_resume_tickets(&self) -> crate::StreamResumeTicketRepository<'_> {
        crate::StreamResumeTicketRepository::new(self)
    }

    pub(crate) fn database(&self) -> &redb::Database {
        &self.database
    }

    pub(crate) fn content_lease_now_ms(&self) -> u64 {
        u64::try_from(self.content_lease_clock.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

fn open_database(data_dir: &DataDir) -> StoreResult<redb::Database> {
    let database_path = data_dir.path().join(DATABASE_FILE);
    let database =
        redb::Database::create(&database_path).map_err(|source| StoreError::DatabaseOpen {
            path: database_path.clone(),
            source,
        })?;
    schema_init::initialize(&database)?;
    Ok(database)
}

fn is_prerelease_schema_incompatible(error: &StoreError) -> bool {
    matches!(
        error,
        StoreError::UnsupportedSchema { .. }
            | StoreError::MissingSchema
            | StoreError::TableSetMismatch
    )
}

fn archive_incompatible_data(data_dir: &DataDir) -> StoreResult<PathBuf> {
    let archive = create_archive_directory(data_dir.path())?;
    let entries = fs::read_dir(data_dir.path())
        .map_err(|source| prerelease_archive_io("read data directory", data_dir.path(), source))?;

    for entry in entries {
        let entry = entry.map_err(|source| {
            prerelease_archive_io("read data directory entry", data_dir.path(), source)
        })?;
        let name = entry.file_name();
        let name_text = name.to_string_lossy();
        if name_text.starts_with(".hub.") || name_text.starts_with(PRERELEASE_ARCHIVE_PREFIX) {
            continue;
        }
        let destination = archive.join(&name);
        fs::rename(entry.path(), &destination).map_err(|source| {
            prerelease_archive_io("move incompatible data", &destination, source)
        })?;
    }

    Ok(archive)
}

fn create_archive_directory(data_dir: &Path) -> StoreResult<PathBuf> {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let stem = format!(
        "{PRERELEASE_ARCHIVE_PREFIX}{timestamp}-{}",
        std::process::id()
    );
    for suffix in 0..=100_u8 {
        let name = if suffix == 0 {
            stem.clone()
        } else {
            format!("{stem}-{suffix}")
        };
        let path = data_dir.join(name);
        match fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(source) if source.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(source) => {
                return Err(prerelease_archive_io(
                    "create archive directory",
                    &path,
                    source,
                ));
            }
        }
    }
    Err(prerelease_archive_io(
        "create archive directory",
        data_dir,
        std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "archive name collision limit reached",
        ),
    ))
}

fn unix_now_ms() -> u64 {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
    )
    .unwrap_or(u64::MAX)
}

fn prerelease_archive_io(
    operation: &'static str,
    path: &Path,
    source: std::io::Error,
) -> StoreError {
    StoreError::PrereleaseArchiveIo {
        operation,
        path: path.to_path_buf(),
        source,
    }
}
