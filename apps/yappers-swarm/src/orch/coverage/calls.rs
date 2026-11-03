use super::{call, pair, poll};
use crate::orch::exec::Exec;
use serde_json::json;

pub(super) async fn calls(exec: &Exec) -> Result<(), String> {
    let (a, b, aid, bid) = pair(exec)?;
    let small = exec.config.activity.duration_s <= 150;
    for video in [false, true].into_iter().take(if small { 1 } else { 2 }) {
        for accept in [true, false].into_iter().take(if small { 1 } else { 2 }) {
            let input = json!({"peer":bid,"video":video});
            let start = call(exec, &a.devices[0], "call_start", input).await?;
            let id = start["initiation"]["callId"].clone();
            if !id.is_string() {
                return Err("call initiation missing".into());
            }
            poll(exec, &b.devices[0], "call_state", json!({}), |v| {
                v["call"]["callId"] == id
                    && v["call"]["phase"] == "ringing"
                    && v["call"]["video"] == video
            })
            .await?;
            call(
                exec,
                &b.devices[0],
                if accept {
                    "call_accept"
                } else {
                    "call_decline"
                },
                json!({"callId":id,"video":video}),
            )
            .await?;
            if accept {
                for d in [&a.devices[0], &b.devices[0]] {
                    poll(exec, d, "call_state", json!({}), |v| {
                        v["call"]["callId"] == id && v["call"]["phase"] == "in_call"
                    })
                    .await?;
                }
                for sibling in b.devices.iter().skip(1) {
                    poll(exec, sibling, "call_state", json!({}), |v| {
                        v["call"].is_null()
                    })
                    .await?;
                }
                // A second initiation on the busy device must not replace the active call.
                if call(
                    exec,
                    &b.devices[0],
                    "call_start",
                    json!({"peer":aid,"video":video}),
                )
                .await
                .is_ok()
                {
                    return Err("busy device accepted another initiation".into());
                }
                if call(exec, &b.devices[0], "call_state", json!({})).await?["call"]["callId"] != id
                {
                    return Err("busy initiation replaced call".into());
                }
                if !small {
                    // Busy is per device. The paired recipient has an idle
                    // sibling that can legitimately ring; target the active
                    // single-device caller instead.
                    let third = exec
                        .plan
                        .accounts
                        .get(2)
                        .ok_or("third call account missing")?;
                    let input = json!({"peer":aid,"video":video});
                    let attempt = call(exec, &third.devices[0], "call_start", input).await?;
                    let busy_id = attempt["initiation"]["callId"].clone();
                    if !busy_id.is_string() {
                        return Err("busy call initiation missing".into());
                    }
                    let input = json!({"peer":aid});
                    poll(exec, &third.devices[0], "call_log", input, |v| {
                        v["entries"].as_array().is_some_and(|r| {
                            r.iter()
                                .any(|r| r["callId"] == busy_id && r["outcome"] == "busy")
                        })
                    })
                    .await?;
                    if call(exec, &b.devices[0], "call_state", json!({})).await?["call"]["callId"]
                        != id
                    {
                        return Err("remote busy probe replaced call".into());
                    }
                }
                call(exec, &a.devices[0], "call_hang_up", json!({"callId":id})).await?;
            }
            for d in a.devices.iter().chain(&b.devices) {
                poll(exec, d, "call_state", json!({}), |v| v["call"].is_null()).await?;
            }
            let outcome = if accept { "completed" } else { "declined" };
            poll(exec, &a.devices[0], "call_log", json!({"peer":bid}), |v| {
                v["entries"].as_array().is_some_and(|rows| {
                    rows.iter()
                        .any(|r| r["callId"] == id && r["outcome"] == outcome)
                })
            })
            .await?;
        }
    }
    if small {
        return Ok(());
    }
    // A declined episode remains quiet for 45s even after a short empty gap.
    // Separate groups exercise fresh audio/video episodes without bypassing it.
    for video in [false, true] {
        let input = json!({"name":"coverage call","members":[bid]});
        let created = call(exec, &a.devices[0], "group_create", input).await?;
        let group = created["group"]["groupId"].clone();
        let input = json!({"linkText":created["invitations"][0]["linkText"],
            "spaceId":group,
            "joinHistory":"all"});
        call(exec, &b.devices[0], "redeem_invite", input).await?;
        let input = json!({"groupId":group});
        poll(exec, &b.devices[0], "group_info", input, |v| {
            v["memberCount"] == 2 && v["syncing"] == false
        })
        .await?;
        let input = json!({"groupId":group,"video":video});
        call(exec, &a.devices[0], "group_call_join", input).await?;
        let input = json!({"groupId":group});
        poll(exec, &b.devices[0], "group_call", input, |v| {
            v["ringing"] == true && v["video"] == video
        })
        .await?;
        let input = json!({"groupId":group});
        call(exec, &b.devices[0], "group_call_decline", input).await?;
        let input = json!({"groupId":group});
        poll(exec, &b.devices[0], "group_call", input, |v| {
            v["ringing"] == false
        })
        .await?;
        let input = json!({"groupId":group,"video":video});
        call(exec, &b.devices[0], "group_call_join", input).await?;
        for d in [&a.devices[0], &b.devices[0]] {
            poll(exec, d, "group_call", json!({"groupId":group}), |v| {
                v["participants"].as_array().is_some_and(|p| {
                    p.len() == 2 && p.contains(&json!(aid)) && p.contains(&json!(bid))
                })
            })
            .await?;
        }
        call(exec, &b.devices[0], "voice_leave", json!({})).await?;
        call(exec, &a.devices[0], "voice_leave", json!({})).await?;
        let input = json!({"groupId":group});
        poll(exec, &b.devices[0], "group_call", input, |v| {
            v["participants"].as_array().is_some_and(Vec::is_empty) && v["ringing"] == false
        })
        .await?;
    }
    Ok(())
}
