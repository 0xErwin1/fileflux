//! The disk usage analyzer's model: one walk that measures every folder under
//! a root, so the view can rank the root's children at once and drilling into
//! a folder of the analysis costs nothing.
//!
//! The accounting rules are those of [`crate::core::du`] (and of
//! docs/roadmap.md): allocated blocks (`st_blocks * 512`), each
//! `(device, inode)` pair once across the whole analysis, symbolic links never
//! followed, no other filesystem and no btrfs snapshot entered (see
//! [`crate::core::btrfs`]; what is left out is recorded by name and reason), a
//! folder that cannot be read flagged incomplete.
//! The walk is blocking, so callers run it off the UI thread; it checks a
//! cancel flag per entry and streams the running per-child totals through
//! [`UsageProgress`].
//!
//! The walk itself is [`walk`]: one rayon scope per analysis on a pool of at
//! most sixteen threads, one task per folder, and a pending counter per folder
//! that starts at one (its own scan) and is raised for every subfolder before
//! that subfolder's task is spawned, so a folder is complete when its last
//! subfolder lands. The totals are then aggregated in one bottom-up pass over
//! the arena, which never depends on the order the threads finished in. Two
//! names of one inode cannot both carry its bytes; which one does depends on
//! the order the threads meet them, so the totals of two analyses of the same
//! tree are identical while the name a shared inode's bytes appear under may
//! differ.
//!
//! Memory is compact and bounded: a folder is one 64-byte [`arena::Node`] whose
//! name and whose files' names are interned in one shared pool
//! ([`names`]), the kept files of every folder live in one flat vector, and a
//! folder keeps only its [`MAX_FILES_PER_FOLDER`] largest files individually;
//! the rest are folded into one "other files" bucket that still counts toward
//! every total.

mod arena;
mod names;
mod tiles;
mod walk;

pub use tiles::UsageTiles;

#[cfg(test)]
pub(crate) mod tests;

use std::ffi::{OsStr, OsString};
use std::fs::Metadata;
use std::io;
use std::num::NonZeroU32;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use arena::{Arena, Node};

use super::btrfs::{Excluded, Probe};
use super::classify;

/// The device a folder is on, from its path and its own (not followed)
/// metadata. Injectable so the device boundary is testable on one device.
pub type DeviceOf = fn(&Path, &Metadata) -> u64;

fn metadata_device(_path: &Path, meta: &Metadata) -> u64 {
    meta.dev()
}

/// How many files one folder keeps individually; the others are folded into
/// its "other files" bucket.
pub const MAX_FILES_PER_FOLDER: usize = 200;

/// The entry names an analysis records directly in a folder, whatever else it
/// keeps: the build, package and version-control markers later passes look
/// for. [`UsageTree::has_entry`] answers only for these names.
pub const MARKER_NAMES: &[&str] = &[
    "Cargo.toml",
    "package.json",
    "pyproject.toml",
    "setup.py",
    "requirements.txt",
    "pyvenv.cfg",
    "go.mod",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
    "settings.gradle",
    "CMakeLists.txt",
    "Makefile",
    "meson.build",
    "build.zig",
    "mix.exs",
    "pubspec.yaml",
    "composer.json",
    "Gemfile",
    "Package.swift",
    "HEAD",
    "objects",
    "refs",
    ".git",
];

/// A folder of the analysis; the root is [`UsageTree::ROOT`].
///
/// An id is an index plus one into the tree's arena, so `Option<NodeId>` is
/// four bytes. An id the tree never handed out (or one whose folder was
/// [`UsageTree::remove`]d) reads as an empty folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NodeId(NonZeroU32);

impl NodeId {
    fn from_index(index: usize) -> Option<Self> {
        NonZeroU32::new(u32::try_from(index).ok()?.checked_add(1)?).map(Self)
    }

    /// The id of the node at `index`, saturating past the four billionth node.
    fn id_of(index: u32) -> Self {
        Self(NonZeroU32::new(index.saturating_add(1)).unwrap_or(NonZeroU32::MIN))
    }

