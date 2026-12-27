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

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use fileflux::core::classify;
use fileflux::core::treemap::{self, Options, Rect, Size, Tile, TileId, Tree, View, layout_wide};
use fileflux::core::usage::{NodeId, Partial, PartialRow, UsageTiles, UsageTree};

use super::treemap_paint::{Group, Mosaic, TileText};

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

/// What is under the pointer in the map.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Under {
    /// A folder or file, by its node.
    Tile(TileId),
    /// A folder's `Others` tile: it stands for no node, only for `count`
    /// entries and their `bytes`. `index` is its place in the layout.
    Others {
        index: usize,
        count: usize,
        bytes: u64,
    },
}

/// The pointer over the map.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TreemapHover {
    pub(crate) under: Under,
    /// The pointer, relative to the map's top left corner.
    pub(crate) at: (f32, f32),
}

impl TreemapHover {
    /// The node under the pointer, `None` over an `Others` tile.
    pub(crate) const fn tile(&self) -> Option<TileId> {
        match self.under {
            Under::Tile(id) => Some(id),
            Under::Others { .. } => None,
        }
    }
}

/// What is under `pointer` (map pixels) among `tiles`: the deepest tile wins,
/// and an `Others` tile answers with what it folds.
pub(crate) fn under(tiles: &[Tile], view: &View, pointer: (f32, f32)) -> Option<Under> {
    let (x, y) = view.unproject(pointer);
    let index = tiles.iter().rposition(|tile| tile.rect.contains(x, y))?;
    let tile = tiles.get(index)?;
    match (tile.id, tile.kind) {
        (Some(id), _) => Some(Under::Tile(id)),
        (None, treemap::Kind::Others { count, bytes }) => Some(Under::Others {
            index,
            count,
            bytes,
        }),
        (None, _) => None,
    }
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
    pub(crate) mosaic: Rc<Mosaic>,
    /// The laid out size at scale 1, wider than the map when it overflows.
    pub(crate) content: Size,
    text: Rc<PartialText>,
}

/// The rows a partial map stands for, largest first: tile id `n + 1` is
/// `rows[n]`.
#[derive(Debug)]
struct PartialText {
    rows: Vec<PartialRow>,
}

impl PartialText {
    fn row(&self, id: TileId) -> Option<&PartialRow> {
        usize::try_from(id)
            .ok()?
            .checked_sub(1)
            .and_then(|index| self.rows.get(index))
    }
}

