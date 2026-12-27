//! The painter of the treemap: flat quads, one hatch path per hatched tile and
//! the labels, drawn from a layout that is computed once.
//!
//! `design/system.md` ("App patterns > Treemap") is the contract: a tile is its
//! kind's fill with its right and bottom pixel left to `--background`, so
//! 1 px separators come from snapping each tile to whole pixels and not from a
//! frame; the top level carries a 2 px strip and a 20 px name band; deeper
//! tiles are only colour plus, where they fit, a chained label. Nothing is
//! clipped, rounded, cut or shadowed, because a map of a home folder is tens of
//! thousands of tiles and every one of those costs a frame.
//!
//! What a frame does not depend on is computed once and kept in the
//! [`Mosaic`]: the tiles, each one's kind and hatch, and — per view — where
//! the labels go. A repaint for the hover or the selection reruns only the
//! quad loop.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use fileflux::core::classify::Kind;
use fileflux::core::places::format_bytes;
use fileflux::core::treemap::{Options, Rect, Tile, TileId, View, band_fits};
use gpui::{
    App, Bounds, ContentMask, Corners, Edges, Font, FontFeatures, FontStyle, FontWeight, Hsla,
    Path, PathBuilder, Pixels, Rgba, ShapedLine, SharedString, TextAlign, TextRun, Window, point,
    px, quad, size,
};

/// The 2 px kind strip on a top-level tile.
const STRIP: f32 = 2.0;
const BAND_PAD: f32 = 6.0;
const BAND_GAP: f32 = 8.0;
/// The line height of a band's text.
const BAND_LINE: f32 = 18.0;
/// The zone a pinned band's text keeps clear of labels: the band's 22 px.
const BAND_ZONE: f32 = 22.0;
/// How many lines down a label pinned to the map's edge may look for room.
const PIN_SHIFTS: u32 = 4;
/// The narrowest tile that keeps the size in its band.
const SIZE_MIN_WIDTH: f32 = 110.0;
/// A chained label: one 14 px line, 5 px in and 3 px down from the tile's top
/// left, the size 8 px after the name.
const LINE: f32 = 14.0;
const PAD_X: f32 = 5.0;
const PAD_Y: f32 = 3.0;
const LABEL_GAP: f32 = 8.0;
/// The least a size can measure, to skip shaping it where it cannot fit.
const SIZE_MIN_ADVANCE: f32 = 19.0;
/// The selection wash, the tint edge and the keyboard ring.
const SELECTION_WASH: f32 = 0.12;
const SELECTION_EDGE: f32 = 2.0;
const CURSOR_EDGE: f32 = 1.5;
const CURSOR_INSET: f32 = 3.0;
const HATCH_ALPHA: f32 = 0.10;
const HATCH_STEP: f32 = 7.0;
/// The most lines one hatched tile draws, however big it is.
const HATCH_LIMIT: usize = 400;
/// The ladder: the kind colour mixed over the panel at this share, by depth.
const LADDER: [f32; 3] = [0.24, 0.34, 0.46];
/// The cell size of the grid that finds the labels near a candidate.
const CELL: f32 = 32.0;

/// What a tile says about itself that the layout does not: the name and the
/// bytes of the node a tile stands for, asked for only when a label might
/// show them.
pub(crate) trait TileText {
    fn name(&self, id: TileId) -> String;
    fn bytes(&self, id: TileId) -> u64;
}

/// The colour family of a kind: the semantic token its fill and strip use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Group {
    Info,
    Warning,
    Success,
    Muted,
    Danger,
    /// No kind: no hue.
    None,
}

impl Group {
    pub(crate) const COUNT: usize = 6;

    const fn index(self) -> usize {
        match self {
            Self::Info => 0,
            Self::Warning => 1,
            Self::Success => 2,
            Self::Muted => 3,
            Self::Danger => 4,
            Self::None => 5,
        }
    }

    /// The group a kind is drawn in.
    pub(crate) const fn of(kind: Kind) -> Self {
        match kind {
            Kind::Code | Kind::Documents => Self::Info,
            // Build output and caches share the warning hue: both are space
            // the next build or the next download puts back.
            Kind::Cache | Kind::Archives | Kind::Build => Self::Warning,
            Kind::Toolchain => Self::Success,
            Kind::Git | Kind::Synced => Self::Muted,
            Kind::Media => Self::Danger,
            Kind::Other => Self::None,
        }
    }
}

/// The colours of one frame, resolved once from the theme.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Palette {
    background: Hsla,
    strong: Hsla,
    foreground: Hsla,
    muted: Hsla,
    tint: Hsla,
    hover: Hsla,
    fills: [[Hsla; 3]; Group::COUNT],
    strips: [Hsla; Group::COUNT],
}

impl Palette {
    pub(crate) fn new(cx: &App, tint: Hsla) -> Self {
        let colors = bolt::colors(cx);
        let mut fills = [[colors.panel; 3]; Group::COUNT];
        let mut strips = [colors.line_2; Group::COUNT];
        for group in [
            Group::Info,
            Group::Warning,
            Group::Success,
            Group::Muted,
            Group::Danger,
            Group::None,
        ] {
            let base = match group {
                Group::Info => colors.info,
                Group::Warning => colors.warning,
                Group::Success => colors.success,
                Group::Muted => colors.muted,
                Group::Danger => colors.danger,
                Group::None => colors.line_2,
            };
            let under = if group == Group::None {
                colors.raised
            } else {
                colors.panel
            };
            if let Some(row) = fills.get_mut(group.index()) {
                for (step, share) in LADDER.iter().enumerate() {
                    if let Some(slot) = row.get_mut(step) {
                        *slot = mix(base, under, *share);
                    }
                }
            }
            if let Some(slot) = strips.get_mut(group.index()) {
                *slot = base;
            }
        }
        Self {
            background: colors.background,
            strong: colors.strong,
            foreground: colors.foreground,
            muted: colors.muted,
            tint,
            hover: colors.hover,
            fills,
            strips,
        }
    }

    /// The map's ground, which is also the line between tiles.
    pub(crate) fn background(&self) -> Hsla {
        self.background
    }

    /// The fill of a group at a depth: lighter as the tile goes deeper.
    pub(crate) fn fill(&self, group: Group, depth: u32) -> Hsla {
        let step = usize::try_from(depth).unwrap_or(usize::MAX).min(2);
        self.fills
            .get(group.index())
            .and_then(|row| row.get(step))
            .copied()
            .unwrap_or(self.background)
    }

    fn strip(&self, group: Group) -> Hsla {
        self.strips
            .get(group.index())
            .copied()
            .unwrap_or(self.background)
    }
}