    fn index(self) -> usize {
        // Stored plus one, so the subtraction cannot underflow.
        (self.0.get() - 1) as usize
    }
}

/// One child of a folder: a subfolder, a kept file or the folded bucket.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    Folder(NodeId),
    /// `index` into the folder's kept files (largest first); valid until the
    /// next [`UsageTree::remove`].
    File {
        dir: NodeId,
        index: usize,
    },
    /// The files of `dir` that are not kept individually.
    OtherFiles(NodeId),
}

/// One ranked row: what the list and the status line show.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub item: Item,
    pub name: OsString,
    /// The path of the item; of the folder itself for the bucket.
    pub path: PathBuf,
    /// Allocated bytes, hard links counted once.
    pub bytes: u64,
    /// Entries below a folder (files and folders), the file count of the
    /// bucket, 0 for a file.
    pub items: u64,
    /// Something below could not be read, so the size is a lower bound.
    pub incomplete: bool,
    /// `bytes` over the total of the folder being ranked, 0 to 1.
    pub share: f32,
}

impl Row {
    #[must_use]
    pub fn is_folder(&self) -> bool {
        matches!(self.item, Item::Folder(_))
    }

    /// A row that names a real path (the bucket does not).
    #[must_use]
    pub fn is_real(&self) -> bool {
        !matches!(self.item, Item::OtherFiles(_))
    }
}

/// What [`UsageTree::remove`] took out of the totals.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Removed {
    pub bytes: u64,
    /// The item itself and everything below it.
    pub items: u64,
}

/// The finished analysis of a root.
#[derive(Clone, Debug)]
pub struct UsageTree {
    root: PathBuf,
    arena: Arena,
    estimate: bool,
    /// The measured bytes of everything [`Self::remove`] took out.
    removed_bytes: u64,
}

impl UsageTree {
    pub const ROOT: NodeId = NodeId(NonZeroU32::MIN);

    pub(crate) fn from_arena(root: PathBuf, arena: Arena) -> Self {
        Self {
            root,
            arena,
            estimate: false,
            removed_bytes: 0,
        }
    }

    /// The folder `id`; an id that is not in the tree reads as an empty folder.
    fn node(&self, id: NodeId) -> Option<&Node> {
        self.arena.node(id)
    }

    /// Own block plus everything below `dir`.
    #[must_use]
    pub fn total(&self, dir: NodeId) -> u64 {
        self.node(dir).map_or(0, |node| node.total())
    }

    /// The folder's own block, which no child row carries.
    #[must_use]
    pub fn own_bytes(&self, dir: NodeId) -> u64 {
        self.node(dir).map_or(0, |node| node.own_bytes())
    }

    /// Entries below `dir`.
    #[must_use]
    pub fn item_count(&self, dir: NodeId) -> u64 {
        self.node(dir).map_or(0, |node| node.items())
    }

    #[must_use]
    pub fn is_incomplete(&self, dir: NodeId) -> bool {
        self.node(dir).is_some_and(|node| node.is_incomplete())
    }

    /// The files of `dir` that are not kept individually.
    fn other_count(&self, dir: NodeId) -> u64 {
        self.node(dir).map_or(0, |node| node.other_count())
    }

    /// The totals were adjusted after a removal, not measured again.
    #[must_use]
    pub fn is_estimate(&self) -> bool {
        self.estimate
    }

    /// The measured bytes of what was removed since the analysis: the
    /// estimate of the space a cleanup freed (see [`Self::remove`]).
    #[must_use]
    pub fn removed_bytes(&self) -> u64 {
        self.removed_bytes
    }

    /// The folders of `dir` that were not entered, by name. They hold no bytes
    /// and are no items of it.
    #[must_use]
    pub fn excluded(&self, dir: NodeId) -> Vec<(&OsStr, Excluded)> {
        self.arena.excluded(dir).collect()
    }

    /// The name of `dir` as the disk has it; empty for an id the tree does not
    /// hold.
    #[must_use]
    pub fn name_of(&self, dir: NodeId) -> &OsStr {
        self.node(dir)
            .map_or_else(|| OsStr::new(""), |node| self.arena.name(node.name()))
    }

