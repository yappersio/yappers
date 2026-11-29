//! Drawing on a shared screen: a viewer asks the sharer whether it may draw,
//! the sharer allows or declines, and an allowed viewer's strokes land on the
//! shared screen and on every other viewer's picture, then fade.
//!
//! ## Who may draw
//!
//! Only a screen publication takes drawing. A viewer of it sends ONE
//! `DrawRequest`; the sharer's application shows it and answers with
//! [`ScreenShareUseCases::answer_draw`](super::ScreenShareUseCases::answer_draw).
//! An unanswered request expires after [`REQUEST_EXPIRY`]; after a decline,
//! an expiry or a revoke the same viewer may ask again only after
//! [`ASK_AGAIN_AFTER`], so nobody floods the sharer. A grant is per person
//! and per publication, held only in memory: it ends when the sharer revokes
//! it, when the viewer leaves the publication or is blocked, and with the
//! publication itself.
//!
//! ## Strokes
//!
//! An allowed drawer sends its strokes to the sharer as batches of at most
//! `DRAW_BATCH_MAX_POINTS` points, coordinates relative to the shared frame.
//! The sharer takes a batch only from a link whose verified peer holds a live
//! grant, and only within the bounds of [`StrokeLimiter`]; the excess is
//! dropped. It then signs the batch with its device key, naming the drawer
//! as its own link to it said and the colour it gave the drawer, sends it to
//! its own children in the publication's tree, and hands it to its own
//! application for the overlay on its real screen. Each relaying viewer
//! forwards it verbatim to its children, as it does frames. A viewer takes a
//! relay only from the link that feeds its watch and shows it only when the
//! publisher device's signature holds: no relay can change, forge or replay
//! a stroke into another share, and no viewer can draw in another's name.
//! The drawer draws its own strokes locally, at once.
//!
//! A permission goes straight from the publisher to the viewer it answers:
//! a viewer that asks or draws keeps a link to the publisher for its request
//! and strokes, so it never comes through a relay that could forge one.
//!
//! The sharer's overlay is kept out of the captured picture where the
//! platform allows it, so viewers never see a stroke twice; every viewer
//! draws strokes over the video itself. Nothing is stored.

use std::{collections::BTreeMap, time::Duration};

use hub_core::{
    bounded::BoundedVec,
    limits::{DRAW_BATCH_MAX_POINTS, DRAW_MAX_WIDTH, DRAW_PALETTE_COLORS},
    video_media::{
        DrawPermission, DrawPoint, DrawRelay, DrawRelayOrigin, DrawStroke, StreamControl,
        StreamPeer, TrackKind,
    },
};
use hub_crypto::verify_draw_relay_signature;
use tokio::time::Instant;

use super::{ScreenShareError, SharerEvent, ViewerEvent, hub::ShareHub};

/// How long a draw request waits for the sharer's answer.
pub(super) const REQUEST_EXPIRY: Duration = Duration::from_secs(30);
/// How long a viewer waits after a decline, an expiry or a revoke before it
/// may ask again.
pub(super) const ASK_AGAIN_AFTER: Duration = Duration::from_secs(10);
/// How long a viewer waits for any answer before it stops showing "Asked": a
/// little longer than the sharer's own expiry, so a sharer whose build does
/// not know drawing never leaves the button waiting.
pub(super) const ASK_WAIT: Duration = Duration::from_secs(35);
/// The most points one stroke carries; the rest of it is dropped.
pub(super) const STROKE_MAX_POINTS: usize = 1_024;
/// The most new strokes one drawer starts in a second.
pub(super) const STROKES_PER_SECOND: u8 = 8;
/// The most batches one drawer sends in a second.
pub(super) const BATCHES_PER_SECOND: u8 = 40;
/// The window the two rates above count in.
const RATE_WINDOW: Duration = Duration::from_secs(1);

/// What a viewer hears about its own drawing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawStatus {
    /// It may draw, in palette colour `color`.
    Granted {
        color: u8,
    },
    Declined,
    /// The sharer took drawing back.
    Revoked,
    /// Nobody answered in time.
    Expired,
}

impl DrawStatus {
    const fn of(permission: DrawPermission) -> Self {
        match permission.state {
            DrawPermission::GRANTED => Self::Granted {
                color: permission.color,
            },
            DrawPermission::REVOKED => Self::Revoked,
            DrawPermission::EXPIRED => Self::Expired,
            // A state this build does not know reads as not granted.
            _ => Self::Declined,
        }
    }
}

