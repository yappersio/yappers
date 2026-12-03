use super::*;
use hub_core::{
    bounded::BoundedBytes,
    ids::IrohEndpointId,
    push::{PushEnvironment, PushGatewayKeyId, PushPlatform, PushRegistrationPlainExt},
    wire::WireVersion,
};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Default)]
struct Settings {
    bytes: Mutex<Option<Vec<u8>>>,
    fail: AtomicBool,
}
impl PushSettingsStorage for Settings {
    fn load(&self) -> io::Result<Option<Vec<u8>>> {
        Ok(self.bytes.lock().unwrap().clone())
    }
    fn save(&self, bytes: &[u8]) -> io::Result<()> {
        if self.fail.load(Ordering::Relaxed) {
            return Err(io::Error::other("disk unavailable"));
        }
        *self.bytes.lock().unwrap() = Some(bytes.to_vec());
        Ok(())
    }
}

fn tokens(value: u8) -> PushRegistrationPlain {
    tagged_tokens(value, None)
}
fn tagged_tokens(
    value: u8,
    route_key: Option<[u8; hub_core::push::PUSH_ROUTE_KEY_BYTES]>,
) -> PushRegistrationPlain {
    PushRegistrationPlain {
        version: WireVersion::new(),
        platform: PushPlatform::FCM,
        environment: PushEnvironment::PRODUCTION,
        token: BoundedBytes::new(vec![value; 32]).unwrap(),
        voip_token: None,
        created_at_ms: 1,
        ext: PushRegistrationPlainExt {
            route_key,
            ..Default::default()
        },
    }
}
fn fixture(mobile: bool, privacy: bool) -> (Arc<Settings>, PushRegistration) {
    let settings = Arc::new(Settings::default());
    let push = PushRegistration::open(settings.clone(), mobile, privacy, Some(true)).unwrap();
    push.start(privacy, true).unwrap();
    (settings, push)
}
fn next(push: &PushRegistration, now: Instant) -> Option<(u64, Action)> {
    push.next_action(&mut push.changes.subscribe(), now)
        .unwrap()
}
fn registered(push: &PushRegistration) {
    let (generation, Action::Enable) = next(push, Instant::now()).unwrap() else {
        panic!("enable first")
    };
    push.native_completed(generation, true, Ok(()), Instant::now())
        .unwrap();
    push.token_updated(tokens(1)).unwrap();
    let (generation, Action::Register(Some(_), _)) = next(push, Instant::now()).unwrap() else {
        panic!("register token")
    };
    push.completed(generation, Ok(Some(registration())), Instant::now())
        .unwrap();
}
fn registration() -> LastPushRegistration {
    LastPushRegistration {
        mailbox_endpoint_id: IrohEndpointId::from_bytes([1; 32]),
        gateway_key_id: PushGatewayKeyId([2; 8]),
        token_hash: [3; 32],
        at_ms: transport::wall_ms(),
    }
}
fn record(settings: &Settings) -> PushRecord {
    PushRecord::decode(&settings.load().unwrap().unwrap()).unwrap()
}

#[test]
fn effective_setting_respects_mobile_choice_privacy_and_desktop_boundary() {
    for privacy in [false, true] {
        for choice in [None, Some(false), Some(true)] {
            assert!(!effective_push_setting(choice, false, privacy));
            assert_eq!(
                effective_push_setting(choice, true, privacy),
                choice.unwrap_or(!privacy)
            );
        }
    }
}

