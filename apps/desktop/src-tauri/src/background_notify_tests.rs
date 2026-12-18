use super::*;
use crate::state::{ChatLockGate, DesktopState, encode_id};
use hub_core::{
    channel_message_payload::{TextRef, TextRefTarget},
    ids::RoomOperationId,
    room_permissions::RoomPermissions,
    room_scope::{
        RoomScopeGenerationIdBody, RoomScopeKind, derive_room_scope_generation_id,
        derive_room_scope_id,
    },
    room_scope_frontier::{build_room_scope_frontier, derive_room_scope_frontier_commitment},
    room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode},
    wire::WireVersion,
};
use std::sync::atomic::Ordering;

#[derive(Default)]
struct DelayedAndroid {
    tasks: Mutex<Vec<AndroidNoticeTask>>,
    receipts: Mutex<HashMap<String, (String, Option<String>)>>,
    marker: Mutex<Option<RoomScopedReadMarkerPosition>>,
    order: Mutex<Vec<String>>,
}

impl DelayedAndroid {
    fn schedule(&self, task: AndroidNoticeTask) {
        self.tasks.lock_unpoisoned().push(task);
    }

    fn release(&self) {
        loop {
            // Independent workers would be allowed to finish in reverse order.
            let task = self.tasks.lock_unpoisoned().pop();
            match task {
                Some(task) => task(),
                None => return,
            }
        }
    }

    fn post(
        self: &Arc<Self>,
        queue: &Arc<AndroidNoticeQueue>,
        notice: Notice,
        channel: AndroidNoticeChannel,
        position: RoomScopedReadMarkerPosition,
    ) {
        let generation = queue.generation().unwrap();
        let display = Arc::clone(self);
        let worker = Arc::clone(queue);
        queue.submit(
            move || {
                display.order.lock_unpoisoned().push(notice.body.clone());
                let shown = *display.marker.lock_unpoisoned() < Some(position)
                    && worker.commit(generation, || {
                        display
                            .receipts
                            .lock_unpoisoned()
                            .insert(channel.tag(), (notice.body, notice.target));
                        true
                    });
                if shown {
                    worker.displayed.lock_unpoisoned().insert(
                        channel,
                        DisplayedChannel {
                            generation,
                            stay: std::sync::Weak::new(),
                            highest: position,
                            count: 1,
                            chat_locked: false,
                            app_locked: false,
                            hidden: false,
                        },
                    );
                }
            },
            |task| self.schedule(task),
        );
    }

    fn dismiss(self: &Arc<Self>, queue: &Arc<AndroidNoticeQueue>, channel: AndroidNoticeChannel) {
        let display = Arc::clone(self);
        let worker = Arc::clone(queue);
        queue.submit(
            move || {
                display.order.lock_unpoisoned().push("dismiss".into());
                let marker = *display.marker.lock_unpoisoned();
                let read = worker
                    .displayed
                    .lock_unpoisoned()
                    .get(&channel)
                    .is_none_or(|shown| marker.is_some_and(|through| shown.highest <= through));
                if read {
                    display.receipts.lock_unpoisoned().remove(&channel.tag());
                    worker.dismissed(channel);
                }
            },
            |task| self.schedule(task),
        );
    }
}

fn android_channel_fixture() -> AndroidNoticeChannel {
    AndroidNoticeChannel {
        room: RoomId::from_bytes([7; 32]),
        channel: RoomChannelId::from_bytes([8; 32]),
    }
}

fn android_position(tag: u8) -> RoomScopedReadMarkerPosition {
    RoomScopedReadMarkerPosition::new(10, RoomOperationId::from_bytes([tag; 32]))
}

fn android_notice(body: &str, target: Option<String>) -> Notice {
    Notice {
        title: "Sender".into(),
        body: body.into(),
        target,
    }
}

#[test]
fn notice_006_android_post_queued_before_dismissal_finishes_first() {
    let queue = Arc::new(AndroidNoticeQueue::default());
    let adapter = Arc::new(DelayedAndroid::default());
    let channel = android_channel_fixture();
    adapter.post(
        &queue,
        android_notice("read post", None),
        channel,
        android_position(1),
    );
    *adapter.marker.lock_unpoisoned() = Some(android_position(1));
    adapter.dismiss(&queue, channel);
    adapter.post(
        &queue,
        android_notice("next unread", None),
        channel,
        android_position(2),
    );
    assert_eq!(adapter.tasks.lock_unpoisoned().len(), 1);
    adapter.release();
    assert_eq!(
        adapter.order.lock_unpoisoned().as_slice(),
        ["read post", "dismiss", "next unread"]
    );
    assert_eq!(
        adapter.receipts.lock_unpoisoned()[&channel.tag()].0,
        "next unread"
    );
}

#[test]
fn notice_006_android_dismissal_queued_before_the_next_unread_post_finishes_first() {
    let queue = Arc::new(AndroidNoticeQueue::default());
    let adapter = Arc::new(DelayedAndroid::default());
    let channel = android_channel_fixture();
    adapter.post(
        &queue,
        android_notice("old post", None),
        channel,
        android_position(1),
    );
    adapter.release();
    *adapter.marker.lock_unpoisoned() = Some(android_position(1));
    adapter.dismiss(&queue, channel);
    adapter.post(
        &queue,
        android_notice("next unread", None),
        channel,
        android_position(2),
    );
    // The old read can also be delivered after the next post was enqueued.
    adapter.dismiss(&queue, channel);
    assert_eq!(adapter.tasks.lock_unpoisoned().len(), 1);
    adapter.release();
    assert_eq!(
        adapter.order.lock_unpoisoned().as_slice(),
        ["old post", "dismiss", "next unread", "dismiss"]
    );
    assert_eq!(
        adapter.receipts.lock_unpoisoned()[&channel.tag()].0,
        "next unread"
    );
}

#[test]
fn notice_006_android_drops_a_preview_when_lock_changes_after_enqueue() {
    let queue = Arc::new(AndroidNoticeQueue::default());
    let adapter = Arc::new(DelayedAndroid::default());
    let channel = android_channel_fixture();
    let navigation = serde_json::json!({
        "kind": "channel",
        "spaceId": encode_id(channel.room.as_bytes()),
        "channelId": encode_id(channel.channel.as_bytes()),
    })
    .to_string();
    adapter.post(
        &queue,
        android_notice("private text", Some(navigation)),
        channel,
        android_position(1),
    );
    queue.begin_privacy_change();
    assert!(queue.generation().is_none());
    queue.end_privacy_change();
    adapter.release();
    assert!(adapter.receipts.lock_unpoisoned().is_empty());
    adapter.post(
        &queue,
        android_notice("New message", None),
        channel,
        android_position(2),
    );
    adapter.release();
    assert_eq!(
        adapter.receipts.lock_unpoisoned()[&channel.tag()],
        ("New message".into(), None)
    );
}

#[test]
fn notice_006_hidden_android_post_keeps_a_private_dismissal_key() {
    let queue = Arc::new(AndroidNoticeQueue::default());
    let adapter = Arc::new(DelayedAndroid::default());
    let channel = android_channel_fixture();
    adapter.post(
        &queue,
        android_notice("New message", None),
        channel,
        android_position(1),
    );
    adapter.release();
    adapter.post(
        &queue,
        android_notice("2 new messages", None),
        channel,
        android_position(2),
    );
    adapter.release();
    let receipts = adapter.receipts.lock_unpoisoned();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[&channel.tag()], ("2 new messages".into(), None));
    drop(receipts);
    *adapter.marker.lock_unpoisoned() = Some(android_position(2));
    adapter.dismiss(&queue, channel);
    adapter.release();
    assert!(adapter.receipts.lock_unpoisoned().is_empty());
}

// Hold the real watcher output across both native dispatch points. A sibling
// invalidation can run before the Android UI gets to the queued batch.
impl NoticeRoom {
    async fn hold_post(&self, session: &BackgroundNoticeSession) -> Option<WarmPost> {
        let mut held = None;
        let stay = session.stay.lock_unpoisoned().clone().unwrap();
        channel_message(
            session,
            &self.reader,
            self.reader_id,
            AndroidNoticeChannel {
                room: self.room,
                channel: self.channel,
            },
            &stay,
            |batch| {
                held = Some(WarmPost {
                    generation: 0,
                    stay: Arc::clone(&stay),
                    content: WarmContent::Channel(batch),
                });
            },
        )
        .await;
        held
    }

    fn release_post(
        &self,
        session: &BackgroundNoticeSession,
        held: WarmPost,
        failed_read: Option<usize>,
    ) -> Option<Notice> {
        let mut reads = 0;
        let mut marker = |channel: AndroidNoticeChannel| {
            reads += 1;
            if failed_read == Some(reads) {
                return None;
            }
            self.reader
                .app()
                .store()
                .room_scoped_read_marker(self.reader_id, channel.room, channel.channel)
                .ok()
        };
        let mut result = None;
        if held.preflight(&mut marker) {
            held.display_in(
                session,
                &AndroidNoticeQueue::default(),
                &self.reader,
                &mut marker,
                |notice, tag| {
                    assert_eq!(
                        tag,
                        Some(
                            AndroidNoticeChannel {
                                room: self.room,
                                channel: self.channel
                            }
                            .tag()
                        )
                    );
                    result = Some(notice.clone());
                    true
                },
            );
        }
        result
    }
}

#[tokio::test]
async fn notice_007_one_delayed_batch_keeps_only_the_unread_subject_and_count() {
    let mut failures = Vec::new();
    for hidden in [false, true] {
        for older_mention in [true, false] {
            let mut room = NoticeRoom::open().await;
            let session = room.session(Level::All);
            if hidden {
                room.lock_chat(true).await;
            }
            let first = room
                .author(if older_mention { "@Ada first" } else { "first" }, &[])
                .await;
            room.admit("second", &[]).await;
            let held = room.hold_post(&session).await.unwrap();
            adopt_notice_read(&room.reader, room.reader_id, room.room, room.channel, first);
            assert!(room.hold_post(&session).await.is_none(), "duplicate batch");
            let notice = room.release_post(&session, held, None);
            let expected = if hidden { "New message" } else { "second" };
            if !notice
                .as_ref()
                .is_some_and(|n| n.body == expected && n.target.is_none() == hidden)
            {
                failures.push((hidden, older_mention, notice));
            }
            assert!(room.posts(&session).await.is_empty());
        }
    }
    assert!(
        failures.is_empty(),
        "hidden, older mention, output = {failures:?}"
    );
}

#[tokio::test]
async fn notice_007_marker_advances_after_worker_before_ui_without_invalidation() {
    let mut room = NoticeRoom::open().await;
    let session = room.session(Level::All);
    let first = room.author("@Ada first", &[]).await;
    room.admit("second", &[]).await;
    let held = room.hold_post(&session).await.unwrap();
    let queue = AndroidNoticeQueue::default();
    let marker = |key: AndroidNoticeChannel| {
        room.reader
            .app()
            .store()
            .room_scoped_read_marker(room.reader_id, key.room, key.channel)
            .ok()
    };
    assert!(held.preflight(marker));
    adopt_notice_read(&room.reader, room.reader_id, room.room, room.channel, first);
    assert!(
        held.display_in(&session, &queue, &room.reader, marker, |notice, _| {
            assert_eq!(notice.body, "second");
            true
        })
    );
    drop(held);
    let key = AndroidNoticeChannel {
        room: room.room,
        channel: room.channel,
    };
    let stay = session.stay.lock_unpoisoned().clone();
    assert!(matches!(
        queue
            .after_read(
                &room.reader,
                room.reader_id,
                key,
                Some(first),
                stay.as_ref()
            )
            .await,
        ChannelRead::Keep
    ));
    assert!(room.posts(&session).await.is_empty());
}

