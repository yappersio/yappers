//! The account's parked locator record: what the relays hold under the restore locator key while
//! no restore runs, its seal generation alone ([`hub_crypto::RestoreRecordKind::Parked`]).
//!
//! Every device of the account that holds the locator key parks on its own, and pkarr keeps the
//! newest packet whoever signed it. So a device looks at the record before it signs one, and the
//! record is how the account's devices share their seal generation:
//!
//! - It looks once when its network starts, and after its own generation changed: never on a
//!   timer, but for the look that has to wait. Once the record says what this device would sign,
//!   the same packet goes out hourly, as it always did.
//! - A generation above its own is the account's: another device moved there, and this one
//!   follows ([`parked_generation`]). It never goes down, and a look that failed decides nothing.
//! - A locator of a restore that ended is replaced. The restored device went on in the next seal
//!   epoch ([`super::friends::continue_after_words_restore`]) and may have granted friends there,
//!   so that epoch's first generation is the least this device parks.
//! - A restore that still runs on another device is left alone, and looked at again in an hour,
//!   unless this device revoked a grant that opens its locator.
//!
//! A device that follows a generation is owed new grants for every friend; they are signed when
//! the root is next open for grants ([`friends::GrantIssuer::due`]), never here.
use super::friends;
use hub_core::{
    ids::{AccountId, IrohEndpointId},
    restore_locator::restore_locator_is_over,
    time::unix_now_ms_saturating,
};
use hub_crypto::{RestoreRecordKind, RestoreRendezvousSecrets};
use hub_net::short_code_registry::{ShortCodeRegistry, restore_locator_record};
use std::{
    sync::{Arc, Weak},
    time::Duration,
};
use tokio::{task::JoinSet, time::Instant};

/// How often a running device republishes its parked packet, and looks again at a restore that
/// runs on another device.
const REPUBLISH_EVERY: Duration = Duration::from_secs(60 * 60);
/// How soon a look that failed may be made again: at the discovery's next tick, five minutes on.
const RETRY_AFTER: Duration = Duration::from_secs(4 * 60);
/// A parked packet this old is signed anew when a start looks at it: the pkarr relays drop a
/// record 30 days after its signing time.
const SIGN_AGAIN_AFTER_MS: u64 = 7 * 24 * 60 * 60 * 1_000;

/// What the record under the locator key means to one device of the account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Seen {
    Nothing,
    Parked(u32),
    /// The locator of a restore running on another device.
    Running(u32),
    /// The last locator of a restore that ended; `ours` when this device ran it.
    Ended {
        generation: u32,
        ours: bool,
    },
}

/// The generation a device at `own` parks once it saw `seen`; `None` leaves the record alone.
/// `revoked`: this device revoked a grant since it last parked. A sibling that had not heard of
/// it may have granted the departed friend at the generation the relays show, so the device
/// goes past that one.
pub(super) fn parked_generation(own: u32, revoked: bool, seen: Seen) -> Option<u32> {
    let shown = match seen {
        Seen::Nothing => return Some(own),
        Seen::Parked(generation) | Seen::Running(generation) => generation,
        Seen::Ended {
            generation,
            ours: true,
        } => generation,
        Seen::Ended {
            generation,
            ours: false,
        } => friends::epoch_after(generation),
    };
    if revoked && shown >= own {
        return Some(shown.saturating_add(1));
    }
    match seen {
        Seen::Running(_) if own <= shown => None,
        Seen::Running(_) => Some(own),
        _ => Some(own.max(shown)),
    }
}

/// How one look at the record ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Look {
    /// The relays hold this packet, and it says this device's generation.
    Settled(Vec<u8>),
    /// A restore runs, or the record is of a layout this build does not know.
    LeftAlone,
    /// A read, a write or the store failed, or the generation changed meanwhile.
    Failed,
}

/// Whether a restore of `local` on this very device still searches: its locator is the record
/// then, and a parked one would end the restore for every friend.
fn restoring_here(app: &crate::HubApp, local: AccountId) -> bool {
    app.store()
        .local_identity()
        .ok()
        .flatten()
        .is_some_and(|identity| {
            identity.account_id() == local && app.restore_backup_search_open(identity)
        })
}

/// Records every accepted, unblocked contact as one that may hold a grant of this device's
/// generation: a sibling at the same one grants on its own, so the contact's departure must
/// revoke here too, granted by this device or not.
pub(super) fn note_grant_holders(app: &crate::HubApp, local: AccountId) {
    if restoring_here(app, local) {
        return;
    }
    let (Ok(sent), Some(accepted)) = (
        app.store().restore_rendezvous_grants_sent(),
        friends::accepted_contacts(app, local),
    ) else {
        return;
    };
    let missing = accepted
        .into_iter()
        .filter(|peer| {
            !sent.contains_key(peer)
                && app
                    .account_block(local, *peer)
                    .is_ok_and(|block| block.is_none())
        })
        .collect::<Vec<_>>();
    if let Err(error) = app.store().note_restore_grant_holders(&missing) {
        tracing::debug!(?error, "restore: the grant holders were not noted");
    }
}

