//! Recursive search by file name (and optionally content), read-only.
//!
//! [`search`] walks a folder breadth-first, so shallow matches stream out
//! first, and reports the entries whose display name matches the query: by
//! default a case-insensitive substring, the same rule as the folder filter;
//! [`QueryOptions`] make it case-sensitive, a regular expression, and let a
//! file also match by one of its lines (see [`super::search_match`]). It never changes
//! anything on disk and never follows a symlinked folder (a link is a result
//! when its own name matches, but nothing is searched through it), so a link
//! loop cannot trap it. By default it enters what disk usage counts (see
//! [`super::btrfs`]): the root's filesystem and its btrfs subvolumes, not
//! other drives, virtual filesystems or snapshots. It also skips what the
//! listing hides.
//!
//! The walk is blocking and meant for a thread of its own: it checks a
//! cancel flag before every entry, hands matches over in batches (a full
//! batch, or whatever was found when [`BATCH_INTERVAL`] passed) and stops at
//! a cap.

use std::collections::{HashSet, VecDeque};
use std::ffi::OsString;
use std::fs::{self, Metadata};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::Entry;
use super::btrfs::{Boundary, Excluded, Probe};
use super::fs::{build_entry, read_hidden_names};
use super::ops::is_transfer_temp;
pub use super::search_match::QueryOptions;
use super::search_match::{Matcher, Scan, scan_file};

/// The most matches one search reports; the view says it stopped there.
pub const MAX_RESULTS: usize = 10_000;
/// Matches handed over at once, at most.
pub const BATCH_SIZE: usize = 200;
/// How long found matches wait for a full batch.
pub const BATCH_INTERVAL: Duration = Duration::from_millis(100);

/// How many entries pass between two looks at the clock.
const CLOCK_EVERY: usize = 64;

/// The device a folder is on, from its path and its own (not followed)
/// metadata. Injectable so the device boundary is testable on one device.
pub type DeviceOf = fn(&Path, &Metadata) -> u64;

fn metadata_device(_path: &Path, meta: &Metadata) -> u64 {
    meta.dev()
}

/// What to search for and how far to go.
#[derive(Clone, Debug)]
pub struct SearchOptions {
    /// The text (or regular expression) a name must match. Empty finds
    /// nothing, and so does an invalid regular expression.
    pub query: String,
    /// How the query is read: case, regular expression, contents.
    pub query_options: QueryOptions,
    /// Skip dotfiles and the names a folder's `.hidden` file lists, and do
    /// not enter them: the rule of the folder listing.
    pub hide_hidden: bool,
    /// Enter every folder: other drives, virtual filesystems and snapshots
    /// too. Otherwise they only match by name.
    pub cross_devices: bool,
    /// Stop after this many matches.
    pub cap: usize,
    /// Matches handed over at once, at most.
    pub batch_size: usize,
}

impl SearchOptions {
    /// Hidden entries skipped, the root's filesystem only, [`MAX_RESULTS`]
    /// matches in batches of [`BATCH_SIZE`].
    #[must_use]
    pub fn new(query: impl Into<String>) -> Self {
        Self {
            query: query.into(),
            query_options: QueryOptions::default(),
            hide_hidden: true,
            cross_devices: false,
            cap: MAX_RESULTS,
            batch_size: BATCH_SIZE,
        }
    }
}

/// How a search ended.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SearchSummary {
    /// The matches handed over.
    pub found: usize,
    /// A match past the cap exists: the list stops at the cap.
    pub capped: bool,
    /// The cancel flag stopped the walk.
    pub cancelled: bool,
    /// Folders that could not be read (permissions, vanished): counted, the
    /// search goes on.
    pub unreadable_dirs: usize,
    /// Folders on another drive or in a snapshot, met and left out. Virtual
    /// filesystems are not counted.
    pub excluded_dirs: usize,
}

/// Searches `root` and its subfolders for [`SearchOptions::query`], handing
/// the matches to `emit` in batches, shallow ones first. See the module
/// docs.
pub fn search(
    root: &Path,
    options: &SearchOptions,
    cancel: &AtomicBool,
    emit: impl FnMut(Vec<Entry>),
) -> SearchSummary {
    search_with_device(root, options, metadata_device, cancel, emit)
}

