//! In-memory scripted store replies; no endpoint or server is contacted.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::super::*;
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{
        CanonicalBody, CanonicalBytes, decode_canonical_body, encode_canonical_body,
        encode_canonical_body_preserving_unknown,
    },
    frame::FRAME_HEADER_LEN,
    mailbox::{
        copy::{Copy, CopyHeader, SizeClass, Wake},
        error::{ErrorCode, ErrorReply},
        frame_decode::DecodedMailboxFrame,
        ids::{CopyId, GrantId, StoreId},
        inbox::{Ack, AckDisposition, AckEntry, Get, Pending, PendingEntry},
        ops::{FrameKind, MailboxFrame},
        replies::{AckReply, GetReply, GetState, PendingReply},
    },
};
use hub_net::protocols::mailbox::ClientError;
use hub_store::mailbox::MailboxResult;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

pub struct Entropy(pub u8);
impl hub_crypto::EntropySource for Entropy {
    fn fill(&mut self, bytes: &mut [u8]) -> Result<(), hub_crypto::EntropyError> {
        self.0 = self.0.wrapping_add(1);
        bytes.fill(self.0);
        Ok(())
    }
}

pub struct Reply {
    frames: Vec<DecodedMailboxFrame>,
    bytes: usize,
}
impl FetchReply for Reply {
    fn frames(&self) -> &[DecodedMailboxFrame] {
        &self.frames
    }
    fn wire_bytes(&self) -> usize {
        self.bytes
    }
}

