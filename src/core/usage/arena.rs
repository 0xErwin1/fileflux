//! The compact arena of one analysis: one flat node per folder, its name in
//! the shared name pool, and the kept files of every folder in a second flat
//! vector, so a tree of a million folders costs no allocation per entry.
//!
//! A [`Node`] is 64 bytes: 32 bits of pointers (name, parent, first child and
//! its count, first file), the counts, the flags, the newest modification time
//! and the three byte totals. Children are contiguous (a folder allocates every
//! subfolder in one go), which is what makes "first child, count" enough.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

use super::MARKER_NAMES;
use super::NodeId;
use super::names::{NameId, Names};
use crate::core::btrfs::Excluded;

/// An index that names no node: the root's parent, a folder without children.
const NONE: u32 = u32::MAX;

/// One bit per [`MARKER_NAMES`] entry, then the state bits.
const INCOMPLETE: u32 = 1 << MARKER_NAMES.len();
/// Set by [`Arena::detach_child`]: the child is no longer part of its parent.
const DETACHED: u32 = 1 << (MARKER_NAMES.len() + 1);

const _: () = assert!(MARKER_NAMES.len() < 31);

/// One folder of the analysis.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Node {
    /// The folder's name, in the tree's pool.
    name: NameId,
    parent: u32,
    first_child: u32,
    child_count: u32,
    first_file: u32,
    file_count: u16,
    /// The files of the folder that are not kept individually.
    other_count: u32,
    /// The folder's own allocated blocks (`st_blocks`).
    own_blocks: u32,
    /// Entries below the folder; saturates at `u32::MAX`.
    items: u32,
    flags: u32,
    /// The newest modification time of the folder and everything below it, in
    /// nanoseconds since the epoch.
    modified_ns: i64,
    /// Own blocks plus everything below.
    total: u64,
    /// The allocated bytes of the folded files.
    other_bytes: u64,
}

impl Node {
    fn new(name: NameId, parent: u32, own_blocks: u32, modified_ns: i64) -> Self {
        Self {
            name,
            parent,
            first_child: NONE,
            child_count: 0,
            first_file: 0,
            file_count: 0,
            other_count: 0,
            own_blocks,
            items: 0,
            flags: 0,
            modified_ns,
            total: 0,
            other_bytes: 0,
        }
    }

    pub(crate) fn name(self) -> NameId {
        self.name
    }

    pub(crate) fn parent(self) -> Option<NodeId> {
        if self.parent == NONE {
            return None;
        }
        NodeId::from_index(self.parent as usize)
    }

    pub(crate) fn file_range(self) -> (usize, usize) {
        (self.first_file as usize, usize::from(self.file_count))
    }

    /// The folder's own allocated bytes.
    pub(crate) fn own_bytes(self) -> u64 {
        u64::from(self.own_blocks).saturating_mul(512)
    }

    pub(crate) fn other_count(self) -> u64 {
        u64::from(self.other_count)
    }

    pub(crate) fn other_bytes(self) -> u64 {
        self.other_bytes
    }

    pub(crate) fn items(self) -> u64 {
        u64::from(self.items)
    }

    pub(crate) fn total(self) -> u64 {
        self.total
    }

    pub(crate) fn modified_ns(self) -> i64 {
        self.modified_ns
    }

    pub(crate) fn is_detached(self) -> bool {
        self.flags & DETACHED != 0
    }

    pub(crate) fn is_incomplete(self) -> bool {
        self.flags & INCOMPLETE != 0
    }

    pub(crate) fn has_marker(self, index: usize) -> bool {
        index < MARKER_NAMES.len() && self.flags & (1 << index) != 0
    }

    /// Forgets that the folder held the [`MARKER_NAMES`] entry at `index`.
    pub(crate) fn clear_marker(&mut self, index: usize) {
        if index < MARKER_NAMES.len() {
            self.flags &= !(1 << index);
        }
    }

    /// Takes what [`super::UsageTree::remove`] took out of this folder.
    pub(crate) fn subtract(&mut self, bytes: u64, items: u32) {
        self.total = self.total.saturating_sub(bytes);
        self.items = self.items.saturating_sub(items);
    }
}

/// One kept file of a folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FileEntry {
    pub(crate) name: NameId,
    pub(crate) bytes: u64,
}

