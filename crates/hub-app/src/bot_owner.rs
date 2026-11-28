//! Bot owners (docs/bots.md, "Owners"): the pieces both sides share. The bot side runs in the
//! bot host (`hub_bot_host::owner`); the owner side in the app ("My bots").
//!
//! - **Packets.** The four bot-owner friend packets (`hub_core::bot_owner`) are kept nowhere
//!   as DMs; once a packet's receipt is committed it is handed to [`HubApp::subscribe_bot_owner_packets`].
//!   The packet layer has already checked that it came from an accepted friend's device.
//! - **Codes.** [`PairingCodes`] issues one-time codes ([`BotPairCode`]) and redeems the proof of
//!   one exactly once, within its lifetime, in constant time.
//! - **The owner's book.** [`PairedBots`] keeps the bots this account owns, each with its grant
//!   time and the next control sequence number, sealed in the data folder; a restart never
//!   reuses a sequence number.
//! - **The owner side** ([`OwnerBook`], one per app) takes the packets an owner receives as
//!   they are committed: a pairing proof for one of its own codes, a bot's grant, a control
//!   reply. A grant is taken only from a bot this account is pairing with or already owns, only
//!   when it names this account and comes from the bot itself; a reply only from the bot the
//!   command went to.
use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
    sync::{Mutex, OnceLock, PoisonError},
};

use hub_core::{
    bot_owner::{
        BOT_PAIR_CODE_LIFETIME_MS, BotControlReply, BotOwnerGrant, BotPairCode, BotPairProof,
        BotPairRole, bot_pair_proof, proofs_match,
    },
    bounded::BoundedString,
    codec::{OpaqueExtensions, decode_canonical_body},
    ids::AccountId,
    wire::WireVersion,
};
use hub_crypto::{EntropySource, OsEntropy};
use serde::{Deserialize, Serialize};

use crate::{HubApp, supported_friend_content::SupportedFriendPacketContent};

/// Bot-owner packets waiting for a reader; a slow reader loses the oldest (the owner resends).
pub const BOT_OWNER_PACKET_BACKLOG: usize = 256;
/// Codes one account may have open at once.
pub const MAX_OPEN_CODES: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BotOwnerPacketKind {
    Pair,
    Grant,
    Control,
    ControlReply,
}

impl BotOwnerPacketKind {
    pub(crate) fn of(content: SupportedFriendPacketContent) -> Option<Self> {
        match content {
            SupportedFriendPacketContent::BotPair => Some(Self::Pair),
            SupportedFriendPacketContent::BotOwnerGrant => Some(Self::Grant),
            SupportedFriendPacketContent::BotControl => Some(Self::Control),
            SupportedFriendPacketContent::BotControlReply => Some(Self::ControlReply),
            _ => None,
        }
    }

    /// The content type this kind travels under.
    #[must_use]
    pub const fn content_type(self) -> &'static str {
        match self {
            Self::Pair => hub_core::bot_owner::BOT_PAIR_CONTENT_TYPE,
            Self::Grant => hub_core::bot_owner::BOT_OWNER_GRANT_CONTENT_TYPE,
            Self::Control => hub_core::bot_owner::BOT_CONTROL_CONTENT_TYPE,
            Self::ControlReply => hub_core::bot_owner::BOT_CONTROL_REPLY_CONTENT_TYPE,
        }
    }
}

/// One received bot-owner packet, from an accepted friend.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotOwnerPacket {
    pub local_account: AccountId,
    pub peer_account: AccountId,
    /// The peer's device that sent it: control sequence numbers are kept per device.
    pub peer_device: hub_core::ids::DeviceId,
    pub kind: BotOwnerPacketKind,
    pub plaintext: Vec<u8>,
    pub received_at_ms: u64,
}

impl HubApp {
    /// Every bot-owner packet this device receives from now on.
    pub fn subscribe_bot_owner_packets(&self) -> tokio::sync::broadcast::Receiver<BotOwnerPacket> {
        self.bot_owner_packets.subscribe()
    }

    pub(crate) fn publish_bot_owner_packet(&self, packet: BotOwnerPacket) {
        self.bot_owner.observe(self.store().data_dir(), &packet);
        let _ = self.bot_owner_packets.send(packet);
    }

    /// This account's owner side: its codes, the bots it is pairing with, and its bots.
    #[must_use]
    pub fn bot_owner(&self) -> &OwnerBook {
        &self.bot_owner
    }

    /// The bots this account owns.
    pub fn paired_bots(&self) -> &PairedBots {
        self.bot_owner.paired(self.store().data_dir())
    }
}

