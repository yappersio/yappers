//! The bot side of owners: pairing codes, owner grants, and control commands from owners.
//!
//! - **`bot owner pair`** shows a one-time code (10 minutes, single use) holding the bot's
//!   friend invite. While a code is open the bot accepts incoming friend requests; the owner's
//!   app then sends a pairing proof made with the code. A matching proof makes the sender an
//!   owner and the bot sends it its grant. Anyone accepted in the window who never proves is
//!   removed again when the window closes.
//! - **`bot owner add <code>`** takes a code the owner's app shows: the bot asks the owner for
//!   friendship and, once accepted, sends its proof and its grant.
//! - **Control commands** are taken only from a current owner, only when fresh (a growing
//!   sequence number, recorded before the command runs, and an issue time within the allowed
//!   clock skew). Anything else is dropped and logged without content. Removing an owner sends
//!   it a revoked grant.
use crate::account::{AccountCall, BotAccount};
use crate::bot::{Bot, Origin, Owner};
use crate::control::{ControlCommand, ControlError};
use hub_app::bot_owner::{BotOwnerPacket, BotOwnerPacketKind, PairingCodes, pairing_words, prove};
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

/// A friend accepted while a pairing code was open, removed again unless it proves.
struct Accepted {
    account: String,
    at_ms: u64,
}

