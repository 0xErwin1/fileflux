//! The squarified layout itself, and the reverse hit test over its output.

use super::{Kind, Rect, Tile, TileId};

/// How much of the tree to draw, and how finely.
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    /// Nesting levels drawn at once: `1` draws only the children of the root.
    pub max_depth: u32,
    /// Children drawn per folder. The rest merge into one `Others` tile, so a
    /// folder of a million files costs no more than this many rectangles.
    pub max_children: usize,
    /// The smallest readable tile: one narrower or shorter than this is not
    /// drawn on its own but merged into its folder's `Others`.
    pub min_tile: f32,
    /// Gap between the siblings inside a folder.
    pub padding: f32,
    /// Wider gap between the top-level tiles, so the first level of structure
    /// reads before the detail inside it.
    pub padding_outer: f32,
    /// Height of the name band a top-level folder keeps.
    pub header: f32,
    /// Height of the slimmer band a deeper folder keeps.
    pub header_inner: f32,
    /// The width below which a folder is drawn closed: its name would not fit
    /// in its band.
    pub header_min_width: f32,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            max_depth: 4,
            max_children: 96,
            min_tile: 5.0,
            padding: 1.0,
            padding_outer: 3.0,
            header: 20.0,
            header_inner: 15.0,
            header_min_width: 44.0,
        }
    }
}

/// What the layout needs from the tree, and all it may know about it.
///
/// Display-independent: no names, no paths, no colours and no sizes in
/// pixels, so any arena can answer and the geometry stays testable as
/// numbers.
pub trait Tree {
    /// The bytes the node occupies.
    fn size(&self, id: TileId) -> u64;
    /// Whether the node can be opened.
    fn is_folder(&self, id: TileId) -> bool;
    /// How many children the node has.
    fn child_count(&self, id: TileId) -> usize;
    /// The child at `index`, in the tree's own order.
    fn child(&self, id: TileId, index: usize) -> Option<TileId>;
}

/// Lay out the children of `root` inside `area`, in unzoomed pixels.
///
/// Tiles come parent before their own children, which is what lets a view
/// paint in order and hit-test in reverse. `depth` starts at `0` for the
/// children of `root`; the root's own tile is not part of the result.
pub fn layout<T: Tree + ?Sized>(
    tree: &T,
    root: TileId,
    area: Rect,
    options: &Options,
) -> Vec<Tile> {
    let mut tiles = Vec::new();
    place(tree, root, area, 0, options, &mut tiles);
    tiles
}