/// One stroke batch to show: who drew it, in which colour, and its points.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrawnStroke {
    pub drawer: StreamPeer,
    pub color: u8,
    pub stroke: u32,
    pub width: u8,
    pub end: bool,
    pub points: Vec<DrawPoint>,
}

impl DrawnStroke {
    fn of(drawer: StreamPeer, color: u8, stroke: &DrawStroke) -> Self {
        Self {
            drawer,
            color,
            stroke: stroke.stroke,
            width: stroke.width,
            end: stroke.end,
            points: stroke.points.as_slice().to_vec(),
        }
    }
}

/// One batch of a stroke this device draws, as its application hands it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StrokeInput {
    pub stroke: u32,
    pub width: u8,
    pub end: bool,
    pub points: Vec<DrawPoint>,
}

impl StrokeInput {
    fn into_stroke(self, generation: u64) -> Option<DrawStroke> {
        if self.width == 0 || self.width > DRAW_MAX_WIDTH || self.points.is_empty() {
            return None;
        }
        Some(DrawStroke {
            generation,
            stroke: self.stroke,
            width: self.width,
            end: self.end,
            points: BoundedVec::new(self.points).ok()?,
        })
    }
}

/// Who asks to draw on this device's screen and who draws now, for its
/// application: at every change.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Drawers {
    /// Requests waiting for an answer, the oldest first.
    pub requests: Vec<StreamPeer>,
    /// The drawers allowed now, with their palette colour, in peer order.
    pub drawing: Vec<(StreamPeer, u8)>,
}

/// The stroke bounds of one drawer, kept the same way on both sides: the
/// drawer's own device holds back what the sharer would drop.
#[derive(Clone, Debug, Default)]
pub(super) struct StrokeLimiter {
    window_start: Option<Instant>,
    batches: u8,
    strokes: u8,
    /// The stroke under way: its id, its points so far, and whether it ended.
    current: Option<(u32, usize, bool)>,
}

impl StrokeLimiter {
    /// Whether a batch of `points` points of stroke `stroke` fits now; a
    /// batch that fits is counted.
    pub(super) fn admit(&mut self, stroke: u32, points: usize, end: bool, now: Instant) -> bool {
        if self
            .window_start
            .is_none_or(|start| now.duration_since(start) >= RATE_WINDOW)
        {
            self.window_start = Some(now);
            self.batches = 0;
            self.strokes = 0;
        }
        if self.batches >= BATCHES_PER_SECOND || points == 0 || points > DRAW_BATCH_MAX_POINTS {
            return false;
        }
        let continuing = matches!(self.current, Some((id, _, false)) if id == stroke);
        if !continuing && self.strokes >= STROKES_PER_SECOND {
            return false;
        }
        let so_far = match self.current {
            Some((_, so_far, _)) if continuing => so_far,
            _ => 0,
        };
        let total = so_far + points;
        if total > STROKE_MAX_POINTS {
            return false;
        }
        self.batches += 1;
        if !continuing {
            self.strokes += 1;
        }
        self.current = Some((stroke, total, end));
        true
    }
}

/// One viewer, as the sharer's board knows it.
#[derive(Clone, Debug)]
enum Drawer {
    Asking {
        since: Instant,
    },
    Drawing {
        color: u8,
        limiter: StrokeLimiter,
    },
    /// Declined, expired or revoked at `since`: it may ask again after
    /// [`ASK_AGAIN_AFTER`].
    Resting {
        since: Instant,
    },
}

/// The sharer's side of drawing on one publication (see the module doc).
#[derive(Clone, Debug, Default)]
pub(super) struct DrawBoard {
    viewers: BTreeMap<StreamPeer, Drawer>,
}

impl DrawBoard {
    /// `viewer` asks to draw. Returns whether its request is new and waits
    /// for an answer now; a repeat, or one sooner than [`ASK_AGAIN_AFTER`]
    /// after the last no, is dropped.
    pub(super) fn request(&mut self, viewer: StreamPeer, now: Instant) -> bool {
        match self.viewers.get(&viewer) {
            Some(Drawer::Asking { .. } | Drawer::Drawing { .. }) => false,
            Some(Drawer::Resting { since }) if now.duration_since(*since) < ASK_AGAIN_AFTER => {
                false
            }
            _ => {
                self.viewers.insert(viewer, Drawer::Asking { since: now });
                true
            }
        }
    }