#[tokio::test]
async fn notice_007_app_lock_before_ui_callback_leaves_no_preview_or_navigation() {
    let mut room = NoticeRoom::open().await;
    let session = room.session(Level::All);
    room.admit("private plaintext", &[]).await;
    let held = room.hold_post(&session).await.unwrap();
    room.reader.app_lock().unwrap();
    assert!(locked(&room.reader));
    let shown = room.release_post(&session, held, None);
    assert!(shown.is_none_or(|n| n == locked_notice(&room.rules(Level::All))));
}

#[tokio::test]
async fn notice_007_native_marker_failures_release_pending_operations() {
    let mut room = NoticeRoom::open().await;
    room.admit("retry after store failure", &[]).await;
    let mut results = Vec::new();
    for failed_read in [1, 2] {
        let session = room.session(Level::All);
        let held = room.hold_post(&session).await.unwrap();
        assert!(
            room.release_post(&session, held, Some(failed_read))
                .is_none()
        );
        let shown = room.posts(&session).await;
        results.push((shown.len(), room.posts(&session).await.len()));
    }
    assert_eq!(results, [(1, 0), (1, 0)]);
}

#[cfg(feature = "gui")]
#[tokio::test]
async fn notice_007_pending_post_checks_stay_and_policy_even_when_paused_again() {
    let mut room = NoticeRoom::open().await;
    room.admit("queued", &[]).await;
    let mut results = Vec::new();
    for (resume, mute) in [(false, false), (false, true), (true, false), (true, true)] {
        let session = room.session(Level::All);
        let held = room.hold_post(&session).await.unwrap();
        let since = session.stay.lock_unpoisoned().as_ref().unwrap().since;
        if resume {
            session.set_stay(None);
        }
        let mut rules = room.rules(Level::All);
        if mute {
            rules.muted_channels.insert(format!(
                "{}/{}",
                encode_id(room.room.as_bytes()),
                encode_id(room.channel.as_bytes())
            ));
        }
        apply_background_notify_policy(&session, &room.reader, Some(rules), |_, _| Ok(())).unwrap();
        if resume {
            session.set_stay(Some(since));
        }
        results.push(room.release_post(&session, held, None).is_some());
    }
    assert_eq!(results, [true, false, false, false]);
}

#[test]
fn notice_007_timed_mute_deadlines_are_strict_and_do_not_end_permanent_mutes() {
    let mut value = serde_json::to_value(policy()).unwrap();
    value["mutedSpaces"] = serde_json::json!(["s1"]);
    value["mutedChannels"] = serde_json::json!(["s2/c"]);
    value["mutedChats"] = serde_json::json!(["dm:p1", "dm:p2"]);
    value["mutedUntil"] = serde_json::json!({
        "space:s1": u64::MAX, "channel:s2/c": 1, "chat:dm:p1": 1,
    });
    let rules: Policy = serde_json::from_value(value.clone()).unwrap();
    assert!(channel_level(&rules, "s1", "c1").is_none());
    assert!(channel_level(&rules, "s2", "c").is_some());
    assert!(direct_open(&rules, "p1"));
    assert!(!direct_open(&rules, "p2"));
    for invalid in [
        serde_json::json!(-1),
        serde_json::json!("now"),
        serde_json::Value::Null,
    ] {
        value["mutedUntil"]["space:s1"] = invalid;
        assert!(serde_json::from_value::<Policy>(value.clone()).is_err());
    }
}

#[tokio::test]
async fn notice_007_timed_mutes_expire_without_webview_publication() {
    let mut room = NoticeRoom::open().await;
    let session = room.session(Level::All);
    let space = encode_id(room.room.as_bytes());
    let channel = format!("{space}/{}", encode_id(room.channel.as_bytes()));
    let mut value = serde_json::to_value(room.rules(Level::All)).unwrap();
    value["mutedSpaces"] = serde_json::json!([space]);
    value["mutedChannels"] = serde_json::json!([channel]);
    value["mutedUntil"] =
        serde_json::json!({format!("space:{space}"): 1, format!("channel:{channel}"): 1});
    *session.policy.lock_unpoisoned() = Some(Arc::new(serde_json::from_value(value).unwrap()));
    room.admit("after expiry", &[]).await;
    assert_eq!(room.posts(&session).await.len(), 1);
}

#[test]
fn notice_007_pending_batch_cost_at_n_and_2n() {
    fn run(n: u8) -> DeliveryCost {
        DELIVERY_COST.with(|cost| cost.set(Some(DeliveryCost::default())));
        let channel = android_channel_fixture();
        let reported = Arc::new(Mutex::new(ReportedChannel::default()));
        let mut policy = policy();
        policy
            .levels
            .insert(encode_id(channel.room.as_bytes()), Level::All);
        // Multiple delayed pages, then ascending partial reads. No re-walk
        // of previously confirmed history on the next display.
        let mut pending = Vec::new();
        for i in 1..=n {
            let mut item = view("bob", "fresh", u64::from(i));
            item.position = android_position(i);
            let message = PendingMessage::new(&item, false, true);
            reported
                .lock_unpoisoned()
                .pending
                .insert(item.position.operation_id);
            pending.push(ChannelBatch {
                account: policy.account_id.clone(),
                channel,
                messages: vec![message],
                replacement: false,
                reported: Arc::clone(&reported),
                chat_locked: false,
                app_locked: false,
                hidden: false,
            });
        }
        for (i, batch) in pending.into_iter().enumerate() {
            let read = (i > 0).then(|| android_position(u8::try_from(i).unwrap()));
            assert!(batch.display(&policy, read, false, |notice, _, _| {
                assert_eq!(notice.body, "fresh");
                let bytes = serde_json::to_vec(&warm_payload(notice, Some(channel.tag()))).unwrap();
                measure_delivery(|cost| cost.bytes += bytes.len());
                true
            }));
        }
        let tracked = reported.lock_unpoisoned();
        assert!(tracked.pending.is_empty());
        assert_eq!(tracked.operations.len(), 1);
        DELIVERY_COST.with(|cost| cost.take().unwrap())
    }
    let a = run(64);
    let b = run(128);
    eprintln!("Warm batch work at 64 {a:?}, 128 {b:?}");
    assert_eq!((a.peak, b.peak, a.live, b.live), (64, 128, 0, 0));
    assert!(a.visits >= 64 && b.visits <= a.visits * 2 + 1);
    assert!(a.bytes > 0 && b.bytes == a.bytes * 2);
}

#[tokio::test]
async fn notice_007_unshown_callback_releases_reservation_without_confirming() {
    let mut room = NoticeRoom::open().await;
    let session = room.session(Level::All);
    room.admit("not shown", &[]).await;
    let post = room.hold_post(&session).await.unwrap();
    let queue = AndroidNoticeQueue::default();
    let mut called = false;
    assert!(!post.display_in(
        &session,
        &queue,
        &room.reader,
        |_| Some(None),
        |_, _| {
            called = true;
            false
        }
    ));
    assert!(called);
    drop(post);
    assert_eq!(room.posts(&session).await.len(), 1);
    assert!(room.posts(&session).await.is_empty());
}

enum NoticeChange {
    Delete,
    Edit,
    Archive,
}

async fn partial_read_after_change(change: NoticeChange) -> Option<Notice> {
    let mut room = NoticeRoom::open().await;
    let session = room.session(Level::All);
    let first = room.author("@Ada first", &[]).await;
    let second = room.admit("sensitive text", &[]).await;
    let key = AndroidNoticeChannel {
        room: room.room,
        channel: room.channel,
    };
    let queue = AndroidNoticeQueue::default();
    let post = room.hold_post(&session).await.unwrap();
    assert!(post.display_in(
        &session,
        &queue,
        &room.reader,
        |_| Some(None),
        |notice, _| {
            assert!(notice.body.contains("2 new messages"));
            assert!(notice.body.ends_with("@Ada first"));
            assert!(!notice.body.contains("sensitive"));
            true
        }
    ));
    drop(post);

    let device = room
        .author
        .app()
        .unlock_local_device_platform_user()
        .await
        .unwrap();
    let writer = room.author.app().scoped_rooms();
    match change {
        NoticeChange::Edit => {
            writer
                .edit_text(
                    device.signing_device(),
                    room.room,
                    room.channel,
                    second.operation_id,
                    "edited",
                    &[],
                    room.now + 1,
                )
                .unwrap();
        }
        NoticeChange::Delete => {
            writer
                .delete_message(
                    device.signing_device(),
                    room.room,
                    room.channel,
                    second.operation_id,
                    room.now + 1,
                )
                .unwrap();
        }
        NoticeChange::Archive => {
            writer
                .archive_channel(
                    device.signing_device(),
                    room.room,
                    room.channel,
                    room.now + 1,
                )
                .unwrap();
        }
    }
    copy_notice_room(&room.author, &room.reader, room.room);
    assert!(room.posts(&session).await.is_empty());
    adopt_notice_read(&room.reader, room.reader_id, room.room, room.channel, first);
    let through = room
        .reader
        .app()
        .store()
        .room_scoped_read_marker(room.reader_id, key.room, key.channel)
        .unwrap();
    let stay = session.stay.lock_unpoisoned().clone();
    match queue
        .after_read_in(
            &session,
            &room.reader,
            room.reader_id,
            key,
            through,
            stay.as_ref(),
        )
        .await
    {
        ChannelRead::Dismiss => None,
        ChannelRead::Retry => panic!("the page should be readable or permanently archived"),
        ChannelRead::Keep => panic!("the read mention is still on screen"),
        ChannelRead::Replace(post) => {
            let mut replacement = None;
            if post.preflight(|_| Some(through)) {
                post.display_in(
                    &session,
                    &queue,
                    &room.reader,
                    |_| Some(through),
                    |notice, _| {
                        replacement = Some(notice.clone());
                        true
                    },
                );
            }
            replacement
        }
    }
}

#[tokio::test]
async fn fxb_partial_sibling_read_never_reveals_the_deleted_second_post() {
    assert_eq!(partial_read_after_change(NoticeChange::Delete).await, None);
}

#[tokio::test]
async fn fxb_partial_sibling_read_shows_only_the_current_edit() {
    let notice = partial_read_after_change(NoticeChange::Edit).await.unwrap();
    assert_eq!(notice.body, "edited");
}

#[tokio::test]
async fn fxb_partial_sibling_read_dismisses_when_the_channel_is_no_longer_readable() {
    assert_eq!(partial_read_after_change(NoticeChange::Archive).await, None);
}

async fn show_two_mentions(
    room: &mut NoticeRoom,
    session: &BackgroundNoticeSession,
    queue: &AndroidNoticeQueue,
) -> (
    AndroidNoticeChannel,
    RoomScopedReadMarkerPosition,
    RoomScopedReadMarkerPosition,
) {
    let first = room.author("@Ada first", &[]).await;
    let second = room.admit("@Ada second", &[]).await;
    let key = AndroidNoticeChannel {
        room: room.room,
        channel: room.channel,
    };
    let post = room.hold_post(session).await.unwrap();
    assert!(post.display_in(
        session,
        queue,
        &room.reader,
        |_| Some(None),
        |notice, _| {
            assert!(notice.body.contains("2 new messages"), "{notice:?}");
            true
        }
    ));
    (key, first, second)
}