/// Place the children of `parent` inside `area`, then their own children.
fn place<T: Tree + ?Sized>(
    tree: &T,
    parent: TileId,
    area: Rect,
    depth: u32,
    options: &Options,
    out: &mut Vec<Tile>,
) {
    if depth >= options.max_depth || area.w <= 0.0 || area.h <= 0.0 {
        return;
    }
    let mut ranked: Vec<(TileId, u64)> = (0..tree.child_count(parent))
        .filter_map(|index| tree.child(parent, index))
        .map(|id| (id, tree.size(id)))
        // A child of no measurable size has no area to draw: it is not a
        // tile, and it is not part of the folder's `Others` either.
        .filter(|(_, bytes)| *bytes > 0)
        .collect();
    if ranked.is_empty() {
        return;
    }

    // Biggest first, and among equals the one the tree lists first, so a
    // layout is reproducible. Only the children that get a tile need
    // ordering: the rest are summed, so a folder of a million files is
    // partitioned around the cut instead of sorted, on every resize.
    let by_size = |left: &(TileId, u64), right: &(TileId, u64)| {
        right.1.cmp(&left.1).then(left.0.cmp(&right.0))
    };
    let mut others: Option<(usize, u64)> = None;
    let mut kept: Vec<(TileId, u64)>;
    if options.max_children < ranked.len() {
        ranked.select_nth_unstable_by(options.max_children, by_size);
        let (head, tail) = ranked.split_at(options.max_children);
        let bytes = tail.iter().map(|(_, bytes)| *bytes).sum();
        others = Some((tail.len(), bytes));
        kept = head.to_vec();
        kept.sort_unstable_by(by_size);
    } else {
        ranked.sort_unstable_by(by_size);
        kept = ranked;
    }

    // A tile too small to read is merged into `Others` and the layout is
    // redone, because the merged tile's own share changes the rest. The
    // largest child never merges away: a folder that fits nothing but one
    // sliver is better drawn as that sliver than as a meaningless `Others`.
    // Each pass removes at least one child, so the loop is bounded.
    let padding = if depth == 0 {
        options.padding_outer
    } else {
        options.padding
    };
    let mut values = tile_values(&kept, others);
    let mut rects = squarify(&values, area);
    let mut passes = kept.len() + 1;
    while passes > 0 {
        passes -= 1;
        let mut survivors = Vec::with_capacity(kept.len());
        let mut merged = (0usize, 0u64);
        for (slot, (id, bytes)) in kept.iter().enumerate() {
            let rect = rects
                .get(slot)
                .map_or(Rect::EMPTY, |rect| rect.inset(padding));
            let too_small = rect.w < options.min_tile || rect.h < options.min_tile;
            if slot > 0 && too_small {
                merged = (merged.0 + 1, merged.1 + bytes);
            } else {
                survivors.push((*id, *bytes));
            }
        }
        if merged.0 == 0 {
            break;
        }
        kept = survivors;
        others = Some(match others {
            Some((count, bytes)) => (count + merged.0, bytes + merged.1),
            None => merged,
        });
        values = tile_values(&kept, others);
        rects = squarify(&values, area);
    }

    for (slot, (id, _)) in kept.iter().enumerate() {
        let Some(raw) = rects.get(slot) else {
            break;
        };
        let rect = raw.inset(padding);
        if slot > 0 && (rect.w < options.min_tile || rect.h < options.min_tile) {
            continue;
        }
        let folder = tree.is_folder(*id);
        let open = folder && depth + 1 < options.max_depth;
        let header = open.then(|| header_band(rect, options, depth)).flatten();
        out.push(Tile {
            id: Some(*id),
            rect,
            depth,
            kind: if folder { Kind::Folder } else { Kind::File },
            header,
        });
        if let Some(header) = header {
            place(
                tree,
                *id,
                rect.with_top(header.bottom()),
                depth + 1,
                options,
                out,
            );
        }
    }

    let merged_tile = others.and_then(|(count, bytes)| {
        let rect = rects.get(kept.len())?.inset(padding);
        let readable = rect.w >= options.min_tile && rect.h >= options.min_tile;
        readable.then_some((count, bytes, rect))
    });
    if let Some((count, bytes, rect)) = merged_tile {
        out.push(Tile {
            id: None,
            rect,
            depth,
            kind: Kind::Others { count, bytes },
            header: None,
        });
    }
}

/// The values to squarify at one level: the kept children, then their merged
/// tail. Bytes fit in an `f64` exactly, and the ratios stay precise there.
fn tile_values(kept: &[(TileId, u64)], others: Option<(usize, u64)>) -> Vec<f64> {
    let mut values: Vec<f64> = kept.iter().map(|(_, bytes)| *bytes as f64).collect();
    if let Some((_, bytes)) = others {
        values.push(bytes as f64);
    }
    values
}

/// The band a folder keeps for its own name, or `None` when the tile has no
/// room for one and must stay closed.
///
/// A closed folder draws no children: its name over its own children would be
/// worse than one level less of detail, and zooming in gives it the room back.
fn header_band(rect: Rect, options: &Options, depth: u32) -> Option<Rect> {
    if rect.w < options.header_min_width {
        return None;
    }
    let height = if depth == 0 {
        options.header
    } else {
        options.header_inner
    };
    if rect.h - height < options.min_tile * 3.0 {
        return None;
    }
    Some(Rect::new(rect.x, rect.y, rect.w, height))
}

