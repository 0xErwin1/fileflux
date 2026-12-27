//! The squarified layout itself, and the reverse hit test over its output.

use super::{Kind, Rect, Size, Tile, TileId};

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
    /// The least room a folder needs left for its children, after its own
    /// name band, to be drawn open: it opens while the area for its children
    /// is at least this wide and this tall, and is a leaf otherwise.
    pub min_open: f32,
    /// Gap between the siblings inside a folder.
    pub padding: f32,
    /// Wider gap between the top-level tiles, so the first level of structure
    /// reads before the detail inside it.
    pub padding_outer: f32,
    /// Height of the name band a top-level folder keeps.
    pub header: f32,
    /// Height of the slimmer band a deeper folder keeps.
    pub header_inner: f32,
    /// The width below which a folder keeps no name band: it would not fit.
    /// Such a folder still opens, children over its whole rectangle, when
    /// that holds `min_open`.
    pub header_min_width: f32,
    /// Round every tile's edges to whole pixels, so a separator one pixel
    /// wide is exact and tiles never blur.
    pub snap: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            max_depth: 4,
            max_children: 96,
            min_tile: 5.0,
            min_open: 15.0,
            padding: 1.0,
            padding_outer: 3.0,
            header: 20.0,
            header_inner: 15.0,
            header_min_width: 44.0,
            snap: false,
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

/// The narrowest strip a dominant child may leave the rest of its page before
/// it is given a page to itself, in pixels.
const MIN_REST: f32 = 120.0;
/// How much of the next page a first page that overflows leaves in view.
const PEEK: f32 = 48.0;

/// Lay out the children of `root` for a map of `viewport`, left to right in as
/// many pages as it takes to keep the siblings of a dominant child readable,
/// and return the tiles with the size of the content they cover.
///
/// The first page is the map's width, less [`PEEK`] when another one follows,
/// and the following ones are half the map's width, all at its height. The
/// largest child not placed yet is dominant when it is bigger than all the
/// others together and would leave them a strip narrower than [`MIN_REST`] of
/// its page. It then gets the page to itself and they go on to the next one, at
/// their own scale: areas compare only within a page. Otherwise the rest share
/// the page, laid out by [`layout`]. With no dominant child, or on a map
/// narrower than twice [`MIN_REST`], that is one page: exactly [`layout`] over
/// the map.
pub fn layout_wide<T: Tree + ?Sized>(
    tree: &T,
    root: TileId,
    viewport: Size,
    options: &Options,
) -> (Vec<Tile>, Size) {
    let mut rest: Vec<(TileId, u64)> = (0..tree.child_count(root))
        .filter_map(|index| tree.child(root, index))
        .map(|id| (id, tree.size(id)))
        .filter(|(_, bytes)| *bytes > 0)
        .collect();
    let mut listed: u64 = rest.iter().map(|(_, bytes)| *bytes).sum();
    let unlisted = tree.size(root).saturating_sub(listed);
    let overflows = viewport.w >= 2.0 * MIN_REST;
    let mut tiles = Vec::new();
    let mut x = 0.0;
    loop {
        let first = tiles.is_empty();
        let page_w = if first {
            viewport.w
        } else {
            (viewport.w / 2.0).round()
        };
        let dominant = (overflows && rest.len() > 1)
            .then(|| {
                rest.iter()
                    .enumerate()
                    .max_by(|(_, left), (_, right)| left.1.cmp(&right.1).then(right.0.cmp(&left.0)))
                    .map(|(at, (_, bytes))| (at, *bytes))
            })
            .flatten()
            .filter(|(_, bytes)| {
                let others = listed - bytes + unlisted;
                // Bigger than all the others too: on a page narrower than
                // twice `MIN_REST` the strip alone would call every one of
                // many equal children dominant.
                *bytes > others
                    && (others as f64) * f64::from(page_w)
                        < f64::from(MIN_REST) * (others as f64 + *bytes as f64)
            });
        let Some((at, bytes)) = dominant else {
            let page = Page {
                tree,
                root,
                size: listed + unlisted,
                children: &rest,
            };
            let area = Rect::new(x, 0.0, page_w, viewport.h);
            tiles.extend(layout(&page, root, area, options));
            return (tiles, Size::new(x + page_w, viewport.h));
        };
        let width = if first {
            (viewport.w - PEEK).round()
        } else {
            page_w
        };
        let child = [rest.swap_remove(at)];
        listed -= bytes;
        let page = Page {
            tree,
            root,
            size: bytes,
            children: &child,
        };
        let area = Rect::new(x, 0.0, width, viewport.h);
        tiles.extend(layout(&page, root, area, options));
        x += width;
    }
}

