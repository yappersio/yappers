//! The only module that reads raw Automerge change operations (`automerge::legacy`).

use automerge::legacy::{Key, ObjectId, OpType};

/// One operation of a change, with every fact the document validators check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RootOperation {
    /// Whether the operation targets the document root (`obj == ObjectId::Root`).
    pub at_root: bool,
    /// The map key, or `None` for a sequence position (`Key::Seq`).
    pub key: Option<String>,
    /// The operation's `insert` flag.
    pub insert: bool,
    /// Whether the operation names predecessors (`!pred.is_empty()`): it overwrites a value.
    pub overwrites: bool,
    /// What the operation does.
    pub action: RootAction,
}

/// The action of a [`RootOperation`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RootAction {
    /// `OpType::Put(ScalarValue::Bytes(_))`.
    PutBytes(Vec<u8>),
    /// `OpType::Put` of any other value.
    PutOther,
    /// `OpType::Delete`.
    Delete,
    /// Any other action.
    Other,
}

/// The operations of `change`, in order.
pub fn operations(change: &automerge::Change) -> Vec<RootOperation> {
    change
        .decode()
        .operations
        .into_iter()
        .map(|operation| RootOperation {
            at_root: operation.obj == ObjectId::Root,
            key: match operation.key {
                Key::Map(key) => Some(key.to_string()),
                Key::Seq(_) => None,
            },
            insert: operation.insert,
            overwrites: !operation.pred.is_empty(),
            action: match operation.action {
                OpType::Put(automerge::ScalarValue::Bytes(bytes)) => RootAction::PutBytes(bytes),
                OpType::Put(_) => RootAction::PutOther,
                OpType::Delete => RootAction::Delete,
                _ => RootAction::Other,
            },
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use automerge::{AutoCommit, ROOT, ScalarValue, transaction::Transactable};

    use super::{RootAction, operations};

    fn only_change(document: &mut AutoCommit) -> automerge::Change {
        let changes = document.get_changes(&[]);
        assert_eq!(changes.len(), 1);
        changes.into_iter().next().unwrap()
    }

    #[test]
    fn put_bytes_is_reported_with_its_bytes() {
        let mut document = AutoCommit::new();
        document
            .put(ROOT, "bytes", ScalarValue::Bytes(vec![1, 2, 3]))
            .unwrap();
        let change = only_change(&mut document);
        let operations = operations(&change);
        assert_eq!(operations.len(), 1);
        assert_eq!(operations[0].action, RootAction::PutBytes(vec![1, 2, 3]));
        assert!(operations[0].at_root);
        assert_eq!(operations[0].key.as_deref(), Some("bytes"));
    }

    #[test]
    fn put_other_is_reported_for_a_non_bytes_value() {
        let mut document = AutoCommit::new();
        document.put(ROOT, "text", "hello").unwrap();
        let change = only_change(&mut document);
        assert_eq!(operations(&change)[0].action, RootAction::PutOther);
    }

    #[test]
    fn delete_is_reported() {
        let mut document = AutoCommit::new();
        document
            .put(ROOT, "key", ScalarValue::Bytes(vec![1]))
            .unwrap();
        document.delete(ROOT, "key").unwrap();
        let operations = operations(&only_change(&mut document));
        assert_eq!(operations[1].action, RootAction::Delete);
    }

    #[test]
    fn other_actions_are_reported() {
        let mut document = AutoCommit::new();
        document
            .put_object(ROOT, "nested", automerge::ObjType::Map)
            .unwrap();
        let change = only_change(&mut document);
        assert_eq!(operations(&change)[0].action, RootAction::Other);
    }

    #[test]
    fn insert_is_reported() {
        let mut document = AutoCommit::new();
        let list = document
            .put_object(ROOT, "list", automerge::ObjType::List)
            .unwrap();
        document
            .insert(&list, 0, ScalarValue::Bytes(vec![9]))
            .unwrap();
        let change = only_change(&mut document);
        let operations = operations(&change);
        assert_eq!(operations.len(), 2);
        assert_eq!(operations[1].key, None);
        assert!(operations[1].insert);
        assert_eq!(operations[1].action, RootAction::PutBytes(vec![9]));
    }

    #[test]
    fn overwrites_is_reported_for_the_second_put() {
        let mut document = AutoCommit::new();
        document
            .put(ROOT, "key", ScalarValue::Bytes(vec![1]))
            .unwrap();
        document
            .put(ROOT, "key", ScalarValue::Bytes(vec![2]))
            .unwrap();
        let operations = operations(&only_change(&mut document));
        let operation = &operations[1];
        assert!(operation.overwrites);
        assert!(!operation.insert);
        assert_eq!(operation.key.as_deref(), Some("key"));
    }

    #[test]
    fn a_non_root_target_is_reported() {
        let mut document = AutoCommit::new();
        let nested = document
            .put_object(ROOT, "nested", automerge::ObjType::Map)
            .unwrap();
        document
            .put(&nested, "key", ScalarValue::Bytes(vec![1]))
            .unwrap();
        let operations = operations(&only_change(&mut document));
        let operation = &operations[1];
        assert!(!operation.at_root);
        assert_eq!(operation.key.as_deref(), Some("key"));
    }

    #[test]
    fn a_sequence_key_is_reported_as_none() {
        let mut document = AutoCommit::new();
        let list = document
            .put_object(ROOT, "list", automerge::ObjType::List)
            .unwrap();
        document
            .insert(&list, 0, ScalarValue::Bytes(vec![1]))
            .unwrap();
        let operations = operations(&only_change(&mut document));
        assert_eq!(operations[1].key, None);
    }
}