#[test]
fn every_durable_state_round_trips_with_tokens_and_registration_metadata() {
    for state in [
        PushState::Off,
        PushState::Pending,
        PushState::Registered,
        PushState::Failed(8),
        PushState::Unsupported(PushUnsupported::NoNativePush),
        PushState::Unsupported(PushUnsupported::Permission),
        PushState::Unsupported(PushUnsupported::NoGateway),
        PushState::Unsupported(PushUnsupported::MailboxNoPush),
    ] {
        let record = PushRecord {
            decision_version: 91,
            push_choice: Some(false),
            platform_tokens: Some(tokens(9)),
            last_registered: Some(registration()),
            state,
            unregister_pending: true,
        };
        let loaded = PushRecord::decode(&record.encode().unwrap()).unwrap();
        assert_eq!(loaded.state, state);
        assert_eq!(loaded.push_choice, record.push_choice);
        assert_eq!(loaded.platform_tokens, record.platform_tokens);
        assert_eq!(loaded.last_registered, record.last_registered);
        assert!(loaded.unregister_pending);
        assert_eq!(loaded.decision_version, 91);
    }
}

/// B2: the route key is part of the saved tokens and reaches registration.
#[test]
fn a_route_key_survives_the_saved_record_and_reaches_registration() {
    let (settings, push) = fixture(true, false);
    let route_key = [0x5a; hub_core::push::PUSH_ROUTE_KEY_BYTES];
    push.token_updated(tagged_tokens(1, Some(route_key)))
        .unwrap();
    assert_eq!(
        record(&settings).platform_tokens.unwrap().ext.route_key,
        Some(route_key)
    );

    let reopened = PushRegistration::open(settings, true, false, Some(true)).unwrap();
    reopened.start(false, true).unwrap();
    let (generation, Action::Enable) = next(&reopened, Instant::now()).unwrap() else {
        panic!("enable first")
    };
    reopened
        .native_completed(generation, true, Ok(()), Instant::now())
        .unwrap();
    reopened
        .token_updated(tagged_tokens(1, Some(route_key)))
        .unwrap();
    let (_, Action::Register(Some(tokens), _)) = next(&reopened, Instant::now()).unwrap() else {
        panic!("register the tagged tokens")
    };
    assert_eq!(tokens.ext.route_key, Some(route_key));
}

#[test]
fn off_retries_mailbox_outage_and_disables_native_only_after_acceptance() {
    let (settings, push) = fixture(true, false);
    registered(&push);
    push.set_choice(false).unwrap();
    assert_eq!(record(&settings).push_choice, Some(false));
    assert!(record(&settings).unregister_pending);
    assert!(
        !push.unregister_acknowledged(),
        "a local Off choice is not the mailbox answer"
    );
    let now = Instant::now();
    let (generation, Action::Register(None, _)) = next(&push, now).unwrap() else {
        panic!("unregister first")
    };
    push.completed(generation, Err(PushAttemptError::Retry), now)
        .unwrap();
    assert_eq!(push.deadline(), Some(now + Duration::from_secs(60)));
    assert!(next(&push, now + Duration::from_secs(59)).is_none());
    assert!(record(&settings).unregister_pending);
    let (generation, Action::Register(None, _)) =
        next(&push, now + Duration::from_secs(60)).unwrap()
    else {
        panic!("retry unregister")
    };
    push.completed(generation, Ok(None), now).unwrap();
    assert_eq!(push.snapshot().state, PushState::Off);
    assert!(!record(&settings).unregister_pending);
    assert!(
        push.unregister_acknowledged(),
        "the mailbox accepted the unregister"
    );
    let (generation, Action::Disable) = next(&push, now).unwrap() else {
        panic!("disable after answer")
    };
    push.native_completed(generation, false, Ok(()), Instant::now())
        .unwrap();
    assert!(record(&settings).platform_tokens.is_none());
}

