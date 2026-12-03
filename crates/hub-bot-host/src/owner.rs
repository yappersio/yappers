//! The bot side of owners: pairing codes, owner grants, and control commands from owners.
//!
//! - **`bot owner pair`** shows a one-time code (10 minutes, single use) holding the bot's
//!   friend invite. While a code is open the bot accepts incoming friend requests; the owner's
//!   app then sends a pairing proof made with the code. A matching proof makes the sender a
//!   *pending* owner, logged with the words of this pairing (code and redeemer, which the
//!   owner's app shows too); nothing is granted until the operator runs `bot owner approve`.
//!   A leaked code therefore gets a stranger nothing but a pending line with other words.
//!   Anyone accepted in the window who never proves is removed again later, also after a
//!   restart (the accepts are kept in the settings).
//! - **`bot owner add <code>`** takes a code the owner's app shows: the bot asks the owner for
//!   friendship and, once accepted, sends its proof and its grant.
//! - **Control commands** are taken only from a current owner, only when fresh (a sequence
//!   number growing per sending device, recorded before the command runs, and an issue time
//!   within the allowed clock skew). A stale command from an owner is answered `expired`, so
//!   its app can say so; anything from a non-owner is dropped and logged without content.
//!   Removing an owner sends it a revoked grant.
use crate::account::{AccountCall, BotAccount};
use crate::bot::{Bot, Origin, Owner, PendingOwner};
use crate::control::{ControlCommand, ControlError};
use hub_app::bot_owner::{
    BotOwnerPacket, BotOwnerPacketKind, PairingCodes, pairing_words, prove, redeemer_words,
};
use hub_core::{
    bot_owner::{
        BOT_PAIR_CODE_LIFETIME_MS, BotControlReply, BotControlRequest, BotOwnerGrant, BotPairCode,
        BotPairProof, BotPairRole,
    },
    bounded::{BoundedBytes, BoundedString},
    codec::{OpaqueExtensions, decode_canonical_body, encode_canonical_body},
    ids::AccountId,
    wire::WireVersion,
};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

/// How often the service looks at friend requests and pending `owner add`s.
const TICK: Duration = Duration::from_secs(2);

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

pub fn hex(account: AccountId) -> String {
    data_encoding::HEXLOWER.encode(account.as_bytes())
}

pub fn parse_account(text: &str) -> Option<AccountId> {
    let bytes = data_encoding::HEXLOWER.decode(text.as_bytes()).ok()?;
    Some(AccountId::from_bytes(bytes.try_into().ok()?))
}

/// An `owner add` waiting for the owner to accept the bot's friend request.
struct PendingAdd {
    code: BotPairCode,
}

pub struct OwnerService {
    account: Arc<dyn BotAccount>,
    bot: Arc<Bot>,
    codes: PairingCodes,
    adds: Mutex<Vec<PendingAdd>>,
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

/// An account's short form for logs and the CLI: its first 12 hex characters.
fn short(account: &str) -> &str {
    account.get(..12).unwrap_or(account)
}

impl OwnerService {
    /// Starts following `account`'s bot-owner packets for `bot`.
    pub fn start(account: Arc<dyn BotAccount>, bot: Arc<Bot>) -> Arc<Self> {
        let service = Arc::new(Self {
            account,
            bot,
            codes: PairingCodes::default(),
            adds: Mutex::new(Vec::new()),
            task: Mutex::new(None),
        });
        let runner = Arc::clone(&service);
        *lock(&service.task) = Some(tokio::spawn(async move { runner.run().await }));
        service
    }

    pub fn stop(&self) {
        if let Some(task) = lock(&self.task).take() {
            task.abort();
        }
    }

    fn own(&self) -> Option<AccountId> {
        self.account.account_id().as_deref().and_then(parse_account)
    }

    async fn run(self: Arc<Self>) {
        let mut packets = self.account.subscribe_owner_packets();
        let mut tick = tokio::time::interval(TICK);
        loop {
            tokio::select! {
                _ = tick.tick() => self.tend().await,
                packet = packets.recv() => match packet {
                    Ok(packet) => self.receive(packet).await,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                },
            }
        }
    }

