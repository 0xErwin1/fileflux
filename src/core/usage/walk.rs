//! The parallel walk of one analysis: one rayon scope on a dedicated pool of
//! at most [`MAX_THREADS`] threads, one task per folder, and a pending counter
//! per folder that starts at one (its own scan) and is raised for every
//! subfolder before its task is spawned, so a folder is complete when its last
//! subfolder lands.
//!
//! A task reads its folder, publishes the folder's own totals to the streamed
//! row of its top-level child, stores the folder in the arena and spawns the
//! subfolders. The arena is shared, so a task's writes are short and only for
//! its own folder (the subfolders are allocated in one contiguous run, which
//! is what lets a node name its children by their first index and their
//! count). The totals themselves are aggregated afterwards, in one bottom-up
//! pass over the arena, so they never depend on the order the threads finished
//! in.
//!
//! Which of several names of one inode carries its bytes does depend on the
//! order: the first entry a thread meets claims the `(device, inode)` pair in
//! the shared set, and the others count as items with no bytes.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fs::Metadata;
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use rayon::{Scope, ThreadPoolBuilder};

use super::arena::{Arena, FolderScan, ScanDir, ScanFile};
use super::{
    DeviceOf, MARKER_NAMES, MAX_FILES_PER_FOLDER, NodeId, Partial, PartialRow, UsageEnd,
    UsageProgress, UsageTree,
};
use crate::core::du;

/// The most threads one analysis uses, whatever the machine has.
const MAX_THREADS: usize = 16;

/// Analyzes `root` into an arena, publishing the per-child totals to
/// `progress`. `None` from a scan means the cancel flag was raised.
pub(super) fn analyze(
    root: &Path,
    device_of: DeviceOf,
    cancel: &AtomicBool,
    progress: &UsageProgress,
) -> io::Result<UsageEnd> {
    let meta = std::fs::symlink_metadata(root)?;
    let own = du::allocated_bytes(&meta);
    progress.start(own);
    let name = root
        .file_name()
        .map_or_else(|| root.as_os_str().to_owned(), OsStr::to_owned);
    let mut arena = Arena::default();
    arena.new_root(&name, own_blocks(&meta), modified_ns(&meta));
    let walker = Walker {
        device_of,
        device: device_of(root, &meta),
        cancel,
        progress,
        seen: Mutex::new(HashSet::new()),
        arena: Mutex::new(arena),
    };
    if meta.is_dir() {
        let Some(top) = walker.scan(UsageTree::ROOT, root) else {
            return Ok(UsageEnd::Cancelled);
        };
        let first_row = walker.publish_top(&top);
        if !top.dirs.is_empty() {
            walker.walk_children(&top.dirs, first_row);
            if cancel.load(Ordering::Relaxed) {
                return Ok(UsageEnd::Cancelled);
            }
        }
    }
    Ok(UsageEnd::Done(walker.finish(root)))
}

/// What reading one folder counted.
#[derive(Debug, Default)]
struct Scanned {
    /// The blocks of the folder's entries (its own block is already in the row).
    bytes: u64,
    items: u64,
    incomplete: bool,
    /// The subfolders, with the path of their task.
    dirs: Vec<(NodeId, PathBuf)>,
}

/// One folder while the walk runs.
#[derive(Debug)]
struct Folder {
    id: NodeId,
    /// The streamed row of the top-level folder this one belongs to.
    row: usize,
    /// This folder's own scan plus one per subfolder still walking.
    pending: AtomicUsize,
    parent: Option<Arc<Self>>,
}

struct Walker<'a> {
    device_of: DeviceOf,
    device: u64,
    cancel: &'a AtomicBool,
    progress: &'a UsageProgress,
    /// The `(device, inode)` pairs already counted.
    seen: Mutex<HashSet<(u64, u64)>>,
    arena: Mutex<Arena>,
}