#[test]
fn on_cancels_pending_unregister_and_same_token_registers_again() {
    let (settings, push) = fixture(true, false);
    registered(&push);
    push.set_choice(false).unwrap();
    let (old_generation, Action::Register(None, old_issued)) = next(&push, Instant::now()).unwrap()
    else {
        panic!()
    };
    push.set_choice(true).unwrap();
    push.completed(old_generation, Ok(None), Instant::now())
        .unwrap();
    assert!(!record(&settings).unregister_pending);
    let (generation, Action::Enable) = next(&push, Instant::now()).unwrap() else {
        panic!("enable again")
    };
    push.native_completed(generation, true, Ok(()), Instant::now())
        .unwrap();
    push.token_updated(tokens(1)).unwrap();
    let (generation, Action::Register(Some(value), issued)) = next(&push, Instant::now()).unwrap()
    else {
        panic!("same token is new work")
    };
    assert_eq!(value.token, tokens(1).token);
    assert!(issued > old_issued);
    push.completed(generation, Ok(Some(registration())), Instant::now())
        .unwrap();
    assert_eq!(push.snapshot().state, PushState::Registered);
}

#[test]
fn eight_attempts_end_without_a_timer_until_an_external_trigger() {
    let (settings, push) = fixture(true, false);
    registered(&push);
    push.set_choice(false).unwrap();
    let mut now = Instant::now();
    for attempt in 1..=PUSH_MAX_ATTEMPTS {
        let (generation, Action::Register(None, _)) = next(&push, now).unwrap() else {
            panic!()
        };
        push.completed(generation, Err(PushAttemptError::Retry), now)
            .unwrap();
        if attempt < PUSH_MAX_ATTEMPTS {
            assert_eq!(push.deadline(), Some(now + push_retry_delay(attempt)));
            now += push_retry_delay(attempt);
        }
    }
    assert_eq!(push.snapshot().state, PushState::Failed(8));
    assert!(push.deadline().is_none());
    let (generation, Action::Disable) = next(&push, now).unwrap() else {
        panic!("disable at retry cap")
    };
    push.native_completed(generation, false, Ok(()), Instant::now())
        .unwrap();
    assert!(next(&push, now + PUSH_REFRESH).is_none());
    assert!(record(&settings).unregister_pending);
    push.network_changed(false).unwrap();
    assert!(matches!(
        next(&push, now),
        Some((_, Action::Register(None, _)))
    ));
    assert_eq!(push_retry_delay(1), Duration::from_secs(60));
    assert_eq!(push_retry_delay(2), Duration::from_secs(120));
    assert_eq!(push_retry_delay(255), Duration::from_secs(6 * 60 * 60));
}

#[test]
fn unsupported_mailbox_is_sticky_until_start_and_no_native_is_clean() {
    let (_, push) = fixture(true, false);
    let (generation, Action::Enable) = next(&push, Instant::now()).unwrap() else {
        panic!()
    };
    push.native_completed(generation, true, Ok(()), Instant::now())
        .unwrap();
    push.token_updated(tokens(1)).unwrap();
    let (generation, Action::Register(Some(_), _)) = next(&push, Instant::now()).unwrap() else {
        panic!()
    };
    push.completed(
        generation,
        Err(PushAttemptError::Unsupported(
            PushUnsupported::MailboxNoPush,
        )),
        Instant::now(),
    )
    .unwrap();
    push.token_updated(tokens(2)).unwrap();
    push.network_changed(false).unwrap();
    assert_eq!(
        push.snapshot().state,
        PushState::Unsupported(PushUnsupported::MailboxNoPush)
    );
    assert!(next(&push, Instant::now() + PUSH_REFRESH).is_none());
    assert!(push.deadline().is_none());
    push.start(false, true).unwrap();
    assert!(matches!(
        next(&push, Instant::now()),
        Some((_, Action::Enable))
    ));
    for mobile in [false, true] {
        let (settings, unsupported) = fixture(mobile, false);
        unsupported.start(false, false).unwrap();
        unsupported.set_choice(true).unwrap();
        assert_eq!(
            unsupported.snapshot().state,
            PushState::Unsupported(PushUnsupported::NoNativePush)
        );
        assert_eq!(unsupported.snapshot().enabled, mobile);
        assert!(next(&unsupported, Instant::now()).is_none());
        assert!(unsupported.deadline().is_none());
        assert_eq!(record(&settings).push_choice, Some(true));
    }
}

