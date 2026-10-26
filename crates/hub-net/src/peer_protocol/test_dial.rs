//! A scoped trace stops a real shared dial immediately after route filtering.
#![allow(clippy::unwrap_used)]

use super::PeerLacksProtocol;
use iroh::EndpointAddr;
use std::{
    future::Future,
    sync::{Arc, Mutex},
};

#[derive(Clone)]
pub(crate) struct DialAttempt {
    pub(crate) destination: EndpointAddr,
    pub(crate) alpn: Vec<u8>,
}
tokio::task_local! { static TRACE: Arc<Mutex<Vec<DialAttempt>>>; }

pub(super) fn intercept(destination: &EndpointAddr, alpn: &[u8]) -> Option<PeerLacksProtocol> {
    TRACE
        .try_with(|trace| {
            let mut rows = trace.lock().unwrap();
            assert!(
                rows.len() < 8,
                "a bounded mailbox probe attempted too many dials"
            );
            rows.push(DialAttempt {
                destination: destination.clone(),
                alpn: alpn.to_vec(),
            });
            PeerLacksProtocol::new(destination.id, alpn, None)
        })
        .ok()
}

pub(crate) async fn capture<F: Future>(future: F) -> (F::Output, Vec<DialAttempt>) {
    let trace = Arc::new(Mutex::new(Vec::new()));
    let result = TRACE.scope(Arc::clone(&trace), future).await;
    let rows = trace.lock().unwrap().clone();
    (result, rows)
}