impl Walker<'_> {
    /// Walks every top-level folder, one task each, on a pool of its own.
    /// When the system refuses the threads of that pool, the walk still runs,
    /// on rayon's global pool.
    fn walk_children(&self, dirs: &[(NodeId, PathBuf)], first_row: usize) {
        let threads = std::thread::available_parallelism()
            .map_or(1, usize::from)
            .clamp(1, MAX_THREADS);
        let walk = || {
            rayon::scope(|scope| {
                for (offset, (id, path)) in dirs.iter().enumerate() {
                    let folder = Arc::new(Folder {
                        id: *id,
                        row: first_row.saturating_add(offset),
                        pending: AtomicUsize::new(1),
                        parent: None,
                    });
                    let path = path.clone();
                    scope.spawn(move |scope| self.child(scope, folder, path));
                }
            });
        };
        match ThreadPoolBuilder::new().num_threads(threads).build() {
            Ok(pool) => pool.install(walk),
            Err(error) => {
                log::warn!("disk usage: no thread pool of its own ({error}); using the global one");
                walk();
            }
        }
    }

    /// Reads one folder, publishes its totals, spawns its subfolders and lands.
    fn child<'scope>(&'scope self, scope: &Scope<'scope>, folder: Arc<Folder>, path: PathBuf) {
        if let Some(scanned) = self.scan(folder.id, &path) {
            self.progress
                .add(folder.row, scanned.bytes, scanned.items, scanned.incomplete);
            // Every subfolder's count is raised before its task is spawned, so
            // the folder's own sentinel below is the last one to go.
            folder
                .pending
                .fetch_add(scanned.dirs.len(), Ordering::AcqRel);
            for (id, path) in scanned.dirs {
                let child = Arc::new(Folder {
                    id,
                    row: folder.row,
                    pending: AtomicUsize::new(1),
                    parent: Some(Arc::clone(&folder)),
                });
                scope.spawn(move |scope| self.child(scope, child, path));
            }
        }
        land(folder, self);
    }

    /// Reads one folder and stores it in the arena. `None` when cancelled.
    fn scan(&self, dir: NodeId, path: &Path) -> Option<Scanned> {
        let entries = match std::fs::read_dir(path) {
            Ok(entries) => entries,
            Err(error) => {
                log::debug!("usage of {}: skipped, {error}", path.display());
                self.mark_incomplete(dir);
                return Some(Scanned {
                    incomplete: true,
                    ..Scanned::default()
                });
            }
        };
        let mut scan = FolderScan {
            modified_ns: i64::MIN,
            ..FolderScan::default()
        };
        let mut scanned = Scanned::default();
        for entry in entries {
            if self.cancel.load(Ordering::Relaxed) {
                return None;
            }
            // `DirEntry::metadata` is an lstat: a link is never followed.
            let (entry_path, meta, name) = match entry.and_then(|entry| {
                let meta = entry.metadata()?;
                Ok((entry.path(), meta, entry.file_name()))
            }) {
                Ok(found) => found,
                Err(error) => {
                    log::debug!("usage of {}: entry skipped, {error}", path.display());
                    scanned.incomplete = true;
                    continue;
                }
            };
            if (self.device_of)(&entry_path, &meta) != self.device {
                continue; // a mount below the folder belongs to another volume
            }
            let bytes = self.take_blocks(&meta);
            scanned.bytes = scanned.bytes.saturating_add(bytes);
            scanned.items = scanned.items.saturating_add(1);
            scan.markers |= marker_bit(&name);
            let modified = modified_ns(&meta);
            scan.modified_ns = scan.modified_ns.max(modified);
            if meta.is_dir() {
                scan.dirs.push(ScanDir {
                    name,
                    path: entry_path,
                    own_blocks: own_blocks(&meta),
                    modified_ns: modified,
                });
            } else {
                scan.files.push(ScanFile { name, bytes });
            }
        }
        scan.files
            .sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.name.cmp(&b.name)));
        if scan.files.len() > MAX_FILES_PER_FOLDER {
            let folded = scan.files.split_off(MAX_FILES_PER_FOLDER);
            scan.other_count = folded.len() as u64;
            scan.other_bytes = folded.iter().map(|file| file.bytes).sum();
        }
        scan.incomplete = scanned.incomplete;
        let mut arena = self.arena.lock().unwrap_or_else(PoisonError::into_inner);
        let dirs = arena.store_scan(dir, &mut scan);
        drop(arena);
        Some(Scanned { dirs, ..scanned })
    }

    /// The root's streamed rows: its kept files, then one per top-level folder
    /// with the folder's own block already counted. Returns the index of the
    /// first folder row.
    fn publish_top(&self, top: &Scanned) -> usize {
        let (rows, first_row, other_files, other_bytes, own) = {
            let arena = self.arena.lock().unwrap_or_else(PoisonError::into_inner);
            let mut rows: Vec<PartialRow> = arena
                .files(UsageTree::ROOT)
                .iter()
                .map(|file| PartialRow {
                    name: arena.name(file.name).to_owned(),
                    is_folder: false,
                    bytes: file.bytes,
                    items: 0,
                    incomplete: false,
                    done: true,
                })
                .collect();
            let first_row = rows.len();
            for (id, _) in &top.dirs {
                let (name, bytes) = match arena.node(*id) {
                    Some(node) => (arena.name(node.name()).to_owned(), node.own_bytes()),
                    None => (OsString::new(), 0),
                };
                rows.push(PartialRow {
                    name,
                    is_folder: true,
                    bytes,
                    items: 0,
                    incomplete: false,
                    done: false,
                });
            }
            let (other_files, other_bytes, own) = match arena.node(UsageTree::ROOT) {
                Some(node) => (node.other_count(), node.other_bytes(), node.own_bytes()),
                None => (0, 0, 0),
            };
            (rows, first_row, other_files, other_bytes, own)
        };
        self.progress.begin(Partial {
            rows,
            other_files,
            other_bytes,
            bytes: own.saturating_add(top.bytes),
            items: top.items,
            incomplete: top.incomplete,
        });
        first_row
    }

    /// The allocated bytes of one inode, once per `(device, inode)`.
    fn take_blocks(&self, meta: &Metadata) -> u64 {
        if let Some(key) = du::hard_link_key(meta) {
            let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
            if !seen.insert(key) {
                return 0;
            }
        }
        du::allocated_bytes(meta)
    }

    fn mark_incomplete(&self, id: NodeId) {
        self.arena
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .mark_incomplete(id);
    }

    /// Finishes the arena and hands it to the tree.
    fn finish(self, root: &Path) -> UsageTree {
        let mut arena = self
            .arena
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner);
        arena.finish();
        UsageTree::from_arena(root.to_path_buf(), arena)
    }
}

