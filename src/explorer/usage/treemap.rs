//! The treemap side of a disk usage view that needs no window: which page and
//! which chart the view shows, the layout cache the map is drawn from, and the
//! hit test the pointer and the keyboard share.
//!
//! The layout is computed in the unzoomed pixels of the map and cached by what
//! it depends on — the folder being drawn ([`Show`]), the map's size and the
//! drawn limits — so a resize or another folder lays it out again while a
//! repaint of the same view reuses it. The pan and zoom of
//! [`fileflux::core::treemap::View`] are applied when painting, so they never
//! invalidate the cache.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use fileflux::core::treemap::{self, Options, Rect, Size, Tile, TileId, Tree, View, layout};
use fileflux::core::usage::{NodeId, Partial, PartialRow, UsageTiles, UsageTree};

/// Which page of the disk usage view is shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum TabPage {
    #[default]
    Usage,
    Cleanup,
}

impl TabPage {
    /// The page's segment label.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Usage => "Usage",
            Self::Cleanup => "Cleanup",
        }
    }

    /// The segment id, shared by the control and the tests.
    pub(crate) const fn id(self) -> &'static str {
        match self {
            Self::Usage => "usage",
            Self::Cleanup => "cleanup",
        }
    }

    pub(crate) const ALL: [Self; 2] = [Self::Usage, Self::Cleanup];
}

/// The chart the Usage page draws.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ChartKind {
    /// The squarified treemap: the default.
    #[default]
    Treemap,
    /// The sunburst the view had before the treemap, with its ranked list.
    Rings,
}

impl ChartKind {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Treemap => "Treemap",
            Self::Rings => "Rings",
        }
    }

    pub(crate) const fn id(self) -> &'static str {
        match self {
            Self::Treemap => "treemap",
            Self::Rings => "rings",
        }
    }

    pub(crate) const ALL: [Self; 2] = [Self::Treemap, Self::Rings];
}

/// What the wheel over the map decided, as the session decides it without a
/// window.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum WheelAction {
    /// The view magnified or shrank: paint it again.
    Redraw,
    /// The folder under the pointer already fills the map: show it. `from` is
    /// where the folder was on screen, for the animation into its contents.
    Enter { path: PathBuf, from: Rect },
    /// Zoomed all the way out: go up one level.
    Ascend,
}

/// The pointer over the map.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TreemapHover {
    pub(crate) tile: TileId,
    /// The pointer, relative to the map's top left corner.
    pub(crate) at: (f32, f32),
}

/// The treemap column's header: which folder is drawn, and its totals.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Show {
    pub(crate) folder: NodeId,
    pub(crate) bytes: u64,
    pub(crate) items: u64,
}

/// What the walk's map was laid out for: the folder drawn and the map's size.
/// The rows are the map's own, and a newer count drops the map (see
/// [`super::session::UsageSession::progress`]), so they need no stamp.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PartialStamp {
    pub(crate) shown: PathBuf,
    pub(crate) size: Size,
}

/// The map while the walk runs: the children measured so far, one level deep,
/// in the same geometry as the finished map ([`options`]), so the mosaic a
/// person watches is the mosaic they end on.
#[derive(Debug)]
pub(crate) struct PartialMap {
    pub(crate) stamp: PartialStamp,
    /// The rows the tiles stand for, largest first: tile id `n + 1` is
    /// `rows[n]`.
    rows: Vec<PartialRow>,
    pub(crate) tiles: Vec<Tile>,
}

impl PartialMap {
    /// Lays the rows of `partial` out in `size`, as the children of `shown`.
    pub(crate) fn new(partial: &Partial, shown: &Path, size: Size) -> Self {
        let rows = partial.ranked();
        let area = Rect::new(0.0, 0.0, size.w, size.h);
        let tiles = layout(
            &PartialTiles { rows: &rows },
            PARTIAL_ROOT,
            area,
            &options(),
        );
        Self {
            stamp: PartialStamp {
                shown: shown.to_path_buf(),
                size,
            },
            rows,
            tiles,
        }
    }

    /// The row the tile's id names, when it names a row and not the folded
    /// tail.
    pub(crate) fn row(&self, id: TileId) -> Option<&PartialRow> {
        usize::try_from(id)
            .ok()?
            .checked_sub(1)
            .and_then(|index| self.rows.get(index))
    }
}

/// The root of the partial graph: its children are the measured rows.
const PARTIAL_ROOT: TileId = 0;

/// The measured rows as the layout's [`Tree`]. The root is the folder being
/// walked; every child is one row, and none of them has children yet, because
/// the walk has not finished a folder: there is nothing below it to draw.
struct PartialTiles<'a> {
    rows: &'a [PartialRow],
}

impl PartialTiles<'_> {
    fn row(&self, id: TileId) -> Option<&PartialRow> {
        usize::try_from(id)
            .ok()?
            .checked_sub(1)
            .and_then(|index| self.rows.get(index))
    }
}

