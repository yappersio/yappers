//! Isolated recovery tests lose durable peer evidence after a valid staged decision.
use hub_core::ids::AccountId;
use redb::ReadableTable;

/// Removes this pair's closure/frontier while retaining its staged signed evidence and conservative charges.
pub fn lose_peer_governance(
    store: &crate::Store,
    local: AccountId,
    peer: AccountId,
) -> crate::StoreResult<()> {
    let prefix = [local.as_bytes().as_slice(), peer.as_bytes()].concat();
    let write = crate::durable_write(&store.database())?;
    for definition in [
        crate::schema::PEER_GOVERNANCE_EVIDENCE,
        crate::schema::PEER_GOVERNANCE_FRONTIER,
    ] {
        let table = write.open_table(definition)?;
        let keys = table
            .range(prefix.as_slice()..)?
            .take(hub_core::peer_governance::MAX_PEER_GOVERNANCE_RECORDS + 1)
            .map(|entry| entry.map(|(key, _)| key.value().to_vec()))
            .collect::<Result<Vec<_>, _>>()?;
        drop(table);
        for key in keys.into_iter().take_while(|key| key.starts_with(&prefix)) {
            write.open_table(definition)?.remove(key.as_slice())?;
        }
    }
    write.commit()?;
    Ok(())
}