/// [`search`] with another way to tell which device a folder is on.
pub fn search_with_device(
    root: &Path,
    options: &SearchOptions,
    device_of: DeviceOf,
    cancel: &AtomicBool,
    emit: impl FnMut(Vec<Entry>),
) -> SearchSummary {
    search_with_probe(root, options, Probe::system(device_of), cancel, emit)
}

/// [`search`] against another view of the devices and mounts.
fn search_with_probe(
    root: &Path,
    options: &SearchOptions,
    probe: Probe,
    cancel: &AtomicBool,
    emit: impl FnMut(Vec<Entry>),
) -> SearchSummary {
    // An invalid pattern runs nothing; the caller reports the error.
    let matcher =
        Matcher::new(&options.query, options.query_options).unwrap_or_else(|_| Matcher::nothing());
    let mut walk = Walk {
        matcher,
        options,
        cancel,
        emit,
        batch: Vec::new(),
        last_flush: Instant::now(),
        since_clock: 0,
        summary: SearchSummary::default(),
    };
    if !walk.matcher.is_empty() {
        walk.run(root, probe);
    }
    walk.flush();
    walk.summary
}

/// Why the walk stops early.
enum Stop {
    Cancelled,
    Capped,
}

struct Walk<'a, F: FnMut(Vec<Entry>)> {
    matcher: Matcher,
    options: &'a SearchOptions,
    cancel: &'a AtomicBool,
    emit: F,
    batch: Vec<Entry>,
    last_flush: Instant,
    since_clock: usize,
    summary: SearchSummary,
}