/// Looks at the record once and puts it right (see the module doc). `here` is this device's
/// endpoint, which its own locators name.
pub(super) async fn look(
    app: &Weak<crate::HubApp>,
    registry: &dyn ShortCodeRegistry,
    secrets: &RestoreRendezvousSecrets,
    local: AccountId,
    here: IrohEndpointId,
) -> Look {
    let key = secrets.locator_key();
    let Ok(found) = registry.resolve_packet(&key).await else {
        return Look::Failed;
    };
    let now_ms = unix_now_ms_saturating();
    let mut issued_at_ms = 0;
    let seen = match found.as_deref() {
        None => Seen::Nothing,
        Some(packet) => {
            let Ok(record) = restore_locator_record(packet, &key) else {
                return Look::LeftAlone;
            };
            issued_at_ms = record.issued_at_ms;
            match hub_crypto::restore_record_kind(&record.sealed) {
                None => return Look::LeftAlone,
                Some(RestoreRecordKind::Parked(generation)) => Seen::Parked(generation),
                Some(RestoreRecordKind::Locator(generation)) => {
                    let body = secrets.open_locator(&record.sealed).ok();
                    let ours = body
                        .as_ref()
                        .is_some_and(|body| body.claimant_endpoint_id == here);
                    let over = body.map_or_else(
                        || restore_locator_is_over(issued_at_ms, now_ms),
                        |body| body.validate_at(now_ms).is_err(),
                    );
                    if ours || over {
                        Seen::Ended { generation, ours }
                    } else {
                        Seen::Running(generation)
                    }
                }
            }
        }
    };
    let generation = {
        let Some(app) = app.upgrade() else {
            return Look::Failed;
        };
        if restoring_here(&app, local) {
            return Look::LeftAlone;
        }
        let store = app.store();
        if store.owe_restore_grants_once_more().is_err() {
            return Look::Failed;
        }
        let (Ok(own), Ok(revoked)) = (
            store.restore_seal_generation(),
            store.restore_revocation_unparked(),
        ) else {
            return Look::Failed;
        };
        let Some(generation) = parked_generation(own, revoked, seen) else {
            return Look::LeftAlone;
        };
        if generation > own {
            if store.raise_restore_seal_generation(generation).is_err() {
                return Look::Failed;
            }
            tracing::info!(
                own,
                generation,
                "restore: this device follows the account's seal generation; its friends get new \
                 grants"
            );
        }
        note_grant_holders(&app, local);
        generation
    };
    let stands = seen == Seen::Parked(generation)
        && now_ms.saturating_sub(issued_at_ms) < SIGN_AGAIN_AFTER_MS;
    let packet = match found {
        Some(found) if stands => found,
        _ => {
            // Dated past the record it replaces, or the relays would keep that one.
            let at = now_ms.max(issued_at_ms.saturating_add(1));
            let Ok(packet) = secrets.sign_generation_packet(generation, at) else {
                return Look::Failed;
            };
            if let Err(error) = registry.publish_packet(&packet).await {
                tracing::debug!(?error, "restore: the parked locator record did not go out");
                return Look::Failed;
            }
            packet
        }
    };
    let kept = app.upgrade().is_some_and(|app| {
        app.store()
            .keep_restore_parked_packet(generation, &packet)
            .unwrap_or(false)
    });
    if kept {
        Look::Settled(packet)
    } else {
        Look::Failed
    }
}

/// Keeps the record right while one account network runs.
pub(super) struct ParkedRecord {
    registry: Arc<dyn ShortCodeRegistry>,
    secrets: Arc<RestoreRendezvousSecrets>,
    local: AccountId,
    here: IrohEndpointId,
    looks: JoinSet<Look>,
    /// The packet the last look settled on, and when the relays were last sent or seen to hold
    /// it.
    settled: Option<(Vec<u8>, Instant)>,
    /// The generation the last look was made at, and when the next one is due while this
    /// device is still at it.
    waits: Option<(u32, Instant)>,
}

impl ParkedRecord {
    pub(super) fn new(
        registry: Arc<dyn ShortCodeRegistry>,
        secrets: Arc<RestoreRendezvousSecrets>,
        local: AccountId,
        here: IrohEndpointId,
    ) -> Self {
        Self {
            registry,
            secrets,
            local,
            here,
            looks: JoinSet::new(),
            settled: None,
            waits: None,
        }
    }

    /// Republishes the settled packet when its hour is over, or looks at the record when this
    /// device's generation is not settled on it.
    pub(super) fn tend(&mut self, app: &Arc<crate::HubApp>) {
        if restoring_here(app, self.local) {
            return;
        }
        let Ok(stored) = app.store().restore_parked_packet() else {
            return;
        };
        if let Some((packet, at)) = self.settled.as_mut()
            && stored.as_ref() == Some(packet)
        {
            if at.elapsed() < REPUBLISH_EVERY {
                return;
            }
            *at = Instant::now();
            let (registry, packet) = (Arc::clone(&self.registry), packet.clone());
            tokio::spawn(async move {
                if let Err(error) = registry.publish_packet(&packet).await {
                    tracing::debug!(?error, "restore: the parked locator record did not go out");
                }
            });
            return;
        }
        let Ok(generation) = app.store().restore_seal_generation() else {
            return;
        };
        if !self.looks.is_empty()
            || self
                .waits
                .is_some_and(|(at, until)| at == generation && Instant::now() < until)
        {
            return;
        }
        self.settled = None;
        // Until the look answers: one that is lost is made again like a failed one.
        self.waits = Some((generation, Instant::now() + RETRY_AFTER));
        let (app, registry, secrets) = (
            Arc::downgrade(app),
            Arc::clone(&self.registry),
            Arc::clone(&self.secrets),
        );
        let (local, here) = (self.local, self.here);
        self.looks
            .spawn(async move { look(&app, registry.as_ref(), &secrets, local, here).await });
    }

    /// Waits for the look under way; pends while there is none. Cancel safe.
    pub(super) async fn answered(&mut self) {
        let Some(answer) = self.looks.join_next().await else {
            return std::future::pending().await;
        };
        match answer {
            Ok(Look::Settled(packet)) => self.settled = Some((packet, Instant::now())),
            Ok(Look::LeftAlone) => {
                if let Some((_, until)) = self.waits.as_mut() {
                    *until = Instant::now() + REPUBLISH_EVERY;
                }
            }
            Ok(Look::Failed) | Err(_) => {}
        }
    }
}
