//! The tests of the treemap, the marks and the Cleanup tab's data: the
//! layout cache, the wheel's mapping, the map's hit test and keyboard, the
//! marks that survive an analysis, the free-space projection and the derived
//! findings and groups. The helpers and the fixture live in [`super::tests`].

#![allow(clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use fileflux::core::treemap::{Size, View as TreemapView};
use fileflux::core::usage_chart;

use super::tests::{Scratch, ready, sample, tree_of};
use super::*;
use crate::explorer::usage::marks::Volume;

// --- marks and the projection -------------------------------------------------

fn volume(source: &str) -> Volume {
    Volume {
        source: source.to_owned(),
        fstype: "ext4".to_owned(),
    }
}

fn analysed(root: &Path, on: &str) -> io::Result<UsageSession> {
    let mut session = ready(root)?;
    session.set_volume(Some(volume(on)));
    session.volume_total = Some(64 * 1024 * 1024 * 1024);
    Ok(session)
}

#[test]
fn a_mark_survives_an_analysis_and_the_new_one_re_sizes_it() -> io::Result<()> {
    let scratch = Scratch::new("marks-reanalyze")?;
    let root = scratch.path();
    sample(root)?;
    let a = root.join("a");
    let mut session = analysed(root, "/dev/sda1")?;
    assert!(session.toggle_mark(&a, 1,));
    assert!(session.is_marked(&a));
    assert_eq!(session.marked_summary().count, 1);

    // Measuring again re-sizes the mark from the new tree, and a mark the new
    // tree no longer holds is dropped.
    fs::write(root.join("a/one.bin"), vec![1u8; 400_000])?;
    fs::remove_dir_all(root.join("b"))?;
    session.toggle_mark(&root.join("b"), 1);
    let tree = tree_of(root)?;
    let measured = tree.total(tree.find(&a).ok_or_else(|| io::Error::other("a"))?);
    session.finish(tree);
    assert!(session.is_marked(&a), "the folder is still there");
    assert!(!session.is_marked(&root.join("b")), "b is gone");
    assert_eq!(
        session.marks.entries(),
        [(a, measured)],
        "the mark follows the new measurement"
    );
    Ok(())
}

#[test]
fn analyze_again_keeps_the_marks_of_the_same_root() -> io::Result<()> {
    let scratch = Scratch::new("marks-again")?;
    let root = scratch.path();
    sample(root)?;
    let a = root.join("a");
    let mut session = analysed(root, "/dev/sda1")?;
    assert!(session.toggle_mark(&a, 1));

    let mut again = UsageSession::again(Some(session), root.to_path_buf());
    assert!(again.is_marked(&a), "the mark is kept while the walk runs");
    let tree = tree_of(root)?;
    let measured = tree.total(tree.find(&a).ok_or_else(|| io::Error::other("a"))?);
    again.finish(tree);
    assert_eq!(again.marks.entries(), [(a, measured)]);
    Ok(())
}

#[test]
fn a_walk_of_another_root_starts_without_marks() -> io::Result<()> {
    let scratch = Scratch::new("marks-other-root")?;
    let root = scratch.path();
    sample(root)?;
    let mut session = analysed(root, "/dev/sda1")?;
    assert!(session.toggle_mark(&root.join("a"), 1));

    let other = UsageSession::again(Some(session), root.join("b"));
    assert_eq!(other.marked_summary().count, 0);
    Ok(())
}

#[test]
fn the_projection_counts_only_the_marks_of_the_analysed_volume() -> io::Result<()> {
    let scratch = Scratch::new("marks-projection")?;
    let root = scratch.path();
    sample(root)?;
    let mut session = analysed(root, "/dev/sda1")?;
    let a = root.join("a");
    let b = root.join("b");
    let a_bytes = session
        .tree()
        .and_then(|tree| tree.find(&a))
        .map_or(0, |id| session.tree().map_or(0, |tree| tree.total(id)));
    assert!(session.toggle_mark(&a, a_bytes));
    // A mark made on another volume: kept, listed, never projected.
    session.marks.toggle(&b, 90_000, Some(volume("/dev/sdb1")));

    let summary = session.marked_summary();
    assert_eq!(
        summary.count, 1,
        "only the mark on the analysed volume counts"
    );
    assert_eq!(summary.bytes, a_bytes);
    assert_eq!(summary.elsewhere, 1);
    assert_eq!(summary.elsewhere_bytes, 90_000);

    session.free.now = Some(1_000);
    let projection = session.projection();
    assert_eq!(projection.free, Some(1_000));
    assert_eq!(projection.marked, a_bytes);
    assert_eq!(projection.after, Some(1_000 + a_bytes));
    assert_eq!(projection.elsewhere, 90_000);
    Ok(())
}

