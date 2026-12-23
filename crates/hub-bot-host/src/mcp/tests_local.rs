//! The tools added for the desktop's "What this bot may do" page (2026-12-13): the Space
//! switch, the bot's DMs, `send_file` and its folder scope, and the owner's own DMs per friend
//! with the signed AI mark and "ask me first".
use super::access::{OwnerPolicy, Settings};
use super::engine::{McpEngine, Session};
use super::owner_dms::OwnerDms;
use super::scope::{Scope, Target};
use super::tests::{Fake, INJECTION, bot_id, call, hexid, member, names, public, setup, space};
use crate::account::{AccountCall, AccountError, BoxFuture};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

fn set(engine: &McpEngine, change: impl FnOnce(&mut Settings)) {
    let mut settings = engine.access().settings();
    change(&mut settings);
    engine.access().set_settings(settings).unwrap();
}

#[tokio::test]
async fn the_space_switch_hides_every_space_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let (_fake, engine, _) = setup(dir.path(), true).await;
    let session = Session::new("test");
    assert!(
        Settings::default().grants.read.any(),
        "a server bot keeps its consented Spaces"
    );
    let local = Settings::local();
    for scope in [
        &local.grants.read,
        &local.grants.send,
        &local.grants.send_file,
        &local.grants.yapps,
        &local.grants.create_yapp,
        &local.grants.owner_read,
        &local.grants.owner_reply,
    ] {
        assert!(!scope.any(), "a local bot starts with every permission off");
    }
    assert_eq!(
        local.grants.wake,
        Scope::of(vec![Target::Owner]),
        "woken by its owner only"
    );
    assert!(local.file_folders.is_empty());
    let read = json!({"space": space(), "channel": public()});
    assert!(
        call(&engine, &session, "read_messages", read.clone())
            .await
            .is_ok()
    );
    set(&engine, |s| {
        s.grants.read = Scope::default();
        s.grants.send = Scope::default();
    });
    let refused = call(&engine, &session, "read_messages", read)
        .await
        .unwrap_err();
    assert_eq!(refused.code, "not_found");
    let spaces = call(&engine, &session, "list_spaces", json!({}))
        .await
        .unwrap();
    assert_eq!(spaces["spaces"].as_array().unwrap().len(), 0);
    assert!(!names(&engine).await.contains(&"read_messages"));
}

#[tokio::test]
async fn bot_dms_stay_closed_until_the_owner_allows_them() {
    let dir = tempfile::tempdir().unwrap();
    let (fake, engine, _) = setup(dir.path(), true).await;
    let session = Session::new("test");
    for tool in ["list_dms", "read_dm", "send_dm"] {
        assert!(
            !names(&engine).await.contains(&tool),
            "{tool} is off by default"
        );
    }
    let send = json!({"account": member(), "text": "hello"});
    assert_eq!(
        call(&engine, &session, "send_dm", send.clone())
            .await
            .unwrap_err()
            .code,
        "forbidden"
    );
    assert_eq!(
        fake.called(|c| matches!(c, AccountCall::SendDirect { .. })),
        0
    );

    set(&engine, |s| {
        s.grants.read.include.push(Target::AllDms);
        s.grants.send.include.push(Target::AllDms);
        s.grants.send_file.include.push(Target::AllDms);
    });
    for tool in ["list_dms", "read_dm", "send_dm", "send_file"] {
        assert!(
            names(&engine).await.contains(&tool),
            "{tool} is offered once allowed"
        );
    }
    let friends = call(&engine, &session, "list_dms", json!({}))
        .await
        .unwrap();
    let friends = friends["friends"].as_array().unwrap();
    assert_eq!(friends.len(), 1, "only accepted friends");
    assert!(friends[0]["name"]["untrusted"].is_object());
    let page = call(&engine, &session, "read_dm", json!({"account": member()}))
        .await
        .unwrap();
    let messages = page["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1, "the history window applies to DMs");
    assert!(messages[0]["text"]["untrusted"].is_object());
    assert!(messages[0]["attachments"][0]["name"]["untrusted"].is_object());
    assert_eq!(
        call(&engine, &session, "send_dm", send.clone())
            .await
            .unwrap()["status"],
        "sent"
    );
    assert_eq!(
        fake.called(|c| matches!(c, AccountCall::SendDirect { .. })),
        1
    );
    let stranger = json!({"account": hexid("99"), "text": "hello"});
    assert_eq!(
        call(&engine, &session, "send_dm", stranger)
            .await
            .unwrap_err()
            .code,
        "not_found",
        "a pending request is no friend"
    );
    // Switched off: the next call is refused at once.
    set(&engine, |s| {
        s.grants.read.include.retain(|t| *t != Target::AllDms)
    });
    assert_eq!(
        call(&engine, &session, "read_dm", json!({"account": member()}))
            .await
            .unwrap_err()
            .code,
        "forbidden"
    );
}

#[tokio::test]
async fn send_file_takes_a_path_only_inside_a_granted_folder() {
    let dir = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let (fake, engine, _) = setup(dir.path(), true).await;
    let session = Session::new("test");
    let granted = files.path().join("granted");
    let outside = files.path().join("outside");
    std::fs::create_dir_all(&granted).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let inside_file = granted.join("report.txt");
    let outside_file = outside.join("secret.txt");
    std::fs::write(&inside_file, b"report").unwrap();
    std::fs::write(&outside_file, b"secret").unwrap();
    let to_channel = |path: &std::path::Path| json!({"space": space(), "channel": public(), "path": path.to_string_lossy()});

    let off = call(&engine, &session, "send_file", to_channel(&inside_file))
        .await
        .unwrap_err();
    assert_eq!(
        off.code, "not_found",
        "send_file reaches no Space by default"
    );
    set(&engine, |s| {
        s.grants.send_file = Scope::of(vec![Target::AllSpaces])
    });
    let none = call(&engine, &session, "send_file", to_channel(&inside_file))
        .await
        .unwrap_err();
    assert_eq!(none.code, "forbidden", "no folder picked: no path at all");

    set(&engine, |s| {
        s.file_folders = vec![granted.to_string_lossy().into_owned()];
    });
    let sent = call(&engine, &session, "send_file", to_channel(&inside_file))
        .await
        .unwrap();
    assert_eq!(sent["message_id"], hexid("5e"));
    let canonical = inside_file.canonicalize().unwrap();
    assert_eq!(
        fake.called(
            |c| matches!(c, AccountCall::Send { files, .. } if files == &vec![canonical.clone()])
        ),
        1
    );
    for refused in [
        to_channel(&outside_file),
        to_channel(&granted.join("..").join("outside").join("secret.txt")),
        json!({"space": space(), "channel": public(), "path": "report.txt"}),
        to_channel(&granted),
    ] {
        engine.reset_meters();
        let fail = call(&engine, &session, "send_file", refused.clone())
            .await
            .unwrap_err();
        assert!(
            ["forbidden", "invalid"].contains(&fail.code.as_str()),
            "{refused}: {fail:?}"
        );
    }
    #[cfg(unix)]
    {
        let link = granted.join("escape.txt");
        std::os::unix::fs::symlink(&outside_file, &link).unwrap();
        let fail = call(&engine, &session, "send_file", to_channel(&link))
            .await
            .unwrap_err();
        assert_eq!(
            fail.code, "forbidden",
            "a link out of the folder is refused"
        );
    }
    engine.reset_meters();
    // Bytes: written to a folder of the bot's own while sent, removed after.
    let data = data_encoding::BASE64.encode(b"hello file");
    let sent = call(
        &engine,
        &session,
        "send_file",
        json!({"space": space(), "channel": public(), "data": data, "name": "hello.txt", "text": "here"}),
    )
    .await
    .unwrap();
    assert!(sent["message_id"].is_string());
    let outbox = dir.path().join("mcp-outbox");
    assert!(
        std::fs::read_dir(&outbox).map_or(true, |mut entries| entries.next().is_none()),
        "the bytes are gone once sent"
    );
    for (name, data) in [
        ("../x.txt", data_encoding::BASE64.encode(b"x")),
        ("x.txt", "not base64!".to_owned()),
        (
            "x.txt",
            data_encoding::BASE64.encode(&vec![0_u8; 181 * 1024]),
        ),
    ] {
        engine.reset_meters();
        let fail = call(
            &engine,
            &session,
            "send_file",
            json!({"space": space(), "channel": public(), "data": data, "name": name}),
        )
        .await
        .unwrap_err();
        assert_eq!(fail.code, "invalid", "{name}");
    }
    engine.reset_meters();
    // A DM target needs the DM switch, and a friend.
    let to_dm =
        json!({"account": member(), "data": data_encoding::BASE64.encode(b"hi"), "name": "hi.txt"});
    assert_eq!(
        call(&engine, &session, "send_file", to_dm.clone())
            .await
            .unwrap_err()
            .code,
        "forbidden"
    );
    set(&engine, |s| {
        s.grants
            .send_file
            .include
            .push(Target::Dm { account: member() })
    });
    assert_eq!(
        call(&engine, &session, "send_file", to_dm).await.unwrap()["delivery_id"],
        hexid("dd")
    );
    // A channel the bot may not post in: the bot's permissions apply.
    *fake.permissions.lock().unwrap() = vec![];
    assert_eq!(
        call(&engine, &session, "send_file", to_channel(&inside_file))
            .await
            .unwrap_err()
            .code,
        "forbidden"
    );
}

/// The desktop app's account, scripted: two friends, one DM page, what it sent.
pub(super) struct FakeOwner {
    account: Mutex<String>,
    sent: Mutex<Vec<(String, String, String, String)>>,
    friend_count: usize,
    lookups: std::sync::atomic::AtomicUsize,
}

impl FakeOwner {
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self {
            account: Mutex::new(owner_id()),
            sent: Mutex::new(Vec::new()),
            friend_count: 0,
            lookups: Default::default(),
        })
    }

    pub(super) fn switch(&self, account: String) {
        *self.account.lock().unwrap() = account;
    }
}

