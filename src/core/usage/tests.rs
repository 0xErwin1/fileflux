//! The tests of the usage analysis: the accounting rules, the streamed totals,
//! the compact arena and the parallel walk (shared by `usage_chart`'s tests
//! through [`run`] and [`Scratch`]).

#![allow(
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used
)]

use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::arena::Node;
use super::*;
use crate::core::btrfs::{Excluded, Probe};
use crate::core::du;
use crate::core::places::MountInfo;

static SEQ: AtomicU64 = AtomicU64::new(0);

pub(crate) struct Scratch(PathBuf);

impl Scratch {
    pub(crate) fn new(tag: &str) -> io::Result<Self> {
        let root = std::env::temp_dir().join(format!(
            "fileflux-usage-test-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&root)?;
        Ok(Self(root))
    }
    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Ok(entries) = fs::read_dir(&self.0) {
            for entry in entries.flatten() {
                fs::set_permissions(entry.path(), fs::Permissions::from_mode(0o755)).ok();
            }
        }
        fs::remove_dir_all(&self.0).ok();
    }
}

pub(crate) fn run(root: &Path) -> io::Result<UsageTree> {
    match analyze(root, &AtomicBool::new(false), &UsageProgress::default())? {
        UsageEnd::Done(tree) => Ok(tree),
        UsageEnd::Cancelled => Err(io::Error::other("cancelled")),
    }
}

fn blocks(path: &Path) -> io::Result<u64> {
    Ok(fs::symlink_metadata(path)?.blocks() * 512)
}

fn walked(path: &Path) -> io::Result<du::DiskUsage> {
    match du::walk(path, &AtomicBool::new(false), &du::Progress::default())? {
        du::WalkEnd::Done(usage) => Ok(usage),
        du::WalkEnd::Cancelled => Err(io::Error::other("cancelled")),
    }
}

fn named<'a>(rows: &'a [Row], name: &str) -> Option<&'a Row> {
    rows.iter().find(|row| row.name == name)
}

fn sample(root: &Path) -> io::Result<()> {
    fs::create_dir_all(root.join("a/deep"))?;
    fs::create_dir_all(root.join("b"))?;
    fs::write(root.join("top.bin"), vec![1u8; 30_000])?;
    fs::write(root.join("a/one.bin"), vec![1u8; 200_000])?;
    fs::write(root.join("a/deep/two.bin"), vec![2u8; 60_000])?;
    fs::write(root.join("b/three.bin"), vec![3u8; 90_000])?;
    Ok(())
}

/// Sets the modification time of a file or a folder.
fn touch(path: &Path, at: SystemTime) -> io::Result<()> {
    fs::File::open(path)?.set_times(fs::FileTimes::new().set_modified(at))
}

fn at(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(seconds)
}

#[test]
fn the_children_sum_to_the_root_and_match_the_single_folder_walk() -> io::Result<()> {
    let scratch = Scratch::new("sum")?;
    sample(scratch.path())?;
    let tree = run(scratch.path())?;
    let rows = tree.rows(UsageTree::ROOT);
    let children: u64 = rows.iter().map(|row| row.bytes).sum();
    assert_eq!(
        children + tree.own_bytes(UsageTree::ROOT),
        tree.total(UsageTree::ROOT)
    );
    let walk = walked(scratch.path())?;
    assert_eq!(tree.total(UsageTree::ROOT), walk.bytes);
    assert_eq!(tree.item_count(UsageTree::ROOT), walk.files + walk.folders);
    let a = named(&rows, "a").ok_or_else(|| io::Error::other("no row a"))?;
    assert_eq!(a.bytes, walked(&scratch.path().join("a"))?.bytes);
    assert_eq!(a.items, 3, "one.bin, deep and deep/two.bin");
    assert!(a.is_folder() && !a.incomplete);
    let top = named(&rows, "top.bin").ok_or_else(|| io::Error::other("no row top.bin"))?;
    assert_eq!(
        (top.bytes, top.items),
        (blocks(&scratch.path().join("top.bin"))?, 0)
    );
    Ok(())
}

#[test]
fn rows_are_ranked_largest_first_with_their_share_of_the_folder() -> io::Result<()> {
    let scratch = Scratch::new("rank")?;
    sample(scratch.path())?;
    let tree = run(scratch.path())?;
    let rows = tree.rows(UsageTree::ROOT);
    let sizes: Vec<u64> = rows.iter().map(|row| row.bytes).collect();
    let mut sorted = sizes.clone();
    sorted.sort_unstable_by(|a, b| b.cmp(a));
    assert_eq!(sizes, sorted);
    assert_eq!(rows[0].name, "a", "a holds 260 kB, the rest less");
    let total = tree.total(UsageTree::ROOT) as f64;
    for row in &rows {
        assert!((f64::from(row.share) - row.bytes as f64 / total).abs() < 1e-6);
        assert!(row.share > 0.0 && row.share <= 1.0);
    }
    let share_sum: f32 = rows.iter().map(|row| row.share).sum();
    assert!(share_sum <= 1.0 + 1e-6);
    Ok(())
}