/// `top` laid over `bottom` at `share` of `top`.
fn mix(top: Hsla, bottom: Hsla, share: f32) -> Hsla {
    let share = share.clamp(0.0, 1.0);
    let over = Rgba::from(top);
    let under = Rgba::from(bottom);
    let channel = |top: f32, bottom: f32| top * share + bottom * (1.0 - share);
    Hsla::from(Rgba {
        r: channel(over.r, under.r),
        g: channel(over.g, under.g),
        b: channel(over.b, under.b),
        a: 1.0,
    })
}

/// Which tiles are drawn apart from the rest.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Marks {
    pub(crate) hovered: Option<TileId>,
    /// The `Others` tile the pointer is on, by its place in the layout: it
    /// has no node to name.
    pub(crate) hovered_others: Option<usize>,
    pub(crate) selected: Option<TileId>,
    /// The tile the keyboard is on, outlined inside the selection.
    pub(crate) cursor: Option<TileId>,
}

/// Whether `tile` is the one `mark` names. An Others tile names no node and
/// is never marked: `None` must not match `None`.
fn is_marked(tile: &Tile, mark: Option<TileId>) -> bool {
    matches!((tile.id, mark), (Some(tile), Some(mark)) if tile == mark)
}

/// What the painter keeps about one tile.
#[derive(Clone, Copy, Debug)]
struct Mark {
    group: Group,
}

/// One laid out map and everything about it that does not change per frame.
pub(crate) struct Mosaic {
    tiles: Vec<Tile>,
    marks: Vec<Mark>,
    /// The indices of the top-level tiles, for their strips and bands.
    top: Vec<usize>,
    /// The indices of the hatched tiles.
    hatched: Vec<usize>,
    options: Options,
    text: Rc<dyn TileText>,
    state: RefCell<State>,
}

impl std::fmt::Debug for Mosaic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Mosaic")
            .field("tiles", &self.tiles.len())
            .field("hatched", &self.hatched.len())
            .finish_non_exhaustive()
    }
}

impl Mosaic {
    /// A mosaic of `tiles`. `group_of` and `hatch_of` say what the node of a
    /// tile is; an Others tile is neutral and never hatched.
    pub(crate) fn new(
        tiles: Vec<Tile>,
        options: Options,
        text: Rc<dyn TileText>,
        group_of: impl Fn(TileId) -> Group,
        hatch_of: impl Fn(TileId) -> bool,
    ) -> Self {
        let mut marks = Vec::with_capacity(tiles.len());
        let mut top = Vec::new();
        let mut hatched = Vec::new();
        // Parents come before their children, so a tile inside the last
        // hatched rectangle is under a hatch already: one hatch per subtree.
        let mut under: Option<Rect> = None;
        for (index, tile) in tiles.iter().enumerate() {
            let group = tile.id.map_or(Group::None, &group_of);
            let wants = tile.id.is_some_and(&hatch_of);
            let inside = under.is_some_and(|rect| contains(rect, tile.rect));
            let hatch = wants && !inside;
            if hatch {
                under = Some(tile.rect);
                hatched.push(index);
            }
            if tile.depth == 0 {
                top.push(index);
            }
            marks.push(Mark { group });
        }
        Self {
            tiles,
            marks,
            top,
            hatched,
            options,
            text,
            state: RefCell::new(State::default()),
        }
    }

    pub(crate) fn tiles(&self) -> &[Tile] {
        &self.tiles
    }

    /// How many hatched tiles the map has.
    #[cfg(test)]
    pub(crate) fn hatched(&self) -> usize {
        self.hatched.len()
    }

    /// The group of the tile at `index`.
    #[cfg(test)]
    pub(crate) fn group_at(&self, index: usize) -> Option<Group> {
        self.marks.get(index).map(|mark| mark.group)
    }
}

fn contains(outer: Rect, inner: Rect) -> bool {
    inner.x >= outer.x
        && inner.y >= outer.y
        && inner.right() <= outer.right()
        && inner.bottom() <= outer.bottom()
}

/// What is cached between frames, rebuilt when its inputs change.
#[derive(Default)]
struct State {
    palette: Option<Palette>,
    /// The lines set so far, shaped once per face and text.
    lines: [HashMap<String, ShapedLine>; 4],
    plan_key: Option<ViewKey>,
    plan: Vec<Text>,
    hatch_key: Option<(ViewKey, (i32, i32))>,
    hatch: Vec<Path>,
}

/// The inputs a plan is computed from: the view and the map's size.
#[derive(Clone, Copy, Debug, PartialEq)]
struct ViewKey {
    scale: f32,
    origin: (f32, f32),
    size: (f32, f32),
}

/// A rectangle on whole pixels: `(x0, y0, x1, y1)`, right and bottom
/// exclusive.
type Snapped = (f32, f32, f32, f32);

/// `rect` through `view`, every edge rounded once, so neighbours share it.
fn snap(view: &View, rect: Rect) -> Snapped {
    let on = view.project(rect);
    (
        on.x.round(),
        on.y.round(),
        (on.x + on.w).round(),
        (on.y + on.h).round(),
    )
}

fn bounds_of(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
    Bounds {
        origin: point(px(x), px(y)),
        size: size(px(w.max(0.0)), px(h.max(0.0))),
    }
}

/// Paints the map into `bounds`.
pub(crate) fn paint(
    mosaic: &Mosaic,
    bounds: Bounds<Pixels>,
    view: View,
    palette: Palette,
    marks: Marks,
    window: &mut Window,
    cx: &mut App,
) {
    let width = f32::from(bounds.size.width);
    let height = f32::from(bounds.size.height);
    // The map's own origin is rounded so its tiles stay on whole pixels.
    let ox = f32::from(bounds.origin.x).round();
    let oy = f32::from(bounds.origin.y).round();
    window.paint_quad(gpui::fill(bounds, palette.background));
    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        {
            let mut state = mosaic.state.borrow_mut();
            if state.palette != Some(palette) {
                state.palette = Some(palette);
                state.lines = Default::default();
                state.plan_key = None;
                state.hatch_key = None;
            }
        }
        let frame = (ox, oy, width, height);
        // A layer is one batch of non-overlapping geometry with one draw
        // order, which is what keeps tens of thousands of tiles from each
        // paying for the scene's overlap bookkeeping. A layer is ordered above
        // whatever it overlaps among what was painted before it, so the fills
        // come first and the hatch, the strips, the marks and the text each
        // lie over them in this order. The content mask set above clips them.
        window.paint_layer(|window| {
            paint_fills(mosaic, &view, &palette, frame, window);
        });
        window.paint_layer(|window| {
            paint_hatch(mosaic, &view, &palette, frame, window);
        });
        window.paint_layer(|window| {
            paint_strips(mosaic, &view, &palette, frame, window);
        });
        window.paint_layer(|window| {
            paint_marks(mosaic, &view, &palette, marks, (ox, oy), window);
        });
        window.paint_layer(|window| {
            paint_text(mosaic, &view, &palette, frame, window, cx);
        });
    });
}

