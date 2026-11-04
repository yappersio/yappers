//! A path outage followed by the native network-change signal, never a relay-settings edit.
use super::{FaultRecord, Faults, plan::MainFault};
use crate::now_ms;
use serde_json::{Value, json};
use std::{collections::BTreeSet, sync::Arc, time::Duration};
use tokio::time::Instant;

struct NetworkPath {
    subject: String,
    account: String,
    receiver: String,
    peer: String,
    endpoint: String,
    peer_endpoint: String,
    siblings: BTreeSet<String>,
    mailboxes: BTreeSet<String>,
}
struct PendingMessage {
    receiver: String,
    author: String,
    nonce: String,
}

impl Faults {
    pub(super) async fn network_change(self: &Arc<Self>, fault: &MainFault) -> FaultRecord {
        let mut record = FaultRecord::new(
            "network_change",
            fault.devices.clone(),
            fault.accounts.clone(),
        );
        let (Some(device), Some(account)) = (fault.devices.first(), fault.accounts.first()) else {
            record.not_exercised("the plan named no device");
            return record;
        };
        let path = match self.network_path(device, account).await {
            Ok(path) => path,
            Err(error) => {
                record.not_exercised(error);
                return record;
            }
        };
        let pid = self.fleet.slot(device).map_or(0, |slot| slot.pid());
        let peer_pid = self.fleet.slot(&path.receiver).map_or(0, |slot| slot.pid());
        let result = self.recover_network_path(&path, &mut record).await;
        for actor in [&path.subject, &path.receiver] {
            let healed = self.switches(actor, json!({"deny":[]})).await;
            record.check(
                "fault_released",
                healed.is_ok(),
                format!("{actor}: {healed:?}"),
            );
        }
        record.check("queued_messages_recovered", result.is_ok(), result.err().unwrap_or_else(||
            "both directions arrived on the isolated devices without another send or restart".to_owned()));
        record.check(
            "same_process",
            self.fleet
                .slot(device)
                .is_some_and(|slot| slot.pid() == pid)
                && self
                    .fleet
                    .slot(&path.receiver)
                    .is_some_and(|slot| slot.pid() == peer_pid),
            format!("subject/peer remained processes {pid}/{peer_pid}"),
        );
        let after = self.endpoint_id(device).await;
        record.check(
            "endpoint_id_kept",
            after.as_ref() == Ok(&path.endpoint),
            format!("{} before, {after:?} after", path.endpoint),
        );
        record
    }

    async fn network_path(&self, subject: &str, account: &str) -> Result<NetworkPath, String> {
        let (peer, receiver) = self
            .main_friends(account)
            .into_iter()
            .find_map(|peer| self.online_device(&peer).map(|device| (peer, device)))
            .ok_or("no live friend for bidirectional recovery")?;
        let endpoint = self.endpoint_id(subject).await?;
        let peer_endpoint = self.endpoint_id(&receiver).await?;
        let mut siblings = BTreeSet::new();
        let mut mailboxes = BTreeSet::new();
        for device in [subject, receiver.as_str()] {
            let snapshot = self
                .call(device, "snapshot", json!({}))
                .await
                .map_err(|e| e.code())?
                .result;
            let devices = snapshot["account"]["devices"]["items"]
                .as_array()
                .ok_or("device list missing")?;
            siblings.extend(
                devices
                    .iter()
                    .filter_map(|entry| entry["irohEndpointId"].as_str())
                    .map(str::to_owned),
            );
            let catalog = self
                .call(device, "mailbox_catalog", json!({}))
                .await
                .map_err(|e| e.code())?
                .result;
            let endpoints = catalog["stores"]
                .as_array()
                .ok_or("mailbox catalog missing")?
                .iter()
                .flat_map(|store| store["endpoints"].as_array().into_iter().flatten())
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect::<Vec<_>>();
            if endpoints.is_empty() {
                return Err("mailbox exclusion cannot be established".to_owned());
            }
            mailboxes.extend(endpoints);
        }
        siblings.remove(&endpoint);
        siblings.remove(&peer_endpoint);
        Ok(NetworkPath {
            subject: subject.to_owned(),
            account: account.to_owned(),
            receiver,
            peer,
            endpoint,
            peer_endpoint,
            siblings,
            mailboxes,
        })
    }

