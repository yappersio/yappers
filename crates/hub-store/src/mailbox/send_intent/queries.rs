//! Bounded due/oldest scans retain unknown rows and expose a fair continuation cursor.
use super::super::MailboxScanCursor;
use super::*;

const DUE_SCOPE: u8 = 2;
#[cfg(test)]
const CREATED_SCOPE: u8 = 3;

/// Resumes a due scan immediately after the selected inspected row, including inside a page.
/// This is only a range hint; the attempt still rechecks current immutable source and authority.
pub fn due_send_cursor(row: &ClientSendRow) -> MailboxScanCursor {
    MailboxScanCursor {
        key: persistence::index(row.due_at_ms, SendKey::of(row)),
        inclusive: false,
        scope: DUE_SCOPE,
    }
}

/// One unusable send entry cannot suppress independent later intents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendScanIssueKind {
    /// Future canonical semantics remain counted and untouched.
    Unsupported,
    /// Malformed index or metadata bytes require scoped repair.
    Invalid,
    /// The index names no stored metadata row.
    Orphan,
    /// Stored key, account, timestamp or identity does not match its index.
    Misbound,
    /// An oversized value was skipped by length without allocating its body.
    TooLarge,
}
/// Scoped diagnostic for one inspected row; no message contents or secret capabilities are exposed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SendScanIssue {
    /// Known local intent identity, absent when the index itself is malformed.
    pub key: Option<SendKey>,
    /// Reason this row was withheld from scheduling.
    pub kind: SendScanIssueKind,
}