    /// `bot owner pair`: a code for the owner's app, with its comparison words.
    pub async fn pair_code(&self) -> Result<String, ControlError> {
        let own = self
            .own()
            .ok_or_else(|| ControlError::new("internal", "no account"))?;
        let invite = self
            .account
            .call(AccountCall::FriendInvite)
            .await
            .map_err(|e| ControlError::new(e.code.clone(), e.code))?;
        let invite = invite["invite"].as_str().unwrap_or_default().to_owned();
        let code = self
            .codes
            .issue(BotPairRole::BOT, own, invite, now_ms())
            .map_err(|e| ControlError::new("pairing", e.to_string()))?;
        let text = code
            .encode()
            .map_err(|_| ControlError::new("internal", "the code could not be encoded"))?;
        let warning = if self.bot.settings().allow_owner_install {
            "\nWARNING: owners of this bot may install code (allow-install is on): an owner \
             will be able to run code on this machine.\n"
        } else {
            ""
        };
        Ok(format!(
            "Pairing code for {} (valid 10 minutes, one use):\n\n{text}\n\nCode words: {}\n\
             Whoever enters it waits for `bot owner approve {} <account>`; compare the words \
             the log shows for that account with the owner's app first.\n{warning}",
            self.bot.name(),
            pairing_words(&code).join(" "),
            self.bot.name(),
        ))
    }

    /// `bot owner approve <account>`: makes a pending pairing an owner and sends its grant.
    pub async fn approve(&self, account: &str) -> Result<String, ControlError> {
        if !self.bot.is_pending_owner(account) {
            return Err(ControlError::new(
                "not_found",
                "no pairing from that account waits for approval",
            ));
        }
        self.grant(account, false).await;
        if !self.bot.is_owner(account) {
            return Err(ControlError::new(
                "owners_full",
                "a bot has at most 8 owners",
            ));
        }
        Ok(format!(
            "{} is an owner of {}.",
            short(account),
            self.bot.name()
        ))
    }

    /// `bot owner add <code>`: asks the owner for friendship; pairing completes once accepted.
    pub async fn pair_with_owner_code(&self, text: &str) -> Result<String, ControlError> {
        let code = BotPairCode::decode(text).map_err(|e| ControlError::invalid(e.to_string()))?;
        if code.role != BotPairRole::OWNER {
            return Err(ControlError::invalid(
                "this code was made by a bot, not by an owner's app",
            ));
        }
        if code.expires_at_ms <= now_ms() {
            return Err(ControlError::new(
                "expired",
                "the code expired; make a new one in the app",
            ));
        }
        self.account
            .call(AccountCall::FriendAdd {
                code: code.friend_invite.as_str().to_owned(),
            })
            .await
            .map_err(|e| ControlError::new(e.code.clone(), e.code))?;
        let own = self
            .own()
            .ok_or_else(|| ControlError::new("internal", "no account"))?;
        let words = redeemer_words(&code, own).join(" ");
        let owner = hex(code.issuer);
        lock(&self.adds).push(PendingAdd { code });
        Ok(format!(
            "Asked {owner} for friendship. Pairing completes when they accept in the app.\nWords to compare in the app: {words}"
        ))
    }

    async fn friends(&self) -> Vec<Value> {
        self.account
            .call(AccountCall::FriendList)
            .await
            .ok()
            .and_then(|v| v["friends"].as_array().cloned())
            .unwrap_or_default()
    }