/// What reading one folder found, as the walk hands it to the arena.
#[derive(Debug, Default)]
pub(crate) struct FolderScan {
    /// The files the folder keeps individually, largest first.
    pub(crate) files: Vec<ScanFile>,
    /// The files beyond the kept ones.
    pub(crate) other_count: u64,
    pub(crate) other_bytes: u64,
    /// One bit per [`MARKER_NAMES`] entry found directly in the folder.
    pub(crate) markers: u32,
    /// The newest modification time of the folder's own entries.
    pub(crate) modified_ns: i64,
    pub(crate) incomplete: bool,
    /// The subfolders, with the path their task reads.
    pub(crate) dirs: Vec<ScanDir>,
}

/// One file the folder keeps individually.
#[derive(Debug)]
pub(crate) struct ScanFile {
    pub(crate) name: OsString,
    pub(crate) bytes: u64,
}

/// One subfolder of the folder being read.
#[derive(Debug)]
pub(crate) struct ScanDir {
    pub(crate) name: OsString,
    pub(crate) path: PathBuf,
    pub(crate) own_blocks: u32,
    pub(crate) modified_ns: i64,
}

/// The folders, kept files and names of one analysis.
#[derive(Clone, Debug, Default)]
pub(crate) struct Arena {
    nodes: Vec<Node>,
    files: Vec<FileEntry>,
    names: Names,
    /// The folders left out of a node, by its index; few folders have any.
    excluded: BTreeMap<usize, Vec<(NameId, Excluded)>>,
}

impl Arena {
    /// Adds the root and returns its id, [`NodeId::ROOT`](super::UsageTree::ROOT).
    pub(crate) fn new_root(&mut self, name: &OsStr, own_blocks: u32, modified_ns: i64) -> NodeId {
        let name = self.names.intern(name);
        self.nodes
            .push(Node::new(name, NONE, own_blocks, modified_ns));
        NodeId::id_of(0)
    }

    pub(crate) fn node(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(id.index())
    }

    pub(crate) fn node_mut(&mut self, id: NodeId) -> Option<&mut Node> {
        self.nodes.get_mut(id.index())
    }

    pub(crate) fn name(&self, id: NameId) -> &OsStr {
        self.names.get(id)
    }

    /// The subfolders of `id` that were not detached, in allocation order.
    pub(crate) fn children(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let node = self.node(id);
        let first = node.map_or(0, |node| node.first_child);
        let count = node.map_or(0, |node| node.child_count);
        (0..count)
            .filter_map(move |offset| NodeId::from_index(first.saturating_add(offset) as usize))
            .filter(|child| !self.node(*child).is_some_and(|node| node.is_detached()))
    }

    /// The files `id` keeps individually, largest first.
    pub(crate) fn files(&self, id: NodeId) -> &[FileEntry] {
        let Some(node) = self.node(id) else {
            return &[];
        };
        let (start, count) = node.file_range();
        self.files
            .get(start..start.saturating_add(count))
            .unwrap_or(&[])
    }

    pub(crate) fn file_name(&self, id: NodeId, index: usize) -> Option<&OsStr> {
        self.files(id)
            .get(index)
            .map(|file| self.names.get(file.name))
    }

    /// Records the folders of `dir` that were not entered, by name.
    pub(crate) fn exclude(&mut self, dir: NodeId, mut folders: Vec<(OsString, Excluded)>) {
        if folders.is_empty() {
            return;
        }
        folders.sort_by(|a, b| a.0.cmp(&b.0));
        let folders = folders
            .into_iter()
            .map(|(name, reason)| (self.names.intern(&name), reason))
            .collect();
        self.excluded.insert(dir.index(), folders);
    }