#[test]
fn a_cleanup_drops_the_marks_it_removed_and_clears_the_projection() -> io::Result<()> {
    let scratch = Scratch::new("marks-removed")?;
    let root = scratch.path();
    sample(root)?;
    let mut session = analysed(root, "/dev/sda1")?;
    let a = root.join("a");
    let b = root.join("b");
    session.set_mark(&a, 1, true);
    session.set_mark(&b, 1, true);
    assert_eq!(session.marked_summary().count, 2);

    fs::remove_dir_all(&a)?;
    assert_eq!(
        session.removed(std::slice::from_ref(&a)),
        1,
        "the totals drop it"
    );
    assert!(!session.is_marked(&a));
    assert!(session.is_marked(&b), "a mark elsewhere stays");
    assert_eq!(session.marked_summary().count, 1);
    Ok(())
}

// --- the treemap --------------------------------------------------------------

fn map_size() -> Size {
    Size::new(800.0, 600.0)
}

#[test]
fn the_treemap_layout_is_reused_until_the_folder_or_the_map_changes() -> io::Result<()> {
    let scratch = Scratch::new("treemap-cache")?;
    let root = scratch.path();
    sample(root)?;
    let mut session = ready(root)?;
    let size = Size::new(800.0, 600.0);
    let tiles = session
        .treemap_layout(size)
        .ok_or_else(|| io::Error::other("no layout"))?
        .tiles
        .len();
    assert!(tiles > 1, "the fixture draws a few tiles");
    assert_eq!(session.layouts(), 1);

    session.treemap_layout(size);
    assert_eq!(session.layouts(), 1, "the same map is not laid out twice");

    session.treemap_layout(Size::new(900.0, 600.0));
    assert_eq!(session.layouts(), 2, "a resize lays it out again");

    session.show(&root.join("a"));
    session.treemap_layout(Size::new(900.0, 600.0));
    assert_eq!(session.layouts(), 3, "another folder lays it out again");
    Ok(())
}

#[test]
fn one_wheel_notch_zooms_toward_the_pointer_then_enters_the_folder() -> io::Result<()> {
    let scratch = Scratch::new("treemap-wheel")?;
    let root = scratch.path();
    sample(root)?;
    let mut session = ready(root)?;
    let size = map_size();
    let cache = session
        .treemap_layout(size)
        .ok_or_else(|| io::Error::other("no layout"))?;
    // The middle of the biggest tile, which is the folder `a`.
    let biggest = cache
        .tiles
        .iter()
        .find(|tile| tile.kind == fileflux::core::treemap::Kind::Folder)
        .map(|tile| tile.rect)
        .ok_or_else(|| io::Error::other("no folder tile"))?;
    let pointer = (biggest.x + biggest.w / 2.0, biggest.y + biggest.h / 2.0);

    assert_eq!(session.view, TreemapView::IDENTITY);
    let mut notches = 0;
    loop {
        notches += 1;
        assert!(notches < 60, "the wheel never entered the folder");
        match session.treemap_wheel(pointer, 1.0, size) {
            WheelAction::Redraw => {
                assert!(session.view.scale > 1.0, "the first notch magnifies");
            }
            WheelAction::Enter { path, from } => {
                assert_eq!(path, root.join("a"));
                assert!(
                    from.w > 0.0 && from.h > 0.0,
                    "the folder's screen rectangle"
                );
                break;
            }
            WheelAction::Ascend => return Err(io::Error::other("zooming in went up")),
        }
    }
    assert!(
        (session.view.scale - 1.0).abs() < f32::EPSILON || session.view.scale > 1.0,
        "the view stops at the fit scale of the folder"
    );

    // Zoomed all the way out, the next notch asks to go up a level.
    let mut session = ready(root)?;
    session.show(&root.join("a"));
    assert_eq!(
        session.treemap_wheel((10.0, 10.0), -1.0, size),
        WheelAction::Ascend
    );
    Ok(())
}