impl Tree for PartialTiles<'_> {
    fn size(&self, id: TileId) -> u64 {
        if id == PARTIAL_ROOT {
            self.rows.iter().map(|row| row.bytes).sum()
        } else {
            self.row(id).map_or(0, |row| row.bytes)
        }
    }

    fn is_folder(&self, id: TileId) -> bool {
        id == PARTIAL_ROOT || self.row(id).is_some_and(|row| row.is_folder)
    }

    fn child_count(&self, id: TileId) -> usize {
        if id == PARTIAL_ROOT {
            self.rows.len()
        } else {
            0
        }
    }

    fn child(&self, id: TileId, index: usize) -> Option<TileId> {
        if id != PARTIAL_ROOT || index >= self.rows.len() {
            return None;
        }
        TileId::try_from(index).ok()?.checked_add(1)
    }
}

/// What a layout was computed for: the folder drawn, the map's size and the
/// drawn limits. Two equal stamps mean the cached layout is still the one to
/// paint.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Stamp {
    pub(crate) shown: PathBuf,
    pub(crate) size: Size,
    pub(crate) options: Options,
}

/// One laid-out treemap and the tile graph its tiles point into.
#[derive(Debug)]
pub(crate) struct TreemapCache {
    pub(crate) stamp: Stamp,
    pub(crate) graph: UsageTiles,
    pub(crate) tiles: Vec<Tile>,
}

/// The drawn limits, from the artboard: a 22 px name band for the top level, a
/// 16 px label row deeper, at most 96 children per folder and no tile thinner
/// than a few pixels.
///
/// The padding is the space a tile leaves around itself, and the map paints a
/// 3 px background gutter inside it (see `treemap_view`). Five pixels per side
/// leave the documented gutter visible between two siblings and around every
/// tile without the parent's hairline peeking between them.
pub(crate) fn options() -> Options {
    Options {
        max_depth: 4,
        max_children: 96,
        min_tile: 6.0,
        padding: 5.0,
        padding_outer: 5.0,
        header: 22.0,
        header_inner: 16.0,
        header_min_width: 44.0,
    }
}

impl TreemapCache {
    /// Lays `shown` of `tree` out in `size`.
    pub(crate) fn new(tree: &Arc<UsageTree>, shown: &Path, folder: NodeId, size: Size) -> Self {
        let options = options();
        let graph = UsageTiles::new(Arc::clone(tree), folder);
        let area = Rect::new(0.0, 0.0, size.w, size.h);
        let tiles = graph.layout(area, &options);
        Self {
            stamp: Stamp {
                shown: shown.to_path_buf(),
                size,
                options,
            },
            graph,
            tiles,
        }
    }

    /// The tile under `pointer` (map pixels), the deepest one wins.
    pub(crate) fn at(&self, view: &View, pointer: (f32, f32)) -> Option<TileId> {
        let (x, y) = view.unproject(pointer);
        treemap::hit(&self.tiles, x, y).and_then(|tile| tile.id)
    }

    /// The layout rectangle of a tile, in base pixels.
    pub(crate) fn rect_of(&self, id: TileId) -> Option<Rect> {
        self.tiles
            .iter()
            .find(|tile| tile.id == Some(id))
            .map(|tile| tile.rect)
    }

    /// Where a tile is on screen, through `view`.
    pub(crate) fn screen_rect(&self, view: &View, id: TileId) -> Option<Rect> {
        self.rect_of(id).map(|rect| view.project(rect))
    }

    /// The tile standing for `path` wherever it is drawn, when it is.
    pub(crate) fn tile_for(&self, path: &Path) -> Option<TileId> {
        self.tiles
            .iter()
            .filter_map(|tile| tile.id)
            .find(|id| self.graph.path_of(*id) == path)
    }

    /// The tile standing for `path` among the drawn folder's own children.
    pub(crate) fn tile_of(&self, path: &Path) -> Option<TileId> {
        (0..self.graph.child_count(self.graph.root()))
            .filter_map(|index| self.graph.child(self.graph.root(), index))
            .find(|id| self.graph.path_of(*id) == path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_drawn_limits_are_the_artboards() {
        let options = options();
        // `design/refined-usage/05`: a 22 px name band at the top level, a
        // 16 px label row deeper, at most 96 children per folder.
        assert!((options.header - 22.0).abs() < f32::EPSILON);
        assert!((options.header_inner - 16.0).abs() < f32::EPSILON);
        assert_eq!(options.max_children, 96);
        assert_eq!(options.header_min_width, 44.0);
        // Every tile paints a 3 px background gutter outward from its own
        // rectangle, so the padding has to leave room for it on both sides of
        // two siblings: any less and the gutters would cover the parent's
        // hairline and the mosaic would read as one surface.
        assert!(options.padding > 3.0, "the gutter would swallow the border");
        assert!(options.padding_outer > 3.0, "the map's edge needs it too");
    }
}