/// Whether `(x0, y0, x1, y1)` is entirely outside a map of `width` x `height`.
fn outside(rect: Snapped, width: f32, height: f32) -> bool {
    rect.2 <= 0.0 || rect.3 <= 0.0 || rect.0 >= width || rect.1 >= height
}

fn paint_fills(
    mosaic: &Mosaic,
    view: &View,
    palette: &Palette,
    frame: (f32, f32, f32, f32),
    window: &mut Window,
) {
    let (ox, oy, width, height) = frame;
    for (tile, mark) in mosaic.tiles.iter().zip(&mosaic.marks) {
        let rect = snap(view, tile.rect);
        if outside(rect, width, height) {
            continue;
        }
        let color = palette.fill(mark.group, tile.depth);
        match tile.header {
            // A leaf is its whole rectangle.
            None => fill(window, ox, oy, rect, rect.3, color),
            // An open top-level tile paints its name band: its children cover
            // the rest.
            Some(header) if header.h > 0.0 => {
                let band = snap(
                    view,
                    Rect::new(tile.rect.x, tile.rect.y, tile.rect.w, header.h),
                );
                fill(window, ox, oy, rect, band.3, color);
            }
            Some(_) => {}
        }
    }
}

/// One fill quad from `rect`'s top left to `bottom`, with the last pixel to the
/// right and below left to the background.
fn fill(window: &mut Window, ox: f32, oy: f32, rect: Snapped, bottom: f32, color: Hsla) {
    let w = rect.2 - rect.0 - 1.0;
    let h = bottom - rect.1 - 1.0;
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    window.paint_quad(gpui::fill(bounds_of(ox + rect.0, oy + rect.1, w, h), color));
}

fn paint_strips(
    mosaic: &Mosaic,
    view: &View,
    palette: &Palette,
    frame: (f32, f32, f32, f32),
    window: &mut Window,
) {
    let (ox, oy, width, height) = frame;
    for index in &mosaic.top {
        let (Some(tile), Some(mark)) = (mosaic.tiles.get(*index), mosaic.marks.get(*index)) else {
            continue;
        };
        let rect = snap(view, tile.rect);
        if outside(rect, width, height) || rect.3 - rect.1 < 6.0 {
            continue;
        }
        let w = rect.2 - rect.0 - 1.0;
        if w > 0.0 {
            window.paint_quad(gpui::fill(
                bounds_of(ox + rect.0, oy + rect.1, w, STRIP),
                palette.strip(mark.group),
            ));
        }
    }
}

/// Every diagonal stripe of the rectangle `(x, y, w, h)`: 45 degree lines
/// `HATCH_STEP` apart along the diagonal, each clipped to the rectangle, from
/// the one that touches the bottom left corner to the one that touches the top
/// right.
pub(crate) fn hatch_stripes(rect: (f32, f32, f32, f32)) -> Vec<((f32, f32), (f32, f32))> {
    let (x, y, w, h) = rect;
    let mut stripes = Vec::new();
    if w <= 0.0 || h <= 0.0 {
        return stripes;
    }
    let mut offset = 0.0;
    while offset <= w + h && stripes.len() < HATCH_LIMIT {
        let enter = if offset >= h {
            (x + (offset - h), y)
        } else {
            (x, y + (h - offset))
        };
        let leave = if offset <= w {
            (x + offset, y + h)
        } else {
            (x + w, y + h - (offset - w))
        };
        if enter.0 <= leave.0 && enter.1 <= leave.1 {
            stripes.push((enter, leave));
        }
        offset += HATCH_STEP;
    }
    stripes
}

/// One path per hatched tile, over the fills and under the strips and labels,
/// built again only when the view or the map's place changes.
fn paint_hatch(
    mosaic: &Mosaic,
    view: &View,
    palette: &Palette,
    frame: (f32, f32, f32, f32),
    window: &mut Window,
) {
    if mosaic.hatched.is_empty() {
        return;
    }
    let (ox, oy, width, height) = frame;
    let key = ViewKey {
        scale: view.scale,
        origin: (view.origin_x, view.origin_y),
        size: (width, height),
    };
    let place = (ox as i32, oy as i32);
    let mut state = mosaic.state.borrow_mut();
    if state.hatch_key != Some((key, place)) {
        let mut paths = Vec::new();
        for index in &mosaic.hatched {
            let Some(tile) = mosaic.tiles.get(*index) else {
                continue;
            };
            let rect = snap(view, tile.rect);
            if outside(rect, width, height) {
                continue;
            }
            // Only the part in view is hatched: a tile bigger than the map,
            // zoomed in, would otherwise cost lines nobody sees.
            let body = (
                ox + rect.0.max(0.0),
                oy + rect.1.max(0.0),
                (rect.2.min(width) - rect.0.max(0.0) - 1.0).max(0.0),
                (rect.3.min(height) - rect.1.max(0.0) - 1.0).max(0.0),
            );
            let mut builder = PathBuilder::stroke(px(1.0));
            let mut any = false;
            for (from, to) in hatch_stripes(body) {
                builder.move_to(point(px(from.0), px(from.1)));
                builder.line_to(point(px(to.0), px(to.1)));
                any = true;
            }
            if any && let Ok(path) = builder.build() {
                paths.push(path);
            }
        }
        state.hatch = paths;
        state.hatch_key = Some((key, place));
    }
    let color = palette.strong.opacity(HATCH_ALPHA);
    for path in &state.hatch {
        window.paint_path(path.clone(), color);
    }
}

