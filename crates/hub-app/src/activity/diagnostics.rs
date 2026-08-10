use hub_core::ids::AccountId;
use hub_store::{
    LocalDiagnosticFriendPacketFailure, LocalDiagnosticObservation, LocalDiagnosticProtocol,
    LocalDiagnosticRecord, LocalDiagnosticStoreError, MAX_RECENT_LOCAL_DIAGNOSTICS,
};

use super::NetworkActivityUseCases;

impl NetworkActivityUseCases<'_> {
    pub fn recent_local_diagnostics(
        &self,
        account_id: AccountId,
        limit: usize,
    ) -> Result<Vec<LocalDiagnosticRecord>, LocalDiagnosticQueryError> {
        if limit > MAX_RECENT_LOCAL_DIAGNOSTICS {
            return Err(LocalDiagnosticQueryError::InvalidLimit);
        }
        Ok(self
            .app
            .store()
            .local_diagnostics()
            .recent(account_id, limit)?)
    }

    pub fn recent_local_diagnostics_for_protocol(
        &self,
        account_id: AccountId,
        protocol: LocalDiagnosticProtocol,
        limit: usize,
    ) -> Result<Vec<LocalDiagnosticRecord>, LocalDiagnosticQueryError> {
        if limit > MAX_RECENT_LOCAL_DIAGNOSTICS {
            return Err(LocalDiagnosticQueryError::InvalidLimit);
        }
        Ok(self
            .app
            .store()
            .local_diagnostics()
            .recent_for_protocol(account_id, protocol, limit)?)
    }

    pub fn recent_friend_packet_rejections(
        &self,
        account_id: AccountId,
        limit: usize,
    ) -> Result<Vec<LocalDiagnosticRecord>, LocalDiagnosticQueryError> {
        if limit > MAX_RECENT_LOCAL_DIAGNOSTICS {
            return Err(LocalDiagnosticQueryError::InvalidLimit);
        }
        Ok(self
            .app
            .store()
            .local_diagnostics()
            .recent_friend_packet_rejections(account_id, limit)?)
    }

    pub(crate) fn record_local_diagnostic(
        &self,
        account_id: AccountId,
        occurred_at_ms: u64,
        observation: LocalDiagnosticObservation,
    ) -> Result<LocalDiagnosticRecord, LocalDiagnosticQueryError> {
        Ok(self
            .app
            .store()
            .local_diagnostics()
            .append(account_id, occurred_at_ms, observation)?)
    }

    pub(crate) fn record_friend_packet_rejection(
        &self,
        account_id: AccountId,
        occurred_at_ms: u64,
        observation: LocalDiagnosticObservation,
        failure: LocalDiagnosticFriendPacketFailure,
    ) -> Result<LocalDiagnosticRecord, LocalDiagnosticQueryError> {
        Ok(self
            .app
            .store()
            .local_diagnostics()
            .append_friend_packet_rejection(account_id, occurred_at_ms, observation, failure)?)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum LocalDiagnosticQueryError {
    #[error("recent local diagnostic limit must be at most 50")]
    InvalidLimit,
    #[error(transparent)]
    Store(#[from] LocalDiagnosticStoreError),
}

#[cfg(test)]
mod tests {
    use hub_core::ids::AccountId;
    use hub_store::{
        LocalDiagnosticDirection, LocalDiagnosticFriendPacketFailure, LocalDiagnosticObservation,
        LocalDiagnosticOutcome, LocalDiagnosticProtocol, LocalDiagnosticProviderDetail,
        MAX_RECENT_LOCAL_DIAGNOSTICS,
    };

    use crate::HubApp;

    use super::LocalDiagnosticQueryError;

    #[test]
    fn app_query_is_bounded_and_newest_first() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let account_id = AccountId::from_bytes([33; 32]);
        for marker in 1..=55_u64 {
            app.activity()
                .record_local_diagnostic(
                    account_id,
                    marker,
                    LocalDiagnosticObservation {
                        direction: LocalDiagnosticDirection::Inbound,
                        protocol: LocalDiagnosticProtocol::FriendPacket,
                        outcome: LocalDiagnosticOutcome::Rejected,
                        room_sync_failure: None,
                        byte_count: marker,
                        provider_detail: None,
                        stream_detail: None,
                    },
                )
                .unwrap();
        }
        let recent = app
            .activity()
            .recent_local_diagnostics(account_id, MAX_RECENT_LOCAL_DIAGNOSTICS)
            .unwrap();
        assert_eq!(recent.len(), MAX_RECENT_LOCAL_DIAGNOSTICS);
        assert_eq!(recent.first().unwrap().observation.byte_count, 55);
        assert_eq!(recent.last().unwrap().observation.byte_count, 6);
        assert!(matches!(
            app.activity()
                .recent_local_diagnostics(account_id, MAX_RECENT_LOCAL_DIAGNOSTICS + 1),
            Err(LocalDiagnosticQueryError::InvalidLimit)
        ));
    }

    #[test]
    fn protocol_query_finds_records_older_than_unrelated_recent_activity() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let account_id = AccountId::from_bytes([34; 32]);
        app.activity()
            .record_local_diagnostic(
                account_id,
                1,
                LocalDiagnosticObservation {
                    direction: LocalDiagnosticDirection::Outbound,
                    protocol: LocalDiagnosticProtocol::ContentProvider,
                    outcome: LocalDiagnosticOutcome::Accepted,
                    room_sync_failure: None,
                    byte_count: 512,
                    provider_detail: Some(LocalDiagnosticProviderDetail {
                        content_id_prefix: Some([1; 8]),
                        ciphertext_hash_prefix: [2; 8],
                        endpoint_id_prefix: Some([3; 8]),
                        authorized_peer_account_id: None,
                    }),
                    stream_detail: None,
                },
            )
            .unwrap();
        for marker in 2..=57_u64 {
            app.activity()
                .record_local_diagnostic(
                    account_id,
                    marker,
                    LocalDiagnosticObservation {
                        direction: LocalDiagnosticDirection::Inbound,
                        protocol: LocalDiagnosticProtocol::FriendPacket,
                        outcome: LocalDiagnosticOutcome::Accepted,
                        room_sync_failure: None,
                        byte_count: marker,
                        provider_detail: None,
                        stream_detail: None,
                    },
                )
                .unwrap();
        }

        let provider = app
            .activity()
            .recent_local_diagnostics_for_protocol(
                account_id,
                LocalDiagnosticProtocol::ContentProvider,
                50,
            )
            .unwrap();
        assert_eq!(provider.len(), 1);
        assert_eq!(provider[0].observation.byte_count, 512);
    }

    #[test]
    fn friend_packet_rejection_query_filters_before_bounding_and_is_newest_first() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let account_id = AccountId::from_bytes([35; 32]);
        let rejected = LocalDiagnosticObservation {
            direction: LocalDiagnosticDirection::Inbound,
            protocol: LocalDiagnosticProtocol::FriendPacket,
            outcome: LocalDiagnosticOutcome::Rejected,
            room_sync_failure: None,
            byte_count: 1,
            provider_detail: None,
            stream_detail: None,
        };
        app.activity()
            .record_friend_packet_rejection(
                account_id,
                1,
                rejected,
                LocalDiagnosticFriendPacketFailure::Carrier,
            )
            .unwrap();
        app.activity()
            .record_friend_packet_rejection(
                account_id,
                2,
                LocalDiagnosticObservation {
                    byte_count: 2,
                    ..rejected
                },
                LocalDiagnosticFriendPacketFailure::SenderAuthority,
            )
            .unwrap();
        for marker in 3..=58_u64 {
            app.activity()
                .record_local_diagnostic(
                    account_id,
                    marker,
                    LocalDiagnosticObservation {
                        outcome: LocalDiagnosticOutcome::Accepted,
                        byte_count: marker,
                        ..rejected
                    },
                )
                .unwrap();
        }

        let records = app
            .activity()
            .recent_friend_packet_rejections(account_id, 2)
            .unwrap();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].occurred_at_ms, 2);
        assert_eq!(
            records[0].friend_packet_failure,
            Some(LocalDiagnosticFriendPacketFailure::SenderAuthority)
        );
        assert_eq!(records[1].occurred_at_ms, 1);
        assert_eq!(
            records[1].friend_packet_failure,
            Some(LocalDiagnosticFriendPacketFailure::Carrier)
        );
    }
}