    pub(crate) fn excluded(&self, dir: NodeId) -> impl Iterator<Item = (&OsStr, Excluded)> + '_ {
        self.excluded
            .get(&dir.index())
            .into_iter()
            .flatten()
            .map(|(name, reason)| (self.names.get(*name), *reason))
    }

    pub(crate) fn mark_incomplete(&mut self, id: NodeId) {
        if let Some(node) = self.node_mut(id) {
            node.flags |= INCOMPLETE;
        }
    }

    /// Stores what reading `dir` found and allocates its subfolders in one
    /// contiguous run, returning each subfolder with the path of its task.
    pub(crate) fn store_scan(
        &mut self,
        dir: NodeId,
        scan: &mut FolderScan,
    ) -> Vec<(NodeId, PathBuf)> {
        let first_file = u32::try_from(self.files.len()).unwrap_or(NONE);
        for file in &scan.files {
            let name = self.names.intern(&file.name);
            self.files.push(FileEntry {
                name,
                bytes: file.bytes,
            });
        }
        let kept = u16::try_from(scan.files.len()).unwrap_or(u16::MAX);
        let first_child = u32::try_from(self.nodes.len()).unwrap_or(NONE);
        let parent = u32::try_from(dir.index()).unwrap_or(NONE);
        for entry in &scan.dirs {
            let name = self.names.intern(&entry.name);
            self.nodes
                .push(Node::new(name, parent, entry.own_blocks, entry.modified_ns));
        }
        let count = u32::try_from(scan.dirs.len()).unwrap_or(0);
        let (markers, modified_ns, incomplete) = (scan.markers, scan.modified_ns, scan.incomplete);
        let (other_count, other_bytes) = (scan.other_count, scan.other_bytes);
        if let Some(node) = self.nodes.get_mut(dir.index()) {
            node.first_file = first_file;
            node.file_count = kept;
            node.other_count = u32::try_from(other_count).unwrap_or(u32::MAX);
            node.other_bytes = other_bytes;
            node.flags |= markers | if incomplete { INCOMPLETE } else { 0 };
            if modified_ns > node.modified_ns {
                node.modified_ns = modified_ns;
            }
            node.first_child = if count == 0 { NONE } else { first_child };
            node.child_count = count;
        }
        std::mem::take(&mut scan.dirs)
            .into_iter()
            .enumerate()
            .filter_map(|(offset, entry)| {
                let index = (first_child as usize).saturating_add(offset);
                Some((NodeId::from_index(index)?, entry.path))
            })
            .collect()
    }

    /// Rolls every folder's numbers up into its parent, in one pass from the
    /// last node (a child always comes after its parent), and releases the name
    /// index: the analysis is complete.
    pub(crate) fn finish(&mut self) {
        let files = &self.files;
        for node in &mut self.nodes {
            let (start, count) = node.file_range();
            let direct = files
                .get(start..start.saturating_add(count))
                .map_or(0, |slice| slice.iter().map(|file| file.bytes).sum());
            node.total = node
                .own_bytes()
                .saturating_add(direct)
                .saturating_add(node.other_bytes);
            node.items = u32::try_from(count)
                .unwrap_or(u32::MAX)
                .saturating_add(node.other_count)
                .saturating_add(node.child_count);
        }
        for index in (1..self.nodes.len()).rev() {
            let Some(node) = self.nodes.get(index) else {
                continue;
            };
            let (total, items, flags, modified_ns) =
                (node.total, node.items, node.flags, node.modified_ns);
            let Some(parent) = node.parent() else {
                continue;
            };
            if let Some(parent) = self.nodes.get_mut(parent.index()) {
                parent.total = parent.total.saturating_add(total);
                parent.items = parent.items.saturating_add(items);
                parent.flags |= flags & INCOMPLETE;
                parent.modified_ns = parent.modified_ns.max(modified_ns);
            }
        }
        self.names.finish();
    }

    /// Forgets the marker `index` of `dir`: the entry it named is gone.
    pub(crate) fn clear_marker(&mut self, dir: NodeId, index: usize) {
        if let Some(node) = self.node_mut(dir) {
            node.clear_marker(index);
        }
    }

    /// Takes `child` out of its parent's children; the child's own subtree
    /// stays in the arena, unreachable from the root. An id is the node's
    /// index, so the child keeps it: the other children are not renumbered.
    pub(crate) fn detach_child(&mut self, child: NodeId) -> bool {
        match self.node_mut(child) {
            Some(node) if !node.is_detached() => {
                node.flags |= DETACHED;
                true
            }
            _ => false,
        }
    }

    /// Drops the file at `at` of `dir` and returns it.
    pub(crate) fn remove_file(&mut self, dir: NodeId, at: usize) -> Option<FileEntry> {
        let node = self.node(dir)?;
        let (start, count) = node.file_range();
        if at >= count {
            return None;
        }
        let removed = start.saturating_add(at);
        let entry = self.files.remove(removed);
        if let Some(node) = self.nodes.get_mut(dir.index()) {
            node.file_count = node.file_count.saturating_sub(1);
        }
        // The flat store shifted: every folder after the hole moves down one.
        for node in &mut self.nodes {
            if node.file_count > 0 && node.first_file as usize > removed {
                node.first_file = node.first_file.saturating_sub(1);
            }
        }
        Some(entry)
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use crate::core::usage::UsageTree;

    fn scan(
        files: &[(&str, u64)],
        dirs: &[(&str, u32, i64)],
        other: (u64, u64),
        modified_ns: i64,
    ) -> FolderScan {
        FolderScan {
            files: files
                .iter()
                .map(|(name, bytes)| ScanFile {
                    name: OsString::from(name),
                    bytes: *bytes,
                })
                .collect(),
            other_count: other.0,
            other_bytes: other.1,
            markers: 0,
            modified_ns,
            incomplete: false,
            dirs: dirs
                .iter()
                .map(|(name, blocks, mtime)| ScanDir {
                    name: OsString::from(name),
                    path: PathBuf::from(name),
                    own_blocks: *blocks,
                    modified_ns: *mtime,
                })
                .collect(),
        }
    }

    fn sample() -> Arena {
        let mut arena = Arena::default();
        arena.new_root(OsStr::new("root"), 8, 10);
        let dirs = arena.store_scan(
            UsageTree::ROOT,
            &mut scan(
                &[("kept", 512), ("other", 1024)],
                &[("a", 8, 20), ("b", 8, 40)],
                (3, 2048),
                30,
            ),
        );
        assert_eq!(dirs.len(), 2);
        let a = dirs[0].0;
        arena.store_scan(a, &mut scan(&[("deep", 4096)], &[], (0, 0), 99));
        arena.finish();
        arena
    }

    #[test]
    fn the_aggregation_sums_every_child_once() {
        let arena = sample();
        let root = arena.node(UsageTree::ROOT).expect("root");
        let own = 8 * 512;
        let kept = 512 + 1024;
        let folded = 2048;
        let a_total = 8 * 512 + 4096;
        let b_total = 8 * 512;
        assert_eq!(root.total(), own + kept + folded + a_total + b_total);
        assert_eq!(
            root.items(),
            2 + 3 + 2 + 1,
            "two files, three folded, two dirs, one file below a"
        );
        assert_eq!(root.modified_ns(), 99, "the newest below wins");
        let a = arena.children(UsageTree::ROOT).next().expect("a");
        assert_eq!(arena.node(a).expect("a").total(), a_total);
        assert_eq!(arena.children(a).count(), 0, "deep is a file, not a folder");
        assert_eq!(arena.files(a).len(), 1);
        assert_eq!(arena.children(UsageTree::ROOT).count(), 2);
    }

    #[test]
    fn a_root_read_that_failed_is_flagged_incomplete() {
        let mut arena = Arena::default();
        arena.new_root(OsStr::new("root"), 8, 10);
        let mut failed = scan(&[], &[], (0, 0), 0);
        failed.incomplete = true;
        arena.store_scan(UsageTree::ROOT, &mut failed);
        arena.finish();
        assert!(arena.node(UsageTree::ROOT).expect("root").is_incomplete());
    }

    #[test]
    fn detaching_a_child_keeps_the_other_ones_where_they_are() {
        let mut arena = sample();
        let dirs: Vec<NodeId> = arena.children(UsageTree::ROOT).collect();
        let (a, b) = (dirs[0], dirs[1]);
        let total = arena.node(a).expect("a").total();
        assert!(arena.detach_child(a));
        assert_eq!(arena.children(UsageTree::ROOT).count(), 1);
        assert_eq!(arena.children(UsageTree::ROOT).next(), Some(b));
        assert_eq!(arena.node(a).expect("a").total(), total, "kept as it was");
        assert!(!arena.detach_child(a), "already detached");
    }

    #[test]
    fn removing_a_file_keeps_every_other_folder_range_valid() {
        let mut arena = sample();
        let dirs: Vec<NodeId> = arena.children(UsageTree::ROOT).collect();
        let a = dirs[0];
        assert_eq!(arena.files(UsageTree::ROOT).len(), 2);
        assert_eq!(arena.file_name(a, 0), Some(OsStr::new("deep")));
        let removed = arena.remove_file(UsageTree::ROOT, 0).expect("kept");
        assert_eq!(removed.bytes, 512);
        assert_eq!(
            arena.file_name(UsageTree::ROOT, 0),
            Some(OsStr::new("other"))
        );
        assert_eq!(arena.files(UsageTree::ROOT).len(), 1);
        assert_eq!(
            arena.file_name(a, 0),
            Some(OsStr::new("deep")),
            "the folder after the hole moved down with the store"
        );
        assert_eq!(arena.remove_file(UsageTree::ROOT, 9), None);
    }
}
