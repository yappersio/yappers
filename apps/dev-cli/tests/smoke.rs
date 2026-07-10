use std::process::Command;

#[test]
fn baseline_command_reports_phase_zero() {
    let output = Command::new(env!("CARGO_BIN_EXE_dev-cli"))
        .arg("baseline")
        .output()
        .expect("dev-cli must run");

    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("stdout must be UTF-8");
    assert!(stdout.contains("baseline_phase=0"));
    assert!(stdout.contains("backend_implemented=false"));
}

#[test]
fn alpns_command_lists_mailbox_protocol() {
    let output = Command::new(env!("CARGO_BIN_EXE_dev-cli"))
        .arg("alpns")
        .output()
        .expect("dev-cli must run");

    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("stdout must be UTF-8");
    assert!(stdout.contains("mailbox /hub/mailbox/1"));
}