/// Split `area` into one rectangle per value, proportional to it.
///
/// The rectangles come back in the order of `values`, not in layout order.
/// Values at or below zero get an empty rectangle.
fn squarify(values: &[f64], area: Rect) -> Vec<Rect> {
    let mut rects = vec![Rect::EMPTY; values.len()];
    let total: f64 = values.iter().filter(|value| **value > 0.0).sum();
    if total <= 0.0 || area.w <= 0.0 || area.h <= 0.0 {
        return rects;
    }

    // Largest first, and of two equals the earlier value, so the output does
    // not depend on the sort being stable.
    let mut ranked: Vec<(usize, f64)> = values
        .iter()
        .enumerate()
        .filter(|(_, value)| **value > 0.0)
        .map(|(index, value)| (index, *value))
        .collect();
    ranked.sort_unstable_by(|left, right| right.1.total_cmp(&left.1).then(left.0.cmp(&right.0)));

    let scale = f64::from(area.w) * f64::from(area.h) / total;
    let areas: Vec<(usize, f64)> = ranked
        .iter()
        .map(|(index, value)| (*index, value * scale))
        .collect();

    let mut free = area;
    let mut start = 0;
    while let Some((_, first)) = areas.get(start) {
        if free.w <= 0.0 || free.h <= 0.0 {
            break;
        }
        let side = f64::from(free.w.min(free.h));
        let mut end = start + 1;
        let mut row_sum = *first;
        let mut row_worst = worst_ratio(row_areas(&areas, start, end), row_sum, side);
        while let Some((_, next)) = areas.get(end) {
            let candidate_sum = row_sum + *next;
            let candidate_worst =
                worst_ratio(row_areas(&areas, start, end + 1), candidate_sum, side);
            if candidate_worst > row_worst {
                break;
            }
            row_sum = candidate_sum;
            row_worst = candidate_worst;
            end += 1;
        }

        let row = areas.get(start..end).unwrap_or(&[]);
        if free.w >= free.h {
            // A vertical strip on the left; the row stacks top to bottom.
            let strip_w = ((row_sum / f64::from(free.h)) as f32).clamp(0.0, free.w);
            let mut y = free.y;
            for (index, area) in row {
                let height = if strip_w > 0.0 {
                    ((area / f64::from(strip_w)) as f32)
                        .min(free.bottom() - y)
                        .max(0.0)
                } else {
                    0.0
                };
                if let Some(slot) = rects.get_mut(*index) {
                    *slot = Rect::new(free.x, y, strip_w, height);
                }
                y += height;
            }
            free = Rect::new(
                free.x + strip_w,
                free.y,
                (free.w - strip_w).max(0.0),
                free.h,
            );
        } else {
            // A horizontal strip along the top; the row runs left to right.
            let strip_h = ((row_sum / f64::from(free.w)) as f32).clamp(0.0, free.h);
            let mut x = free.x;
            for (index, area) in row {
                let width = if strip_h > 0.0 {
                    ((area / f64::from(strip_h)) as f32)
                        .min(free.right() - x)
                        .max(0.0)
                } else {
                    0.0
                };
                if let Some(slot) = rects.get_mut(*index) {
                    *slot = Rect::new(x, free.y, width, strip_h);
                }
                x += width;
            }
            free = Rect::new(
                free.x,
                free.y + strip_h,
                free.w,
                (free.h - strip_h).max(0.0),
            );
        }
        start = end;
    }
    rects
}

/// The areas of the row `start..end`, in layout order.
fn row_areas(areas: &[(usize, f64)], start: usize, end: usize) -> impl Iterator<Item = f64> + '_ {
    areas
        .get(start..end)
        .unwrap_or(&[])
        .iter()
        .map(|(_, area)| *area)
}

/// Worst (largest) aspect ratio in a row of `areas` laid along `side`.
fn worst_ratio(areas: impl Iterator<Item = f64>, row_sum: f64, side: f64) -> f64 {
    if row_sum <= 0.0 || side <= 0.0 {
        return f64::INFINITY;
    }
    let thickness = row_sum / side;
    areas.fold(0.0_f64, |worst, area| {
        if area <= 0.0 || thickness <= 0.0 {
            return worst;
        }
        let other = area / thickness;
        worst.max((thickness / other).max(other / thickness))
    })
}

/// The deepest tile containing a point, in unzoomed layout pixels.
///
/// A point on a folder's name band returns that folder, because the band sits
/// in the folder and no child is drawn over it. Children are emitted after
/// their parent and inset inside it, so the last match of a reverse scan is
/// the most specific one.
pub fn hit(tiles: &[Tile], x: f32, y: f32) -> Option<&Tile> {
    tiles.iter().rev().find(|tile| tile.rect.contains(x, y))
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::indexing_slicing, clippy::panic)]
mod tests {
    use super::*;
    use crate::core::treemap::fixtures::{Fixture, Spec, dir, file, tree};

    fn area() -> Rect {
        Rect::new(0.0, 0.0, 800.0, 600.0)
    }