#[test]
fn privacy_unregisters_the_default_but_explicit_choices_win() {
    let (settings, push) = fixture(true, false);
    registered(&push);
    push.network_changed(true).unwrap();
    assert!(!push.snapshot().enabled);
    assert_eq!(record(&settings).push_choice, None);
    assert!(matches!(
        next(&push, Instant::now()),
        Some((_, Action::Register(None, _)))
    ));
    push.set_choice(true).unwrap();
    assert!(push.snapshot().enabled);
    assert!(!record(&settings).unregister_pending);
    push.set_choice(false).unwrap();
    push.network_changed(false).unwrap();
    assert!(!push.snapshot().enabled);
}

#[test]
fn seven_day_deadline_rotates_tokens_and_settings_survive_reopen() {
    let (settings, push) = fixture(true, false);
    registered(&push);
    let due = push.deadline().unwrap();
    let registered_revision = push.snapshot().revision;
    assert!(due.duration_since(Instant::now()) > PUSH_REFRESH - Duration::from_secs(1));
    assert!(next(&push, due - Duration::from_millis(1)).is_none());
    assert!(matches!(
        next(&push, due),
        Some((_, Action::Register(Some(_), _)))
    ));
    assert!(
        push.snapshot().revision > registered_revision,
        "an in-flight refresh cannot reuse its registered snapshot revision"
    );
    push.token_updated(tokens(2)).unwrap();
    let (_, Action::Register(Some(value), _)) = next(&push, Instant::now()).unwrap() else {
        panic!()
    };
    assert_eq!(value.token, tokens(2).token);
    let reopened = PushRegistration::open(settings.clone(), true, true, Some(true)).unwrap();
    reopened.start(true, true).unwrap();
    assert!(record(&settings).last_registered.is_some());
    assert!(
        record(&settings).unregister_pending,
        "a privacy-mode restart unregisters a prior registration"
    );
    assert!(matches!(
        next(&reopened, Instant::now()),
        Some((_, Action::Register(None, _)))
    ));
}

#[test]
fn failed_settings_write_never_changes_the_live_choice() {
    let (settings, push) = fixture(true, false);
    let before = push.snapshot();
    settings.fail.store(true, Ordering::Relaxed);
    assert!(push.set_choice(false).is_err());
    assert_eq!(push.snapshot(), before);
}

#[test]
fn early_tokens_do_not_skip_enable_or_hide_a_permission_refusal() {
    let (_, push) = fixture(true, false);
    push.token_updated(tokens(1)).unwrap();
    let (generation, Action::Enable) = next(&push, Instant::now()).unwrap() else {
        panic!("native enable is still required")
    };
    push.token_updated(tokens(1)).unwrap();
    push.network_changed(false).unwrap();
    push.native_completed(
        generation,
        true,
        Err(PushAttemptError::Unsupported(PushUnsupported::Permission)),
        Instant::now(),
    )
    .unwrap();
    assert_eq!(
        push.snapshot().state,
        PushState::Unsupported(PushUnsupported::Permission)
    );
    push.token_updated(tokens(2)).unwrap();
    push.network_changed(false).unwrap();
    assert!(next(&push, Instant::now()).is_none());
    assert_eq!(
        push.snapshot().state,
        PushState::Unsupported(PushUnsupported::Permission)
    );
    push.set_choice(true).unwrap();
    assert!(matches!(
        next(&push, Instant::now()),
        Some((_, Action::Enable))
    ));
}