/// Hover, then the selection and the keyboard ring over the tile they name.
fn paint_marks(
    mosaic: &Mosaic,
    view: &View,
    palette: &Palette,
    marks: Marks,
    origin: (f32, f32),
    window: &mut Window,
) {
    let (ox, oy) = origin;
    let on_screen = |tile: &Tile| {
        let rect = snap(view, tile.rect);
        bounds_of(
            ox + rect.0,
            oy + rect.1,
            rect.2 - rect.0 - 1.0,
            rect.3 - rect.1 - 1.0,
        )
    };
    if let Some(hovered) = marks.hovered
        && let Some(tile) = mosaic
            .tiles
            .iter()
            .rev()
            .find(|tile| tile.id == Some(hovered))
    {
        window.paint_quad(gpui::fill(on_screen(tile), palette.hover));
    }
    if let Some(others) = marks.hovered_others
        && let Some(tile) = mosaic.tiles.get(others)
    {
        window.paint_quad(gpui::fill(on_screen(tile), palette.hover));
    }
    for tile in &mosaic.tiles {
        let selected = is_marked(tile, marks.selected);
        let cursor = is_marked(tile, marks.cursor);
        if !selected && !cursor {
            continue;
        }
        let area = on_screen(tile);
        if selected {
            window.paint_quad(quad(
                area,
                Corners::default(),
                palette.tint.opacity(SELECTION_WASH),
                Edges::all(px(SELECTION_EDGE)),
                palette.tint,
                gpui::BorderStyle::Solid,
            ));
        }
        if cursor {
            let ring = bounds_of(
                f32::from(area.origin.x) + CURSOR_INSET,
                f32::from(area.origin.y) + CURSOR_INSET,
                f32::from(area.size.width) - 2.0 * CURSOR_INSET,
                f32::from(area.size.height) - 2.0 * CURSOR_INSET,
            );
            window.paint_quad(quad(
                ring,
                Corners::default(),
                gpui::transparent_black(),
                Edges::all(px(CURSOR_EDGE)),
                palette.tint,
                gpui::BorderStyle::Solid,
            ));
        }
    }
}

// --- text ------------------------------------------------------------------

/// The four faces the map sets text in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Face {
    /// A top-level band's name: 13 / 600 `--strong`.
    BandName,
    /// A top-level band's size: mono 12 `--muted`.
    BandSize,
    /// A chained label's name: 12 / 500 `--strong`.
    Name,
    /// A chained label's size: mono 11 `--foreground`.
    Size,
}

impl Face {
    const fn index(self) -> usize {
        match self {
            Self::BandName => 0,
            Self::BandSize => 1,
            Self::Name => 2,
            Self::Size => 3,
        }
    }

    const fn px(self) -> f32 {
        match self {
            Self::BandName => 13.0,
            Self::BandSize => 12.0,
            Self::Name => 12.0,
            Self::Size => 11.0,
        }
    }

    const fn weight(self) -> f32 {
        match self {
            Self::BandName => 600.0,
            Self::Name => 500.0,
            Self::BandSize | Self::Size => 400.0,
        }
    }

    const fn mono(self) -> bool {
        matches!(self, Self::BandSize | Self::Size)
    }

    /// The line height the text is painted in.
    const fn line(self) -> f32 {
        match self {
            Self::BandName | Self::BandSize => 18.0,
            Self::Name | Self::Size => LINE,
        }
    }
}

/// How wide a text is set in a face.
pub(crate) trait Measure {
    fn width(&mut self, face: Face, text: &str) -> f32;
}

/// One piece of text and where it goes, relative to the map's top left.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Text {
    pub(crate) face: Face,
    pub(crate) text: String,
    pub(crate) x: f32,
    pub(crate) y: f32,
}