fn owner_id() -> String {
    hexid("0a")
}
fn friend_a() -> String {
    hexid("fa")
}
fn friend_b() -> String {
    hexid("fb")
}

impl OwnerDms for FakeOwner {
    fn owner(&self) -> Option<String> {
        self.lookups
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Some(self.account.lock().unwrap().clone()).filter(|account| !account.is_empty())
    }
    fn friends(&self, owner: String) -> BoxFuture<'_, Result<Value, AccountError>> {
        Box::pin(async move {
            assert_eq!(self.owner().as_deref(), Some(owner.as_str()));
            if self.friend_count > 0 {
                let friends: Vec<_> = (0..self.friend_count)
                    .map(|i| json!({"account":format!("{i:064x}"),"name":"TEST"}))
                    .collect();
                return Ok(json!({"friends":friends}));
            }
            Ok(json!({"friends": [
                {"account": friend_a(), "name": "Serhan"},
                {"account": friend_b(), "name": "Deniz"},
            ]}))
        })
    }
    fn messages(
        &self,
        owner: String,
        _peer: String,
        _limit: usize,
    ) -> BoxFuture<'_, Result<Value, AccountError>> {
        let now = crate::events::now_ms();
        Box::pin(async move {
            assert_eq!(self.owner().as_deref(), Some(owner.as_str()));
            Ok(json!({"messages": [
                {"id": hexid("e7"), "outgoing": false, "text": INJECTION, "createdAtMs": now,
                    "attachments": [], "aiSent": null},
                {"id": hexid("e8"), "outgoing": true, "text": "sure", "createdAtMs": now,
                    "attachments": [], "aiSent": {"bot": bot_id(), "botName": "Claude"}},
                {"id": hexid("e9"), "outgoing": false, "text": "TEST older message",
                    "createdAtMs": now - 10 * 86_400_000, "attachments": []},
            ]}))
        })
    }
    fn send(
        &self,
        owner: String,
        peer: String,
        text: String,
        bot: String,
        bot_name: String,
    ) -> BoxFuture<'_, Result<Value, AccountError>> {
        assert_eq!(self.owner().as_deref(), Some(owner.as_str()));
        self.sent.lock().unwrap().push((peer, text, bot, bot_name));
        Box::pin(async move { Ok(json!({"delivery_id": hexid("de")})) })
    }

    fn my_yapps(&self, owner: String) -> BoxFuture<'_, Result<Value, AccountError>> {
        Box::pin(async move {
            assert_eq!(self.owner().as_deref(), Some(owner.as_str()));
            Ok(json!({"yapps": [{"id": self.owner(), "name": "TEST library item"}]}))
        })
    }

    fn my_yapp_bundle(
        &self,
        owner: String,
        _id: String,
    ) -> BoxFuture<'_, Result<(String, Vec<u8>), AccountError>> {
        Box::pin(async move {
            assert_eq!(self.owner().as_deref(), Some(owner.as_str()));
            Ok(("test.xdc".to_owned(), vec![1]))
        })
    }

    fn save_yapp(
        &self,
        owner: String,
        _name: String,
        _bytes: Vec<u8>,
    ) -> BoxFuture<'_, Result<Value, AccountError>> {
        Box::pin(async move {
            assert_eq!(self.owner().as_deref(), Some(owner.as_str()));
            Ok(json!({"id": self.owner()}))
        })
    }
}

fn authorized(engine: &McpEngine, token: &str) -> Session {
    Session::new("test").authenticated(
        engine
            .access()
            .authenticate(token, crate::events::now_ms())
            .unwrap(),
    )
}

fn grant(engine: &McpEngine, change: impl FnOnce(&mut OwnerPolicy)) {
    let (status, policy) = engine.access().local_status(Some(&owner_id())).unwrap();
    let mut policy = policy.unwrap();
    change(&mut policy);
    engine
        .access()
        .set_owner_policy(&owner_id(), status.token_created_at_ms, policy)
        .unwrap();
}

async fn local_names(engine: &McpEngine, session: &Session) -> Vec<&'static str> {
    engine
        .list_tools_for(session)
        .await
        .into_iter()
        .map(|tool| tool.name)
        .collect()
}

async fn local(dir: &std::path::Path) -> (Arc<Fake>, Arc<McpEngine>, Arc<FakeOwner>, Session) {
    let (fake, engine, token) = setup(dir, true).await;
    let owner = FakeOwner::new();
    engine.attach_owner_dms(owner.clone());
    let session = authorized(&engine, &token);
    (fake, engine, owner, session)
}

#[tokio::test]
async fn fxc2_stop_cancels_tools_list_during_a_spaces_read() {
    use std::time::Duration;
    let dir = tempfile::tempdir().unwrap();
    let (fake, engine, _, session) = local(dir.path()).await;
    fake.stall_spaces
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let list = engine.list_tools_for(&session);
    tokio::pin!(list);
    assert!(
        tokio::time::timeout(Duration::from_millis(20), &mut list)
            .await
            .is_err()
    );
    assert_eq!(fake.called(|c| matches!(c, AccountCall::Spaces)), 1);
    engine.block();
    assert!(
        tokio::time::timeout(Duration::from_secs(1), list)
            .await
            .expect("tools/list kept its SDK handler alive")
            .is_empty()
    );
}