    /// The sharer answers `viewer`'s waiting request: the permission to send
    /// it, with the colour of a new drawer.
    pub(super) fn answer(
        &mut self,
        viewer: StreamPeer,
        allow: bool,
        now: Instant,
    ) -> Result<(u8, u8), ScreenShareError> {
        if !matches!(self.viewers.get(&viewer), Some(Drawer::Asking { .. })) {
            return Err(ScreenShareError::NoDrawRequest);
        }
        if allow {
            let color = self.free_color();
            self.viewers.insert(
                viewer,
                Drawer::Drawing {
                    color,
                    limiter: StrokeLimiter::default(),
                },
            );
            Ok((DrawPermission::GRANTED, color))
        } else {
            self.viewers.insert(viewer, Drawer::Resting { since: now });
            Ok((DrawPermission::DECLINED, 0))
        }
    }

    /// The sharer takes drawing back from `viewer`.
    pub(super) fn revoke(
        &mut self,
        viewer: StreamPeer,
        now: Instant,
    ) -> Result<(), ScreenShareError> {
        if !matches!(self.viewers.get(&viewer), Some(Drawer::Drawing { .. })) {
            return Err(ScreenShareError::NotDrawing);
        }
        self.viewers.insert(viewer, Drawer::Resting { since: now });
        Ok(())
    }

    /// Requests older than [`REQUEST_EXPIRY`] expire; the viewers whose
    /// request did. A rest that is over is forgotten.
    pub(super) fn expire(&mut self, now: Instant) -> Vec<StreamPeer> {
        let mut expired = Vec::new();
        self.viewers.retain(|viewer, drawer| match drawer {
            Drawer::Asking { since } if now.duration_since(*since) >= REQUEST_EXPIRY => {
                expired.push(*viewer);
                *drawer = Drawer::Resting { since: now };
                true
            }
            Drawer::Resting { since } => now.duration_since(*since) < ASK_AGAIN_AFTER,
            _ => true,
        });
        expired
    }

    /// `viewer` left the publication: its request or grant ends with it.
    /// Returns whether the application's view changed.
    pub(super) fn remove(&mut self, viewer: StreamPeer) -> bool {
        matches!(
            self.viewers.remove(&viewer),
            Some(Drawer::Asking { .. } | Drawer::Drawing { .. })
        )
    }

    /// A stroke batch from `viewer`'s own link: its colour when `viewer`
    /// draws now and the batch fits its bounds, `None` to drop it.
    pub(super) fn stroke(
        &mut self,
        viewer: StreamPeer,
        stroke: &DrawStroke,
        now: Instant,
    ) -> Option<u8> {
        let Some(Drawer::Drawing { color, limiter }) = self.viewers.get_mut(&viewer) else {
            return None;
        };
        limiter
            .admit(
                stroke.stroke,
                stroke.points.as_slice().len(),
                stroke.end,
                now,
            )
            .then_some(*color)
    }

    pub(super) fn drawers(&self) -> Drawers {
        let mut requests: Vec<_> = self
            .viewers
            .iter()
            .filter_map(|(viewer, drawer)| match drawer {
                Drawer::Asking { since } => Some((*since, *viewer)),
                _ => None,
            })
            .collect();
        requests.sort();
        Drawers {
            requests: requests.into_iter().map(|(_, viewer)| viewer).collect(),
            drawing: self
                .viewers
                .iter()
                .filter_map(|(viewer, drawer)| match drawer {
                    Drawer::Drawing { color, .. } => Some((*viewer, *color)),
                    _ => None,
                })
                .collect(),
        }
    }

    /// The lowest palette colour no drawer has; with every colour taken, the
    /// palette wraps.
    fn free_color(&self) -> u8 {
        let taken: Vec<u8> = self
            .viewers
            .values()
            .filter_map(|drawer| match drawer {
                Drawer::Drawing { color, .. } => Some(*color),
                _ => None,
            })
            .collect();
        (0..DRAW_PALETTE_COLORS)
            .filter_map(|color| u8::try_from(color).ok())
            .find(|color| !taken.contains(color))
            .unwrap_or_else(|| u8::try_from(taken.len() % DRAW_PALETTE_COLORS).unwrap_or_default())
    }
}