    /// Accepts friend requests while a code is open, completes pending adds, and removes
    /// friends accepted in a window that closed without a proof.
    async fn tend(&self) {
        let now = now_ms();
        let open = self.codes.any_open(now);
        lock(&self.adds).retain(|add| add.code.expires_at_ms > now);
        let adds_waiting = !lock(&self.adds).is_empty();
        let stale = self
            .bot
            .take_stale_pairing_accepts(now.saturating_sub(BOT_PAIR_CODE_LIFETIME_MS))
            .unwrap_or_default();
        // A pairing nobody approved within its window expires, and its friendship goes.
        let expired = self
            .bot
            .take_expired_pending_owners(now.saturating_sub(crate::bot::PENDING_OWNER_FOR_MS))
            .unwrap_or_default();
        for account in expired {
            if !self.bot.is_owner(&account) {
                self.bot.host().logs().append(&format!(
                    "[host] the pairing of {} expired unapproved",
                    short(&account)
                ));
                let _ = self
                    .account
                    .call(AccountCall::FriendRemove { account })
                    .await;
            }
        }
        for account in stale {
            if !self.bot.is_owner(&account) && !self.bot.is_pending_owner(&account) {
                tracing::info!(bot = %self.bot.name(), "a friend accepted for pairing never proved; removed");
                let _ = self
                    .account
                    .call(AccountCall::FriendRemove { account })
                    .await;
            }
        }
        if !open && !adds_waiting {
            return;
        }
        for friend in self.friends().await {
            let account = friend["account"].as_str().unwrap_or_default().to_owned();
            if open
                && friend["canAccept"] == true
                && let Some(request) = friend["requestId"].as_str()
            {
                let request_id = request.to_owned();
                if self
                    .account
                    .call(AccountCall::FriendAccept { request_id })
                    .await
                    .is_ok()
                    && let Ok(Some(dropped)) = self.bot.note_pairing_accept(&account, now)
                    && !self.bot.is_owner(&dropped)
                    && !self.bot.is_pending_owner(&dropped)
                {
                    // SRV-13: the oldest accept gave its place; its friendship goes.
                    let _ = self
                        .account
                        .call(AccountCall::FriendRemove { account: dropped })
                        .await;
                }
            }
            if friend["state"] == "accepted" {
                let ready = {
                    let mut adds = lock(&self.adds);
                    adds.iter()
                        .position(|add| hex(add.code.issuer) == account)
                        .map(|index| adds.remove(index))
                };
                if let Some(add) = ready {
                    self.complete_add(add).await;
                }
            }
        }
    }

    async fn complete_add(&self, add: PendingAdd) {
        let Some(own) = self.own() else { return };
        let proof = prove(&add.code, own, now_ms());
        let Ok(payload) = encode_canonical_body(&proof) else {
            return;
        };
        let owner = hex(add.code.issuer);
        if self
            .send(&owner, BotOwnerPacketKind::Pair, payload)
            .await
            .is_err()
        {
            return;
        }
        self.grant(&owner, false).await;
    }

    async fn send(
        &self,
        account: &str,
        kind: BotOwnerPacketKind,
        payload: Vec<u8>,
    ) -> Result<(), ()> {
        self.account
            .call(AccountCall::SendPacket {
                account: account.to_owned(),
                content_type: kind.content_type().to_owned(),
                payload,
            })
            .await
            .map(|_| ())
            .map_err(|error| {
                tracing::info!(bot = %self.bot.name(), code = %error.code, "a bot-owner packet was not sent");
            })
    }

    /// Records `owner` (unless `revoked`) and sends it the bot's grant.
    async fn grant(&self, owner: &str, revoked: bool) {
        let (Some(own), Some(owner_id)) = (self.own(), parse_account(owner)) else {
            return;
        };
        let granted_at_ms = now_ms();
        if !revoked {
            if let Err(error) = self.bot.add_owner(Owner::new(owner, granted_at_ms)) {
                tracing::info!(bot = %self.bot.name(), code = %error.code, "an owner was not added");
                return;
            }
            self.bot
                .host()
                .logs()
                .append(&format!("[host] owner added: {}", short(owner)));
        }
        let grant = BotOwnerGrant {
            version: WireVersion::new(),
            bot: own,
            owner: owner_id,
            granted_at_ms,
            revoked,
            ext: OpaqueExtensions::default(),
        };
        if let Ok(payload) = encode_canonical_body(&grant) {
            let _ = self.send(owner, BotOwnerPacketKind::Grant, payload).await;
        }
    }

    async fn receive(&self, packet: BotOwnerPacket) {
        let peer = hex(packet.peer_account);
        match packet.kind {
            BotOwnerPacketKind::Pair => {
                let Ok(proof) = decode_canonical_body::<BotPairProof>(&packet.plaintext) else {
                    tracing::info!(bot = %self.bot.name(), "a malformed pairing proof was dropped");
                    return;
                };
                match self.codes.redeem(&proof, packet.peer_account, now_ms()) {
                    Ok(code) if code.role == BotPairRole::BOT => {
                        let words = redeemer_words(&code, packet.peer_account).join(" ");
                        if self
                            .bot
                            .add_pending_owner(PendingOwner {
                                account: peer.clone(),
                                words: words.clone(),
                                requested_at_ms: now_ms(),
                            })
                            .is_ok()
                        {
                            let line = format!(
                                "[host] paired {} ({words}); approve with: bot owner approve {} {peer}",
                                short(&peer),
                                self.bot.name()
                            );
                            self.bot.host().logs().append(&line);
                            tracing::info!(bot = %self.bot.name(), account = %short(&peer), %words, "a pairing waits for approval");
                        }
                    }
                    Ok(_) | Err(_) => {
                        tracing::info!(bot = %self.bot.name(), "a pairing proof was refused");
                    }
                }
            }
            BotOwnerPacketKind::Control => {
                let device = data_encoding::HEXLOWER.encode(packet.peer_device.as_bytes());
                self.control(&peer, &device, &packet.plaintext).await;
            }
            BotOwnerPacketKind::Grant | BotOwnerPacketKind::ControlReply => {}
        }
    }