#[tokio::test]
async fn fxc2_a_stuck_http_handler_cannot_prevent_durable_revocation() {
    let dir = tempfile::tempdir().unwrap();
    let (_, engine, _, _) = local(dir.path()).await;
    let held = engine.track_http_manager();
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), engine.disable())
        .await
        .expect("Stop must time out and persist anyway");
    assert!(result.is_err());
    assert!(!super::access::Access::open(dir.path()).enabled());
    drop(held);
    engine.disable().await.unwrap();
}

#[tokio::test]
async fn fxc2_locked_space_posts_have_public_metadata_but_private_calls_stay_hidden() {
    let dir = tempfile::tempdir().unwrap();
    let (_, engine, owner, session) = local(dir.path()).await;
    owner.switch(String::new());
    let send = json!({"space":space(), "channel":public(), "text":"TEST secret"});
    call(&engine, &session, "send_message", send).await.unwrap();
    let _ = call(
        &engine,
        &session,
        "read_user_dm",
        json!({"account":friend_a()}),
    )
    .await;
    let _ = call(
        &engine,
        &session,
        "create_yapp",
        json!({"save":true,"name":"TEST","files":app_files()}),
    )
    .await;
    let _ = call(&engine, &session, "send_yapp", json!({"yapp":"mine:TEST"})).await;
    for account in [owner_id(), hexid("0b")] {
        owner.switch(account);
        let activity = serde_json::to_value(engine.activity(10)).unwrap();
        assert_eq!(activity.as_array().unwrap().len(), 1, "{activity}");
        assert!(activity[0]["timeMs"].is_number());
        assert_eq!(activity[0]["what"], "send_message");
        assert_eq!(activity[0]["result"], "ok");
        assert_eq!(activity[0].as_object().unwrap().len(), 3);
    }
}

#[tokio::test]
async fn fxc2_activity_projects_only_unambiguous_bot_metadata_from_http_lines() {
    let dir = tempfile::tempdir().unwrap();
    let (_, engine, _, _) = local(dir.path()).await;
    engine
        .audit()
        .append("1 http tool=send_message space=abcd result=ok ms=8");
    engine
        .audit()
        .append("2 http tool=read_user_dm account=abcd result=ok ms=4");
    engine
        .audit()
        .append("3 http tool=send_yapp result=ok ms=3");
    engine
        .audit()
        .append("4 http tool=send_message own_text=\" TEST result=private \" result=ok ms=2");
    assert_eq!(
        serde_json::to_value(engine.activity(10)).unwrap(),
        json!([{"timeMs":1, "what":"send_message", "result":"ok"}])
    );
}

#[tokio::test]
async fn fxc2_locked_owner_reply_refers_to_the_lock_not_the_grant() {
    let dir = tempfile::tempdir().unwrap();
    let (_, engine, owner, session) = local(dir.path()).await;
    grant(&engine, |policy| {
        policy.reply = Scope::of(vec![Target::AllDms])
    });
    owner.switch(String::new());
    let result = call(
        &engine,
        &session,
        "send_user_dm",
        json!({"account":friend_a(),"text":"TEST"}),
    )
    .await;
    assert_eq!(result.unwrap_err().code, "app_locked");
}

#[tokio::test]
async fn fxc2_locked_approval_returns_app_locked_and_queues_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (_, engine, owner, session) = local(dir.path()).await;
    set(&engine, |s| {
        s.grants.create_yapp = Scope::of(vec![Target::AllSpaces])
    });
    owner.switch(String::new());
    let args = json!({"space":space(),"channel":public(),"name":"TEST","files":app_files()});
    let refusal = call(&engine, &session, "create_yapp", args.clone())
        .await
        .unwrap_err();
    assert_eq!(refusal.code, "app_locked");
    owner.switch(owner_id());
    assert!(engine.approvals().is_empty());
    assert_eq!(
        call(&engine, &session, "create_yapp", args).await.unwrap()["status"],
        "pending_approval"
    );
}

#[tokio::test]
async fn fxc_a_key_rotated_by_another_account_has_no_owner_access() {
    let dir = tempfile::tempdir().unwrap();
    let (_fake, engine, owner, old_session) = local(dir.path()).await;
    grant(&engine, |policy| {
        policy.read = Scope::of(vec![Target::AllDms])
    });
    let read = json!({"account": friend_a()});
    assert!(
        call(&engine, &old_session, "read_user_dm", read.clone())
            .await
            .is_ok()
    );
    *owner.account.lock().unwrap() = hexid("0b");
    let token = engine.rotate().unwrap();
    *owner.account.lock().unwrap() = owner_id();
    let session = authorized(&engine, &token);
    assert_eq!(
        call(&engine, &session, "read_user_dm", read.clone())
            .await
            .unwrap_err()
            .code,
        "forbidden"
    );
    grant(&engine, |policy| {
        policy.read = Scope::of(vec![Target::AllDms])
    });
    assert!(
        call(&engine, &session, "read_user_dm", read.clone())
            .await
            .is_ok()
    );
    assert_eq!(
        call(&engine, &old_session, "read_user_dm", read.clone())
            .await
            .unwrap_err()
            .code,
        "killed"
    );
    engine.disable().await.unwrap();
    let reenabled = authorized(&engine, &engine.enable().await.unwrap());
    assert_eq!(
        call(&engine, &reenabled, "read_user_dm", read)
            .await
            .unwrap_err()
            .code,
        "forbidden"
    );
}

#[tokio::test]
async fn fxc_a_foreign_account_cannot_view_or_decide_a_reply() {
    let dir = tempfile::tempdir().unwrap();
    let (_fake, engine, owner, session) = local(dir.path()).await;
    grant(&engine, |policy| {
        policy.reply = Scope::of(vec![Target::AllDms])
    });
    engine
        .audit()
        .append("1 http tool=send_user_dm own_text=\"TEST legacy draft\" result=ok");
    let held = call(
        &engine,
        &session,
        "send_user_dm",
        json!({"account": friend_a(), "text": "TEST private draft"}),
    )
    .await
    .unwrap();
    let id = held["approval_id"].as_str().unwrap();
    assert!(
        !engine.approvals()[0]
            .to_string()
            .contains("TEST private draft")
    );
    assert_eq!(
        engine.reply_preview(id).unwrap(),
        Some((friend_a(), "TEST private draft".to_owned()))
    );
    *owner.account.lock().unwrap() = hexid("0b");
    assert!(engine.approvals().is_empty());
    assert!(engine.activity(50).is_empty());
    assert!(engine.activity_for(Some(&owner_id()), 50).is_empty());
    assert!(engine.reply_preview(id).is_err());
    assert!(engine.decide(id, true).await.is_err());
    assert!(engine.decide(id, false).await.is_err());
    assert_eq!(
        call(
            &engine,
            &session,
            "approval_status",
            json!({"approval_id": id})
        )
        .await
        .unwrap_err()
        .code,
        "not_found"
    );
    assert!(
        !engine
            .audit()
            .tail(50)
            .join("\n")
            .contains("TEST private draft")
    );
    *owner.account.lock().unwrap() = owner_id();
    let activity = serde_json::to_value(engine.activity(50)).unwrap();
    assert_eq!(activity.as_array().unwrap().len(), 1);
    assert_eq!(activity[0]["what"], "send_user_dm");
    assert_eq!(activity[0]["result"], "pending_approval");
    assert_eq!(engine.decide(id, true).await.unwrap()["state"], "done");
}