/// A viewer's side of drawing on the publication it watches.
#[derive(Clone, Debug)]
pub(super) enum DrawAsk {
    /// Not drawing; it may ask again from `rest_until`.
    Idle {
        rest_until: Option<Instant>,
    },
    /// It asked at `since`; `sent` once the request went out on a link to
    /// the publisher.
    Asked {
        since: Instant,
        sent: bool,
    },
    Drawing {
        limiter: StrokeLimiter,
    },
}

impl Default for DrawAsk {
    fn default() -> Self {
        Self::Idle { rest_until: None }
    }
}

impl DrawAsk {
    /// The viewer asks to draw. Asking again while asked or drawing changes
    /// nothing; asking during the rest after a no is refused.
    pub(super) fn ask(&mut self, now: Instant) -> Result<bool, ScreenShareError> {
        match self {
            Self::Asked { .. } | Self::Drawing { .. } => Ok(false),
            Self::Idle {
                rest_until: Some(until),
            } if now < *until => Err(ScreenShareError::DrawTooSoon),
            Self::Idle { .. } => {
                *self = Self::Asked {
                    since: now,
                    sent: false,
                };
                Ok(true)
            }
        }
    }

    /// The publisher's answer, or a later change of it.
    pub(super) fn answered(&mut self, permission: DrawPermission, now: Instant) -> DrawStatus {
        let status = DrawStatus::of(permission);
        *self = match status {
            DrawStatus::Granted { .. } => match self {
                Self::Drawing { limiter } => Self::Drawing {
                    limiter: std::mem::take(limiter),
                },
                _ => Self::Drawing {
                    limiter: StrokeLimiter::default(),
                },
            },
            _ => Self::Idle {
                rest_until: Some(now + ASK_AGAIN_AFTER),
            },
        };
        status
    }

    /// A request nobody answered within [`ASK_WAIT`] stops waiting.
    pub(super) fn tick(&mut self, now: Instant) -> Option<DrawStatus> {
        match self {
            Self::Asked { since, .. } if now.duration_since(*since) >= ASK_WAIT => {
                *self = Self::Idle {
                    rest_until: Some(now + ASK_AGAIN_AFTER),
                };
                Some(DrawStatus::Expired)
            }
            _ => None,
        }
    }

    /// The request still waits to go out on a link to the publisher.
    pub(super) const fn unsent(&self) -> bool {
        matches!(self, Self::Asked { sent: false, .. })
    }

    pub(super) const fn mark_sent(&mut self) {
        if let Self::Asked { sent, .. } = self {
            *sent = true;
        }
    }

    /// Whether this viewer needs a link to the publisher itself: its request
    /// and its strokes go there, whatever relays its frames.
    pub(super) const fn wants_publisher(&self) -> bool {
        matches!(self, Self::Asked { .. } | Self::Drawing { .. })
    }

    /// Whether this batch may go out now.
    pub(super) fn admit(&mut self, stroke: &DrawStroke, now: Instant) -> bool {
        match self {
            Self::Drawing { limiter } => limiter.admit(
                stroke.stroke,
                stroke.points.as_slice().len(),
                stroke.end,
                now,
            ),
            _ => false,
        }
    }
}

impl ShareHub {
    /// `from` asks to draw on this device's `track`.
    pub(super) fn sharer_draw_request(
        &mut self,
        from: StreamPeer,
        track: TrackKind,
        generation: u64,
    ) {
        if !track.is_screen() || self.is_blocked(from) {
            return;
        }
        let _ = self.with_draw_board(track, generation, |_, sharer| {
            if !sharer.watched_by(from) || !sharer.draw.request(from, Instant::now()) {
                return;
            }
            sharer.emit(SharerEvent::Drawers(sharer.draw.drawers()));
        });
    }

    /// The sharer allows or declines `viewer`'s waiting request.
    pub(super) fn answer_draw(
        &mut self,
        track: TrackKind,
        viewer: StreamPeer,
        allow: bool,
    ) -> Result<(), ScreenShareError> {
        let (generation, (state, color)) = self
            .with_publication_ref(track, |sharer| {
                let answer = sharer.draw.answer(viewer, allow, Instant::now())?;
                sharer.emit(SharerEvent::Drawers(sharer.draw.drawers()));
                Ok::<_, ScreenShareError>((sharer.generation, answer))
            })
            .ok_or(ScreenShareError::NotLive)??;
        self.send_to(
            viewer,
            StreamControl::DrawPermission {
                track,
                permission: DrawPermission {
                    generation,
                    state,
                    color,
                },
            },
        );
        Ok(())
    }