/// `text` cut to `room` px with an ellipsis when it has to be; `None` when not
/// even one character fits.
fn fitted(measure: &mut dyn Measure, face: Face, text: &str, room: f32) -> Option<String> {
    if measure.width(face, text) <= room {
        return Some(text.to_owned());
    }
    let ends: Vec<usize> = text
        .char_indices()
        .map(|(at, _)| at)
        .skip(1)
        .chain(std::iter::once(text.len()))
        .collect();
    let (mut low, mut high) = (0usize, ends.len());
    let mut best = None;
    while low < high {
        let mid = (low + high).div_ceil(2);
        let end = mid
            .checked_sub(1)
            .and_then(|at| ends.get(at))
            .copied()
            .unwrap_or(0);
        let cut = format!("{}\u{2026}", text.get(..end).unwrap_or(""));
        if measure.width(face, &cut) <= room {
            best = Some(cut);
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    best
}

/// A label's extent: `(x0, y0, x1, y1)`.
type Extent = (f32, f32, f32, f32);

/// A coarse grid over the labels placed so far.
#[derive(Default)]
struct Grid {
    cells: HashMap<(i32, i32), Vec<Extent>>,
}

impl Grid {
    fn cells(rect: Extent) -> impl Iterator<Item = (i32, i32)> {
        let x0 = ((rect.0 - 2.0) / CELL).floor() as i32;
        let x1 = ((rect.2 + 2.0) / CELL).floor() as i32;
        let y0 = (rect.1 / CELL).floor() as i32;
        let y1 = (rect.3 / CELL).floor() as i32;
        (x0..=x1).flat_map(move |x| (y0..=y1).map(move |y| (x, y)))
    }

    /// Whether `rect` lands on one already placed.
    fn collides(&self, rect: Extent) -> bool {
        Self::cells(rect).any(|cell| {
            self.cells.get(&cell).is_some_and(|others| {
                others.iter().any(|other| {
                    rect.0 < other.2 + 2.0
                        && other.0 < rect.2 + 2.0
                        && rect.1 < other.3
                        && other.1 < rect.3
                })
            })
        })
    }

    fn insert(&mut self, rect: Extent) {
        for cell in Self::cells(rect) {
            self.cells.entry(cell).or_default().push(rect);
        }
    }
}

/// Where the text of a map goes through `view`, in an `extent` of pixels: the
/// top-level bands first, then the chained labels, parents before children, so
/// a label never lands on one already placed.
///
/// A band is the name (ellipsised) and, from 110 px, the size at the right. A
/// label sits 5 px in and 3 px down from its tile's corner; its biggest child
/// is in the same corner, so when both are labelled the child's label is the
/// next line (14 px lower), and the chain continues. A label is drawn only if
/// it fits inside its tile and inside its biggest child; the size is dropped
/// before the name; one that would land on another is not drawn.
pub(crate) fn plan_text(
    tiles: &[Tile],
    options: &Options,
    view: &View,
    extent: (f32, f32),
    source: &dyn TileText,
    measure: &mut dyn Measure,
) -> Vec<Text> {
    let (width, height) = extent;
    let mut out = Vec::new();
    let name_of = |tile: &Tile| match tile.kind {
        fileflux::core::treemap::Kind::Others { .. } => Some("Others".to_owned()),
        _ => tile.id.map(|id| source.name(id)),
    };
    let bytes_of = |tile: &Tile| match tile.kind {
        fileflux::core::treemap::Kind::Others { bytes, .. } => bytes,
        _ => tile.id.map_or(0, |id| source.bytes(id)),
    };

    for tile in tiles.iter().filter(|tile| tile.depth == 0) {
        let rect = snap(view, tile.rect);
        if outside(rect, width, height) || !band_fits(tile.rect, options, 0) {
            continue;
        }
        let Some(name) = name_of(tile) else {
            continue;
        };
        // The band follows the part of its tile that is on screen, so a tile
        // zoomed past the map's edge keeps its name where it can be read.
        let left = rect.0.max(0.0);
        let top = rect.1.max(0.0);
        let right = (rect.2 - 1.0).min(width);
        let bottom = rect.3 - 1.0;
        let wide = right - left;
        if top + STRIP + 1.0 + BAND_LINE > bottom.min(height) {
            continue;
        }
        let size = (wide >= SIZE_MIN_WIDTH).then(|| format_bytes(bytes_of(tile)));
        let size_width = size
            .as_ref()
            .map(|size| measure.width(Face::BandSize, size));
        let taken = size_width.map_or(0.0, |size| size + BAND_GAP);
        let Some(name) = fitted(
            measure,
            Face::BandName,
            &name,
            wide - 2.0 * BAND_PAD - taken,
        ) else {
            continue;
        };
        let y = top + STRIP + 1.0;
        out.push(Text {
            face: Face::BandName,
            text: name,
            x: left + BAND_PAD,
            y,
        });
        if let (Some(size), Some(size_width)) = (size, size_width) {
            out.push(Text {
                face: Face::BandSize,
                text: size,
                x: left + wide - BAND_PAD - size_width,
                y,
            });
        }
    }

    // The chain of labels, in the order the layout lists the tiles.
    struct Open {
        depth: u32,
        index: usize,
        row: u32,
        labelled: bool,
        /// The screen y below which the labels of this tile's subtree go: the
        /// bottom of its top-level ancestor's pinned band.
        floor: f32,
    }
    let mut stack: Vec<Open> = Vec::new();
    let mut placed = Grid::default();
    for (index, tile) in tiles.iter().enumerate() {
        while stack.last().is_some_and(|open| open.depth >= tile.depth) {
            stack.pop();
        }
        let row = stack.last().map_or(0, |parent| {
            if parent.index + 1 == index {
                parent.row + u32::from(parent.labelled)
            } else {
                0
            }
        });
        let rect = snap(view, tile.rect);
        let mut labelled = false;
        // Under a top-level band the labels start below the band's name,
        // wherever the band is pinned to.
        let floor = if tile.depth == 0 {
            if tile.header.is_some() && band_fits(tile.rect, options, 0) {
                rect.1.max(0.0) + BAND_ZONE
            } else {
                0.0
            }
        } else {
            stack.last().map_or(0.0, |parent| parent.floor)
        };
        if tile.depth >= 1 && !outside(rect, width, height) {
            // The label has to fit inside the tile and inside its biggest
            // child, the one in the same corner.
            // The label sits in the corner of the part of the tile that is on
            // screen: a big tile zoomed past the map's edge keeps its label.
            let left = rect.0.max(0.0);
            let top = rect.1.max(0.0);
            let mut right = (rect.2 - 1.0).min(width);
            let mut bottom = (rect.3 - 1.0).min(height);
            if tile.header.is_some()
                && let Some(first) = tiles.get(index + 1)
            {
                let child = snap(view, first.rect);
                right = right.min(child.2 - 1.0);
                bottom = bottom.min(child.3 - 1.0);
            }
            let x = left + PAD_X;
            let first = top.max(floor) + PAD_Y + row as f32 * LINE;
            let room = right - x - PAD_X;
            // A tile whose own corner is off screen is pinned to the map's
            // edge, where the labels of the tiles around it are pinned too:
            // it takes the next free line instead of giving its label up.
            let shifts = if rect.0 < 0.0 || rect.1 < 0.0 {
                PIN_SHIFTS
            } else {
                1
            };
            if room >= 6.0
                && let Some(name) = name_of(tile)
            {
                let name_width = measure.width(Face::Name, &name);
                if name_width <= room {
                    let mut size = None;
                    let mut taken = name_width;
                    if name_width + LABEL_GAP + SIZE_MIN_ADVANCE <= room {
                        let text = format_bytes(bytes_of(tile));
                        let size_width = measure.width(Face::Size, &text);
                        if name_width + LABEL_GAP + size_width <= room {
                            taken = name_width + LABEL_GAP + size_width;
                            size = Some((text, name_width + LABEL_GAP));
                        }
                    }
                    for shift in 0..shifts {
                        let y = first + shift as f32 * LINE;
                        if y + LINE > bottom {
                            break;
                        }
                        let area = (x, y, x + taken.ceil() + 2.0, y + LINE);
                        if placed.collides(area) {
                            continue;
                        }
                        placed.insert(area);
                        out.push(Text {
                            face: Face::Name,
                            text: name,
                            x,
                            y,
                        });
                        if let Some((text, offset)) = size {
                            out.push(Text {
                                face: Face::Size,
                                text,
                                x: x + offset,
                                y,
                            });
                        }
                        labelled = true;
                        break;
                    }
                }
            }
        }
        stack.push(Open {
            depth: tile.depth,
            index,
            row,
            labelled,
            floor,
        });
    }
    out
}

/// Shapes and caches the lines the map sets, one table per face.
struct Shaper<'a> {
    lines: &'a mut [HashMap<String, ShapedLine>; 4],
    window: &'a Window,
    ui: SharedString,
    mono: SharedString,
    palette: Palette,
}

impl Shaper<'_> {
    fn color(&self, face: Face) -> Hsla {
        match face {
            Face::BandName => self.palette.strong,
            Face::BandSize => self.palette.muted,
            Face::Name => self.palette.strong,
            Face::Size => self.palette.foreground,
        }
    }

    fn line(&mut self, face: Face, text: &str) -> Option<ShapedLine> {
        if let Some(line) = self.lines.get(face.index())?.get(text) {
            return Some(line.clone());
        }
        let font = Font {
            family: if face.mono() {
                self.mono.clone()
            } else {
                self.ui.clone()
            },
            features: FontFeatures::default(),
            fallbacks: None,
            weight: FontWeight(face.weight()),
            style: FontStyle::Normal,
        };
        let run = TextRun {
            len: text.len(),
            font,
            color: self.color(face),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = self.window.text_system().shape_line(
            SharedString::from(text.to_owned()),
            px(face.px()),
            &[run],
            None,
        );
        self.lines
            .get_mut(face.index())?
            .insert(text.to_owned(), line.clone());
        Some(line)
    }
}

impl Measure for Shaper<'_> {
    fn width(&mut self, face: Face, text: &str) -> f32 {
        self.line(face, text)
            .map_or(f32::INFINITY, |line| f32::from(line.width()))
    }
}

