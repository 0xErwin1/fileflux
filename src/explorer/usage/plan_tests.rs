//! The tests of the treemap, the marks and the Cleanup tab's data: the
//! layout cache, the wheel's mapping, the map's hit test and keyboard, the
//! marks that survive an analysis, the free-space projection and the derived
//! findings and groups. The helpers and the fixture live in [`super::tests`].

#![allow(clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use fileflux::core::treemap::{Size, View as TreemapView};
use fileflux::core::usage_chart;

use super::tests::{Scratch, ready, sample, tree_of};
use super::*;
use crate::explorer::usage::marks::Volume;
use crate::explorer::usage::treemap::Under;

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
fn analyze_again_stays_on_the_same_tab_and_chart() -> io::Result<()> {
    let scratch = Scratch::new("again-page")?;
    let root = scratch.path();
    sample(root)?;
    let mut session = analysed(root, "/dev/sda1")?;
    session.page = TabPage::Cleanup;
    session.chart = ChartKind::Rings;

    let again = UsageSession::again(Some(session), root.to_path_buf());
    assert_eq!(
        again.page,
        TabPage::Cleanup,
        "Analyze again keeps the Cleanup tab"
    );
    assert_eq!(again.chart, ChartKind::Rings);

    let mut session = analysed(root, "/dev/sda1")?;
    session.page = TabPage::Cleanup;
    let other = UsageSession::again(Some(session), root.join("b"));
    assert_eq!(
        other.page,
        TabPage::default(),
        "another folder starts on Usage"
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
        .tiles()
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
        .tiles()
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
fn zooming_out_at_the_analysis_root_never_leaves_the_view() -> io::Result<()> {
    let scratch = Scratch::new("treemap-wheel-floor")?;
    let root = scratch.path();
    sample(root)?;
    let mut session = ready(root)?;
    let size = map_size();
    assert_eq!(session.up_target(), None, "the root has no parent inside");
    assert_eq!(
        session.treemap_wheel((10.0, 10.0), -1.0, size),
        WheelAction::Redraw
    );
    assert_eq!(session.view, TreemapView::IDENTITY);
    assert_eq!(session.shown, root);
    // Zoomed in a little, the notches out still only zoom, to the floor.
    session.view = TreemapView::IDENTITY.at_scale((400.0, 300.0), 2.0);
    for _ in 0..40 {
        assert_eq!(
            session.treemap_wheel((400.0, 300.0), -1.0, size),
            WheelAction::Redraw
        );
    }
    assert!((session.view.scale - 1.0).abs() < 1e-3);
    Ok(())
}

#[test]
fn scrolling_pans_a_zoomed_map_and_does_nothing_at_the_fit_scale() -> io::Result<()> {
    let scratch = Scratch::new("treemap-scroll")?;
    let root = scratch.path();
    sample(root)?;
    let mut session = ready(root)?;
    let size = map_size();
    session.treemap_layout(size);

    // At the fit scale the whole map is in view: nothing to pan.
    assert_eq!(session.view, TreemapView::IDENTITY);
    assert!(!session.treemap_scroll(80.0, -60.0, size));
    assert_eq!(session.view, TreemapView::IDENTITY);

    // Zoomed 2x about the middle, a scroll moves the view by the delta over
    // the scale, vertically and horizontally, and stops at the layout's edge.
    session.view = TreemapView::IDENTITY.at_scale((400.0, 300.0), 2.0);
    let start = session.view;
    assert!((start.origin_x - 200.0).abs() < 1e-3);
    assert!(session.treemap_scroll(-40.0, 0.0, size), "sideways");
    assert!((session.view.origin_x - 220.0).abs() < 1e-3);
    assert!((session.view.origin_y - start.origin_y).abs() < 1e-3);
    assert!(session.treemap_scroll(0.0, -60.0, size), "down the map");
    assert!((session.view.origin_y - (start.origin_y + 30.0)).abs() < 1e-3);
    assert!((session.view.scale - 2.0).abs() < f32::EPSILON);

    for _ in 0..20 {
        session.treemap_scroll(-500.0, -500.0, size);
    }
    assert!((session.view.origin_x - 400.0).abs() < 1e-3, "right edge");
    assert!((session.view.origin_y - 300.0).abs() < 1e-3, "bottom edge");
    assert!(
        !session.treemap_scroll(-500.0, -500.0, size),
        "already at the edge: no redraw"
    );

    // The hover follows what is under the pointer once the map moved: find a
    // pointer over one tile before a scroll to the far corner and another after.
    let start = TreemapView::IDENTITY.at_scale((0.0, 0.0), 2.0);
    let end = start.panned_by(-1_000.0, -1_000.0, size, size);
    let pointer = {
        let cache = session
            .treemap
            .as_ref()
            .ok_or_else(|| io::Error::other("no layout"))?;
        (0..8)
            .flat_map(|x| (0..6).map(move |y| (50.0 + x as f32 * 100.0, 40.0 + y as f32 * 90.0)))
            .find(|at| {
                let first = cache.at(&start, *at);
                first.is_some() && first != cache.at(&end, *at)
            })
            .ok_or_else(|| io::Error::other("no pointer changes tile"))?
    };
    session.view = start;
    session.hover_map(Some(pointer), size);
    let before = session.hover_tile.and_then(|hover| hover.tile());
    assert!(before.is_some(), "a tile is under the pointer");
    session.treemap_scroll(-1_000.0, -1_000.0, size);
    let after = session.hover_tile.and_then(|hover| hover.tile());
    let under = {
        let view = session.view;
        let cache = session
            .treemap
            .as_ref()
            .ok_or_else(|| io::Error::other("no layout"))?;
        cache.at(&view, pointer)
    };
    assert_ne!(before, under, "the scroll moved another tile under it");
    assert_eq!(after, under, "the hover is what is under the pointer now");
    Ok(())
}

#[test]
fn a_press_anywhere_in_the_map_starts_the_pan_and_only_a_node_answers() -> io::Result<()> {
    let scratch = Scratch::new("treemap-press")?;
    let root = scratch.path();
    sample(root)?;
    let mut session = ready(root)?;
    let size = map_size();
    session.treemap_layout(size);
    session.view = TreemapView::IDENTITY.at_scale((400.0, 300.0), 2.0);

    // A press on a node answers with its path and starts the pan.
    let node = session.press_map((400.0, 300.0), true);
    assert!(node.is_some(), "a tile is under the middle");
    assert!(session.pan.is_some());
    session.end_pan();

    // A press where no node is: no path, and the pan starts all the same.
    // (-5, -5) is outside every tile at the fit scale.
    session.view = TreemapView::IDENTITY;
    let start = session.view;
    assert_eq!(session.press_map((-5.0, -5.0), true), None);
    assert_eq!(session.pan, Some((start, (-5.0, -5.0))));
    session.end_pan();
    // Zoomed, the same press pans: the map follows the drag.
    session.view = TreemapView::IDENTITY.at_scale((400.0, 300.0), 2.0);
    session.press_map((300.0, 300.0), true);
    let zoomed = session.view;
    assert!(
        session.drag_to((340.0, 330.0), size),
        "the map follows the drag"
    );
    assert!(session.view != zoomed);
    session.end_pan();

    // The right button never pans, and a view change drops a drag in flight.
    assert!(session.press_map((400.0, 300.0), false).is_some());
    assert!(session.pan.is_none());
    session.press_map((400.0, 300.0), true);
    session.show(&root.join("a"));
    assert!(session.pan.is_none(), "another folder ends the drag");
    Ok(())
}

#[test]
fn the_others_tile_is_found_under_the_pointer_with_what_it_folds() -> io::Result<()> {
    let scratch = Scratch::new("treemap-others")?;
    let root = scratch.path();
    for index in 0..130 {
        let dir = root.join(format!("d{index:03}"));
        fs::create_dir(&dir)?;
        fs::write(dir.join("f.bin"), vec![1u8; 4096 + index])?;
    }
    let mut session = ready(root)?;
    let size = map_size();
    let view = session.view;
    let cache = session
        .treemap_layout(size)
        .ok_or_else(|| io::Error::other("no layout"))?;
    let (rect, count, bytes) = cache
        .tiles()
        .iter()
        // The top level's tail. A folder's own bytes (4 KiB on ext4) fold
        // into a nested `Others` of no child, which is not the one meant.
        .find_map(|tile| match tile.kind {
            fileflux::core::treemap::Kind::Others { count, bytes } if tile.depth == 0 => {
                Some((tile.rect, count, bytes))
            }
            _ => None,
        })
        .ok_or_else(|| io::Error::other("no Others tile"))?;
    let pointer = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
    assert_eq!(cache.at(&view, pointer), None, "it names no node");
    match cache.under(&view, pointer) {
        Some(Under::Others {
            count: found,
            bytes: folded,
            ..
        }) => {
            assert_eq!((found, folded), (count, bytes));
            assert!(count >= 130 - 96, "the tail beyond the 96 drawn");
        }
        other => return Err(io::Error::other(format!("{other:?}"))),
    }
    // Hovering it is a hover, and a press on it selects nothing.
    session.hover_map(Some(pointer), size);
    assert!(matches!(
        session.hover_tile.map(|hover| hover.under),
        Some(Under::Others { .. })
    ));
    assert_eq!(session.press_map(pointer, true), None);
    assert!(session.selected.is_none());
    assert!(session.pan.is_some(), "the press still starts a pan");
    Ok(())
}

#[test]
fn a_selection_finds_its_tile_by_walking_down_its_path() -> io::Result<()> {
    let scratch = Scratch::new("treemap-tile-for")?;
    let root = scratch.path();
    sample(root)?;
    let mut session = ready(root)?;
    session.treemap_layout(map_size());
    let cache = session
        .treemap
        .as_ref()
        .ok_or_else(|| io::Error::other("no layout"))?;
    let a = root.join("a");
    let id = cache
        .tile_for(&a)
        .ok_or_else(|| io::Error::other("no tile for a"))?;
    assert_eq!(cache.graph.path_of(id), a);
    assert!(cache.rect_of(id).is_some());
    // The folder being drawn is no tile, and neither is a path outside it.
    assert_eq!(cache.tile_for(root), None);
    assert_eq!(cache.tile_for(&root.join("nope")), None);
    assert_eq!(cache.tile_for(Path::new("/elsewhere")), None);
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
            .tiles()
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

/// A folder whose child `big` leaves the two others a sliver.
fn dominated(root: &Path) -> io::Result<()> {
    put(&root.join("big/data.bin"), 4_000_000)?;
    put(&root.join("small/data.bin"), 40_000)?;
    put(&root.join("tiny/data.bin"), 20_000)
}

fn id_of(session: &UsageSession, path: &Path) -> io::Result<u32> {
    session
        .treemap
        .as_ref()
        .and_then(|cache| cache.tile_for(path))
        .ok_or_else(|| io::Error::other("no tile"))
}

fn on_screen(session: &UsageSession, path: &Path) -> io::Result<fileflux::core::treemap::Rect> {
    let id = id_of(session, path)?;
    session
        .treemap
        .as_ref()
        .and_then(|cache| cache.screen_rect(&session.view, id))
        .ok_or_else(|| io::Error::other("no rect"))
}

#[test]
fn a_plain_vertical_scroll_reaches_the_siblings_of_a_dominant_folder() -> io::Result<()> {
    let scratch = Scratch::new("treemap-overflow-scroll")?;
    let root = scratch.path();
    dominated(root)?;
    let mut session = ready(root)?;
    let size = map_size();
    session.treemap_layout(size);
    assert!(session.map_content(size).w > size.w, "the map overflows");

    let pointer = (700.0, 300.0);
    session.hover_map(Some(pointer), size);
    assert!(session.treemap_scroll(0.0, -1_000.0, size));
    assert!((session.view.origin_x - (session.map_content(size).w - size.w)).abs() < 1e-3);
    assert_eq!(session.view.origin_y, 0.0);

    let hovered = session.hover_tile.and_then(|hover| hover.tile());
    let pressed = session.press_map(pointer, false);
    let pressed = pressed.ok_or_else(|| io::Error::other("nothing pressed"))?;
    assert!(!pressed.starts_with(root.join("big")), "{pressed:?}");
    let cache = session
        .treemap
        .as_ref()
        .ok_or_else(|| io::Error::other("no layout"))?;
    assert_eq!(hovered.map(|id| cache.graph.path_of(id)), Some(pressed));

    // Zoomed in, a vertical scroll stays vertical.
    session.view = TreemapView::IDENTITY.at_scale((0.0, 0.0), 2.0);
    assert!(session.treemap_scroll(0.0, -60.0, size));
    assert_eq!((session.view.origin_x, session.view.origin_y), (0.0, 30.0));
    Ok(())
}

#[test]
fn the_arrows_pan_to_the_tile_they_select() -> io::Result<()> {
    let scratch = Scratch::new("treemap-overflow-arrows")?;
    let root = scratch.path();
    dominated(root)?;
    let mut session = ready(root)?;
    let size = map_size();
    session.set_map_size(size);
    session.treemap_layout(size);

    assert!(session.move_cursor(usage_chart::Move::Next));
    assert_eq!(session.selected, Some(root.join("big")));
    assert_eq!(session.view, TreemapView::IDENTITY);

    assert!(session.move_cursor(usage_chart::Move::Next));
    let rect = on_screen(&session, &root.join("small"))?;
    assert!(rect.x >= -0.01 && rect.right() <= size.w + 0.01, "{rect:?}");
    assert!(rect.w >= 120.0 && session.view.origin_x > 0.0, "{rect:?}");

    assert!(session.move_cursor(usage_chart::Move::Previous));
    assert_eq!(session.view, TreemapView::IDENTITY, "back to the left edge");
    Ok(())
}

#[test]
fn a_zoomed_overflowing_map_pans_both_ways_to_the_tile_the_arrows_select() -> io::Result<()> {
    let scratch = Scratch::new("treemap-overflow-zoomed-arrows")?;
    let root = scratch.path();
    dominated(root)?;
    let mut session = ready(root)?;
    let size = map_size();
    session.set_map_size(size);
    session.treemap_layout(size);
    session.select(&root.join("small"));
    session.view = TreemapView::IDENTITY.at_scale((0.0, 0.0), 2.0);

    // `tiny` lies under `small`, below what a map zoomed to 2x shows.
    assert!(on_screen(&session, &root.join("tiny"))?.y >= size.h);
    assert!(session.move_cursor(usage_chart::Move::Next));
    assert_eq!(session.selected, Some(root.join("tiny")));
    let rect = on_screen(&session, &root.join("tiny"))?;
    assert!(rect.x >= -0.01 && rect.right() <= size.w + 0.01, "{rect:?}");
    assert!(
        rect.y >= -0.01 && rect.bottom() <= size.h + 0.01,
        "{rect:?}"
    );
    Ok(())
}

#[test]
fn a_drag_reaches_the_end_of_an_overflowing_map() -> io::Result<()> {
    let scratch = Scratch::new("treemap-overflow-drag")?;
    let root = scratch.path();
    dominated(root)?;
    let mut session = ready(root)?;
    let size = map_size();
    session.treemap_layout(size);
    let end = session.map_content(size).w - size.w;
    assert!(end > 0.0, "the map overflows");

    session.press_map((790.0, 300.0), true);
    assert!(session.drag_to((790.0 - end - 50.0, 300.0), size));
    assert!((session.view.origin_x - end).abs() < 1e-3);
    Ok(())
}

#[test]
fn going_up_from_an_offscreen_child_ends_the_animation_where_it_is_shown() -> io::Result<()> {
    let scratch = Scratch::new("treemap-overflow-ascend")?;
    let root = scratch.path();
    dominated(root)?;
    let mut session = ready(root)?;
    let size = map_size();
    session.ascend_animation(&root.join("small"), size);
    let rect = on_screen(&session, &root.join("small"))?;
    assert!(rect.x >= -0.01 && rect.right() <= size.w + 0.01, "{rect:?}");
    assert!(session.view.origin_x > 0.0);

    let almost = std::time::Instant::now() + treemap_view::ANIMATION.mul_f32(0.99);
    let last = session
        .anim
        .and_then(|anim| anim.view(almost))
        .ok_or_else(|| io::Error::other("no animation"))?;
    assert!(
        (last.origin_x - session.view.origin_x).abs() < 1.0,
        "{last:?}"
    );
    assert!((last.scale - 1.0).abs() < 1e-2);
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
                bytes: 20,
                items: 1,
                incomplete: false,
                done: true,
            },
            PartialRow {
                name: "big".into(),
                is_folder: true,
                bytes: 80,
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
    let before = session.partial_layout(size).map(|map| map.tiles().len());
    assert_eq!(before, Some(0), "nothing measured yet, nothing to draw");

    session.progress(streamed());
    let map = session.partial_layout(size).expect("the walk's map");
    let drawn: Vec<(&str, u64)> = map
        .tiles()
        .iter()
        .filter_map(|tile| {
            let id = tile.id?;
            let row = map.row(id)?;
            Some((row.name.to_str().unwrap_or_default(), row.bytes))
        })
        .collect();
    assert_eq!(drawn, [("big", 80), ("small", 20)], "biggest first");

    // One level: the walk has finished no folder, so nothing below a row is
    // drawn and no tile claims a child.
    assert!(map.tiles().iter().all(|tile| tile.depth == 0));
    assert_eq!(map.tiles().len(), drawn.len(), "no tile without a row");
    for tile in map.tiles() {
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
        .and_then(|map| map.tiles().first().copied())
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
        .and_then(|map| map.tiles().first().copied())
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
        session.partial_map.as_ref().map(|map| map.tiles().len()),
        Some(2),
        "the rows counted so far are on the map"
    );
}

// --- the Cleanup tab while the walk runs ------------------------------------------

fn put(path: &Path, bytes: usize) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, vec![5u8; bytes])
}

/// Two Rust projects, an npm project and a cache: four candidates in three
/// groups, one of them nested under another that must not be listed.
fn cleanup_fixture(root: &Path) -> io::Result<()> {
    put(&root.join("app/Cargo.toml"), 10)?;
    put(&root.join("app/target/debug/app.bin"), 300_000)?;
    put(&root.join("tool/Cargo.toml"), 10)?;
    put(&root.join("tool/target/release/tool.bin"), 120_000)?;
    put(&root.join("web/package.json"), 10)?;
    put(&root.join("web/node_modules/dep/index.js"), 80_000)?;
    put(&root.join("web/node_modules/dep/package.json"), 10)?;
    put(
        &root.join("web/node_modules/dep/node_modules/x/index.js"),
        9_000,
    )?;
    put(&root.join(".cache/blob.bin"), 50_000)?;
    put(&root.join("notes/readme.txt"), 100)?;
    Ok(())
}

/// The finished tree and what its walk streamed.
fn walked_with_stream(
    root: &Path,
) -> io::Result<(
    fileflux::core::usage::UsageTree,
    fileflux::core::usage::Partial,
)> {
    use fileflux::core::usage::{UsageEnd, UsageProgress, analyze};
    let progress = UsageProgress::default();
    match analyze(root, &std::sync::atomic::AtomicBool::new(false), &progress)? {
        UsageEnd::Done(tree) => Ok((tree, progress.snapshot())),
        UsageEnd::Cancelled => Err(io::Error::other("cancelled")),
    }
}

type RowKey = (
    fileflux::core::classify::Reclaim,
    PathBuf,
    u64,
    u64,
    Option<std::time::SystemTime>,
    String,
);

fn keys(groups: &[cleanup::CleanupGroupRow]) -> Vec<RowKey> {
    let mut keys: Vec<RowKey> = groups
        .iter()
        .flat_map(|group| {
            group.folders.iter().map(|folder| {
                (
                    group.reclaim,
                    folder.path.clone(),
                    folder.bytes,
                    folder.items,
                    folder.modified,
                    folder.hint.clone(),
                )
            })
        })
        .collect();
    keys.sort();
    keys
}

#[test]
fn the_cleanup_tab_shows_the_streamed_candidates_while_the_walk_runs() -> io::Result<()> {
    let scratch = Scratch::new("cleanup-streamed")?;
    cleanup_fixture(scratch.path())?;
    let (tree, partial) = walked_with_stream(scratch.path())?;
    let mut session = UsageSession::walking(scratch.path().to_path_buf());
    assert!(
        session.cleanup.is_empty(),
        "nothing found before the first tick"
    );
    session.progress(partial);
    assert!(session.is_walking());
    let streamed = keys(&session.cleanup);
    assert_eq!(streamed.len(), 4, "{streamed:?}");
    // The streamed groups are the finished ones, hint and all.
    session.finish(tree);
    assert!(!session.is_walking());
    assert_eq!(streamed, keys(&session.cleanup));
    Ok(())
}

#[test]
fn the_streamed_groups_are_ranked_like_the_finished_ones() -> io::Result<()> {
    let scratch = Scratch::new("cleanup-ranked")?;
    cleanup_fixture(scratch.path())?;
    let (tree, partial) = walked_with_stream(scratch.path())?;
    let mut session = UsageSession::walking(scratch.path().to_path_buf());
    session.progress(partial);
    let totals: Vec<u64> = session.cleanup.iter().map(|group| group.total).collect();
    assert!(
        totals.windows(2).all(|pair| pair[0] >= pair[1]),
        "{totals:?}"
    );
    for group in session.cleanup.iter() {
        let sum: u64 = group.folders.iter().map(|folder| folder.bytes).sum();
        assert_eq!(group.total, sum);
        assert!(
            group
                .folders
                .windows(2)
                .all(|pair| pair[0].bytes >= pair[1].bytes)
        );
    }
    let finished = fileflux::core::insights::cleanup_candidates(&tree);
    let order: Vec<_> = session.cleanup.iter().map(|group| group.reclaim).collect();
    assert_eq!(
        order,
        finished
            .iter()
            .map(|group| group.reclaim)
            .collect::<Vec<_>>()
    );
    Ok(())
}

#[test]
fn a_candidate_found_later_joins_its_group_on_the_next_tick() -> io::Result<()> {
    let scratch = Scratch::new("cleanup-grows")?;
    cleanup_fixture(scratch.path())?;
    let (_, full) = walked_with_stream(scratch.path())?;
    let mut first = full.clone();
    first.candidates = std::sync::Arc::new(full.candidates.iter().take(1).cloned().collect());
    let mut session = UsageSession::walking(scratch.path().to_path_buf());
    session.progress(first);
    let before: usize = session
        .cleanup
        .iter()
        .map(|group| group.folders.len())
        .sum();
    assert_eq!(before, 1);
    session.progress(full);
    let after: usize = session
        .cleanup
        .iter()
        .map(|group| group.folders.len())
        .sum();
    assert_eq!(after, 4);
    Ok(())
}

#[test]
fn a_stopped_walk_keeps_the_candidates_it_found() -> io::Result<()> {
    let scratch = Scratch::new("cleanup-stopped")?;
    cleanup_fixture(scratch.path())?;
    let (_, partial) = walked_with_stream(scratch.path())?;
    let mut session = UsageSession::walking(scratch.path().to_path_buf());
    session.progress(partial);
    session.stop();
    assert!(!session.is_walking());
    assert_eq!(
        session
            .cleanup
            .iter()
            .map(|g| g.folders.len())
            .sum::<usize>(),
        4
    );
    Ok(())
}

#[test]
fn a_streamed_folder_can_be_marked_but_review_waits_for_the_end() -> io::Result<()> {
    let scratch = Scratch::new("cleanup-mark-streamed")?;
    cleanup_fixture(scratch.path())?;
    let (tree, partial) = walked_with_stream(scratch.path())?;
    let mut session = UsageSession::walking(scratch.path().to_path_buf());
    session.progress(partial);
    let folder = session
        .cleanup
        .first()
        .and_then(|group| group.folders.first())
        .map(|folder| (folder.path.clone(), folder.bytes))
        .ok_or_else(|| io::Error::other("nothing streamed"))?;
    session.set_mark(&folder.0, folder.1, true);
    assert!(session.is_marked(&folder.0));
    assert_eq!(session.marked_summary().count, 1);
    assert!(
        !session.review_ready(),
        "removing a folder under a running walk would change its totals"
    );
    session.finish(tree);
    assert!(
        session.is_marked(&folder.0),
        "the mark survives the end of the walk"
    );
    assert!(session.review_ready());
    assert_eq!(
        session.marked_summary().bytes,
        folder.1,
        "re-sized from the tree"
    );
    Ok(())
}

#[test]
fn every_folder_of_a_group_is_a_line_of_the_list() {
    use fileflux::core::classify::Reclaim;
    use fileflux::core::usage::StreamedCandidate;
    let candidates: Vec<StreamedCandidate> = (0..7)
        .map(|index| {
            StreamedCandidate::new(
                Reclaim::NodeModules,
                PathBuf::from(format!("/data/p{index}/node_modules")),
                1_000 - index,
                3,
                None,
                &["package.json"],
            )
        })
        .collect();
    let groups = cleanup::streamed_groups(&candidates);
    assert_eq!(groups.len(), 1);
    let lines = cleanup::lines(&groups, &BTreeSet::new(), |_| false);
    assert_eq!(
        lines.len(),
        1 + 7,
        "the header and all seven folders, none folded away"
    );
    let folders = lines
        .iter()
        .filter(|line| matches!(line, cleanup::Line::Folder { .. }))
        .count();
    assert_eq!(folders, 7);
    assert!(matches!(lines.first(), Some(cleanup::Line::Group { .. })));
    // The rows say what marks the folder safe, from the manifest beside it.
    assert!(
        groups[0]
            .folders
            .iter()
            .all(|folder| folder.hint == "beside package.json")
    );
}

#[test]
fn a_group_line_carries_the_state_of_its_marks() {
    use fileflux::core::classify::Reclaim;
    use fileflux::core::usage::StreamedCandidate;
    let candidates: Vec<StreamedCandidate> = (0..3)
        .map(|index| {
            StreamedCandidate::new(
                Reclaim::Cache,
                PathBuf::from(format!("/data/c{index}/.cache")),
                10 + index,
                1,
                None,
                &[],
            )
        })
        .collect();
    let groups = cleanup::streamed_groups(&candidates);
    let marked = PathBuf::from("/data/c2/.cache");
    let lines = cleanup::lines(&groups, &BTreeSet::new(), |path| path == marked);
    let Some(cleanup::Line::Group { state, .. }) = lines.first() else {
        panic!("no header");
    };
    assert_eq!(*state, cleanup::CheckState::Mixed);
    let checked: Vec<bool> = lines
        .iter()
        .filter_map(|line| match line {
            cleanup::Line::Folder { checked, .. } => Some(*checked),
            cleanup::Line::Group { .. } => None,
        })
        .collect();
    assert_eq!(checked.iter().filter(|checked| **checked).count(), 1);
}

// --- collapsing the cleanup groups --------------------------------------------------

/// Two groups: three `node_modules` and two caches.
fn two_groups() -> Vec<cleanup::CleanupGroupRow> {
    use fileflux::core::classify::Reclaim;
    use fileflux::core::usage::StreamedCandidate;
    let mut candidates: Vec<StreamedCandidate> = (0..3)
        .map(|index| {
            StreamedCandidate::new(
                Reclaim::NodeModules,
                PathBuf::from(format!("/data/p{index}/node_modules")),
                1_000 - index,
                3,
                None,
                &["package.json"],
            )
        })
        .collect();
    candidates.extend((0..2).map(|index| {
        StreamedCandidate::new(
            Reclaim::Cache,
            PathBuf::from(format!("/data/c{index}/.cache")),
            10 + index,
            1,
            None,
            &[],
        )
    }));
    cleanup::streamed_groups(&candidates)
}

#[test]
fn a_collapsed_group_contributes_only_its_header_line() {
    use fileflux::core::classify::Reclaim;
    let groups = two_groups();
    let collapsed = BTreeSet::from([Reclaim::NodeModules]);
    let lines = cleanup::lines(&groups, &collapsed, |_| false);
    // Header + header + two cache folders; the three node_modules are gone.
    assert_eq!(lines.len(), 1 + 1 + 2, "{lines:?}");
    assert!(matches!(
        lines.first(),
        Some(cleanup::Line::Group {
            group: 0,
            collapsed: true,
            ..
        })
    ));
    assert!(matches!(
        lines.get(1),
        Some(cleanup::Line::Group {
            group: 1,
            collapsed: false,
            ..
        })
    ));
    let folders_of_first = lines
        .iter()
        .filter(|line| matches!(line, cleanup::Line::Folder { group: 0, .. }))
        .count();
    assert_eq!(folders_of_first, 0);
}

#[test]
fn a_collapsed_header_keeps_the_state_of_its_marks() {
    use fileflux::core::classify::Reclaim;
    let groups = two_groups();
    let collapsed = BTreeSet::from([Reclaim::NodeModules]);
    let marked = PathBuf::from("/data/p1/node_modules");
    let lines = cleanup::lines(&groups, &collapsed, |path| path == marked);
    assert!(matches!(
        lines.first(),
        Some(cleanup::Line::Group {
            state: cleanup::CheckState::Mixed,
            collapsed: true,
            ..
        })
    ));
}

#[test]
fn toggling_a_group_collapses_it_and_toggling_again_opens_it() {
    use fileflux::core::classify::Reclaim;
    let mut session = UsageSession::walking(PathBuf::from("/data"));
    assert!(
        session.cleanup_collapsed.is_empty(),
        "every group starts open"
    );
    session.toggle_cleanup_group(Reclaim::Cache);
    assert!(session.cleanup_collapsed.contains(&Reclaim::Cache));
    session.toggle_cleanup_group(Reclaim::Cache);
    assert!(session.cleanup_collapsed.is_empty());
}

#[test]
fn collapsed_groups_stay_collapsed_across_a_streamed_update_and_the_finish() -> io::Result<()> {
    use fileflux::core::classify::Reclaim;
    let scratch = Scratch::new("cleanup-collapsed-stream")?;
    cleanup_fixture(scratch.path())?;
    let (tree, full) = walked_with_stream(scratch.path())?;
    let mut first = full.clone();
    first.candidates = std::sync::Arc::new(full.candidates.iter().take(1).cloned().collect());
    let mut session = UsageSession::walking(scratch.path().to_path_buf());
    session.progress(first);
    session.toggle_cleanup_group(Reclaim::CargoTarget);
    session.progress(full);
    assert!(session.cleanup_collapsed.contains(&Reclaim::CargoTarget));
    session.finish(tree);
    assert!(session.cleanup_collapsed.contains(&Reclaim::CargoTarget));
    let lines = cleanup::lines(&session.cleanup, &session.cleanup_collapsed, |_| false);
    let cargo = session
        .cleanup
        .iter()
        .position(|group| group.reclaim == Reclaim::CargoTarget)
        .ok_or_else(|| io::Error::other("no cargo group"))?;
    assert!(
        !lines
            .iter()
            .any(|line| matches!(line, cleanup::Line::Folder { group, .. } if *group == cargo))
    );
    Ok(())
}

#[test]
fn analyze_again_keeps_the_collapsed_groups_of_the_same_root_only() -> io::Result<()> {
    use fileflux::core::classify::Reclaim;
    let scratch = Scratch::new("cleanup-collapsed-again")?;
    let root = scratch.path();
    sample(root)?;
    let mut session = analysed(root, "/dev/sda1")?;
    session.toggle_cleanup_group(Reclaim::NodeModules);
    let again = UsageSession::again(Some(session), root.to_path_buf());
    assert!(again.cleanup_collapsed.contains(&Reclaim::NodeModules));

    let other = UsageSession::again(Some(again), root.join("b"));
    assert!(
        other.cleanup_collapsed.is_empty(),
        "another root opens every group"
    );
    Ok(())
}