    /// The sharer takes drawing back from `viewer`.
    pub(super) fn revoke_draw(
        &mut self,
        track: TrackKind,
        viewer: StreamPeer,
    ) -> Result<(), ScreenShareError> {
        let generation = self
            .with_publication_ref(track, |sharer| {
                sharer.draw.revoke(viewer, Instant::now())?;
                sharer.emit(SharerEvent::Drawers(sharer.draw.drawers()));
                Ok::<_, ScreenShareError>(sharer.generation)
            })
            .ok_or(ScreenShareError::NotLive)??;
        self.send_to(
            viewer,
            StreamControl::DrawPermission {
                track,
                permission: DrawPermission {
                    generation,
                    state: DrawPermission::REVOKED,
                    color: 0,
                },
            },
        );
        Ok(())
    }

    /// A stroke batch from `from`'s link: taken only from a live grant and
    /// within its bounds, then signed and relayed down the publication's
    /// tree, from this device's own children on, and shown on this device's
    /// overlay.
    pub(super) fn sharer_draw_stroke(
        &mut self,
        from: StreamPeer,
        track: TrackKind,
        stroke: DrawStroke,
    ) {
        let generation = stroke.generation;
        let Some(Some((color, children))) = self.with_draw_board(track, generation, |_, sharer| {
            let color = sharer.draw.stroke(from, &stroke, Instant::now())?;
            sharer.emit(SharerEvent::Stroke(DrawnStroke::of(from, color, &stroke)));
            let children: Vec<StreamPeer> = sharer
                .tree
                .placed()
                .into_iter()
                .filter(|(_, placement)| placement.parent.is_none())
                .map(|(viewer, _)| viewer)
                .collect();
            Some((color, children))
        }) else {
            return;
        };
        let origin = DrawRelayOrigin::new(
            self.scope.room_id,
            self.scope.channel_id,
            self.scope.local.device_id,
            track,
            from,
            color,
            stroke,
        );
        let Ok(signature) = self.scope.device.sign_draw_relay(&origin) else {
            return;
        };
        let relay = StreamControl::DrawRelay {
            track,
            relay: DrawRelay {
                drawer: from,
                color,
                stroke: origin.stroke,
                signature,
            },
        };
        // The drawer gets its own strokes back too: it may feed children.
        for child in children {
            self.send_to(child, relay.clone());
        }
    }

    /// Requests on every publication that waited too long expire, and their
    /// viewers hear it.
    pub(super) fn expire_draw_requests(&mut self, track: TrackKind) {
        let Some((generation, expired)) = self.with_publication_ref(track, |sharer| {
            let expired = sharer.draw.expire(Instant::now());
            if !expired.is_empty() {
                sharer.emit(SharerEvent::Drawers(sharer.draw.drawers()));
            }
            (sharer.generation, expired)
        }) else {
            return;
        };
        for viewer in expired {
            self.send_to(
                viewer,
                StreamControl::DrawPermission {
                    track,
                    permission: DrawPermission {
                        generation,
                        state: DrawPermission::EXPIRED,
                        color: 0,
                    },
                },
            );
        }
    }

    /// Runs `action` on the publication of `track` when `generation` is its
    /// own.
    fn with_draw_board<T>(
        &mut self,
        track: TrackKind,
        generation: u64,
        action: impl FnOnce(&mut Self, &mut super::sharer::Sharer) -> T,
    ) -> Option<T> {
        if self
            .published
            .get(&track)
            .is_none_or(|sharer| sharer.generation != generation)
        {
            return None;
        }
        self.with_publication(track, action)
    }

    pub(super) fn with_publication_ref<T>(
        &mut self,
        track: TrackKind,
        action: impl FnOnce(&mut super::sharer::Sharer) -> T,
    ) -> Option<T> {
        self.published.get_mut(&track).map(action)
    }

    /// The focused viewer asks to draw on the publication it watches.
    pub(super) fn request_draw(&mut self) -> Result<(), ScreenShareError> {
        let viewer = self.focus.as_mut().ok_or(ScreenShareError::NotWatching)?;
        if !viewer.track.is_screen() {
            return Err(ScreenShareError::NotWatching);
        }
        let generation = viewer.generation().ok_or(ScreenShareError::NotWatching)?;
        if !viewer.draw.ask(Instant::now())? {
            return Ok(());
        }
        let (sharer, track) = (viewer.sharer, viewer.track);
        self.metadata_dirty = true;
        self.send_draw_request(sharer, track, generation);
        Ok(())
    }