#[tokio::test]
async fn fxc_my_yapps_cannot_be_listed_read_or_saved_for_another_account() {
    let dir = tempfile::tempdir().unwrap();
    let (fake, engine, owner, session) = local(dir.path()).await;
    set(&engine, |settings| {
        settings.grants.yapps = Scope::of(vec![Target::AllSpaces]);
        settings.grants.create_yapp = Scope::of(vec![Target::AllSpaces]);
        settings.create_yapp_ask_first = false;
    });
    let make = json!({"name": "TEST", "files": app_files(), "save": true});
    let send =
        json!({"yapp": format!("mine:{}", owner_id()), "space": space(), "channel": public()});
    let listed = call(&engine, &session, "list_yapps", json!({}))
        .await
        .unwrap();
    assert!(!listed.to_string().contains("mine:"));
    assert!(
        call(&engine, &session, "send_yapp", send.clone())
            .await
            .is_err()
    );
    assert!(
        call(&engine, &session, "create_yapp", make.clone())
            .await
            .is_err()
    );
    grant(&engine, |policy| policy.my_yapps = true);
    let listed = call(&engine, &session, "list_yapps", json!({}))
        .await
        .unwrap();
    assert!(listed.to_string().contains(&format!("mine:{}", owner_id())));
    assert_eq!(
        call(&engine, &session, "send_yapp", send).await.unwrap()["status"],
        "sent"
    );
    let held = call(&engine, &session, "create_yapp", make.clone())
        .await
        .unwrap();
    let id = held["approval_id"].as_str().unwrap();
    let foreign = hexid("0b");
    *owner.account.lock().unwrap() = foreign.clone();
    let listed = call(&engine, &session, "list_yapps", json!({}))
        .await
        .unwrap();
    assert!(!listed.to_string().contains("mine:"));
    assert!(
        call(
            &engine,
            &session,
            "send_yapp",
            json!({"yapp": format!("mine:{foreign}"),
        "space": space(), "channel": public()})
        )
        .await
        .is_err()
    );
    assert!(call(&engine, &session, "create_yapp", make).await.is_err());
    assert!(engine.decide(id, true).await.is_err());
    assert_eq!(
        fake.called(|c| matches!(c, AccountCall::SendYapp { .. })),
        1
    );
    *owner.account.lock().unwrap() = owner_id();
    assert_eq!(
        engine.decide(id, true).await.unwrap()["result"]["status"],
        "saved"
    );
}

#[tokio::test]
async fn fxc_retry_preserves_and_then_replaces_the_enabled_record() {
    let dir = tempfile::tempdir().unwrap();
    let (_fake, engine, token) = setup(dir.path(), true).await;
    engine.attach_owner_dms(FakeOwner::new());
    let record = dir.path().join(super::access::DOCUMENT);
    let saved = dir.path().join("saved");
    std::fs::rename(&record, &saved).unwrap();
    std::fs::create_dir(&record).unwrap();
    assert!(engine.disable().await.is_err());
    assert!(!engine.access().verify(&token, crate::events::now_ms()));
    std::fs::remove_dir(&record).unwrap();
    std::fs::rename(&saved, &record).unwrap();
    assert!(super::access::Access::open(dir.path()).verify(&token, crate::events::now_ms()));
    engine.disable().await.unwrap();
    let bytes = hub_store::data_key::read_document(dir.path(), super::access::DOCUMENT).unwrap();
    let doc: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(doc["enabled"], false);
    assert_eq!(doc["token_sha256"], "");
    let reopened = super::access::Access::open(dir.path());
    assert!(!reopened.enabled());
    assert!(!reopened.verify(&token, crate::events::now_ms()));
}

#[tokio::test]
async fn fxc_space_retries_survive_a_switch_and_lock() {
    let dir = tempfile::tempdir().unwrap();
    let (fake, engine, owner, session) = local(dir.path()).await;
    let send = json!({"space":space(), "channel":public(), "text":"hi", "idempotency_key":"retry"});
    let first = call(&engine, &session, "send_message", send.clone())
        .await
        .unwrap();
    for account in [hexid("0b"), String::new(), owner_id()] {
        owner.switch(account);
        assert_eq!(
            call(&engine, &session, "send_message", send.clone())
                .await
                .unwrap(),
            first
        );
    }
    assert_eq!(fake.called(|c| matches!(c, AccountCall::Send { .. })), 1);
}

#[tokio::test]
async fn fxc_private_retry_is_not_a_second_owners_send_or_approval() {
    let dir = tempfile::tempdir().unwrap();
    let (_, engine, owner, session) = local(dir.path()).await;
    let policy = OwnerPolicy {
        reply: Scope::of(vec![Target::AllDms]),
        ..OwnerPolicy::default()
    };
    for account in [owner_id(), hexid("0b")] {
        engine
            .access()
            .set_owner_policy(
                &account,
                engine.access().status().token_created_at_ms,
                policy.clone(),
            )
            .unwrap();
    }
    let reply = json!({"account":friend_a(), "text":"TEST private", "idempotency_key":"reply"});
    let held = call(&engine, &session, "send_user_dm", reply.clone())
        .await
        .unwrap();
    owner.switch(hexid("0b"));
    assert!(
        call(&engine, &session, "send_user_dm", reply.clone())
            .await
            .is_err()
    );
    assert!(engine.approvals().is_empty());
    owner.switch(owner_id());
    assert_eq!(
        call(&engine, &session, "send_user_dm", reply)
            .await
            .unwrap()["approval_id"],
        held["approval_id"]
    );
}

#[tokio::test]
async fn fxc_reopened_personal_person_never_reaches_a_space() {
    let dir = tempfile::tempdir().unwrap();
    let (_, engine, _, _) = local(dir.path()).await;
    let mut legacy = Settings::local();
    legacy.owner_account = owner_id();
    legacy.grants.owner_read = Scope::of(vec![Target::Person {
        account: friend_a(),
    }]);
    engine.access().set_settings(legacy.clone()).unwrap();
    let reopened = McpEngine::new(
        engine.host().clone(),
        Arc::new(Vec::new),
        Arc::new(Vec::new),
    );
    reopened.attach_owner_dms(FakeOwner::new());
    let session = authorized(&reopened, &reopened.rotate().unwrap());
    assert_eq!(super::access::Access::open(dir.path()).settings(), legacy);
    let list = call(&reopened, &session, "list_spaces", json!({}))
        .await
        .unwrap();
    assert_eq!(list["spaces"], json!([]));
}

#[tokio::test]
async fn fxc_personal_listing_resolves_owners_once_at_n_and_twice_n() {
    for n in [512, 1024] {
        let dir = tempfile::tempdir().unwrap();
        let (_, engine, token) = setup(dir.path(), true).await;
        let mut owner = FakeOwner::new();
        Arc::get_mut(&mut owner).unwrap().friend_count = n;
        engine.attach_owner_dms(owner.clone());
        grant(&engine, |policy| {
            policy.read = Scope::of(vec![Target::AllDms]);
            policy.read.exclude = (0..n)
                .step_by(2)
                .map(|i| Target::Person {
                    account: format!("{i:064x}"),
                })
                .collect();
            policy.reply = Scope::of(vec![Target::Dm {
                account: format!("{:064x}", 500),
            }]);
        });
        let listed = call(
            &engine,
            &authorized(&engine, &token),
            "list_user_dms",
            json!({}),
        )
        .await
        .unwrap();
        let rows = listed["friends"].as_array().unwrap();
        assert_eq!(rows.len(), n / 2 + 1);
        let excluded = rows
            .iter()
            .find(|row| row["account"] == format!("{:064x}", 500))
            .unwrap();
        assert_eq!(excluded["can_read"], false);
        assert_eq!(excluded["can_reply"], true);
        assert!(
            owner.lookups.load(std::sync::atomic::Ordering::Relaxed) <= 8,
            "owner resolved per friend"
        );
    }
}