    /// The folder holding `dir`; `None` for the analysis root.
    #[must_use]
    pub fn parent_of(&self, dir: NodeId) -> Option<NodeId> {
        self.node(dir).and_then(|node| node.parent())
    }

    #[must_use]
    pub fn path_of(&self, dir: NodeId) -> PathBuf {
        let mut names = Vec::new();
        let mut at = self.node(dir);
        // The root's own name is not part of a path below it.
        while let Some(node) = at {
            let parent = node.parent();
            if parent.is_none() {
                break;
            }
            names.push(self.arena.name(node.name()));
            at = parent.and_then(|parent| self.node(parent));
        }
        let mut path = self.root.clone();
        path.extend(names.into_iter().rev());
        path
    }

    /// The folder of the analysis at `path`, when `path` is inside it.
    #[must_use]
    pub fn find(&self, path: &Path) -> Option<NodeId> {
        let relative = path.strip_prefix(&self.root).ok()?;
        let mut at = Self::ROOT;
        for part in relative.components() {
            let name = part.as_os_str();
            at = self.arena.children(at).find(|&child| {
                self.arena
                    .node(child)
                    .is_some_and(|node| self.arena.name(node.name()) == name)
            })?;
        }
        Some(at)
    }

    /// The children of `dir` with their bytes, largest first (ties by name),
    /// without the empty ones. The bucket comes last among equals.
    #[must_use]
    pub fn items(&self, dir: NodeId) -> Vec<(Item, u64)> {
        let Some(node) = self.node(dir) else {
            return Vec::new();
        };
        let mut items: Vec<(Item, u64)> = self
            .arena
            .children(dir)
            .map(|child| (Item::Folder(child), self.total(child)))
            .collect();
        items.extend(
            self.arena
                .files(dir)
                .iter()
                .enumerate()
                .map(|(index, file)| (Item::File { dir, index }, file.bytes)),
        );
        if node.other_count() > 0 {
            items.push((Item::OtherFiles(dir), node.other_bytes()));
        }
        items.sort_by(|(a, a_bytes), (b, b_bytes)| {
            b_bytes
                .cmp(a_bytes)
                .then_with(|| self.item_name(*a).cmp(self.item_name(*b)))
        });
        items
    }

    /// The subfolders and kept files of `dir`, without the folded bucket, in
    /// the order [`Self::items`] ranks them: largest first, ties by name.
    ///
    /// Named `child_items`, not `children`, on purpose: the analysis also
    /// answers [`classify::UsageSource::children`], which lists the subfolders
    /// as ids, and two methods of one name on one type would resolve silently
    /// to the wrong one.
    #[must_use]
    pub fn child_items(&self, dir: NodeId) -> Vec<Item> {
        self.items(dir)
            .into_iter()
            .map(|(item, _)| item)
            .filter(|item| !matches!(item, Item::OtherFiles(_)))
            .collect()
    }

    /// Whether `dir` directly contains an entry named `name`.
    ///
    /// Only the names of [`MARKER_NAMES`] are recorded during the walk, so any
    /// other name answers `false`; a marker that was folded into the "other
    /// files" bucket still answers `true`. The comparison is exact, and
    /// case-sensitive.
    #[must_use]
    pub fn has_entry(&self, dir: NodeId, name: &str) -> bool {
        let Some(index) = MARKER_NAMES.iter().position(|marker| *marker == name) else {
            return false;
        };
        self.node(dir).is_some_and(|node| node.has_marker(index))
    }

    /// The newest modification time among `dir` itself and everything below it,
    /// the files folded into the bucket included.
    #[must_use]
    pub fn modified(&self, dir: NodeId) -> Option<SystemTime> {
        Some(system_time_of(self.node(dir)?.modified_ns()))
    }