/// A bounded index page; unavailable rows remain byte-identical in the database.
pub struct SendPage {
    /// Understood compact intents in index order.
    pub rows: Vec<ClientSendRow>,
    /// Identities of parked unknown rows encountered in this page.
    pub unsupported: Vec<SendKey>,
    /// At most one scoped issue for each inspected row, retained without mutation.
    pub issues: Vec<SendScanIssue>,
    /// Last scanned fixed index key, including skipped rows.
    pub next: Option<MailboxScanCursor>,
    /// The bounded scan left another index row to inspect.
    pub more: bool,
    /// All inspected rows including malformed and unavailable entries, at most 64.
    pub scanned: usize,
    /// Encoded index/metadata bytes admitted to decoding, at most one MiB.
    pub bytes: usize,
}
impl MailboxRepository<'_> {
    /// Reads at most 64 due index rows; an unsupported row cannot starve later work.
    pub fn due_sends(
        &self,
        account: AccountId,
        now_ms: u64,
        after: Option<&MailboxScanCursor>,
        limit: usize,
    ) -> MailboxResult<SendPage> {
        self.scan_sends(
            schema::MAILBOX_SEND_DUE,
            DUE_SCOPE,
            account,
            Some(now_ms),
            after,
            limit,
        )
    }
    /// Reads only materialized own-history secondary candidates in oldest-first order.
    #[cfg(test)]
    pub fn oldest_sends(
        &self,
        account: AccountId,
        after: Option<&MailboxScanCursor>,
        limit: usize,
    ) -> MailboxResult<SendPage> {
        self.scan_sends(
            schema::MAILBOX_SEND_CREATED,
            CREATED_SCOPE,
            account,
            None,
            after,
            limit,
        )
    }
    /// Current independently bounded byte/item counters, without a full table scan.
    pub fn send_pool_usage(&self) -> MailboxResult<ClientSendUsage> {
        let read = self.store.database().begin_read()?;
        read.open_table(schema::MAILBOX_SEND_USAGE)?
            .get(b"send".as_slice())?
            .map(|v| persistence::decode(v.value()))
            .transpose()
            .map(|v| {
                v.unwrap_or(ClientSendUsage {
                    frozen_bytes: 0,
                    frozen_items: 0,
                    metadata_bytes: 0,
                    metadata_items: 0,
                    ext: Default::default(),
                })
            })
    }
    fn scan_sends(
        &self,
        table: schema::BytesTable,
        scope: u8,
        account: AccountId,
        until: Option<u64>,
        after: Option<&MailboxScanCursor>,
        limit: usize,
    ) -> MailboxResult<SendPage> {
        if limit == 0 || limit > MAX_SEND_PAGE {
            return Err(MailboxError::InvalidInput("send page bound"));
        }
        if let Some(after) = after {
            after.validate(account.as_bytes(), 8 + KEY_BYTES, scope)?;
        }
        let read = self.store.database().begin_read()?;
        let index = read.open_table(table)?;
        let metadata = read.open_table(schema::MAILBOX_SEND_META)?;
        let mut page = SendPage {
            rows: Vec::new(),
            unsupported: Vec::new(),
            issues: Vec::new(),
            next: None,
            more: false,
            scanned: 0,
            bytes: 0,
        };
        let mut end = account.as_bytes().to_vec();
        end.extend_from_slice(&[u8::MAX; 8 + KEY_BYTES - 32 + 1]);
        for entry in index.range(
            after.map_or(account.as_bytes().as_slice(), MailboxScanCursor::key)..end.as_slice(),
        )? {
            let (indexed, value) = entry?;
            let indexed = indexed.value();
            if after.is_some_and(|a| !a.includes(indexed)) {
                continue;
            }
            let at = indexed
                .get(32..40)
                .and_then(|v| v.try_into().ok())
                .map(u64::from_be_bytes);
            if indexed.len() == 8 + KEY_BYTES
                && until.is_some_and(|limit| at.is_some_and(|at| at > limit))
            {
                break;
            }
            if page.scanned == limit {
                page.more = true;
                break;
            }
            let key = decode_key(value.value()).ok();
            let valid_index = key.zip(at).is_some_and(|(key, at)| {
                key.account == account && indexed == persistence::index(at, key)
            });
            let bytes = if valid_index {
                metadata.get(value.value())?
            } else {
                None
            };
            let charge = indexed
                .len()
                .saturating_add(value.value().len())
                .saturating_add(bytes.as_ref().map_or(0, |bytes| bytes.value().len()));
            if charge <= MAX_SEND_SCAN_BYTES
                && page.bytes.saturating_add(charge) > MAX_SEND_SCAN_BYTES
            {
                page.more = true;
                break;
            }
            page.scanned += 1;
            page.next = MailboxScanCursor::after(indexed, 32, 8 + KEY_BYTES, scope);
            if indexed.len() > 8 + KEY_BYTES {
                page.issues.push(SendScanIssue {
                    key,
                    kind: SendScanIssueKind::Invalid,
                });
                page.more = page.next.is_some();
                break;
            }
            if charge > MAX_SEND_SCAN_BYTES {
                page.issues.push(SendScanIssue {
                    key,
                    kind: SendScanIssueKind::TooLarge,
                });
                continue;
            }
            page.bytes += charge;
            let Some(key) = key else {
                page.issues.push(SendScanIssue {
                    key: None,
                    kind: SendScanIssueKind::Invalid,
                });
                continue;
            };
            if !valid_index {
                page.issues.push(SendScanIssue {
                    key: Some(key),
                    kind: SendScanIssueKind::Misbound,
                });
                continue;
            }
            let Some(bytes) = bytes else {
                page.issues.push(SendScanIssue {
                    key: Some(key),
                    kind: SendScanIssueKind::Orphan,
                });
                continue;
            };
            match persistence::decode::<ClientSendRow>(bytes.value()) {
                Ok(row) => {
                    if SendKey::of(&row) != key
                        || at
                            != Some(if until.is_some() {
                                row.due_at_ms
                            } else {
                                row.created_at_ms
                            })
                    {
                        page.issues.push(SendScanIssue {
                            key: Some(key),
                            kind: SendScanIssueKind::Misbound,
                        });
                        continue;
                    }
                    page.rows.push(row);
                }
                Err(MailboxError::Unsupported(_)) => {
                    page.unsupported.push(key);
                    page.issues.push(SendScanIssue {
                        key: Some(key),
                        kind: SendScanIssueKind::Unsupported,
                    });
                }
                Err(_) => page.issues.push(SendScanIssue {
                    key: Some(key),
                    kind: SendScanIssueKind::Invalid,
                }),
            }
        }
        Ok(page)
    }
}
pub(super) fn decode_key(bytes: &[u8]) -> MailboxResult<SendKey> {
    if bytes.len() != KEY_BYTES {
        return Err(MailboxError::Integrity("send key size"));
    }
    let account = AccountId::from_bytes(
        bytes
            .get(..32)
            .and_then(|v| v.try_into().ok())
            .ok_or(MailboxError::Integrity("send account"))?,
    );
    let logical_id = DeliveryId::from_bytes(
        bytes
            .get(32..48)
            .and_then(|v| v.try_into().ok())
            .ok_or(MailboxError::Integrity("send logical identity"))?,
    );
    let revision = u32::from_be_bytes(
        bytes
            .get(48..52)
            .and_then(|v| v.try_into().ok())
            .ok_or(MailboxError::Integrity("send revision"))?,
    );
    let code = u16::from_be_bytes(
        bytes
            .get(52..)
            .and_then(|v| v.try_into().ok())
            .ok_or(MailboxError::Integrity("send kind"))?,
    );
    let kind = InnerKind::from_code(code).ok_or(MailboxError::Integrity("reserved send kind"))?;
    Ok(SendKey {
        account,
        logical_id,
        revision,
        kind,
    })
}
