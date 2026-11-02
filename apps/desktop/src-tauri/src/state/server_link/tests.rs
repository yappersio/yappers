//! Current links bind explicit pins; endpoint-only configuration cannot install mailbox trust.
use super::*;
use crate::state::mailbox_settings::catalog_tests::source;
const RELAY: &str = "https://relay.example.org/";
fn json() -> serde_json::Value {
    serde_json::json!({"v":1,"relays":[RELAY],"mailbox":source(51),"pkarr":"https://relay.example.org/pkarr"})
}
fn link(value: &serde_json::Value) -> String {
    format!(
        "{SERVER_LINK_PREFIX}{}",
        BASE64URL_NOPAD.encode(&serde_json::to_vec(value).unwrap())
    )
}
#[test]
fn current_link_retains_pin_and_exact_signed_bytes() {
    let value = json();
    let decoded = ServerLink::decode(&link(&value)).unwrap();
    assert_eq!(decoded.mailbox, source(51));
    assert_eq!(decoded.relays.urls().first().unwrap().as_str(), RELAY);
    let response = serde_json::to_value(ServerLinkResponse::from(decoded)).unwrap();
    assert_eq!(response["mailbox"], value["mailbox"]);
}
#[test]
fn invalid_or_self_supplied_authority_and_endpoint_only_routes_are_refused() {
    let mut changed = json();
    changed["mailbox"]["serviceKey"] = serde_json::to_value(source(52).service_key).unwrap();
    assert_eq!(
        ServerLink::decode(&link(&changed)),
        Err(ServerLinkError::Mailbox)
    );
    changed["mailbox"] = serde_json::json!({"endpoint_id":"00","relay_urls":[RELAY]});
    assert_eq!(
        ServerLink::decode(&link(&changed)),
        Err(ServerLinkError::Malformed)
    );
    let mut extra = json();
    extra["unexpected"] = true.into();
    assert_eq!(
        ServerLink::decode(&link(&extra)),
        Err(ServerLinkError::Malformed)
    );
    let mut future = json();
    future["v"] = 2.into();
    future["future"] = true.into();
    assert_eq!(
        ServerLink::decode(&link(&future)),
        Err(ServerLinkError::Version)
    );
}
#[test]
fn bounded_links_and_https_policy_stay_enforced() {
    assert_eq!(
        ServerLink::decode(&"x".repeat(MAX_SERVER_LINK_BYTES + 1)),
        Err(ServerLinkError::TooLong)
    );
    for text in [
        "",
        "yappers-server:",
        "Yappers-Server:e30",
        "yappers-server:e30=",
    ] {
        assert_eq!(ServerLink::decode(text), Err(ServerLinkError::Malformed));
    }
    for target in ["relays", "pkarr"] {
        let mut value = json();
        value[target] = if target == "relays" {
            serde_json::json!(["http://remote.example.org/"])
        } else {
            "http://remote.example.org/pkarr".into()
        };
        assert!(ServerLink::decode(&link(&value)).is_err());
    }
}
#[tokio::test]
async fn link_installs_both_choices_and_default_removes_custom_trust() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    state.relay_settings.stub_probes(&[]);
    state.apply_server_link(&link(&json())).await.unwrap();
    assert!(
        state
            .app
            .mailbox_catalog()
            .unwrap()
            .pin(source(51).store_id)
            .is_some()
    );
    assert!(matches!(
        state.relay_settings.choice(),
        RelayChoice::Custom(_)
    ));
    state.use_default_server().await.unwrap();
    assert_eq!(state.app.mailbox_catalog().unwrap().stores().count(), 0);
    assert_eq!(state.relay_settings.choice(), RelayChoice::Default);
}
#[tokio::test]
async fn relay_refusal_and_failed_catalog_save_preserve_choices() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    state.relay_settings.stub_probes(&[RELAY]);
    assert!(matches!(
        state.apply_server_link(&link(&json())).await,
        Err(DesktopStateError::ServerLinkRelayUnreachable { index: 0 })
    ));
    assert!(!directory.path().join("mailbox-settings.json").exists());
    state.relay_settings.stub_probes(&[]);
    std::fs::create_dir(directory.path().join("mailbox-settings.json")).unwrap();
    assert!(matches!(
        state.apply_server_link(&link(&json())).await,
        Err(DesktopStateError::MailboxSettingsUnavailable)
    ));
    assert_eq!(state.relay_settings.choice(), RelayChoice::Default);
    assert_eq!(state.app.mailbox_catalog().unwrap().stores().count(), 0);
}