pub struct Store {
    pub id: StoreId,
    pub copies: Vec<CanonicalBytes<Copy, 278762>>,
    pub gets: Arc<AtomicUsize>,
    pub unknown: BTreeSet<CopyId>,
    pub unknown_entries: BTreeSet<CopyId>,
    pub malformed: BTreeSet<CopyId>,
    pub failed: bool,
    pub slow: bool,
    pub wrong_index: bool,
    pub whole_refusal: Option<bool>,
    /// Raw error code and retry hint refusing every Pending scan.
    pub pending_refusal: Option<(u16, u32)>,
}
impl Store {
    pub fn new(id: u8, ids: &[u8], large: bool) -> Self {
        Self {
            id: StoreId::from_bytes([id; 16]),
            copies: ids
                .iter()
                .map(|id| {
                    let header = CopyHeader {
                        copy_id: CopyId::from_bytes([*id; 32]),
                        grant_id: GrantId::from_bytes([3; 16]),
                        epoch: 1,
                        not_after: 500_000,
                        wake: Wake::NONE,
                        size_class: if large {
                            SizeClass::KIB_272
                        } else {
                            SizeClass::KIB_1
                        },
                        ext: Default::default(),
                    };
                    CanonicalBytes::from_value(&Copy {
                        header: CanonicalBytes::from_value(&header).unwrap(),
                        enc: [4; 32],
                        ciphertext: BoundedBytes::new(vec![5; if large { 278528 } else { 1024 }])
                            .unwrap(),
                        ext: Default::default(),
                    })
                    .unwrap()
                })
                .collect(),
            gets: Arc::new(AtomicUsize::new(0)),
            unknown: BTreeSet::new(),
            unknown_entries: BTreeSet::new(),
            malformed: BTreeSet::new(),
            failed: false,
            slow: false,
            wrong_index: false,
            whole_refusal: None,
            pending_refusal: None,
        }
    }
}
fn frame<T: CanonicalBody>(kind: FrameKind, id: [u8; 16], value: &T) -> DecodedMailboxFrame {
    let frame = MailboxFrame {
        kind,
        request_id: id,
        payload: BoundedBytes::new(encode_canonical_body(value).unwrap()).unwrap(),
        ext: Default::default(),
    };
    MailboxFrame::decode_with_payload_status(&encode_canonical_body(&frame).unwrap()).unwrap()
}
fn future_critical(frame: &mut DecodedMailboxFrame) {
    let mut bytes = frame.frame.payload.as_slice().to_vec();
    bytes.extend_from_slice(&[3, 3, 1, 9]);
    frame.frame.payload = BoundedBytes::new(bytes).unwrap();
    frame.payload = frame.frame.payload_status();
}
fn refusal(id: [u8; 16], code: u16, retry_after_ms: u32) -> DecodedMailboxFrame {
    let refusal = ErrorReply {
        code: ErrorCode::from_code(code).unwrap(),
        retry_after_ms,
        current_revision: 0,
        unsupported_kind: FrameKind::NONE,
        ext: Default::default(),
    };
    // A future code without a retry hint only encodes as retained evidence.
    let frame = MailboxFrame {
        kind: FrameKind::ERROR,
        request_id: id,
        payload: BoundedBytes::new(encode_canonical_body_preserving_unknown(&refusal).unwrap())
            .unwrap(),
        ext: Default::default(),
    };
    MailboxFrame::decode_with_payload_status(&encode_canonical_body(&frame).unwrap()).unwrap()
}
impl FetchTransport for Store {
    type Reply = Reply;
    fn store_id(&self) -> StoreId {
        self.id
    }
    async fn exchange(
        &self,
        request: MailboxFrame,
        count: usize,
        allowance: usize,
    ) -> Result<Reply, ClientError> {
        if self.slow {
            tokio::time::sleep(std::time::Duration::from_secs(11)).await;
        }
        if self.failed {
            return Err(ClientError::Timeout);
        }
        let frames = match request.kind {
            FrameKind::PENDING if self.pending_refusal.is_some() => self
                .pending_refusal
                .map(|(code, retry_after_ms)| refusal(request.request_id, code, retry_after_ms))
                .into_iter()
                .collect(),
            FrameKind::PENDING => {
                let query: Pending = decode_canonical_body(request.payload.as_slice()).unwrap();
                let items = self
                    .copies
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| (*i as u64) + 1 > query.after_seq)
                    .take(usize::from(query.limit))
                    .map(|(i, copy)| {
                        let header = copy.decode().unwrap().header;
                        let id = header.decode().unwrap().copy_id;
                        let mut entry = encode_canonical_body(&PendingEntry {
                            seq: i as u64 + 1,
                            header,
                            ext: Default::default(),
                        })
                        .unwrap();
                        if self.unknown_entries.contains(&id) {
                            // A future critical entry field (odd number 3).
                            entry.extend_from_slice(&[3, 3, 1, 9]);
                        }
                        CanonicalBytes::<PendingEntry, 209>::from_bytes_preserving_unknown(entry)
                            .unwrap()
                    })
                    .collect::<Vec<_>>();
                let last = items.last().map_or(query.after_seq, |entry| {
                    entry.decode_preserving_unknown().unwrap().0.seq
                });
                vec![frame(
                    FrameKind::PENDING_REPLY,
                    request.request_id,
                    &PendingReply {
                        items: BoundedVec::new(items).unwrap(),
                        next_after: last,
                        more: last < self.copies.len() as u64,
                        ext: Default::default(),
                    },
                )]
            }
            FrameKind::GET => {
                self.gets.fetch_add(1, Ordering::SeqCst);
                let query: Get = decode_canonical_body(request.payload.as_slice()).unwrap();
                let mut remaining = query.byte_budget as usize;
                if let Some(critical) = self.whole_refusal {
                    let refusal = hub_core::mailbox::error::ErrorReply {
                        code: hub_core::mailbox::error::ErrorCode::ADMISSION_DENIED,
                        retry_after_ms: 0,
                        current_revision: 0,
                        unsupported_kind: FrameKind::NONE,
                        ext: Default::default(),
                    };
                    let mut raw = frame(FrameKind::ERROR, request.request_id, &refusal);
                    if critical {
                        future_critical(&mut raw);
                    }
                    vec![raw]
                } else {
                    query
                        .ids
                        .as_slice()
                        .iter()
                        .enumerate()
                        .map(|(index, id)| {
                            let copy = self
                                .copies
                                .iter()
                                .find(|copy| {
                                    copy.decode().unwrap().header.decode().unwrap().copy_id == *id
                                })
                                .cloned();
                            let fits = copy
                                .as_ref()
                                .is_some_and(|copy| copy.as_bytes().len() <= remaining);
                            let reply = GetReply {
                                index: if self.wrong_index { 63 } else { index as u8 },
                                last: index + 1 == query.ids.len(),
                                id: *id,
                                state: if fits {
                                    GetState::BODY
                                } else if copy.is_some() {
                                    GetState::BUDGET_EXHAUSTED
                                } else {
                                    GetState::GONE
                                },
                                copy: if fits { copy } else { None },
                                ext: Default::default(),
                            };
                            if let Some(copy) = &reply.copy {
                                remaining -= copy.as_bytes().len();
                            }
                            let mut result =
                                frame(FrameKind::GET_REPLY, request.request_id, &reply);
                            if self.unknown.contains(id) {
                                future_critical(&mut result);
                            }
                            if self.malformed.contains(id) {
                                result.frame.payload = BoundedBytes::new(vec![0]).unwrap();
                                result.payload = result.frame.payload_status();
                            }
                            result
                        })
                        .collect()
                }
            }
            FrameKind::ACK => {
                let query: Ack = decode_canonical_body(request.payload.as_slice()).unwrap();
                vec![frame(
                    FrameKind::ACK_REPLY,
                    request.request_id,
                    &AckReply {
                        processed: query.entries.len() as u8,
                        ext: Default::default(),
                    },
                )]
            }
            _ => return Err(ClientError::UnexpectedReply),
        };
        assert!(
            frames.len() == count || frames.len() == 1 && frames[0].frame.kind == FrameKind::ERROR
        );
        let bytes = frames
            .iter()
            .map(|value| encode_canonical_body(&value.frame).unwrap().len() + FRAME_HEADER_LEN)
            .sum();
        if bytes > allowance {
            return Err(ClientError::Capacity);
        }
        Ok(Reply { frames, bytes })
    }
}