/// One page of a wide layout: the tree, with the root's children narrowed to
/// the ones the page holds.
struct Page<'a, T: ?Sized> {
    tree: &'a T,
    root: TileId,
    /// What the root weighs on this page.
    size: u64,
    children: &'a [(TileId, u64)],
}

impl<T: Tree + ?Sized> Tree for Page<'_, T> {
    fn size(&self, id: TileId) -> u64 {
        if id == self.root {
            self.size
        } else {
            self.tree.size(id)
        }
    }

    fn is_folder(&self, id: TileId) -> bool {
        self.tree.is_folder(id)
    }

    fn child_count(&self, id: TileId) -> usize {
        if id == self.root {
            self.children.len()
        } else {
            self.tree.child_count(id)
        }
    }

    fn child(&self, id: TileId, index: usize) -> Option<TileId> {
        if id == self.root {
            self.children.get(index).map(|(id, _)| *id)
        } else {
            self.tree.child(id, index)
        }
    }
}

/// Place the children of `parent` inside `area`, then their own children.
///
/// Returns whether any child got a tile of its own. A folder whose children
/// all fold into `Others` has nothing to show that the folder's own tile does
/// not, so the caller keeps it a leaf.
fn place<T: Tree + ?Sized>(
    tree: &T,
    parent: TileId,
    area: Rect,
    depth: u32,
    options: &Options,
    out: &mut Vec<Tile>,
) -> bool {
    if depth >= options.max_depth || area.w <= 0.0 || area.h <= 0.0 {
        return false;
    }
    let mut ranked: Vec<(TileId, u64)> = (0..tree.child_count(parent))
        .filter_map(|index| tree.child(parent, index))
        .map(|id| (id, tree.size(id)))
        // A child of no measurable size has no area to draw: it is not a
        // tile, and it is not part of the folder's `Others` either.
        .filter(|(_, bytes)| *bytes > 0)
        .collect();
    if ranked.is_empty() {
        return false;
    }
    // The bytes the folder holds that none of its children account for
    // (entries the analysis does not list) are part of its `Others` too, so
    // the parent stays honest about where its bytes are.
    let listed: u64 = ranked.iter().map(|(_, bytes)| *bytes).sum();
    let unlisted = tree.size(parent).saturating_sub(listed);

    // Biggest first, and among equals the one the tree lists first, so a
    // layout is reproducible. Only the children that get a tile need
    // ordering: the rest are summed, so a folder of a million files is
    // partitioned around the cut instead of sorted, on every resize.
    let by_size = |left: &(TileId, u64), right: &(TileId, u64)| {
        right.1.cmp(&left.1).then(left.0.cmp(&right.0))
    };
    let mut others: Option<(usize, u64)> = (unlisted > 0).then_some((0, unlisted));
    let mut kept: Vec<(TileId, u64)>;
    if options.max_children < ranked.len() {
        ranked.select_nth_unstable_by(options.max_children, by_size);
        let (head, tail) = ranked.split_at(options.max_children);
        let bytes: u64 = tail.iter().map(|(_, bytes)| *bytes).sum();
        others = Some(match others {
            Some((count, rest)) => (count + tail.len(), rest + bytes),
            None => (tail.len(), bytes),
        });
        kept = head.to_vec();
        kept.sort_unstable_by(by_size);
    } else {
        ranked.sort_unstable_by(by_size);
        kept = ranked;
    }

    // A tile too small to read is merged into `Others` and the layout is
    // redone, because the merged tile's own share changes the rest. Each pass
    // removes at least one child, so the loop is bounded.
    let padding = if depth == 0 {
        options.padding_outer
    } else {
        options.padding
    };
    let mut values = tile_values(&kept, others);
    let mut rects = placed(&values, area, options);
    let mut passes = kept.len() + 1;
    while passes > 0 {
        passes -= 1;
        let mut survivors = Vec::with_capacity(kept.len());
        let mut merged = (0usize, 0u64);
        for (slot, (id, bytes)) in kept.iter().enumerate() {
            let rect = rects
                .get(slot)
                .map_or(Rect::EMPTY, |rect| rect.inset(padding));
            if too_small(rect, options) {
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
        rects = placed(&values, area, options);
    }
    if kept.is_empty() {
        return false;
    }

    for (slot, (id, _)) in kept.iter().enumerate() {
        let Some(raw) = rects.get(slot) else {
            break;
        };
        let rect = raw.inset(padding);
        let folder = tree.is_folder(*id);
        let at = out.len();
        out.push(Tile {
            id: Some(*id),
            rect,
            depth,
            kind: if folder { Kind::Folder } else { Kind::File },
            header: None,
        });
        if !folder || depth + 1 >= options.max_depth {
            continue;
        }
        let Some((header, inner)) = open_area(rect, options, depth) else {
            continue;
        };
        if place(tree, *id, inner, depth + 1, options, out)
            && let Some(tile) = out.get_mut(at)
        {
            tile.header = Some(header);
        }
    }

    let merged_tile = others.and_then(|(count, bytes)| {
        let rect = rects.get(kept.len())?.inset(padding);
        (!too_small(rect, options)).then_some((count, bytes, rect))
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
    true
}

/// Whether a tile is too thin to be drawn on its own.
fn too_small(rect: Rect, options: &Options) -> bool {
    rect.w < options.min_tile || rect.h < options.min_tile
}

/// The rectangles of `values` in `area`, on whole pixels: each edge is
/// rounded once, so two neighbours share the same edge and a separator of one
/// pixel is exact at any size.
fn placed(values: &[f64], area: Rect, options: &Options) -> Vec<Rect> {
    let rects = squarify(values, area);
    if !options.snap {
        return rects;
    }
    rects.into_iter().map(snapped).collect()
}

/// `rect` with every edge rounded to a whole pixel.
fn snapped(rect: Rect) -> Rect {
    if rect.w <= 0.0 || rect.h <= 0.0 {
        return rect;
    }
    let x = rect.x.round();
    let y = rect.y.round();
    Rect::new(x, y, rect.right().round() - x, rect.bottom().round() - y)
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

/// The height of the name band a folder keeps at `depth`: the top level's, or
/// the slimmer one under it.
fn band_height(options: &Options, depth: u32) -> f32 {
    if depth == 0 {
        options.header
    } else {
        options.header_inner
    }
}

/// Whether a tile of `rect` at `depth` has room for its name band, with the
/// least room for a child under it.
#[must_use]
pub fn band_fits(rect: Rect, options: &Options, depth: u32) -> bool {
    let height = band_height(options, depth);
    height > 0.0 && rect.w >= options.header_min_width && rect.h - height >= options.min_open
}

/// How a folder of `rect` opens: its name band (empty when it keeps none) and
/// the area left for its children, or `None` when that area is below
/// [`Options::min_open`] and the folder stays a leaf.
///
/// A folder with no room for a band opens over its whole rectangle: zooming
/// in gives the name its room later, and a tile of its own colour is better
/// than an empty one.
fn open_area(rect: Rect, options: &Options, depth: u32) -> Option<(Rect, Rect)> {
    if band_fits(rect, options, depth) {
        let header = Rect::new(rect.x, rect.y, rect.w, band_height(options, depth));
        return Some((header, rect.with_top(header.bottom())));
    }
    (rect.w >= options.min_open && rect.h >= options.min_open)
        .then(|| (Rect::new(rect.x, rect.y, rect.w, 0.0), rect))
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
    use crate::core::treemap::fixtures::{Fixture, Spec, dir, file, holding, tree};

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
        assert!(band_fits(folder.rect, &Options::default(), 0));

        // Too narrow for the name: no band, but the folder still opens over
        // its whole rectangle, because the children have room.
        let narrow = Options {
            header_min_width: 700.0,
            ..Options::default()
        };
        let (_, tiles) = laid_out(&spec, &narrow);
        let folder = tiles
            .iter()
            .find(|tile| tile.kind == Kind::Folder)
            .expect("a top-level folder");
        assert_eq!(
            folder.header.map(|header| header.h),
            Some(0.0),
            "open, with an empty band"
        );
        assert_eq!(folder.body(), folder.rect, "the children get all of it");
        assert!(!band_fits(folder.rect, &narrow, 0));
        assert!(tiles.iter().any(|tile| tile.depth == 1));

        // No room left for a child under the band or anywhere: a leaf.
        let short = Options {
            min_open: 5_000.0,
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

    /// The options of the drawn treemap: whole pixels, no gaps, a band only at
    /// the top level, tiles down to 3 px and folders open down to 6 x 6.
    fn drawn() -> Options {
        Options {
            max_depth: 32,
            max_children: 96,
            min_tile: 3.0,
            min_open: 6.0,
            padding: 0.0,
            padding_outer: 0.0,
            header: 22.0,
            header_inner: 0.0,
            header_min_width: 44.0,
            snap: true,
        }
    }

    #[test]
    fn snapped_tiles_sit_on_whole_pixels_and_share_their_edges() {
        let spec = dir(&[
            dir(&[file(333), file(211), dir(&[file(97), file(53), file(41)])]),
            file(277),
            file(119),
            dir(&[file(61), file(59)]),
        ]);
        let (_, tiles) = laid_out(&spec, &drawn());
        assert!(tiles.len() > 8, "the fixture draws a few levels");
        for tile in &tiles {
            for edge in [tile.rect.x, tile.rect.y, tile.rect.w, tile.rect.h] {
                assert!(
                    (edge - edge.round()).abs() < f32::EPSILON,
                    "{:?} is not on whole pixels",
                    tile.rect
                );
            }
        }
        // The top level tiles the area with no gap and no overlap.
        let top: f32 = tiles
            .iter()
            .filter(|tile| tile.depth == 0)
            .map(|tile| tile.rect.area())
            .sum();
        assert!(
            (top - area().area()).abs() < 1.0,
            "the top level covers {top} of {}",
            area().area()
        );
    }

    #[test]
    fn a_child_thinner_than_the_minimum_folds_into_others() {
        // Four hundred small files beside two big ones come out about 7 x 8 px
        // each: below a minimum of 10 px, so all of them fold into one tile.
        let mut children = vec![file(100_000), file(60_000)];
        children.extend((0..400).map(|_| file(20)));
        let options = Options {
            min_tile: 10.0,
            max_children: 1_000,
            ..drawn()
        };
        let (_, tiles) = laid_out(&Spec::Dir(children), &options);
        let ids: Vec<TileId> = tiles.iter().filter_map(|tile| tile.id).collect();
        assert_eq!(ids, vec![0, 1], "only the two big files keep a tile");
        let others = tiles
            .iter()
            .find(|tile| matches!(tile.kind, Kind::Others { .. }))
            .expect("the small files are merged");
        assert_eq!(
            others.kind,
            Kind::Others {
                count: 400,
                bytes: 8_000
            }
        );
        assert!(
            tiles
                .iter()
                .all(|tile| tile.rect.w >= 10.0 && tile.rect.h >= 10.0),
            "no tile is thinner than the minimum"
        );
        // With the design's 3 px the same files keep their own tiles.
        let mut children = vec![file(100_000), file(60_000)];
        children.extend((0..400).map(|_| file(20)));
        let design = Options {
            max_children: 1_000,
            ..drawn()
        };
        let (_, tiles) = laid_out(&Spec::Dir(children), &design);
        assert!(tiles.iter().filter(|tile| tile.id.is_some()).count() > 300);
    }

    #[test]
    fn a_folder_lists_at_most_96_children_and_the_tail_is_others() {
        let spec = Spec::Dir((0..300).map(|index| file(3_000 - index)).collect());
        let (_, tiles) = laid_out(&spec, &drawn());
        let named = tiles.iter().filter(|tile| tile.id.is_some()).count();
        assert!(named <= 96, "{named} children are listed");
        let others = tiles
            .iter()
            .find(|tile| matches!(tile.kind, Kind::Others { .. }))
            .expect("the tail is merged");
        match others.kind {
            Kind::Others { count, .. } => assert!(count >= 300 - 96),
            _ => panic!("not others"),
        }
    }

    #[test]
    fn the_bytes_a_folder_does_not_list_are_others() {
        // The folder holds 500 bytes no child accounts for.
        let spec = dir(&[holding(500, &[file(300), file(200)]), file(1_000)]);
        let (_, tiles) = laid_out(&spec, &drawn());
        let folder = tiles
            .iter()
            .find(|tile| tile.kind == Kind::Folder)
            .expect("the folder");
        assert!(folder.header.is_some(), "it opens");
        let others = tiles
            .iter()
            .find(|tile| tile.depth == 1 && matches!(tile.kind, Kind::Others { .. }))
            .expect("the unlisted bytes are its Others");
        assert_eq!(
            others.kind,
            Kind::Others {
                count: 0,
                bytes: 500
            }
        );
        assert!(contains(folder.body(), others.rect));
    }

    #[test]
    fn a_folder_that_fits_nothing_but_others_stays_a_leaf() {
        // Three thousand one-byte files in a tile of about 14 000 px2: each
        // is a sliver, so everything would fold into one Others tile.
        let crowd = Spec::Dir((0..3_000).map(|_| file(1)).collect());
        let spec = dir(&[crowd, file(100_000)]);
        let (_, tiles) = laid_out(&spec, &drawn());
        let folder = tiles
            .iter()
            .find(|tile| tile.kind == Kind::Folder)
            .expect("the crowded folder keeps its own tile");
        assert_eq!(folder.header, None, "no children: a leaf");
        assert!(
            tiles.iter().all(|tile| tile.depth == 0),
            "and no Others tile stands in for it"
        );
    }

    #[test]
    fn a_folder_opens_only_while_its_area_holds_six_by_six() {
        // One nested folder per level, each of the same single child: the
        // area it leaves for the next level is the folder's rect itself (no
        // band at depth 1), so it opens until the area is below 6 x 6.
        let mut spec = file(1_000);
        for _ in 0..4 {
            spec = dir(&[spec, file(1)]);
        }
        let options = Options {
            header: 0.0,
            ..drawn()
        };
        let (fixture, root) = tree(&spec);
        let big = layout(&fixture, root, Rect::new(0.0, 0.0, 40.0, 40.0), &options);
        let open = big.iter().filter(|tile| tile.header.is_some()).count();
        assert!(open >= 1, "a 40 px folder opens");
        let tiny = layout(&fixture, root, Rect::new(0.0, 0.0, 5.0, 5.0), &options);
        assert!(
            tiny.iter().all(|tile| tile.header.is_none()),
            "nothing opens in 5 x 5"
        );
        let exact = layout(&fixture, root, Rect::new(0.0, 0.0, 6.0, 6.0), &options);
        assert!(
            exact.iter().any(|tile| tile.header.is_some()),
            "6 x 6 is the least that opens"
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

    fn wide(spec: &Spec, viewport: Size) -> (Vec<Tile>, Size) {
        let (fixture, root) = tree(spec);
        layout_wide(&fixture, root, viewport, &plain())
    }

    fn map() -> Size {
        Size::new(800.0, 600.0)
    }

    #[test]
    fn a_dominant_child_leaves_its_siblings_readable_on_a_next_page() {
        let spec = holding(2, &[dir(&[file(600), file(400)]), file(10), file(5)]);
        let (fixture, root) = tree(&spec);
        let (tiles, content) = layout_wide(&fixture, root, map(), &plain());
        // A first page one peek short of the map, then half a map.
        assert_eq!(content, Size::new(752.0 + 400.0, 600.0));
        let big = tile_of(&tiles, 2);
        assert_eq!(big.rect, Rect::new(0.0, 0.0, 752.0, 600.0));
        for id in [3, 4] {
            let rect = tile_of(&tiles, id).rect;
            assert!(rect.x >= 752.0 && rect.right() <= content.w, "{rect:?}");
            assert!(rect.w >= MIN_REST, "{rect:?} is not readable");
        }
        // The folder's unlisted bytes stay on the last page.
        let others = tiles
            .iter()
            .find(|tile| matches!(tile.kind, Kind::Others { .. }))
            .expect("the unlisted bytes");
        assert_eq!(others.kind, Kind::Others { count: 0, bytes: 2 });
        assert!(others.rect.x >= 752.0);
        // Parents still come before their children, one level deeper.
        assert_eq!(tiles[0].id, big.id);
        assert!(tiles[1..3].iter().all(|tile| tile.depth == 1));
        assert!(tiles[3..].iter().all(|tile| tile.depth == 0));
    }

    #[test]
    fn without_a_dominant_child_the_wide_layout_is_the_plain_one() {
        for (spec, viewport) in [
            (dir(&[file(50), file(30), file(20)]), map()),
            // A single child of any size never overflows.
            (holding(1, &[file(1_000), file(0)]), map()),
            // A map too narrow for two readable strips never overflows.
            (dir(&[file(1_000), file(1)]), Size::new(239.0, 600.0)),
        ] {
            let (fixture, root) = tree(&spec);
            let area = Rect::new(0.0, 0.0, viewport.w, viewport.h);
            let expected = layout(&fixture, root, area, &plain());
            assert_eq!(wide(&spec, viewport), (expected, viewport));
        }
    }

    #[test]
    fn successive_dominant_children_get_a_page_each() {
        let spec = dir(&[file(100_000), file(1_000), file(10), file(5)]);
        let (tiles, content) = wide(&spec, map());
        assert_eq!(content.w, 752.0 + 400.0 + 400.0);
        assert_eq!(tile_of(&tiles, 1).rect, Rect::new(752.0, 0.0, 400.0, 600.0));
        assert!(tile_of(&tiles, 2).rect.x >= 1152.0);
        assert!(tile_of(&tiles, 3).rect.x >= 1152.0);
    }

    #[test]
    fn a_narrow_page_does_not_give_every_equal_child_a_page() {
        // Half of 240 px is MIN_REST itself: only a child bigger than all the
        // others together is dominant there.
        let spec = dir(&[file(1_000_000), file(10), file(10), file(10), file(10)]);
        let (_, content) = wide(&spec, Size::new(240.0, 600.0));
        assert_eq!(content.w, 192.0 + 120.0);
    }
}