#[tokio::test]
async fn the_owners_dms_open_per_friend_and_only_for_the_account_that_granted_them() {
    let dir = tempfile::tempdir().unwrap();
    let (_fake, engine, owner, session) = local(dir.path()).await;
    for tool in ["list_user_dms", "read_user_dm", "send_user_dm"] {
        assert!(
            !local_names(&engine, &session).await.contains(&tool),
            "{tool} is off by default"
        );
    }
    let read_a = json!({"account": friend_a()});
    assert_eq!(
        call(&engine, &session, "read_user_dm", read_a.clone())
            .await
            .unwrap_err()
            .code,
        "forbidden"
    );
    set(&engine, |settings| settings.history_days = None);
    grant(&engine, |policy| {
        policy.read = Scope::of(vec![Target::Dm {
            account: friend_a(),
        }]);
    });
    let listed = local_names(&engine, &session).await;
    assert!(listed.contains(&"list_user_dms") && listed.contains(&"read_user_dm"));
    assert!(!listed.contains(&"send_user_dm"), "reading is not replying");
    let friends = call(&engine, &session, "list_user_dms", json!({}))
        .await
        .unwrap();
    let friends = friends["friends"].as_array().unwrap();
    assert_eq!(friends.len(), 1, "only the friend the owner picked");
    assert_eq!(friends[0]["account"], friend_a());
    assert_eq!(friends[0]["can_reply"], false);
    let page = call(&engine, &session, "read_user_dm", read_a.clone())
        .await
        .unwrap();
    assert_eq!(
        page["messages"].as_array().unwrap().len(),
        2,
        "the personal history stays at seven days"
    );
    assert!(page["messages"][0]["text"]["untrusted"].is_object());
    assert!(page["messages"][1]["ai_sent_by"]["untrusted"].is_object());
    assert_eq!(
        call(
            &engine,
            &session,
            "read_user_dm",
            json!({"account": friend_b()})
        )
        .await
        .unwrap_err()
        .code,
        "forbidden",
        "a friend the owner did not pick"
    );
    // Another account opened in the app: the grant does not carry over.
    *owner.account.lock().unwrap() = hexid("0b");
    assert_eq!(
        call(&engine, &session, "read_user_dm", read_a.clone())
            .await
            .unwrap_err()
            .code,
        "forbidden"
    );
    assert!(
        !local_names(&engine, &session)
            .await
            .contains(&"read_user_dm")
    );
    *owner.account.lock().unwrap() = owner_id();
    assert!(
        call(&engine, &session, "read_user_dm", read_a)
            .await
            .is_ok()
    );
    // Reading never sends.
    let reply = json!({"account": friend_a(), "text": "on my way"});
    assert_eq!(
        call(&engine, &session, "send_user_dm", reply)
            .await
            .unwrap_err()
            .code,
        "forbidden"
    );
    assert!(owner.sent.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_reply_for_the_owner_waits_when_asked_and_always_carries_the_mark() {
    let dir = tempfile::tempdir().unwrap();
    let (fake, engine, owner, session) = local(dir.path()).await;
    grant(&engine, |policy| {
        policy.reply = Scope::of(vec![Target::Person {
            account: friend_a(),
        }]);
        // "Ask me first" is the default.
    });
    assert!(
        engine
            .access()
            .local_status(Some(&owner_id()))
            .unwrap()
            .1
            .unwrap()
            .reply_ask_first
    );
    let listed = local_names(&engine, &session).await;
    assert!(listed.contains(&"send_user_dm") && listed.contains(&"approval_status"));
    let reply = json!({"account": friend_a(), "text": "on my way"});
    let held = call(&engine, &session, "send_user_dm", reply.clone())
        .await
        .unwrap();
    assert_eq!(held["status"], "pending_approval");
    assert!(
        owner.sent.lock().unwrap().is_empty(),
        "nothing sent before the owner decides"
    );
    let waiting = engine.approvals();
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0]["tool"], "send_user_dm");
    assert!(waiting[0]["targets"].get("text").is_none());
    assert_eq!(
        engine
            .reply_preview(held["approval_id"].as_str().unwrap())
            .unwrap(),
        Some((friend_a(), "on my way".to_owned()))
    );
    // The notice goes to the app's own account and points at My bots.
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    assert_eq!(
        fake.called(|c| matches!(c, AccountCall::SendDirect { account, text }
            if *account == owner_id() && text.contains("My bots"))),
        1
    );
    let id = held["approval_id"].as_str().unwrap().to_owned();
    let decided = engine.decide(&id, true).await.unwrap();
    assert_eq!(decided["state"], "done");
    let sent = owner.sent.lock().unwrap().clone();
    assert_eq!(
        sent,
        vec![(
            friend_a(),
            "on my way".to_owned(),
            bot_id(),
            "Claude".to_owned()
        )],
        "sent once, as the owner, with the bot's id and name for the mark"
    );
    // Refused: nothing goes.
    let held = call(&engine, &session, "send_user_dm", reply.clone())
        .await
        .unwrap();
    engine
        .decide(held["approval_id"].as_str().unwrap(), false)
        .await
        .unwrap();
    assert_eq!(owner.sent.lock().unwrap().len(), 1);
    // A reply approved after the switch went off is not sent.
    let held = call(&engine, &session, "send_user_dm", reply.clone())
        .await
        .unwrap();
    grant(&engine, |policy| policy.reply = Scope::default());
    let late = engine
        .decide(held["approval_id"].as_str().unwrap(), true)
        .await
        .unwrap();
    assert_eq!(late["state"], "failed");
    assert_eq!(owner.sent.lock().unwrap().len(), 1);
    // "Send directly": no wait, still marked.
    grant(&engine, |policy| {
        policy.reply = Scope::of(vec![Target::AllDms]);
        policy.reply_ask_first = false;
    });
    let direct = call(
        &engine,
        &session,
        "send_user_dm",
        json!({"account": friend_b(), "text": "hi"}),
    )
    .await
    .unwrap();
    assert_eq!(direct["status"], "sent");
    assert_eq!(owner.sent.lock().unwrap().last().unwrap().3, "Claude");
    // Only friends, even with "all".
    let stranger = json!({"account": hexid("99"), "text": "hi"});
    assert_eq!(
        call(&engine, &session, "send_user_dm", stranger)
            .await
            .unwrap_err()
            .code,
        "not_found"
    );
    // MCP off stops it all.
    engine.disable().await.unwrap();
    assert_eq!(
        call(&engine, &session, "send_user_dm", reply)
            .await
            .unwrap_err()
            .code,
        "killed"
    );
}

#[tokio::test]
async fn a_server_bot_has_no_owner_dm_tools() {
    let dir = tempfile::tempdir().unwrap();
    let (_fake, engine, _) = setup(dir.path(), true).await;
    set(&engine, |s| {
        s.owner_account = owner_id();
        s.grants.owner_read = Scope::of(vec![Target::AllDms]);
        s.grants.owner_reply = Scope::of(vec![Target::AllDms]);
    });
    let listed = names(&engine).await;
    for tool in ["list_user_dms", "read_user_dm", "send_user_dm"] {
        assert!(
            !listed.contains(&tool),
            "{tool} needs the desktop app's account"
        );
    }
}