fn paint_text(
    mosaic: &Mosaic,
    view: &View,
    palette: &Palette,
    frame: (f32, f32, f32, f32),
    window: &mut Window,
    cx: &mut App,
) {
    let (ox, oy, width, height) = frame;
    let key = ViewKey {
        scale: view.scale,
        origin: (view.origin_x, view.origin_y),
        size: (width, height),
    };
    let mut guard = mosaic.state.borrow_mut();
    let state = &mut *guard;
    if state.plan_key != Some(key) {
        let mut shaper = Shaper {
            lines: &mut state.lines,
            window,
            ui: bolt::fonts::ui_family(cx),
            mono: bolt::fonts::editor_family(cx),
            palette: *palette,
        };
        state.plan = plan_text(
            &mosaic.tiles,
            &mosaic.options,
            view,
            (width, height),
            mosaic.text.as_ref(),
            &mut shaper,
        );
        state.plan_key = Some(key);
    }
    for item in &state.plan {
        // The plan was measured with these lines, so they are in the table.
        let Some(line) = state
            .lines
            .get(item.face.index())
            .and_then(|table| table.get(&item.text))
        else {
            continue;
        };
        if let Err(error) = line.paint(
            point(px(ox + item.x), px(oy + item.y)),
            px(item.face.line()),
            TextAlign::Left,
            None,
            window,
            cx,
        ) {
            log::debug!("a treemap label could not be painted: {error}");
        }
    }
}

/// The fill of `kind` at `depth`, for the legend and the selection swatch.
pub(crate) fn kind_fill(kind: Kind, depth: u32, cx: &App, tint: Hsla) -> Hsla {
    Palette::new(cx, tint).fill(Group::of(kind), depth)
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::indexing_slicing, clippy::panic)]
mod tests {
    use super::*;
    use fileflux::core::treemap::Kind as TileKind;

    /// Six pixels a character in every face: placement is arithmetic.
    struct Fixed;

    impl Measure for Fixed {
        fn width(&mut self, _face: Face, text: &str) -> f32 {
            text.chars().count() as f32 * 6.0
        }
    }