    /// Takes one control command from `peer`'s `device`: only from a current owner, only fresh.
    pub async fn control(&self, peer: &str, device: &str, plaintext: &[u8]) {
        let Ok(request) = decode_canonical_body::<BotControlRequest>(plaintext) else {
            tracing::info!(bot = %self.bot.name(), "a malformed control command was dropped");
            return;
        };
        let Some(last_seq) = self.bot.owner_seq(peer, device) else {
            tracing::info!(bot = %self.bot.name(), "a control command from a non-owner was dropped");
            return;
        };
        let answer = if !request.is_fresh(last_seq, now_ms()) {
            tracing::info!(bot = %self.bot.name(), "a stale or replayed control command was dropped");
            // A replay of a taken sequence gets no answer; a command that waited too long is
            // told so its app can report it.
            if request.seq <= last_seq {
                return;
            }
            Err(ControlError::new(
                "expired",
                "the command reached the bot too late; send it again",
            ))
        } else if let Err(error) = self.bot.take_owner_seq(peer, device, request.seq) {
            Err(error)
        } else {
            self.run_command(peer, &request).await
        };
        self.reply(peer, request.request_id, answer).await;
    }

    async fn run_command(
        &self,
        peer: &str,
        request: &BotControlRequest,
    ) -> Result<Value, ControlError> {
        match ControlCommand::decode(request.kind, request.body.as_ref()) {
            Ok(command) => {
                let removed = match &command {
                    ControlCommand::OwnerRemove { account } => Some(account.clone()),
                    _ => None,
                };
                let answer = self
                    .bot
                    .execute(command, &Origin::Owner(peer.to_owned()))
                    .await;
                if let (Ok(_), Some(removed)) = (&answer, removed) {
                    self.grant(&removed, true).await;
                }
                answer
            }
            Err(error) => Err(error),
        }
    }