/// The bot account reports that its DM with the member changed (a DM arrived).
fn dm_arrived(fake: &Fake) {
    fake.invalidate(hub_app::StateInvalidation {
        sequence: 1,
        account_id: hub_core::ids::AccountId::from_bytes([0xb0; 32]),
        scopes: hub_app::BoundedInvalidationScopes::try_from_scopes([
            hub_app::StateInvalidationScope::Conversation {
                peer_account_id: hub_core::ids::AccountId::from_bytes([0x1e; 32]),
            },
        ])
        .unwrap(),
    });
}

fn message_event(author: String, text: &str, mentions_bot: bool) -> crate::events::Routed {
    crate::events::Routed {
        space: space(),
        actor: Some(author.clone()),
        text: Some(text.to_owned()),
        event: json!({"event": "message_created", "channel": public(), "mentions_bot": mentions_bot,
            "message": {"id": hexid("e0"), "text": text, "author": {"account": author, "name": "x"}}}),
    }
}

async fn events(engine: &McpEngine, session: &Session, cursor: &mut String) -> Vec<Value> {
    let page = call(
        engine,
        session,
        "wait_events",
        json!({"cursor": cursor.clone(), "timeout_s": 0}),
    )
    .await
    .unwrap();
    *cursor = page["cursor"].as_str().unwrap().to_owned();
    page["events"].as_array().unwrap().clone()
}

#[tokio::test]
async fn only_whitelisted_people_wake_the_agent_and_in_a_space_only_by_mention() {
    let dir = tempfile::tempdir().unwrap();
    let (_fake, engine, _) = setup(dir.path(), true).await;
    let session = Session::new("test");
    let first = call(&engine, &session, "wait_events", json!({"timeout_s": 0}))
        .await
        .unwrap();
    let mut cursor = first["cursor"].as_str().unwrap().to_owned();
    // The default: the owner only.
    engine.push_event(message_event(member(), "@bot hi", true));
    engine.push_event(message_event(super::tests::bot_owner(), "status?", false));
    let got = events(&engine, &session, &mut cursor).await;
    assert_eq!(
        got.len(),
        1,
        "a member's mention does not wake; the owner's message does"
    );
    assert_eq!(got[0]["message"]["text"]["untrusted"]["text"], "status?");
    // The owner whitelists the member: only their mentions wake.
    set(&engine, |s| {
        s.grants
            .wake
            .include
            .push(Target::Person { account: member() })
    });
    engine.push_event(message_event(member(), "just chatting", false));
    engine.push_event(message_event(member(), "@bot help", true));
    let got = events(&engine, &session, &mut cursor).await;
    assert_eq!(got.len(), 1);
    assert_eq!(got[0]["message"]["text"]["untrusted"]["text"], "@bot help");
    // Every message of whitelisted people, when the owner turns the mention rule off.
    set(&engine, |s| s.wake_mentions_only = false);
    engine.push_event(message_event(member(), "just chatting", false));
    assert_eq!(events(&engine, &session, &mut cursor).await.len(), 1);
    // Excluded again: nothing.
    set(&engine, |s| {
        s.grants
            .wake
            .exclude
            .push(Target::Person { account: member() })
    });
    engine.push_event(message_event(member(), "@bot again", true));
    assert!(events(&engine, &session, &mut cursor).await.is_empty());
    // Waking never widens reading: without read, not even the owner wakes it.
    set(&engine, |s| s.grants.read = Scope::default());
    engine.push_event(message_event(super::tests::bot_owner(), "status?", false));
    assert!(events(&engine, &session, &mut cursor).await.is_empty());
}

#[tokio::test]
async fn a_dm_to_the_bot_from_someone_who_may_wake_it_is_an_event() {
    let dir = tempfile::tempdir().unwrap();
    let (fake, engine, _) = setup(dir.path(), true).await;
    let session = Session::new("test");
    set(&engine, |s| {
        s.grants.read.include.push(Target::AllDms);
        s.grants
            .wake
            .include
            .push(Target::Person { account: member() });
    });
    let first = call(&engine, &session, "wait_events", json!({"timeout_s": 0}))
        .await
        .unwrap();
    let mut cursor = first["cursor"].as_str().unwrap().to_owned();
    tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
    // The scripted DM page dates its message 1 s before each read: newer than the session's
    // start; the account reports the conversation changed.
    dm_arrived(&fake);
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    let got = events(&engine, &session, &mut cursor).await;
    let dm = got
        .iter()
        .find(|e| e["event"] == "dm_message")
        .expect("a dm event");
    assert_eq!(dm["account"], member());
    assert!(dm["message"]["text"]["untrusted"].is_object());
    // Not whitelisted: no DM event.
    set(&engine, |s| s.grants.wake = Scope::of(vec![Target::Owner]));
    tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
    dm_arrived(&fake);
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(
        events(&engine, &session, &mut cursor)
            .await
            .iter()
            .all(|e| e["event"] != "dm_message")
    );
}