#[tokio::test]
async fn fxb_review_partial_read_keeps_an_unread_mention_beyond_the_latest_page() {
    let mut room = NoticeRoom::open().await;
    let session = room.session(Level::Mentions);
    let queue = AndroidNoticeQueue::default();
    let (key, first, second) = show_two_mentions(&mut room, &session, &queue).await;
    for _ in 0..PAGE_MESSAGES {
        room.author("ordinary post", &[]).await;
    }
    room.admit("another ordinary post", &[]).await;
    assert!(room.posts(&session).await.is_empty());
    let account = room.reader_id;
    adopt_notice_read(&room.reader, account, key.room, key.channel, first);
    let stay = session.stay.lock_unpoisoned().clone();
    let through = room
        .reader
        .app()
        .store()
        .room_scoped_read_marker(account, key.room, key.channel)
        .unwrap();
    let ChannelRead::Replace(post) = queue
        .after_read_in(&session, &room.reader, account, key, through, stay.as_ref())
        .await
    else {
        panic!("unread second mention disappeared behind ordinary posts");
    };
    assert!(post.preflight(|_| Some(through)));
    assert!(post.display_in(
        &session,
        &queue,
        &room.reader,
        |_| Some(through),
        |notice, tag| {
            assert_eq!(tag, Some(key.tag()));
            assert_eq!(notice.body, "New message");
            true
        }
    ));
    assert_eq!(queue.displayed.lock_unpoisoned()[&key].count, 1);
    assert!(matches!(
        queue.plan_read(account, key, through, stay.as_ref()),
        ChannelRead::Keep
    ));
    assert!(matches!(
        queue.plan_read(account, key, Some(second), stay.as_ref()),
        ChannelRead::Dismiss
    ));
}

#[test]
fn fxb_review_count_fallback_excludes_a_resolved_post_muted_before_display() {
    let channel = android_channel_fixture();
    let mut rules = policy();
    let space = encode_id(channel.room.as_bytes());
    rules.levels.insert(space.clone(), Level::All);
    let mut item = view("bob", "ordinary post", 2);
    item.position = android_position(2);
    let reported = Arc::new(Mutex::new(ReportedChannel::default()));
    reported.lock_unpoisoned().record(item.position);
    let mut batch = ChannelBatch {
        account: rules.account_id.clone(),
        channel,
        messages: Vec::new(),
        replacement: true,
        reported,
        chat_locked: false,
        app_locked: false,
        hidden: false,
    };
    let marker = Some(android_position(1));
    assert!(batch.refresh(&rules, test_author("reader"), 0, marker, [item].into_iter()));
    assert_eq!(batch.messages.len(), 1);
    rules.levels.insert(space, Level::Mentions);
    assert!(!batch.display(&rules, marker, false, |_, _, _| true));
}

#[tokio::test]
async fn fxb_review_failed_partial_read_retries_the_unread_mention() {
    let mut room = NoticeRoom::open().await;
    let session = room.session(Level::Mentions);
    let queue = AndroidNoticeQueue::default();
    let (key, first, _) = show_two_mentions(&mut room, &session, &queue).await;
    let account = room.reader_id;
    let stay = session.stay.lock_unpoisoned().clone().unwrap();
    adopt_notice_read(&room.reader, account, key.room, key.channel, first);
    DesktopState::fail_next_notice_marker_read_for_test(key.room);
    let failed = queue
        .after_read_in(
            &session,
            &room.reader,
            account,
            key,
            Some(first),
            Some(&stay),
        )
        .await;
    let mut dismissed = false;
    queue.apply_read(
        (account, key),
        &stay,
        failed,
        false,
        |_| panic!("a failed read must not display a preview"),
        || {
            dismissed = true;
            true
        },
    );
    assert!(dismissed);
    let work = PendingRetry::Read(account, key);
    assert_eq!(stay.take_ready(), HashSet::from([work]));
    // A second failure, this time in the initial marker lookup, waits for
    // a change before another attempt, just like a rejected display.
    queue.apply_read(
        (account, key),
        &stay,
        ChannelRead::Retry,
        true,
        |_| panic!("missing marker"),
        || true,
    );
    assert!(stay.take_ready().is_empty());
    stay.retry_on_change();
    assert_eq!(stay.take_ready(), HashSet::from([work]));
    let ChannelRead::Replace(post) = queue
        .after_read_in(
            &session,
            &room.reader,
            account,
            key,
            Some(first),
            Some(&stay),
        )
        .await
    else {
        panic!("temporary failure lost the displayed coverage");
    };
    assert!(post.display_in(
        &session,
        &queue,
        &room.reader,
        |_| Some(Some(first)),
        |notice, _| {
            assert_eq!(notice.body, "@Ada second");
            true
        }
    ));
}

