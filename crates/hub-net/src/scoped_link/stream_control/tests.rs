//! Typed refusal and waiter wakeups on memory streams, without network contact.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;
use crate::{MemoryNetwork, ScopedDialer, ScopedListener};
use hub_core::ids::IrohEndpointId;
use std::{sync::Arc, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const REFUSED: u32 = 0x4d42_0001;

#[test]
fn application_codes_are_typed_and_connection_failures_are_not_refusals() {
    let reset = ScopedStreamReset { code: REFUSED }.into_io();
    assert_eq!(scoped_stream_reset_code(&reset), Some(REFUSED));
    let reset: io::Error = iroh::endpoint::ReadError::Reset(REFUSED.into()).into();
    assert_eq!(scoped_stream_reset_code(&reset), Some(REFUSED));
    let stopped: io::Error = iroh::endpoint::WriteError::Stopped(REFUSED.into()).into();
    assert_eq!(scoped_stream_reset_code(&stopped), Some(REFUSED));
    assert_eq!(
        scoped_stream_reset_code(&io::ErrorKind::BrokenPipe.into()),
        None
    );
    let lookalike = io::Error::other(format!("scoped stream refused with code {REFUSED}"));
    assert_eq!(scoped_stream_reset_code(&lookalike), None);
}

#[tokio::test]
async fn stop_wakes_a_writer_blocked_by_an_unread_one_byte_window() {
    let (writer, reader) = tokio::io::duplex(1);
    let (mut send, mut recv) = memory_direction(Box::pin(writer), Box::pin(reader));
    send.write_all(&[1]).await.unwrap();
    let blocked = tokio::spawn(async move { send.write_all(&[2]).await });
    tokio::task::yield_now().await;
    assert!(!blocked.is_finished());
    recv.as_mut().get_mut().stop(REFUSED).unwrap();
    let error = tokio::time::timeout(Duration::from_secs(1), blocked)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert_eq!(scoped_stream_reset_code(&error), Some(REFUSED));
}

#[tokio::test]
async fn reset_wakes_a_reader_waiting_for_any_body_bytes() {
    let (writer, reader) = tokio::io::duplex(1);
    let (mut send, mut recv) = memory_direction(Box::pin(writer), Box::pin(reader));
    let blocked = tokio::spawn(async move { recv.read_u8().await });
    tokio::task::yield_now().await;
    assert!(!blocked.is_finished());
    send.as_mut().get_mut().reset(REFUSED).unwrap();
    let error = tokio::time::timeout(Duration::from_secs(1), blocked)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert_eq!(scoped_stream_reset_code(&error), Some(REFUSED));
}

async fn links() -> (Arc<dyn crate::ScopedLink>, Arc<dyn crate::ScopedLink>) {
    let network = MemoryNetwork::with_stream_window(1);
    let server = iroh::SecretKey::from_bytes(&[181; 32]).public();
    let listener = network.listen(
        IrohEndpointId::from_bytes(*server.as_bytes()),
        b"reset-test",
    );
    let dialer = network.dialer(IrohEndpointId::from_bytes([182; 32]));
    let client = dialer
        .dial(iroh::EndpointAddr::new(server), b"reset-test")
        .await
        .unwrap();
    (client, listener.accept().await.unwrap())
}

#[tokio::test]
async fn memory_link_reset_reaches_legacy_reader_and_preserves_sibling_stream() {
    let (client, server) = links().await;
    let (mut first_send, mut first_recv) = client.open_bi().await.unwrap();
    first_send.write_all(&[1]).await.unwrap();
    let (mut refused_send, mut refused_recv) = server.accept_bi_controlled().await.unwrap();
    assert_eq!(refused_recv.read_u8().await.unwrap(), 1);
    refused_send.as_mut().get_mut().reset(REFUSED).unwrap();
    refused_recv.as_mut().get_mut().stop(REFUSED).unwrap();
    assert_eq!(
        scoped_stream_reset_code(&first_recv.read_u8().await.unwrap_err()),
        Some(REFUSED)
    );

    let (mut second_send, mut second_recv) = client.open_bi_controlled().await.unwrap();
    second_send.write_all(&[2]).await.unwrap();
    let (mut answer, mut request) = server.accept_bi().await.unwrap();
    assert_eq!(request.read_u8().await.unwrap(), 2);
    answer.write_all(&[3]).await.unwrap();
    answer.shutdown().await.unwrap();
    assert_eq!(second_recv.read_u8().await.unwrap(), 3);
    assert_eq!(second_recv.read(&mut [0]).await.unwrap(), 0);
}
