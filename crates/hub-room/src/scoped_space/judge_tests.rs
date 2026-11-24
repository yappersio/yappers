//! The expressions-channel write rule, judged by the content judge itself.

#[cfg(test)]
mod tests {
    use hub_core::{
        ids::{AccountId, DeviceId, RoomChannelId, RoomOperationId},
        room_permissions::RoomPermissions,
        room_scoped_control::RoomChannelType,
    };

    use super::super::judge::{
        AccessLevel, AccessSource, ChainAnchors, ContentNeed, GovernanceView, GrantLosses,
        LaneChainId, LanePosition, StatementReading, need_verdicts,
    };

    struct MembershipView {
        membership: RoomOperationId,
        expressions: bool,
        mask: RoomPermissions,
    }

    impl GovernanceView for MembershipView {
        fn owner(&self) -> Option<(AccountId, RoomOperationId)> {
            None
        }

        fn default_mask(&self) -> RoomPermissions {
            self.mask
        }

        fn channel_kind(&self, _channel_id: RoomChannelId) -> Option<RoomChannelType> {
            Some(RoomChannelType::TEXT)
        }

        fn channel_expressions(&self, _channel_id: RoomChannelId) -> bool {
            self.expressions
        }

        fn account_incarnations(
            &self,
            _account_id: AccountId,
        ) -> impl Iterator<Item = RoomOperationId> {
            std::iter::once(self.membership)
        }

        fn incarnation_effective(
            &self,
            _account_id: AccountId,
            membership: RoomOperationId,
        ) -> bool {
            membership == self.membership
        }

        fn incarnation_denials(
            &self,
            _account_id: AccountId,
            _membership: RoomOperationId,
        ) -> impl Iterator<Item = RoomOperationId> {
            std::iter::empty()
        }

        fn incarnation_grants(
            &self,
            _account_id: AccountId,
            _membership: RoomOperationId,
        ) -> impl Iterator<Item = &GrantLosses> {
            std::iter::empty()
        }

        fn access_sources(
            &self,
            _channel_id: RoomChannelId,
            _account_id: AccountId,
            _membership: RoomOperationId,
        ) -> Vec<AccessSource> {
            vec![AccessSource {
                level: AccessLevel::Write,
                losses: Vec::new(),
            }]
        }

        fn ineffective_access_grant(
            &self,
            _channel_id: RoomChannelId,
            _account_id: AccountId,
            _membership: RoomOperationId,
        ) -> bool {
            false
        }

        fn statement(
            &self,
            _loss_id: RoomOperationId,
            _channel_id: RoomChannelId,
            _account_id: AccountId,
        ) -> Option<&crate::ScopedChainCutoffs> {
            None
        }

        fn statement_free(&self, _loss_id: RoomOperationId) -> bool {
            true
        }
    }

    /// A member's mask: view, send and attach.
    fn member_mask() -> RoomPermissions {
        RoomPermissions::VIEW_CHANNEL
            .union(RoomPermissions::SEND_MESSAGE)
            .union(RoomPermissions::ATTACH_FILES)
    }

    fn verdicts(expressions: bool) -> Vec<crate::ScopedAuthorization> {
        verdicts_with(expressions, member_mask())
    }

    fn verdicts_with(expressions: bool, mask: RoomPermissions) -> Vec<crate::ScopedAuthorization> {
        let channel = RoomChannelId::from_bytes([7; 32]);
        let membership = RoomOperationId::from_bytes([8; 32]);
        let view = MembershipView {
            membership,
            expressions,
            mask,
        };
        let chain = LaneChainId {
            channel_id: channel,
            account_id: AccountId::from_bytes([9; 32]),
            membership,
            device_id: DeviceId::from_bytes([10; 32]),
            device_generation: 1,
        };
        let position = LanePosition {
            chain,
            author_seq: 1,
        };
        let anchors = ChainAnchors {
            anchored_from: Some(1),
            holds_from: Default::default(),
            automatic_cuts: Default::default(),
        };
        need_verdicts(&view, &anchors, &position, StatementReading::Reach).to_vec()
    }

    #[test]
    fn the_expressions_channel_takes_manage_expressions_alone() {
        let normal = verdicts(false);
        assert_eq!(
            normal[ContentNeed::WriteSend.index()],
            crate::ScopedAuthorization::Admit,
            "an ordinary channel takes send_message and attach_files"
        );
        assert_eq!(
            normal[ContentNeed::WriteAttach.index()],
            crate::ScopedAuthorization::Admit
        );
        let expressions = verdicts(true);
        assert_eq!(
            expressions[ContentNeed::WriteSend.index()],
            crate::ScopedAuthorization::NoEffect(
                crate::ScopedRejectReason::ExpressionsPermissionDenied
            ),
            "without manage_expressions a write there is admitted without effect"
        );
        assert_eq!(
            expressions[ContentNeed::WriteAttach.index()],
            crate::ScopedAuthorization::NoEffect(
                crate::ScopedRejectReason::ExpressionsPermissionDenied
            )
        );
    }

    /// Review M3: a moderator who deletes others' messages may remove a pack
    /// item without holding `manage_expressions`; a plain member still may not.
    #[test]
    fn a_moderator_removes_a_pack_item_without_manage_expressions() {
        let moderator = verdicts_with(
            true,
            member_mask().union(RoomPermissions::DELETE_OTHERS_MESSAGES),
        );
        assert_eq!(
            moderator[ContentNeed::ModDelete.index()],
            crate::ScopedAuthorization::Admit
        );
        let member = verdicts(true);
        assert_eq!(
            member[ContentNeed::ModDelete.index()],
            crate::ScopedAuthorization::NoEffect(
                crate::ScopedRejectReason::ExpressionsPermissionDenied
            )
        );
    }
}
