//! Tree store: the shell's authoritative copy of one app's UI tree
//! plus its version (Step 5).
//!
//! Snapshots replace the tree wholesale. Patches apply atomically:
//! the patch is validated, applied to a clone, and the result is
//! validated again; the stored tree is swapped only when every step
//! succeeds. On any failure the last good tree stays on screen and
//! the caller sends a `ResyncRequest`.
//!
//! Patch application order is deletes, then upserts, then moves.
//! The protocol validator already rejects a patch that touches the
//! same id twice, so the order only matters for parent references:
//! upserts run before moves so a move may target a newly upserted
//! parent, and deletes run first so a move out of a deleted subtree
//! fails instead of resurrecting nodes.
//!
//! Upsert placement rule: an upsert whose id already exists replaces
//! that node in place (same parent, same position, whole subtree
//! replaced). An upsert whose id equals the root id replaces the
//! root. **An upsert with a brand-new id is appended as the last
//! child of the root.** The protocol has no parent field on upserts,
//! so root-append is the defined fallback; an app that wants a new
//! node elsewhere sends an upsert plus a move in the same patch.

use std::fmt;

use mugen_protocol::{
    validate_data_update, validate_patch, validate_snapshot, DataValue, Node, NodeKind, Patch,
    Snapshot, ValidationError,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApplyError {
    /// `patch.base_version` did not equal the stored version.
    VersionGap { current: u64, base: u64 },
    /// The snapshot, patch, or patched result failed protocol
    /// validation.
    Validation(ValidationError),
    /// A delete or move referenced an id that is not in the tree.
    UnknownNode(u64),
    /// A move would parent a node to itself or to its own descendant.
    Cycle(u64),
    /// A move tried to reparent the root.
    RootMove,
    /// A delete tried to remove the root.
    DeleteRoot,
    /// A DataUpdate path could not be applied (bad pointer shape
    /// for the current model, e.g. indexing into a scalar). The
    /// stored data is untouched.
    InvalidDataPath(String),
}

impl fmt::Display for ApplyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ApplyError::VersionGap { current, base } => {
                write!(f, "version gap: tree is at {current}, patch base is {base}")
            }
            ApplyError::Validation(err) => write!(f, "validation failed: {err:?}"),
            ApplyError::UnknownNode(id) => write!(f, "unknown node id {id}"),
            ApplyError::Cycle(id) => write!(f, "move of node {id} would create a cycle"),
            ApplyError::RootMove => write!(f, "cannot move the root node"),
            ApplyError::DeleteRoot => write!(f, "cannot delete the root node"),
            ApplyError::InvalidDataPath(path) => write!(f, "invalid data path {path:?}"),
        }
    }
}

impl std::error::Error for ApplyError {}

impl From<ValidationError> for ApplyError {
    fn from(err: ValidationError) -> Self {
        ApplyError::Validation(err)
    }
}

/// One app's current tree and version. Construct with
/// [`TreeStore::from_snapshot`] (validates first).
#[derive(Debug, Clone)]
pub struct TreeStore {
    version: u64,
    root: Node,
    /// Data model for `Props.bind` resolution. Null until a
    /// Snapshot carries data or a DataUpdate lands.
    data: DataValue,
}