#[test]
fn a_hard_link_counts_once_across_children() -> io::Result<()> {
    let scratch = Scratch::new("hard")?;
    let root = scratch.path();
    fs::create_dir_all(root.join("a"))?;
    fs::create_dir_all(root.join("b"))?;
    fs::write(root.join("a/orig"), vec![7u8; 80_000])?;
    fs::hard_link(root.join("a/orig"), root.join("b/twin"))?;
    fs::hard_link(root.join("a/orig"), root.join("third"))?;
    let tree = run(root)?;
    let expected = blocks(root)?
        + blocks(&root.join("a"))?
        + blocks(&root.join("b"))?
        + blocks(&root.join("a/orig"))?;
    assert_eq!(tree.total(UsageTree::ROOT), expected);
    assert_eq!(tree.total(UsageTree::ROOT), walked(root)?.bytes);
    let rows = tree.rows(UsageTree::ROOT);
    let carriers = rows
        .iter()
        .filter(|row| row.is_folder() && row.bytes > blocks(&root.join("a")).unwrap_or(0))
        .count()
        + rows
            .iter()
            .filter(|row| !row.is_folder() && row.bytes > 0)
            .count();
    assert_eq!(carriers, 1, "exactly one name carries the inode's bytes");
    assert_eq!(
        tree.item_count(UsageTree::ROOT),
        5,
        "every name is still an item"
    );
    Ok(())
}

#[test]
fn symlinks_are_not_followed() -> io::Result<()> {
    let scratch = Scratch::new("links")?;
    let outside = Scratch::new("links-outside")?;
    fs::write(outside.path().join("big"), vec![3u8; 500_000])?;
    fs::create_dir(outside.path().join("dir"))?;
    fs::write(outside.path().join("dir/inner"), vec![3u8; 500_000])?;
    let root = scratch.path();
    symlink(outside.path().join("big"), root.join("to-file"))?;
    symlink(outside.path().join("dir"), root.join("to-dir"))?;
    symlink(root, root.join("loop"))?;
    let tree = run(root)?;
    assert_eq!(
        tree.total(UsageTree::ROOT),
        blocks(root)?
            + blocks(&root.join("to-file"))?
            + blocks(&root.join("to-dir"))?
            + blocks(&root.join("loop"))?
    );
    let rows = tree.rows(UsageTree::ROOT);
    assert!(
        rows.iter().all(|row| !row.is_folder()),
        "a link is not a folder"
    );
    assert_eq!(tree.find(&root.join("to-dir")), None);
    Ok(())
}

fn other_device(path: &Path, meta: &Metadata) -> u64 {
    if path.file_name().is_some_and(|name| name == "mnt") {
        meta.dev() + 1
    } else {
        meta.dev()
    }
}

#[test]
fn a_folder_on_another_device_is_skipped() -> io::Result<()> {
    let scratch = Scratch::new("device")?;
    let root = scratch.path();
    fs::create_dir_all(root.join("mnt"))?;
    fs::write(root.join("mnt/foreign"), vec![1u8; 100_000])?;
    fs::create_dir_all(root.join("home"))?;
    fs::write(root.join("home/mine"), vec![1u8; 10_000])?;
    let tree = match analyze_with_device(
        root,
        other_device,
        &AtomicBool::new(false),
        &UsageProgress::default(),
    )? {
        UsageEnd::Done(tree) => tree,
        UsageEnd::Cancelled => return Err(io::Error::other("cancelled")),
    };
    let rows = tree.rows(UsageTree::ROOT);
    assert!(named(&rows, "mnt").is_none(), "the mount is not a row");
    assert_eq!(
        tree.total(UsageTree::ROOT),
        blocks(root)? + blocks(&root.join("home"))? + blocks(&root.join("home/mine"))?
    );
    Ok(())
}

#[test]
fn an_unreadable_folder_flags_only_its_branch_and_the_ancestors() -> io::Result<()> {
    let scratch = Scratch::new("denied")?;
    let root = scratch.path();
    fs::create_dir_all(root.join("ok"))?;
    fs::create_dir_all(root.join("wrap/locked"))?;
    fs::write(root.join("ok/f"), vec![1u8; 20_000])?;
    fs::set_permissions(root.join("wrap/locked"), fs::Permissions::from_mode(0o000))?;
    if fs::read_dir(root.join("wrap/locked")).is_ok() {
        return Ok(()); // running as root: nothing is unreadable
    }
    let tree = run(root)?;
    let rows = tree.rows(UsageTree::ROOT);
    assert!(named(&rows, "wrap").is_some_and(|row| row.incomplete));
    assert!(named(&rows, "ok").is_some_and(|row| !row.incomplete));
    assert!(tree.is_incomplete(UsageTree::ROOT));
    Ok(())
}

#[test]
fn a_raised_cancel_flag_ends_the_walk_without_a_tree() -> io::Result<()> {
    let scratch = Scratch::new("cancel")?;
    sample(scratch.path())?;
    let progress = UsageProgress::default();
    let end = analyze(scratch.path(), &AtomicBool::new(true), &progress)?;
    assert!(matches!(end, UsageEnd::Cancelled));
    assert!(progress.is_finished());
    Ok(())
}

/// The flag [`cancel_after_a_few_entries`] raises, and how far it got.
static MID_CANCEL: AtomicBool = AtomicBool::new(false);
static MID_TICKS: AtomicUsize = AtomicUsize::new(0);