#[tokio::test]
async fn notice_008_partial_read_after_display_refreshes_the_remaining_message() {
    let mut failures = Vec::new();
    for hidden in [false, true] {
        for order in 0..3 {
            let mut room = NoticeRoom::open().await;
            let session = room.session(Level::All);
            if hidden {
                room.lock_chat(true).await;
            }
            let first = room
                .author(if order == 0 { "@Ada first" } else { "first" }, &[])
                .await;
            let second = room.admit("second", &[]).await;
            let queue = Arc::new(AndroidNoticeQueue::default());
            let mut held = room.hold_post(&session).await.unwrap();
            if order == 2 {
                let WarmContent::Channel(batch) = &mut held.content else {
                    unreachable!()
                };
                for msg in &mut batch.messages {
                    if msg.position == first {
                        msg.received_at_ms = u64::MAX;
                    }
                }
            }
            let visible = Arc::new(Mutex::new(None));
            let show = |notice: &Notice, _: Option<String>| {
                *visible.lock_unpoisoned() = Some(notice.clone());
                true
            };
            assert!(held.display_in(&session, &queue, &room.reader, |_| Some(None), show));
            drop(held);
            let key = AndroidNoticeChannel {
                room: room.room,
                channel: room.channel,
            };
            let initial = visible.lock_unpoisoned().clone().unwrap();
            assert!(initial.body.contains("2 new messages"));
            if !hidden {
                assert!(
                    initial
                        .body
                        .ends_with(if order == 1 { "second" } else { "first" })
                );
            }
            adopt_notice_read(&room.reader, room.reader_id, room.room, room.channel, first);
            let worker = Arc::clone(&queue);
            let session2 = Arc::clone(&session);
            let reader = Arc::clone(&room.reader);
            let os = Arc::clone(&visible);
            let account = room.reader_id;
            let mut scheduled = None;
            queue.submit(
                move || {
                    let through = reader
                        .app()
                        .store()
                        .room_scoped_read_marker(account, key.room, key.channel)
                        .unwrap();
                    let stay = session2.stay.lock_unpoisoned().clone();
                    match tokio::runtime::Handle::current().block_on(worker.after_read_in(
                        &session2,
                        &reader,
                        account,
                        key,
                        through,
                        stay.as_ref(),
                    )) {
                        ChannelRead::Keep => {}
                        ChannelRead::Retry => panic!("unexpected read failure"),
                        ChannelRead::Dismiss => {
                            os.lock_unpoisoned().take();
                            worker.dismissed(key);
                        }
                        ChannelRead::Replace(post) => {
                            assert!(post.replacement());
                            assert!(post.preflight(|_| Some(through)));
                            assert!(post.display_in(
                                &session2,
                                &worker,
                                &reader,
                                |_| Some(through),
                                |n, _| {
                                    *os.lock_unpoisoned() = Some(n.clone());
                                    true
                                }
                            ));
                        }
                    }
                },
                |task| scheduled = Some(tokio::task::spawn_blocking(task)),
            );
            scheduled.unwrap().await.unwrap();
            let actual = visible.lock_unpoisoned().clone();
            if !actual.as_ref().is_some_and(|n| {
                n.body == if hidden { "New message" } else { "second" }
                    && n.target.is_none() == hidden
            }) {
                failures.push((order, hidden, actual.map(|n| n.body)));
            }
            assert!(room.posts(&session).await.is_empty());
            let stay = session.stay.lock_unpoisoned().clone();
            assert!(matches!(
                queue
                    .after_read(&room.reader, account, key, Some(first), stay.as_ref())
                    .await,
                ChannelRead::Keep
            ));
            assert!(matches!(
                queue
                    .after_read(&room.reader, account, key, Some(second), stay.as_ref())
                    .await,
                ChannelRead::Dismiss
            ));
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

#[tokio::test]
async fn notice_008_post_display_reads_keep_linear_work_and_release_previews() {
    let room = NoticeRoom::open().await;
    let key = AndroidNoticeChannel {
        room: room.room,
        channel: room.channel,
    };
    let run = |n: u8| {
        let session = room.session(Level::All);
        let stay = session.stay.lock_unpoisoned().clone().unwrap();
        let queue = AndroidNoticeQueue::default();
        let reported = Arc::new(Mutex::new(ReportedChannel::default()));
        stay.channels
            .lock_unpoisoned()
            .insert((room.reader_id, key), reported.clone());
        DELIVERY_COST.with(|cost| cost.set(Some(DeliveryCost::default())));
        let mut read = None;
        for i in (1..=n).step_by(2) {
            let mut items = Vec::new();
            for id in [i, i + 1] {
                let mut item = view("bob", "fresh", u64::from(id));
                item.position = android_position(id);
                items.push(PendingMessage::new(&item, id == i, true));
                reported
                    .lock_unpoisoned()
                    .pending
                    .insert(item.position.operation_id);
            }
            let post = WarmPost {
                generation: 0,
                stay: stay.clone(),
                content: WarmContent::Channel(ChannelBatch {
                    account: encode_id(room.reader_id.as_bytes()),
                    channel: key,
                    messages: items,
                    replacement: false,
                    reported: reported.clone(),
                    chat_locked: false,
                    app_locked: false,
                    hidden: false,
                }),
            };
            assert!(post.display_in(&session, &queue, &room.reader, |_| Some(read), |_, _| true));
            drop(post);
            read = Some(android_position(i));
            let ChannelRead::Replace(mut update) =
                queue.plan_read(room.reader_id, key, read, Some(&stay))
            else {
                panic!("missing partial-read update")
            };
            // No preview survives display. Feed the worker a fresh two-post page.
            assert_eq!(DELIVERY_COST.with(|cost| cost.get().unwrap().live), 0);
            let WarmContent::Channel(batch) = &mut update.content else {
                unreachable!()
            };
            batch.refresh(
                &room.rules(Level::All),
                room.reader_id,
                stay.since,
                read,
                [i, i + 1].into_iter().map(|id| {
                    let mut item = view("bob", "fresh", stay.since + u64::from(id));
                    item.position = android_position(id);
                    item
                }),
            );
            assert!(update.display_in(
                &session,
                &queue,
                &room.reader,
                |_| Some(read),
                |notice, tag| {
                    assert_eq!(notice.body, "fresh");
                    let mut payload = warm_payload(notice, tag);
                    payload["replacement"] = serde_json::Value::Bool(true);
                    let len = serde_json::to_vec(&payload).unwrap().len();
                    measure_delivery(|cost| cost.bytes += len);
                    true
                }
            ));
            assert_eq!(reported.lock_unpoisoned().operations.len(), 1);
        }
        queue.forget_displayed();
        DELIVERY_COST.with(|cost| cost.take().unwrap())
    };
    let a = run(64);
    let b = run(128);
    eprintln!("After-display work at 64 {a:?}, 128 {b:?}");
    assert_eq!((a.live, b.live), (0, 0));
    assert_eq!((a.peak, b.peak), (2, 2));
    assert!(b.visits <= 2 * a.visits + 1);
    assert_eq!(b.bytes, a.bytes * 2);
}

#[tokio::test]
async fn notice_008_dm_rejected_by_a_lock_is_retryable_without_a_second_message() {
    let room = NoticeRoom::open().await;
    let session = room.session(Level::All);
    let stay = session.stay.lock_unpoisoned().clone().unwrap();
    let policy = session.policy.lock_unpoisoned().clone().unwrap();
    let queue = AndroidNoticeQueue::default();
    let key = "dm:retry-008";
    let admitted = room.now;
    let work = (
        room.reader_id,
        hub_app::StateInvalidationScope::Conversation {
            peer_account_id: room.author_id,
        },
    );
    let make_post = |generation| WarmPost {
        stay: stay.clone(),
        generation,
        content: WarmContent::Rendered {
            notice: direct_notice(&policy, "retry-008", "private", false),
            policy: policy.clone(),
            tell: Some(PendingTell {
                key: key.into(),
                received: admitted,
                arrivals: vec![admitted],
                chat_locked: false,
            }),
        },
    };
    let post = make_post(0);
    queue.begin_privacy_change();
    room.reader.app_lock().unwrap();
    queue.end_privacy_change();
    assert!(!post.display_in(
        &session,
        &queue,
        &room.reader,
        |_| unreachable!(),
        |_, _| panic!("stale DM")
    ));
    stay.rejected(PendingRetry::Changed(work), false);
    assert!(
        admitted >= news_from(key, stay.since),
        "the unshown DM was marked told"
    );
    assert_eq!(
        stay.take_ready(),
        HashSet::from([PendingRetry::Changed(work)])
    );
    let retry = make_post(queue.generation().unwrap());
    assert!(retry.display_in(
        &session,
        &queue,
        &room.reader,
        |_| unreachable!(),
        |notice, _| {
            assert_eq!(notice, &locked_notice(&policy));
            true
        }
    ));
    assert!(!retry.display_in(
        &session,
        &queue,
        &room.reader,
        |_| unreachable!(),
        |_, _| panic!("duplicate DM")
    ));
}

#[tokio::test]
async fn notice_008_rejected_space_reopens_after_privacy_change_without_a_new_message() {
    let mut room = NoticeRoom::open().await;
    let session = room.session(Level::All);
    let stay = session.stay.lock_unpoisoned().clone().unwrap();
    let work = (
        room.reader_id,
        hub_app::StateInvalidationScope::SpaceChannel {
            room_id: room.room,
            channel_id: room.channel,
        },
    );
    room.admit("private", &[]).await;
    let queue = AndroidNoticeQueue::default();
    let post = room.hold_post(&session).await.unwrap();
    queue.begin_privacy_change();
    room.lock_chat(true).await;
    assert!(!post.display_in(
        &session,
        &queue,
        &room.reader,
        |_| Some(None),
        |_, _| panic!("stale preview")
    ));
    drop(post);
    stay.rejected(PendingRetry::Changed(work), true);
    stay.rejected(PendingRetry::Changed(work), true);
    assert!(stay.take_ready().is_empty());
    queue.end_privacy_change();
    stay.retry_on_change();
    assert_eq!(
        stay.take_ready(),
        HashSet::from([PendingRetry::Changed(work)])
    );
    assert!(stay.take_ready().is_empty());
    let mut retry = room.hold_post(&session).await.unwrap();
    retry.generation = queue.generation().unwrap();
    assert!(retry.display_in(
        &session,
        &queue,
        &room.reader,
        |_| Some(None),
        |n, _| {
            assert_eq!(n.body, "New message");
            assert_eq!(n.target, None);
            true
        }
    ));
    drop(retry);
    assert!(room.posts(&session).await.is_empty());
}

#[test]
fn notice_008_recovery_does_not_block_privacy_cleanup() {
    let queue = AndroidNoticeQueue::default();
    let mut cleared = false;
    queue.privacy_clear(|| cleared = true);
    assert!(cleared);
}

struct NoticeRoom {
    reader: Arc<DesktopState>,
    author: DesktopState,
    reader_id: AccountId,
    author_id: AccountId,
    room: RoomId,
    channel: RoomChannelId,
    now: u64,
    _reader_dir: tempfile::TempDir,
    _author_dir: tempfile::TempDir,
}

impl NoticeRoom {
    async fn open() -> Self {
        async fn account() -> (DesktopState, tempfile::TempDir) {
            let dir = tempfile::tempdir().unwrap();
            let desktop = DesktopState::open(Some(dir.path())).unwrap();
            desktop
                .create_account_with_password(Some("TEST-notice-room".into()))
                .await
                .unwrap();
            (desktop, dir)
        }
        let (reader, _reader_dir) = account().await;
        let (author, _author_dir) = account().await;
        let reader_device = reader
            .app()
            .unlock_local_device_platform_user()
            .await
            .unwrap();
        let author_device = author
            .app()
            .unlock_local_device_platform_user()
            .await
            .unwrap();
        let reader_id = reader_device.identity().account_id();
        let author_id = author_device.identity().account_id();
        let signer = author_device.signing_device();
        let read = reader.app().scoped_rooms();
        let write = author.app().scoped_rooms();
        let now = hub_core::time::unix_now_ms().unwrap();
        let room = write
            .create_space(signer, "TEST Space", now)
            .unwrap()
            .room_id;
        read.register_account_authority(write.local_account_authority(room).unwrap());
        write.register_account_authority(read.local_account_authority(room).unwrap());
        let channel = write
            .create_channel(signer, room, "general", now + 10)
            .unwrap();
        let ticket = write.invite(signer, room, reader_id, now + 20).unwrap();
        copy_notice_room(&author, &reader, room);
        let request = read
            .request_join(reader_device.signing_device(), &ticket, now + 30)
            .unwrap();
        let acceptance = read
            .accept_join(reader_device.signing_device(), &ticket, request, now + 40)
            .unwrap();
        let membership_operation_id = acceptance.unsigned.operation_id;
        let report = write
            .import_operations(room, vec![acceptance], Vec::new())
            .unwrap();
        assert!(
            report.admitted.contains(&membership_operation_id),
            "{report:?}"
        );
        write
            .grant_channel_access(
                signer,
                room,
                channel,
                RoomChannelAccessGrantee::Member {
                    account_id: reader_id,
                    membership_operation_id,
                },
                RoomChannelAccessMode::READ_WRITE,
                now + 50,
            )
            .unwrap();
        write
            .ensure_writer_lane(signer, room, channel, now + 60)
            .unwrap();
        copy_notice_room(&author, &reader, room);
        drop(reader_device);
        drop(author_device);
        Self {
            reader: Arc::new(reader),
            author,
            reader_id,
            author_id,
            room,
            channel,
            now: now + 100,
            _reader_dir,
            _author_dir,
        }
    }

    async fn author(&mut self, text: &str, references: &[TextRef]) -> RoomScopedReadMarkerPosition {
        let device = self
            .author
            .app()
            .unlock_local_device_platform_user()
            .await
            .unwrap();
        self.now += 1;
        let sent = self
            .author
            .app()
            .scoped_rooms()
            .send_text_with_refs(
                device.signing_device(),
                self.room,
                self.channel,
                text,
                references,
                self.now,
                None,
            )
            .unwrap();
        RoomScopedReadMarkerPosition::new(self.now, sent.operation_id)
    }

    async fn admit(&mut self, text: &str, references: &[TextRef]) -> RoomScopedReadMarkerPosition {
        let position = self.author(text, references).await;
        copy_notice_room(&self.author, &self.reader, self.room);
        position
    }

    fn rules(&self, level: Level) -> Policy {
        let mut rules = policy();
        rules.account_id = encode_id(self.reader_id.as_bytes());
        rules.levels = HashMap::from([(encode_id(self.room.as_bytes()), level)]);
        rules.own_names = vec!["Ada".into()];
        rules
    }

    fn session(&self, level: Level) -> Arc<BackgroundNoticeSession> {
        Arc::new(BackgroundNoticeSession {
            policy: Mutex::new(Some(Arc::new(self.rules(level)))),
            stay: Mutex::new(Some(BackgroundStay::new(self.now.saturating_sub(1_000)))),
            before_dispatch: Mutex::new(None),
            after_lock_sample: Mutex::new(None),
            after_reconcile: Mutex::new(None),
            before_handoff: Mutex::new(None),
            receipt_at: None,
        })
    }

    async fn posts(&self, session: &BackgroundNoticeSession) -> Vec<Notice> {
        self.hold_post(session)
            .await
            .and_then(|held| self.release_post(session, held, None))
            .into_iter()
            .collect()
    }

    async fn lock_chat(&self, hidden: bool) {
        lock_notice_room(&self.reader, self.room, hidden).await;
    }

    async fn assign_role(&mut self, name: &str) -> RoomOperationId {
        let device = self
            .author
            .app()
            .unlock_local_device_platform_user()
            .await
            .unwrap();
        let roles = self.author.app().scoped_rooms();
        self.now += 1;
        let role = roles
            .define_role(
                device.signing_device(),
                self.room,
                name,
                RoomPermissions::NONE,
                hub_app::ScopedRoleLook::default(),
                self.now,
            )
            .unwrap();
        self.now += 1;
        roles
            .assign_role(
                device.signing_device(),
                self.room,
                role,
                self.reader_id,
                self.now,
            )
            .unwrap();
        copy_notice_room(&self.author, &self.reader, self.room);
        role
    }

    async fn seed_notice_roles(&mut self, count: usize) -> RoomOperationId {
        let mut foreign = None;
        let device = self
            .author
            .app()
            .unlock_local_device_platform_user()
            .await
            .unwrap();
        let roles = self.author.app().scoped_rooms();
        for index in 0..count {
            self.now += 1;
            let name = if index == 0 {
                "Ada".to_owned()
            } else {
                format!("Test role {index}")
            };
            let role = roles
                .define_role(
                    device.signing_device(),
                    self.room,
                    &name,
                    RoomPermissions::NONE,
                    hub_app::ScopedRoleLook::default(),
                    self.now,
                )
                .unwrap();
            if index == 1 {
                foreign = Some(role);
                self.now += 1;
                roles
                    .assign_role(
                        device.signing_device(),
                        self.room,
                        role,
                        self.author_id,
                        self.now,
                    )
                    .unwrap();
            }
            if index == 0 {
                self.now += 1;
                roles
                    .assign_role(
                        device.signing_device(),
                        self.room,
                        role,
                        self.reader_id,
                        self.now,
                    )
                    .unwrap();
            }
        }
        copy_notice_room(&self.author, &self.reader, self.room);
        foreign.unwrap()
    }
}

async fn lock_notice_room(reader: &DesktopState, room: RoomId, hidden: bool) {
    let gate = || ChatLockGate {
        password: Some("TEST-notice-room".into()),
        use_password: true,
        reason: "TEST lock a Space".into(),
    };
    reader.chat_lock_open(gate()).await.unwrap();
    reader
        .chat_lock_set(
            &format!("group:{}", encode_id(room.as_bytes())),
            true,
            gate(),
        )
        .await
        .unwrap();
    if hidden {
        reader.chat_lock_set_code(Some("TEST-code")).await.unwrap();
        reader.chat_lock_set_entry_hidden(true).await.unwrap();
    }
    assert!(reader.chat_lock_close());
}

fn copy_notice_room(source: &DesktopState, destination: &DesktopState, room: RoomId) {
    copy_notice_room_delaying_body(source, destination, room, None);
}

fn copy_notice_room_delaying_body(
    source: &DesktopState,
    destination: &DesktopState,
    room: RoomId,
    delayed: Option<RoomOperationId>,
) {
    let store = source.app().store();
    let mut scopes = store.room_scoped_known_scopes(room).unwrap();
    scopes.sort_by_key(|scope| match scope.kind {
        RoomScopeKind::SPACE_GOVERNANCE => 0,
        RoomScopeKind::CHANNEL_AUTHORITY => 1,
        _ => 2,
    });
    for scope in scopes {
        let id = derive_room_scope_id(&scope).unwrap();
        let (frontier, _) = build_room_scope_frontier(id, &[]).unwrap();
        let generation = derive_room_scope_generation_id(&RoomScopeGenerationIdBody {
            version: WireVersion::new(),
            scope_id: id,
            frontier_commitment: derive_room_scope_frontier_commitment(&frontier).unwrap(),
        })
        .unwrap();
        let operations = store
            .room_scoped_admission_operations(id, generation, 512)
            .unwrap();
        let objects = operations
            .iter()
            .filter_map(|operation| {
                let publication =
                    hub_core::channel_publication::decode_scoped_channel_publication(operation)
                        .ok()?;
                let digest = hub_core::channel_object::derive_channel_object_commitment_digest(
                    &publication.commitment,
                )
                .unwrap();
                if delayed == Some(operation.unsigned.operation_id) {
                    return None;
                }
                store.room_scoped_object(digest).unwrap()
            })
            .collect();
        let report = destination
            .app()
            .scoped_rooms()
            .import_operations(room, operations, objects)
            .unwrap();
        assert!(report.rejected.is_empty(), "{report:?}");
    }
}

fn adopt_notice_read(
    reader: &DesktopState,
    account: AccountId,
    room: RoomId,
    channel: RoomChannelId,
    position: RoomScopedReadMarkerPosition,
) {
    let store = reader.app().store();
    let evidence = store.room_scoped_read_hint_evidence(account).unwrap();
    let reads = store
        .adopt_room_scoped_read_markers_if_evidence_current(
            account,
            room,
            &[(channel, position)],
            evidence,
        )
        .unwrap()
        .unwrap();
    assert!(reads[0].moved);
}

#[test]
fn notice_004_reported_positions_retire_in_marker_order() {
    let positions: Vec<_> = (1..=128)
        .map(|id| {
            let mut operation = [0; 32];
            operation[31] = id;
            RoomScopedReadMarkerPosition::new(
                u64::from(id / 64),
                RoomOperationId::from_bytes(operation),
            )
        })
        .collect();
    let mut reported = ReportedChannel::default();
    // Arrival order is independent of the read marker's order.
    for position in positions.iter().rev().copied() {
        reported.record(position);
        reported.record(position);
    }
    for (read, marker) in positions.iter().enumerate() {
        reported.reconcile(*marker);
        assert!(!reported.operations.contains(&marker.operation_id));
        assert_eq!(reported.operations.len(), positions.len() - read - 1);
    }
    assert!(reported.by_position.is_empty());
}

#[tokio::test]
async fn notice_004_real_delivery_and_commit_time_read() {
    let mut room = NoticeRoom::open().await;
    let session = room.session(Level::All);
    let seen = room.author("seen before admission", &[]).await;
    adopt_notice_read(&room.reader, room.reader_id, room.room, room.channel, seen);
    copy_notice_room(&room.author, &room.reader, room.room);
    assert!(room.posts(&session).await.is_empty());

    room.admit("unread", &[]).await;
    let posts = room.posts(&session).await;
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0].body, "unread");
    assert!(room.posts(&session).await.is_empty());

    let racing = room.admit("read while dispatch waits", &[]).await;
    let reader = Arc::clone(&room.reader);
    let (account, room_id, channel) = (room.reader_id, room.room, room.channel);
    *session.before_dispatch.lock_unpoisoned() = Some(Box::new(move || {
        adopt_notice_read(&reader, account, room_id, channel, racing);
    }));
    assert!(room.posts(&session).await.is_empty());

    let read_during_dispatch = room.admit("read alongside the next post", &[]).await;
    room.admit("still unread", &[]).await;
    let reader = Arc::clone(&room.reader);
    *session.before_dispatch.lock_unpoisoned() = Some(Box::new(move || {
        adopt_notice_read(&reader, account, room_id, channel, read_during_dispatch);
    }));
    let posts = room.posts(&session).await;
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0].body, "still unread");
}