    /// The name of one item of a folder, as the disk has it; empty for the
    /// folded bucket, which names no single entry.
    #[must_use]
    pub fn item_name(&self, item: Item) -> &OsStr {
        match item {
            Item::Folder(id) => self
                .node(id)
                .map_or(OsStr::new(""), |node| self.arena.name(node.name())),
            Item::File { dir, index } => self
                .arena
                .file_name(dir, index)
                .unwrap_or_else(|| OsStr::new("")),
            Item::OtherFiles(_) => OsStr::new(""),
        }
    }

    /// The row of one item, ranked against `dir`'s total.
    #[must_use]
    pub fn row(&self, item: Item, bytes: u64, share_of: u64) -> Row {
        let share = if share_of == 0 {
            0.0
        } else {
            (bytes as f64 / share_of as f64).min(1.0) as f32
        };
        match item {
            Item::Folder(id) => Row {
                item,
                name: self.node(id).map_or_else(OsString::new, |node| {
                    self.arena.name(node.name()).to_owned()
                }),
                path: self.path_of(id),
                bytes,
                items: self.item_count(id),
                incomplete: self.is_incomplete(id),
                share,
            },
            Item::File { dir, index } => {
                let name = self
                    .arena
                    .file_name(dir, index)
                    .map_or_else(OsString::new, OsStr::to_owned);
                Row {
                    item,
                    path: self.path_of(dir).join(&name),
                    name,
                    bytes,
                    items: 0,
                    incomplete: false,
                    share,
                }
            }
            Item::OtherFiles(dir) => Row {
                item,
                name: OsString::from(format!("{} other files", self.other_count(dir))),
                path: self.path_of(dir),
                bytes,
                items: self.other_count(dir),
                incomplete: false,
                share,
            },
        }
    }

    /// The ranked rows of `dir`: largest first, each with its share of the
    /// total of `dir`.
    #[must_use]
    pub fn rows(&self, dir: NodeId) -> Vec<Row> {
        let total = self.total(dir);
        self.items(dir)
            .into_iter()
            .map(|(item, bytes)| self.row(item, bytes, total))
            .collect()
    }

    /// Takes the item at `path` out of the totals of every folder above it
    /// (after it was removed from disk) and marks the tree as an estimate:
    /// the bytes subtracted are the ones measured, which may differ from what
    /// the removal freed. `None` when `path` is not an item of the analysis
    /// (the root itself, a file folded into a bucket, another tree).
    pub fn remove(&mut self, path: &Path) -> Option<Removed> {
        let parent = self.find(path.parent()?)?;
        let name = path.file_name()?;
        let child = self.arena.children(parent).find(|&child| {
            self.arena
                .node(child)
                .is_some_and(|node| self.arena.name(node.name()) == name)
        });
        let removed = if let Some(child) = child {
            self.arena.detach_child(child);
            Removed {
                bytes: self.total(child),
                items: self.item_count(child).saturating_add(1),
            }
        } else {
            let at = self
                .arena
                .files(parent)
                .iter()
                .position(|file| self.arena.name(file.name) == name)?;
            let file = self.arena.remove_file(parent, at)?;
            Removed {
                bytes: file.bytes,
                items: 1,
            }
        };
        if let Some(marker) = MARKER_NAMES
            .iter()
            .position(|marker| OsStr::new(marker) == name)
        {
            // The entry that recorded the marker is gone from its folder.
            self.arena.clear_marker(parent, marker);
        }
        let items = u32::try_from(removed.items).unwrap_or(u32::MAX);
        let mut at = Some(parent);
        while let Some(id) = at {
            let Some(node) = self.arena.node_mut(id) else {
                break;
            };
            node.subtract(removed.bytes, items);
            at = node.parent();
        }
        self.estimate = true;
        self.removed_bytes = self.removed_bytes.saturating_add(removed.bytes);
        Some(removed)
    }
}

/// The analysis as a [`UsageSource`], so the classification, the findings and
/// the cleanup finder read a measured tree directly.
///
/// An id always names a folder: the analysis reaches a folder's files through
/// the folder, and nothing that classifies a tree needs a file as a node of
/// its own. [`Self::children`] therefore lists the subfolders, largest first.
impl classify::UsageSource for UsageTree {
    type Id = NodeId;