/// A device boundary that raises [`MID_CANCEL`] once the walk is underway,
/// which cancels the analysis in the middle of a parallel subtree.
fn cancel_after_a_few_entries(_path: &Path, meta: &Metadata) -> u64 {
    if MID_TICKS.fetch_add(1, Ordering::Relaxed) >= 8 {
        MID_CANCEL.store(true, Ordering::Relaxed);
    }
    meta.dev()
}

#[test]
fn a_cancel_raised_during_the_walk_stops_it() -> io::Result<()> {
    let scratch = Scratch::new("cancel-mid")?;
    let root = scratch.path();
    for index in 0..8 {
        fs::create_dir_all(root.join(format!("d{index}/inner")))?;
        fs::write(root.join(format!("d{index}/f")), vec![1u8; 20_000])?;
        fs::write(root.join(format!("d{index}/inner/g")), vec![2u8; 20_000])?;
    }
    MID_CANCEL.store(false, Ordering::Relaxed);
    MID_TICKS.store(0, Ordering::Relaxed);
    let progress = UsageProgress::default();
    let end = analyze_with_device(root, cancel_after_a_few_entries, &MID_CANCEL, &progress)?;
    assert!(matches!(end, UsageEnd::Cancelled), "the walk stopped early");
    assert!(progress.is_finished());
    let partial = progress.snapshot();
    assert!(
        partial.bytes < walked(root)?.bytes,
        "the cancelled walk did not count everything"
    );
    Ok(())
}

#[test]
fn a_missing_root_is_an_error() -> io::Result<()> {
    let scratch = Scratch::new("missing")?;
    let progress = UsageProgress::default();
    let error = analyze(
        &scratch.path().join("nope"),
        &AtomicBool::new(false),
        &progress,
    )
    .err()
    .map(|error| error.kind());
    assert_eq!(error, Some(io::ErrorKind::NotFound));
    assert!(progress.is_finished());
    Ok(())
}

#[test]
fn the_stream_ends_with_the_final_per_child_totals() -> io::Result<()> {
    let scratch = Scratch::new("stream")?;
    sample(scratch.path())?;
    let progress = UsageProgress::default();
    let end = analyze(scratch.path(), &AtomicBool::new(false), &progress)?;
    let UsageEnd::Done(tree) = end else {
        return Err(io::Error::other("cancelled"));
    };
    let partial = progress.snapshot();
    assert_eq!(partial.bytes, tree.total(UsageTree::ROOT));
    assert_eq!(partial.items, tree.item_count(UsageTree::ROOT));
    assert!(partial.rows.iter().all(|row| row.done));
    for row in tree.rows(UsageTree::ROOT) {
        let streamed = partial
            .rows
            .iter()
            .find(|candidate| candidate.name == row.name)
            .ok_or_else(|| io::Error::other("row not streamed"))?;
        assert_eq!((streamed.bytes, streamed.items), (row.bytes, row.items));
    }
    let ranked: Vec<u64> = partial.ranked().iter().map(|row| row.bytes).collect();
    assert!(ranked.windows(2).all(|pair| pair[0] >= pair[1]));
    Ok(())
}

#[test]
fn a_folder_inside_the_analysis_is_found_with_its_totals() -> io::Result<()> {
    let scratch = Scratch::new("cache")?;
    sample(scratch.path())?;
    let tree = run(scratch.path())?;
    let deep = scratch.path().join("a/deep");
    let id = tree
        .find(&deep)
        .ok_or_else(|| io::Error::other("deep not cached"))?;
    assert_eq!(tree.total(id), walked(&deep)?.bytes);
    assert_eq!(tree.path_of(id), deep);
    let rows = tree.rows(id);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].path, deep.join("two.bin"));
    assert!(
        (rows[0].share - 1.0).abs() < 0.2,
        "the file is nearly the whole folder"
    );
    assert_eq!(tree.find(scratch.path()), Some(UsageTree::ROOT));
    assert_eq!(tree.find(&scratch.path().join("a/nope")), None);
    assert_eq!(tree.find(Path::new("/elsewhere")), None);
    Ok(())
}

#[test]
fn a_folder_keeps_its_largest_files_and_folds_the_rest_into_a_bucket() -> io::Result<()> {
    let scratch = Scratch::new("fold")?;
    let root = scratch.path();
    let extra = 7;
    for index in 0..MAX_FILES_PER_FOLDER + extra {
        fs::write(root.join(format!("f{index:04}")), vec![1u8; 1_000])?;
    }
    fs::write(root.join("huge"), vec![1u8; 300_000])?;
    let tree = run(root)?;
    let rows = tree.rows(UsageTree::ROOT);
    assert_eq!(rows[0].name, "huge");
    let bucket = rows
        .iter()
        .find(|row| !row.is_real())
        .ok_or_else(|| io::Error::other("no bucket"))?;
    assert_eq!(bucket.items, (extra + 1) as u64);
    assert_eq!(rows.len(), MAX_FILES_PER_FOLDER + 1);
    assert_eq!(tree.total(UsageTree::ROOT), walked(root)?.bytes);
    Ok(())
}