/// Releases one of `folder`'s pending counts, and lands it in its parent when
/// it was the last: a folder whose counter reached zero is complete, and its
/// top-level child's streamed row is final.
fn land(folder: Arc<Folder>, walker: &Walker<'_>) {
    let mut folder = folder;
    loop {
        if folder.pending.fetch_sub(1, Ordering::AcqRel) != 1 {
            return;
        }
        let parent = folder.parent.clone();
        match parent {
            Some(parent) => folder = parent,
            None => {
                // A cancelled walk leaves its rows unfinished, as a stopped
                // sequence walk did.
                if !walker.cancel.load(Ordering::Relaxed) {
                    walker.progress.done(folder.row);
                }
                return;
            }
        }
    }
}

/// The flag bit of the [`MARKER_NAMES`] entry `name` is, 0 for any other name.
fn marker_bit(name: &OsStr) -> u32 {
    let bytes = name.as_bytes();
    MARKER_NAMES
        .iter()
        .position(|marker| marker.as_bytes() == bytes)
        .map_or(0, |index| 1 << index)
}

/// The folder's own allocated blocks (`st_blocks`).
fn own_blocks(meta: &Metadata) -> u32 {
    u32::try_from(meta.blocks()).unwrap_or(u32::MAX)
}

/// The modification time of one entry, in nanoseconds since the epoch.
fn modified_ns(meta: &Metadata) -> i64 {
    meta.mtime()
        .saturating_mul(1_000_000_000)
        .saturating_add(meta.mtime_nsec())
}