#[test]
fn the_map_selects_the_tile_under_the_pointer_and_steps_with_the_arrows() -> io::Result<()> {
    let scratch = Scratch::new("treemap-select")?;
    let root = scratch.path();
    sample(root)?;
    let mut session = ready(root)?;
    let size = map_size();
    let rects: Vec<(PathBuf, fileflux::core::treemap::Rect)> = {
        let cache = session
            .treemap_layout(size)
            .ok_or_else(|| io::Error::other("no layout"))?;
        cache
            .tiles
            .iter()
            .filter_map(|tile| {
                let id = tile.id?;
                Some((cache.graph.path_of(id), tile.rect))
            })
            .collect()
    };
    let (path, rect) = rects
        .iter()
        .find(|(path, _)| path == &root.join("a"))
        .ok_or_else(|| io::Error::other("no tile for a"))?;
    let pointer = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
    let view = session.view;
    let cache = session
        .treemap_layout(size)
        .ok_or_else(|| io::Error::other("no layout"))?;
    let hit = cache
        .at(&view, pointer)
        .map(|id| cache.graph.path_of(id))
        .ok_or_else(|| io::Error::other("nothing under the pointer"))?;
    assert!(
        hit == *path || hit.starts_with(path),
        "{hit:?} is not the folder {path:?} or something inside it"
    );

    // The arrows walk the map: the first one lands on the first tile, the next
    // one along its siblings, and `Move::Inward` goes back to the folder.
    assert!(session.move_cursor(usage_chart::Move::Next));
    let first = session.selected.clone();
    assert!(first.is_some(), "an arrow selects a tile");
    assert!(session.move_cursor(usage_chart::Move::Inward));
    assert_eq!(
        session.selected.as_deref(),
        Some(session.shown.as_path()),
        "inward from a top-level tile is the folder being drawn"
    );
    Ok(())
}

#[test]
fn the_findings_and_the_cleanup_groups_are_worked_out_when_the_analysis_ends() -> io::Result<()> {
    let scratch = Scratch::new("panel-derived")?;
    let root = scratch.path();
    fs::create_dir_all(root.join("project/target/debug"))?;
    fs::write(root.join("project/Cargo.toml"), b"[package]")?;
    fs::write(root.join("project/target/debug/app"), vec![3u8; 900_000])?;
    fs::create_dir_all(root.join("web/node_modules/left-pad"))?;
    fs::write(root.join("web/package.json"), b"{}")?;
    fs::write(
        root.join("web/node_modules/left-pad/index.js"),
        vec![1u8; 500_000],
    )?;
    let mut session = ready(root)?;

    let groups = &session.cleanup;
    assert!(!groups.is_empty(), "the cleanup finder found the folders");
    let rust = groups
        .iter()
        .find(|group| group.reclaim == fileflux::core::classify::Reclaim::CargoTarget)
        .ok_or_else(|| io::Error::other("no Rust build output group"))?;
    assert_eq!(rust.label, "Rust build output");
    assert_eq!(rust.note, "cargo build puts it back");
    let target = rust
        .folders
        .first()
        .ok_or_else(|| io::Error::other("no target row"))?;
    assert_eq!(target.path, root.join("project/target"));
    assert_eq!(target.hint, "beside Cargo.toml");
    assert!(target.items > 0);

    // The panel's selection names the folder being drawn.
    let facts = panel::selection(
        session.tree().ok_or_else(|| io::Error::other("no tree"))?,
        &session.analysis_root,
        &session.shown,
        None,
    )
    .ok_or_else(|| io::Error::other("no selection"))?;
    assert_eq!(facts.path, root);
    assert!(facts.bytes > 0);

    // Clearing the marks the review dialog acts on leaves the tree alone.
    session.set_mark(&root.join("project/target"), 1, true);
    assert_eq!(session.marked_summary().count, 1);
    session.marks.clear();
    assert_eq!(session.marked_summary().count, 0);
    Ok(())
}

#[test]
fn removing_the_folder_being_shown_goes_up_to_the_nearest_one_left() -> io::Result<()> {
    let scratch = Scratch::new("removed-shown")?;
    let root = scratch.path();
    sample(root)?;
    let mut session = ready(root)?;
    let shown = root.join("a/deep");
    session.show(&shown);
    assert_eq!(session.shown, shown);

    fs::remove_dir_all(&shown)?;
    assert_eq!(session.removed(std::slice::from_ref(&shown)), 1);
    assert_eq!(
        session.shown,
        root.join("a"),
        "the view stands on the nearest folder the tree still holds"
    );
    Ok(())
}

// --- the map and the panel while the walk runs --------------------------------

/// The rows a running walk streams: the root's children, biggest last as the
/// walk reports them.
fn streamed() -> fileflux::core::usage::Partial {
    use fileflux::core::usage::{Partial, PartialRow};
    Partial {
        rows: vec![
            PartialRow {
                name: "small".into(),
                is_folder: true,
                bytes: 10,
                items: 1,
                incomplete: false,
                done: true,
            },
            PartialRow {
                name: "big".into(),
                is_folder: true,
                bytes: 90,
                items: 9,
                incomplete: false,
                done: false,
            },
        ],
        bytes: 100,
        items: 10,
        ..Partial::default()
    }
}