impl<F: FnMut(Vec<Entry>)> Walk<'_, F> {
    fn run(&mut self, root: &Path, probe: Probe) {
        let Ok(meta) = fs::metadata(root) else {
            self.summary.unreadable_dirs += 1;
            return;
        };
        let boundary = Boundary::new(root, probe);
        let device = boundary.device(root, &meta);
        let mut queue = VecDeque::from([(root.to_path_buf(), device)]);
        // A folder is read once, even when a bind mount shows it twice.
        let mut seen = HashSet::from([(meta.dev(), meta.ino())]);
        while let Some((dir, device)) = queue.pop_front() {
            if let Err(stop) = self.visit(&dir, device, &boundary, &mut queue, &mut seen) {
                match stop {
                    Stop::Cancelled => self.summary.cancelled = true,
                    Stop::Capped => self.summary.capped = true,
                }
                return;
            }
        }
    }

    /// One folder: its matches are reported and its subfolders queued.
    fn visit(
        &mut self,
        dir: &Path,
        dir_device: u64,
        boundary: &Boundary,
        queue: &mut VecDeque<(PathBuf, u64)>,
        seen: &mut HashSet<(u64, u64)>,
    ) -> Result<(), Stop> {
        self.tick()?;
        let Ok(reader) = fs::read_dir(dir) else {
            self.summary.unreadable_dirs += 1;
            return Ok(());
        };
        let mut items = Vec::new();
        let mut failed = false;
        let mut has_hidden_file = false;
        for item in reader {
            match item {
                Ok(item) => {
                    has_hidden_file |= item.file_name() == ".hidden";
                    items.push(item);
                }
                Err(_) => failed = true,
            }
        }
        if failed {
            self.summary.unreadable_dirs += 1;
        }
        let hidden_names = if self.options.hide_hidden && has_hidden_file {
            read_hidden_names(dir)
        } else {
            std::collections::BTreeSet::<OsString>::new()
        };
        for item in items {
            self.tick()?;
            let name = item.file_name();
            if is_transfer_temp(&name)
                || (self.options.hide_hidden
                    && (name.as_encoded_bytes().first() == Some(&b'.')
                        || hidden_names.contains(&name)))
            {
                continue;
            }
            let Ok(file_type) = item.file_type() else {
                continue;
            };
            // Only a real folder is entered, never a link to one; its
            // metadata is read before the entry is consumed below.
            let folder = if file_type.is_dir() {
                item.metadata().ok().map(|meta| (item.path(), meta))
            } else {
                None
            };
            let by_name = self.matcher.is_match(&name.to_string_lossy());
            // Only a regular file (the listing's own lstat type, so never
            // through a link) is read, and only when its name did not match.
            let by_content = !by_name
                && self.options.query_options.contents
                && file_type.is_file()
                && match scan_file(&item.path(), &self.matcher, self.cancel) {
                    Scan::Found => true,
                    Scan::NotFound => false,
                    Scan::Cancelled => return Err(Stop::Cancelled),
                };
            if by_name || by_content {
                self.matched(item)?;
            }
            if let Some((path, meta)) = folder {
                let device = boundary.device(&path, &meta);
                let excluded = if self.options.cross_devices {
                    None
                } else {
                    boundary.excluded(&path, &meta, device, dir_device)
                };
                match excluded {
                    None => {
                        if seen.insert((meta.dev(), meta.ino())) {
                            queue.push_back((path, device));
                        }
                    }
                    Some(Excluded::OtherDrive | Excluded::Snapshot) => {
                        // A second view of a searched subvolume is no loss.
                        if !boundary.counted_elsewhere(&path, device) {
                            self.summary.excluded_dirs += 1;
                        }
                    }
                    Some(Excluded::System) => {}
                }
            }
        }
        Ok(())
    }

    fn matched(&mut self, item: fs::DirEntry) -> Result<(), Stop> {
        if self.summary.found + self.batch.len() >= self.options.cap {
            return Err(Stop::Capped);
        }
        // The entry as a folder listing builds it; one that cannot be
        // described is left out rather than shown half-known.
        let Ok(mut entry) = build_entry(item) else {
            return Ok(());
        };
        entry.origin = entry.path.parent().map(Path::to_path_buf);
        self.batch.push(entry);
        if self.batch.len() >= self.options.batch_size.max(1) {
            self.flush();
        }
        Ok(())
    }

    /// Before each entry: the cancel flag, and a late batch goes out.
    fn tick(&mut self) -> Result<(), Stop> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(Stop::Cancelled);
        }
        self.since_clock += 1;
        if self.since_clock >= CLOCK_EVERY {
            self.since_clock = 0;
            if self.last_flush.elapsed() >= BATCH_INTERVAL {
                self.flush();
            }
        }
        Ok(())
    }

    fn flush(&mut self) {
        self.last_flush = Instant::now();
        if self.batch.is_empty() {
            return;
        }
        let batch = std::mem::take(&mut self.batch);
        self.summary.found += batch.len();
        (self.emit)(batch);
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use std::collections::BTreeSet;
    use std::os::unix::fs::symlink;

    use super::super::places::MountInfo;
    use super::*;

    const VOLUME: (u32, u32) = (0, 39);

    /// The fake filesystem a folder starts, by its name.
    fn filesystem(name: &std::ffi::OsStr) -> Option<u64> {
        [
            "home_hit",
            "@home",
            "srv_hit",
            "monday_hit",
            "drive_hit",
            "proc_hit",
        ]
        .iter()
        .position(|known| name == *known)
        // `@home` is a second view of `home_hit`: the same device.
        .map(|index| if index == 1 { 1 } else { index as u64 + 1 })
    }

    fn fake_device(path: &Path, meta: &Metadata) -> u64 {
        let offset = path
            .components()
            .rev()
            .find_map(|part| filesystem(part.as_os_str()));
        meta.dev() + offset.unwrap_or(0)
    }

    fn fake_inode(path: &Path, meta: &Metadata) -> u64 {
        match path.file_name().and_then(filesystem) {
            Some(1..=4) => 256,
            _ => meta.ino(),
        }
    }

    struct Scratch(PathBuf);

    impl Scratch {
        /// A btrfs root with a mounted and a nested subvolume, a second view
        /// of the mounted one, a snapshot, another drive and `proc`.
        fn new(tag: &str) -> std::io::Result<Self> {
            let dir = std::env::temp_dir().join(format!(
                "fileflux-search-boundary-{tag}-{}",
                std::process::id()
            ));
            fs::create_dir_all(&dir)?;
            let scratch = Self(fs::canonicalize(dir)?);
            for folder in [
                "home_hit",
                "home_hit/deep",
                "top/@home",
                "srv_hit",
                "monday_hit",
                "drive_hit",
                "proc_hit",
            ] {
                let folder = scratch.root().join(folder);
                fs::create_dir_all(&folder)?;
                fs::write(folder.join("inside_hit"), b"x")?;
            }
            Ok(scratch)
        }

        fn root(&self) -> PathBuf {
            self.0.join("root")
        }

        fn probe(&self) -> Probe {
            let mount = |point: PathBuf, fs_type: &str, device| MountInfo {
                point,
                device,
                fs_type: fs_type.into(),
                source: "/dev/fake".into(),
                read_only: false,
            };
            Probe {
                device_of: fake_device,
                inode_of: fake_inode,
                read_only: |path| path.ends_with("monday_hit"),
                mounts: vec![
                    mount("/".into(), "btrfs", VOLUME),
                    mount(self.root().join("home_hit"), "btrfs", VOLUME),
                    mount(self.root().join("drive_hit"), "vfat", (8, 1)),
                    mount(self.root().join("proc_hit"), "proc", (0, 5)),
                ],
            }
        }

        fn search(&self, root: &Path, cross_devices: bool) -> (BTreeSet<String>, SearchSummary) {
            let mut options = SearchOptions::new("hit");
            options.cross_devices = cross_devices;
            let mut found = BTreeSet::new();
            let summary = search_with_probe(
                root,
                &options,
                self.probe(),
                &AtomicBool::new(false),
                |batch| {
                    found.extend(batch.into_iter().filter_map(|entry| {
                        let relative = entry.path.strip_prefix(root).ok()?;
                        Some(relative.to_string_lossy().into_owned())
                    }));
                },
            );
            (found, summary)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).ok();
        }
    }

    #[test]
    fn subvolumes_of_the_root_filesystem_are_searched() -> std::io::Result<()> {
        let scratch = Scratch::new("subvolumes")?;
        let (found, _) = scratch.search(&scratch.root(), false);
        for path in [
            "home_hit/inside_hit",
            "home_hit/deep/inside_hit",
            "srv_hit/inside_hit",
        ] {
            assert!(found.contains(path), "{path} in {found:?}");
        }
        Ok(())
    }

    #[test]
    fn other_drives_and_snapshots_match_by_name_and_are_counted() -> std::io::Result<()> {
        let scratch = Scratch::new("excluded")?;
        let (found, summary) = scratch.search(&scratch.root(), false);
        for folder in ["drive_hit", "monday_hit"] {
            assert!(found.contains(folder), "{folder} matches by name");
            assert!(!found.contains(&format!("{folder}/inside_hit")), "{folder}");
        }
        assert_eq!(summary.excluded_dirs, 2);
        Ok(())
    }

    #[test]
    fn a_virtual_filesystem_is_neither_entered_nor_counted() -> std::io::Result<()> {
        let scratch = Scratch::new("virtual")?;
        fs::remove_dir_all(scratch.root().join("drive_hit"))?;
        fs::remove_dir_all(scratch.root().join("monday_hit"))?;
        let (found, summary) = scratch.search(&scratch.root(), false);
        assert!(found.contains("proc_hit"));
        assert!(!found.contains("proc_hit/inside_hit"));
        assert_eq!(summary.excluded_dirs, 0);
        Ok(())
    }

    #[test]
    fn a_subvolume_visible_twice_is_searched_once_and_not_counted() -> std::io::Result<()> {
        let scratch = Scratch::new("twice")?;
        let (found, summary) = scratch.search(&scratch.root(), false);
        assert!(found.contains("home_hit/inside_hit"));
        assert!(!found.contains("top/@home/inside_hit"), "{found:?}");
        assert_eq!(summary.excluded_dirs, 2, "the drive and the snapshot only");
        Ok(())
    }

    #[test]
    fn cross_devices_enters_everything_and_counts_nothing() -> std::io::Result<()> {
        let scratch = Scratch::new("cross")?;
        let (found, summary) = scratch.search(&scratch.root(), true);
        for folder in ["top/@home", "monday_hit", "drive_hit", "proc_hit"] {
            assert!(found.contains(&format!("{folder}/inside_hit")), "{folder}");
        }
        assert_eq!(summary.excluded_dirs, 0);
        Ok(())
    }

    #[test]
    fn a_symlinked_root_is_searched_like_the_folder_it_names() -> std::io::Result<()> {
        let scratch = Scratch::new("rootlink")?;
        let link = scratch.0.join("link");
        symlink(scratch.root(), &link)?;
        let through_link = scratch.search(&link, false);
        assert_eq!(through_link, scratch.search(&scratch.root(), false));
        assert!(through_link.0.contains("home_hit/inside_hit"));
        Ok(())
    }
}