    /// Sends the focused viewer's waiting request when a link to its
    /// publisher stands; otherwise it goes out as that link comes up.
    fn send_draw_request(&mut self, sharer: StreamPeer, track: TrackKind, generation: u64) {
        if self.link_of(sharer).is_none() {
            return;
        }
        self.send_to(sharer, StreamControl::DrawRequest { track, generation });
        if let Some(viewer) = self.focus.as_mut() {
            viewer.draw.mark_sent();
        }
    }

    /// A link to `peer` came up: a draw request that waited for it goes out.
    pub(super) fn draw_link_up(&mut self, peer: StreamPeer) {
        let keys: Vec<_> = self
            .subscriptions
            .iter()
            .filter(|(_, viewer)| viewer.sharer == peer && viewer.draw.unsent())
            .map(|(key, _)| *key)
            .collect();
        for key in keys {
            let _ = self.with_subscription(key, |hub| {
                let Some(generation) = hub.focus.as_ref().and_then(|viewer| viewer.generation())
                else {
                    return;
                };
                hub.send_draw_request(key.0, key.1, generation);
            });
        }
    }

    /// The publisher's answer to the focused viewer's request, or a revoke.
    pub(super) fn viewer_draw_permission(&mut self, permission: DrawPermission) {
        let Some(viewer) = self.focus.as_mut() else {
            return;
        };
        if viewer.generation() != Some(permission.generation) {
            return;
        }
        let status = viewer.draw.answered(permission, Instant::now());
        viewer.emit(ViewerEvent::Draw(status));
        self.metadata_dirty = true;
    }

    /// A relayed stroke batch from the link that feeds the focused watch
    /// (the caller routes by it): checked against the publisher device's
    /// signature, forwarded verbatim to this device's children, and shown
    /// unless this device drew it. Whether it was this watch's: of its
    /// generation and signed by its publisher.
    pub(super) fn viewer_draw_relay(&mut self, relay: &DrawRelay) -> bool {
        let local = self.scope.local;
        let Some(viewer) = self.focus.as_ref() else {
            return false;
        };
        if viewer.generation() != Some(relay.stroke.generation) {
            return false;
        }
        let Some(sharer_key) = self
            .link_of(viewer.sharer)
            .map(|link| link.peer.signing_public_key)
        else {
            return false;
        };
        let origin = relay.origin(
            self.scope.room_id,
            self.scope.channel_id,
            viewer.sharer.device_id,
            viewer.track,
        );
        if verify_draw_relay_signature(sharer_key, &origin, relay.signature).is_err() {
            return false;
        }
        let track = viewer.track;
        for child in &viewer.children {
            self.send_to(
                *child,
                StreamControl::DrawRelay {
                    track,
                    relay: relay.clone(),
                },
            );
        }
        if relay.drawer != local {
            viewer.emit(ViewerEvent::Stroke(DrawnStroke::of(
                relay.drawer,
                relay.color,
                &relay.stroke,
            )));
        }
        true
    }

    /// The application's batch of a stroke this device draws on the
    /// publication watch `id` follows: dropped unless drawing is allowed and
    /// the batch fits its bounds.
    pub(super) fn send_stroke(&mut self, input: StrokeInput) -> Result<(), ScreenShareError> {
        let viewer = self.focus.as_mut().ok_or(ScreenShareError::NotWatching)?;
        let generation = viewer.generation().ok_or(ScreenShareError::NotWatching)?;
        let stroke = input
            .into_stroke(generation)
            .ok_or(ScreenShareError::NotDrawing)?;
        if !viewer.draw.admit(&stroke, Instant::now()) {
            return Err(ScreenShareError::NotDrawing);
        }
        let (sharer, track) = (viewer.sharer, viewer.track);
        self.send_to(sharer, StreamControl::DrawStroke { track, stroke });
        Ok(())
    }