#[test]
fn the_map_draws_the_children_measured_so_far_one_level_deep() {
    let mut session = UsageSession::walking(PathBuf::from("/data"));
    let size = map_size();
    let before = session.partial_layout(size).map(|map| map.tiles.len());
    assert_eq!(before, Some(0), "nothing measured yet, nothing to draw");

    session.progress(streamed());
    let map = session.partial_layout(size).expect("the walk's map");
    let drawn: Vec<(&str, u64)> = map
        .tiles
        .iter()
        .filter_map(|tile| {
            let id = tile.id?;
            let row = map.row(id)?;
            Some((row.name.to_str().unwrap_or_default(), row.bytes))
        })
        .collect();
    assert_eq!(drawn, [("big", 90), ("small", 10)], "biggest first");

    // One level: the walk has finished no folder, so nothing below a row is
    // drawn and no tile claims a child.
    assert!(map.tiles.iter().all(|tile| tile.depth == 0));
    assert_eq!(map.tiles.len(), drawn.len(), "no tile without a row");
    for tile in &map.tiles {
        assert!(
            tile.rect.x >= -0.01
                && tile.rect.y >= -0.01
                && tile.rect.right() <= size.w + 0.01
                && tile.rect.bottom() <= size.h + 0.01,
            "{:?} is outside the map",
            tile.rect
        );
    }
}

#[test]
fn the_walk_relays_the_map_when_the_rows_grow_and_reuses_it_otherwise() {
    let mut session = UsageSession::walking(PathBuf::from("/data"));
    let size = map_size();
    session.progress(streamed());
    let first = session
        .partial_layout(size)
        .and_then(|map| map.tiles.first().copied())
        .expect("a tile");
    let layouts = session.layouts();
    session.partial_layout(size);
    assert_eq!(
        session.layouts(),
        layouts,
        "the same rows in the same map are not laid out twice"
    );

    // The same count again (the walk's tick) is not a new layout either.
    session.progress(streamed());
    session.partial_layout(size);
    assert_eq!(session.layouts(), layouts, "an unchanged count is reused");

    // A row grew: the tiles follow it.
    let mut grown = streamed();
    grown.rows[1].bytes = 900;
    session.progress(grown);
    let bigger = session
        .partial_layout(size)
        .and_then(|map| map.tiles.first().copied())
        .expect("a tile");
    assert_eq!(session.layouts(), layouts + 1, "new numbers, new layout");
    assert!(bigger.rect.w > first.rect.w, "the grown row grew");
}

#[test]
fn a_stopped_walk_keeps_its_map_and_a_finished_one_drops_it() -> io::Result<()> {
    let mut session = UsageSession::walking(PathBuf::from("/data"));
    let size = map_size();
    session.progress(streamed());
    session.stop();
    assert!(
        session.partial_layout(size).is_some(),
        "what was counted stays on the map"
    );

    let scratch = Scratch::new("partial-finish")?;
    sample(scratch.path())?;
    let mut session = ready(scratch.path())?;
    assert!(
        session.partial_layout(size).is_none(),
        "the finished tree draws the full map"
    );
    Ok(())
}

#[test]
fn the_panel_says_it_is_measuring_instead_of_nothing_stands_out() -> io::Result<()> {
    let mut session = UsageSession::walking(PathBuf::from("/data"));
    assert_eq!(panel::findings_note(&session), Some(panel::MEASURING_NOTE));
    session.progress(streamed());
    assert_eq!(
        panel::findings_note(&session),
        Some(panel::MEASURING_NOTE),
        "rows counted so far are no findings yet"
    );
    session.stop();
    assert_eq!(panel::findings_note(&session), Some(panel::STOPPED_NOTE));

    // A finished walk never shows the note: its findings, or the empty state,
    // say what it found.
    let scratch = Scratch::new("panel-note")?;
    sample(scratch.path())?;
    let session = ready(scratch.path())?;
    assert_eq!(panel::findings_note(&session), None);
    Ok(())
}

#[test]
fn a_tick_lays_the_walk_map_out_for_the_size_the_map_measured() {
    let mut session = UsageSession::walking(PathBuf::from("/data"));
    let size = map_size();
    session.set_map_size(size);
    session.progress(streamed());
    // The canvas is only measured when the map's bounds change, and the ticks
    // of a walk do not change them: the tick itself has to lay the rows out,
    // or the map stays empty for the whole walk.
    assert_eq!(session.layouts(), 1, "the tick laid the map out");
    assert_eq!(
        session.partial_map.as_ref().map(|map| map.tiles.len()),
        Some(2),
        "the rows counted so far are on the map"
    );
}