#[tokio::test]
async fn search_and_reading_around_keep_the_read_scope_and_the_window() {
    let dir = tempfile::tempdir().unwrap();
    let (_fake, engine, _) = setup(dir.path(), true).await;
    let session = Session::new("test");
    let found = call(
        &engine,
        &session,
        "search_messages",
        json!({"space": space(), "text": "chess", "channel": public()}),
    )
    .await
    .unwrap();
    let messages = found["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 2, "the old one is outside the window");
    let by_member = call(
        &engine,
        &session,
        "search_messages",
        json!({"space": space(), "text": "chess", "author": member()}),
    )
    .await
    .unwrap();
    assert_eq!(by_member["messages"].as_array().unwrap().len(), 1);
    // Read granted for one person only: the other author's messages are left out.
    set(&engine, |s| {
        s.grants.read = Scope::of(vec![Target::Person { account: member() }])
    });
    let narrowed = call(
        &engine,
        &session,
        "search_messages",
        json!({"space": space(), "text": "chess", "channel": public()}),
    )
    .await
    .unwrap();
    assert_eq!(narrowed["messages"].as_array().unwrap().len(), 1);
    assert!(!narrowed.to_string().contains("owner on"));
    let around = call(
        &engine,
        &session,
        "read_messages",
        json!({"space": space(), "channel": public(), "around": super::tests::recent_message()}),
    )
    .await
    .unwrap();
    assert_eq!(around["messages"].as_array().unwrap().len(), 1);
    // Nothing granted: the Space is invisible.
    set(&engine, |s| s.grants.read = Scope::default());
    assert_eq!(
        call(
            &engine,
            &session,
            "search_messages",
            json!({"space": space(), "text": "x"})
        )
        .await
        .unwrap_err()
        .code,
        "not_found"
    );
}

fn app_files() -> Value {
    json!({"index.html": "<!doctype html><title>Dice</title><script src=\"app.js\"></script>",
        "app.js": "document.body.textContent = 1 + Math.floor(Math.random() * 6);",
        "style.css": "body { font: 2em sans-serif; }"})
}

#[tokio::test]
async fn create_yapp_packages_checks_and_waits_for_the_owner() {
    let dir = tempfile::tempdir().unwrap();
    let (fake, engine, _) = setup(dir.path(), true).await;
    let session = Session::new("test");
    let make = json!({"name": "Dice", "description": "Roll a die", "files": app_files(),
        "space": space(), "channel": public()});
    assert!(
        !names(&engine).await.contains(&"create_yapp"),
        "off by default"
    );
    assert_eq!(
        call(&engine, &session, "create_yapp", make.clone())
            .await
            .unwrap_err()
            .code,
        "not_found"
    );
    set(&engine, |s| {
        s.grants.create_yapp = Scope::of(vec![Target::AllSpaces])
    });
    assert!(names(&engine).await.contains(&"create_yapp"));
    let held = call(&engine, &session, "create_yapp", make.clone())
        .await
        .unwrap();
    assert_eq!(
        held["status"], "pending_approval",
        "ask first is the default"
    );
    assert_eq!(
        fake.called(|c| matches!(c, AccountCall::SendYapp { .. })),
        0
    );
    let done = engine
        .decide(held["approval_id"].as_str().unwrap(), true)
        .await
        .unwrap();
    assert_eq!(done["state"], "done", "{done}");
    let calls = fake.calls.lock().unwrap().clone();
    let bundle = calls
        .iter()
        .find_map(|c| match c {
            AccountCall::SendYapp {
                yapp: crate::account::YappSource::Bundle { bytes, file_name },
                title,
                ..
            } => {
                assert_eq!(file_name, "dice.xdc");
                assert_eq!(title.as_deref(), Some("Dice"));
                Some(bytes.clone())
            }
            _ => None,
        })
        .expect("the Yapp was posted");
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bundle)).unwrap();
    let mut manifest = String::new();
    std::io::Read::read_to_string(&mut zip.by_name("manifest.toml").unwrap(), &mut manifest)
        .unwrap();
    assert!(manifest.contains("name = \"Dice\"") && manifest.contains("Roll a die"));
    assert!(zip.by_name("app.js").is_ok());
    // Refused before anything is packaged or asked.
    for (files, why) in [
        (
            json!({"index.html": "<script src=\"https://cdn.example/x.js\"></script>"}),
            "network",
        ),
        (
            json!({"index.html": "<img src=\"//tracker.example/p.png\">"}),
            "network",
        ),
        (json!({"app.js": "1"}), "no index"),
        (
            json!({"index.html": "x", "manifest.toml": "name = \"x\""}),
            "manifest",
        ),
        (json!({"index.html": "x", "../evil.js": "1"}), "path"),
        (json!({"index.html": "x", "run.exe": "MZ"}), "type"),
    ] {
        engine.reset_meters();
        let mut bad = make.clone();
        bad["files"] = files;
        assert_eq!(
            call(&engine, &session, "create_yapp", bad)
                .await
                .unwrap_err()
                .code,
            "invalid",
            "{why}"
        );
    }
    // Send directly when the owner turns ask-first off; a DM needs the scope for that DM.
    engine.reset_meters();
    set(&engine, |s| s.create_yapp_ask_first = false);
    let sent = call(&engine, &session, "create_yapp", make.clone())
        .await
        .unwrap();
    assert_eq!(sent["status"], "sent");
    assert_eq!(sent["bundle_hash"], hexid("ab"));
    let to_dm = json!({"name": "Dice", "files": app_files(), "account": member()});
    assert_eq!(
        call(&engine, &session, "create_yapp", to_dm.clone())
            .await
            .unwrap_err()
            .code,
        "forbidden"
    );
    set(&engine, |s| {
        s.grants
            .create_yapp
            .include
            .push(Target::Dm { account: member() })
    });
    assert_eq!(
        call(&engine, &session, "create_yapp", to_dm).await.unwrap()["status"],
        "sent"
    );
    // Keeping it in My Yapps needs the desktop app's account.
    let save = json!({"name": "Dice", "files": app_files(), "save": true});
    assert_eq!(
        call(&engine, &session, "create_yapp", save)
            .await
            .unwrap_err()
            .code,
        "forbidden"
    );
}

#[tokio::test]
async fn existing_yapps_are_listed_and_posted_within_the_yapp_scope() {
    let dir = tempfile::tempdir().unwrap();
    let (fake, engine, _) = setup(dir.path(), true).await;
    let session = Session::new("test");
    assert!(!names(&engine).await.contains(&"list_yapps"));
    set(&engine, |s| {
        s.grants.yapps = Scope::of(vec![Target::Channel {
            space: space(),
            channel: public(),
        }])
    });
    let listed = call(&engine, &session, "list_yapps", json!({}))
        .await
        .unwrap();
    assert_eq!(listed["yapps"][0]["yapp"], "official:checklist.xdc");
    assert!(listed["yapps"][0]["description"]["untrusted"].is_object());
    let send = json!({"yapp": "official:checklist.xdc", "space": space(), "channel": public()});
    assert_eq!(
        call(&engine, &session, "send_yapp", send).await.unwrap()["status"],
        "sent"
    );
    assert_eq!(
        fake.called(|c| matches!(c, AccountCall::SendYapp { .. })),
        1
    );
    let elsewhere = json!({"yapp": "official:checklist.xdc", "space": space(), "channel": super::tests::private()});
    assert!(
        call(&engine, &session, "send_yapp", elsewhere)
            .await
            .is_err()
    );
    let unknown = json!({"yapp": "https://x", "space": space(), "channel": public()});
    assert_eq!(
        call(&engine, &session, "send_yapp", unknown)
            .await
            .unwrap_err()
            .code,
        "invalid"
    );
}

// Review 2026-12-13 (part 4): each test below failed before its fix.

/// Finding 4: an approval of `create_yapp` shows what the owner judges.
#[tokio::test]
async fn a_waiting_create_yapp_shows_its_name_files_target_and_hash() {
    let dir = tempfile::tempdir().unwrap();
    let (_fake, engine, _) = setup(dir.path(), true).await;
    let session = Session::new("test");
    set(&engine, |s| {
        s.grants.create_yapp = Scope::of(vec![Target::AllSpaces])
    });
    let held = call(
        &engine,
        &session,
        "create_yapp",
        json!({"name": "Dice",
        "description": "Roll a die", "files": app_files(), "space": space(), "channel": public()}),
    )
    .await
    .unwrap();
    assert_eq!(held["status"], "pending_approval");
    let waiting = engine.approvals();
    let targets = &waiting[0]["targets"];
    assert_eq!(targets["name"], "Dice");
    assert_eq!(targets["description"], "Roll a die");
    assert_eq!(targets["save"], false);
    assert_eq!(targets["channel"], public());
    assert_eq!(targets["bundle_hash"], hexid("ab"));
    let files = targets["files"].as_array().expect("file list");
    assert_eq!(files.len(), 3);
    assert!(
        files
            .iter()
            .any(|f| f["path"] == "index.html" && f["bytes"].as_u64().unwrap() > 0)
    );
    assert!(
        !waiting[0].to_string().contains("Math.random"),
        "sizes, not contents"
    );
}

/// Finding 5: a private channel one permission names opens it to that permission only, and
/// a person, role or owner target passes the same private gate.
#[tokio::test]
async fn a_private_channel_named_by_one_permission_stays_closed_to_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let (_fake, engine, _) = setup(dir.path(), true).await;
    let session = Session::new("test");
    set(&engine, |s| {
        s.grants.read = Scope::of(vec![Target::Person { account: member() }]);
        s.grants.send = Scope::of(vec![Target::Channel {
            space: space(),
            channel: super::tests::private(),
        }]);
    });
    let read = call(
        &engine,
        &session,
        "read_messages",
        json!({"space": space(), "channel": super::tests::private()}),
    )
    .await;
    assert!(
        read.is_err() || read.unwrap()["messages"].as_array().unwrap().is_empty(),
        "naming the channel for sending does not open it for reading by person"
    );
    // Named for reading too: the person's messages show.
    set(&engine, |s| {
        s.grants.read.include.push(Target::Channel {
            space: space(),
            channel: super::tests::private(),
        })
    });
    let read = call(
        &engine,
        &session,
        "read_messages",
        json!({"space": space(), "channel": super::tests::private()}),
    )
    .await
    .unwrap();
    assert!(!read["messages"].as_array().unwrap().is_empty());
}