impl TreeStore {
    /// Build a store from an app Snapshot, validating first.
    pub fn from_snapshot(snapshot: Snapshot) -> Result<Self, ApplyError> {
        validate_snapshot(&snapshot)?;
        Ok(Self {
            version: snapshot.version,
            root: snapshot.root,
            data: snapshot.data.unwrap_or(DataValue::Null),
        })
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    // Inspection accessors: rendering uses resolved_root(); these
    // expose the unresolved tree/model for tests and debugging.
    #[allow(dead_code)]
    pub fn root(&self) -> &Node {
        &self.root
    }

    #[allow(dead_code)]
    pub fn data(&self) -> &DataValue {
        &self.data
    }

    /// The tree as rendered: bound nodes resolved against the data
    /// model. Text nodes take the bound scalar as their text;
    /// Inputs take it as their value. A missing path or non-scalar
    /// value keeps the node's inline text (progressive rendering —
    /// the value may arrive in a later DataUpdate).
    pub fn resolved_root(&self) -> Node {
        let mut root = self.root.clone();
        resolve_bindings(&mut root, &self.data);
        root
    }

    /// Apply one DataUpdate atomically: validate, apply to a clone,
    /// validate the result, swap only on success. `Null` deletes
    /// the key at `path` (A2UI v1.0 semantics); `""`/`"/"` replaces
    /// the whole model. Tree version is untouched — data changes
    /// are not tree changes.
    pub fn apply_data_update(&mut self, path: &str, value: DataValue) -> Result<(), ApplyError> {
        validate_data_update(path, &value)?;
        let mut data = self.data.clone();
        set_pointer(&mut data, path, value)?;
        validate_data_update("", &data)?;
        self.data = data;
        Ok(())
    }

    /// Replace the tree with a full Snapshot. Validates first; on
    /// failure the stored tree is untouched.
    ///
    /// Deliberately no version-monotonicity check (P0-3): after a
    /// reconnect, a restarted app server's fresh Snapshot may carry
    /// a lower version than the previous connection's tree, and it
    /// must still replace it. Only Patches require a base match.
    pub fn apply_snapshot(&mut self, snapshot: Snapshot) -> Result<(), ApplyError> {
        validate_snapshot(&snapshot)?;
        self.version = snapshot.version;
        self.root = snapshot.root;
        // A fresh Snapshot's data replaces the model wholesale;
        // absent data resets to Null (bound nodes fall back to
        // inline text until new data arrives).
        self.data = snapshot.data.unwrap_or(DataValue::Null);
        Ok(())
    }

    /// Apply one Patch atomically. See the module docs for the
    /// application order and the upsert placement rule. On any
    /// failure the stored tree and version are untouched.
    pub fn apply_patch(&mut self, patch: Patch) -> Result<(), ApplyError> {
        if patch.base_version != self.version {
            return Err(ApplyError::VersionGap {
                current: self.version,
                base: patch.base_version,
            });
        }
        validate_patch(&patch)?;

        let mut root = self.root.clone();

        // 1. Deletes remove whole subtrees by id.
        for id in &patch.deletes {
            if *id == root.id {
                return Err(ApplyError::DeleteRoot);
            }
            if !remove_subtree(&mut root, *id) {
                return Err(ApplyError::UnknownNode(*id));
            }
        }

        // 2. Upserts replace in place, replace the root, or append
        //    new ids as the last child of the root (module docs).
        for node in patch.upserts {
            upsert(&mut root, node);
        }

        // 3. Moves reparent, preserving node identity and subtree.
        for movement in &patch.moves {
            if movement.node_id == root.id {
                return Err(ApplyError::RootMove);
            }
            // Cycle check before detaching: the new parent must not
            // be the node itself or one of its descendants.
            let Some(node) = find(&root, movement.node_id) else {
                return Err(ApplyError::UnknownNode(movement.node_id));
            };
            if contains_id(node, movement.new_parent_id) {
                return Err(ApplyError::Cycle(movement.node_id));
            }
            if find(&root, movement.new_parent_id).is_none() {
                return Err(ApplyError::UnknownNode(movement.new_parent_id));
            }
            let Some(detached) = detach(&mut root, movement.node_id) else {
                return Err(ApplyError::UnknownNode(movement.node_id));
            };
            let Some(parent) = find_mut(&mut root, movement.new_parent_id) else {
                return Err(ApplyError::UnknownNode(movement.new_parent_id));
            };
            parent.children.push(detached);
        }

        // The patched result must be a valid tree on its own
        // (catches duplicate ids introduced against the old tree,
        // dangling accessibility references, depth overflows, ...).
        validate_snapshot(&Snapshot {
            version: patch.version,
            root: root.clone(),
            data: None,
        })?;

        self.root = root;
        self.version = patch.version;
        Ok(())
    }
}

/// Resolve `Props.bind` against the data model in place (on a
/// clone — the stored tree keeps its inline text).
fn resolve_bindings(node: &mut Node, data: &DataValue) {
    if let Some(bind) = &node.props.bind {
        if let Some(text) = data.get_pointer(bind).and_then(DataValue::as_display_text) {
            match node.kind {
                NodeKind::Input => node.props.value = Some(text),
                _ => node.text = text,
            }
        }
    }
    for child in &mut node.children {
        resolve_bindings(child, data);
    }
}

/// Set `value` at an RFC 6901 pointer inside `data`, creating
/// object keys along the way. `Null` deletes the key. Array indices
/// must already exist (no sparse growth). Whole-model replace for
/// `""`/`"/"`. Errors leave `data` partially mutated — callers
/// apply to a clone and only swap on success.
fn set_pointer(data: &mut DataValue, path: &str, value: DataValue) -> Result<(), ApplyError> {
    if path.is_empty() || path == "/" {
        *data = value;
        return Ok(());
    }
    let segments: Vec<String> = path
        .split('/')
        .skip(1)
        .map(|s| s.replace("~1", "/").replace("~0", "~"))
        .collect();
    let delete = matches!(value, DataValue::Null);
    let mut current = data;
    for segment in &segments[..segments.len() - 1] {
        current = match current {
            DataValue::Object(entries) => {
                let pos = match entries.iter().position(|(k, _)| k == segment) {
                    Some(pos) => pos,
                    None => {
                        entries.push((segment.clone(), DataValue::Object(Vec::new())));
                        entries.len() - 1
                    }
                };
                &mut entries[pos].1
            }
            DataValue::Array(items) => {
                let index = segment
                    .parse::<usize>()
                    .map_err(|_| ApplyError::InvalidDataPath(path.to_string()))?;
                items
                    .get_mut(index)
                    .ok_or_else(|| ApplyError::InvalidDataPath(path.to_string()))?
            }
            _ => return Err(ApplyError::InvalidDataPath(path.to_string())),
        };
    }
    let last = &segments[segments.len() - 1];
    match current {
        DataValue::Object(entries) => {
            if delete {
                entries.retain(|(k, _)| k != last);
            } else if let Some(entry) = entries.iter_mut().find(|(k, _)| k == last) {
                entry.1 = value;
            } else {
                entries.push((last.clone(), value));
            }
            Ok(())
        }
        DataValue::Array(items) => {
            let index = last
                .parse::<usize>()
                .map_err(|_| ApplyError::InvalidDataPath(path.to_string()))?;
            let slot = items
                .get_mut(index)
                .ok_or_else(|| ApplyError::InvalidDataPath(path.to_string()))?;
            if delete {
                *slot = DataValue::Null;
            } else {
                *slot = value;
            }
            Ok(())
        }
        _ => Err(ApplyError::InvalidDataPath(path.to_string())),
    }
}

fn find(node: &Node, id: u64) -> Option<&Node> {
    if node.id == id {
        return Some(node);
    }
    node.children.iter().find_map(|child| find(child, id))
}

fn find_mut(node: &mut Node, id: u64) -> Option<&mut Node> {
    if node.id == id {
        return Some(node);
    }
    node.children
        .iter_mut()
        .find_map(|child| find_mut(child, id))
}

fn contains_id(node: &Node, id: u64) -> bool {
    node.id == id || node.children.iter().any(|child| contains_id(child, id))
}

fn remove_subtree(parent: &mut Node, id: u64) -> bool {
    if let Some(pos) = parent.children.iter().position(|child| child.id == id) {
        parent.children.remove(pos);
        return true;
    }
    parent
        .children
        .iter_mut()
        .any(|child| remove_subtree(child, id))
}

fn detach(parent: &mut Node, id: u64) -> Option<Node> {
    if let Some(pos) = parent.children.iter().position(|child| child.id == id) {
        return Some(parent.children.remove(pos));
    }
    parent
        .children
        .iter_mut()
        .find_map(|child| detach(child, id))
}

fn upsert(root: &mut Node, node: Node) {
    if node.id == root.id {
        *root = node;
        return;
    }
    let mut pending = Some(node);
    replace_in_place(root, &mut pending);
    if let Some(node) = pending {
        // New id: append as the last child of the root (module docs).
        root.children.push(node);
    }
}

fn replace_in_place(parent: &mut Node, pending: &mut Option<Node>) {
    for child in &mut parent.children {
        let Some(node) = pending.as_ref() else {
            return;
        };
        if child.id == node.id {
            if let Some(node) = pending.take() {
                *child = node;
            }
            return;
        }
        replace_in_place(child, pending);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mugen_protocol::{NodeKind, NodeMove};

    /// root(1) Box
    ///   2 Text "A"
    ///   3 Box
    ///     4 Text "B"
    ///   5 Button "Go"
    fn sample_tree() -> Node {
        let mut root = Node::new(1, NodeKind::Box);
        root.children.push(Node::text(2, "A"));
        let mut inner = Node::new(3, NodeKind::Box);
        inner.children.push(Node::text(4, "B"));
        root.children.push(inner);
        let mut button = Node::new(5, NodeKind::Button);
        button.text = "Go".to_string();
        root.children.push(button);
        root
    }

    fn store() -> TreeStore {
        TreeStore::from_snapshot(Snapshot {
            version: 1,
            root: sample_tree(),
            data: None,
        })
        .expect("sample tree is valid")
    }

    fn patch(upserts: Vec<Node>, deletes: Vec<u64>, moves: Vec<NodeMove>) -> Patch {
        Patch {
            base_version: 1,
            version: 2,
            upserts,
            deletes,
            moves,
        }
    }

    fn child_ids(node: &Node) -> Vec<u64> {
        node.children.iter().map(|child| child.id).collect()
    }

    #[test]
    fn upsert_replaces_in_place() {
        let mut store = store();
        let replacement = Node::text(4, "B2");
        store
            .apply_patch(patch(vec![replacement], vec![], vec![]))
            .expect("apply upsert");
        assert_eq!(store.version(), 2);
        let inner = &store.root().children[1];
        assert_eq!(inner.id, 3);
        assert_eq!(child_ids(inner), vec![4], "position must be preserved");
        assert_eq!(inner.children[0].text, "B2");
    }

    #[test]
    fn upsert_new_id_appends_to_root() {
        let mut store = store();
        store
            .apply_patch(patch(vec![Node::text(99, "new")], vec![], vec![]))
            .expect("apply insert");
        assert_eq!(child_ids(store.root()), vec![2, 3, 5, 99]);
        assert_eq!(store.root().children[3].text, "new");
    }

    #[test]
    fn upsert_root_id_replaces_root() {
        let mut store = store();
        let mut new_root = Node::new(1, NodeKind::Box);
        new_root.children.push(Node::text(10, "only"));
        store
            .apply_patch(patch(vec![new_root], vec![], vec![]))
            .expect("apply root replace");
        assert_eq!(child_ids(store.root()), vec![10]);
        assert_eq!(store.version(), 2);
    }

    #[test]
    fn delete_removes_subtree() {
        let mut store = store();
        store
            .apply_patch(patch(vec![], vec![3], vec![]))
            .expect("apply delete");
        assert_eq!(child_ids(store.root()), vec![2, 5]);
        assert!(find(store.root(), 4).is_none(), "descendant must be gone");
    }

    #[test]
    fn move_reparents_preserving_subtree() {
        let mut store = store();
        store
            .apply_patch(patch(
                vec![],
                vec![],
                vec![NodeMove {
                    node_id: 4,
                    new_parent_id: 1,
                }],
            ))
            .expect("apply move");
        assert_eq!(child_ids(store.root()), vec![2, 3, 5, 4]);
        assert!(store.root().children[1].children.is_empty());
        assert_eq!(store.root().children[3].text, "B");
    }

    #[test]
    fn move_cycle_is_rejected_and_tree_kept() {
        let mut store = store();
        let before = store.root().clone();
        let result = store.apply_patch(patch(
            vec![],
            vec![],
            vec![NodeMove {
                node_id: 3,
                new_parent_id: 4,
            }],
        ));
        assert_eq!(result, Err(ApplyError::Cycle(3)));
        assert_eq!(store.root(), &before);
        assert_eq!(store.version(), 1);
    }

    #[test]
    fn root_move_and_root_delete_are_rejected() {
        let mut store = store();
        assert_eq!(
            store.apply_patch(patch(
                vec![],
                vec![],
                vec![NodeMove {
                    node_id: 1,
                    new_parent_id: 3,
                }],
            )),
            Err(ApplyError::RootMove)
        );
        assert_eq!(
            store.apply_patch(patch(vec![], vec![1], vec![])),
            Err(ApplyError::DeleteRoot)
        );
        assert_eq!(store.version(), 1);
    }

    #[test]
    fn unknown_delete_and_move_ids_are_rejected() {
        let mut store = store();
        assert_eq!(
            store.apply_patch(patch(vec![], vec![77], vec![])),
            Err(ApplyError::UnknownNode(77))
        );
        assert_eq!(
            store.apply_patch(patch(
                vec![],
                vec![],
                vec![NodeMove {
                    node_id: 77,
                    new_parent_id: 1,
                }],
            )),
            Err(ApplyError::UnknownNode(77))
        );
        assert_eq!(
            store.apply_patch(patch(
                vec![],
                vec![],
                vec![NodeMove {
                    node_id: 4,
                    new_parent_id: 77,
                }],
            )),
            Err(ApplyError::UnknownNode(77))
        );
    }

    #[test]
    fn version_gap_keeps_tree() {
        let mut store = store();
        let before = store.root().clone();
        let mut gap = patch(vec![Node::text(2, "changed")], vec![], vec![]);
        gap.base_version = 9;
        gap.version = 10;
        assert_eq!(
            store.apply_patch(gap),
            Err(ApplyError::VersionGap {
                current: 1,
                base: 9
            })
        );
        assert_eq!(store.root(), &before);
        assert_eq!(store.version(), 1);
    }

    #[test]
    fn invalid_patch_keeps_tree() {
        let mut store = store();
        let before = store.root().clone();
        // Upsert introduces a duplicate id against the existing tree:
        // node 99 is new, but its child reuses id 2.
        let mut bad = Node::new(99, NodeKind::Box);
        bad.children.push(Node::text(2, "duplicate"));
        let result = store.apply_patch(patch(vec![bad], vec![], vec![]));
        assert_eq!(
            result,
            Err(ApplyError::Validation(ValidationError::DuplicateId(2)))
        );
        assert_eq!(store.root(), &before);
        assert_eq!(store.version(), 1);

        // Non-monotonic versions are rejected by validate_patch.
        let mut bad_version = patch(vec![], vec![], vec![]);
        bad_version.version = 1;
        assert_eq!(
            store.apply_patch(bad_version),
            Err(ApplyError::Validation(ValidationError::InvalidVersion))
        );
        assert_eq!(store.root(), &before);
        assert_eq!(store.version(), 1);
    }

    #[test]
    fn snapshot_replaces_and_validates() {
        let mut store = store();
        let mut new_root = Node::new(1, NodeKind::Box);
        new_root.children.push(Node::text(2, "fresh"));
        store
            .apply_snapshot(Snapshot {
                version: 42,
                root: new_root,
                data: None,
            })
            .expect("apply snapshot");
        assert_eq!(store.version(), 42);
        assert_eq!(store.root().children[0].text, "fresh");

        // Invalid snapshot (duplicate ids) keeps the old tree.
        let mut dup = Node::new(1, NodeKind::Box);
        dup.children.push(Node::text(2, "x"));
        dup.children.push(Node::text(2, "y"));
        assert_eq!(
            store.apply_snapshot(Snapshot {
                version: 43,
                root: dup,
                data: None
            }),
            Err(ApplyError::Validation(ValidationError::DuplicateId(2)))
        );
        assert_eq!(store.version(), 42);
        assert_eq!(store.root().children[0].text, "fresh");
    }

    #[test]
    fn snapshot_with_lower_version_replaces_after_restart() {
        // P0-3: server restarted, version counter reset from 42 to 1.
        let mut store = store();
        store
            .apply_snapshot(Snapshot {
                version: 42,
                root: sample_tree(),
                data: None,
            })
            .expect("apply v42");
        let mut restarted = Node::new(1, NodeKind::Box);
        restarted.children.push(Node::text(2, "after restart"));
        store
            .apply_snapshot(Snapshot {
                version: 1,
                root: restarted,
                data: None,
            })
            .expect("lower-version snapshot must replace");
        assert_eq!(store.version(), 1);
        assert_eq!(store.root().children[0].text, "after restart");
        // And patches now base on the new version.
        store
            .apply_patch(Patch {
                base_version: 1,
                version: 2,
                upserts: vec![Node::text(2, "patched")],
                deletes: vec![],
                moves: vec![],
            })
            .expect("patch on restarted version");
        assert_eq!(store.root().children[0].text, "patched");
    }

    #[test]
    fn from_snapshot_validates() {
        let ok = TreeStore::from_snapshot(Snapshot {
            version: 5,
            root: sample_tree(),
            data: None,
        })
        .expect("valid snapshot");
        assert_eq!(ok.version(), 5);
        let bad = TreeStore::from_snapshot(Snapshot {
            version: 5,
            root: Node::new(0, NodeKind::Box),
            data: None,
        });
        assert_eq!(
            bad.err(),
            Some(ApplyError::Validation(ValidationError::ZeroNodeId))
        );
    }

    fn bound_store() -> TreeStore {
        let mut root = Node::new(1, NodeKind::Box);
        let mut status = Node::text(2, "placeholder");
        status.props.bind = Some("/status".into());
        root.children.push(status);
        let mut input = Node::new(3, NodeKind::Input);
        input.props.bind = Some("/draft".into());
        root.children.push(input);
        let mut snap = Snapshot::new(1, root);
        snap.data = Some(DataValue::Object(vec![
            ("status".into(), DataValue::Text("LIVE".into())),
            ("draft".into(), DataValue::Text("hello".into())),
        ]));
        TreeStore::from_snapshot(snap).expect("bound snapshot is valid")
    }

    #[test]
    fn bindings_resolve_against_data() {
        let store = bound_store();
        let resolved = store.resolved_root();
        assert_eq!(resolved.children[0].text, "LIVE");
        assert_eq!(resolved.children[1].props.value.as_deref(), Some("hello"));
        // Stored tree keeps inline text (resolution is a view).
        assert_eq!(store.root().children[0].text, "placeholder");
    }

    #[test]
    fn data_update_repaints_without_tree_version_change() {
        let mut store = bound_store();
        store
            .apply_data_update("/status", DataValue::Text("2 OF 3 DONE".into()))
            .expect("apply data update");
        assert_eq!(store.version(), 1, "data updates do not bump tree version");
        assert_eq!(store.resolved_root().children[0].text, "2 OF 3 DONE");
    }

    #[test]
    fn data_update_null_deletes_and_falls_back_to_inline() {
        let mut store = bound_store();
        store
            .apply_data_update("/status", DataValue::Null)
            .expect("delete key");
        assert_eq!(store.resolved_root().children[0].text, "placeholder");
    }

    #[test]
    fn data_update_creates_nested_objects() {
        let mut store = bound_store();
        store
            .apply_data_update("/meta/count", DataValue::Number(3.0))
            .expect("create nested");
        assert_eq!(
            store.data().get_pointer("/meta/count"),
            Some(&DataValue::Number(3.0))
        );
    }

    #[test]
    fn invalid_data_paths_are_rejected_safely() {
        let mut store = bound_store();
        let before = store.data().clone();
        // Malformed pointer (protocol validation).
        assert!(store.apply_data_update("status", DataValue::Null).is_err());
        // Indexing into a scalar.
        assert_eq!(
            store.apply_data_update("/status/deep", DataValue::Text("x".into())),
            Err(ApplyError::InvalidDataPath("/status/deep".into()))
        );
        assert_eq!(store.data(), &before, "failed updates keep the model");
        // Array index that does not exist.
        store
            .apply_data_update(
                "/items",
                DataValue::Array(vec![DataValue::Text("a".into())]),
            )
            .expect("seed array");
        let seeded = store.data().clone();
        assert_eq!(
            store.apply_data_update("/items/5", DataValue::Text("x".into())),
            Err(ApplyError::InvalidDataPath("/items/5".into()))
        );
        assert_eq!(store.data(), &seeded, "failed updates keep the model");
        // Whole-model replace works.
        store
            .apply_data_update("", DataValue::Object(vec![]))
            .expect("replace whole model");
        assert_eq!(store.resolved_root().children[0].text, "placeholder");
    }
}
