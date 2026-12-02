//! Run-owned mailbox processes for destructive coverage faults; never operator stores.
use super::*;
use std::num::NonZeroU16;

pub struct Stores {
    root: PathBuf,
    mode: EndpointMode,
    services: Vec<Option<HostedService>>,
    ports: Vec<NonZeroU16>,
    pub catalog: PathBuf,
    pub sources: Vec<serde_json::Value>,
    pub env: Vec<(String, String)>,
}
impl Stores {
    /// Restricts a run-owned local service before a switch; never touches operator services.
    pub async fn allow_only(
        &mut self,
        index: usize,
        account: hub_core::ids::AccountId,
    ) -> Result<(), String> {
        if self.mode != EndpointMode::LocalOnly {
            return Err("private switch coverage is local only".into());
        }
        self.down(index).await?;
        let identity = Arc::new(
            HostIdentity::open(
                &self.root.join(index.to_string()),
                StoreId::from_bytes([0x61 + index as u8; 16]),
            )
            .map_err(|e| e.to_string())?,
        );
        let service = HostedService::start(
            identity,
            ServeOptions {
                mode: self.mode,
                bind_port: Some(self.ports[index]),
                allowed_accounts: std::collections::BTreeSet::from([account]),
                ..ServeOptions::default()
            },
        )
        .await
        .map_err(|e| e.to_string())?;
        self.services[index] = Some(service);
        Ok(())
    }
    pub async fn start(root: PathBuf, count: usize, mode: EndpointMode) -> Result<Self, String> {
        std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        let mut services = Vec::new();
        let mut ports = Vec::new();
        let mut sources = Vec::new();
        let mut addresses = Vec::<EndpointHint>::new();
        for index in 0..count {
            let (service, path) = super::start_named(
                &root.join(index.to_string()),
                mode,
                RelayChoice::Default,
                0x61 + index as u8,
                None,
                None,
            )
            .await?;
            let address = service.endpoint_addr();
            ports.push(
                NonZeroU16::new(
                    address
                        .ip_addrs()
                        .next()
                        .ok_or("missing local bind")?
                        .port(),
                )
                .ok_or("zero bind port")?,
            );
            if mode == EndpointMode::LocalOnly {
                addresses.extend(
                    serde_json::from_str::<Vec<EndpointHint>>(&super::hints(&service)?)
                        .map_err(|e| e.to_string())?,
                );
            }
            let values = super::catalog_values(&path)?;
            sources.extend(values);
            services.push(Some(service));
        }
        let catalog = root.join("catalog.json");
        // The third store is available for an explicit switch, not initial signup.
        std::fs::write(
            &catalog,
            serde_json::to_vec(&serde_json::json!({ "version": 1, "value": &sources[..2] }))
                .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        let env = vec![
            (
                "HUB_MAILBOX_CATALOG".into(),
                catalog.to_string_lossy().into_owned(),
            ),
            (
                HINTS_ENV.into(),
                serde_json::to_string(&addresses).map_err(|e| e.to_string())?,
            ),
        ];
        Ok(Self {
            root,
            mode,
            services,
            ports,
            sources,
            catalog,
            env,
        })
    }
    pub async fn down(&mut self, index: usize) -> Result<(), String> {
        if let Some(service) = self.services[index].take() {
            service.shutdown().await.map_err(|e| e.to_string())?;
        }
        Ok(())
    }
    pub async fn up(&mut self, index: usize) -> Result<(), String> {
        if self.services[index].is_none() {
            let (service, _) = super::start_named(
                &self.root.join(index.to_string()),
                self.mode,
                RelayChoice::Default,
                0x61 + index as u8,
                None,
                Some(self.ports[index]),
            )
            .await?;
            self.services[index] = Some(service);
        }
        Ok(())
    }
    /// Resident copy identities of one run-owned store. Both the store and its
    /// caller are run-owned; no operator mailbox is ever inspected.
    pub fn copies(&self, index: usize) -> Result<Vec<serde_json::Value>, String> {
        let service = self
            .services
            .get(index)
            .and_then(Option::as_ref)
            .ok_or("store stopped")?;
        let rows = service
            .service()
            .swarm_copies()
            .map_err(|e| e.to_string())?;
        Ok(rows
            .into_iter()
            .map(|(copy, grant, allocation, resident)| {
                serde_json::json!({
                    "copyId": crate::hex(&copy),
                    "grantId": crate::hex(&grant),
                    "allocationId": crate::hex(&allocation),
                    "resident": resident,
                })
            })
            .collect())
    }
    /// Committed content-free counters of one run-owned store.
    pub fn statistics(&self, index: usize) -> Result<serde_json::Value, String> {
        let service = self
            .services
            .get(index)
            .and_then(Option::as_ref)
            .ok_or("store stopped")?;
        let stats = service.service().statistics().map_err(|e| e.to_string())?;
        Ok(serde_json::json!({
            "residentItems": stats.store.resident_items,
            "residentBytes": stats.store.resident_bytes,
            "retainedIdentities": stats.store.retained_identities,
            "terminalBytes": stats.store.terminal_bytes,
            "recordBytes": stats.store.record_bytes,
            "controlBytes": stats.store.control_bytes,
            "allocations": stats.store.allocations,
        }))
    }
    pub fn fail_next_write(
        &self,
        index: usize,
    ) -> Result<std::sync::Arc<std::sync::atomic::AtomicU64>, String> {
        self.services[index]
            .as_ref()
            .ok_or("store stopped")?
            .service()
            .swarm_fail_next_write()
            .map_err(|e| e.to_string())
    }
    pub async fn shutdown(&mut self) -> Result<(), String> {
        for index in 0..self.services.len() {
            self.down(index).await?;
        }
        Ok(())
    }
}