    async fn cut_network_path(
        &self,
        path: &NetworkPath,
        record: &mut FaultRecord,
    ) -> Result<Vec<PendingMessage>, String> {
        let before = refusals(&[
            self.counters(&path.subject).await,
            self.counters(&path.receiver).await,
        ])?;
        let mut deny = path
            .mailboxes
            .union(&path.siblings)
            .cloned()
            .collect::<BTreeSet<_>>();
        deny.extend([path.endpoint.clone(), path.peer_endpoint.clone()]);
        for (device, own) in [
            (&path.subject, &path.endpoint),
            (&path.receiver, &path.peer_endpoint),
        ] {
            let deny = deny
                .iter()
                .filter(|endpoint| *endpoint != own)
                .collect::<Vec<_>>();
            self.switches(device, json!({"deny":deny}))
                .await
                .map_err(|e| e.code())?;
        }
        record.data.insert("cutAt".to_owned(), json!(now_ms()));
        let messages = self.queue_network_messages(path, record).await?;
        let after = refusals(&[
            self.counters(&path.subject).await,
            self.counters(&path.receiver).await,
        ])?;
        record.check(
            "path_outage_exercised",
            after > before,
            format!("refusals {before} before, {after} after"),
        );
        if after <= before {
            return Err("no dial was refused during the outage".to_owned());
        }
        for message in &messages {
            let found = self
                .call(
                    &message.receiver,
                    "dm_find",
                    json!({"peer":message.author,"nonce":message.nonce}),
                )
                .await;
            if !matches!(found, Err(ref error) if error.code() == "nonce_not_found") {
                return Err(format!(
                    "the cut did not isolate {}: {found:?}",
                    message.nonce
                ));
            }
        }
        record.check(
            "outage_messages_isolated",
            true,
            format!(
                "{} queued messages remained absent while both paths were cut",
                messages.len()
            ),
        );
        Ok(messages)
    }

    async fn recover_network_path(
        &self,
        path: &NetworkPath,
        record: &mut FaultRecord,
    ) -> Result<(), String> {
        let messages = self.cut_network_path(path, record).await?;
        // Other devices and mailboxes remain excluded until receipt on these exact devices.
        let deny = path.mailboxes.union(&path.siblings).collect::<Vec<_>>();
        for device in [&path.subject, &path.receiver] {
            self.switches(device, json!({"deny":deny}))
                .await
                .map_err(|e| e.code())?;
        }
        let notified = self
            .call(&path.subject, "fault_network_change", json!({}))
            .await
            .map_err(|e| e.code())?
            .result;
        record.check(
            "native_network_change",
            notified["notified"] == true,
            notified.to_string(),
        );
        if notified["notified"] != true {
            return Err("the native owner did not notify its endpoint".to_owned());
        }
        record.data.insert("restoredAt".to_owned(), json!(now_ms()));
        self.wait_network_messages(&messages).await?;
        let info = self
            .call(&path.subject, "info", json!({}))
            .await
            .map_err(|e| e.code())?
            .result;
        record.check(
            "runtime_ready",
            info["network"] == "ready",
            info["network"].to_string(),
        );
        if info["network"] != "ready" {
            return Err(format!(
                "the recovered owner is not ready: {}",
                info["network"]
            ));
        }
        Ok(())
    }

    async fn queue_network_messages(
        &self,
        path: &NetworkPath,
        record: &mut FaultRecord,
    ) -> Result<Vec<PendingMessage>, String> {
        let mut messages = Vec::new();
        for index in 0..self.config.faults.network_change.writes {
            let (device, from, to, receiver) = if index % 2 == 0 {
                (&path.subject, &path.account, &path.peer, &path.receiver)
            } else {
                (&path.receiver, &path.peer, &path.account, &path.subject)
            };
            let nonce = self
                .main_dm(
                    &format!("fault/network_change/outage/{index}"),
                    device,
                    from,
                    to,
                    "queued during the path outage",
                )
                .await;
            record.items.push(nonce.clone());
            let queued = super::ledger::lock(&self.ledger)
                .items
                .get(&nonce)
                .is_some_and(|item| item.outcome == "ok");
            if !queued {
                return Err(format!("{nonce} could not be queued offline"));
            }
            messages.push(PendingMessage {
                receiver: receiver.clone(),
                author: self.main_account_id(from).ok_or("author missing")?,
                nonce,
            });
        }
        if !messages
            .iter()
            .any(|message| message.receiver == path.subject)
            || !messages
                .iter()
                .any(|message| message.receiver == path.receiver)
        {
            return Err("both outage directions must be exercised".to_owned());
        }
        Ok(messages)
    }

    async fn wait_network_messages(&self, messages: &[PendingMessage]) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(90);
        for message in messages {
            loop {
                let found = self
                    .call(
                        &message.receiver,
                        "dm_find",
                        json!({"peer":message.author,"nonce":message.nonce}),
                    )
                    .await;
                if found.is_ok() {
                    break;
                }
                if Instant::now() >= deadline {
                    return Err(format!("{} did not recover: {found:?}", message.nonce));
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
        Ok(())
    }

    async fn endpoint_id(&self, device: &str) -> Result<String, String> {
        self.call(device, "fault_endpoint_id", json!({}))
            .await
            .map_err(|e| e.code())?
            .result["endpointId"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| "endpoint missing".to_owned())
    }
}

fn refusals(counters: &[Value]) -> Result<u64, String> {
    counters
        .iter()
        .try_fold(0, |total, counters| {
            Some(total + counters["refusedDials"].as_u64()? + counters["refusedAccepts"].as_u64()?)
        })
        .ok_or_else(|| "refusal counters missing".to_owned())
}