    async fn reply(&self, peer: &str, request_id: [u8; 16], answer: Result<Value, ControlError>) {
        let (ok, code, body) = match answer {
            Ok(result) => (
                true,
                String::new(),
                serde_json::to_vec(&result).unwrap_or_default(),
            ),
            Err(error) => (
                false,
                error.code,
                serde_json::to_vec(&json!(error.message)).unwrap_or_default(),
            ),
        };
        let (ok, code, body) = match BoundedBytes::new(body) {
            Ok(body) => (ok, code, body),
            Err(_) => (
                false,
                "too_large".to_owned(),
                BoundedBytes::new(br#""the answer is too large""#.to_vec())
                    .unwrap_or_else(|_| unreachable!("a short body fits")),
            ),
        };
        let code: String = code.chars().take(64).collect();
        let Ok(code) = BoundedString::new(code) else {
            return;
        };
        let reply = BotControlReply {
            version: WireVersion::new(),
            request_id,
            ok,
            code,
            body,
            ext: OpaqueExtensions::default(),
        };
        if let Ok(payload) = encode_canonical_body(&reply) {
            let _ = self
                .send(peer, BotOwnerPacketKind::ControlReply, payload)
                .await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bot::{ACCOUNT_DIR, create_root, fake::FakeAccount};
    use crate::supervisor::Limits;

    fn id(byte: u8) -> AccountId {
        AccountId::from_bytes([byte; 32])
    }

    const D1: &str = "d1";
    const D2: &str = "d2";

    fn request(seq: u64, issued_at_ms: u64, command: &ControlCommand) -> Vec<u8> {
        encode_canonical_body(&BotControlRequest {
            version: WireVersion::new(),
            request_id: [seq as u8 | 1; 16],
            seq,
            issued_at_ms,
            kind: command.kind(),
            body: BoundedBytes::new(command.body()).unwrap(),
            ext: OpaqueExtensions::default(),
        })
        .unwrap()
    }

    async fn setup_kind(
        local: bool,
    ) -> (
        tempfile::TempDir,
        Arc<Bot>,
        Arc<FakeAccount>,
        Arc<OwnerService>,
    ) {
        let root = tempfile::tempdir().unwrap();
        let bots = root.path().join("bots");
        let bot_root = create_root(&bots, "echo").unwrap();
        let account = FakeAccount::new(&bot_root.join(ACCOUNT_DIR));
        let bot = Bot::open(
            "echo",
            &bot_root,
            &bots,
            account.clone(),
            Limits::default(),
            local,
            Arc::default(),
        )
        .unwrap();
        let service = Arc::new(OwnerService {
            account: account.clone(),
            bot: Arc::clone(&bot),
            codes: PairingCodes::default(),
            adds: Mutex::new(Vec::new()),
            task: Mutex::new(None),
        });
        (root, bot, account, service)
    }

    async fn setup() -> (
        tempfile::TempDir,
        Arc<Bot>,
        Arc<FakeAccount>,
        Arc<OwnerService>,
    ) {
        setup_kind(false).await
    }

    fn sent(account: &FakeAccount, kind: BotOwnerPacketKind) -> Vec<Vec<u8>> {
        lock(&account.calls)
            .iter()
            .filter_map(|call| match call {
                AccountCall::SendPacket {
                    content_type,
                    payload,
                    ..
                } if content_type == kind.content_type() => Some(payload.clone()),
                _ => None,
            })
            .collect()
    }

    fn replies(account: &FakeAccount) -> Vec<BotControlReply> {
        sent(account, BotOwnerPacketKind::ControlReply)
            .iter()
            .map(|p| decode_canonical_body(p).unwrap())
            .collect()
    }

    #[tokio::test]
    async fn only_a_current_owners_fresh_commands_run() {
        let (_root, bot, fake, service) = setup().await;
        let owner = hex(id(7));
        let list = ControlCommand::OwnerList;
        let now = now_ms();
        // A non-owner is refused: nothing runs, nothing is answered.
        service.control(&owner, D1, &request(1, now, &list)).await;
        assert!(replies(&fake).is_empty());
        bot.add_owner(Owner::new(owner.clone(), 1)).unwrap();
        service.control(&owner, D1, &request(1, now, &list)).await;
        assert_eq!(replies(&fake).len(), 1);
        // The same sequence again: a replay, dropped without an answer.
        service.control(&owner, D1, &request(1, now, &list)).await;
        assert_eq!(replies(&fake).len(), 1);
        // Too old or from the future: not run, answered `expired`, the sequence not taken.
        service
            .control(&owner, D1, &request(2, now - 400_000, &list))
            .await;
        service
            .control(&owner, D1, &request(2, now + 400_000, &list))
            .await;
        let answered = replies(&fake);
        assert_eq!(answered.len(), 3);
        assert_eq!(answered[1].code.as_str(), "expired");
        assert_eq!(answered[2].code.as_str(), "expired");
        assert_eq!(bot.owner_seq(&owner, D1), Some(1));
        // A fresh one runs; the taken sequence survives a reopen.
        service.control(&owner, D1, &request(5, now, &list)).await;
        assert!(replies(&fake)[3].ok);
        assert_eq!(
            crate::bot::Settings::load(bot.root()).unwrap().owners[0].last_seq[D1],
            5
        );
        service.control(&owner, D1, &request(4, now, &list)).await;
        assert_eq!(replies(&fake).len(), 4);
    }

    /// M3: two devices of one owner, and a new grant after the app forgot the bot.
    #[tokio::test]
    async fn each_device_of_an_owner_counts_on_its_own_and_a_new_grant_starts_over() {
        let (_root, bot, fake, service) = setup().await;
        let owner = hex(id(7));
        let list = ControlCommand::OwnerList;
        bot.add_owner(Owner::new(owner.clone(), 1)).unwrap();
        let now = now_ms();
        service.control(&owner, D1, &request(9, now, &list)).await;
        // The owner's second device starts at 1, whatever the first one sent.
        service.control(&owner, D2, &request(1, now, &list)).await;
        assert_eq!(replies(&fake).len(), 2);
        assert!(replies(&fake).iter().all(|r| r.ok));
        // The app forgot the bot and paired again: the new grant starts every device over.
        bot.add_owner(Owner::new(owner.clone(), 2)).unwrap();
        assert_eq!(bot.owner_seq(&owner, D1), Some(0));
        service.control(&owner, D1, &request(1, now, &list)).await;
        assert_eq!(replies(&fake).len(), 3);
        assert!(replies(&fake)[2].ok);
    }

    /// L3: an owner removed between the owner check and taking its sequence is refused.
    #[tokio::test]
    async fn a_removed_owners_command_is_not_run() {
        let (_root, bot, _fake, _service) = setup().await;
        let owner = hex(id(7));
        bot.add_owner(Owner::new(owner.clone(), 1)).unwrap();
        bot.execute(
            ControlCommand::OwnerRemove {
                account: owner.clone(),
            },
            &Origin::Local,
        )
        .await
        .unwrap();
        assert_eq!(
            bot.take_owner_seq(&owner, D1, 1).unwrap_err().code,
            "not_owner"
        );
    }

    #[tokio::test]
    async fn a_removed_owner_is_refused_and_told() {
        let (_root, bot, fake, service) = setup().await;
        let first = hex(id(7));
        let second = hex(id(8));
        for owner in [&first, &second] {
            bot.add_owner(Owner::new(owner.clone(), 1)).unwrap();
        }
        let now = now_ms();
        service
            .control(
                &second,
                D1,
                &request(
                    1,
                    now,
                    &ControlCommand::OwnerRemove {
                        account: first.clone(),
                    },
                ),
            )
            .await;
        assert!(!bot.is_owner(&first));
        let grants = sent(&fake, BotOwnerPacketKind::Grant);
        let grant: BotOwnerGrant = decode_canonical_body(&grants[0]).unwrap();
        assert!(grant.revoked);
        assert_eq!(hex(grant.owner), first);
        let before = replies(&fake).len();
        service
            .control(&first, D1, &request(2, now, &ControlCommand::OwnerList))
            .await;
        assert_eq!(replies(&fake).len(), before);
    }

    #[tokio::test]
    async fn a_reply_carries_the_refusal_and_reserved_kinds_are_unsupported() {
        let (_root, bot, fake, service) = setup().await;
        let owner = hex(id(7));
        bot.add_owner(Owner::new(owner.clone(), 1)).unwrap();
        let mut automation = request(1, now_ms(), &ControlCommand::Status);
        let mut decoded: BotControlRequest = decode_canonical_body(&automation).unwrap();
        decoded.kind = 0x100;
        automation = encode_canonical_body(&decoded).unwrap();
        service.control(&owner, D1, &automation).await;
        let reply = &replies(&fake)[0];
        assert!(!reply.ok);
        assert_eq!(reply.code.as_str(), "unsupported");
    }

    async fn owner_install(
        service: &OwnerService,
        fake: &FakeAccount,
        owner: &str,
        seq: u64,
        source: &str,
    ) -> BotControlReply {
        let command = ControlCommand::ScriptSetFrom {
            source: source.to_owned(),
        };
        service
            .control(owner, D1, &request(seq, now_ms(), &command))
            .await;
        replies(fake).pop().unwrap()
    }

    /// H1: an owner installs code only where the operator allowed it; L1: never from this
    /// machine's files or a share, refused before the source is parsed.
    #[tokio::test]
    async fn an_owner_install_is_forbidden_until_the_operator_allows_it() {
        let (_root, bot, fake, service) = setup().await;
        let owner = hex(id(7));
        bot.add_owner(Owner::new(owner.clone(), 1)).unwrap();
        // Port 9 on loopback: the fetch fails at once, nothing is downloaded.
        let source = "https://127.0.0.1:9/bot.zip";
        let refused = owner_install(&service, &fake, &owner, 1, source).await;
        assert_eq!(refused.code.as_str(), "forbidden");
        bot.set_allow_owner_install(true).unwrap();
        let tried = owner_install(&service, &fake, &owner, 2, source).await;
        assert_eq!(
            tried.code.as_str(),
            "fetch_failed",
            "allowed: the fetch was tried"
        );
        let mut seq = 3;
        for local in [
            std::env::temp_dir().display().to_string(),
            r"\\server\share\bot.zip".to_owned(),
            "./bot.zip".to_owned(),
        ] {
            let reply = owner_install(&service, &fake, &owner, seq, &local).await;
            assert_eq!(reply.code.as_str(), "forbidden", "{local}");
            seq += 1;
        }
        bot.set_allow_owner_install(false).unwrap();
        let refused = owner_install(&service, &fake, &owner, seq, source).await;
        assert_eq!(refused.code.as_str(), "forbidden");
    }

    /// H1: a local bot (in the desktop app) never takes code from an owner.
    #[tokio::test]
    async fn a_local_bot_refuses_every_owner_install() {
        let (_root, bot, fake, service) = setup_kind(true).await;
        let owner = hex(id(7));
        bot.add_owner(Owner::new(owner.clone(), 1)).unwrap();
        assert_eq!(
            bot.set_allow_owner_install(true).unwrap_err().code,
            "forbidden"
        );
        let reply = owner_install(&service, &fake, &owner, 1, "https://127.0.0.1:9/bot.zip").await;
        assert_eq!(reply.code.as_str(), "forbidden");
        let confirm = ControlCommand::ScriptConfirm {
            hash: "00".repeat(32),
        };
        service
            .control(&owner, D1, &request(2, now_ms(), &confirm))
            .await;
        assert_eq!(replies(&fake).pop().unwrap().code.as_str(), "forbidden");
    }

    fn pair_packet(code: &BotPairCode, plaintext: Vec<u8>, peer: AccountId) -> BotOwnerPacket {
        BotOwnerPacket {
            local_account: code.issuer,
            peer_account: peer,
            peer_device: hub_core::ids::DeviceId::from_bytes([3; 32]),
            kind: BotOwnerPacketKind::Pair,
            plaintext,
            received_at_ms: now_ms(),
        }
    }

    async fn fresh_code(service: &OwnerService) -> BotPairCode {
        let text = service.pair_code().await.unwrap();
        let line = text
            .lines()
            .find(|l| l.starts_with("yappers-bot-pair:"))
            .unwrap();
        BotPairCode::decode(line).unwrap()
    }

    /// A pairing nobody approves expires after its window, and its friendship is removed.
    #[tokio::test]
    async fn an_unapproved_pairing_expires_and_its_friendship_goes() {
        let (_root, bot, fake, service) = setup().await;
        let stranger = hex(id(9));
        bot.add_pending_owner(PendingOwner {
            account: stranger.clone(),
            words: "a b c d".into(),
            requested_at_ms: now_ms() - crate::bot::PENDING_OWNER_FOR_MS - 1,
        })
        .unwrap();
        service.tend().await;
        assert!(!bot.is_pending_owner(&stranger));
        assert!(lock(&fake.calls).contains(&AccountCall::FriendRemove { account: stranger }));
    }

    /// M1: a proof makes a pending owner with the redeemer's words; only approve grants.
    #[tokio::test]
    async fn a_code_pairs_exactly_one_prover_once_and_only_after_approval() {
        let (_root, bot, fake, service) = setup().await;
        let code = fresh_code(&service).await;
        let owner = id(7);
        // A forged secret pairs nobody, and spends the code.
        let mut forged = code.clone();
        forged.secret = [1; 32];
        let proof = encode_canonical_body(&prove(&forged, owner, now_ms())).unwrap();
        service.receive(pair_packet(&code, proof, owner)).await;
        assert!(!bot.is_pending_owner(&hex(owner)));
        let code = fresh_code(&service).await;
        let proof = encode_canonical_body(&prove(&code, owner, now_ms())).unwrap();
        service
            .receive(pair_packet(&code, proof.clone(), owner))
            .await;
        // Pending, with the words of this redeemer; nothing granted yet.
        assert!(bot.is_pending_owner(&hex(owner)));
        assert!(!bot.is_owner(&hex(owner)));
        assert!(sent(&fake, BotOwnerPacketKind::Grant).is_empty());
        let pending = bot.settings().pending_owners[0].clone();
        assert_eq!(pending.words, redeemer_words(&code, owner).join(" "));
        assert_ne!(pending.words, redeemer_words(&code, id(9)).join(" "));
        assert!(
            bot.host()
                .logs()
                .tail(5)
                .iter()
                .any(|l| l.contains(&pending.words))
        );
        // The same proof again (single use), or from another account, adds nobody.
        let other = id(9);
        service.receive(pair_packet(&code, proof, other)).await;
        assert!(!bot.is_pending_owner(&hex(other)));
        assert_eq!(
            service.approve(&hex(other)).await.unwrap_err().code,
            "not_found"
        );
        // Approval makes the owner and sends the grant.
        service.approve(&hex(owner)).await.unwrap();
        assert!(bot.is_owner(&hex(owner)));
        assert!(!bot.is_pending_owner(&hex(owner)));
        assert_eq!(sent(&fake, BotOwnerPacketKind::Grant).len(), 1);
    }
}
