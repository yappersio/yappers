//! `--coverage remote-control` (rank 68): remote control's grant state machine with the fake
//! injector. One bot asks to control its own fake monitor share, is granted, sends one input batch,
//! sees it injected, revokes, and sees the held key released. Compiled for the next run; not run
//! in this slice.

use serde_json::json;

use super::{Exec, call};

pub async fn run(exec: &Exec) -> Result<(), String> {
    let device = &exec
        .plan
        .accounts
        .first()
        .ok_or("rank 68 needs an account")?
        .devices[0];
    let result = call(exec, device, "coverage_remote_control", json!({})).await?;
    let pass = result["requested"] == true
        && result["granted"] == true
        && result["injected"] == 2
        && result["released"] == true
        && result["revoked"] == true;
    if pass {
        Ok(())
    } else {
        Err(format!("remote control probe: {result}"))
    }
}