    /// No gaps and no bands: areas can be compared without counting pixels.
    fn plain() -> Options {
        Options {
            padding: 0.0,
            padding_outer: 0.0,
            header: 0.0,
            header_inner: 0.0,
            ..Options::default()
        }
    }

    fn laid_out(spec: &Spec, options: &Options) -> (Fixture, Vec<Tile>) {
        let (fixture, root) = tree(spec);
        let tiles = layout(&fixture, root, area(), options);
        (fixture, tiles)
    }

    fn tile_of(tiles: &[Tile], id: TileId) -> &Tile {
        tiles
            .iter()
            .find(|tile| tile.id == Some(id))
            .expect("a tile for the node")
    }

    fn contains(outer: Rect, inner: Rect) -> bool {
        inner.x >= outer.x - 0.01
            && inner.y >= outer.y - 0.01
            && inner.right() <= outer.right() + 0.01
            && inner.bottom() <= outer.bottom() + 0.01
    }

    /// Value proportional to the size of each tile, on one area. The naive
    /// alternative the squarified layout has to beat.
    fn slice_and_dice(values: &[f64], area: Rect) -> Vec<Rect> {
        let total: f64 = values.iter().sum();
        let mut rects = Vec::new();
        let mut free = area;
        let mut remaining = total;
        for value in values {
            let share = (*value / remaining).clamp(0.0, 1.0) as f32;
            let (rect, rest) = if free.w >= free.h {
                let w = free.w * share;
                (
                    Rect::new(free.x, free.y, w, free.h),
                    Rect::new(free.x + w, free.y, free.w - w, free.h),
                )
            } else {
                let h = free.h * share;
                (
                    Rect::new(free.x, free.y, free.w, h),
                    Rect::new(free.x, free.y + h, free.w, free.h - h),
                )
            };
            rects.push(rect);
            free = rest;
            remaining -= value;
        }
        rects
    }

    fn worst_ratio(rects: &[Rect]) -> f32 {
        rects.iter().fold(0.0_f32, |worst, rect| {
            if rect.w <= 0.0 || rect.h <= 0.0 {
                return worst;
            }
            worst.max((rect.w / rect.h).max(rect.h / rect.w))
        })
    }

    #[test]
    fn each_tile_gets_the_area_of_its_size() {
        let spec = dir(&[file(50), file(30), file(20)]);
        let (_, tiles) = laid_out(&spec, &plain());
        assert_eq!(tiles.len(), 3);
        let total = area().area();
        for (id, share) in [(0, 0.5), (1, 0.3), (2, 0.2)] {
            let covered = tile_of(&tiles, id).rect.area() / total;
            assert!(
                (covered - share).abs() < 0.01,
                "tile {id} covers {covered}, expected {share}"
            );
        }
    }

    #[test]
    fn squarify_fills_the_area_and_stays_inside_it() {
        let values = [40.0, 30.0, 20.0, 5.0, 3.0, 2.0];
        let rects = squarify(&values, area());
        let covered: f32 = rects.iter().map(Rect::area).sum();
        assert!(
            (covered - area().area()).abs() < 1.0,
            "covered {covered} of {}",
            area().area()
        );
        assert!(rects.iter().all(|rect| contains(area(), *rect)));
    }

    #[test]
    fn squarify_survives_degenerate_input() {
        assert!(squarify(&[], area()).is_empty());
        assert!(
            squarify(&[0.0, 0.0], area())
                .iter()
                .all(|rect| rect.area().abs() < f32::EPSILON)
        );
        assert!(
            squarify(&[1.0], Rect::new(0.0, 0.0, 0.0, 10.0))[0]
                .area()
                .abs()
                < f32::EPSILON
        );
        assert!(
            squarify(&[1.0, f64::NAN], area())
                .iter()
                .all(|r| r.w >= 0.0)
        );
    }

    #[test]
    fn squarified_tiles_are_less_elongated_than_slice_and_dice() {
        // A folder of similar children, which is what a disk usage chart is
        // made of: slice and dice turns its first cut into a sliver.
        let values = [10.0, 9.0, 8.0, 7.0, 6.0, 5.0, 4.0, 3.0, 2.0, 1.0];
        let squarified = worst_ratio(&squarify(&values, area()));
        let diced = worst_ratio(&slice_and_dice(&values, area()));
        assert!(
            squarified < diced,
            "squarified worst ratio {squarified} is not better than {diced}"
        );
        assert!(squarified <= 3.0, "squarified worst ratio {squarified}");

        // The canonical squarify example stays legible too: 6, 6, 4, 3, 2, 2,
        // 1 on a 6 by 4 canvas.
        let canonical = squarify(
            &[6.0, 6.0, 4.0, 3.0, 2.0, 2.0, 1.0],
            Rect::new(0.0, 0.0, 600.0, 400.0),
        );
        assert!(
            worst_ratio(&canonical) <= 3.0,
            "{}",
            worst_ratio(&canonical)
        );
    }