    struct Names(Vec<(&'static str, u64)>);

    impl TileText for Names {
        fn name(&self, id: TileId) -> String {
            self.0[id as usize].0.to_owned()
        }

        fn bytes(&self, id: TileId) -> u64 {
            self.0[id as usize].1
        }
    }

    fn tile(id: Option<TileId>, depth: u32, rect: Rect, open: Option<f32>) -> Tile {
        Tile {
            id,
            rect,
            depth,
            kind: if id.is_some() {
                TileKind::Folder
            } else {
                TileKind::Others { count: 3, bytes: 9 }
            },
            header: open.map(|h| Rect::new(rect.x, rect.y, rect.w, h)),
        }
    }

    fn options() -> Options {
        super::super::treemap::options()
    }

    fn texts(tiles: &[Tile], names: &Names, extent: (f32, f32)) -> Vec<Text> {
        plan_text(
            tiles,
            &options(),
            &View::IDENTITY,
            extent,
            names,
            &mut Fixed,
        )
    }

    fn only(texts: &[Text], face: Face) -> Vec<&Text> {
        texts.iter().filter(|text| text.face == face).collect()
    }

    #[test]
    fn others_is_never_marked_and_a_node_is_marked_by_its_id() {
        let others = tile(None, 0, Rect::new(0.0, 0.0, 10.0, 10.0), None);
        let folder = Tile {
            id: Some(7),
            kind: TileKind::Folder,
            ..others
        };
        // The bug: `None == None` painted every Others tile as selected.
        assert!(!is_marked(&others, None));
        assert!(!is_marked(&others, Some(7)));
        assert!(is_marked(&folder, Some(7)));
        assert!(!is_marked(&folder, Some(8)));
        assert!(!is_marked(&folder, None));
    }

    #[test]
    fn a_top_level_band_names_the_tile_and_drops_the_size_under_110_px() {
        let names = Names(vec![("Videos", 1_500_000_000), ("Music", 2_000)]);
        let tiles = [
            tile(Some(0), 0, Rect::new(0.0, 0.0, 200.0, 100.0), Some(22.0)),
            tile(Some(1), 0, Rect::new(200.0, 0.0, 100.0, 100.0), Some(22.0)),
        ];
        let out = texts(&tiles, &names, (300.0, 100.0));
        let band_names = only(&out, Face::BandName);
        assert_eq!(band_names.len(), 2);
        assert_eq!(band_names[0].text, "Videos");
        // 6 px in, below the 2 px strip.
        assert_eq!((band_names[0].x, band_names[0].y), (6.0, 3.0));
        let sizes = only(&out, Face::BandSize);
        assert_eq!(sizes.len(), 1, "the 100 px tile drops its size");
        assert_eq!(sizes[0].text, format_bytes(1_500_000_000));
        // Right aligned with the 6 px padding: the 199 px tile ends at 193.
        let width = format_bytes(1_500_000_000).chars().count() as f32 * 6.0;
        assert!((sizes[0].x + width - 193.0).abs() < 0.01);
    }

    #[test]
    fn a_tile_narrower_than_44_px_or_too_short_has_no_band() {
        let names = Names(vec![("A", 1), ("B", 1)]);
        let tiles = [
            tile(Some(0), 0, Rect::new(0.0, 0.0, 43.0, 100.0), None),
            tile(Some(1), 0, Rect::new(43.0, 0.0, 200.0, 27.0), None),
        ];
        assert!(texts(&tiles, &names, (300.0, 100.0)).is_empty());
    }

    #[test]
    fn a_long_name_is_cut_with_an_ellipsis_to_fit_its_band() {
        let names = Names(vec![("a-very-long-folder-name", 1_000)]);
        let tiles = [tile(
            Some(0),
            0,
            Rect::new(0.0, 0.0, 100.0, 100.0),
            Some(22.0),
        )];
        let out = texts(&tiles, &names, (100.0, 100.0));
        let name = &only(&out, Face::BandName)[0].text;
        assert!(name.ends_with('\u{2026}'), "{name}");
        assert!(name.chars().count() as f32 * 6.0 <= 99.0 - 12.0);
    }

    #[test]
    fn labels_chain_one_line_lower_when_the_parent_is_labelled() {
        // personal / Rust / dbflux, each the biggest child of the one before.
        let names = Names(vec![
            ("dev", 3_000),
            ("personal", 2_000_000),
            ("Rust", 1_500_000),
            ("dbflux", 1_000_000),
        ]);
        let tiles = [
            tile(Some(0), 0, Rect::new(0.0, 0.0, 400.0, 200.0), Some(22.0)),
            tile(Some(1), 1, Rect::new(0.0, 22.0, 380.0, 170.0), Some(0.0)),
            tile(Some(2), 2, Rect::new(0.0, 22.0, 300.0, 120.0), Some(0.0)),
            tile(Some(3), 3, Rect::new(0.0, 22.0, 200.0, 60.0), None),
        ];
        let out = texts(&tiles, &names, (400.0, 200.0));
        let rows: Vec<(String, f32, f32)> = only(&out, Face::Name)
            .iter()
            .map(|text| (text.text.clone(), text.x, text.y))
            .collect();
        // 5 px in, 3 px below the tile's top (22), then 14 px lower each.
        assert_eq!(
            rows,
            vec![
                ("personal".to_owned(), 5.0, 25.0),
                ("Rust".to_owned(), 5.0, 39.0),
                ("dbflux".to_owned(), 5.0, 53.0),
            ]
        );
        // The size sits 8 px after the name, in its own face.
        let sizes = only(&out, Face::Size);
        assert_eq!(sizes.len(), 3);
        assert_eq!(sizes[0].x, 5.0 + 8.0 * 6.0 + 8.0);
    }

    /// Zoomed so the tiles' tops and left edges are far off screen.
    fn zoomed(tiles: &[Tile], names: &Names, extent: (f32, f32)) -> Vec<Text> {
        let view = View {
            scale: 4.0,
            origin_x: 100.0,
            origin_y: 100.0,
        };
        plan_text(tiles, &options(), &view, extent, names, &mut Fixed)
    }

    #[test]
    fn a_band_is_pinned_to_the_visible_part_of_its_tile() {
        // On screen the tile spans x -400..400 and y -400..200 in a 400 x 300
        // map: its own corner is off screen, so the band stays at the map's.
        let names = Names(vec![("Videos", 1_500_000_000)]);
        let tiles = [tile(
            Some(0),
            0,
            Rect::new(0.0, 0.0, 200.0, 150.0),
            Some(22.0),
        )];
        let out = zoomed(&tiles, &names, (400.0, 300.0));
        let name = &only(&out, Face::BandName)[0];
        assert_eq!(name.text, "Videos");
        assert_eq!((name.x, name.y), (6.0, 3.0));
        let size = &only(&out, Face::BandSize)[0];
        // Right aligned to the visible edge, not to the tile's (x = 400 - 1).
        let width = format_bytes(1_500_000_000).chars().count() as f32 * 6.0;
        assert!((size.x + width - (399.0 - 6.0)).abs() < 0.01, "{}", size.x);
    }

    #[test]
    fn a_band_slides_no_lower_than_its_tile_ends() {
        // Only 12 px of the tile are left on screen: the 18 px band is not
        // drawn in a tile that cannot hold it.
        let names = Names(vec![("Videos", 1)]);
        let tiles = [tile(
            Some(0),
            0,
            Rect::new(0.0, 0.0, 200.0, 150.0),
            Some(22.0),
        )];
        let out = zoomed(&tiles, &names, (400.0, 300.0));
        assert!(!only(&out, Face::BandName).is_empty());
        let view = View {
            scale: 4.0,
            origin_x: 100.0,
            origin_y: 147.0,
        };
        let out = plan_text(
            &tiles,
            &options(),
            &view,
            (400.0, 300.0),
            &names,
            &mut Fixed,
        );
        assert!(only(&out, Face::BandName).is_empty(), "{out:?}");
    }

    #[test]
    fn a_chained_label_keeps_to_the_visible_corner_of_a_big_tile() {
        let names = Names(vec![
            ("dev", 3_000),
            ("personal", 2_000_000),
            ("Rust", 1_500_000),
        ]);
        let tiles = [
            tile(Some(0), 0, Rect::new(0.0, 0.0, 200.0, 150.0), Some(22.0)),
            tile(Some(1), 1, Rect::new(0.0, 22.0, 200.0, 128.0), Some(0.0)),
            tile(Some(2), 2, Rect::new(0.0, 22.0, 150.0, 100.0), None),
        ];
        let out = zoomed(&tiles, &names, (400.0, 300.0));
        let rows: Vec<(String, f32, f32)> = only(&out, Face::Name)
            .iter()
            .map(|text| (text.text.clone(), text.x, text.y))
            .collect();
        assert_eq!(
            rows,
            vec![
                ("personal".to_owned(), 5.0, 25.0),
                ("Rust".to_owned(), 5.0, 39.0),
            ],
            "the chain starts at the top left of what is visible, under the band"
        );
        let band = &only(&out, Face::BandName)[0];
        assert!(
            rows.iter().all(|(_, _, y)| *y >= band.y + 18.0),
            "no label lands on the pinned band"
        );
    }

    #[test]
    fn a_pinned_label_takes_the_next_free_line_instead_of_vanishing() {
        // Two big tiles, the second starting under the first one's label, both zoomed past the top edge: their
        // labels are both pinned to the map's top, and the first one is long
        // enough to run under the second's.
        let names = Names(vec![
            ("dev", 1),
            ("a-folder-with-a-rather-long-name", 9_000_000),
            ("feature-worktree", 8_000_000),
        ]);
        let tiles = [
            tile(Some(0), 0, Rect::new(0.0, 0.0, 300.0, 150.0), Some(22.0)),
            tile(Some(1), 1, Rect::new(0.0, 22.0, 150.0, 128.0), None),
            tile(Some(2), 1, Rect::new(30.0, 22.0, 150.0, 128.0), None),
        ];
        let view = View {
            scale: 2.0,
            origin_x: 0.0,
            origin_y: 40.0,
        };
        let out = plan_text(
            &tiles,
            &options(),
            &view,
            (600.0, 300.0),
            &names,
            &mut Fixed,
        );
        let rows: Vec<(String, f32)> = only(&out, Face::Name)
            .iter()
            .map(|text| (text.text.clone(), text.y))
            .collect();
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert!(rows[1].1 > rows[0].1, "the second drops a line: {rows:?}");
    }

    #[test]
    fn a_label_off_the_bottom_of_its_tile_is_not_pinned_over_the_next() {
        // The tile ends 8 px into the map: a 14 px label does not fit.
        let names = Names(vec![("dev", 3_000), ("personal", 2_000_000)]);
        let tiles = [
            tile(Some(0), 0, Rect::new(0.0, 0.0, 200.0, 150.0), Some(22.0)),
            tile(Some(1), 1, Rect::new(0.0, 22.0, 200.0, 128.0), None),
        ];
        let view = View {
            scale: 1.0,
            origin_x: 0.0,
            origin_y: 150.0 - 8.0 + 0.0,
        };
        let out = plan_text(
            &tiles,
            &options(),
            &view,
            (400.0, 300.0),
            &names,
            &mut Fixed,
        );
        assert!(only(&out, Face::Name).is_empty(), "{out:?}");
    }

    #[test]
    fn a_label_has_to_fit_inside_its_biggest_child() {
        // The child in the same corner is only 40 px wide: the parent's name
        // (8 characters, 48 px) would cross into its sibling, so it is not
        // drawn, and the child (a short name) is on the first line.
        let names = Names(vec![("dev", 1), ("longname", 5_000), ("ab", 4_000)]);
        let tiles = [
            tile(Some(0), 0, Rect::new(0.0, 0.0, 400.0, 200.0), Some(22.0)),
            tile(Some(1), 1, Rect::new(0.0, 22.0, 300.0, 100.0), Some(0.0)),
            tile(Some(2), 2, Rect::new(0.0, 22.0, 40.0, 60.0), None),
        ];
        let out = texts(&tiles, &names, (400.0, 200.0));
        let names: Vec<(&str, f32)> = only(&out, Face::Name)
            .iter()
            .map(|text| (text.text.as_str(), text.y))
            .collect();
        assert_eq!(names, vec![("ab", 25.0)]);
    }

    #[test]
    fn the_size_is_dropped_before_the_name() {
        let names = Names(vec![("dev", 1), ("source", 9_000_000)]);
        // "source" is 36 px; with the size it needs 36 + 8 + 5 chars * 6.
        let wide = [
            tile(Some(0), 0, Rect::new(0.0, 0.0, 400.0, 200.0), Some(22.0)),
            tile(Some(1), 1, Rect::new(0.0, 22.0, 120.0, 60.0), None),
        ];
        let out = texts(&wide, &names, (400.0, 200.0));
        assert_eq!(only(&out, Face::Name).len(), 1);
        assert_eq!(only(&out, Face::Size).len(), 1);

        let narrow = [
            tile(Some(0), 0, Rect::new(0.0, 0.0, 400.0, 200.0), Some(22.0)),
            tile(Some(1), 1, Rect::new(0.0, 22.0, 60.0, 60.0), None),
        ];
        let out = texts(&narrow, &names, (400.0, 200.0));
        assert_eq!(only(&out, Face::Name).len(), 1, "the name still fits");
        assert!(only(&out, Face::Size).is_empty(), "the size does not");

        let tiny = [
            tile(Some(0), 0, Rect::new(0.0, 0.0, 400.0, 200.0), Some(22.0)),
            tile(Some(1), 1, Rect::new(0.0, 22.0, 40.0, 60.0), None),
        ];
        assert!(only(&texts(&tiny, &names, (400.0, 200.0)), Face::Name).is_empty());
    }

    #[test]
    fn a_label_never_lands_on_one_already_placed() {
        let names = Names(vec![("dev", 1), ("alpha", 9), ("beta", 8)]);
        // Two siblings whose labels would overlap: the second starts 3 px
        // right of the first's corner.
        let tiles = [
            tile(Some(0), 0, Rect::new(0.0, 0.0, 400.0, 200.0), Some(22.0)),
            tile(Some(1), 1, Rect::new(0.0, 22.0, 100.0, 60.0), None),
            tile(Some(2), 1, Rect::new(3.0, 22.0, 100.0, 60.0), None),
        ];
        let out = texts(&tiles, &names, (400.0, 200.0));
        let named: Vec<&str> = only(&out, Face::Name)
            .iter()
            .map(|text| text.text.as_str())
            .collect();
        assert_eq!(named, vec!["alpha"]);
    }

    #[test]
    fn others_is_labelled_like_any_tile_and_a_tile_too_small_is_not() {
        let names = Names(vec![("dev", 1), ("x", 1)]);
        let tiles = [
            tile(Some(0), 0, Rect::new(0.0, 0.0, 400.0, 200.0), Some(22.0)),
            tile(None, 1, Rect::new(0.0, 22.0, 100.0, 60.0), None),
            tile(Some(1), 1, Rect::new(120.0, 22.0, 8.0, 8.0), None),
        ];
        let out = texts(&tiles, &names, (400.0, 200.0));
        let named: Vec<&str> = only(&out, Face::Name)
            .iter()
            .map(|text| text.text.as_str())
            .collect();
        assert_eq!(named, vec!["Others"]);
    }

    #[test]
    fn only_the_topmost_reclaimable_tile_is_hatched() {
        let tiles = vec![
            tile(Some(0), 0, Rect::new(0.0, 0.0, 200.0, 100.0), Some(22.0)),
            tile(Some(1), 1, Rect::new(0.0, 22.0, 100.0, 60.0), None),
            tile(Some(2), 0, Rect::new(200.0, 0.0, 100.0, 100.0), None),
            tile(None, 1, Rect::new(0.0, 82.0, 50.0, 10.0), None),
        ];
        let mosaic = Mosaic::new(
            tiles,
            options(),
            Rc::new(Names(vec![("a", 1), ("b", 1), ("c", 1)])),
            |id| if id == 2 { Group::Danger } else { Group::Info },
            // Tiles 0 and 1 are both reclaimable, and so is tile 2.
            |_| true,
        );
        assert_eq!(mosaic.hatched(), 2, "tile 1 is under tile 0's hatch");
        assert_eq!(mosaic.group_at(0), Some(Group::Info));
        assert_eq!(mosaic.group_at(2), Some(Group::Danger));
        assert_eq!(
            mosaic.group_at(3),
            Some(Group::None),
            "Others has no kind and no hatch"
        );
    }

    #[test]
    fn hatch_stripes_cover_the_whole_tile() {
        let rect = (0.0, 0.0, 240.0, 140.0);
        let stripes = hatch_stripes(rect);
        assert!(!stripes.is_empty());
        for (from, to) in &stripes {
            for end in [from, to] {
                assert!(end.0 >= -0.01 && end.0 <= rect.2 + 0.01);
                assert!(end.1 >= -0.01 && end.1 <= rect.3 + 0.01);
            }
        }
        // The family is `HATCH_STEP` apart along the diagonal, so no point of
        // the tile is farther from a stripe than half a step.
        let distance = |from: (f32, f32), at: (f32, f32)| {
            ((at.0 - from.0) - (at.1 - from.1)).abs() / std::f32::consts::SQRT_2
        };
        for x in [0.5, 1.0, 12.0, 60.0, 137.0, 239.0] {
            for y in [0.5, 1.0, 9.0, 70.0, 133.0, 139.0] {
                let nearest = stripes
                    .iter()
                    .map(|(from, _)| distance(*from, (x, y)))
                    .fold(f32::INFINITY, f32::min);
                assert!(
                    nearest <= HATCH_STEP / 2.0,
                    "({x}, {y}) lies {nearest} px from the nearest stripe"
                );
            }
        }
        assert!(hatch_stripes((0.0, 0.0, 0.0, 10.0)).is_empty());
        assert!(hatch_stripes((0.0, 0.0, 10.0, 0.0)).is_empty());
    }
}
