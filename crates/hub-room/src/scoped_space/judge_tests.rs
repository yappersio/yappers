//! The expressions-channel write rule, judged by the content judge itself.

#[cfg(test)]
mod tests {
    use hub_core::{
        ids::{AccountId, DeviceId, RoomChannelId, RoomOperationId},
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
        cut: Option<(RoomOperationId, hub_core::wire::SparseMerkleRoot)>,
        losses: Vec<GrantLoss>,
        known_tips: bool,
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

        fn operation_known(&self, _operation: RoomOperationId) -> bool {
            self.known_tips
        }

        fn automatic_cut(
            &self,
            loss_id: RoomOperationId,
        ) -> Option<hub_core::wire::SparseMerkleRoot> {
            self.cut
                .filter(|(loss, _)| *loss == loss_id)
                .map(|(_, root)| root)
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
            cut: None,
            losses: Vec::new(),
            known_tips: true,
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
            operation: None,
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
    /// Deep red-team finding 2: an empty chain is unknown evidence. It must
    /// neither delete the pre-loss prefix nor keep a later use.
    #[test]
    fn an_empty_cut_holds_both_readings() {
        let channel = RoomChannelId::from_bytes([71; 32]);
        let membership = RoomOperationId::from_bytes([72; 32]);
        let loss = RoomOperationId::from_bytes([73; 32]);
        let chain = LaneChainId {
            channel_id: channel,
            account_id: AccountId::from_bytes([74; 32]),
            membership,
            device_id: DeviceId::from_bytes([75; 32]),
            device_generation: 1,
        };
        let view = MembershipView {
            membership,
            expressions: false,
            mask: member_mask(),
            cut: Some((loss, hub_core::wire::SparseMerkleRoot::from_bytes([76; 32]))),
            losses: vec![GrantLoss {
                revocation_id: loss,
                bits: RoomPermissions::SEND_MESSAGE,
                reduction: true,
            }],
            known_tips: true,
        };
        let anchors = ChainAnchors {
            anchored_from: Some(1),
            holds_from: BTreeMap::new(),
            automatic_cuts: BTreeMap::from([(loss, None)]),
        };
        for (seq, operation) in [
            (1, RoomOperationId::from_bytes([77; 32])),
            (2, RoomOperationId::from_bytes([78; 32])),
        ] {
            let position = LanePosition {
                chain,
                author_seq: seq,
                operation: Some(operation),
            };
            let verdicts = need_verdicts(&view, &anchors, &position, StatementReading::Reach);
            assert!(
                matches!(
                    verdicts[ContentNeed::WriteSend.index()],
                    crate::ScopedAuthorization::Pending { .. }
                ),
                "an empty cut at seq {seq} decides as {verdicts:?}"
            );
        }
    }

    /// Deep red-team finding 5: a missing opening fails closed for every
    /// loss, not only an incarnation denial.
    #[test]
    fn a_missing_cut_holds_the_content() {
        let channel = RoomChannelId::from_bytes([91; 32]);
        let membership = RoomOperationId::from_bytes([92; 32]);
        let loss = RoomOperationId::from_bytes([93; 32]);
        let chain = LaneChainId {
            channel_id: channel,
            account_id: AccountId::from_bytes([94; 32]),
            membership,
            device_id: DeviceId::from_bytes([95; 32]),
            device_generation: 1,
        };
        let view = MembershipView {
            membership,
            expressions: false,
            mask: member_mask(),
            cut: Some((loss, hub_core::wire::SparseMerkleRoot::from_bytes([96; 32]))),
            losses: vec![GrantLoss {
                revocation_id: loss,
                bits: RoomPermissions::SEND_MESSAGE,
                reduction: true,
            }],
            known_tips: true,
        };
        let anchors = ChainAnchors {
            anchored_from: Some(1),
            holds_from: BTreeMap::new(),
            automatic_cuts: BTreeMap::new(),
        };
        let position = LanePosition {
            chain,
            author_seq: 2,
            operation: Some(RoomOperationId::from_bytes([97; 32])),
        };
        let verdicts = need_verdicts(&view, &anchors, &position, StatementReading::Reach);
        assert!(
            matches!(
                verdicts[ContentNeed::WriteSend.index()],
                crate::ScopedAuthorization::Pending { .. }
            ),
            "a missing opening granted the content: {verdicts:?}"
        );
    }

    /// Deep red-team finding 8: a tip this device cannot resolve is unknown
    /// evidence, never a positive cut.
    #[test]
    fn an_unresolved_tip_holds_instead_of_cutting() {
        use hub_core::room_cut::CutTip;
        let channel = RoomChannelId::from_bytes([81; 32]);
        let membership = RoomOperationId::from_bytes([82; 32]);
        let loss = RoomOperationId::from_bytes([83; 32]);
        let chain = LaneChainId {
            channel_id: channel,
            account_id: AccountId::from_bytes([84; 32]),
            membership,
            device_id: DeviceId::from_bytes([85; 32]),
            device_generation: 1,
        };
        let view = MembershipView {
            membership,
            expressions: false,
            mask: member_mask(),
            cut: Some((loss, hub_core::wire::SparseMerkleRoot::from_bytes([86; 32]))),
            losses: vec![GrantLoss {
                revocation_id: loss,
                bits: RoomPermissions::SEND_MESSAGE,
                reduction: true,
            }],
            known_tips: false,
        };
        let anchors = ChainAnchors {
            anchored_from: Some(1),
            holds_from: BTreeMap::new(),
            automatic_cuts: BTreeMap::from([(
                loss,
                Some(CutTip {
                    seq: 1,
                    operation: RoomOperationId::from_bytes([87; 32]),
                }),
            )]),
        };
        let position = LanePosition {
            chain,
            author_seq: 2,
            operation: Some(RoomOperationId::from_bytes([88; 32])),
        };
        let verdicts = need_verdicts(&view, &anchors, &position, StatementReading::Reach);
        assert!(
            matches!(
                verdicts[ContentNeed::WriteSend.index()],
                crate::ScopedAuthorization::Pending { .. }
            ),
            "a fake tip cut the target: {verdicts:?}"
        );
    }

    /// ADR 0066: the committed tip keeps its own position, but a different
    /// signed operation at the same sequence is a fork outside that prefix and
    /// must lose effect.
    #[test]
    fn a_content_fork_at_the_committed_tip_seq_is_cut() {
        use hub_core::room_cut::CutTip;
        use std::collections::BTreeMap;
        let channel = RoomChannelId::from_bytes([7; 32]);
        let membership = RoomOperationId::from_bytes([8; 32]);
        let loss = RoomOperationId::from_bytes([11; 32]);
        let tip = CutTip {
            seq: 2,
            operation: RoomOperationId::from_bytes([12; 32]),
        };
        let chain = LaneChainId {
            channel_id: channel,
            account_id: AccountId::from_bytes([9; 32]),
            membership,
            device_id: DeviceId::from_bytes([10; 32]),
            device_generation: 1,
        };
        let view = MembershipView {
            membership,
            expressions: false,
            mask: member_mask(),
            cut: Some((loss, hub_core::wire::SparseMerkleRoot::from_bytes([13; 32]))),
            losses: vec![GrantLoss {
                revocation_id: loss,
                bits: RoomPermissions::SEND_MESSAGE,
                reduction: true,
            }],
            known_tips: true,
        };
        let anchors = ChainAnchors {
            anchored_from: Some(1),
            holds_from: BTreeMap::new(),
            automatic_cuts: BTreeMap::from([(loss, Some(tip))]),
        };
        let at = |operation| LanePosition {
            chain,
            author_seq: 2,
            operation: Some(operation),
        };
        let kept = need_verdicts(&view, &anchors, &at(tip.operation), StatementReading::Reach);
        assert_eq!(
            kept[ContentNeed::WriteSend.index()],
            crate::ScopedAuthorization::Admit,
            "the committed tip stays"
        );
        let fork = need_verdicts(
            &view,
            &anchors,
            &at(RoomOperationId::from_bytes([14; 32])),
            StatementReading::Reach,
        );
        assert!(
            matches!(
                fork[ContentNeed::WriteSend.index()],
                crate::ScopedAuthorization::NoEffect(_)
            ),
            "a same-sequence fork is cut"
        );
    }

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