impl TileText for PartialText {
    fn name(&self, id: TileId) -> String {
        self.row(id)
            .map(|row| row.name.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    fn bytes(&self, id: TileId) -> u64 {
        self.row(id).map_or(0, |row| row.bytes)
    }
}

impl PartialMap {
    /// Lays the rows of `partial` out in `size`, as the children of `shown`.
    pub(crate) fn new(partial: &Partial, shown: &Path, size: Size) -> Self {
        let rows = partial.ranked();
        let (tiles, content) = layout_wide(
            &PartialTiles { rows: &rows },
            PARTIAL_ROOT,
            size,
            &options(),
        );
        let text = Rc::new(PartialText { rows });
        let group_of = |id: TileId| {
            text.row(id).map_or(Group::None, |row| {
                Group::of(if row.is_folder {
                    classify::kind_of_folder_name(&row.name).unwrap_or_default()
                } else {
                    classify::kind_of_file_name(&row.name)
                })
            })
        };
        // Nothing below a row is known yet, so nothing of it is reclaimable.
        let mosaic = Mosaic::new(
            tiles,
            options(),
            Rc::clone(&text) as Rc<dyn TileText>,
            group_of,
            |_| false,
        );
        Self {
            stamp: PartialStamp {
                shown: shown.to_path_buf(),
                size,
            },
            mosaic: Rc::new(mosaic),
            content,
            text,
        }
    }

    /// What is under `pointer` (map pixels).
    pub(crate) fn under(&self, view: &View, pointer: (f32, f32)) -> Option<Under> {
        under(self.tiles(), view, pointer)
    }

    /// The name and bytes of a measured row, for the hover card.
    pub(crate) fn card(&self, id: TileId) -> Option<(String, u64, bool)> {
        self.text.row(id).map(|row| {
            (
                row.name.to_string_lossy().into_owned(),
                row.bytes,
                row.is_folder,
            )
        })
    }

    pub(crate) fn tiles(&self) -> &[Tile] {
        self.mosaic.tiles()
    }

    /// The row the tile's id names, when it names a row and not the folded
    /// tail.
    #[cfg(test)]
    pub(crate) fn row(&self, id: TileId) -> Option<&PartialRow> {
        self.text.row(id)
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
    pub(crate) graph: Rc<UsageTiles>,
    pub(crate) mosaic: Rc<Mosaic>,
    /// The laid out size at scale 1, wider than the map when it overflows.
    pub(crate) content: Size,
    /// The position of each node's tile in the layout.
    index: HashMap<TileId, usize>,
}

/// The names and sizes of a graph's nodes, for the labels.
struct GraphText(Rc<UsageTiles>);

impl TileText for GraphText {
    fn name(&self, id: TileId) -> String {
        self.0.name(id)
    }

    fn bytes(&self, id: TileId) -> u64 {
        self.0.size(id)
    }
}

/// The drawn limits of the design (`design/system.md`, Treemap): tiles on
/// whole pixels with no gap between them, a 22 px band (2 px strip and 20 px
/// name) on the top level only, no tile thinner than 3 px, at most 96 children
/// per folder, and a folder open for as long as the area left for its
/// children holds 6 x 6 px, down to a depth no real tree reaches.
pub(crate) fn options() -> Options {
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

impl TreemapCache {
    /// Lays `shown` of `tree` out in `size`.
    pub(crate) fn new(tree: &Arc<UsageTree>, shown: &Path, folder: NodeId, size: Size) -> Self {
        let options = options();
        let graph = Rc::new(UsageTiles::new(Arc::clone(tree), folder));
        let (tiles, content) = graph.layout(size, &options);
        let index = tiles
            .iter()
            .enumerate()
            .filter_map(|(at, tile)| tile.id.map(|id| (id, at)))
            .collect();
        let mosaic = Mosaic::new(
            tiles,
            options.clone(),
            Rc::new(GraphText(Rc::clone(&graph))),
            |id| Group::of(graph.kind(id)),
            |id| graph.reclaim(id).is_some(),
        );
        Self {
            stamp: Stamp {
                shown: shown.to_path_buf(),
                size,
                options,
            },
            graph,
            mosaic: Rc::new(mosaic),
            content,
            index,
        }
    }

    /// The laid out tiles, parents before their children.
    pub(crate) fn tiles(&self) -> &[Tile] {
        self.mosaic.tiles()
    }

    /// The tile under `pointer` (map pixels), the deepest one wins.
    pub(crate) fn at(&self, view: &View, pointer: (f32, f32)) -> Option<TileId> {
        let (x, y) = view.unproject(pointer);
        treemap::hit(self.tiles(), x, y).and_then(|tile| tile.id)
    }

    /// What is under `pointer`: a node, or an `Others` tile and what it folds.
    pub(crate) fn under(&self, view: &View, pointer: (f32, f32)) -> Option<Under> {
        under(self.tiles(), view, pointer)
    }

    /// The layout rectangle of a tile, in base pixels.
    pub(crate) fn rect_of(&self, id: TileId) -> Option<Rect> {
        let at = *self.index.get(&id)?;
        self.tiles().get(at).map(|tile| tile.rect)
    }

    /// Where a tile is on screen, through `view`.
    pub(crate) fn screen_rect(&self, view: &View, id: TileId) -> Option<Rect> {
        self.rect_of(id).map(|rect| view.project(rect))
    }

    /// The tile standing for `path` wherever it is drawn, when it is: the
    /// path is followed down from the folder drawn, one name per level, so
    /// the cost is the depth and not the number of tiles.
    pub(crate) fn tile_for(&self, path: &Path) -> Option<TileId> {
        let below = path.strip_prefix(&self.stamp.shown).ok()?;
        let mut at = self.graph.root();
        for part in below.components() {
            let name = part.as_os_str().to_string_lossy();
            let count = self.graph.child_count(at);
            at = (0..count)
                .filter_map(|index| self.graph.child(at, index))
                .find(|child| self.graph.name(*child) == name)?;
        }
        self.index.contains_key(&at).then_some(at)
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
    fn the_drawn_limits_are_the_designs() {
        let options = options();
        // `design/system.md`, Treemap: a 22 px top-level band and none deeper,
        // 96 children per folder, tiles down to 3 px, folders open down to
        // 6 x 6, no gap between tiles, whole pixels.
        assert!((options.header - 22.0).abs() < f32::EPSILON);
        assert!(options.header_inner.abs() < f32::EPSILON);
        assert_eq!(options.max_children, 96);
        assert!((options.min_tile - 3.0).abs() < f32::EPSILON);
        assert!((options.min_open - 6.0).abs() < f32::EPSILON);
        assert_eq!(options.header_min_width, 44.0);
        assert!(options.padding.abs() < f32::EPSILON);
        assert!(options.padding_outer.abs() < f32::EPSILON);
        assert!(options.snap, "separators are exact only on whole pixels");
        assert!(options.max_depth >= 16, "depth is bounded by the area");
    }
}