#[test]
fn a_late_native_answer_is_retried_and_a_late_token_still_registers() {
    let (_, push) = fixture(true, false);
    let now = Instant::now();
    let late = |push: &PushRegistration, generation| {
        push.native_completed(generation, true, Err(PushAttemptError::Retry), now)
            .unwrap();
        assert_eq!(push.snapshot().state, PushState::Pending);
    };
    let (generation, Action::Enable) = next(&push, now).unwrap() else {
        panic!("enable first")
    };
    late(&push, generation);
    // Nothing before the backoff; then the enable is asked again.
    assert!(next(&push, now).is_none());
    assert_eq!(push.deadline(), Some(now + push_retry_delay(1)));
    let (generation, Action::Enable) = next(&push, now + push_retry_delay(1)).unwrap() else {
        panic!("the enable is retried")
    };
    late(&push, generation);
    // A network change asks again at once.
    push.network_changed(false).unwrap();
    let (generation, Action::Enable) = next(&push, now).unwrap() else {
        panic!("a rearm retries the enable")
    };
    late(&push, generation);
    // The token arrives late: it registers, and the enable is not asked again.
    push.token_updated(tokens(1)).unwrap();
    let (generation, Action::Register(Some(_), _)) = next(&push, now).unwrap() else {
        panic!("the late token registers")
    };
    push.completed(generation, Ok(Some(registration())), now)
        .unwrap();
    assert_eq!(push.snapshot().state, PushState::Registered);
    push.network_changed(false).unwrap();
    assert!(!matches!(next(&push, now), Some((_, Action::Enable))));
}

#[test]
fn a_token_that_lands_before_a_late_native_answer_registers_without_a_backoff() {
    let (_, push) = fixture(true, false);
    let now = Instant::now();
    let (generation, Action::Enable) = next(&push, now).unwrap() else {
        panic!("enable first")
    };
    push.token_updated(tokens(1)).unwrap();
    push.native_completed(generation, true, Err(PushAttemptError::Retry), now)
        .unwrap();
    assert!(matches!(
        next(&push, now),
        Some((_, Action::Register(Some(_), _)))
    ));
}

#[test]
fn late_native_answers_end_as_failed_but_a_late_token_recovers() {
    let (_, push) = fixture(true, false);
    let mut now = Instant::now();
    for attempt in 1..=PUSH_MAX_ATTEMPTS {
        let (generation, Action::Enable) = next(&push, now).unwrap() else {
            panic!("enable attempt {attempt}")
        };
        push.native_completed(generation, true, Err(PushAttemptError::Retry), now)
            .unwrap();
        now += push_retry_delay(attempt);
    }
    assert_eq!(push.snapshot().state, PushState::Failed(PUSH_MAX_ATTEMPTS));
    assert!(next(&push, now).is_none());
    assert_eq!(push.deadline(), None);
    push.token_updated(tokens(1)).unwrap();
    assert!(matches!(
        next(&push, now),
        Some((_, Action::Register(Some(_), _)))
    ));
}

#[test]
fn off_cleanup_resumes_after_server_acceptance_but_before_native_disable() {
    let (settings, push) = fixture(true, false);
    registered(&push);
    push.set_choice(false).unwrap();
    let (generation, Action::Register(None, _)) = next(&push, Instant::now()).unwrap() else {
        panic!()
    };
    push.completed(generation, Ok(None), Instant::now())
        .unwrap();
    assert!(record(&settings).last_registered.is_none());
    assert!(record(&settings).platform_tokens.is_some());
    let reopened = PushRegistration::open(settings, true, false, Some(true)).unwrap();
    reopened.start(false, true).unwrap();
    assert!(matches!(
        next(&reopened, Instant::now()),
        Some((_, Action::Register(None, _)))
    ));
}

#[tokio::test]
async fn one_wake_fetch_returns_its_count_or_times_out_within_budget() {
    let mut calls = 0;
    let (fetched, timed_out) = transport::bounded_fetch(
        async {
            calls += 1;
            std::future::pending::<
                    Result<crate::MailboxPollReport, crate::MailboxPollRuntimeError>,
                >()
                .await
        },
        Duration::ZERO,
    )
    .await;
    assert_eq!((fetched, timed_out, calls), (0, true, 1));
    assert_eq!(
        transport::bounded_fetch(
            async {
                Ok(crate::MailboxPollReport {
                    items: 4,
                    ..Default::default()
                })
            },
            Duration::from_secs(1)
        )
        .await,
        (4, false)
    );
}