#[test]
fn the_children_of_a_folder_are_the_folders_and_kept_files_without_the_bucket() -> io::Result<()> {
    let scratch = Scratch::new("children")?;
    let root = scratch.path();
    for index in 0..MAX_FILES_PER_FOLDER + 3 {
        fs::write(root.join(format!("f{index:04}")), vec![1u8; 1_000])?;
    }
    fs::create_dir(root.join("dir"))?;
    fs::write(root.join("dir/large"), vec![1u8; 200_000])?;
    let tree = run(root)?;
    let children = tree.child_items(UsageTree::ROOT);
    assert!(
        !children
            .iter()
            .any(|item| matches!(item, Item::OtherFiles(_))),
        "the folded bucket is not a child"
    );
    assert_eq!(children.len(), MAX_FILES_PER_FOLDER + 1);
    assert!(
        matches!(children.first(), Some(Item::Folder(_))),
        "largest first"
    );
    let ranked: Vec<Item> = tree
        .items(UsageTree::ROOT)
        .into_iter()
        .map(|(item, _)| item)
        .filter(|item| !matches!(item, Item::OtherFiles(_)))
        .collect();
    assert_eq!(children, ranked, "the same order as the ranking");
    let dir = tree
        .find(&root.join("dir"))
        .ok_or_else(|| io::Error::other("dir"))?;
    let inner = tree.child_items(dir);
    assert_eq!(inner.len(), 1, "the folder keeps its one file");
    assert!(matches!(inner[0], Item::File { .. }));
    Ok(())
}

#[test]
fn the_marker_names_are_the_ones_the_later_passes_look_for() {
    assert_eq!(
        MARKER_NAMES,
        &[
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
        ]
    );
}

#[test]
fn a_folded_entry_is_still_an_entry_of_its_folder() -> io::Result<()> {
    let scratch = Scratch::new("markers")?;
    let root = scratch.path();
    for index in 0..MAX_FILES_PER_FOLDER + 5 {
        fs::write(root.join(format!("pad{index:04}")), vec![1u8; 40_000])?;
    }
    // Small enough to be folded far beyond the kept 200.
    fs::write(root.join("Cargo.toml"), b"[package]")?;
    fs::create_dir_all(root.join("sub/.git"))?;
    fs::write(root.join("sub/HEAD"), b"ref: refs/heads/main")?;
    let tree = run(root)?;
    let rows = tree.rows(UsageTree::ROOT);
    assert!(
        !rows.iter().any(|row| row.name == "Cargo.toml"),
        "the marker itself is folded"
    );
    assert!(
        rows.iter().any(|row| !row.is_real()),
        "and counted in the bucket"
    );
    assert!(
        tree.has_entry(UsageTree::ROOT, "Cargo.toml"),
        "a folded marker is still recorded"
    );
    assert!(
        !tree.has_entry(UsageTree::ROOT, "cargo.toml"),
        "the match is exact"
    );
    assert!(!tree.has_entry(UsageTree::ROOT, "nope"));
    let sub = tree
        .find(&root.join("sub"))
        .ok_or_else(|| io::Error::other("sub"))?;
    assert!(tree.has_entry(sub, ".git"), "a folder can be a marker");
    assert!(tree.has_entry(sub, "HEAD"));
    assert!(!tree.has_entry(sub, "objects"));
    assert!(!tree.has_entry(sub, "refs"));
    let marker = root.join("sub/HEAD");
    let mut tree = tree;
    assert!(tree.remove(&marker).is_some());
    assert!(
        !tree.has_entry(sub, "HEAD"),
        "the marker went with the entry"
    );
    assert!(tree.has_entry(sub, ".git"), "the others stay");
    Ok(())
}

#[test]
fn modified_is_the_newest_time_of_the_folder_and_everything_below() -> io::Result<()> {
    let scratch = Scratch::new("modified")?;
    let root = scratch.path();
    fs::create_dir_all(root.join("a/b"))?;
    fs::write(root.join("a/old.bin"), vec![1u8; 4_000])?;
    fs::write(root.join("a/b/new.bin"), vec![1u8; 4_000])?;
    let old = at(1_000_000);
    let new = at(2_000_000);
    for folder in [root.to_path_buf(), root.join("a"), root.join("a/b")] {
        touch(&folder, old)?;
    }
    touch(&root.join("a/old.bin"), old)?;
    touch(&root.join("a/b/new.bin"), new)?;
    let tree = run(root)?;
    assert_eq!(tree.modified(UsageTree::ROOT), Some(new));
    let a = tree
        .find(&root.join("a"))
        .ok_or_else(|| io::Error::other("a"))?;
    assert_eq!(tree.modified(a), Some(new));
    let b = tree
        .find(&root.join("a/b"))
        .ok_or_else(|| io::Error::other("b"))?;
    assert_eq!(tree.modified(b), Some(new));
    assert_eq!(
        tree.modified(b),
        Some(fs::metadata(root.join("a/b/new.bin"))?.modified()?),
        "the same instant the disk reports"
    );
    Ok(())
}

#[test]
fn modified_counts_the_folded_files_too() -> io::Result<()> {
    let scratch = Scratch::new("modified-folded")?;
    let root = scratch.path();
    let packed = root.join("packed");
    fs::create_dir_all(&packed)?;
    for index in 0..MAX_FILES_PER_FOLDER + 2 {
        fs::write(packed.join(format!("f{index:04}")), vec![1u8; 2_000])?;
    }
    let old = at(1_000_000);
    let new = at(3_000_000);
    touch(root, old)?;
    touch(&packed, old)?;
    for entry in fs::read_dir(&packed)? {
        touch(&entry?.path(), old)?;
    }
    // The smallest file is folded into the bucket and is the newest.
    let folded = packed.join(format!("f{:04}", MAX_FILES_PER_FOLDER + 1));
    fs::write(&folded, b"x")?;
    touch(&folded, new)?;
    let tree = run(root)?;
    assert_eq!(
        tree.modified(UsageTree::ROOT),
        Some(new),
        "a folded file's time still counts"
    );
    Ok(())
}

