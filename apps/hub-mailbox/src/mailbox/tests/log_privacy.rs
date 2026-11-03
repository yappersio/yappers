//! T20 captures real service tracing across worker threads and scans sensitive canaries.

use super::{fixture::*, work_isolation::install_policy};
use hub_core::mailbox::{
    error::{ErrorCode, ErrorReply},
    inbox::Pending,
    work::{Admission, AdmissionKind},
};
use std::{
    io::{self, Write},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

const MAX_CAPTURE_BYTES: usize = 1024 * 1024;

#[derive(Clone, Default)]
struct Capture {
    bytes: Arc<Mutex<Vec<u8>>>,
    overflowed: Arc<AtomicBool>,
}

impl Write for Capture {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut held = self.bytes.lock().unwrap();
        if held.len().saturating_add(bytes.len()) <= MAX_CAPTURE_BYTES {
            held.extend_from_slice(bytes);
        } else {
            self.overflowed.store(true, Ordering::SeqCst);
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'writer> tracing_subscriber::fmt::MakeWriter<'writer> for Capture {
    type Writer = Self;
    fn make_writer(&'writer self) -> Self::Writer {
        self.clone()
    }
}

fn canary(label: &[u8]) -> [u8; 32] {
    let mut bytes = [b'!'; 32];
    bytes[..label.len()].copy_from_slice(label);
    bytes
}

fn assert_redacted(output: &str, bytes: &[u8]) {
    for encoded in [
        String::from_utf8_lossy(bytes).into_owned(),
        data_encoding::HEXLOWER.encode(bytes),
        data_encoding::HEXUPPER.encode(bytes),
        data_encoding::BASE64.encode(bytes),
        data_encoding::BASE64URL_NOPAD.encode(bytes),
        format!("{bytes:?}"),
    ] {
        assert!(
            !output.contains(&encoded),
            "service tracing exposed a T20 canary"
        );
    }
}

#[tokio::test]
async fn service_worker_logs_contain_no_content_account_token_or_secret_canaries() {
    let capture = Capture::default();
    let subscriber = tracing_subscriber::fmt()
        .with_env_filter("off,hub_mailbox::mailbox=trace")
        .with_ansi(false)
        .without_time()
        .with_writer(capture.clone())
        .finish();
    // Global dispatch deliberately covers spawn_blocking workers as well as
    // async handlers. Thread-local dispatch would silently miss their events.
    tracing::subscriber::set_global_default(subscriber).unwrap();
    let f = Fixture::new(47).await;
    let content = canary(b"T20_PRIVATE_MESSAGE_CONTENT");
    let account = canary(b"T20_PRIVATE_ACCOUNT_ID");
    let token = canary(b"T20_PRIVATE_INVITATION_TOKEN");
    let wrong_token = canary(b"T20_PRIVATE_REFUSED_TOKEN");
    let entry = install_policy(&f, 150, token).await;
    let mut copy = f.copy(151, SizeClass::KIB_1);
    copy.enc = account;
    let mut ciphertext = copy.ciphertext.into_inner();
    ciphertext[..content.len()].copy_from_slice(&content);
    copy.ciphertext = BoundedBytes::new(ciphertext).unwrap();
    let mut put = Put {
        copy: CanonicalBytes::from_value(&copy).unwrap(),
        signature: zero(),
        ext: Default::default(),
    };
    put.signature = f
        .writer
        .sign_command(
            f.session.binding().exporter(),
            &[151; 16],
            FrameKind::PUT.code(),
            &put.unsigned_bytes().unwrap(),
        )
        .unwrap();
    let _: PutReply = call(&f.session, FrameKind::PUT, 151, &put).await;
    let mut request_copy = f.copy(152, SizeClass::KIB_4);
    let mut header = request_copy.header.decode().unwrap();
    header.grant_id = GrantId::from_bytes(entry);
    request_copy.header = CanonicalBytes::from_value(&header).unwrap();
    let refusal = raw(
        &f.session,
        FrameKind::REQUEST_PUT,
        152,
        &RequestPut {
            copy: CanonicalBytes::from_value(&request_copy).unwrap(),
            admission: CanonicalBytes::from_value(&Admission {
                kind: AdmissionKind::INVITATION,
                payload: BoundedBytes::new(wrong_token.to_vec()).unwrap(),
                ext: Default::default(),
            })
            .unwrap(),
            ext: Default::default(),
        },
    )
    .await;
    let refusal: ErrorReply = decode_canonical_body(refusal.payload.as_slice()).unwrap();
    assert_eq!(refusal.code, ErrorCode::ADMISSION_DENIED);

    // Produce actual nonempty service diagnostics on blocking request workers.
    // The existing injected clock then observes a freeze until it is corrected.
    f.service
        .shared
        .store()
        .unwrap()
        .acknowledge_clock_correction(hub_mailbox_store::ClockSample {
            wall_ms: f.clock.wall_ms + 600_000,
            monotonic_ms: f.clock.monotonic_ms,
        })
        .unwrap()
        .into_outcome();
    let pending = Pending {
        after_seq: 0,
        limit: 64,
        ext: Default::default(),
    };
    let _: PendingReply = call(&f.session, FrameKind::PENDING, 153, &pending).await;
    f.service
        .shared
        .store()
        .unwrap()
        .acknowledge_clock_correction(f.clock)
        .unwrap()
        .into_outcome();
    let _: PendingReply = call(&f.session, FrameKind::PENDING, 154, &pending).await;
    let allocation = f.roster.allocation.into_bytes();
    let slot = f.slots[0].into_bytes();
    f.close().await;

    assert!(!capture.overflowed.load(Ordering::SeqCst));
    let output = String::from_utf8(capture.bytes.lock().unwrap().clone()).unwrap();
    assert!(output.contains("mailbox clock health changed"));
    assert!(output.contains("admission_frozen=true"));
    assert!(output.contains("admission_frozen=false"));
    for value in [
        content,
        account,
        token,
        wrong_token,
        allocation,
        [47; 32],
        [48; 32],
        [82; 32],
    ] {
        assert_redacted(&output, &value);
    }
    assert_redacted(&output, &slot);
    assert_redacted(&output, &[47; 64]);
}