#[tokio::test]
async fn runtime_cancels_an_in_flight_unregister_when_enabled_again() {
    use std::sync::atomic::AtomicUsize;
    struct Cancelled(Arc<AtomicBool>);
    impl Drop for Cancelled {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    struct Host {
        push: Arc<PushRegistration>,
        started: tokio::sync::Notify,
        cancelled: Arc<AtomicBool>,
        disables: AtomicUsize,
        snapshots: watch::Sender<PushSnapshot>,
    }
    impl PushHost for Host {
        fn native_enable(&self) -> PushFuture<'_, Result<(), PushAttemptError>> {
            Box::pin(async {
                self.push.token_updated(tokens(1)).unwrap();
                Ok(())
            })
        }
        fn native_disable(&self) -> PushFuture<'_, Result<(), PushUnsupported>> {
            Box::pin(async {
                self.disables.fetch_add(1, Ordering::Relaxed);
                Ok(())
            })
        }
        fn register(
            &self,
            tokens: Option<PushRegistrationPlain>,
            _: u64,
        ) -> PushFuture<'_, Result<Option<LastPushRegistration>, PushAttemptError>> {
            Box::pin(async move {
                if tokens.is_none() {
                    let _cancelled = Cancelled(Arc::clone(&self.cancelled));
                    self.started.notify_one();
                    std::future::pending().await
                } else {
                    Ok(Some(registration()))
                }
            })
        }
        fn changed(&self, snapshot: PushSnapshot) {
            self.snapshots.send_replace(snapshot);
        }
    }
    let (_, push) = fixture(true, false);
    registered(&push);
    push.set_choice(false).unwrap();
    let push = Arc::new(push);
    let host = Arc::new(Host {
        push: Arc::clone(&push),
        started: tokio::sync::Notify::new(),
        cancelled: Arc::new(AtomicBool::new(false)),
        disables: AtomicUsize::new(0),
        snapshots: watch::channel(push.snapshot()).0,
    });
    let mut changes = host.snapshots.subscribe();
    let driver = tokio::spawn({
        let push = Arc::clone(&push);
        let host = Arc::clone(&host);
        async move { push.run(host.as_ref()).await }
    });
    tokio::time::timeout(Duration::from_secs(2), host.started.notified())
        .await
        .unwrap();
    push.set_choice(true).unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if changes.borrow_and_update().state == PushState::Registered {
                break;
            }
            changes.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    assert!(host.cancelled.load(Ordering::Relaxed));
    assert_eq!(host.disables.load(Ordering::Relaxed), 0);
    driver.abort();
    assert!(driver.await.unwrap_err().is_cancelled());
}

