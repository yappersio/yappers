//! Coverage 51: friend safety words. Two friends see the same two rows with
//! opposite labels, a third account's rows differ, and marking the pair
//! verified stays on the device that did it.

use super::call;
use crate::orch::exec::Exec;
use serde_json::{Value, json};

fn words(value: &Value, key: &str) -> Result<Vec<String>, String> {
    let words: Vec<String> = value[key]
        .as_array()
        .ok_or_else(|| format!("{key} missing"))?
        .iter()
        .map(|word| {
            word.as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("{key} is not text"))
        })
        .collect::<Result<_, _>>()?;
    if words.len() != 6 {
        return Err(format!("{key} has {} words, not 6", words.len()));
    }
    Ok(words)
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let a = &exec.plan.accounts[0];
    let b = &exec.plan.accounts[1];
    let c = &exec.plan.accounts[2];
    let aid = exec.real_account(&a.id).ok_or("A not ready")?;
    let bid = exec.real_account(&b.id).ok_or("B not ready")?;

    let a_view = call(
        exec,
        &a.devices[0],
        "friend_safety_words",
        json!({"peer":bid}),
    )
    .await?;
    let b_view = call(
        exec,
        &b.devices[0],
        "friend_safety_words",
        json!({"peer":aid}),
    )
    .await?;
    if words(&a_view, "ownWords")? != words(&b_view, "peerWords")? {
        return Err(format!(
            "A's own row is not B's view of A: A {a_view}, B {b_view}"
        ));
    }
    if words(&a_view, "peerWords")? != words(&b_view, "ownWords")? {
        return Err(format!(
            "B's own row is not A's view of B: A {a_view}, B {b_view}"
        ));
    }

    let c_of_a = call(
        exec,
        &c.devices[0],
        "friend_safety_words",
        json!({"peer":aid}),
    )
    .await?;
    if words(&c_of_a, "ownWords")? == words(&a_view, "ownWords")? {
        return Err("the third account's own row equals A's".into());
    }
    if words(&c_of_a, "peerWords")? != words(&a_view, "ownWords")? {
        return Err("C's view of A differs from A's own row".into());
    }

    let verified = call(
        exec,
        &a.devices[0],
        "safety_verify",
        json!({"peer":bid,"verified":true}),
    )
    .await?;
    if verified["verified"] != true {
        return Err("A did not keep its local verified mark".into());
    }
    // A delayed cross-device sync must still never show the mark on B.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
    let b_after = loop {
        let view = call(
            exec,
            &b.devices[0],
            "friend_safety_words",
            json!({"peer":aid}),
        )
        .await?;
        if view["verified"] != false {
            return Err("the verified mark synced to the friend".into());
        }
        if tokio::time::Instant::now() >= deadline {
            break view;
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    };

    exec.log.write(&json!({
        "event": "coverage_51_safety_words",
        "aOwn": a_view["ownWords"],
        "aSeesB": a_view["peerWords"],
        "bOwn": b_view["ownWords"],
        "bSeesA": b_view["peerWords"],
        "cOwn": c_of_a["ownWords"],
        "cSeesA": c_of_a["peerWords"],
        "aLocallyVerified": verified["verified"],
        "bSeesVerified": b_after["verified"],
    }));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::words;
    use serde_json::json;

    #[test]
    fn a_row_must_hold_exactly_six_words() {
        let six = json!({"ownWords":["a","b","c","d","e","f"]});
        assert_eq!(words(&six, "ownWords").unwrap().len(), 6);
        let five = json!({"ownWords":["a","b","c","d","e"]});
        assert!(words(&five, "ownWords").is_err());
    }
}
