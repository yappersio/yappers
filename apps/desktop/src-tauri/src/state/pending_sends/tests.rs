use super::*;

fn request(byte: char) -> String {
    std::iter::repeat_n(byte, 32).collect()
}

async fn ready_state() -> (tempfile::TempDir, DesktopState) {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    state.create_account().await.unwrap();
    (directory, state)
}

/// FE-02: the composer's unsent messages -- the first failed, two waiting
/// behind it -- come back after the app restarts with their intents, in the
/// order they were written, the first still failed with its reason.
#[tokio::test]
async fn unsent_messages_survive_a_restart_in_order_with_their_retry_state() {
    let (directory, state) = ready_state().await;
    for (byte, intent) in [('a', "first"), ('b', "second"), ('c', "third")] {
        state
            .pending_sends_put(request(byte), format!("{{\"text\":\"{intent}\"}}"))
            .await
            .unwrap();
    }
    assert!(
        state
            .pending_sends_mark(
                request('a'),
                true,
                Some("scoped_storage_unavailable".to_owned())
            )
            .await
            .unwrap()
    );
    drop(state);

    let state = DesktopState::open(Some(directory.path())).unwrap();
    let kept = serde_json::to_value(state.pending_sends_list().await.unwrap()).unwrap();
    let kept = kept.as_array().unwrap();
    assert_eq!(kept.len(), 3, "{kept:?}");
    assert_eq!(kept[0]["requestId"], request('a'));
    assert_eq!(kept[0]["intent"], "{\"text\":\"first\"}");
    assert_eq!(kept[0]["state"], "failed");
    assert_eq!(kept[0]["errorCode"], "scoped_storage_unavailable");
    assert_eq!(kept[1]["requestId"], request('b'));
    assert_eq!(kept[1]["intent"], "{\"text\":\"second\"}");
    assert_eq!(kept[1]["state"], "queued");
    assert_eq!(kept[1]["errorCode"], serde_json::Value::Null);
    assert_eq!(kept[2]["requestId"], request('c'));

    assert!(state.pending_sends_discard(request('b')).await.unwrap());
    let kept = serde_json::to_value(state.pending_sends_list().await.unwrap()).unwrap();
    assert_eq!(kept.as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn an_unopened_seal_still_has_a_recoverable_request() {
    let (_directory, state) = ready_state().await;
    state
        .app
        .store()
        .put_pending_send(
            state.pending_send_owner().unwrap(),
            parse_send_request_id(&request('a')).unwrap(),
            1,
            &[1],
        )
        .unwrap();
    let rows = state.pending_sends_list().await.unwrap();
    assert_eq!(rows[0].request_id, request('a'));
    assert_eq!(rows[0].state, "failed");
    assert!(rows[0].intent.is_empty());
    assert!(state.pending_sends_discard(request('a')).await.unwrap());
}

/// A Space message sent for a kept request commits once: its commit drops
/// the row, and sending the same request again -- an answer the composer
/// never received -- answers with the same message and commits nothing.
#[tokio::test]
async fn a_space_send_for_a_kept_request_commits_once_and_drops_its_row() {
    let (_directory, state) = ready_state().await;
    let created =
        serde_json::to_value(state.scoped_create_space("Sends".to_owned()).await.unwrap()).unwrap();
    let space_id = created["spaceId"].as_str().unwrap().to_owned();
    let channel = serde_json::to_value(
        state
            .scoped_create_channel(
                space_id.clone(),
                "general".to_owned(),
                crate::state::ScopedChannelAccessChoice::Open,
                None,
            )
            .await
            .unwrap(),
    )
    .unwrap();
    let channel_id = channel["channelId"].as_str().unwrap().to_owned();
    state
        .pending_sends_put(request('d'), "{\"text\":\"hello\"}".to_owned())
        .await
        .unwrap();

    let sent = serde_json::to_value(
        state
            .scoped_send_text_for_request(
                space_id.clone(),
                channel_id.clone(),
                "hello".to_owned(),
                None,
                None,
                Vec::new(),
                None,
                Some(request('d')),
            )
            .await
            .unwrap(),
    )
    .unwrap();
    assert!(state.pending_sends_list().await.unwrap().is_empty());
    let again = serde_json::to_value(
        state
            .scoped_send_text_for_request(
                space_id.clone(),
                channel_id.clone(),
                "hello".to_owned(),
                None,
                None,
                Vec::new(),
                None,
                Some(request('d')),
            )
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(again, sent);
    let page = serde_json::to_value(
        state
            .scoped_channel_messages(space_id, channel_id, None, 16)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(page["messages"].as_array().unwrap().len(), 1, "{page}");
}

/// LOW-2: a retry of a Space request that committed answers with its message
/// even when its writer lane could no longer be opened -- here the channel was
/// deleted since -- since the receipt is read before the lane is touched.
#[tokio::test]
async fn a_committed_space_request_answers_its_retry_before_its_lane_is_opened() {
    let (_directory, state) = ready_state().await;
    let created =
        serde_json::to_value(state.scoped_create_space("Sends".to_owned()).await.unwrap()).unwrap();
    let space_id = created["spaceId"].as_str().unwrap().to_owned();
    let channel = serde_json::to_value(
        state
            .scoped_create_channel(
                space_id.clone(),
                "general".to_owned(),
                crate::state::ScopedChannelAccessChoice::Open,
                None,
            )
            .await
            .unwrap(),
    )
    .unwrap();
    let channel_id = channel["channelId"].as_str().unwrap().to_owned();
    state
        .pending_sends_put(request('f'), "{\"text\":\"kept\"}".to_owned())
        .await
        .unwrap();
    let send = || {
        state.scoped_send_text_for_request(
            space_id.clone(),
            channel_id.clone(),
            "kept".to_owned(),
            None,
            None,
            Vec::new(),
            None,
            Some(request('f')),
        )
    };
    let sent = serde_json::to_value(send().await.unwrap()).unwrap();
    state
        .scoped_delete_channel(space_id.clone(), channel_id.clone())
        .await
        .unwrap();

    let again = send().await;
    assert!(again.is_ok(), "{again:?}");
    assert_eq!(serde_json::to_value(again.unwrap()).unwrap(), sent);
}

/// A malformed request id or an empty or oversized intent is refused, and
/// nothing is kept.
#[tokio::test]
async fn a_malformed_request_or_intent_is_refused() {
    let (_directory, state) = ready_state().await;
    for (request_id, intent) in [
        ("zz".to_owned(), "{}".to_owned()),
        (request('0'), "{}".to_owned()),
        (request('e'), String::new()),
        (request('e'), "x".repeat(PENDING_SEND_INTENT_MAX_BYTES + 1)),
    ] {
        assert!(matches!(
            state.pending_sends_put(request_id, intent).await,
            Err(DesktopStateError::InvalidSendRequest)
        ));
    }
    assert!(state.pending_sends_list().await.unwrap().is_empty());
}
