//! The shared loss judge: latest-state time intervals and the expressions rule.

#[cfg(test)]
mod tests {
    use hub_core::{
        ids::{AccountId, DeviceId, RoomChannelId, RoomOperationId},
        limits::ALLOWED_CLOCK_SKEW_MS,
        room_permissions::RoomPermissions,
        room_scoped_control::RoomChannelType,
    };
    use std::collections::BTreeMap;

    use super::super::judge::{
        AccessLevel, AccessSource, ChainAnchors, ContentNeed, GovernanceView, GrantLoss,
        GrantLosses, LaneChainId, LanePosition, PermissionLayer, StatementReading, need_verdicts,
    };

    struct MembershipView {
        membership: RoomOperationId,
        expressions: bool,
        mask: RoomPermissions,
        loss: Option<(RoomOperationId, u64)>,
        losses: Vec<GrantLoss>,
    }

    impl GovernanceView for MembershipView {
        fn owner(&self) -> Option<(AccountId, RoomOperationId)> {
            None
        }

        fn default_mask(&self) -> RoomPermissions {
            self.mask
        }

        fn everyone_permissions(&self) -> PermissionLayer<'_> {
            PermissionLayer {
                standing: self.mask,
                had: self.mask,
                losses: &self.losses,
            }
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

        fn loss_created_at(&self, loss_id: RoomOperationId) -> Option<u64> {
            self.loss
                .filter(|(loss, _)| *loss == loss_id)
                .map(|(_, at)| at)
        }
    }

    fn member_mask() -> RoomPermissions {
        RoomPermissions::VIEW_CHANNEL
            .union(RoomPermissions::SEND_MESSAGE)
            .union(RoomPermissions::ATTACH_FILES)
    }

    fn chain(membership: RoomOperationId) -> LaneChainId {
        LaneChainId {
            channel_id: RoomChannelId::from_bytes([7; 32]),
            account_id: AccountId::from_bytes([9; 32]),
            membership,
            device_id: DeviceId::from_bytes([10; 32]),
            device_generation: 1,
        }
    }

    fn judged_at(
        view: &MembershipView,
        chain: LaneChainId,
        at_ms: u64,
    ) -> Vec<crate::ScopedAuthorization> {
        let anchors = ChainAnchors {
            anchored_from: Some(1),
            holds_from: BTreeMap::new(),
            loss_cutoffs: BTreeMap::new(),
        };
        let position = LanePosition {
            chain,
            author_seq: 2,
            operation: Some(RoomOperationId::from_bytes([11; 32])),
            created_at_ms: at_ms,
        };
        need_verdicts(view, &anchors, &position, StatementReading::Reach).to_vec()
    }

    fn verdicts_with_loss(loss_at: u64) -> (MembershipView, LaneChainId) {
        let membership = RoomOperationId::from_bytes([8; 32]);
        let loss = RoomOperationId::from_bytes([12; 32]);
        let view = MembershipView {
            membership,
            expressions: false,
            mask: member_mask(),
            loss: Some((loss, loss_at)),
            losses: vec![GrantLoss {
                revocation_id: loss,
                bits: RoomPermissions::SEND_MESSAGE,
                reduction: true,
            }],
        };
        (view, chain(membership))
    }

    #[test]
    fn a_post_after_the_loss_is_refused() {
        let (view, chain) = verdicts_with_loss(1_000);
        let verdicts = judged_at(&view, chain, 1_000 + ALLOWED_CLOCK_SKEW_MS + 1);
        assert!(matches!(
            verdicts[ContentNeed::WriteSend.index()],
            crate::ScopedAuthorization::NoEffect(_)
        ));
    }

    #[test]
    fn a_pre_loss_post_inside_the_window_is_kept() {
        let (view, chain) = verdicts_with_loss(1_000);
        let verdicts = judged_at(&view, chain, 900);
        assert_eq!(
            verdicts[ContentNeed::WriteSend.index()],
            crate::ScopedAuthorization::Admit
        );
        let inside = judged_at(&view, chain, 1_000 + ALLOWED_CLOCK_SKEW_MS);
        assert_eq!(
            inside[ContentNeed::WriteSend.index()],
            crate::ScopedAuthorization::Admit
        );
    }

    #[test]
    fn a_regrant_after_the_loss_allows_a_post() {
        let membership = RoomOperationId::from_bytes([21; 32]);
        let view = MembershipView {
            membership,
            expressions: false,
            mask: member_mask(),
            loss: None,
            losses: Vec::new(),
        };
        let verdicts = judged_at(&view, chain(membership), 1_000_000);
        assert_eq!(
            verdicts[ContentNeed::WriteSend.index()],
            crate::ScopedAuthorization::Admit
        );
    }

    fn verdicts(expressions: bool) -> Vec<crate::ScopedAuthorization> {
        let membership = RoomOperationId::from_bytes([8; 32]);
        let view = MembershipView {
            membership,
            expressions,
            mask: member_mask(),
            loss: None,
            losses: Vec::new(),
        };
        judged_at(&view, chain(membership), 1)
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

    #[test]
    fn a_moderator_removes_a_pack_item_without_manage_expressions() {
        let membership = RoomOperationId::from_bytes([31; 32]);
        let view = MembershipView {
            membership,
            expressions: true,
            mask: member_mask().union(RoomPermissions::DELETE_OTHERS_MESSAGES),
            loss: None,
            losses: Vec::new(),
        };
        let verdicts = judged_at(&view, chain(membership), 1);
        assert_eq!(
            verdicts[ContentNeed::ModDelete.index()],
            crate::ScopedAuthorization::Admit
        );
    }
}
