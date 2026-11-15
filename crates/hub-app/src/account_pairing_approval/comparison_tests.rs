//! T49 approver-side comparison tests against the real pairing service and local network.
#![cfg(windows)]

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use hub_core::{
    ids::{DeviceId, IrohEndpointId, PairingSessionId},
    pairing::PairingQrPayload,
};
use hub_crypto::VaultPassword;
use hub_net::{EndpointConfig, EndpointMode, RelayChoice};
use iroh::SecretKey;
use tokio::sync::{mpsc, oneshot};

use crate::{
    AccountNetworkSupervisor, AccountPairingApprovalError, AccountPairingApprovalReport,
    DevicePairingError, DevicePairingProgress, DevicePairingReport, HubApp, InitialVaultProtector,
    PairingComparisonDecision, PairingComparisonError, PairingComparisonFuture,
    PairingComparisonGate, PairingComparisonPrompt, PendingDevicePairing,
};

const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon \
    abandon abandon abandon about";

/// One approver account with its running local network.
struct Approver {
    _directory: tempfile::TempDir,
    app: Arc<HubApp>,
    supervisor: AccountNetworkSupervisor,
    _mailbox: hub_net::IrohEndpoint,
}

impl Approver {
    /// A platform-user account; the root is sealed until an approval unlocks it.
    async fn start(secret: u8) -> Self {
        Self::start_with(secret, InitialVaultProtector::WindowsUser, false).await
    }

    /// An app-password account whose root is closed as if the password was never entered.
    async fn start_root_closed(secret: u8) -> Self {
        let password = VaultPassword::new("t49-comparison-root-closed");
        Self::start_with(secret, InitialVaultProtector::Password(&password), true).await
    }

    async fn start_with(
        secret: u8,
        protector: InitialVaultProtector<'_>,
        close_root: bool,
    ) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        match protector {
            InitialVaultProtector::Password(password) => {
                app.create_seeded_password_account_fixture(MNEMONIC, password);
            }
            protector => {
                app.create_seeded_account_fixture(MNEMONIC, protector)
                    .unwrap();
            }
        }
        if close_root {
            app.close_app_password_root();
        }
        let mailbox = EndpointConfig::new(
            SecretKey::from_bytes(&[secret; 32]),
            EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        let supervisor = AccountNetworkSupervisor::start(Arc::clone(&app), EndpointMode::LocalOnly)
            .await
            .unwrap();
        Self {
            _directory: directory,
            app,
            supervisor,
            _mailbox: mailbox,
        }
    }

    fn account_id(&self) -> hub_core::ids::AccountId {
        self.app
            .store()
            .local_identity()
            .unwrap()
            .unwrap()
            .account_id()
    }
}

fn account_has_device(
    app: &HubApp,
    account_id: hub_core::ids::AccountId,
    device: DeviceId,
) -> bool {
    app.current_manifest_authority(account_id)
        .unwrap()
        .governance()
        .reduction()
        .devices
        .iter()
        .any(|entry| entry.device_id == device)
}

/// One joining device with a pending pairing code.
struct Joiner {
    _directory: tempfile::TempDir,
    app: Arc<HubApp>,
    pending: PendingDevicePairing,
}

impl Joiner {
    async fn start() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        let pending = PendingDevicePairing::start(
            Arc::clone(&app),
            EndpointMode::LocalOnly,
            &RelayChoice::Default,
        )
        .await
        .unwrap();
        Self {
            _directory: directory,
            app,
            pending,
        }
    }

    fn qr(&self) -> PairingQrPayload {
        hub_core::pairing_code::decode_pairing_qr(
            self.pending.pairing_code().expect("forward pairing code"),
        )
        .unwrap()
    }

    fn session_id(&self) -> PairingSessionId {
        self.pending.session_id()
    }
}

/// A running joiner attempt driven by the test's person.
struct JoinerRun {
    task: tokio::task::JoinHandle<Result<DevicePairingReport, DevicePairingError>>,
    comparison: crate::PairingComparisonHandle,
    prompts: mpsc::UnboundedReceiver<PairingComparisonPrompt>,
}

impl JoinerRun {
    fn start(pending: PendingDevicePairing) -> Self {
        pending.manual_comparison_for_test();
        let comparison = pending.comparison();
        let (prompt_tx, prompts) = mpsc::unbounded_channel();
        let mut prompt_tx = Some(prompt_tx);
        let task = tokio::spawn(async move {
            pending
                .complete_until(std::future::pending::<()>(), move |progress| {
                    if let DevicePairingProgress::ComparingWords(prompt) = progress
                        && let Some(tx) = prompt_tx.take()
                    {
                        let _ = tx.send(prompt);
                    }
                })
                .await
        });
        Self {
            task,
            comparison,
            prompts,
        }
    }