#[test]
fn the_arena_node_stays_within_one_cache_line() {
    let size = std::mem::size_of::<Node>();
    assert!(size <= 64, "the arena node grew to {size} bytes");
}

#[test]
fn hard_links_across_parallel_subtrees_give_the_same_totals() -> io::Result<()> {
    let scratch = Scratch::new("hard-parallel")?;
    let root = scratch.path();
    fs::write(root.join("shared"), vec![9u8; 400_000])?;
    let mut expected = blocks(root)? + blocks(&root.join("shared"))?;
    for index in 0..8 {
        let dir = root.join(format!("d{index}"));
        fs::create_dir(&dir)?;
        fs::hard_link(root.join("shared"), dir.join("link"))?;
        fs::write(dir.join("own"), vec![1u8; 20_000])?;
        expected += blocks(&dir)? + blocks(&dir.join("own"))?;
    }
    let expected_items = 1 + 8 * 3;
    let walk = walked(root)?;
    assert_eq!(walk.bytes, expected);
    for attempt in 0..4 {
        let tree = run(root)?;
        assert_eq!(
            tree.total(UsageTree::ROOT),
            expected,
            "attempt {attempt}: the totals do not depend on the threads"
        );
        assert_eq!(tree.item_count(UsageTree::ROOT), expected_items);
    }
    Ok(())
}

#[test]
fn removing_an_item_subtracts_its_measured_size_from_every_ancestor() -> io::Result<()> {
    let scratch = Scratch::new("remove")?;
    sample(scratch.path())?;
    let mut tree = run(scratch.path())?;
    let root_total = tree.total(UsageTree::ROOT);
    let a = scratch.path().join("a");
    let a_id = tree.find(&a).ok_or_else(|| io::Error::other("a"))?;
    let a_total = tree.total(a_id);
    let a_items = tree.item_count(a_id);
    assert!(!tree.is_estimate());

    let deep = scratch.path().join("a/deep");
    let deep_total = tree.total(tree.find(&deep).ok_or_else(|| io::Error::other("deep"))?);
    let removed = tree
        .remove(&deep)
        .ok_or_else(|| io::Error::other("not removed"))?;
    assert_eq!(
        removed,
        Removed {
            bytes: deep_total,
            items: 2
        }
    );
    assert_eq!(tree.total(a_id), a_total - deep_total);
    assert_eq!(tree.total(UsageTree::ROOT), root_total - deep_total);
    assert_eq!(tree.item_count(a_id), a_items - 2);
    assert!(tree.is_estimate());
    assert!(tree.find(&deep).is_none());
    assert!(named(&tree.rows(a_id), "deep").is_none());

    let one = scratch.path().join("a/one.bin");
    let one_bytes = blocks(&one)?;
    let removed = tree
        .remove(&one)
        .ok_or_else(|| io::Error::other("file not removed"))?;
    assert_eq!(
        removed,
        Removed {
            bytes: one_bytes,
            items: 1
        }
    );
    assert_eq!(
        tree.total(UsageTree::ROOT),
        root_total - deep_total - one_bytes
    );
    Ok(())
}

#[test]
fn removing_what_the_analysis_does_not_hold_changes_nothing() -> io::Result<()> {
    let scratch = Scratch::new("remove-none")?;
    sample(scratch.path())?;
    let mut tree = run(scratch.path())?;
    let before = tree.total(UsageTree::ROOT);
    assert_eq!(tree.remove(scratch.path()), None, "the root is not an item");
    assert_eq!(tree.remove(&scratch.path().join("nope")), None);
    assert_eq!(tree.remove(Path::new("/elsewhere/x")), None);
    assert_eq!(tree.total(UsageTree::ROOT), before);
    assert!(!tree.is_estimate());
    Ok(())
}

#[test]
fn the_tree_adds_up_what_was_removed_from_it() -> io::Result<()> {
    let scratch = Scratch::new("removed-bytes")?;
    sample(scratch.path())?;
    let mut tree = run(scratch.path())?;
    assert_eq!(tree.removed_bytes(), 0);
    let deep = scratch.path().join("a/deep");
    let one = scratch.path().join("a/one.bin");
    let deep_bytes = tree
        .remove(&deep)
        .ok_or_else(|| io::Error::other("deep"))?
        .bytes;
    assert_eq!(tree.removed_bytes(), deep_bytes);
    let one_bytes = tree
        .remove(&one)
        .ok_or_else(|| io::Error::other("one"))?
        .bytes;
    assert_eq!(tree.removed_bytes(), deep_bytes + one_bytes);
    assert_eq!(tree.remove(&scratch.path().join("nope")), None);
    assert_eq!(
        tree.removed_bytes(),
        deep_bytes + one_bytes,
        "what the analysis does not hold adds nothing"
    );
    Ok(())
}