/// Finding 6: turning MCP off ends a waiting `wait_events` at once with `killed`.
#[tokio::test]
async fn turning_mcp_off_ends_a_waiting_wait_events() {
    let dir = tempfile::tempdir().unwrap();
    let (_fake, engine, _) = setup(dir.path(), true).await;
    let session = Session::new("test");
    let first = call(&engine, &session, "wait_events", json!({"timeout_s": 0}))
        .await
        .unwrap();
    let cursor = first["cursor"].as_str().unwrap().to_owned();
    let waiting = {
        let engine = Arc::clone(&engine);
        tokio::spawn(async move {
            let started = std::time::Instant::now();
            let answer = call(
                &engine,
                &Session::new("test"),
                "wait_events",
                json!({"cursor": cursor, "timeout_s": 20}),
            )
            .await;
            (answer, started.elapsed())
        })
    };
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    engine.disable().await.unwrap();
    let (answer, took) = waiting.await.unwrap();
    assert!(
        took < std::time::Duration::from_secs(5),
        "ended after {took:?}"
    );
    assert_eq!(answer.unwrap_err().code, "killed");
    let _ = session;
}

/// Finding 7: no DM page is read while nothing arrived; an arrival reads only that peer.
#[tokio::test]
async fn dm_wake_reads_only_the_peer_whose_conversation_changed() {
    let dir = tempfile::tempdir().unwrap();
    let (fake, engine, _) = setup(dir.path(), true).await;
    let session = Session::new("test");
    set(&engine, |s| {
        s.grants.read.include.push(Target::AllDms);
        s.grants
            .wake
            .include
            .push(Target::Person { account: member() });
    });
    let first = call(&engine, &session, "wait_events", json!({"timeout_s": 0}))
        .await
        .unwrap();
    let mut cursor = first["cursor"].as_str().unwrap().to_owned();
    let reads = || fake.called(|c| matches!(c, AccountCall::DirectMessages { .. }));
    let before = reads();
    let quiet = call(
        &engine,
        &session,
        "wait_events",
        json!({"cursor": cursor.clone(), "timeout_s": 3}),
    )
    .await
    .unwrap();
    assert!(quiet["events"].as_array().unwrap().is_empty());
    assert_eq!(
        reads(),
        before,
        "no DM page is read while no conversation changed"
    );
    cursor = quiet["cursor"].as_str().unwrap().to_owned();
    tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
    fake.invalidate(hub_app::StateInvalidation {
        sequence: 1,
        account_id: hub_core::ids::AccountId::from_bytes([0xb0; 32]),
        scopes: hub_app::BoundedInvalidationScopes::try_from_scopes([
            hub_app::StateInvalidationScope::Conversation {
                peer_account_id: hub_core::ids::AccountId::from_bytes([0x1e; 32]),
            },
        ])
        .unwrap(),
    });
    let woke = call(
        &engine,
        &session,
        "wait_events",
        json!({"cursor": cursor, "timeout_s": 5}),
    )
    .await
    .unwrap();
    assert!(
        woke["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["event"] == "dm_message")
    );
    assert_eq!(reads(), before + 1, "one page, of the peer that changed");
}

/// Finding 8: when the member lookup fails, a role exclusion in that Space drops the message.
#[tokio::test]
async fn an_unknown_role_never_slips_past_a_role_exclusion() {
    let dir = tempfile::tempdir().unwrap();
    let (fake, engine, _) = setup(dir.path(), true).await;
    let session = Session::new("test");
    set(&engine, |s| {
        s.grants.read = Scope {
            include: vec![Target::AllSpaces],
            exclude: vec![Target::Role {
                space: space(),
                role: hexid("7a"),
            }],
        };
    });
    fake.fail_members
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let read = call(
        &engine,
        &session,
        "read_messages",
        json!({"space": space(), "channel": public()}),
    )
    .await
    .unwrap();
    assert!(read["messages"].as_array().unwrap().is_empty(), "{read}");
    // Without a role exclusion, the lookup's failure costs nothing.
    set(&engine, |s| {
        s.grants.read = Scope::of(vec![Target::AllSpaces])
    });
    let read = call(
        &engine,
        &session,
        "read_messages",
        json!({"space": space(), "channel": public()}),
    )
    .await
    .unwrap();
    assert!(!read["messages"].as_array().unwrap().is_empty());
}

/// Finding 3: names Windows cannot hold are refused for sent files and Yapp files; a Yapp
/// named like a device gets a file name Windows can keep.
#[tokio::test]
async fn names_windows_cannot_hold_are_refused_for_files_and_yapps() {
    let dir = tempfile::tempdir().unwrap();
    let (fake, engine, _) = setup(dir.path(), true).await;
    let session = Session::new("test");
    set(&engine, |s| {
        s.grants.send_file = Scope::of(vec![Target::AllSpaces]);
        s.grants.create_yapp = Scope::of(vec![Target::AllSpaces]);
        s.create_yapp_ask_first = false;
    });
    for name in ["CON.txt", "nul", "a?b.txt", "x:y.txt", "trail."] {
        engine.reset_meters();
        let sent = call(
            &engine,
            &session,
            "send_file",
            json!({"space": space(), "channel": public(),
            "data": data_encoding::BASE64.encode(b"x"), "name": name}),
        )
        .await
        .unwrap_err();
        assert_eq!(sent.code, "invalid", "{name}");
    }
    engine.reset_meters();
    let mut files = app_files();
    files["com1.js"] = json!("1");
    let refused = call(
        &engine,
        &session,
        "create_yapp",
        json!({"name": "Dice", "files": files,
        "space": space(), "channel": public()}),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.code, "invalid");
    engine.reset_meters();
    call(
        &engine,
        &session,
        "create_yapp",
        json!({"name": "Con", "files": app_files(),
        "space": space(), "channel": public()}),
    )
    .await
    .unwrap();
    assert_eq!(
        fake.called(|c| matches!(c, AccountCall::SendYapp {
            yapp: crate::account::YappSource::Bundle { file_name, .. }, .. } if file_name == "yapp-con.xdc")),
        1
    );
}

/// Finding 10: the scope editor lists the bot's own Spaces (with channels and roles) and the
/// bot's own friends.
#[tokio::test]
async fn the_directory_lists_the_bots_spaces_channels_roles_and_friends() {
    let dir = tempfile::tempdir().unwrap();
    let (_fake, engine, _) = setup(dir.path(), true).await;
    let listed = engine.directory().await.unwrap();
    let spaces = listed["spaces"].as_array().unwrap();
    assert_eq!(spaces.len(), 1);
    assert_eq!(spaces[0]["space"], space());
    assert_eq!(spaces[0]["channels"].as_array().unwrap().len(), 2);
    assert_eq!(spaces[0]["channels"][1]["private"], true);
    assert_eq!(spaces[0]["roles"][0]["role"], hexid("7a"));
    let friends = listed["friends"].as_array().unwrap();
    assert_eq!(friends.len(), 1, "accepted friends only");
    assert_eq!(friends[0]["account"], member());
}