    async fn words(&mut self) -> PairingComparisonPrompt {
        tokio::time::timeout(Duration::from_secs(20), self.prompts.recv())
            .await
            .expect("the joiner must show the words")
            .expect("the joiner comparison prompt channel must stay open")
    }

    fn answer(&self, decision: PairingComparisonDecision) {
        self.comparison.answer(decision).unwrap();
    }

    async fn finish(self) -> Result<DevicePairingReport, DevicePairingError> {
        tokio::time::timeout(Duration::from_secs(30), self.task)
            .await
            .expect("the joiner attempt must finish")
            .unwrap()
    }
}

type ApprovalTask = tokio::task::JoinHandle<(
    Result<AccountPairingApprovalReport, AccountPairingApprovalError>,
    AccountNetworkSupervisor,
)>;

fn spawn_approval(
    mut supervisor: AccountNetworkSupervisor,
    qr: PairingQrPayload,
    gate: impl PairingComparisonGate + 'static,
) -> ApprovalTask {
    tokio::spawn(async move {
        let result = supervisor.approve_pairing(&qr, &gate).await;
        (result, supervisor)
    })
}

/// A gate that records the prompt and answers what the test sends.
#[derive(Clone, Default)]
struct ChannelGate {
    prompts: Arc<Mutex<Vec<PairingComparisonPrompt>>>,
    answer: Arc<Mutex<Option<oneshot::Receiver<PairingComparisonDecision>>>>,
}

impl ChannelGate {
    fn new() -> (Self, oneshot::Sender<PairingComparisonDecision>) {
        let (sender, receiver) = oneshot::channel();
        (
            Self {
                prompts: Arc::default(),
                answer: Arc::new(Mutex::new(Some(receiver))),
            },
            sender,
        )
    }