/// S2.5: hard links whose names all live inside parallel subtrees still give
/// one root total, and the streamed children still add up to it, every run.
#[test]
fn hard_links_only_inside_parallel_subtrees_give_the_same_root_total() -> io::Result<()> {
    let scratch = Scratch::new("hard-deep")?;
    let root = scratch.path();
    for index in 0..8 {
        fs::create_dir_all(root.join(format!("d{index}/x")))?;
    }
    fs::write(root.join("d0/x/shared"), vec![9u8; 400_000])?;
    for index in 1..8 {
        fs::hard_link(
            root.join("d0/x/shared"),
            root.join(format!("d{index}/x/link")),
        )?;
    }
    let expected = walked(root)?.bytes;
    for attempt in 0..8 {
        let tree = run(root)?;
        assert_eq!(tree.total(UsageTree::ROOT), expected, "attempt {attempt}");
        let sum = tree
            .rows(UsageTree::ROOT)
            .iter()
            .map(|row| row.bytes)
            .sum::<u64>()
            + tree.own_bytes(UsageTree::ROOT);
        assert_eq!(
            sum, expected,
            "attempt {attempt}: the children add up to the root"
        );
    }
    Ok(())
}

/// S2.5: an unreadable folder deep inside a top-level folder still lets that
/// folder's streamed row finish, flagged incomplete.
#[test]
fn a_deep_unreadable_folder_still_finishes_its_streamed_row() -> io::Result<()> {
    let scratch = Scratch::new("denied-deep")?;
    let root = scratch.path();
    let locked = root.join("top/a/locked");
    fs::create_dir_all(&locked)?;
    fs::create_dir_all(root.join("top/b/c"))?;
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000))?;
    if fs::read_dir(&locked).is_ok() {
        // Running as root: nothing is unreadable.
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755))?;
        return Ok(());
    }
    let progress = UsageProgress::default();
    let end = analyze(root, &AtomicBool::new(false), &progress);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755))?;
    assert!(matches!(end?, UsageEnd::Done(_)));
    let row = progress
        .snapshot()
        .rows
        .into_iter()
        .find(|row| row.name == "top")
        .ok_or_else(|| io::Error::other("no streamed row for top"))?;
    assert!(row.done, "the row finished");
    assert!(row.incomplete, "the row is flagged incomplete");
    Ok(())
}

// --- streamed cleanup candidates ----------------------------------------------

/// Writes `bytes` of data at `path`, making the folders above it.
fn put(path: &Path, bytes: usize) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, vec![7u8; bytes])
}

/// A tree of projects with every shape rule the finder has: a Cargo project and
/// an npm project (with a nested `node_modules`), a `target` and a `build`
/// with no manifest beside them, a virtualenv, a cache, a candidate of the
/// root's own manifest and a plain folder.
fn projects(root: &Path) -> io::Result<()> {
    put(&root.join("Cargo.toml"), 10)?;
    put(&root.join("target/debug/root.bin"), 70_000)?;
    put(&root.join("rust_app/Cargo.toml"), 10)?;
    put(&root.join("rust_app/src/main.rs"), 100)?;
    put(&root.join("rust_app/target/debug/app.bin"), 300_000)?;
    put(&root.join("rust_app/target/debug/deps/lib.rlib"), 120_000)?;
    put(&root.join("web/package.json"), 10)?;
    put(&root.join("web/src/index.js"), 100)?;
    put(&root.join("web/node_modules/left-pad/index.js"), 40_000)?;
    put(&root.join("web/node_modules/left-pad/package.json"), 10)?;
    put(
        &root.join("web/node_modules/left-pad/node_modules/inner/i.js"),
        30_000,
    )?;
    put(&root.join("web/dist/bundle.js"), 50_000)?;
    put(&root.join("docs/target/notes.txt"), 20_000)?;
    put(&root.join("docs/build/page.html"), 20_000)?;
    put(&root.join("py/venv/pyvenv.cfg"), 10)?;
    put(&root.join("py/venv/lib/site.py"), 60_000)?;
    put(&root.join("py/env/lib/site.py"), 60_000)?;
    put(&root.join(".cache/blob.bin"), 80_000)?;
    put(&root.join(".cache/target/inner.bin"), 5_000)?;
    put(&root.join("plain/a.txt"), 1_000)?;
    Ok(())
}

fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .map(|rest| rest.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn analyzed(root: &Path) -> io::Result<(UsageTree, Partial)> {
    let progress = UsageProgress::default();
    match analyze(root, &AtomicBool::new(false), &progress)? {
        UsageEnd::Done(tree) => Ok((tree, progress.snapshot())),
        UsageEnd::Cancelled => Err(io::Error::other("cancelled")),
    }
}

#[test]
fn a_walk_streams_each_reclaimable_folder_with_its_final_size() -> io::Result<()> {
    let scratch = Scratch::new("stream-candidates")?;
    projects(scratch.path())?;
    let (tree, partial) = analyzed(scratch.path())?;
    let mut found: Vec<(String, classify::Reclaim)> = partial
        .candidates
        .iter()
        .map(|candidate| (relative(scratch.path(), &candidate.path), candidate.reclaim))
        .collect();
    found.sort();
    let expected = vec![
        (".cache".to_owned(), classify::Reclaim::Cache),
        ("py/venv".to_owned(), classify::Reclaim::PythonVenv),
        ("rust_app/target".to_owned(), classify::Reclaim::CargoTarget),
        ("target".to_owned(), classify::Reclaim::CargoTarget),
        ("web/dist".to_owned(), classify::Reclaim::BuildOutput),
        (
            "web/node_modules".to_owned(),
            classify::Reclaim::NodeModules,
        ),
    ];
    assert_eq!(found, expected);
    for candidate in partial.candidates.iter() {
        let id = tree
            .find(&candidate.path)
            .ok_or_else(|| io::Error::other("candidate not in the tree"))?;
        assert_eq!(
            candidate.bytes,
            tree.total(id),
            "{}",
            candidate.path.display()
        );
    }
    Ok(())
}

#[test]
fn a_candidate_inside_a_candidate_is_never_streamed() -> io::Result<()> {
    let scratch = Scratch::new("stream-nested")?;
    projects(scratch.path())?;
    let (_, partial) = analyzed(scratch.path())?;
    let paths: Vec<String> = partial
        .candidates
        .iter()
        .map(|candidate| relative(scratch.path(), &candidate.path))
        .collect();
    assert!(
        !paths.iter().any(|path| path.contains("left-pad")),
        "{paths:?}"
    );
    assert!(
        !paths.iter().any(|path| path.starts_with(".cache/")),
        "{paths:?}"
    );
    assert!(
        !paths.iter().any(|path| path.starts_with("target/")),
        "{paths:?}"
    );
    Ok(())
}

#[test]
fn a_name_without_the_manifest_beside_it_is_not_a_candidate() -> io::Result<()> {
    let scratch = Scratch::new("stream-shape")?;
    projects(scratch.path())?;
    let (_, partial) = analyzed(scratch.path())?;
    let paths: Vec<String> = partial
        .candidates
        .iter()
        .map(|candidate| relative(scratch.path(), &candidate.path))
        .collect();
    for refused in ["docs/target", "docs/build", "py/env", "plain"] {
        assert!(
            !paths.iter().any(|path| path == refused),
            "{refused}: {paths:?}"
        );
    }
    Ok(())
}

#[test]
fn the_streamed_candidates_are_the_finished_cleanup_list() -> io::Result<()> {
    let scratch = Scratch::new("stream-equals-finished")?;
    projects(scratch.path())?;
    let (tree, partial) = analyzed(scratch.path())?;
    let key = |reclaim: classify::Reclaim, path: PathBuf, bytes: u64, items: u64, modified| {
        (reclaim, path, bytes, items, modified)
    };
    let mut streamed: Vec<_> = partial
        .candidates
        .iter()
        .map(|c| key(c.reclaim, c.path.clone(), c.bytes, c.items, c.modified))
        .collect();
    let mut finished = Vec::new();
    for group in crate::core::insights::cleanup_candidates(&tree) {
        for folder in group.folders {
            finished.push(key(
                group.reclaim,
                tree.path_of(folder.id),
                folder.bytes,
                tree.item_count(folder.id),
                tree.modified(folder.id),
            ));
        }
    }
    streamed.sort();
    finished.sort();
    assert!(!finished.is_empty());
    assert_eq!(streamed, finished);
    Ok(())
}

#[test]
fn a_root_that_is_itself_a_cache_streams_each_child() -> io::Result<()> {
    let scratch = Scratch::new("stream-root")?;
    let root = scratch.path().join(".cache");
    put(&root.join("one/a.bin"), 10_000)?;
    put(&root.join("two/deep/b.bin"), 20_000)?;
    let (tree, partial) = analyzed(&root)?;
    let mut streamed: Vec<(PathBuf, u64)> = partial
        .candidates
        .iter()
        .map(|candidate| (candidate.path.clone(), candidate.bytes))
        .collect();
    streamed.sort();
    let mut finished: Vec<(PathBuf, u64)> = crate::core::insights::cleanup_candidates(&tree)
        .into_iter()
        .flat_map(|group| group.folders)
        .map(|folder| (tree.path_of(folder.id), folder.bytes))
        .collect();
    finished.sort();
    assert_eq!(finished.len(), 2);
    assert_eq!(streamed, finished);
    Ok(())
}

#[test]
fn a_streamed_candidate_remembers_the_manifest_beside_it() -> io::Result<()> {
    let scratch = Scratch::new("stream-beside")?;
    projects(scratch.path())?;
    let (_, partial) = analyzed(scratch.path())?;
    let web = partial
        .candidates
        .iter()
        .find(|candidate| candidate.path.ends_with("web/node_modules"))
        .ok_or_else(|| io::Error::other("no node_modules streamed"))?;
    assert!(web.has_beside("package.json"));
    assert!(!web.has_beside("Cargo.toml"));
    Ok(())
}

#[test]
fn a_cancelled_walk_streams_nothing_it_did_not_finish() -> io::Result<()> {
    let scratch = Scratch::new("stream-cancel")?;
    projects(scratch.path())?;
    let cancel = AtomicBool::new(true);
    let progress = UsageProgress::default();
    let end = analyze(scratch.path(), &cancel, &progress)?;
    assert!(matches!(end, UsageEnd::Cancelled));
    assert!(progress.snapshot().candidates.is_empty());
    Ok(())
}

// --- btrfs subvolumes and exclusions -----------------------------------------

/// A device per first folder below the scratch root, as btrfs gives one to
/// each subvolume: `again` is the subvolume of `home` seen a second time.
fn subvolume_devices(path: &Path, meta: &Metadata) -> u64 {
    let other = path
        .components()
        .find_map(|part| match part.as_os_str().to_str()? {
            "home" | "again" => Some(1),
            "srv" => Some(2),
            "snapshot" => Some(3),
            "boot" => Some(4),
            _ => None,
        });
    meta.dev() + other.unwrap_or(0)
}

fn subvolume_inodes(path: &Path, meta: &Metadata) -> u64 {
    match path.file_name().and_then(OsStr::to_str) {
        Some("home" | "again" | "srv" | "snapshot") => 256,
        _ => meta.ino(),
    }
}

/// A btrfs root at `root` with `home` and `again` mounted from the same
/// filesystem and a vfat `boot`.
fn btrfs_probe(root: &Path) -> io::Result<Probe> {
    let root = fs::canonicalize(root)?;
    let mount = |point: PathBuf, fs_type: &str, device| MountInfo {
        point,
        device,
        fs_type: fs_type.into(),
        source: "/dev/sda2".into(),
        read_only: false,
    };
    Ok(Probe {
        device_of: subvolume_devices,
        inode_of: subvolume_inodes,
        read_only: |_| false,
        mounts: vec![
            mount(root.clone(), "btrfs", (0, 39)),
            mount(root.join("home"), "btrfs", (0, 39)),
            mount(root.join("again"), "btrfs", (0, 39)),
            mount(root.join("boot"), "vfat", (259, 1)),
        ],
    })
}

/// `again` and `srv` count; `boot`, `.snapshots/1/snapshot` and `home` do not:
/// `home` and `again` show one subvolume, and `again` sorts first.
fn subvolumes(root: &Path) -> io::Result<()> {
    for folder in ["home", "again", "srv", ".snapshots/1/snapshot", "boot"] {
        fs::create_dir_all(root.join(folder))?;
        fs::write(root.join(folder).join("data"), vec![1u8; 50_000])?;
    }
    Ok(())
}

/// What the subvolume fixture counts: `again` (not `home`) and `srv`.
fn counted_bytes(root: &Path) -> io::Result<u64> {
    let mut bytes = 0;
    for path in [
        "",
        "again",
        "again/data",
        "srv",
        "srv/data",
        ".snapshots",
        ".snapshots/1",
    ] {
        bytes += blocks(&root.join(path))?;
    }
    Ok(bytes)
}

fn probed(root: &Path) -> io::Result<(UsageTree, Partial)> {
    let progress = UsageProgress::default();
    match analyze_with_probe(root, btrfs_probe(root)?, &AtomicBool::new(false), &progress)? {
        UsageEnd::Done(tree) => Ok((tree, progress.snapshot())),
        UsageEnd::Cancelled => Err(io::Error::other("cancelled")),
    }
}

#[test]
fn a_subvolume_of_the_same_filesystem_counts_toward_the_root() -> io::Result<()> {
    let scratch = Scratch::new("subvolume")?;
    let root = scratch.path();
    subvolumes(root)?;
    let (tree, partial) = probed(root)?;
    assert_eq!(tree.total(UsageTree::ROOT), counted_bytes(root)?);
    assert_eq!(partial.bytes, tree.total(UsageTree::ROOT));
    let rows = tree.rows(UsageTree::ROOT);
    assert!(named(&rows, "srv").is_some_and(|row| row.items == 1));
    assert!(named(&rows, "again").is_some_and(|row| row.items == 1));
    Ok(())
}

#[test]
fn an_excluded_folder_is_recorded_with_its_reason_and_adds_nothing() -> io::Result<()> {
    let scratch = Scratch::new("excluded")?;
    let root = scratch.path();
    subvolumes(root)?;
    let (tree, partial) = probed(root)?;
    let expected = [
        (OsStr::new("boot"), Excluded::OtherDrive),
        (OsStr::new("home"), Excluded::OtherDrive),
    ];
    assert_eq!(tree.excluded(UsageTree::ROOT), expected);
    let streamed: Vec<_> = partial
        .excluded
        .iter()
        .map(|(name, reason)| (name.as_os_str(), *reason))
        .collect();
    assert_eq!(streamed, expected);
    let one = tree
        .find(&root.join(".snapshots/1"))
        .ok_or_else(|| io::Error::other("no .snapshots/1"))?;
    assert_eq!(
        tree.excluded(one),
        [(OsStr::new("snapshot"), Excluded::Snapshot)]
    );
    assert_eq!(tree.item_count(one), 0);
    assert_eq!(tree.find(&root.join("boot")), None);
    // again, again/data, srv, srv/data, .snapshots, .snapshots/1.
    assert_eq!(tree.item_count(UsageTree::ROOT), 6);
    assert!(!tree.is_incomplete(UsageTree::ROOT) && !partial.incomplete);
    Ok(())
}

#[test]
fn the_folder_size_follows_the_same_boundary() -> io::Result<()> {
    let scratch = Scratch::new("du-subvolume")?;
    let root = scratch.path();
    subvolumes(root)?;
    let progress = du::Progress::default();
    let end = du::walk_with_probe(root, btrfs_probe(root)?, &AtomicBool::new(false), &progress)?;
    let du::WalkEnd::Done(usage) = end else {
        return Err(io::Error::other("cancelled"));
    };
    assert_eq!(usage.bytes, counted_bytes(root)?);
    assert_eq!((usage.files, usage.folders), (2, 4));
    assert!(!usage.incomplete);
    Ok(())
}