/// The lowercase hex of an account, as bots and the app name accounts.
#[must_use]
pub fn account_hex(account: AccountId) -> String {
    data_encoding::HEXLOWER.encode(account.as_bytes())
}

/// Grants held for a bot whose proof has not arrived yet, at most this many.
const MAX_EARLY_GRANTS: usize = 8;

/// A bot this account is pairing with: its first grant is taken until `until_ms`.
struct Expected {
    bot: AccountId,
    until_ms: u64,
}

/// A command waiting for its reply: the bot it went to, and where the reply goes.
type WaitingReply = (AccountId, tokio::sync::oneshot::Sender<BotControlReply>);

/// A bot that proved one of this account's codes, waiting for the owner's confirmation.
struct AwaitingConfirm {
    bot: AccountId,
    words: [&'static str; 4],
    until_ms: u64,
}

/// The owner side of one account (see the module notes).
#[derive(Default)]
pub struct OwnerBook {
    codes: PairingCodes,
    expected: Mutex<Vec<Expected>>,
    /// A grant that came before the proof that makes its bot expected, and the time until
    /// which it is kept (the owner's confirmation window, when one is open).
    early: Mutex<Vec<(BotOwnerGrant, u64)>>,
    /// Bot codes entered here whose proof waits for the bot to accept the friend request.
    proofs_due: Mutex<Vec<BotPairCode>>,
    /// Bots that proved one of this account's codes and wait for the owner to confirm their
    /// words in the app before their grant counts.
    awaiting_confirm: Mutex<Vec<AwaitingConfirm>>,
    replies: Mutex<HashMap<[u8; 16], WaitingReply>>,
    paired: OnceLock<PairedBots>,
}

fn guard<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl OwnerBook {
    fn paired(&self, data_dir: &Path) -> &PairedBots {
        self.paired.get_or_init(|| PairedBots::open(data_dir))
    }

    /// A code for a bot to enter (`bot owner add`), carrying this account's friend invite.
    pub fn issue_code(
        &self,
        owner: AccountId,
        friend_invite: String,
        now_ms: u64,
    ) -> Result<BotPairCode, PairingError> {
        self.codes
            .issue(BotPairRole::OWNER, owner, friend_invite, now_ms)
    }

    /// A bot's code entered here: its grant is expected, and its proof is due once the bot
    /// accepts this account's friend request.
    pub fn enter_bot_code(&self, code: BotPairCode, now_ms: u64) -> Result<(), PairingError> {
        if code.role != BotPairRole::BOT {
            return Err(PairingError::WrongRole);
        }
        if code.expires_at_ms <= now_ms {
            return Err(PairingError::Expired);
        }
        self.expect(code.issuer, code.expires_at_ms);
        let mut due = guard(&self.proofs_due);
        due.retain(|c| c.expires_at_ms > now_ms && c.code_id != code.code_id);
        if due.len() >= MAX_OPEN_CODES {
            return Err(PairingError::TooManyOpen);
        }
        due.push(code);
        Ok(())
    }

    /// Takes the entered bot codes whose bot `accepted` says is a friend now; the caller sends
    /// each its proof.
    pub fn take_due_proofs(
        &self,
        now_ms: u64,
        accepted: impl Fn(AccountId) -> bool,
    ) -> Vec<BotPairCode> {
        let mut due = guard(&self.proofs_due);
        due.retain(|c| c.expires_at_ms > now_ms);
        let (ready, waiting): (Vec<_>, Vec<_>) = due.drain(..).partition(|c| accepted(c.issuer));
        *due = waiting;
        ready
    }

    /// The bots whose pairing is under way.
    #[must_use]
    pub fn pairing(&self, now_ms: u64) -> Vec<AccountId> {
        let mut expected = guard(&self.expected);
        expected.retain(|e| e.until_ms > now_ms);
        expected.iter().map(|e| e.bot).collect()
    }

    /// Keeps taking `bot`'s first grant until `until_ms` (an operator's approval may take a
    /// while after the proof).
    pub fn expect_until(&self, bot: AccountId, until_ms: u64) {
        self.expect(bot, until_ms);
    }

    fn expect(&self, bot: AccountId, until_ms: u64) {
        let mut expected = guard(&self.expected);
        expected.retain(|e| e.bot != bot);
        expected.push(Expected { bot, until_ms });
    }

    /// Waits for the reply to the command `request_id` sent to `bot`.
    pub fn await_reply(
        &self,
        bot: AccountId,
        request_id: [u8; 16],
    ) -> tokio::sync::oneshot::Receiver<BotControlReply> {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let mut replies = guard(&self.replies);
        replies.retain(|_, (_, waiting)| !waiting.is_closed());
        replies.insert(request_id, (bot, sender));
        receiver
    }

    /// Forgets `bot` here (the bot is told separately).
    pub fn forget(&self, data_dir: &Path, bot: AccountId) -> std::io::Result<bool> {
        guard(&self.expected).retain(|e| e.bot != bot);
        guard(&self.proofs_due).retain(|c| c.issuer != bot);
        guard(&self.awaiting_confirm).retain(|a| a.bot != bot);
        self.paired(data_dir).remove(&account_hex(bot))
    }

    fn observe(&self, data_dir: &Path, packet: &BotOwnerPacket) {
        let now = packet.received_at_ms;
        match packet.kind {
            BotOwnerPacketKind::Pair => {
                let Ok(proof) = decode_canonical_body::<BotPairProof>(&packet.plaintext) else {
                    return;
                };
                // Only a code this account issued for a bot to enter.
                let Ok(code) = self.codes.redeem(&proof, packet.peer_account, now) else {
                    return;
                };
                if code.role != BotPairRole::OWNER {
                    return;
                }
                // The owner compares these words with the bot's before the bot is added. B3:
                // the proved bot stays here until its code's own window ends, so an old proof
                // cannot block pairing forever and a grant alone is never confirmable.
                let confirm_until = code.expires_at_ms;
                let mut awaiting = guard(&self.awaiting_confirm);
                awaiting.retain(|a| a.until_ms > now && a.bot != packet.peer_account);
                if awaiting.len() < MAX_OPEN_CODES {
                    awaiting.push(AwaitingConfirm {
                        bot: packet.peer_account,
                        words: redeemer_words(&code, packet.peer_account),
                        until_ms: confirm_until,
                    });
                }
                drop(awaiting);
                // R7-7: a grant that arrived before this proof stays while the owner can
                // still confirm it, not merely for its own receipt window.
                let mut early = guard(&self.early);
                for (held, until) in &mut *early {
                    if held.bot == packet.peer_account {
                        *until = (*until).max(confirm_until);
                    }
                }
            }
            BotOwnerPacketKind::Grant => {
                let Ok(grant) = decode_canonical_body::<BotOwnerGrant>(&packet.plaintext) else {
                    return;
                };
                if grant.bot != packet.peer_account || grant.owner != packet.local_account {
                    return;
                }
                self.take_grant(data_dir, packet.received_at_ms, &grant, now);
            }
            BotOwnerPacketKind::ControlReply => {
                let Ok(reply) = decode_canonical_body::<BotControlReply>(&packet.plaintext) else {
                    return;
                };
                let mut replies = guard(&self.replies);
                if replies
                    .get(&reply.request_id)
                    .is_some_and(|(bot, _)| *bot == packet.peer_account)
                    && let Some((_, waiting)) = replies.remove(&reply.request_id)
                {
                    let _ = waiting.send(reply);
                }
            }
            BotOwnerPacketKind::Control => {}
        }
    }

    /// The bots waiting for the owner's confirmation, with the words to compare.
    #[must_use]
    pub fn awaiting_confirmation(&self, now_ms: u64) -> Vec<(AccountId, [&'static str; 4])> {
        let mut awaiting = guard(&self.awaiting_confirm);
        awaiting.retain(|a| a.until_ms > now_ms);
        awaiting.iter().map(|a| (a.bot, a.words)).collect()
    }

    /// B3: the owner dismisses a proved pairing without confirming it; its held grant goes too.
    pub fn dismiss(&self, bot: AccountId) {
        guard(&self.awaiting_confirm).retain(|a| a.bot != bot);
        guard(&self.early).retain(|(grant, _)| grant.bot != bot);
    }

    /// The owner confirmed `bot`'s words: its grant (held, or still to come) now counts.
    pub fn confirm(
        &self,
        data_dir: &Path,
        bot: AccountId,
        now_ms: u64,
    ) -> Result<(), PairingError> {
        {
            let mut awaiting = guard(&self.awaiting_confirm);
            let index = awaiting
                .iter()
                .position(|a| a.bot == bot && a.until_ms > now_ms)
                .ok_or(PairingError::Unknown)?;
            awaiting.remove(index);
        }
        self.expect(bot, now_ms.saturating_add(BOT_PAIR_CODE_LIFETIME_MS));
        let early: Vec<(BotOwnerGrant, u64)> = {
            let mut early = guard(&self.early);
            let (mine, rest): (Vec<_>, Vec<_>) =
                early.drain(..).partition(|(grant, _)| grant.bot == bot);
            *early = rest;
            mine
        };
        for (grant, until_ms) in early {
            self.take_grant(data_dir, until_ms, &grant, now_ms);
        }
        Ok(())
    }

    fn take_grant(&self, data_dir: &Path, until_ms: u64, grant: &BotOwnerGrant, now: u64) {
        let bot = account_hex(grant.bot);
        let paired = self.paired(data_dir);
        let expected = self
            .pairing(now)
            .into_iter()
            .any(|expected| expected == grant.bot);
        if !expected && !paired.list().contains_key(&bot) {
            // Possibly ahead of its proof: held while its receipt window, or the owner's
            // open confirmation for this bot, still allows it.
            if !grant.revoked {
                let confirm_until = guard(&self.awaiting_confirm)
                    .iter()
                    .find(|awaiting| awaiting.bot == grant.bot)
                    .map_or(0, |awaiting| awaiting.until_ms);
                let until_ms = until_ms.max(confirm_until);
                let mut early = guard(&self.early);
                early.retain(|(held, until)| held.bot != grant.bot && *until > now);
                if early.len() < MAX_EARLY_GRANTS {
                    early.push((grant.clone(), until_ms));
                }
            }
            return;
        }
        if paired
            .apply_grant(&bot, grant.granted_at_ms, grant.revoked)
            .is_ok()
            && expected
        {
            guard(&self.expected).retain(|e| e.bot != grant.bot);
        }
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PairingError {
    #[error("too many pairing codes are open; wait for one to expire")]
    TooManyOpen,
    #[error("no system randomness")]
    Entropy,
    #[error("the friend invite is too long")]
    InviteTooLong,
    #[error("the code could not be encoded")]
    Encode,
    #[error("no such pairing code, or it was used")]
    Unknown,
    #[error("the pairing code expired")]
    Expired,
    #[error("the pairing proof does not match the code")]
    WrongProof,
    #[error("this code is not a bot's pairing code")]
    WrongRole,
}

struct OpenCode {
    code: BotPairCode,
}

/// One account's open pairing codes, in memory: a restart forgets them, and they expire.
#[derive(Default)]
pub struct PairingCodes {
    open: Mutex<Vec<OpenCode>>,
}

impl PairingCodes {
    fn open(&self) -> std::sync::MutexGuard<'_, Vec<OpenCode>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Issues a code for `issuer`, who shows it; valid for [`BOT_PAIR_CODE_LIFETIME_MS`].
    pub fn issue(
        &self,
        role: BotPairRole,
        issuer: AccountId,
        friend_invite: String,
        now_ms: u64,
    ) -> Result<BotPairCode, PairingError> {
        let mut open = self.open();
        open.retain(|c| c.code.expires_at_ms > now_ms);
        if open.len() >= MAX_OPEN_CODES {
            return Err(PairingError::TooManyOpen);
        }
        let mut code_id = [0_u8; 16];
        let mut secret = [0_u8; 32];
        OsEntropy
            .fill(&mut code_id)
            .and_then(|()| OsEntropy.fill(&mut secret))
            .map_err(|_| PairingError::Entropy)?;
        let code = BotPairCode {
            version: WireVersion::new(),
            role,
            issuer,
            code_id,
            secret,
            expires_at_ms: now_ms.saturating_add(BOT_PAIR_CODE_LIFETIME_MS),
            friend_invite: BoundedString::new(friend_invite)
                .map_err(|_| PairingError::InviteTooLong)?,
            ext: OpaqueExtensions::default(),
        };
        code.encode().map_err(|_| PairingError::Encode)?;
        open.push(OpenCode { code: code.clone() });
        Ok(code)
    }

    /// Whether a code is open now (the bot then accepts a friend request it expects).
    #[must_use]
    pub fn any_open(&self, now_ms: u64) -> bool {
        self.open().iter().any(|c| c.code.expires_at_ms > now_ms)
    }

    /// Redeems `proof` from `sender`: the code it names must be open, unexpired, and the proof
    /// must be the code's for exactly `sender` and this issuer. A redeemed code is gone; a wrong
    /// proof also spends it, so a code cannot be guessed against.
    pub fn redeem(
        &self,
        proof: &BotPairProof,
        sender: AccountId,
        now_ms: u64,
    ) -> Result<BotPairCode, PairingError> {
        let mut open = self.open();
        let index = open
            .iter()
            .position(|c| c.code.code_id == proof.code_id)
            .ok_or(PairingError::Unknown)?;
        let code = open.remove(index).code;
        if code.expires_at_ms <= now_ms {
            return Err(PairingError::Expired);
        }
        let expected = bot_pair_proof(
            &code.secret,
            &code.code_id,
            sender,
            code.issuer,
            proof.issued_at_ms,
        );
        if !proofs_match(&expected, &proof.proof) {
            return Err(PairingError::WrongProof);
        }
        Ok(code)
    }
}

/// The proof the side that entered `code` sends its issuer.
#[must_use]
pub fn prove(code: &BotPairCode, sender: AccountId, now_ms: u64) -> BotPairProof {
    BotPairProof {
        version: WireVersion::new(),
        code_id: code.code_id,
        issued_at_ms: now_ms,
        proof: bot_pair_proof(&code.secret, &code.code_id, sender, code.issuer, now_ms),
        ext: OpaqueExtensions::default(),
    }
}

/// The four comparison words of a code, the same where it is shown and where it is entered.
#[must_use]
pub fn pairing_words(code: &BotPairCode) -> [&'static str; 4] {
    hub_crypto::pairing::comparison_words_from_bytes::<4>(&code.words())
}

/// The four words both sides show once `redeemer` proved `code`: the bot's operator compares
/// them with the owner's app before approving, so a leaked code shows a stranger's words.
#[must_use]
pub fn redeemer_words(code: &BotPairCode, redeemer: AccountId) -> [&'static str; 4] {
    hub_crypto::pairing::comparison_words_from_bytes::<4>(&code.redeemer_words(redeemer))
}

/// One bot this account owns.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairedBot {
    pub granted_at_ms: u64,
    /// The sequence number the next control command carries.
    pub next_seq: u64,
}

const PAIRED_BOTS_DOCUMENT: &str = "paired-bots";

/// The bots this account owns, sealed in the data folder.
pub struct PairedBots {
    dir: std::path::PathBuf,
    bots: Mutex<BTreeMap<String, PairedBot>>,
}

impl PairedBots {
    #[must_use]
    pub fn open(data_dir: &Path) -> Self {
        let bots = hub_store::data_key::read_document(data_dir, PAIRED_BOTS_DOCUMENT)
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            dir: data_dir.to_path_buf(),
            bots: Mutex::new(bots),
        }
    }

    fn bots(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, PairedBot>> {
        self.bots.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn save(&self, bots: &BTreeMap<String, PairedBot>) -> std::io::Result<()> {
        let bytes = serde_json::to_vec(bots).map_err(std::io::Error::other)?;
        hub_store::data_key::write_document(&self.dir, PAIRED_BOTS_DOCUMENT, &bytes)
    }

    #[must_use]
    pub fn list(&self) -> BTreeMap<String, PairedBot> {
        self.bots().clone()
    }

    /// Records a grant (a revoked one removes the bot). A grant older than the one held is
    /// ignored: the newest statement wins.
    pub fn apply_grant(
        &self,
        bot: &str,
        granted_at_ms: u64,
        revoked: bool,
    ) -> std::io::Result<bool> {
        let mut bots = self.bots();
        let mut next = bots.clone();
        let held = next.get(bot).map(|b| b.granted_at_ms);
        if held.is_some_and(|held| held > granted_at_ms) {
            return Ok(false);
        }
        if revoked {
            next.remove(bot);
        } else {
            next.entry(bot.to_owned())
                .and_modify(|b| b.granted_at_ms = granted_at_ms)
                .or_insert(PairedBot {
                    granted_at_ms,
                    next_seq: 1,
                });
        }
        self.save(&next)?;
        *bots = next;
        Ok(true)
    }

    /// Takes the next sequence number for `bot`, durably, before the command is sent.
    pub fn take_seq(&self, bot: &str) -> std::io::Result<Option<u64>> {
        let mut bots = self.bots();
        let mut next = bots.clone();
        let Some(entry) = next.get_mut(bot) else {
            return Ok(None);
        };
        let seq = entry.next_seq;
        entry.next_seq = seq.saturating_add(1);
        self.save(&next)?;
        *bots = next;
        Ok(Some(seq))
    }

    pub fn remove(&self, bot: &str) -> std::io::Result<bool> {
        let mut bots = self.bots();
        let mut next = bots.clone();
        if next.remove(bot).is_none() {
            return Ok(false);
        }
        self.save(&next)?;
        *bots = next;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(byte: u8) -> AccountId {
        AccountId::from_bytes([byte; 32])
    }

    const NOW: u64 = 1_700_000_000_000;

    #[test]
    fn a_code_is_redeemed_once_by_a_matching_proof() {
        let codes = PairingCodes::default();
        let bot = account(1);
        let owner = account(2);
        let code = codes
            .issue(BotPairRole::BOT, bot, "hubfriend1:x".into(), NOW)
            .unwrap();
        let text = code.encode().unwrap();
        let entered = BotPairCode::decode(&text).unwrap();
        let proof = prove(&entered, owner, NOW + 1);
        assert_eq!(codes.redeem(&proof, owner, NOW + 2).unwrap(), code);
        assert_eq!(
            codes.redeem(&proof, owner, NOW + 3).unwrap_err(),
            PairingError::Unknown,
            "single use"
        );
        assert_eq!(pairing_words(&code), pairing_words(&entered));
    }

    #[test]
    fn two_redeemers_of_one_code_see_different_words() {
        let codes = PairingCodes::default();
        let code = codes
            .issue(BotPairRole::BOT, account(1), String::new(), NOW)
            .unwrap();
        assert_ne!(
            redeemer_words(&code, account(2)),
            redeemer_words(&code, account(3))
        );
        assert_eq!(
            redeemer_words(&code, account(2)),
            redeemer_words(&code, account(2))
        );
    }

    #[test]
    fn a_wrong_sender_or_secret_spends_the_code() {
        let codes = PairingCodes::default();
        let bot = account(1);
        let code = codes
            .issue(BotPairRole::BOT, bot, String::new(), NOW)
            .unwrap();
        // A proof for another account does not open it, and the code is gone after.
        let proof = prove(&code, account(2), NOW);
        assert_eq!(
            codes.redeem(&proof, account(3), NOW).unwrap_err(),
            PairingError::WrongProof
        );
        assert_eq!(
            codes.redeem(&proof, account(2), NOW).unwrap_err(),
            PairingError::Unknown
        );
        let code = codes
            .issue(BotPairRole::BOT, bot, String::new(), NOW)
            .unwrap();
        let mut forged = code.clone();
        forged.secret = [9; 32];
        let proof = prove(&forged, account(2), NOW);
        assert_eq!(
            codes.redeem(&proof, account(2), NOW).unwrap_err(),
            PairingError::WrongProof
        );
    }

    #[test]
    fn a_code_expires_and_open_codes_are_bounded() {
        let codes = PairingCodes::default();
        let code = codes
            .issue(BotPairRole::OWNER, account(2), String::new(), NOW)
            .unwrap();
        assert!(codes.any_open(NOW));
        let late = NOW + BOT_PAIR_CODE_LIFETIME_MS;
        assert!(!codes.any_open(late));
        let proof = prove(&code, account(1), late);
        assert_eq!(
            codes.redeem(&proof, account(1), late).unwrap_err(),
            PairingError::Expired
        );
        for _ in 0..MAX_OPEN_CODES {
            codes
                .issue(BotPairRole::OWNER, account(2), String::new(), NOW)
                .unwrap();
        }
        assert_eq!(
            codes
                .issue(BotPairRole::OWNER, account(2), String::new(), NOW)
                .unwrap_err(),
            PairingError::TooManyOpen
        );
        // Expired codes make room again.
        codes
            .issue(BotPairRole::OWNER, account(2), String::new(), late)
            .unwrap();
    }

    fn packet(
        kind: BotOwnerPacketKind,
        from: AccountId,
        to: AccountId,
        body: &impl hub_core::codec::CanonicalBody,
    ) -> BotOwnerPacket {
        BotOwnerPacket {
            local_account: to,
            peer_account: from,
            peer_device: hub_core::ids::DeviceId::from_bytes([4; 32]),
            kind,
            plaintext: hub_core::codec::encode_canonical_body(body).unwrap(),
            received_at_ms: NOW + 5,
        }
    }

    fn grant(bot: AccountId, owner: AccountId, at: u64, revoked: bool) -> BotOwnerGrant {
        BotOwnerGrant {
            version: WireVersion::new(),
            bot,
            owner,
            granted_at_ms: at,
            revoked,
            ext: OpaqueExtensions::default(),
        }
    }

    #[test]
    fn the_owner_side_takes_grants_only_from_bots_it_is_pairing_with() {
        let dir = tempfile::tempdir().unwrap();
        let book = OwnerBook::default();
        let (owner, bot, stranger) = (account(2), account(1), account(3));
        // An unasked grant, and one naming someone else, are never applied.
        let unasked = packet(
            BotOwnerPacketKind::Grant,
            stranger,
            owner,
            &grant(stranger, owner, 1, false),
        );
        book.observe(dir.path(), &unasked);
        assert!(book.paired(dir.path()).list().is_empty());
        // A bot's code entered here: its grant is taken, from the bot only, for this owner only.
        let codes = PairingCodes::default();
        let code = codes
            .issue(BotPairRole::BOT, bot, String::new(), NOW)
            .unwrap();
        book.enter_bot_code(code.clone(), NOW).unwrap();
        assert!(book.take_due_proofs(NOW, |_| false).is_empty());
        assert_eq!(book.take_due_proofs(NOW, |a| a == bot), vec![code]);
        let forged = packet(
            BotOwnerPacketKind::Grant,
            stranger,
            owner,
            &grant(bot, owner, 2, false),
        );
        book.observe(dir.path(), &forged);
        let elsewhere = packet(
            BotOwnerPacketKind::Grant,
            bot,
            owner,
            &grant(bot, stranger, 2, false),
        );
        book.observe(dir.path(), &elsewhere);
        assert!(book.paired(dir.path()).list().is_empty());
        book.observe(
            dir.path(),
            &packet(
                BotOwnerPacketKind::Grant,
                bot,
                owner,
                &grant(bot, owner, 2, false),
            ),
        );
        assert!(
            book.paired(dir.path())
                .list()
                .contains_key(&account_hex(bot))
        );
        assert!(book.pairing(NOW).is_empty());
        // A revocation from the bot removes it.
        book.observe(
            dir.path(),
            &packet(
                BotOwnerPacketKind::Grant,
                bot,
                owner,
                &grant(bot, owner, 3, true),
            ),
        );
        assert!(book.paired(dir.path()).list().is_empty());
        // An owner's own code entered by the bot: a grant ahead of the proof waits for it.
        let code = book.issue_code(owner, String::new(), NOW).unwrap();
        book.observe(
            dir.path(),
            &packet(
                BotOwnerPacketKind::Grant,
                bot,
                owner,
                &grant(bot, owner, 4, false),
            ),
        );
        assert!(book.paired(dir.path()).list().is_empty());
        book.observe(
            dir.path(),
            &packet(
                BotOwnerPacketKind::Pair,
                bot,
                owner,
                &prove(&code, bot, NOW),
            ),
        );
        // The bot proved the owner's code; it counts only once the owner confirms its words.
        assert!(book.paired(dir.path()).list().is_empty());
        assert_eq!(
            book.awaiting_confirmation(NOW),
            vec![(bot, redeemer_words(&code, bot))]
        );
        book.confirm(dir.path(), bot, NOW + 6).unwrap();
        assert!(
            book.paired(dir.path())
                .list()
                .contains_key(&account_hex(bot))
        );
        assert_eq!(
            book.confirm(dir.path(), bot, NOW + 7).unwrap_err(),
            PairingError::Unknown
        );
    }

    /// R7-7: an early grant is kept while the owner's confirmation is open, even after the
    /// grant's own receipt window passed; a late confirm still applies it.
    #[test]
    fn an_early_grant_survives_until_the_owners_confirmation_closes() {
        let dir = tempfile::tempdir().unwrap();
        let book = OwnerBook::default();
        let (owner, bot, other) = (account(2), account(1), account(3));
        let code = book.issue_code(owner, String::new(), NOW).unwrap();
        // The grant arrives before the bot's proof, then another bot's grant later makes the
        // store prune its early list.
        book.observe(
            dir.path(),
            &packet(
                BotOwnerPacketKind::Grant,
                bot,
                owner,
                &grant(bot, owner, NOW, false),
            ),
        );
        let mut proof_packet = packet(
            BotOwnerPacketKind::Pair,
            bot,
            owner,
            &prove(&code, bot, NOW + 5 * 60 * 1000),
        );
        proof_packet.received_at_ms = NOW + 5 * 60 * 1000;
        book.observe(dir.path(), &proof_packet);
        let mut later = packet(
            BotOwnerPacketKind::Grant,
            other,
            owner,
            &grant(other, owner, NOW + 6 * 60 * 1000, false),
        );
        later.received_at_ms = NOW + 6 * 60 * 1000;
        book.observe(dir.path(), &later);
        // Still inside the code's confirmation window.
        book.confirm(dir.path(), bot, NOW + 7 * 60 * 1000).unwrap();
        assert!(
            book.paired(dir.path())
                .list()
                .contains_key(&account_hex(bot))
        );
    }

    /// N3: a grant alone, with no pairing proof, can never be confirmed into an ownership.
    #[test]
    fn a_grant_without_a_proof_cannot_be_confirmed() {
        let dir = tempfile::tempdir().unwrap();
        let book = OwnerBook::default();
        let (owner, bot) = (account(2), account(1));
        book.observe(
            dir.path(),
            &packet(
                BotOwnerPacketKind::Grant,
                bot,
                owner,
                &grant(bot, owner, NOW, false),
            ),
        );
        assert_eq!(
            book.confirm(dir.path(), bot, NOW + 5).unwrap_err(),
            PairingError::Unknown
        );
        assert!(book.paired(dir.path()).list().is_empty());
    }

    /// B3: after the code's own window a proved pairing is gone and cannot be confirmed.
    #[test]
    fn a_confirm_after_the_code_window_is_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let book = OwnerBook::default();
        let (owner, bot) = (account(2), account(1));
        let code = book.issue_code(owner, String::new(), NOW).unwrap();
        book.observe(
            dir.path(),
            &packet(
                BotOwnerPacketKind::Grant,
                bot,
                owner,
                &grant(bot, owner, NOW, false),
            ),
        );
        book.observe(
            dir.path(),
            &packet(
                BotOwnerPacketKind::Pair,
                bot,
                owner,
                &prove(&code, bot, NOW + 5),
            ),
        );
        assert_eq!(
            book.confirm(dir.path(), bot, NOW + 2 * BOT_PAIR_CODE_LIFETIME_MS)
                .unwrap_err(),
            PairingError::Unknown
        );
        assert!(book.paired(dir.path()).list().is_empty());
    }

    /// B3: expired proved pairings no longer fill the pending list, so a new one is accepted.
    #[test]
    fn expired_proofs_do_not_block_a_new_pairing() {
        let dir = tempfile::tempdir().unwrap();
        let book = OwnerBook::default();
        let owner = account(2);
        for index in 0..MAX_OPEN_CODES {
            let bot = account(10 + index as u8);
            let code = book.issue_code(owner, String::new(), NOW).unwrap();
            book.observe(
                dir.path(),
                &packet(
                    BotOwnerPacketKind::Pair,
                    bot,
                    owner,
                    &prove(&code, bot, NOW),
                ),
            );
        }
        assert_eq!(book.awaiting_confirmation(NOW).len(), MAX_OPEN_CODES);
        let late = NOW + BOT_PAIR_CODE_LIFETIME_MS + 1;
        let bot = account(40);
        let code = book.issue_code(owner, String::new(), late).unwrap();
        let mut proof = packet(
            BotOwnerPacketKind::Pair,
            bot,
            owner,
            &prove(&code, bot, late),
        );
        proof.received_at_ms = late;
        book.observe(dir.path(), &proof);
        let waiting = book.awaiting_confirmation(late);
        assert!(waiting.iter().any(|(account, _)| *account == bot));
        assert_eq!(waiting.len(), 1);
    }

    /// B3: the owner can dismiss a proved pairing; it never becomes an owner.
    #[test]
    fn an_owner_can_dismiss_a_pending_pairing() {
        let dir = tempfile::tempdir().unwrap();
        let book = OwnerBook::default();
        let (owner, bot) = (account(2), account(1));
        let code = book.issue_code(owner, String::new(), NOW).unwrap();
        book.observe(
            dir.path(),
            &packet(
                BotOwnerPacketKind::Pair,
                bot,
                owner,
                &prove(&code, bot, NOW),
            ),
        );
        book.dismiss(bot);
        assert!(book.awaiting_confirmation(NOW).is_empty());
        assert_eq!(
            book.confirm(dir.path(), bot, NOW + 1).unwrap_err(),
            PairingError::Unknown
        );
    }

    #[tokio::test]
    async fn a_reply_reaches_the_waiting_command_only_from_its_bot() {
        let dir = tempfile::tempdir().unwrap();
        let book = OwnerBook::default();
        let (owner, bot) = (account(2), account(1));
        let mut waiting = book.await_reply(bot, [5; 16]);
        let reply = BotControlReply {
            version: WireVersion::new(),
            request_id: [5; 16],
            ok: true,
            code: BoundedString::new(String::new()).unwrap(),
            body: hub_core::bounded::BoundedBytes::new(b"{}".to_vec()).unwrap(),
            ext: OpaqueExtensions::default(),
        };
        book.observe(
            dir.path(),
            &packet(BotOwnerPacketKind::ControlReply, account(3), owner, &reply),
        );
        assert!(waiting.try_recv().is_err());
        book.observe(
            dir.path(),
            &packet(BotOwnerPacketKind::ControlReply, bot, owner, &reply),
        );
        assert_eq!(waiting.await.unwrap(), reply);
    }

    #[test]
    fn the_owners_book_keeps_grants_and_never_reuses_a_sequence() {
        let dir = tempfile::tempdir().unwrap();
        let book = PairedBots::open(dir.path());
        assert_eq!(book.take_seq("aa").unwrap(), None);
        assert!(book.apply_grant("aa", 10, false).unwrap());
        assert_eq!(book.take_seq("aa").unwrap(), Some(1));
        assert_eq!(book.take_seq("aa").unwrap(), Some(2));
        let reopened = PairedBots::open(dir.path());
        assert_eq!(reopened.take_seq("aa").unwrap(), Some(3));
        // An older grant is ignored; a newer revocation removes the bot.
        assert!(!reopened.apply_grant("aa", 9, true).unwrap());
        assert!(reopened.apply_grant("aa", 11, true).unwrap());
        assert!(reopened.list().is_empty());
    }
}