#[tokio::test]
async fn notice_004_marker_error_leaves_delivery_retryable() {
    let mut room = NoticeRoom::open().await;
    let session = room.session(Level::All);
    room.admit("retry me", &[]).await;
    let room_id = room.room;
    *session.before_dispatch.lock_unpoisoned() = Some(Box::new(move || {
        DesktopState::fail_next_notice_marker_read_for_test(room_id);
    }));
    let failed = room.posts(&session).await;
    let recovered = room.posts(&session).await;
    assert!(failed.is_empty(), "an unknown marker posted {failed:?}");
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].body, "retry me");
    assert!(room.posts(&session).await.is_empty());
}

#[tokio::test]
async fn notice_004_equal_receipts_keep_distinct_operations() {
    let mut room = NoticeRoom::open().await;
    let mut session = room.session(Level::All);
    Arc::get_mut(&mut session).unwrap().receipt_at = Some(room.now);
    room.author("first", &[]).await;
    let delayed = room
        .author("body arrived later at the same receipt time", &[])
        .await;
    copy_notice_room_delaying_body(
        &room.author,
        &room.reader,
        room.room,
        Some(delayed.operation_id),
    );
    let pending = room
        .reader
        .scoped_channel_messages(
            encode_id(room.room.as_bytes()),
            encode_id(room.channel.as_bytes()),
            None,
            PAGE_MESSAGES,
        )
        .await
        .unwrap();
    let pending = serde_json::to_value(pending).unwrap();
    assert!(
        pending["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|message| {
                message["createOperationId"] == encode_id(delayed.operation_id.as_bytes())
                    && message["content"]["kind"] == "contentPending"
            })
    );
    let first = room.posts(&session).await;
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].body, "first");
    // A split import carries the signed publication again with its object.
    copy_notice_room(&room.author, &room.reader, room.room);
    let second = room.posts(&session).await;
    assert_eq!(second.len(), 1);
    assert!(
        second[0]
            .body
            .ends_with("body arrived later at the same receipt time")
    );
    assert!(room.posts(&session).await.is_empty());
}

#[cfg(feature = "gui")]
#[tokio::test]
async fn notice_004_policy_retry_keeps_eligible_page_and_latest_mute_wins() {
    let mut room = NoticeRoom::open().await;
    let session = room.session(Level::All);
    room.admit("first", &[]).await;
    let install = |policy: Policy| {
        let ipc = Arc::clone(&session);
        let reader = Arc::clone(&room.reader);
        *session.before_dispatch.lock_unpoisoned() = Some(Box::new(move || {
            apply_background_notify_policy(&ipc, &reader, Some(policy), |_, _| Ok(())).unwrap();
        }));
    };
    install(room.rules(Level::All));
    assert_eq!(room.posts(&session).await.len(), 1);
    room.admit("muted while opening", &[]).await;
    let mut muted = room.rules(Level::All);
    muted.muted_spaces = HashSet::from([encode_id(room.room.as_bytes())]);
    let ipc = Arc::clone(&session);
    let reader = Arc::clone(&room.reader);
    *session.before_dispatch.lock_unpoisoned() = Some(Box::new(move || {
        apply_background_notify_policy(&ipc, &reader, Some(muted), |_, _| Ok(())).unwrap();
    }));
    assert!(room.posts(&session).await.is_empty());
}

#[tokio::test]
async fn notice_004_summary_follows_partial_and_full_reads() {
    for locked in [false, true] {
        let mut room = NoticeRoom::open().await;
        let session = room.session(Level::All);
        if locked {
            room.lock_chat(true).await;
        }
        let first = room.admit("first", &[]).await;
        room.posts(&session).await;
        room.admit("second", &[]).await;
        room.posts(&session).await;
        adopt_notice_read(&room.reader, room.reader_id, room.room, room.channel, first);
        assert!(room.posts(&session).await.is_empty());
        let third = room.admit("third", &[]).await;
        let partial = room.posts(&session).await;
        assert_eq!(partial.len(), 1);
        assert_eq!(
            partial[0].body,
            if locked {
                "2 new messages"
            } else {
                "2 new messages - third"
            }
        );
        adopt_notice_read(&room.reader, room.reader_id, room.room, room.channel, third);
        assert!(room.posts(&session).await.is_empty());
        room.admit("fourth", &[]).await;
        let full = room.posts(&session).await;
        assert_eq!(full.len(), 1);
        assert_eq!(full[0].body, if locked { "New message" } else { "fourth" });
    }
}

#[tokio::test]
async fn notice_004_locked_plural_is_rendered_once() {
    for hidden in [false, true] {
        let mut room = NoticeRoom::open().await;
        let session = room.session(Level::All);
        room.lock_chat(hidden).await;
        room.admit("secret first", &[]).await;
        room.admit("secret second", &[]).await;
        let posts = room.posts(&session).await;
        assert_eq!(posts.len(), 1);
        assert_eq!(posts[0].body, "2 new messages");
        assert_eq!(posts[0].target.is_none(), hidden);
    }
}

#[tokio::test]
async fn notice_004_typed_members_win_over_display_names() {
    for locked in [false, true] {
        let mut room = NoticeRoom::open().await;
        let session = room.session(Level::Mentions);
        if locked {
            room.lock_chat(false).await;
        }
        room.admit(
            "@Ada",
            &[TextRef {
                start: 0,
                end: 4,
                target: TextRefTarget::Member(room.author_id),
            }],
        )
        .await;
        assert!(room.posts(&session).await.is_empty());
        let own = room
            .admit(
                "@OldName",
                &[TextRef {
                    start: 0,
                    end: 8,
                    target: TextRefTarget::Member(room.reader_id),
                }],
            )
            .await;
        let posts = room.posts(&session).await;
        assert_eq!(posts.len(), 1, "renamed member at {own:?}");
        if locked {
            assert_eq!(posts[0].body, "New message");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn notice_005_lock_changes_after_the_first_sample_hide_content_and_target() {
    let mut room = NoticeRoom::open().await;
    let session = room.session(Level::All);
    room.admit("private preview", &[]).await;
    let reader = Arc::clone(&room.reader);
    let room_id = room.room;
    *session.after_lock_sample.lock_unpoisoned() = Some(Box::new(move || {
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(lock_notice_room(&reader, room_id, true));
        });
    }));
    let posts = room.posts(&session).await;
    assert!(
        room.reader
            .chat_lock_is_locked(ChatLockTarget::room(room.room))
    );
    assert!(room.reader.chat_lock_entry_hidden());
    assert_eq!(posts.len(), 1);
    assert!(
        posts
            .iter()
            .all(|notice| notice.body == "New message" && notice.target.is_none()),
        "{posts:?}"
    );
}

#[tokio::test]
async fn notice_005_second_read_during_reconciliation_retires_the_subject() {
    let mut room = NoticeRoom::open().await;
    let session = room.session(Level::All);
    let first = room.admit("first", &[]).await;
    assert_eq!(room.posts(&session).await.len(), 1);
    let second = room.admit("read during reconciliation", &[]).await;
    let (reader, account, room_id, channel) = (
        Arc::clone(&room.reader),
        room.reader_id,
        room.room,
        room.channel,
    );
    adopt_notice_read(&reader, account, room_id, channel, first);
    *session.after_reconcile.lock_unpoisoned() = Some(Box::new(move || {
        adopt_notice_read(&reader, account, room_id, channel, second);
    }));
    assert!(room.posts(&session).await.is_empty());
    room.admit("next unread", &[]).await;
    let posts = room.posts(&session).await;
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0].body, "next unread");
}

#[tokio::test]
async fn notice_005_dismissal_overtakes_a_pending_handoff() {
    let mut room = NoticeRoom::open().await;
    let session = room.session(Level::All);
    let seen = room.admit("pending preview", &[]).await;
    let (reader, account, room_id, channel) = (
        Arc::clone(&room.reader),
        room.reader_id,
        room.room,
        room.channel,
    );
    let dismissed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let dismiss = Arc::clone(&dismissed);
    *session.before_handoff.lock_unpoisoned() = Some(Box::new(move || {
        adopt_notice_read(&reader, account, room_id, channel, seen);
        dismiss.store(true, Ordering::Release);
    }));
    let posts = room.posts(&session).await;
    assert!(dismissed.load(Ordering::Acquire));
    assert!(posts.is_empty(), "{posts:?}");
    assert!(room.posts(&session).await.is_empty());
}