    fn root(&self) -> Self::Id {
        Self::ROOT
    }

    fn name(&self, id: Self::Id) -> &OsStr {
        self.name_of(id)
    }

    fn bytes(&self, id: Self::Id) -> u64 {
        self.total(id)
    }

    fn is_folder(&self, _id: Self::Id) -> bool {
        true
    }

    fn children(&self, id: Self::Id) -> Vec<Self::Id> {
        let mut children: Vec<NodeId> = self.arena.children(id).collect();
        children.sort_by(|left, right| {
            self.total(*right)
                .cmp(&self.total(*left))
                .then_with(|| self.name_of(*left).cmp(self.name_of(*right)))
        });
        children
    }

    fn parent(&self, id: Self::Id) -> Option<Self::Id> {
        self.parent_of(id)
    }

    fn has_entry(&self, id: Self::Id, name: &str) -> bool {
        Self::has_entry(self, id, name)
    }

    fn modified(&self, id: Self::Id) -> Option<SystemTime> {
        Self::modified(self, id)
    }
}

/// One child of the root while the walk runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartialRow {
    pub name: OsString,
    pub is_folder: bool,
    pub bytes: u64,
    pub items: u64,
    pub incomplete: bool,
    /// The walk of this child ended: the numbers are final.
    pub done: bool,
}

/// The per-child totals counted so far, for the streamed view.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Partial {
    /// The root's folders and its kept files, in the order found.
    pub rows: Vec<PartialRow>,
    /// The root's files that are not listed individually.
    pub other_files: u64,
    pub other_bytes: u64,
    /// The root's own block plus every child counted so far.
    pub bytes: u64,
    pub items: u64,
    pub incomplete: bool,
    /// The root's folders that are not entered.
    pub excluded: Vec<(OsString, Excluded)>,
    /// The cleanup candidates whose subtree the walk has finished, in the
    /// order they finished. Shared, so a snapshot of an unchanged list costs a
    /// reference count.
    pub candidates: Arc<Vec<StreamedCandidate>>,
}

/// A folder the cleanup finder recognises, reported by the walk the moment
/// its own subtree is fully measured, so its size is final. It is a topmost
/// candidate: nothing inside a streamed candidate is ever streamed itself,
/// as in [`crate::core::insights::cleanup_candidates`], whose list replaces
/// the streamed one when the walk ends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamedCandidate {
    /// Why its space can be had back.
    pub reclaim: classify::Reclaim,
    pub path: PathBuf,
    /// Allocated bytes of the whole subtree, hard links counted once.
    pub bytes: u64,
    /// Entries below it.
    pub items: u64,
    /// The newest modified time in the subtree.
    pub modified: Option<SystemTime>,
    /// The [`MARKER_NAMES`] the folder holding it has, as the walk recorded
    /// them.
    parent_markers: u32,
}

impl StreamedCandidate {
    /// A candidate whose folder is beside the entries named in `beside`
    /// (only [`MARKER_NAMES`] are kept, as in the walk).
    #[must_use]
    pub fn new(
        reclaim: classify::Reclaim,
        path: PathBuf,
        bytes: u64,
        items: u64,
        modified: Option<SystemTime>,
        beside: &[&str],
    ) -> Self {
        let parent_markers = MARKER_NAMES
            .iter()
            .enumerate()
            .filter(|(_, marker)| beside.contains(marker))
            .fold(0, |flags, (index, _)| flags | 1 << index);
        Self {
            reclaim,
            path,
            bytes,
            items,
            modified,
            parent_markers,
        }
    }

    /// Whether the folder holding the candidate has a direct entry named
    /// `name`; like [`UsageTree::has_entry`], only [`MARKER_NAMES`] answer.
    #[must_use]
    pub fn has_beside(&self, name: &str) -> bool {
        marker_in(self.parent_markers, name)
    }
}

/// A modification time stored as nanoseconds since the epoch.
fn system_time_of(nanos: i64) -> SystemTime {
    if nanos >= 0 {
        UNIX_EPOCH + Duration::from_nanos(nanos.unsigned_abs())
    } else {
        UNIX_EPOCH - Duration::from_nanos(nanos.unsigned_abs())
    }
}