    #[test]
    fn every_tile_sits_inside_the_body_of_its_parent() {
        let spec = dir(&[
            dir(&[file(200), dir(&[file(120), file(90)])]),
            file(150),
            dir(&[file(70)]),
        ]);
        let (_, tiles) = laid_out(&spec, &Options::default());
        assert!(tiles.len() > 4, "the fixture draws a few levels");
        for tile in tiles.iter().filter(|tile| tile.depth > 0) {
            let parent = tiles.iter().find(|candidate| {
                candidate.depth + 1 == tile.depth && contains(candidate.body(), tile.rect)
            });
            let parent = parent.expect("a parent body holds every tile");
            assert!(
                parent.header.is_some(),
                "a tile is only laid out inside an open folder"
            );
            assert!(
                parent
                    .header
                    .is_some_and(|header| tile.rect.y >= header.bottom() - 0.01),
                "no tile is drawn under its parent's name"
            );
        }
    }

    #[test]
    fn a_parent_tile_comes_before_its_children() {
        let spec = dir(&[dir(&[dir(&[file(80), file(40)]), file(20)]), file(10)]);
        let (_, tiles) = laid_out(&spec, &Options::default());
        for (index, tile) in tiles.iter().enumerate() {
            if tile.depth == 0 {
                continue;
            }
            let parent = tiles
                .iter()
                .position(|candidate| {
                    candidate.depth + 1 == tile.depth && contains(candidate.body(), tile.rect)
                })
                .expect("a parent");
            assert!(parent < index, "the parent is drawn first");
        }
    }

    #[test]
    fn the_tail_of_a_long_child_list_merges_into_others() {
        let children: Vec<Spec> = (0..10).map(|index| file(10 - index)).collect();
        let spec = Spec::Dir(children);
        let options = Options {
            max_children: 4,
            ..plain()
        };
        let (fixture, tiles) = laid_out(&spec, &options);
        let root = 10;
        assert_eq!(fixture.children_of(root).len(), 10);

        let others: Vec<&Tile> = tiles
            .iter()
            .filter(|tile| matches!(tile.kind, Kind::Others { .. }))
            .collect();
        assert_eq!(others.len(), 1);
        let others = others[0];
        assert_eq!(
            others.kind,
            Kind::Others {
                count: 6,
                bytes: 21
            }
        );
        assert_eq!(others.id, None);
        assert_eq!(tiles.len(), 5, "four kept tiles and the merge");

        let drawn: u64 = tiles
            .iter()
            .map(|tile| match tile.kind {
                Kind::Others { bytes, .. } => bytes,
                Kind::File => fixture.size_of(tile.id.expect("a kept child")),
                Kind::Folder => 0,
            })
            .sum();
        let counted: usize = tiles
            .iter()
            .map(|tile| match tile.kind {
                Kind::Others { count, .. } => count,
                _ => 1,
            })
            .sum();
        assert_eq!(drawn, 55, "every byte is accounted for");
        assert_eq!(counted, 10, "and every child is in exactly one tile");
    }

