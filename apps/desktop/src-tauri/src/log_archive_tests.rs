use super::*;
use std::io::{Cursor, Read};

fn input() -> LogExportInput {
    serde_json::from_str(r#"{"look":"sky-dark","locale":"tr"}"#).unwrap()
}

#[test]
fn archive_content_scan_removes_messages_keys_and_tokens_from_every_log() {
    let fixture = concat!(
        "WARN hub_app: reconnecting attempt=2\n",
        "INFO hub_app: message=meet me at the secret cafe tomorrow\n",
        "INFO hub_app: body=\"a private message in quotes\"\n",
        "INFO hub_app: message_text=\"first private line\nsecond private line\"\n",
        "WARN hub_app: token=\"multiline-token-start\nmultiline-token-end\"\n",
        "WARN hub_app: token=short-test-token key=short-test-key password=private-pass\n",
        "WARN hub_app: Authorization: Bearer secret-bearer-value\n",
        "WARN hub_app: secret_key=0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\n",
        "WARN hub_app: https://tester:private-userinfo@example.org/\n",
        "WARN hub_app: yappers://join/private-invite\n",
    );
    let logs =
        ["app.2.log", "app.1.log", "app.log"].map(|name| (name.to_owned(), fixture.to_owned()));
    let mut bytes = Cursor::new(Vec::new());
    write_archive(&mut bytes, &input(), &logs, None).unwrap();
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes.into_inner())).unwrap();
    assert_eq!(zip.len(), 4);
    for index in 0..zip.len() {
        let mut file = zip.by_index(index).unwrap();
        let name = file.name().unwrap().into_owned();
        assert!(["about.txt", "app.log", "app.1.log", "app.2.log"].contains(&name.as_str()));
        let mut text = String::new();
        file.read_to_string(&mut text).unwrap();
        for forbidden in [
            "meet me at the secret cafe tomorrow",
            "a private message in quotes",
            "secret cafe",
            "private message",
            "private line",
            "short-test-token",
            "short-test-key",
            "private-pass",
            "secret-bearer-value",
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            "private-userinfo",
            "private-invite",
            "first private line",
            "second private line",
            "multiline-token-start",
            "multiline-token-end",
        ] {
            assert!(!text.contains(forbidden), "{name} leaked {forbidden}");
        }
        if name == "about.txt" {
            assert_eq!(text.lines().count(), 5);
            assert!(text.contains(concat!("App version: ", env!("CARGO_PKG_VERSION"))));
            assert!(text.contains(env!("HUB_DESKTOP_BUILD_SOURCE_SHA")));
            assert!(text.contains(&format!("OS: {}", std::env::consts::OS)));
            assert!(text.contains("Look: sky-dark\nLocale: tr\n"));
        } else {
            assert!(text.contains("reconnecting attempt=2"));
            assert!(text.contains("[redacted]"));
        }
    }
}

#[test]
fn export_metadata_rejects_free_text_and_unknown_fields() {
    for json in [
        r#"{"look":"private message","locale":"en"}"#,
        r#"{"look":"sky-light","locale":"token=secret"}"#,
        r#"{"look":"sky-light","locale":"en","token":"secret"}"#,
    ] {
        assert!(serde_json::from_str::<LogExportInput>(json).is_err());
    }
}

#[test]
fn a_diagnostics_report_rides_in_its_own_redacted_file() {
    let logs = [("app.log".to_owned(), "INFO hub_app: ready\n".to_owned())];
    let report = "Diagnostics\n  relay token=short-test-token\n";
    let mut bytes = Cursor::new(Vec::new());
    write_archive(&mut bytes, &input(), &logs, Some(report)).unwrap();
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes.into_inner())).unwrap();
    assert_eq!(zip.len(), 3);
    let mut text = String::new();
    zip.by_name("diagnostics.txt")
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    assert!(text.starts_with("Diagnostics\n"));
    assert!(!text.contains("short-test-token"));
    assert!(zip.by_name("app.log").is_ok());
}