#[tokio::test]
async fn notice_006_reported_pages_do_not_resolve_roles_at_64_and_128() {
    let mut visits = Vec::new();
    for size in [64, 128] {
        let mut room = NoticeRoom::open().await;
        let foreign = room.seed_notice_roles(size).await;
        let reader = Arc::clone(&room.reader);
        let take_visits = || reader.app().scoped_rooms().take_role_projection_work();
        let session = room.session(Level::Mentions);
        let mut rules = room.rules(Level::Mentions);
        rules.own_names.clear();
        *session.policy.lock_unpoisoned() = Some(Arc::new(rules));
        room.admit("@Ada", &[]).await;
        take_visits();
        assert_eq!(room.posts(&session).await.len(), 1);
        let fresh = take_visits();
        assert!(room.posts(&session).await.is_empty());
        let replay = take_visits();
        let referenced = TextRef {
            start: 0,
            end: 4,
            target: TextRefTarget::Member(room.author_id),
        };
        room.admit("@Ada and @Ada", &[referenced]).await;
        take_visits();
        assert_eq!(room.posts(&session).await.len(), 1);
        let mixed = take_visits();
        assert!(room.posts(&session).await.is_empty());
        let mixed_replay = take_visits();
        room.admit(
            "@Test role 1",
            &[TextRef {
                start: 0,
                end: 12,
                target: TextRefTarget::Role(foreign),
            }],
        )
        .await;
        take_visits();
        assert!(room.posts(&session).await.is_empty());
        let unmatched = take_visits();
        assert!(room.posts(&session).await.is_empty());
        let unmatched_replay = take_visits();
        visits.push((
            size,
            [
                fresh,
                replay,
                mixed,
                mixed_replay,
                unmatched,
                unmatched_replay,
            ],
        ));
    }
    eprintln!(
        "Role work (catalog visits, assigned lookups, peak names) by size, plain post, plain replay, mixed post, mixed replay, unmatched, unmatched replay: {visits:?}"
    );
    assert!(
        visits.iter().all(|(_, counts)| *counts == [(0, 1, 1); 6]),
        "{visits:?}"
    );
}

#[tokio::test]
async fn notice_005_typed_roles_use_assignment_and_plain_roles_skip_references() {
    for locked in [false, true] {
        let mut room = NoticeRoom::open().await;
        room.assign_role("Ada").await;
        let short_role = room.assign_role("X").await;
        let session = room.session(Level::Mentions);
        if locked {
            room.lock_chat(false).await;
        }
        let other_member = TextRef {
            start: 0,
            end: 4,
            target: TextRefTarget::Member(room.author_id),
        };
        room.admit("@Ada", &[other_member]).await;
        let foreign = room.posts(&session).await;
        room.admit(
            "@X",
            &[TextRef {
                start: 0,
                end: 2,
                target: TextRefTarget::Role(short_role),
            }],
        )
        .await;
        let role = room.posts(&session).await;
        let mut rules = room.rules(Level::Mentions);
        rules.own_names.clear();
        *session.policy.lock_unpoisoned() = Some(Arc::new(rules));
        room.admit("@Ada and @Ada", &[other_member]).await;
        let plain = room.posts(&session).await;
        assert_eq!((foreign.len(), role.len(), plain.len()), (0, 1, 1));
        if locked {
            assert_eq!(role[0].body, "New message");
            assert_eq!(plain[0].body, "2 new messages");
        }
    }
}

#[test]
fn notice_005_held_message_does_not_notify_for_roles() {
    let held = ChannelNoticeView {
        role_eligible: false,
        role_mention: true,
        ..view("bob", "@Ada", 100)
    };
    assert!(!held.mentions(&[]));
}

#[test]
fn notice_005_wake_mute_visits_scale_linearly() {
    fn visits(size: usize) -> usize {
        let mut rules = policy();
        rules.levels = HashMap::from([("mentions".into(), Level::Mentions)]);
        rules.spaces = HashMap::from([
            (
                "mentions".into(),
                SpaceFacts {
                    group: false,
                    name: "Mentions".into(),
                    channels: (0..size)
                        .map(|index| (format!("c{index:03}"), "channel".into()))
                        .collect(),
                },
            ),
            (
                "group".into(),
                SpaceFacts {
                    group: true,
                    name: "Group".into(),
                    channels: HashMap::from([
                        ("quiet".into(), "Quiet".into()),
                        ("all".into(), "All".into()),
                    ]),
                },
            ),
        ]);
        rules.muted_channels = (0..size)
            .map(|index| format!("unrelated/c{index:03}"))
            .collect();
        rules.muted_channels.insert("group/quiet".into());
        MUTE_SELECTOR_VISITS.with(|visits| visits.set(Some(0)));
        let mut interests = wake_interests(&rules);
        interests.channels.sort();
        let examined = MUTE_SELECTOR_VISITS.with(|visits| visits.replace(None).unwrap());
        let mut expected = vec![
            ("group".into(), "all".into(), true),
            ("group".into(), "quiet".into(), false),
        ];
        expected.extend((0..size).map(|index| ("unrelated".into(), format!("c{index:03}"), false)));
        assert_eq!(interests.channels, expected);
        assert!(interests.all_spaces.is_empty());
        examined
    }
    let small = visits(64);
    let large = visits(128);
    assert!(
        large <= 2 * small && large <= 2 * 129,
        "{small} visits at 64, {large} at 128"
    );
}

#[cfg(feature = "gui")]
#[tokio::test]
async fn notice_004_native_publication_error_keeps_local_generation() {
    let mut room = NoticeRoom::open().await;
    let session = room.session(Level::All);
    let space = encode_id(room.room.as_bytes());
    let channel = encode_id(room.channel.as_bytes());
    let mut rules = room.rules(Level::All);
    let mut attempts = 0;
    assert_eq!(channel_level(&rules, &space, &channel), Some(Level::All));
    rules.muted_channels.insert(format!("{space}/{channel}"));
    let error = apply_background_notify_policy(
        &session,
        &room.reader,
        Some(rules.clone()),
        |mut interests, allowed| {
            attempts += 1;
            interests.all_spaces.push("invalid scope".into());
            room.reader.sibling_wake_interests(interests, allowed)
        },
    );
    assert_eq!(error, Err("background_policy_publication_failed".into()));
    let installed = session.policy.lock_unpoisoned().clone().unwrap();
    assert_eq!(channel_level(&installed, &space, &channel), None);
    room.admit("muted despite publication error", &[]).await;
    assert!(room.posts(&session).await.is_empty());
    let retry = apply_background_notify_policy(
        &session,
        &room.reader,
        Some(rules),
        |interests, allowed| {
            attempts += 1;
            room.reader.sibling_wake_interests(interests, allowed)
        },
    );
    assert_eq!(retry, Ok(()));
    assert_eq!(attempts, 2);
    assert!(Arc::ptr_eq(
        &installed,
        session.policy.lock_unpoisoned().as_ref().unwrap()
    ));
}

fn copy() -> NoticeCopy {
    NoticeCopy {
        new_message: "New message".into(),
        new_mention: "New mention".into(),
        new_messages: "{count} new messages".into(),
        summary_body: "{count} new messages - {text}".into(),
        channel_title: "{space} › #{channel}".into(),
        channel_only_title: "#{channel}".into(),
        channel_body: "{sender}: {text}".into(),
        mention_body: "{sender} mentioned you: {text}".into(),
        call_title: "{name} is calling".into(),
        call_title_hidden: "Incoming call".into(),
        call_video_title: "{name} is video calling".into(),
        call_video_title_hidden: "Incoming video call".into(),
        call_body: "Tap to answer".into(),
        locked_title: "Yappers".into(),
        locked_body: "You have new activity.".into(),
        transfer_channel: "File transfers".into(),
        transfer_title: "Transferring files".into(),
        transfer_body: "{count} transfers in progress".into(),
        notice_one: "New message".into(),
        notice_many: "{count} new messages".into(),
        yapp_title: "Yapp · {app} · {chat}".into(),
        yapp_hidden_body: "Reminder".into(),
        yapp_missed_title: "Missed Yapp reminders".into(),
        yapp_missed_body: "{count} reminders from {apps}".into(),
    }
}

fn policy() -> Policy {
    let mut channels = HashMap::new();
    channels.insert("c1".to_owned(), "general".to_owned());
    let mut spaces = HashMap::new();
    spaces.insert(
        "s1".to_owned(),
        SpaceFacts {
            name: "Atlas".into(),
            group: false,
            channels,
        },
    );
    spaces.insert(
        "g1".to_owned(),
        SpaceFacts {
            name: "Family".into(),
            group: true,
            channels: HashMap::new(),
        },
    );
    let mut contacts = HashMap::new();
    contacts.insert("p1".to_owned(), "Ayşe".to_owned());
    Policy {
        account_id: "me".into(),
        enabled: true,
        show_content: true,
        do_not_disturb: false,
        events_enabled: [
            "directMessage",
            "channelMessage",
            "mention",
            "reply",
            "roleMention",
            "spaceInvite",
        ]
        .into_iter()
        .map(|kind| (kind.to_owned(), true))
        .collect(),
        muted_spaces: HashSet::new(),
        muted_channels: HashSet::new(),
        muted_chats: HashSet::new(),
        muted_until: HashMap::new(),
        levels: HashMap::from([("s1".to_owned(), Level::All)]),
        own_names: vec!["Caner".into()],
        contacts,
        spaces,
        copy: copy(),
    }
}

#[test]
fn templates_take_each_value_once_and_never_read_a_value_as_a_template() {
    assert_eq!(
        render("{sender}: {text}", &[("sender", "{text}"), ("text", "hi")]),
        "{text}: hi"
    );
    assert_eq!(render("{unknown} {", &[("text", "x")]), "{unknown} {");
    assert_eq!(render("plain", &[]), "plain");
}

#[test]
fn the_transfer_notice_uses_the_catalog_wording_and_the_running_count() {
    let notice = transfer_notice_for(&policy(), 3);
    assert_eq!(notice.channel, "File transfers");
    assert_eq!(notice.title, "Transferring files");
    assert_eq!(notice.body, "3 transfers in progress");
}

#[test]
fn a_long_text_is_folded_to_one_line_and_cut_with_an_ellipsis() {
    assert_eq!(excerpt("a\n  b\tc"), "a b c");
    let cut = excerpt(&"x".repeat(MAX_NOTICE_BODY + 10));
    assert_eq!(cut.chars().count(), MAX_NOTICE_BODY);
    assert!(cut.ends_with('\u{2026}'));
}

#[test]
fn a_mention_is_the_whole_name_after_an_at_sign_in_any_case_and_accent() {
    assert!(mentions_name("hey @caner look", "Caner"));
    assert!(mentions_name("@CANER'e bak", "Caner"));
    assert!(mentions_name("@cagri", "Çağrı"));
    assert!(!mentions_name("mail@caner.test", "Caner"));
    assert!(!mentions_name("@Canerlar", "Caner"));
    assert!(!mentions_name("@a", "a"));
    assert!(mentions_any("ping @Ayşe", &["Bob".into(), "ayse".into()]));
}

#[test]
fn dnd_mutes_and_levels_decide_what_a_channel_can_say() {
    let mut rules = policy();
    assert_eq!(channel_level(&rules, "s1", "c1"), Some(Level::All));
    // A Space the webview did not name a level for notifies of mentions; a group of everything.
    assert_eq!(channel_level(&rules, "s2", "c1"), Some(Level::Mentions));
    assert_eq!(channel_level(&rules, "g1", "t1"), Some(Level::All));
    assert!(level_admits(Level::Mentions, true));
    assert!(!level_admits(Level::Mentions, false));
    rules.muted_channels = HashSet::from(["s1/c1".into()]);
    assert_eq!(channel_level(&rules, "s1", "c1"), None);
    assert_eq!(channel_level(&rules, "s1", "c2"), Some(Level::All));
    rules.muted_chats = HashSet::from(["group:g1".into()]);
    assert_eq!(channel_level(&rules, "g1", "t1"), None);
    rules.levels.insert("s3".into(), Level::Nothing);
    assert_eq!(channel_level(&rules, "s3", "c1"), None);
    rules.do_not_disturb = true;
    assert_eq!(channel_level(&rules, "s1", "c2"), None);
}

