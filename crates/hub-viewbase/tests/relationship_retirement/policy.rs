use super::*;

#[test]
fn unknown_signed_policy_preserves_its_source_chain_and_known_descendant_in_all_orders() {
    let local = Actor::new(10);
    let peer = Actor::new(30);
    let pair = pair(&local, &peer, &[], &[]);
    let block_body = encode_canonical_body(&ContactBlocked {
        ext: Default::default(),
        version: WireVersion::new(),
        peer_account: peer.account,
        request_id: None,
    })
    .unwrap();
    let a = local.policy(
        1,
        None,
        PrivateRelationshipPolicyCode::BLOCK,
        block_body.clone(),
        vec![],
        vec![],
    );
    let unknown = local.policy(
        2,
        Some(a.unsigned.operation_id),
        unknown_kind(),
        vec![99],
        vec![],
        vec![],
    );
    let b = local.policy(
        3,
        Some(unknown.unsigned.operation_id),
        PrivateRelationshipPolicyCode::BLOCK,
        block_body,
        vec![],
        vec![],
    );
    let expected = policies(&local, &pair, &[a.clone(), unknown.clone(), b.clone()]);
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let ops = [&a, &unknown, &b];
        let ordered = order.map(|index| ops[index].clone());
        let source = local.sources(&ordered);
        assert_eq!(source.accepted().len(), 3);
        assert!(
            source
                .accepted()
                .iter()
                .any(|op| op.operation() == &unknown)
        );
        let reduction = policies(&local, &pair, &ordered);
        assert_eq!(reduction, expected);
        assert_eq!(reduction.accepted().len(), 2);
        assert!(reduction.unscoped_rejected().is_empty());
        assert!(reduction.retirements().is_empty());
        assert_eq!(
            reduction
                .accepted()
                .iter()
                .find(|policy| policy.operation_id == b.unsigned.operation_id)
                .unwrap()
                .source_policy_parent_id,
            Some(a.unsigned.operation_id)
        );
        assert_eq!(
            project_account_relationship(&pair, &reduction)
                .unwrap()
                .contact()
                .unwrap()
                .private_policy_operation_id,
            Some(b.unsigned.operation_id)
        );
    }
}

#[test]
fn retirement_is_never_a_contact_policy_parent() {
    let local = Actor::new(10);
    let peer = Actor::new(30);
    let (request, accepted, removed) = friendship(&local, &peer);
    let ended = pair(&local, &peer, &[accepted, removed], &[request]);
    let retire = local.retire(peer.account, 1, None, heads(&ended));
    let block = local.policy(
        2,
        Some(retire.unsigned.operation_id),
        PrivateRelationshipPolicyCode::BLOCK,
        encode_canonical_body(&ContactBlocked {
            ext: Default::default(),
            version: WireVersion::new(),
            peer_account: peer.account,
            request_id: None,
        })
        .unwrap(),
        vec![retire.unsigned.operation_id],
        vec![],
    );
    let reduction = policies(&local, &ended, &[block.clone(), retire]);
    assert_eq!(reduction.retirements().len(), 1);
    assert!(reduction.accepted().is_empty());
    assert_eq!(
        reduction.rejected()[0].reason,
        PrivateRelationshipPolicyRejectionReason::WrongOperationReference {
            operation_id: block.unsigned.id_body.previous_operation_id.unwrap()
        }
    );
}

#[test]
fn retirement_source_link_does_not_replace_the_previous_contact_policy_parent() {
    let local = Actor::new(10);
    let peer = Actor::new(30);
    let (request, accepted, removed) = friendship(&local, &peer);
    let ended = pair(&local, &peer, &[accepted, removed], &[request]);
    let body = encode_canonical_body(&ContactBlocked {
        ext: Default::default(),
        version: WireVersion::new(),
        peer_account: peer.account,
        request_id: None,
    })
    .unwrap();
    let first = local.policy(
        1,
        None,
        PrivateRelationshipPolicyCode::BLOCK,
        body.clone(),
        vec![],
        vec![],
    );
    let retire = local.retire(
        peer.account,
        2,
        Some(first.unsigned.operation_id),
        heads(&ended),
    );
    let last = local.policy(
        3,
        Some(retire.unsigned.operation_id),
        PrivateRelationshipPolicyCode::BLOCK,
        body,
        vec![],
        vec![],
    );
    let reduction = policies(&local, &ended, &[last.clone(), retire, first.clone()]);
    assert_eq!(reduction.accepted().len(), 2);
    assert_eq!(reduction.retirements().len(), 1);
    assert_eq!(
        reduction
            .accepted()
            .iter()
            .find(|policy| policy.operation_id == last.unsigned.operation_id)
            .unwrap()
            .source_policy_parent_id,
        Some(first.unsigned.operation_id)
    );
    assert_eq!(
        project_account_relationship(&ended, &reduction)
            .unwrap()
            .contact()
            .unwrap()
            .private_policy_operation_id,
        Some(last.unsigned.operation_id)
    );
}
