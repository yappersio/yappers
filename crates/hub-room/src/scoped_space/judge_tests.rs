//! The shared loss judge (ADR 0066): latest-state loss and grant intervals,
//! chain time, anchors, and the expressions rule.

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
        GrantLosses, LaneChainId, LanePosition, PermissionLayer, lane_time_thresholds,
        loss_refuses, need_verdicts,
    };

    struct MembershipView {
        membership: RoomOperationId,
        expressions: bool,
        mask: RoomPermissions,
        losses: Vec<GrantLoss>,
        grants: Vec<GrantLosses>,
        times: BTreeMap<RoomOperationId, u64>,
    }

    impl MembershipView {
        fn new(membership: RoomOperationId, mask: RoomPermissions) -> Self {
            Self {
                membership,
                expressions: false,
                mask,
                losses: Vec::new(),
                grants: Vec::new(),
                times: BTreeMap::new(),
            }
        }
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
            self.grants.iter()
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
                granted_by: Vec::new(),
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

        fn record_created_at(&self, operation_id: RoomOperationId) -> Option<u64> {
            self.times.get(&operation_id).copied()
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

    fn anchored() -> ChainAnchors {
        ChainAnchors {
            anchored_from: Some(1),
            ..ChainAnchors::default()
        }
    }

    /// Every need's verdict for position 2 of `chain`, signed at `at_ms`.
    fn judged_at(
        view: &MembershipView,
        chain: LaneChainId,
        at_ms: u64,
    ) -> Vec<crate::ScopedAuthorization> {
        let position = LanePosition {
            chain,
            author_seq: 2,
            created_at_ms: Some(at_ms),
        };
        need_verdicts(view, &anchored(), &position).to_vec()
    }

    fn sends(verdicts: &[crate::ScopedAuthorization]) -> bool {
        verdicts[ContentNeed::WriteSend.index()] == crate::ScopedAuthorization::Admit
    }

    const LOSS: RoomOperationId = RoomOperationId::from_bytes([12; 32]);

    /// A member whose Everyone mask lost `send_message` at `loss_at`.
    fn verdicts_with_loss(loss_at: u64) -> (MembershipView, LaneChainId) {
        let membership = RoomOperationId::from_bytes([8; 32]);
        let mut view = MembershipView::new(membership, member_mask());
        view.losses = vec![GrantLoss {
            revocation_id: LOSS,
            bits: RoomPermissions::SEND_MESSAGE,
            reduction: true,
            restored_by: None,
        }];
        view.times.insert(LOSS, loss_at);
        (view, chain(membership))
    }

    #[test]
    fn the_window_is_the_shared_clock_skew() {
        assert!(!loss_refuses(1_000, 1_000 + ALLOWED_CLOCK_SKEW_MS));
        assert!(loss_refuses(1_000, 1_000 + ALLOWED_CLOCK_SKEW_MS + 1));
        assert!(!loss_refuses(u64::MAX, u64::MAX));
    }

    #[test]
    fn a_post_after_the_loss_is_refused() {
        let (view, chain) = verdicts_with_loss(1_000);
        let verdicts = judged_at(&view, chain, 1_000 + ALLOWED_CLOCK_SKEW_MS + 1);
        assert!(matches!(
            verdicts[ContentNeed::WriteSend.index()],
            crate::ScopedAuthorization::NoEffect(_)
        ));
        assert_eq!(
            verdicts[ContentNeed::Read.index()],
            crate::ScopedAuthorization::Admit,
            "reading stays: the loss took send_message alone"
        );
    }

    #[test]
    fn a_pre_loss_post_inside_the_window_is_kept() {
        let (view, chain) = verdicts_with_loss(1_000);
        assert!(sends(&judged_at(&view, chain, 900)));
        assert!(sends(&judged_at(
            &view,
            chain,
            1_000 + ALLOWED_CLOCK_SKEW_MS
        )));
    }

    /// A profile judges positions without their own time: the chain's
    /// first position signed after the window decides, and a later position
    /// signed earlier again cannot move back across the loss.
    #[test]
    fn a_profile_position_reads_the_chain_time() {
        let (view, chain) = verdicts_with_loss(1_000);
        let after = 1_000 + ALLOWED_CLOCK_SKEW_MS;
        assert_eq!(
            lane_time_thresholds(&view, &chain)
                .into_iter()
                .collect::<Vec<_>>(),
            vec![after]
        );
        let anchors = ChainAnchors {
            signed_after: BTreeMap::from([(after, 3)]),
            ..anchored()
        };
        let at = |author_seq: u64, created_at_ms: Option<u64>| {
            let position = LanePosition {
                chain,
                author_seq,
                created_at_ms,
            };
            sends(&need_verdicts(&view, &anchors, &position))
        };
        assert!(at(2, None), "before the first late position");
        assert!(!at(3, None), "the first late position");
        assert!(!at(4, Some(10)), "signed early again after a late position");
        assert!(at(2, Some(after)), "inside the window");
        assert!(!at(2, Some(after + 1)), "its own time is late");
        let lowered = anchors.clone().with_position(2, after + 1);
        assert_eq!(lowered.signed_after.get(&after), Some(&2));
        let unchanged = anchors.with_position(2, after);
        assert_eq!(unchanged.signed_after.get(&after), Some(&3));
    }

    /// A subject whose lane anchor already holds the loss had seen it: what
    /// it signs there is refused even inside the window.
    #[test]
    fn an_anchor_holding_the_loss_refuses_inside_the_window() {
        let (view, chain) = verdicts_with_loss(1_000);
        let anchors = ChainAnchors {
            holds_from: BTreeMap::from([(LOSS, 2)]),
            ..anchored()
        };
        let position = LanePosition {
            chain,
            author_seq: 2,
            created_at_ms: Some(1_001),
        };
        assert!(!sends(&need_verdicts(&view, &anchors, &position)));
    }

    /// A role removed and given again: what the member signed while it held
    /// the role stands, the gap between the loss and the re-grant stays
    /// refused, and what it signs after the re-grant stands again.
    #[test]
    fn a_regrant_starts_a_new_interval() {
        let membership = RoomOperationId::from_bytes([21; 32]);
        let role = RoomOperationId::from_bytes([22; 32]);
        let (first, removal, second) = (
            RoomOperationId::from_bytes([23; 32]),
            RoomOperationId::from_bytes([24; 32]),
            RoomOperationId::from_bytes([25; 32]),
        );
        let mut view = MembershipView::new(membership, RoomPermissions::VIEW_CHANNEL);
        let grant = |grant_operation_id, losses| GrantLosses {
            grant_operation_id,
            role_id: Some(role),
            membership_operation_id: membership,
            standing: RoomPermissions::SEND_MESSAGE,
            had: RoomPermissions::SEND_MESSAGE,
            losses,
        };
        view.grants = vec![
            grant(
                first,
                vec![GrantLoss {
                    revocation_id: removal,
                    bits: RoomPermissions::SEND_MESSAGE,
                    reduction: false,
                    restored_by: None,
                }],
            ),
            grant(second, Vec::new()),
        ];
        let day = 86_400_000;
        view.times.insert(first, day);
        view.times.insert(removal, 2 * day);
        view.times.insert(second, 4 * day);
        let chain = chain(membership);
        assert!(
            sends(&judged_at(&view, chain, day + 1)),
            "under the first grant"
        );
        assert!(
            !sends(&judged_at(&view, chain, 3 * day)),
            "in the gap: the re-grant does not reach back"
        );
        assert!(
            !sends(&judged_at(&view, chain, day - ALLOWED_CLOCK_SKEW_MS - 1)),
            "before any grant"
        );
        assert!(
            sends(&judged_at(&view, chain, 4 * day - ALLOWED_CLOCK_SKEW_MS)),
            "the re-grant reaches the clock skew back"
        );
        assert!(
            sends(&judged_at(&view, chain, 5 * day)),
            "after the re-grant"
        );
    }

    /// An Everyone mask that dropped `send_message` and gave it back later:
    /// the restore is a new grant of the bit, so a post signed in the gap
    /// stays refused, and the restore's time is one more threshold a chain
    /// is compared against.
    #[test]
    fn a_mask_restore_starts_a_new_interval() {
        let membership = RoomOperationId::from_bytes([31; 32]);
        let restore = RoomOperationId::from_bytes([32; 32]);
        let mut view = MembershipView::new(membership, member_mask());
        view.losses = vec![GrantLoss {
            revocation_id: LOSS,
            bits: RoomPermissions::SEND_MESSAGE,
            reduction: true,
            restored_by: Some(restore),
        }];
        let day = 86_400_000;
        view.times.insert(LOSS, 2 * day);
        view.times.insert(restore, 4 * day);
        let chain = chain(membership);
        assert!(sends(&judged_at(&view, chain, day)), "before the reduction");
        assert!(
            !sends(&judged_at(&view, chain, 3 * day)),
            "in the gap: the restore does not reach back"
        );
        assert!(
            sends(&judged_at(&view, chain, 4 * day - ALLOWED_CLOCK_SKEW_MS)),
            "the restore reaches the clock skew back"
        );
        assert!(
            sends(&judged_at(&view, chain, 5 * day)),
            "after the restore"
        );
        assert_eq!(
            lane_time_thresholds(&view, &chain)
                .into_iter()
                .collect::<Vec<_>>(),
            vec![
                2 * day + ALLOWED_CLOCK_SKEW_MS,
                4 * day - ALLOWED_CLOCK_SKEW_MS - 1
            ]
        );
    }

    /// The earliest write giving a bit back restores it; a bit nobody gave
    /// back stays lost.
    #[test]
    fn split_restored_picks_the_earliest_giver_per_bit() {
        use super::super::judge::split_restored;
        let (early, late) = (
            RoomOperationId::from_bytes([41; 32]),
            RoomOperationId::from_bytes([42; 32]),
        );
        let removed = RoomPermissions::SEND_MESSAGE
            .union(RoomPermissions::ATTACH_FILES)
            .union(RoomPermissions::VIEW_CHANNEL);
        let later = [
            (
                2_u8,
                200,
                late,
                RoomPermissions::SEND_MESSAGE.union(RoomPermissions::ATTACH_FILES),
            ),
            (1_u8, 100, early, RoomPermissions::SEND_MESSAGE),
        ];
        assert_eq!(
            split_restored(removed, &later, |a, b| a > b),
            vec![
                (None, RoomPermissions::VIEW_CHANNEL),
                (Some(1), RoomPermissions::SEND_MESSAGE),
                (Some(2), RoomPermissions::ATTACH_FILES),
            ]
        );
    }

    fn verdicts(expressions: bool) -> Vec<crate::ScopedAuthorization> {
        let membership = RoomOperationId::from_bytes([8; 32]);
        let mut view = MembershipView::new(membership, member_mask());
        view.expressions = expressions;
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
        let mut view = MembershipView::new(
            membership,
            member_mask().union(RoomPermissions::DELETE_OTHERS_MESSAGES),
        );
        view.expressions = true;
        let verdicts = judged_at(&view, chain(membership), 1);
        assert_eq!(
            verdicts[ContentNeed::ModDelete.index()],
            crate::ScopedAuthorization::Admit
        );
    }
}