#[test]
fn transport_failure_retries_and_recovers_after_network_change() {
    use crate::mailbox::fetch::FetchError;
    use hub_core::mailbox::replies::PushState as ReplyState;
    use hub_net::protocols::mailbox::ClientError;
    // Only the mailbox's own "no push here" answer is sticky.
    assert_eq!(
        registration::outcome(Ok(ReplyState::UNSUPPORTED)),
        Err(PushAttemptError::Unsupported(
            PushUnsupported::MailboxNoPush
        ))
    );
    assert_eq!(registration::outcome(Ok(ReplyState::ACCEPTED)), Ok(()));
    for error in [
        ClientError::Io(io::Error::from(io::ErrorKind::ConnectionReset)),
        ClientError::Io(io::Error::from(io::ErrorKind::TimedOut)),
        ClientError::Progress,
        ClientError::UnexpectedReply,
        ClientError::Timeout,
    ] {
        assert_eq!(
            registration::outcome(Err(FetchError::Client(error))),
            Err(PushAttemptError::Retry)
        );
    }
    // A reset stream retries with the backoff, and the network coming back registers.
    let (_, push) = fixture(true, false);
    let (generation, Action::Enable) = next(&push, Instant::now()).unwrap() else {
        panic!()
    };
    push.native_completed(generation, true, Ok(()), Instant::now())
        .unwrap();
    push.token_updated(tokens(1)).unwrap();
    let (generation, Action::Register(Some(_), _)) = next(&push, Instant::now()).unwrap() else {
        panic!()
    };
    let reset = registration::outcome(Err(FetchError::Client(ClientError::Io(io::Error::from(
        io::ErrorKind::ConnectionReset,
    )))))
    .map(|()| None);
    push.completed(generation, reset, Instant::now()).unwrap();
    assert_eq!(push.snapshot().state, PushState::Pending);
    assert!(push.deadline().is_some());
    push.network_changed(false).unwrap();
    assert!(matches!(
        next(&push, Instant::now()),
        Some((_, Action::Register(Some(_), _)))
    ));
}

#[test]
fn notification_policy_unregisters_and_restores_without_replacing_the_push_choice() {
    let (settings, push) = fixture(true, false);
    registered(&push);
    let now = Instant::now();
    assert!(!push.set_notifications_allowed(false).unwrap().enabled);
    assert_eq!(record(&settings).push_choice, None);
    let (generation, Action::Register(None, _)) = next(&push, now).unwrap() else {
        panic!("notification policy uses the existing unregister path")
    };
    push.completed(generation, Ok(None), now).unwrap();
    let (generation, Action::Disable) = next(&push, now).unwrap() else {
        panic!("native delivery stops after unregister")
    };
    push.native_completed(generation, false, Ok(()), now)
        .unwrap();
    push.network_changed(false).unwrap();
    assert!(
        next(&push, now).is_none(),
        "network changes do not override DND/off"
    );
    assert!(push.set_notifications_allowed(true).unwrap().enabled);
    let (generation, Action::Enable) = next(&push, now).unwrap() else {
        panic!("notifications allowed again requests fresh native delivery")
    };
    push.native_completed(generation, true, Ok(()), now)
        .unwrap();
    push.token_updated(tokens(2)).unwrap();
    let (generation, Action::Register(Some(_), _)) = next(&push, now).unwrap() else {
        panic!("fresh tokens register again")
    };
    push.completed(generation, Ok(Some(registration())), now)
        .unwrap();
    assert_eq!(push.snapshot().state, PushState::Registered);
    assert_eq!(record(&settings).push_choice, None);
}

#[test]
fn notification_policy_waits_at_start_and_never_overrides_push_off_privacy_or_desktop() {
    for (mobile, privacy, choice) in [
        (true, false, None),
        (true, false, Some(false)),
        (true, true, None),
        (false, false, Some(true)),
    ] {
        let settings = Arc::new(Settings::default());
        settings
            .save(
                &PushRecord {
                    push_choice: choice,
                    ..PushRecord::default()
                }
                .encode()
                .unwrap(),
            )
            .unwrap();
        let push = PushRegistration::open(settings.clone(), mobile, privacy, Some(false)).unwrap();
        push.start(privacy, true).unwrap();
        assert!(!push.snapshot().enabled);
        assert!(next(&push, Instant::now()).is_none());
        let allowed = push.set_notifications_allowed(true).unwrap();
        assert_eq!(
            allowed.enabled,
            effective_push_setting(choice, mobile, privacy)
        );
        assert_eq!(record(&settings).push_choice, choice);
        if allowed.enabled {
            assert!(matches!(
                next(&push, Instant::now()),
                Some((_, Action::Enable))
            ));
        } else {
            assert!(next(&push, Instant::now()).is_none());
        }
    }
}