/// Whether the marker flags `markers` hold the entry `name`.
fn marker_in(markers: u32, name: &str) -> bool {
    MARKER_NAMES
        .iter()
        .position(|marker| *marker == name)
        .is_some_and(|index| index < u32::BITS as usize && markers & (1 << index) != 0)
}

impl Partial {
    /// The rows largest first, as the final ranking will order them.
    #[must_use]
    pub fn ranked(&self) -> Vec<PartialRow> {
        let mut rows = self.rows.clone();
        rows.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.name.cmp(&b.name)));
        rows
    }
}

/// Running totals shared with the thread that shows them.
#[derive(Debug, Default)]
pub struct UsageProgress {
    partial: Mutex<Partial>,
    finished: AtomicBool,
}

impl UsageProgress {
    /// The totals counted so far.
    #[must_use]
    pub fn snapshot(&self) -> Partial {
        self.partial
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Whether the walk has returned (done, cancelled or failed).
    #[must_use]
    pub fn is_finished(&self) -> bool {
        self.finished.load(Ordering::Acquire)
    }

    fn update(&self, change: impl FnOnce(&mut Partial)) {
        change(&mut self.partial.lock().unwrap_or_else(PoisonError::into_inner));
    }

    /// The root's own block, before its children are known.
    pub(crate) fn start(&self, bytes: u64) {
        self.update(|partial| partial.bytes = bytes);
    }

    /// The root's rows, once it has been read.
    pub(crate) fn begin(&self, partial: Partial) {
        self.update(|current| *current = partial);
    }

    /// Adds what reading one folder of a top-level child counted.
    pub(crate) fn add(&self, row: usize, bytes: u64, items: u64, incomplete: bool) {
        self.update(|partial| {
            partial.bytes = partial.bytes.saturating_add(bytes);
            partial.items = partial.items.saturating_add(items);
            partial.incomplete |= incomplete;
            if let Some(row) = partial.rows.get_mut(row).filter(|row| row.is_folder) {
                row.bytes = row.bytes.saturating_add(bytes);
                row.items = row.items.saturating_add(items);
                row.incomplete |= incomplete;
            }
        });
    }

    /// A cleanup candidate's subtree was counted: its size is final.
    pub(crate) fn found(&self, candidate: StreamedCandidate) {
        self.update(|partial| Arc::make_mut(&mut partial.candidates).push(candidate));
    }

    /// The top-level child behind `row` was counted: its numbers are final.
    pub(crate) fn done(&self, row: usize) {
        self.update(|partial| {
            if let Some(row) = partial.rows.get_mut(row).filter(|row| row.is_folder) {
                row.done = true;
            }
        });
    }
}

/// How a walk ended.
#[derive(Debug)]
pub enum UsageEnd {
    Done(UsageTree),
    Cancelled,
}

/// Analyzes `root`, publishing the per-child totals to `progress`. Fails only
/// when `root` itself cannot be inspected; everything below it degrades to
/// an incomplete flag.
pub fn analyze(root: &Path, cancel: &AtomicBool, progress: &UsageProgress) -> io::Result<UsageEnd> {
    analyze_with_device(root, metadata_device, cancel, progress)
}

/// [`analyze`] with another way to tell which device a folder is on.
pub fn analyze_with_device(
    root: &Path,
    device_of: DeviceOf,
    cancel: &AtomicBool,
    progress: &UsageProgress,
) -> io::Result<UsageEnd> {
    analyze_with_probe(root, Probe::system(device_of), cancel, progress)
}

/// [`analyze`] against another view of the devices and mounts.
pub(crate) fn analyze_with_probe(
    root: &Path,
    probe: Probe,
    cancel: &AtomicBool,
    progress: &UsageProgress,
) -> io::Result<UsageEnd> {
    let result = walk::analyze(root, probe, cancel, progress);
    progress.finished.store(true, Ordering::Release);
    result
}