#[derive(Default)]
pub struct Receiver {
    pub pairs: BTreeMap<CopyId, Vec<(StoreId, CopyId)>>,
    pub held: BTreeSet<(StoreId, CopyId)>,
    pub owed: BTreeMap<(StoreId, CopyId), AckDisposition>,
    pub received: Vec<CopyId>,
    pub parked: BTreeSet<(StoreId, Option<CopyId>)>,
    pub paused: bool,
    pub fail_copy: Option<CopyId>,
}
impl FetchReceiver for Receiver {
    async fn store_unsupported(
        &mut self,
        store: StoreId,
        _lease: FetchLease,
    ) -> MailboxResult<bool> {
        Ok(self.parked.contains(&(store, None)))
    }
    async fn plan(
        &mut self,
        store: StoreId,
        ids: Vec<CopyId>,
        _lease: FetchLease,
    ) -> MailboxResult<ReceivePlan> {
        let mut missing = Vec::new();
        for id in ids {
            if self.held.contains(&(store, id)) {
                self.owed.insert((store, id), AckDisposition::STORED);
            } else if !self.parked.contains(&(store, Some(id))) {
                missing.push(id);
            }
        }
        let acknowledgements = self
            .owed
            .iter()
            .filter(|((at, _), _)| *at == store)
            .take(64)
            .map(|((_, id), disposition)| {
                CanonicalBytes::from_value(&AckEntry {
                    copy_id: *id,
                    disposition: *disposition,
                    ext: Default::default(),
                })
                .unwrap()
            })
            .collect();
        Ok(ReceivePlan {
            missing,
            acknowledgements,
            can_get: !self.paused,
        })
    }
    async fn receive(
        &mut self,
        store: StoreId,
        copy: CanonicalBytes<Copy, 278762>,
        _lease: FetchLease,
    ) -> MailboxResult<()> {
        let id = copy.decode()?.header.decode()?.copy_id;
        if self.fail_copy == Some(id) {
            return Err(hub_store::mailbox::MailboxError::PendingAuthority);
        }
        self.received.push(id);
        for (at, id) in self
            .pairs
            .get(&id)
            .cloned()
            .unwrap_or_else(|| vec![(store, id)])
        {
            self.held.insert((at, id));
            self.owed.insert((at, id), AckDisposition::STORED);
        }
        Ok(())
    }
    async fn retain_unknown(
        &mut self,
        store: StoreId,
        id: Option<CopyId>,
        _frame: Vec<u8>,
        _lease: FetchLease,
    ) -> MailboxResult<()> {
        self.parked.insert((store, id));
        Ok(())
    }
    async fn acknowledged(
        &mut self,
        store: StoreId,
        entries: Vec<CanonicalBytes<AckEntry, 99>>,
        _lease: FetchLease,
    ) -> MailboxResult<()> {
        for entry in entries {
            self.owed.remove(&(store, entry.decode()?.copy_id));
        }
        Ok(())
    }
    async fn checkpoint(
        &mut self,
        _store: StoreId,
        _after: u64,
        _more: bool,
        _lease: FetchLease,
    ) -> MailboxResult<()> {
        Ok(())
    }
}