#[test]
fn a_dm_notifies_only_from_an_unmuted_chat_with_notifications_on() {
    let mut rules = policy();
    assert!(direct_open(&rules, "p1"));
    // D4-05: a friend accepted on a sibling while the webview was paused is not in its snapshot
    // yet; native admission already vouches for the sender, and the notice names the app.
    assert!(direct_open(&rules, "p2"));
    let unnamed = direct_notice(&rules, "p2", "hello", false);
    assert_eq!(
        (unnamed.title.as_str(), unnamed.body.as_str()),
        ("Yappers", "hello")
    );
    assert_eq!(
        call_notice(&rules, "p2", false, false).title,
        "Incoming call"
    );
    rules.muted_chats = HashSet::from(["dm:p1".into()]);
    assert!(!direct_open(&rules, "p1"));
    rules.muted_chats.clear();
    rules.enabled = false;
    assert!(!direct_open(&rules, "p1"));
}

#[test]
fn notices_say_what_the_webview_would_and_nothing_while_locked() {
    let rules = policy();
    let dm = direct_notice(&rules, "p1", "hello\nthere", false);
    assert_eq!(
        (dm.title.as_str(), dm.body.as_str()),
        ("Ayşe", "hello there")
    );
    assert!(dm.target.unwrap().contains("\"peerAccountId\":\"p1\""));
    let locked = direct_notice(&rules, "p1", "secret", true);
    assert_eq!(locked.body, "You have new activity.");
    assert_eq!(locked.target, None);

    let message = ChannelMessage {
        sender: Some("Ayşe"),
        text: "hi @Caner",
        mention: true,
    };
    let notice = channel_notice(&rules, "s1", "c1", &message, false);
    assert_eq!(notice.title, "Atlas › #general");
    assert_eq!(notice.body, "Ayşe mentioned you: hi @Caner");
    let unnamed = channel_notice(&rules, "s9", "c9", &message, false);
    assert_eq!(unnamed.title, "Yappers");
    assert_eq!(
        channel_notice(&rules, "s1", "c9", &message, false).title,
        "Atlas"
    );

    let mut hidden = policy();
    hidden.show_content = false;
    assert_eq!(direct_notice(&hidden, "p1", "x", false).body, "New message");
    assert_eq!(
        channel_notice(&hidden, "s1", "c1", &message, false).body,
        "New mention"
    );
    assert_eq!(
        call_notice(&hidden, "p1", false, false).title,
        "Incoming call"
    );
    assert_eq!(
        call_notice(&rules, "p1", false, false).title,
        "Ayşe is calling"
    );
    assert_eq!(call_notice(&rules, "p1", true, false).target, None);
}

#[test]
fn a_message_is_told_once_and_never_one_from_before_the_background() {
    assert!(!first_tell("t:a", 90, 100));
    assert!(first_tell("t:a", 110, 100));
    assert!(!first_tell("t:a", 110, 100));
    assert!(first_tell("t:a", 120, 100));
    assert!(first_tell("t:b", 120, 100));
}

/// D4-04: a mentions-only channel told of mention M1; ordinary M2 after it, while M1 is still on
/// the newest page, is no new subject, and a later mention M3 is.
#[test]
fn a_told_mention_is_never_told_again_when_later_traffic_arrives() {
    let names = vec!["Ada".to_owned()];
    let key = "s1/c-mentions";
    let first = [view("bob", "hi @Ada", 200)];
    let from = news_from(key, 100);
    let (newest, subject, mention, _) = test_subject(&first, "me", from, &names, None).unwrap();
    assert_eq!((subject.text, mention), ("hi @Ada", true));
    assert!(first_tell(key, newest, 100));

    let second = [view("carl", "lunch?", 300), view("bob", "hi @Ada", 200)];
    let from = news_from(key, 100);
    assert_eq!(from, 201);
    let (newest, subject, mention, _) = test_subject(&second, "me", from, &names, None).unwrap();
    assert_eq!((newest, subject.text, mention), (300, "lunch?", false));
    assert!(!level_admits(Level::Mentions, mention));

    let third = [
        view("dan", "@Ada see this", 400),
        view("carl", "lunch?", 300),
        view("bob", "hi @Ada", 200),
    ];
    let (newest, subject, mention, _) =
        test_subject(&third, "me", news_from(key, 100), &names, None).unwrap();
    assert_eq!(
        (newest, subject.text, mention),
        (400, "@Ada see this", true)
    );
}

#[test]
fn a_policy_past_its_bounds_is_refused() {
    let mut rules = policy();
    assert!(rules.bounded());
    rules.own_names = vec![String::new(); MAX_POLICY_ENTRIES + 1];
    assert!(!rules.bounded());
}

fn test_author(name: &str) -> AccountId {
    let mut id = [0; 32];
    id[..name.len()].copy_from_slice(name.as_bytes());
    AccountId::from_bytes(id)
}

fn view<'a>(author: &str, text: &'a str, at: u64) -> ChannelNoticeView<'a> {
    ChannelNoticeView {
        author: test_author(author),
        blocked_author: false,
        available: true,
        text,
        references: &[],
        position: RoomScopedReadMarkerPosition::new(
            at,
            hub_core::ids::RoomOperationId::from_bytes([1; 32]),
        ),
        received_at_ms: at,
        newcomer: false,
        role_eligible: true,
        role_mention: false,
        mentions_reader: false,
    }
}

fn test_subject<'m, 'a>(
    messages: &'m [ChannelNoticeView<'a>],
    account: &str,
    since: u64,
    names: &[String],
    marker: Option<RoomScopedReadMarkerPosition>,
) -> Option<(u64, &'m ChannelNoticeView<'a>, bool, usize)> {
    let candidates: Vec<_> = messages
        .iter()
        .filter(|m| m.eligible(test_author(account), since, marker))
        .map(|m| (m, PendingMessage::new(m, m.mentions(names), true)))
        .collect();
    let pending: Vec<_> = candidates.iter().map(|(_, m)| m).collect();
    let subject = channel_subject(&pending)?;
    let newest = pending.iter().map(|m| m.received_at_ms).max()?;
    let (view, _) = candidates.iter().find(|(_, m)| std::ptr::eq(m, subject))?;
    Some((newest, *view, subject.mention, candidates.len()))
}

#[test]
fn notice_003_seen_before_display() {
    use hub_core::ids::{AccountId, RoomChannelId, RoomId, RoomOperationId};
    use hub_store::{RoomScopedReadMarkerPosition, Store};

    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let (reader, room, channel) = (
        AccountId::from_bytes([1; 32]),
        RoomId::from_bytes([2; 32]),
        RoomChannelId::from_bytes([3; 32]),
    );
    let seen_at = RoomScopedReadMarkerPosition::new(9_000, RoomOperationId::from_bytes([2; 32]));
    let evidence = store.room_scoped_read_hint_evidence(reader).unwrap();
    let adopted = store
        .adopt_room_scoped_read_markers_if_evidence_current(
            reader,
            room,
            &[(channel, seen_at)],
            evidence,
        )
        .unwrap()
        .unwrap();
    assert!(adopted[0].moved);
    let marker = store
        .room_scoped_read_marker(reader, room, channel)
        .unwrap();
    assert_eq!(marker, Some(seen_at));

    let names = vec!["Ada".to_owned()];
    let older = RoomScopedReadMarkerPosition::new(9_000, RoomOperationId::from_bytes([1; 32]));
    let newer = RoomScopedReadMarkerPosition::new(9_000, RoomOperationId::from_bytes([3; 32]));
    for locked in [false, true] {
        // The sibling's read arrived at second 9. The posts were admitted locally later.
        let mut seen = view("bob", if locked { "" } else { "hi @Ada" }, 12_000);
        seen.position = seen_at;
        seen.mentions_reader = true;
        assert!(test_subject(std::slice::from_ref(&seen), "me", 10_000, &names, marker).is_none());

        let mut earlier = view("bob", "", 14_000);
        earlier.position = older;
        earlier.mentions_reader = true;
        let mut unread = view("carl", if locked { "" } else { "unread" }, 13_000);
        unread.position = newer;
        let mut blocked = view("eve", "", 15_000);
        blocked.blocked_author = true;
        blocked.mentions_reader = true;
        let mut unavailable = view("dana", "", 16_000);
        unavailable.available = false;
        let page = [unavailable, blocked, earlier, seen, unread];
        let (newest, subject, mention, count) =
            test_subject(&page, "me", 10_000, &names, marker).unwrap();
        assert_eq!(
            (newest, subject.position, mention, count),
            (13_000, newer, false, 1)
        );
    }
}

#[test]
fn notice_003_locked_notice_uses_typed_mentions_without_a_preview() {
    let rules = policy();
    let mut message = view("bob", "", 12_000);
    message.mentions_reader = true;
    let page = [message];
    let (_, subject, mention, count) = test_subject(&page, "me", 10_000, &[], None).unwrap();
    assert!(level_admits(Level::Mentions, mention));
    assert_eq!(subject.text, "");
    let notice = chat_locked_notice(&rules, None, u32::try_from(count).unwrap());
    assert_eq!(notice.body, rules.copy.notice_one);
    assert!(notice.target.is_none());
}

/// Code review P5 #9: the channel notice's subject, chosen over typed views: the first fresh
/// message that mentions the reader, else the newest fresh one; own, blocked, unreadable and
/// old messages never count.
#[test]
fn the_channel_notice_subject_is_the_mention_else_the_newest_fresh_message() {
    let names = vec!["Ada".to_owned()];
    let mut blocked = view("eve", "@Ada look", 900);
    blocked.blocked_author = true;
    let mut pending = view("bob", "@Ada pending", 900);
    pending.available = false;
    let messages = [
        view("me", "@Ada mine", 950),
        blocked,
        pending,
        view("bob", "old @Ada", 10),
        view("bob", "hello", 600),
        view("carl", "hi @Ada", 500),
    ];
    let (newest, subject, mention, count) =
        test_subject(&messages, "me", 100, &names, None).unwrap();
    assert_eq!(newest, 600);
    assert_eq!(count, 2);
    assert_eq!(subject.text, "hi @Ada");
    assert!(mention);

    let plain = [view("bob", "hello", 600), view("carl", "later", 700)];
    let (newest, subject, mention, _) = test_subject(&plain, "me", 100, &names, None).unwrap();
    assert_eq!((newest, subject.text, mention), (700, "later", false));
    assert!(test_subject(&plain, "me", 800, &names, None).is_none());
}

#[test]
fn wake_interests_hold_only_explicit_channel_choices_beside_muted_spaces() {
    let mut rules = policy();
    let space = |name: &str, group: bool, channel: &str| SpaceFacts {
        name: name.into(),
        group,
        channels: HashMap::from([(channel.to_owned(), "chat".to_owned())]),
    };
    rules
        .spaces
        .insert("s2".into(), space("Muted", false, "c2"));
    rules
        .spaces
        .insert("s3".into(), space("Quiet", false, "c3"));
    rules
        .spaces
        .insert("g1".into(), space("Family", true, "t1"));
    rules
        .spaces
        .insert("g2".into(), space("Friends", true, "t2"));
    rules.muted_spaces = HashSet::from(["s2".into()]);
    rules.levels.insert("s3".into(), Level::Nothing);
    rules.muted_chats = HashSet::from(["group:g1".into()]);
    rules.muted_channels = HashSet::from(["s1/c1".into(), "s2/c2".into()]);
    // A muted Space, a "Nothing" Space and a muted group add no per-channel entries.
    let mut interests = wake_interests(&rules);
    interests.muted.sort();
    interests.channels.sort();
    assert_eq!(
        interests,
        WakeInterests {
            account_id: "me".into(),
            enabled: true,
            all_spaces: vec!["s1".into()],
            channels: vec![
                ("g2".into(), "t2".into(), true),
                ("s1".into(), "c1".into(), false),
            ],
            muted: vec!["g1".into(), "s2".into(), "s3".into()],
        }
    );
    rules.do_not_disturb = true;
    assert!(!wake_interests(&rules).enabled);
}

