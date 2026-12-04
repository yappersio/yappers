//! Fresh installs on one network sign up to the same stores at the same moment.
use super::scripted::Host;

/// A store admits one stranger operation per network source and class at a time and answers
/// the next with RETRY_LATER. Four fresh accounts on this loopback source that create their
/// mailbox setup at once all finish: a busy answer is asked again after the wait it names,
/// within the store's turn, never left pending until the next setup pass. Repeated, since
/// which signup meets a busy store depends on timing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_fresh_signups_on_one_network_all_finish() {
    let host = Host::pair().await;
    for round in 0..3 {
        let mut accounts = Vec::new();
        for _ in 0..4 {
            let (directory, app, node, root) = crate::service_test_support::fresh_account().await;
            host.configure(&app);
            host.lookup(node.endpoint());
            accounts.push((directory, app, node, root));
        }
        let now = hub_core::time::unix_now_ms_saturating();
        let signup = |index: usize| {
            let (_, app, node, root) = &accounts[index];
            crate::mailbox::initial_setup::initialize(app, root, node, now)
        };
        let (first, second, third, fourth) =
            tokio::join!(signup(0), signup(1), signup(2), signup(3));
        for (index, result) in [first, second, third, fourth].into_iter().enumerate() {
            assert!(
                result.is_ok(),
                "round {round}: account {index} did not finish its signup: {:?}",
                result.err()
            );
        }
    }
}