    /// The one-second check of the focused viewer's request.
    pub(super) fn viewer_draw_tick(&mut self) {
        let Some(viewer) = self.focus.as_mut() else {
            return;
        };
        if let Some(status) = viewer.draw.tick(Instant::now()) {
            viewer.emit(ViewerEvent::Draw(status));
            self.metadata_dirty = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use hub_core::ids::{AccountId, DeviceId};

    use super::*;

    fn peer(seed: u8) -> StreamPeer {
        StreamPeer {
            account_id: AccountId::from_bytes([seed; 32]),
            device_id: DeviceId::from_bytes([seed; 32]),
        }
    }

    fn stroke(id: u32, points: usize, end: bool) -> DrawStroke {
        DrawStroke {
            generation: 1,
            stroke: id,
            width: 4,
            end,
            points: BoundedVec::new(vec![DrawPoint { x: 1, y: 2 }; points]).unwrap(),
        }
    }

    #[test]
    fn a_request_waits_until_allowed_and_then_strokes_are_taken() {
        let now = Instant::now();
        let mut board = DrawBoard::default();
        let viewer = peer(1);
        assert_eq!(board.stroke(viewer, &stroke(1, 4, false), now), None);
        assert!(board.request(viewer, now));
        // One pending request: a repeat is dropped.
        assert!(!board.request(viewer, now));
        assert_eq!(board.drawers().requests, vec![viewer]);
        // Nothing is drawn before the answer.
        assert_eq!(board.stroke(viewer, &stroke(1, 4, false), now), None);
        assert_eq!(
            board.answer(viewer, true, now),
            Ok((DrawPermission::GRANTED, 0))
        );
        assert_eq!(board.drawers().drawing, vec![(viewer, 0)]);
        assert_eq!(board.stroke(viewer, &stroke(1, 4, false), now), Some(0));
        // An answer with no waiting request is refused.
        assert_eq!(
            board.answer(viewer, true, now),
            Err(ScreenShareError::NoDrawRequest)
        );
    }

    #[test]
    fn a_decline_rests_the_viewer_before_it_may_ask_again() {
        let now = Instant::now();
        let mut board = DrawBoard::default();
        let viewer = peer(1);
        assert!(board.request(viewer, now));
        assert_eq!(
            board.answer(viewer, false, now),
            Ok((DrawPermission::DECLINED, 0))
        );
        assert_eq!(board.stroke(viewer, &stroke(1, 4, false), now), None);
        assert!(!board.request(viewer, now + Duration::from_secs(9)));
        assert!(board.request(viewer, now + ASK_AGAIN_AFTER));
    }

    #[test]
    fn an_unanswered_request_expires_and_a_revoke_ends_a_grant() {
        let now = Instant::now();
        let mut board = DrawBoard::default();
        let (asking, drawing) = (peer(1), peer(2));
        assert!(board.request(asking, now));
        assert!(board.request(drawing, now));
        board.answer(drawing, true, now).unwrap();
        assert!(board.expire(now + Duration::from_secs(29)).is_empty());
        assert_eq!(board.expire(now + REQUEST_EXPIRY), vec![asking]);
        assert!(board.drawers().requests.is_empty());
        // A grant never expires on its own.
        assert_eq!(board.drawers().drawing, vec![(drawing, 0)]);
        assert_eq!(board.revoke(drawing, now), Ok(()));
        assert_eq!(board.stroke(drawing, &stroke(1, 4, false), now), None);
        assert_eq!(
            board.revoke(drawing, now),
            Err(ScreenShareError::NotDrawing)
        );
        // A rest that is over is forgotten.
        board.expire(now + REQUEST_EXPIRY + ASK_AGAIN_AFTER);
        assert!(board.viewers.is_empty());
    }

    #[test]
    fn a_viewer_leaving_ends_its_request_or_grant() {
        let now = Instant::now();
        let mut board = DrawBoard::default();
        let viewer = peer(1);
        assert!(!board.remove(viewer));
        board.request(viewer, now);
        board.answer(viewer, true, now).unwrap();
        assert!(board.remove(viewer));
        assert_eq!(board.drawers(), Drawers::default());
        assert_eq!(board.stroke(viewer, &stroke(1, 4, false), now), None);
    }

    #[test]
    fn each_drawer_gets_the_lowest_free_colour() {
        let now = Instant::now();
        let mut board = DrawBoard::default();
        for seed in 1..=3 {
            board.request(peer(seed), now);
            board.answer(peer(seed), true, now).unwrap();
        }
        assert_eq!(
            board.drawers().drawing,
            vec![(peer(1), 0), (peer(2), 1), (peer(3), 2)]
        );
        board.revoke(peer(2), now).unwrap();
        board.expire(now + ASK_AGAIN_AFTER);
        board.request(peer(4), now);
        assert_eq!(board.answer(peer(4), true, now).unwrap().1, 1);
    }

    #[test]
    fn strokes_are_bounded_per_drawer() {
        let now = Instant::now();
        let mut limiter = StrokeLimiter::default();
        // At most so many new strokes a second.
        for id in 0..u32::from(STROKES_PER_SECOND) {
            assert!(limiter.admit(id, 1, true, now));
        }
        assert!(!limiter.admit(99, 1, true, now));
        let later = now + RATE_WINDOW;
        assert!(limiter.admit(99, 1, true, later));

        // At most so many points a stroke.
        let mut limiter = StrokeLimiter::default();
        let batches = STROKE_MAX_POINTS / DRAW_BATCH_MAX_POINTS;
        for batch in 0..batches {
            let at = now + RATE_WINDOW * u32::try_from(batch).unwrap();
            assert!(limiter.admit(1, DRAW_BATCH_MAX_POINTS, false, at));
        }
        let at = now + RATE_WINDOW * u32::try_from(batches).unwrap();
        assert!(!limiter.admit(1, 1, false, at));
        // A new stroke starts afresh.
        assert!(limiter.admit(2, 1, false, at));

        // At most so many batches a second, and never an empty or oversized one.
        let mut limiter = StrokeLimiter::default();
        for _ in 0..BATCHES_PER_SECOND {
            assert!(limiter.admit(1, 1, false, now));
        }
        assert!(!limiter.admit(1, 1, false, now));
        let mut limiter = StrokeLimiter::default();
        assert!(!limiter.admit(1, 0, false, now));
        assert!(!limiter.admit(1, DRAW_BATCH_MAX_POINTS + 1, false, now));
    }

    #[test]
    fn a_viewer_asks_once_waits_and_rests_after_a_no() {
        let now = Instant::now();
        let mut ask = DrawAsk::default();
        assert_eq!(ask.ask(now), Ok(true));
        assert!(ask.unsent() && ask.wants_publisher());
        ask.mark_sent();
        assert!(!ask.unsent());
        // Asking again while asked sends nothing.
        assert_eq!(ask.ask(now), Ok(false));
        let declined = DrawPermission {
            generation: 1,
            state: DrawPermission::DECLINED,
            color: 0,
        };
        assert_eq!(ask.answered(declined, now), DrawStatus::Declined);
        assert!(!ask.wants_publisher());
        assert_eq!(
            ask.ask(now + Duration::from_secs(5)),
            Err(ScreenShareError::DrawTooSoon)
        );
        assert_eq!(ask.ask(now + ASK_AGAIN_AFTER), Ok(true));
        // Nobody answers: the viewer stops waiting.
        assert_eq!(
            ask.tick(now + ASK_AGAIN_AFTER + Duration::from_secs(34)),
            None
        );
        assert_eq!(
            ask.tick(now + ASK_AGAIN_AFTER + ASK_WAIT),
            Some(DrawStatus::Expired)
        );
    }

    #[test]
    fn a_granted_viewer_draws_until_revoked_and_an_unknown_state_is_a_no() {
        let now = Instant::now();
        let mut ask = DrawAsk::default();
        assert!(!ask.admit(&stroke(1, 1, false), now));
        ask.ask(now).unwrap();
        let granted = DrawPermission {
            generation: 1,
            state: DrawPermission::GRANTED,
            color: 5,
        };
        assert_eq!(ask.answered(granted, now), DrawStatus::Granted { color: 5 });
        assert!(ask.admit(&stroke(1, 1, false), now));
        let revoked = DrawPermission {
            state: DrawPermission::REVOKED,
            ..granted
        };
        assert_eq!(ask.answered(revoked, now), DrawStatus::Revoked);
        assert!(!ask.admit(&stroke(1, 1, false), now));
        let unknown = DrawPermission {
            state: 0x7f,
            ..granted
        };
        assert_eq!(ask.answered(unknown, now), DrawStatus::Declined);
    }

    #[test]
    fn an_application_stroke_outside_its_bounds_never_becomes_a_batch() {
        let input = |width, points| StrokeInput {
            stroke: 1,
            width,
            end: false,
            points: vec![DrawPoint { x: 0, y: 0 }; points],
        };
        assert!(input(4, 1).into_stroke(1).is_some());
        assert!(input(0, 1).into_stroke(1).is_none());
        assert!(input(DRAW_MAX_WIDTH + 1, 1).into_stroke(1).is_none());
        assert!(input(4, 0).into_stroke(1).is_none());
        assert!(input(4, DRAW_BATCH_MAX_POINTS + 1).into_stroke(1).is_none());
    }
}