#[test]
fn a_call_screen_names_the_caller_only_with_content_shown_and_the_app_unlocked() {
    let mut rules = policy();
    assert_eq!(
        shown_caller(Some(&rules), "p1", false),
        Some(&rules.contacts["p1"])
    );
    assert_eq!(shown_caller(Some(&rules), "p1", true), None, "locked");
    assert_eq!(
        shown_caller(None, "p1", false),
        None,
        "a cold process has no policy yet"
    );
    assert_eq!(shown_caller(Some(&rules), "stranger", false), None);
    rules.show_content = false;
    assert_eq!(
        shown_caller(Some(&rules), "p1", false),
        None,
        "content hidden"
    );
}

fn invitation_text() -> String {
    let endpoint = hub_net::IrohSecretKey::from_bytes(&[0x22; 32]).public();
    let address = hub_net::IrohEndpointAddr::new(endpoint)
        .with_ip_addr("127.0.0.1:49152".parse().expect("a local address"));
    hub_app::ScopedJoinLink::new(
        hub_core::ids::RoomId::from_bytes([0x11; 32]),
        hub_core::ids::RoomOperationId::from_bytes([0x33; 32]),
        hub_crypto::RoomJoinLinkKey::from_seed(zeroize::Zeroizing::new([0x44; 32])),
        hub_app::ScopedEndpointHint::from_endpoint_addr(&address).expect("a local hint"),
    )
    .into_text()
    .expect("a canonical link")
}

#[test]
fn registry_gates_keep_messages_and_space_invitations_independent() {
    let mut rules = policy();
    let invitation = invitation_text();
    assert_eq!(direct_event_kind(&invitation), "spaceInvite");
    assert_eq!(
        direct_event_kind(&format!("A trip: **{invitation}**")),
        "spaceInvite"
    );
    assert_eq!(
        direct_event_kind(&format!("yappers://spaces/join?link={invitation}")),
        "spaceInvite"
    );
    assert_eq!(direct_event_kind("yapjoin1:not-a-ticket"), "directMessage");

    rules.events_enabled.insert("directMessage".into(), false);
    assert!(!direct_message_open(&rules, "p1", "hello"));
    assert!(direct_message_open(&rules, "p1", &invitation));
    rules.events_enabled.insert("spaceInvite".into(), false);
    assert!(!direct_message_open(&rules, "p1", &invitation));
    rules.events_enabled.insert("directMessage".into(), true);
    assert!(direct_message_open(&rules, "p1", "hello"));
}

#[test]
fn disabled_message_events_do_not_notify_channels_or_publish_message_wakes() {
    let mut rules = policy();
    rules
        .events_enabled
        .values_mut()
        .for_each(|enabled| *enabled = false);
    assert_eq!(channel_level(&rules, "s1", "c1"), None);
    assert!(!direct_message_open(&rules, "p1", "hello"));
    assert!(!wake_interests(&rules).enabled);
    rules.events_enabled.insert("spaceInvite".into(), true);
    assert!(
        !wake_interests(&rules).enabled,
        "transport-only message wakes cannot identify an invitation before fetching its DM"
    );
    assert!(
        direct_open(&rules, "p1"),
        "incoming call admission remains independent of message news"
    );
    rules.events_enabled.insert("mention".into(), true);
    assert!(wake_interests(&rules).enabled);
    assert_eq!(channel_level(&rules, "s1", "c1"), Some(Level::All));
}

#[test]
fn unknown_registry_kinds_fail_closed_and_the_registry_is_bounded() {
    let mut rules = policy();
    assert!(!rules.event_enabled("futureKind"));
    rules.events_enabled = (0..65)
        .map(|index| (format!("kind{index}"), true))
        .collect();
    assert!(!rules.bounded());
}

#[test]
fn video_ring_copy_preserves_kind_when_names_are_hidden_or_locked() {
    let rules = policy();
    assert_eq!(
        call_notice(&rules, "p1", false, true).title,
        "Ay\u{015f}e is video calling"
    );
    assert_eq!(
        call_notice(&rules, "p1", true, true).title,
        "Incoming video call"
    );
    let mut hidden = rules;
    hidden.show_content = false;
    assert_eq!(
        call_notice(&hidden, "p1", false, true).title,
        "Incoming video call"
    );
}

#[test]
fn video_ring_keeps_its_kind_with_long_names_in_both_languages() {
    let mut rules = policy();
    rules.contacts.insert("p1".into(), "🦉".repeat(80));
    for (template, kind) in [
        ("{name} is video calling", "video"),
        ("{name} görüntülü arıyor", "görüntülü"),
    ] {
        rules.copy.call_video_title = template.into();
        let notice = call_notice(&rules, "p1", false, true);
        assert!(notice.title.contains(kind));
        assert!(notice.title.encode_utf16().count() <= 120);
    }
}

/// m12: a catch-up in the background updates one notice per conversation with the count, the
/// newest text only where it shows, and never a locked notice's wording.
#[test]
fn a_background_catch_up_summarizes_one_notice_per_conversation() {
    let mut shown = policy();
    shown.show_content = true;
    shown.contacts.insert("p1".into(), "Alice".into());
    let single = direct_notice(&shown, "p1", "hello there", false);
    assert_eq!(summarized(&shown, single.clone(), 1).body, "hello there");
    assert_eq!(
        summarized(&shown, single, 3).body,
        "3 new messages - hello there"
    );
    let mut hidden = shown.clone();
    hidden.show_content = false;
    let generic = direct_notice(&hidden, "p1", "hello there", false);
    assert_eq!(summarized(&hidden, generic, 4).body, "4 new messages");
    let locked = direct_notice(&shown, "p1", "hello there", true);
    assert_eq!(summarized(&shown, locked, 5).body, "You have new activity.");
}

#[test]
fn told_counts_add_up_per_conversation_and_reset_with_each_background_stay() {
    set_background(Some(1_000));
    assert_eq!(count_told("dm:count-a", 3), 3);
    assert_eq!(count_told("dm:count-a", 2), 5);
    // A look that found nothing new still counts the message it tells of.
    assert_eq!(count_told("dm:count-b", 0), 1);
    set_background(None);
    set_background(Some(2_000));
    assert_eq!(count_told("dm:count-a", 1), 1);
    set_background(None);
}

/// #173 test 5: a locked chat's background notice is the content-free one; the target survives
/// only while the Locked chats entry is visible.
#[test]
fn a_chat_locked_notice_is_content_free_and_keeps_only_a_visible_target() {
    let rules = policy();
    let visible = chat_locked_notice(&rules, Some("{\"kind\":\"direct\"}".to_owned()), 1);
    assert_eq!(visible.title, "Yappers");
    assert_eq!(visible.body, "New message");
    assert_eq!(visible.target.as_deref(), Some("{\"kind\":\"direct\"}"));
    let hidden = chat_locked_notice(&rules, None, 3);
    assert_eq!(hidden.body, "3 new messages");
    assert_eq!(hidden.target, None);
}

/// docs/design/threads.md: a thread activity notifies under "all" for every
/// followed-thread message and under "mentions" only for a mention; its notice
/// opens the thread.
#[test]
fn a_thread_notice_follows_the_level_and_opens_its_thread() {
    assert!(thread_level_admits(Level::All, false));
    assert!(thread_level_admits(Level::Mentions, true));
    assert!(!thread_level_admits(Level::Mentions, false));
    assert!(!thread_level_admits(Level::Nothing, true));
    let rules = policy();
    let message = ChannelMessage {
        sender: Some("Ada"),
        text: "see thread",
        mention: true,
    };
    let notice = thread_notice(&rules, "s1", "c1", "t1", &message, false);
    let target: serde_json::Value =
        serde_json::from_str(notice.target.as_deref().unwrap()).unwrap();
    assert_eq!(target["thread"], "t1");
    assert_eq!(target["channelId"], "c1");
}

fn reminder(
    instance: &str,
    target: crate::yapp_notify::ReminderTarget,
) -> crate::yapp_notify::Reminder {
    crate::yapp_notify::Reminder {
        instance: instance.to_owned(),
        identity: "hash:a".to_owned(),
        id: "r".to_owned(),
        at_ms: 1,
        title: "Board games".to_owned(),
        body: "Sat 17:00 at Moda".to_owned(),
        app: "Events".to_owned(),
        target,
    }
}

fn dm_target() -> crate::yapp_notify::ReminderTarget {
    crate::yapp_notify::ReminderTarget::Direct {
        peer_account_id: "p1".to_owned(),
        message: "m1".to_owned(),
    }
}

fn channel_target() -> crate::yapp_notify::ReminderTarget {
    crate::yapp_notify::ReminderTarget::Channel {
        space_id: "s1".to_owned(),
        channel_id: "c1".to_owned(),
        message: "m2".to_owned(),
    }
}

#[test]
fn a_paused_webview_shows_yapp_reminders_under_the_mutes_and_locks() {
    let due = crate::yapp_notify::Due {
        fire: vec![
            reminder("i1", dm_target()),
            reminder("i2", channel_target()),
        ],
        missed: vec![],
    };
    let notices = yapp_reminder_notices(&policy(), &due, false, false, |_| false);
    assert_eq!(notices.len(), 2);
    // A fixed host label the Yapp cannot write, naming the chat; its words go in the body.
    assert_eq!(notices[0].title, "Yapp · Events · Ayşe");
    assert_eq!(notices[0].body, "Board games — Sat 17:00 at Moda");
    assert_eq!(notices[1].title, "Yapp · Events · Atlas › #general");
    let target: serde_json::Value =
        serde_json::from_str(notices[0].target.as_deref().unwrap()).unwrap();
    assert_eq!(target["kind"], "direct");
    assert_eq!(target["peerAccountId"], "p1");
    assert_eq!(target["yapp"], "i1");
    // Mutes: a muted DM, a muted channel and a muted Space each silence their reminder.
    let mut muted = policy();
    muted.muted_chats = HashSet::from(["dm:p1".into()]);
    muted.muted_channels = HashSet::from(["s1/c1".into()]);
    assert!(yapp_reminder_notices(&muted, &due, false, false, |_| false).is_empty());
    let mut space_muted = policy();
    space_muted.muted_spaces = HashSet::from(["s1".into()]);
    assert_eq!(
        yapp_reminder_notices(&space_muted, &due, false, false, |_| false).len(),
        1
    );
    // Do Not Disturb and notifications off silence all.
    let mut quiet = policy();
    quiet.do_not_disturb = true;
    assert!(yapp_reminder_notices(&quiet, &due, false, false, |_| false).is_empty());
    let mut off = policy();
    off.enabled = false;
    assert!(yapp_reminder_notices(&off, &due, false, false, |_| false).is_empty());
    // Hidden text, the app lock and a chat lock keep the reminder's words off the screen.
    let mut hidden = policy();
    hidden.show_content = false;
    // Hidden content: none of the Yapp's own words, in the title or the body.
    let hidden_notice = &yapp_reminder_notices(&hidden, &due, false, false, |_| false)[0];
    assert_eq!(hidden_notice.body, "Reminder");
    assert!(!hidden_notice.title.contains("Board games"));
    let locked = yapp_reminder_notices(&policy(), &due, true, false, |_| false);
    assert!(
        locked
            .iter()
            .all(|notice| notice.body == "You have new activity." && notice.target.is_none())
    );
    let chat_locked = yapp_reminder_notices(&policy(), &due, false, true, |target| {
        matches!(target, crate::yapp_notify::ReminderTarget::Direct { .. })
    });
    assert_eq!(chat_locked[0].body, "New message");
    assert!(chat_locked[0].target.is_none());
    assert_eq!(chat_locked[1].title, "Yapp · Events · Atlas › #general");
}

#[test]
fn late_yapp_reminders_are_one_summary_never_a_burst() {
    let due = crate::yapp_notify::Due {
        fire: vec![],
        missed: (0..30)
            .map(|index| reminder(&format!("i{}", index % 2), dm_target()))
            .collect(),
    };
    let notices = yapp_reminder_notices(&policy(), &due, false, false, |_| false);
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].title, "Missed Yapp reminders");
    assert_eq!(notices[0].body, "30 reminders from Events");
    // Two instances: no single Yapp to open.
    assert!(notices[0].target.is_none());
}