    async fn prompt(&self) -> PairingComparisonPrompt {
        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                if let Some(prompt) = self
                    .prompts
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .first()
                    .cloned()
                {
                    return prompt;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the gate must have recorded its prompt")
    }
}

impl PairingComparisonGate for ChannelGate {
    fn decide(&self, prompt: PairingComparisonPrompt) -> PairingComparisonFuture {
        self.prompts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(prompt);
        let receiver = self
            .answer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        Box::pin(async move {
            match receiver {
                Some(receiver) => receiver
                    .await
                    .unwrap_or(PairingComparisonDecision::Mismatch),
                None => PairingComparisonDecision::Mismatch,
            }
        })
    }
}

/// A gate that never answers, so only its comparison deadline ends the wait.
struct NoAnswerGate;

impl PairingComparisonGate for NoAnswerGate {
    fn decide(&self, _prompt: PairingComparisonPrompt) -> PairingComparisonFuture {
        Box::pin(std::future::pending())
    }
}

/// A gate whose future resolves to `Mismatch` when the person's sender is dropped.
#[derive(Clone)]
struct DroppedSenderGate {
    sender: Arc<Mutex<Option<oneshot::Sender<PairingComparisonDecision>>>>,
}

impl PairingComparisonGate for DroppedSenderGate {
    fn decide(&self, _prompt: PairingComparisonPrompt) -> PairingComparisonFuture {
        let receiver = {
            let mut slot = self
                .sender
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let (sender, receiver) = oneshot::channel();
            *slot = Some(sender);
            receiver
        };
        Box::pin(async move {
            receiver
                .await
                .unwrap_or(PairingComparisonDecision::Mismatch)
        })
    }
}

fn comparison_mismatch(error: AccountPairingApprovalError) -> bool {
    matches!(
        error,
        AccountPairingApprovalError::Comparison(PairingComparisonError::Mismatch)
    )
}

fn comparison_rejected(error: AccountPairingApprovalError) -> bool {
    matches!(
        error,
        AccountPairingApprovalError::Comparison(PairingComparisonError::Rejected)
    )
}

fn comparison_timed_out(error: AccountPairingApprovalError) -> bool {
    matches!(
        error,
        AccountPairingApprovalError::Comparison(PairingComparisonError::TimedOut)
    )
}

fn comparison_timed_out_of(
    result: &Result<AccountPairingApprovalReport, AccountPairingApprovalError>,
) -> bool {
    matches!(
        result,
        Err(AccountPairingApprovalError::Comparison(
            PairingComparisonError::TimedOut
        ))
    )
}

async fn yield_until_peer_end(endpoint: IrohEndpointId) -> bool {
    for _ in 0..2_000 {
        if crate::pairing_service::peer_comparison_end_recorded_for_test(&endpoint) {
            return true;
        }
        tokio::task::yield_now().await;
    }
    false
}

#[tokio::test]
async fn a_change_of_authority_during_the_wait_ends_the_session() {
    let mut approver = Approver::start(0x2c).await;
    let account_id = approver.account_id();
    let first = Joiner::start().await;
    let first_qr = first.qr();
    let first_device = first_qr.offer.initiator_device_id;
    let mut first_run = JoinerRun::start(first.pending);
    let begun = approver
        .supervisor
        .begin_pairing_approval(&first_qr, crate::PairingOrigin::ScannedOffer)
        .await
        .unwrap();
    let _ = first_run.words().await;
    let _ = begun.prompt();

    let second = Joiner::start().await;
    let second_qr = second.qr();
    let second_device = second_qr.offer.initiator_device_id;
    let mut second_run = JoinerRun::start(second.pending);
    let (second_gate, second_answer) = ChannelGate::new();
    let second_approval = spawn_approval(approver.supervisor, second_qr, second_gate.clone());
    let _ = second_run.words().await;
    let _ = second_gate.prompt().await;
    second_answer
        .send(PairingComparisonDecision::Match)
        .unwrap();
    second_run.answer(PairingComparisonDecision::Match);
    let (second_report, mut supervisor) = second_approval.await.unwrap();
    let second_report = second_report.unwrap();
    let _ = second_run.finish().await.unwrap();

    let outcome = match begun
        .finish_comparison(Some(PairingComparisonDecision::Match))
        .await
    {
        Ok(confirmed) => supervisor.finish_pairing_approval(confirmed).await,
        Err(error) => Err(error),
    };
    assert!(
        comparison_rejected(outcome.unwrap_err()),
        "words shown for the old frontier must not authorize after it moved"
    );
    assert!(
        matches!(
            first_run.finish().await,
            Err(DevicePairingError::ComparisonRejected)
        ),
        "the first joining device must be told the comparison ended"
    );
    assert!(!account_has_device(&approver.app, account_id, first_device));
    assert_eq!(second_report.bootstrap.device_id, second_device);
    supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_recheck_failure_after_the_joiner_confirms_ends_the_session() {
    let Approver {
        _directory,
        app,
        supervisor,
        _mailbox,
    } = Approver::start(0x30).await;
    let account_id = app.store().local_identity().unwrap().unwrap().account_id();
    let joiner = Joiner::start().await;
    let session_id = joiner.session_id();
    let qr = joiner.qr();
    let device = qr.offer.initiator_device_id;
    let (gate, answer) = ChannelGate::new();
    let mut run = JoinerRun::start(joiner.pending);
    let approval = spawn_approval(supervisor, qr, gate.clone());
    let _ = run.words().await;
    let _ = gate.prompt().await;
    // This failpoint is only read by the re-check after X2 returns Confirmed.
    crate::pairing_comparison::fail_authority_read_after_confirmation_for_test(session_id);
    answer.send(PairingComparisonDecision::Match).unwrap();
    run.answer(PairingComparisonDecision::Match);
    let (result, supervisor) = approval.await.unwrap();
    assert!(comparison_rejected(result.unwrap_err()));
    assert!(
        matches!(
            run.finish().await,
            Err(DevicePairingError::ComparisonRejected)
        ),
        "the joiner that latched Confirmed must not wait for an authorization"
    );
    assert!(!account_has_device(&app, account_id, device));
    supervisor.shutdown().await.unwrap();
}

/// D2: a failed authority read refuses instead of passing.
#[tokio::test]
async fn a_failing_authority_read_refuses() {
    let mut approver = Approver::start(0x2d).await;
    let account_id = approver.account_id();
    let joiner = Joiner::start().await;
    let qr = joiner.qr();
    let session_id = joiner.session_id();
    let device = qr.offer.initiator_device_id;
    let mut run = JoinerRun::start(joiner.pending);
    let begun = approver
        .supervisor
        .begin_pairing_approval(&qr, crate::PairingOrigin::ScannedOffer)
        .await
        .unwrap();
    let _ = run.words().await;
    crate::pairing_comparison::fail_authority_read_for_test(session_id);
    let outcome = match begun
        .finish_comparison(Some(PairingComparisonDecision::Match))
        .await
    {
        Ok(confirmed) => approver.supervisor.finish_pairing_approval(confirmed).await,
        Err(error) => Err(error),
    };
    assert!(
        comparison_rejected(outcome.unwrap_err()),
        "an unreadable authority must refuse"
    );
    assert!(matches!(
        run.finish().await,
        Err(DevicePairingError::ComparisonRejected)
    ));
    assert!(!account_has_device(&approver.app, account_id, device));
    approver.supervisor.shutdown().await.unwrap();
}

#[cfg(test)]
mod timeout_tests;

#[cfg(test)]
mod reverse_tests;

#[cfg(test)]
mod spec_tests;