#[test]
fn push_on_cannot_cancel_notification_policy_unregistration() {
    let (settings, push) = fixture(true, false);
    registered(&push);
    push.set_notifications_allowed(false).unwrap();
    let on = push.set_choice(true).unwrap();
    assert_eq!(on.explicit, Some(true));
    assert!(!on.enabled);
    assert!(record(&settings).unregister_pending);
    assert!(matches!(
        next(&push, Instant::now()),
        Some((_, Action::Register(None, _)))
    ));
}

#[test]
fn cold_wakes_keep_saved_delivery_on_or_off_before_webview_policy_arrives() {
    let (settings, push) = fixture(true, false);
    registered(&push);
    let cold_on = PushRegistration::open(settings.clone(), true, false, None).unwrap();
    cold_on.start(false, true).unwrap();
    assert!(cold_on.snapshot().enabled);
    assert!(matches!(
        next(&cold_on, Instant::now()),
        Some((_, Action::Enable))
    ));

    push.set_notifications_allowed(false).unwrap();
    let cold_off = PushRegistration::open(settings, true, false, None).unwrap();
    cold_off.start(false, true).unwrap();
    assert!(!cold_off.snapshot().enabled);
    assert!(matches!(
        next(&cold_off, Instant::now()),
        Some((_, Action::Register(None, _)))
    ));
}

#[test]
fn push_decision_counter_is_durable_before_send_and_does_not_depend_on_wall_time() {
    let settings = Arc::new(Settings::default());
    settings
        .save(
            &PushRecord {
                decision_version: u64::MAX - 10,
                ..PushRecord::default()
            }
            .encode()
            .unwrap(),
        )
        .unwrap();
    let push = PushRegistration::open(settings.clone(), true, false, Some(true)).unwrap();
    push.start(false, true).unwrap();
    registered(&push);
    let first = record(&settings).decision_version;
    assert_eq!(first, u64::MAX - 9);
    drop(push);
    let push = PushRegistration::open(settings.clone(), true, false, Some(true)).unwrap();
    push.start(false, true).unwrap();
    registered(&push);
    assert!(record(&settings).decision_version > first);
}

/// D02 (never-brick): a damaged or undecodable settings record must not disable push for good;
/// it opens as the default record and the next choice rewrites it. A record from a newer app
/// is still refused (its data is good, the update reads it).
#[test]
fn a_damaged_record_opens_as_the_default_and_a_newer_one_is_refused() {
    for damaged in [
        vec![0xff; 7],
        // version 1 with an impossible state tuple
        postcard::to_allocvec(&(
            1_u8,
            Some(true),
            None::<PushRegistrationPlain>,
            None::<(IrohEndpointId, PushGatewayKeyId, [u8; 32], u64)>,
            (9_u8, 9_u8),
            false,
            0_u64,
        ))
        .unwrap(),
    ] {
        let settings = Arc::new(Settings::default());
        *settings.bytes.lock().unwrap() = Some(damaged);
        let push = PushRegistration::open(settings.clone(), true, false, Some(true))
            .expect("a damaged record never disables push for good");
        let snapshot = push.snapshot();
        assert!(
            !snapshot.enabled,
            "a damaged record never turns push on by itself"
        );
        assert_eq!(snapshot.explicit, Some(false));
        assert!(!push.unregister_settled(), "an unregister is owed");
        push.set_choice(true).unwrap();
        assert_eq!(record(&settings).push_choice, Some(true), "rewritten");
    }
    let newer = postcard::to_allocvec(&(
        2_u8,
        Some(true),
        None::<PushRegistrationPlain>,
        None::<(IrohEndpointId, PushGatewayKeyId, [u8; 32], u64)>,
        (0_u8, 0_u8),
        false,
        0_u64,
    ))
    .unwrap();
    let settings = Arc::new(Settings::default());
    *settings.bytes.lock().unwrap() = Some(newer);
    assert!(PushRegistration::open(settings, true, false, Some(true)).is_err());
}