pub struct OwnerService {
    account: Arc<dyn BotAccount>,
    bot: Arc<Bot>,
    codes: PairingCodes,
    adds: Mutex<Vec<PendingAdd>>,
    accepted: Mutex<Vec<Accepted>>,
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl OwnerService {
    /// Starts following `account`'s bot-owner packets for `bot`.
    pub fn start(account: Arc<dyn BotAccount>, bot: Arc<Bot>) -> Arc<Self> {
        let service = Arc::new(Self {
            account,
            bot,
            codes: PairingCodes::default(),
            adds: Mutex::new(Vec::new()),
            accepted: Mutex::new(Vec::new()),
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
        Ok(format!(
            "Pairing code for {} (valid 10 minutes, one use):\n\n{text}\n\nWords to compare in the app: {}\n",
            self.bot.name(),
            pairing_words(&code).join(" ")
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
        let words = pairing_words(&code).join(" ");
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
        let stale: Vec<String> = {
            let mut accepted = lock(&self.accepted);
            let (stale, keep): (Vec<Accepted>, Vec<Accepted>) = accepted
                .drain(..)
                .partition(|a| a.at_ms.saturating_add(BOT_PAIR_CODE_LIFETIME_MS) <= now);
            *accepted = keep;
            stale.into_iter().map(|a| a.account).collect()
        };
        for account in stale {
            if !self.bot.is_owner(&account) {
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
                {
                    lock(&self.accepted).push(Accepted {
                        account: account.clone(),
                        at_ms: now,
                    });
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
            if let Err(error) = self.bot.add_owner(Owner {
                account: owner.to_owned(),
                granted_at_ms,
                last_seq: 0,
            }) {
                tracing::info!(bot = %self.bot.name(), code = %error.code, "an owner was not added");
                return;
            }
            self.bot.host().logs().append("owner added");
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
                    Ok(code) if code.role == BotPairRole::BOT => self.grant(&peer, false).await,
                    Ok(_) | Err(_) => {
                        tracing::info!(bot = %self.bot.name(), "a pairing proof was refused");
                    }
                }
            }
            BotOwnerPacketKind::Control => self.control(&peer, &packet.plaintext).await,
            BotOwnerPacketKind::Grant | BotOwnerPacketKind::ControlReply => {}
        }
    }

    /// Takes one control command from `peer`: only from a current owner, only fresh.
    pub async fn control(&self, peer: &str, plaintext: &[u8]) {
        let Ok(request) = decode_canonical_body::<BotControlRequest>(plaintext) else {
            tracing::info!(bot = %self.bot.name(), "a malformed control command was dropped");
            return;
        };
        let Some(last_seq) = self.bot.owner_seq(peer) else {
            tracing::info!(bot = %self.bot.name(), "a control command from a non-owner was dropped");
            return;
        };
        if !request.is_fresh(last_seq, now_ms()) {
            tracing::info!(bot = %self.bot.name(), "a stale or replayed control command was dropped");
            return;
        }
        if self.bot.take_owner_seq(peer, request.seq).is_err() {
            return;
        }
        let answer = match ControlCommand::decode(request.kind, request.body.as_ref()) {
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
        };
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
            request_id: request.request_id,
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

    async fn setup() -> (
        tempfile::TempDir,
        Arc<Bot>,
        Arc<FakeAccount>,
        Arc<OwnerService>,
    ) {
        let root = tempfile::tempdir().unwrap();
        let bots = root.path().join("bots");
        let bot_root = create_root(&bots, "echo").unwrap();
        let account = FakeAccount::new(&bot_root.join(ACCOUNT_DIR));
        let bot = Bot::open("echo", &bot_root, &bots, account.clone(), Limits::default()).unwrap();
        let service = Arc::new(OwnerService {
            account: account.clone(),
            bot: Arc::clone(&bot),
            codes: PairingCodes::default(),
            adds: Mutex::new(Vec::new()),
            accepted: Mutex::new(Vec::new()),
            task: Mutex::new(None),
        });
        (root, bot, account, service)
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

    #[tokio::test]
    async fn only_a_current_owners_fresh_commands_run() {
        let (_root, bot, fake, service) = setup().await;
        let owner = hex(id(7));
        let stop = ControlCommand::Stop;
        let now = now_ms();
        // A non-owner is refused: nothing runs, nothing is answered.
        service.control(&owner, &request(1, now, &stop)).await;
        assert!(sent(&fake, BotOwnerPacketKind::ControlReply).is_empty());
        bot.add_owner(Owner {
            account: owner.clone(),
            granted_at_ms: 1,
            last_seq: 0,
        })
        .unwrap();
        service
            .control(&owner, &request(1, now, &ControlCommand::OwnerList))
            .await;
        assert_eq!(sent(&fake, BotOwnerPacketKind::ControlReply).len(), 1);
        // The same sequence again, an older one, a stale one and one from the future: dropped.
        service
            .control(&owner, &request(1, now, &ControlCommand::OwnerList))
            .await;
        service
            .control(
                &owner,
                &request(2, now - 400_000, &ControlCommand::OwnerList),
            )
            .await;
        service
            .control(
                &owner,
                &request(2, now + 400_000, &ControlCommand::OwnerList),
            )
            .await;
        assert_eq!(sent(&fake, BotOwnerPacketKind::ControlReply).len(), 1);
        assert_eq!(bot.owner_seq(&owner), Some(1));
        // A fresh one runs; the taken sequence survives a reopen.
        service
            .control(&owner, &request(5, now, &ControlCommand::OwnerList))
            .await;
        assert_eq!(sent(&fake, BotOwnerPacketKind::ControlReply).len(), 2);
        assert_eq!(
            crate::bot::Settings::load(&bot_settings_root(&bot))
                .unwrap()
                .owners[0]
                .last_seq,
            5
        );
        service
            .control(&owner, &request(4, now, &ControlCommand::OwnerList))
            .await;
        assert_eq!(sent(&fake, BotOwnerPacketKind::ControlReply).len(), 2);
    }

    fn bot_settings_root(bot: &Bot) -> std::path::PathBuf {
        bot.root().to_path_buf()
    }

    #[tokio::test]
    async fn a_removed_owner_is_refused_and_told() {
        let (_root, bot, fake, service) = setup().await;
        let first = hex(id(7));
        let second = hex(id(8));
        for owner in [&first, &second] {
            bot.add_owner(Owner {
                account: owner.clone(),
                granted_at_ms: 1,
                last_seq: 0,
            })
            .unwrap();
        }
        let now = now_ms();
        service
            .control(
                &second,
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
        let before = sent(&fake, BotOwnerPacketKind::ControlReply).len();
        service
            .control(&first, &request(2, now, &ControlCommand::OwnerList))
            .await;
        assert_eq!(sent(&fake, BotOwnerPacketKind::ControlReply).len(), before);
    }

    #[tokio::test]
    async fn a_reply_carries_the_refusal_and_reserved_kinds_are_unsupported() {
        let (_root, bot, fake, service) = setup().await;
        let owner = hex(id(7));
        bot.add_owner(Owner {
            account: owner.clone(),
            granted_at_ms: 1,
            last_seq: 0,
        })
        .unwrap();
        let mut automation = request(1, now_ms(), &ControlCommand::Status);
        let mut decoded: BotControlRequest = decode_canonical_body(&automation).unwrap();
        decoded.kind = 0x100;
        automation = encode_canonical_body(&decoded).unwrap();
        service.control(&owner, &automation).await;
        let reply: BotControlReply =
            decode_canonical_body(&sent(&fake, BotOwnerPacketKind::ControlReply)[0]).unwrap();
        assert!(!reply.ok);
        assert_eq!(reply.code.as_str(), "unsupported");
        // An owner cannot install from the bot machine's files.
        let local = ControlCommand::ScriptSetFrom {
            source: std::env::temp_dir().display().to_string(),
        };
        service.control(&owner, &request(2, now_ms(), &local)).await;
        let reply: BotControlReply =
            decode_canonical_body(&sent(&fake, BotOwnerPacketKind::ControlReply)[1]).unwrap();
        assert_eq!(reply.code.as_str(), "forbidden");
    }

    #[tokio::test]
    async fn a_code_pairs_exactly_one_prover_once() {
        let (_root, bot, fake, service) = setup().await;
        // The fake answers no invite; the code still issues.
        let text = service.pair_code().await.unwrap();
        let line = text
            .lines()
            .find(|l| l.starts_with("yappers-bot-pair:"))
            .unwrap();
        let code = BotPairCode::decode(line).unwrap();
        let owner = id(7);
        // A proof for another code id, and a forged secret, pair nobody.
        let mut forged = code.clone();
        forged.secret = [1; 32];
        let packet = |plaintext: Vec<u8>, peer: AccountId| BotOwnerPacket {
            local_account: code.issuer,
            peer_account: peer,
            kind: BotOwnerPacketKind::Pair,
            plaintext,
            received_at_ms: now_ms(),
        };
        service
            .receive(packet(
                encode_canonical_body(&prove(&forged, owner, now_ms())).unwrap(),
                owner,
            ))
            .await;
        assert!(
            !bot.is_owner(&hex(owner)),
            "a forged proof spends the code and pairs nobody"
        );
        let text = service.pair_code().await.unwrap();
        let line = text
            .lines()
            .find(|l| l.starts_with("yappers-bot-pair:"))
            .unwrap();
        let code = BotPairCode::decode(line).unwrap();
        let proof = encode_canonical_body(&prove(&code, owner, now_ms())).unwrap();
        service.receive(packet(proof.clone(), owner)).await;
        assert!(bot.is_owner(&hex(owner)));
        assert_eq!(sent(&fake, BotOwnerPacketKind::Grant).len(), 1);
        // The same proof again (single use), or the proof from another account, adds nobody.
        let other = id(9);
        service.receive(packet(proof, other)).await;
        assert!(!bot.is_owner(&hex(other)));
        assert_eq!(sent(&fake, BotOwnerPacketKind::Grant).len(), 1);
    }
}
