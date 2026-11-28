//! A hand-built [`UsageSource`] for the tests of this module: an arena of
//! folders and files whose totals and newest modified times are what a scan
//! reports, so a test says what shape it means instead of touching a disk.

#![allow(clippy::indexing_slicing)]

use std::ffi::{OsStr, OsString};
use std::time::SystemTime;

use super::UsageSource;

/// One node of the fake tree.
#[derive(Debug)]
struct Node {
    name: OsString,
    folder: bool,
    bytes: u64,
    modified: Option<SystemTime>,
    parent: Option<usize>,
    children: Vec<usize>,
    /// Names of entries a scan folded away: no id, but `has_entry` sees them.
    folded: Vec<OsString>,
}

/// A folder tree built by a test.
#[derive(Debug)]
pub(crate) struct FakeTree {
    nodes: Vec<Node>,
}

impl FakeTree {
    /// An empty tree whose root is a folder named `home`.
    pub(crate) fn new() -> Self {
        Self::rooted("home")
    }

    /// An empty tree whose root is a folder with this name.
    pub(crate) fn rooted(name: &str) -> Self {
        Self {
            nodes: vec![Node {
                name: OsString::from(name),
                folder: true,
                bytes: 0,
                modified: None,
                parent: None,
                children: Vec::new(),
                folded: Vec::new(),
            }],
        }
    }

    /// Add the folder `name` under `parent`; its bytes come from what it holds.
    pub(crate) fn folder(&mut self, parent: usize, name: &str) -> usize {
        self.push(parent, name, true, 0)
    }

    /// Add a file of `bytes` under `parent`.
    pub(crate) fn file(&mut self, parent: usize, name: &str, bytes: u64) -> usize {
        self.push(parent, name, false, bytes)
    }

    /// Record a file under `parent` that a scan folded away: it has no id,
    /// but [`UsageSource::has_entry`] still finds its name.
    pub(crate) fn folded(&mut self, parent: usize, name: &str) {
        self.nodes[parent].folded.push(OsString::from(name));
    }

    /// Set an entry's own modified time. A folder reports the newest time in
    /// its subtree, this one when it is newer than all of them.
    pub(crate) fn set_modified(&mut self, id: usize, modified: SystemTime) {
        self.nodes[id].modified = Some(modified);
    }

    fn push(&mut self, parent: usize, name: &str, folder: bool, bytes: u64) -> usize {
        let id = self.nodes.len();
        self.nodes.push(Node {
            name: OsString::from(name),
            folder,
            bytes,
            modified: None,
            parent: Some(parent),
            children: Vec::new(),
            folded: Vec::new(),
        });
        self.nodes[parent].children.push(id);
        id
    }

    fn total(&self, id: usize) -> u64 {
        let node = &self.nodes[id];
        node.children
            .iter()
            .fold(node.bytes, |sum, &child| sum + self.total(child))
    }

    fn newest(&self, id: usize) -> Option<SystemTime> {
        let node = &self.nodes[id];
        node.children
            .iter()
            .filter_map(|&child| self.newest(child))
            .chain(node.modified)
            .max()
    }
}

impl UsageSource for FakeTree {
    type Id = usize;

    fn root(&self) -> usize {
        0
    }

    fn name(&self, id: usize) -> &OsStr {
        self.nodes[id].name.as_os_str()
    }

    fn bytes(&self, id: usize) -> u64 {
        self.total(id)
    }

    fn is_folder(&self, id: usize) -> bool {
        self.nodes[id].folder
    }

    fn children(&self, id: usize) -> Vec<usize> {
        self.nodes[id].children.clone()
    }

    fn parent(&self, id: usize) -> Option<usize> {
        self.nodes[id].parent
    }

    fn has_entry(&self, id: usize, name: &str) -> bool {
        let node = &self.nodes[id];
        let wanted = OsStr::new(name);
        node.children
            .iter()
            .any(|&child| self.nodes[child].name.as_os_str() == wanted)
            || node.folded.iter().any(|entry| entry.as_os_str() == wanted)
    }

    fn modified(&self, id: usize) -> Option<SystemTime> {
        self.newest(id)
    }
}