    #[test]
    fn a_huge_folder_keeps_only_the_biggest_children() {
        let spec = Spec::Dir((0..20_000).map(|index| file(20_000 - index)).collect());
        let options = Options {
            min_tile: 1.0,
            ..plain()
        };
        let started = std::time::Instant::now();
        let (fixture, tiles) = laid_out(&spec, &options);
        let elapsed = started.elapsed();
        assert!(
            elapsed < std::time::Duration::from_secs(5),
            "the cut through 20 000 children took {elapsed:?}"
        );

        let root = 20_000;
        let mut expected: Vec<(TileId, u64)> = fixture
            .children_of(root)
            .iter()
            .map(|id| (*id, fixture.size_of(*id)))
            .collect();
        expected.sort_unstable_by_key(|(_, bytes)| std::cmp::Reverse(*bytes));
        let (kept, tail) = expected.split_at(options.max_children);

        let drawn: Vec<TileId> = tiles.iter().filter_map(|tile| tile.id).collect();
        let mut wanted: Vec<TileId> = kept.iter().map(|(id, _)| *id).collect();
        wanted.sort_unstable();
        let mut drawn_sorted = drawn.clone();
        drawn_sorted.sort_unstable();
        assert_eq!(
            drawn_sorted, wanted,
            "the biggest children are the ones drawn"
        );
        assert_eq!(drawn.len(), options.max_children);

        let others = tiles
            .iter()
            .find(|tile| matches!(tile.kind, Kind::Others { .. }))
            .expect("the rest is merged");
        assert_eq!(
            others.kind,
            Kind::Others {
                count: tail.len(),
                bytes: tail.iter().map(|(_, bytes)| bytes).sum(),
            }
        );
    }

    #[test]
    fn zero_byte_children_draw_nothing() {
        let spec = dir(&[file(100), file(0), file(0)]);
        let (_, tiles) = laid_out(&spec, &plain());
        assert_eq!(tiles.len(), 1);
        assert_eq!(tiles[0].id, Some(0));
        assert!(tiles.iter().all(|tile| tile.rect.w.is_finite()
            && tile.rect.h.is_finite()
            && tile.rect.area() > 0.0));

        let empty = dir(&[file(0), file(0)]);
        let (_, tiles) = laid_out(&empty, &plain());
        assert!(tiles.is_empty(), "an all-zero folder draws no tile");
    }

    #[test]
    fn a_folder_keeps_a_name_band_only_when_it_has_room() {
        let spec = dir(&[dir(&[file(200), file(100)]), file(60)]);
        let (_, tiles) = laid_out(&spec, &Options::default());
        let folder = tiles
            .iter()
            .find(|tile| tile.kind == Kind::Folder && tile.depth == 0)
            .expect("a top-level folder");
        let header = folder.header.expect("room for a band");
        assert!((header.y - folder.rect.y).abs() < f32::EPSILON);
        assert!((header.h - Options::default().header).abs() < f32::EPSILON);
        assert!(tiles.iter().any(|tile| tile.depth == 1), "and it is open");

        // Too narrow for the name: the folder stays closed.
        let narrow = Options {
            header_min_width: 700.0,
            ..Options::default()
        };
        let (_, tiles) = laid_out(&spec, &narrow);
        let folder = tiles
            .iter()
            .find(|tile| tile.kind == Kind::Folder)
            .expect("a top-level folder");
        assert_eq!(folder.header, None);
        assert!(tiles.iter().all(|tile| tile.depth == 0), "and closed");

        // No room left under the band: closed too.
        let short = Options {
            min_tile: 300.0,
            ..Options::default()
        };
        let (_, tiles) = laid_out(&spec, &short);
        assert!(
            tiles
                .iter()
                .all(|tile| tile.header.is_none() && tile.depth == 0)
        );

        // And a folder at the last drawn level has no band to open with.
        let shallow = Options {
            max_depth: 1,
            ..Options::default()
        };
        let (_, tiles) = laid_out(&spec, &shallow);
        assert!(
            tiles
                .iter()
                .all(|tile| tile.depth == 0 && tile.header.is_none())
        );
    }

    #[test]
    fn hit_returns_the_deepest_tile_and_the_band_of_a_folder() {
        let spec = dir(&[dir(&[file(200), file(100)]), file(60)]);
        let (_, tiles) = laid_out(&spec, &Options::default());
        let folder = tiles
            .iter()
            .find(|tile| tile.kind == Kind::Folder)
            .expect("a folder");
        let child = tiles
            .iter()
            .find(|tile| tile.depth == 1)
            .expect("a child of the folder");

        let centre = (
            child.rect.x + child.rect.w / 2.0,
            child.rect.y + child.rect.h / 2.0,
        );
        assert_eq!(hit(&tiles, centre.0, centre.1), Some(child));

        let header = folder.header.expect("a band");
        let band = (header.x + header.w / 2.0, header.y + header.h / 2.0);
        assert_eq!(hit(&tiles, band.0, band.1), Some(folder));

        assert_eq!(hit(&tiles, -10.0, -10.0), None);
    }
}
