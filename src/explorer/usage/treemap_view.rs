//! The treemap the Usage page draws: the folders of one analysis as a mosaic
//! of quads, coloured by what they hold and hatched where their space can be
//! had back.
//!
//! The layout, the view transform and the wheel's decision are
//! [`fileflux::core::treemap`]'s; this module paints them and turns the
//! pointer into the session's vocabulary. Fills, the hatch, hover, selection
//! and the keyboard cursor go into one canvas, in layout order (a parent
//! before its children, so a child covers its parent), and the tile labels are
//! drawn over it as text, which is what keeps them crisp at every zoom. The
//! pointer handlers are registered on the canvas and filtered by its bounds,
//! so a label never swallows a click.
//!
//! Every colour is a Bolt token or the documented kind ladder of
//! `design/system.md` ("App patterns > Treemap"): the kind's semantic colour
//! mixed over the panel at 24, 34 or 46 % by depth, the reclaimable hatch at
//! 10 % of the strong text colour. No new size, radius or hue enters the
//! system here, and the sizes are the artboard's: a 22 px name band for the
//! top level, a 16 px label row deeper.
//!
//! A tile is a Bolt surface, not a coloured rectangle: a `--panel` fill, a 1 px
//! `--line` hairline, one of the two documented control cuts, and a 3 px
//! `--background` gutter around it, so the mosaic reads as nested panels on the
//! map's field. The kind is an 8 px swatch in the tile's name band; the body
//! stays `--panel` and carries the hatch when the tile's space can be had back.

use std::rc::Rc;
use std::time::{Duration, Instant};

use bolt::controls::Button;
use bolt::primitives::{Chamfer, Progress};
use bolt::tokens::{ChamferCut, ChromeColors};
use fileflux::core::classify::{self, Kind, Reclaim};
use fileflux::core::places::format_bytes;
use fileflux::core::treemap::{Rect, Size, TileId, Transition, View};
use gpui::{
    App, Bounds, Context, Corners, DispatchPhase, Div, Edges, Hsla, InteractiveElement,
    IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement, PathBuilder, Pixels,
    Rgba, ScrollWheelEvent, Stateful, Styled, WeakEntity, Window, canvas, div, point, px, quad,
};
use gpui_component::ActiveTheme;

use super::session::UsageSession;
use super::treemap::TreemapHover;
use crate::explorer::view::Explorer;

/// The padding of the treemap column, the gap between its rows, and the
/// heights of its header and legend.
const MAP_PADDING: f32 = 14.0;
const MAP_GAP: f32 = 12.0;
const MAP_HEADER_HEIGHT: f32 = 24.0;
const LEGEND_HEIGHT: f32 = 18.0;
/// The height of a top-level name band and of a deeper label row.
const BAND_HEIGHT: f32 = 22.0;
const SLIM_HEIGHT: f32 = 16.0;
/// The background gutter every tile leaves around itself: the field shows
/// through it, so two siblings stand three pixels apart and a child floats
/// inside its parent instead of sharing its surface.
const GUTTER: f32 = 3.0;
/// The padding of a name band, and the gap between its swatch, name and size.
const BAND_PADDING: f32 = 8.0;
const BAND_GAP: f32 = 6.0;
/// The kind swatch at the start of a name band.
const SWATCH: f32 = 8.0;
/// The narrowest band that still names its tile with a size beside the name.
const SIZE_MIN_WIDTH: f32 = 110.0;
/// The narrowest tile that keeps a label: below this the text would be a smear.
const LABEL_MIN_WIDTH: f32 = 44.0;
/// How long one region change takes. The app has no reduced-motion setting, so
/// the animation is kept short enough to read as a transition, not a move.
pub(crate) const ANIMATION: Duration = Duration::from_millis(140);
/// The selection wash, the tint edge, the keyboard ring, and the hatch.
const SELECTION_WASH: f32 = 0.12;
const SELECTION_EDGE: f32 = 2.0;
const CURSOR_EDGE: f32 = 1.5;
const CURSOR_INSET: f32 = 3.0;
const HATCH_ALPHA: f32 = 0.10;
const HATCH_STEP: f32 = 7.0;
/// The most hatch lines one tile draws, however big it is.
const HATCH_LIMIT: f32 = 400.0;
/// The ladder: the kind colour mixed over the panel at this share, by depth.
const LADDER: [f32; 3] = [0.24, 0.34, 0.46];
/// The kinds the legend names, in the design's order: the ladder's hues, then
/// "no kind".
const LEGEND_KINDS: [Kind; 6] = [
    Kind::Code,
    Kind::Cache,
    Kind::Toolchain,
    Kind::Git,
    Kind::Media,
    Kind::Other,
];

/// One region change being animated: where it started and where the same
/// region sits in the layout being switched to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Animation {
    /// The region of the new layout the change is about: the whole layout when
    /// a folder is entered, the entered folder's tile when it is left.
    base: Rect,
    transition: Transition,
    started: Instant,
}

impl Animation {
    /// Entering a folder: its contents grow out of where the folder was.
    pub(crate) fn enter(from: Rect, size: Size) -> Self {
        let base = Rect::new(0.0, 0.0, size.w, size.h);
        Self {
            base,
            transition: Transition::new(from, base),
            started: Instant::now(),
        }
    }

    /// Leaving a folder: the folder shrinks back into its place in the parent.
    pub(crate) fn ascend(child: Rect, size: Size) -> Self {
        let whole = Rect::new(0.0, 0.0, size.w, size.h);
        Self {
            base: child,
            transition: Transition::new(whole, child),
            started: Instant::now(),
        }
    }

    /// The view to paint with at `now`; `None` once the change has settled.
    pub(crate) fn view(&self, now: Instant) -> Option<View> {
        let elapsed = now.saturating_duration_since(self.started);
        let t = elapsed.as_secs_f32() / ANIMATION.as_secs_f32().max(f32::EPSILON);
        if t >= 1.0 {
            return None;
        }
        Some(view_between(self.base, self.transition.at(t)))
    }
}

/// The view that maps `base` (in layout pixels) onto `screen`.
fn view_between(base: Rect, screen: Rect) -> View {
    let scale = (screen.w / base.w.max(1.0)).min(screen.h / base.h.max(1.0));
    if !scale.is_finite() || scale <= f32::EPSILON {
        return View::IDENTITY;
    }
    let pad_x = (screen.w - base.w * scale) / 2.0;
    let pad_y = (screen.h - base.h * scale) / 2.0;
    View {
        scale,
        origin_x: base.x - (screen.x + pad_x) / scale,
        origin_y: base.y - (screen.y + pad_y) / scale,
    }
}

/// What one drawn tile says, taken from the cached layout before the frame.
#[derive(Clone, Debug, PartialEq)]
struct Drawn {
    id: Option<TileId>,
    rect: Rect,
    /// A top level tile keeps the design's 22 px name band.
    band: bool,
    name: String,
    bytes: u64,
    items: u64,
    /// The kind swatch of this tile, on the design's ladder by depth.
    swatch: Hsla,
    reclaim: Option<Reclaim>,
    /// How many children the tile folds into itself, for the "Others" tile.
    others: Option<usize>,
    rect_index: usize,
}

/// Which tiles are drawn apart from the rest.
#[derive(Clone, Copy, Default)]
struct Marks {
    hovered: Option<TileId>,
    selected: Option<TileId>,
    /// The tile the keyboard is on, outlined inside the selection.
    cursor: Option<TileId>,
}

/// The colours the paint phase needs, read from the theme where a context was
/// available.
#[derive(Clone, Copy)]
struct Palette {
    background: Hsla,
    panel: Hsla,
    line: Hsla,
    hover: Hsla,
    strong: Hsla,
    tint: Hsla,
}

/// The treemap column: the header row, the map and the legend.
pub(crate) fn render(
    session: &UsageSession,
    weak: &WeakEntity<Explorer>,
    cx: &mut Context<Explorer>,
) -> Stateful<Div> {
    let colors = bolt::colors(cx);
    let size = session.map_size();
    let palettes = Palette {
        background: colors.background,
        panel: colors.panel,
        line: colors.line,
        hover: colors.hover,
        strong: colors.strong,
        tint: ChromeColors::tint(cx.theme()),
    };
    let view = session
        .anim
        .and_then(|anim| anim.view(Instant::now()))
        .unwrap_or(session.view);
    let drawn = Rc::new(drawn_tiles(session, size, cx));
    let marks = Marks {
        hovered: session.hover_tile.map(|hover| hover.tile),
        selected: session.selected_tile(),
        cursor: session.selected_tile(),
    };
    let measure = weak.clone();
    let events = weak.clone();
    let paint = Rc::clone(&drawn);
    let map = div()
        .id("explorer-usage-map")
        .relative()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .overflow_hidden()
        .child(
            canvas(
                move |bounds, window, cx| {
                    // The measured size is what the layout is computed in: laying the map
                    // out mid-layout would leave this frame drawing the cache
                    // from before it.
                    let measured =
                        Size::new(f32::from(bounds.size.width), f32::from(bounds.size.height));
                    if let Err(error) = measure.update(cx, |this, cx| {
                        if this.usage_map_size(measured, cx) {
                            window.request_animation_frame();
                        }
                    }) {
                        log::debug!("the treemap outlived its explorer: {error}");
                    }
                    bounds
                },
                move |bounds, _state, window, _cx| {
                    paint_map(bounds, &paint, marks, view, palettes, window);
                    listen(&events, bounds, window);
                },
            )
            .size_full(),
        );
    let mut body = map;
    for tile in drawn.iter() {
        if let Some(label) = tile_label(tile, view, cx) {
            body = body.child(label);
        }
    }
    if let Some(tooltip) = tooltip(session, drawn.as_ref(), cx) {
        body = body.child(tooltip);
    }
    let mut column = div()
        .id("explorer-usage-treemap")
        .flex_1()
        .min_w_0()
        .min_h_0()
        .p(px(MAP_PADDING))
        .flex()
        .flex_col()
        .gap(px(MAP_GAP))
        .child(header(session, cx))
        .child(body);
    if let Some(progress) = measuring(session, cx) {
        column = column.child(progress);
    }
    column.child(legend(cx))
}

/// The line under the map while the walk runs: how many of the folder's
/// children are done, as Bolt's `Progress` bar with the count in mono beside
/// it — the same count the status line ends with, because the final total is
/// not known yet. The tiles that are not drawn yet are what the count is for.
fn measuring(session: &UsageSession, cx: &mut Context<Explorer>) -> Option<gpui::AnyElement> {
    let (done, total) = session.children_measured()?;
    if total == 0 {
        return None;
    }
    let colors = bolt::colors(cx);
    let share = done as f32 / total as f32;
    let label = format!("{done} of {total} measured");
    Some(
        div()
            .id("explorer-usage-map-progress")
            .flex_none()
            .h(px(LEGEND_HEIGHT))
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(div().flex_1().min_w_0().child(
                Progress::new("explorer-usage-map-progress-bar", share).label(label.clone()),
            ))
            .child(
                div()
                    .flex_none()
                    .font_family(bolt::fonts::editor_family(cx))
                    .text_size(px(12.0))
                    .text_color(colors.muted)
                    .child(label),
            )
            .into_any_element(),
    )
}

/// The tiles of the cached layout, with the text and the fill they are drawn
/// with.
fn drawn_tiles(session: &UsageSession, size: Size, cx: &mut Context<Explorer>) -> Vec<Drawn> {
    if session.tree().is_none() {
        return partial_drawn(session, size, cx);
    }
    let Some(cache) = session
        .treemap
        .as_ref()
        .filter(|cache| cache.stamp.size == size && cache.stamp.shown == session.shown)
    else {
        return Vec::new();
    };
    let mut drawn = Vec::with_capacity(cache.tiles.len());
    for (index, tile) in cache.tiles.iter().enumerate() {
        let (name, bytes, items, others) = match tile.kind {
            fileflux::core::treemap::Kind::Folder | fileflux::core::treemap::Kind::File => {
                let Some(id) = tile.id else {
                    continue;
                };
                (
                    cache.graph.name(id),
                    cache.graph.size(id),
                    cache.graph.items(id),
                    None,
                )
            }
            fileflux::core::treemap::Kind::Others { count, bytes } => {
                ("Others".to_owned(), bytes, count as u64, Some(count))
            }
        };
        let kind = tile.id.map_or(Kind::Other, |id| cache.graph.kind(id));
        drawn.push(Drawn {
            id: tile.id,
            rect: tile.rect,
            band: tile.depth == 0,
            name,
            bytes,
            items,
            swatch: kind_fill(kind, tile.depth, cx),
            reclaim: tile.id.and_then(|id| cache.graph.reclaim(id)),
            others,
            rect_index: index,
        });
    }
    drawn
}

/// The tiles of the walk so far: one level, from the rows measured so far,
/// drawn with the same band, swatch and cut as the finished map. No children
/// and no hatch: the walk has finished no folder, so nothing below a row and
/// nothing of its shape is known yet — only how much space it holds.
fn partial_drawn(session: &UsageSession, size: Size, cx: &mut Context<Explorer>) -> Vec<Drawn> {
    let Some(map) = session
        .partial_map
        .as_ref()
        .filter(|map| map.stamp.size == size && map.stamp.shown == session.shown)
    else {
        return Vec::new();
    };
    let mut drawn = Vec::with_capacity(map.tiles.len());
    for (index, tile) in map.tiles.iter().enumerate() {
        let (name, bytes, items, kind, others) = match tile.kind {
            fileflux::core::treemap::Kind::Folder | fileflux::core::treemap::Kind::File => {
                let Some(row) = tile.id.and_then(|id| map.row(id)) else {
                    continue;
                };
                let kind = if row.is_folder {
                    classify::kind_of_folder_name(&row.name).unwrap_or_default()
                } else {
                    classify::kind_of_file_name(&row.name)
                };
                (
                    row.name.to_string_lossy().into_owned(),
                    row.bytes,
                    row.items,
                    kind,
                    None,
                )
            }
            fileflux::core::treemap::Kind::Others { count, bytes } => (
                "Others".to_owned(),
                bytes,
                count as u64,
                Kind::Other,
                Some(count),
            ),
        };
        drawn.push(Drawn {
            id: tile.id,
            rect: tile.rect,
            band: tile.depth == 0,
            name,
            bytes,
            items,
            swatch: kind_fill(kind, tile.depth, cx),
            reclaim: None,
            others,
            rect_index: index,
        });
    }
    drawn
}

/// The height of a tile's name band: the design's 22 px top level row and
/// 16 px deeper one, or none when the tile has no room for the row.
fn band_height(tile: &Drawn, screen: Rect) -> f32 {
    let band = if tile.band { BAND_HEIGHT } else { SLIM_HEIGHT };
    if screen.w < LABEL_MIN_WIDTH || screen.h < band + 2.0 {
        0.0
    } else {
        band
    }
}

fn tile_label(tile: &Drawn, view: View, cx: &mut Context<Explorer>) -> Option<gpui::AnyElement> {
    let colors = bolt::colors(cx);
    let screen = view.project(tile.rect);
    let height = band_height(tile, screen);
    if height <= 0.0 {
        return None;
    }
    let mono = bolt::fonts::editor_family(cx);
    // The band sits inside the tile's hairline, so its text starts one pixel in
    // and keeps the design's 8 px padding; the swatch leads it.
    let mut row = div()
        .id(gpui::ElementId::Name(
            format!("explorer-usage-tile-{}", tile.rect_index).into(),
        ))
        .absolute()
        .left(px(screen.x + 1.0))
        .top(px(screen.y + 1.0))
        .w(px((screen.w - 2.0).max(0.0)))
        .h(px(height - 1.0))
        .flex()
        .items_center()
        .gap(px(BAND_GAP))
        .px(px(BAND_PADDING))
        .overflow_hidden()
        .whitespace_nowrap()
        .text_color(colors.strong)
        .child(
            div()
                .flex_none()
                .w(px(SWATCH))
                .h(px(SWATCH))
                .bg(tile.swatch),
        );
    row = if tile.band {
        row.text_size(px(13.0))
            .font_weight(gpui::FontWeight::SEMIBOLD)
    } else {
        row.font_family(mono.clone()).text_size(px(12.0))
    };
    let mut element = row.child(div().flex_1().min_w_0().truncate().child(tile.name.clone()));
    if tile.band && screen.w >= SIZE_MIN_WIDTH {
        element = element.child(
            div()
                .flex_none()
                .font_family(mono)
                .text_size(px(12.0))
                .child(format_bytes(tile.bytes)),
        );
    }
    Some(element.into_any_element())
}

/// The header above the map: the folder drawn, its totals, and Up.
fn header(session: &UsageSession, cx: &mut Context<Explorer>) -> gpui::AnyElement {
    let colors = bolt::colors(cx);
    let name = session.shown.file_name().map_or_else(
        || session.shown.to_string_lossy().into_owned(),
        |name| name.to_string_lossy().into_owned(),
    );
    let meta = match (session.shown_folder(), session.summary()) {
        (Some(show), _) => format!(
            "{} \u{b7} {} \u{b7} {}",
            session.shown.to_string_lossy(),
            format_bytes(show.bytes),
            items_label(show.items)
        ),
        // While the walk runs the totals are still growing, so they are said
        // to be so far rather than left out.
        (None, Some(counted)) => format!(
            "{} \u{b7} {} \u{b7} {} so far",
            session.shown.to_string_lossy(),
            format_bytes(counted.bytes),
            items_label(counted.items)
        ),
        (None, None) => session.shown.to_string_lossy().into_owned(),
    };
    let chip = Button::new("explorer-usage-map-up", "Up a level")
        .inline()
        .secondary()
        .disabled(session.up_target().is_none())
        .on_click(cx.listener(|this, _event, window, cx| {
            this.usage_up(window, cx);
        }));
    div()
        .id("explorer-usage-map-header")
        .flex_none()
        .h(px(MAP_HEADER_HEIGHT))
        .flex()
        .items_center()
        .gap(px(10.0))
        .child(
            div()
                .flex_none()
                .text_size(px(10.5))
                .font_weight(gpui::FontWeight::EXTRA_BOLD)
                .text_color(colors.muted)
                .child(name.to_uppercase()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_family(bolt::fonts::editor_family(cx))
                .text_size(px(12.0))
                .text_color(colors.muted)
                .child(meta),
        )
        .child(chip)
        .into_any_element()
}

fn items_label(count: u64) -> String {
    if count == 1 {
        "1 item".to_owned()
    } else {
        format!("{count} items")
    }
}

/// The legend under the map: a swatch per kind of the ladder, then the
/// reclaimable hatch.
fn legend(cx: &mut Context<Explorer>) -> gpui::AnyElement {
    let colors = bolt::colors(cx);
    let neutral = kind_fill(Kind::Other, 0, cx);
    let hatch_colour = colors.strong.opacity(HATCH_ALPHA);
    let mut row = div()
        .id("explorer-usage-map-legend")
        .flex_none()
        .h(px(LEGEND_HEIGHT))
        .flex()
        .items_center()
        .gap(px(16.0))
        .text_size(px(12.0))
        .text_color(colors.muted);
    for kind in LEGEND_KINDS {
        row = row.child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_none()
                        .w(px(8.0))
                        .h(px(8.0))
                        .bg(kind_fill(kind, 0, cx)),
                )
                .child(kind.label()),
        );
    }
    // The legend's swatch is the tile's hatch at 8 px: the same stripe
    // geometry, so what the legend promises is what the map draws.
    let hatch = canvas(
        |bounds, _window, _cx| bounds,
        move |bounds, _state, window, _cx| {
            let rect = (
                f32::from(bounds.origin.x),
                f32::from(bounds.origin.y),
                f32::from(bounds.size.width),
                f32::from(bounds.size.height),
            );
            window.paint_quad(gpui::fill(bounds, neutral));
            for (from, to) in hatch_stripes(rect) {
                let mut builder = PathBuilder::stroke(px(1.0));
                builder.move_to(point(px(from.0), px(from.1)));
                builder.line_to(point(px(to.0), px(to.1)));
                if let Ok(path) = builder.build() {
                    window.paint_path(path, hatch_colour);
                }
            }
        },
    )
    .flex_none()
    .size(px(8.0));
    row.child(
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(hatch)
            .child("Regenerable"),
    )
    .into_any_element()
}

/// The fill of a kind at a depth: its semantic colour mixed over the panel, so
/// a deeper tile of the same kind is lighter and an unclassified folder keeps
/// the neutral ramp.
pub(crate) fn kind_fill(kind: Kind, depth: u32, cx: &App) -> Hsla {
    let colors = bolt::colors(cx);
    let level = usize::try_from(depth).unwrap_or(usize::MAX).min(2);
    let share = LADDER.get(level).copied().unwrap_or(LADDER[2]);
    let base = match kind {
        Kind::Code | Kind::Documents => colors.info,
        // Build output and caches share the warning hue: both are space the
        // next build or the next download puts back.
        Kind::Cache | Kind::Archives | Kind::Build => colors.warning,
        Kind::Toolchain => colors.success,
        Kind::Git | Kind::Synced => colors.muted,
        Kind::Media => colors.danger,
        // No kind carries no hue: the neutrals from `--raised` to `--line-2`.
        Kind::Other => return mix(colors.line_2, colors.raised, share),
    };
    mix(base, colors.panel, share)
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

/// Every 45 degree hatch stripe of the rectangle `(x, y, w, h)`:
///
/// The stripes are the family `y = x - offset` at a `HATCH_STEP` spacing, each
/// clipped to the rectangle, from the offset that touches the bottom left
/// corner to the one that touches the top right. A hatch has to cover the whole
/// tile -- the legend shows the same stripes at 8 px -- so the walk starts at
/// the bottom-left corner and not at the diagonal, which would leave the
/// bottom-left triangle of every tile bare.
fn hatch_stripes(rect: (f32, f32, f32, f32)) -> Vec<((f32, f32), (f32, f32))> {
    let (_, _, w, h) = rect;
    let mut stripes = Vec::new();
    if w <= 0.0 || h <= 0.0 {
        return stripes;
    }
    let mut offset = 0.0;
    while offset <= w + h && stripes.len() < HATCH_LIMIT as usize {
        if let Some(one) = stripe(rect, offset) {
            stripes.push(one);
        }
        offset += HATCH_STEP;
    }
    stripes
}

/// One 45 degree hatch stripe of the rectangle `(x, y, w, h)`, `offset` pixels
/// down the diagonal, clipped to the rectangle.
fn stripe(rect: (f32, f32, f32, f32), offset: f32) -> Option<((f32, f32), (f32, f32))> {
    let (x, y, w, h) = rect;
    if w <= 0.0 || h <= 0.0 || offset < 0.0 {
        return None;
    }
    // The stripe runs 45 degrees down the rectangle, so entering and leaving
    // it is one clamp each.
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
    (enter.0 <= leave.0 && enter.1 <= leave.1).then_some((enter, leave))
}

/// The rectangle `bounds` grown by `by` on every side.
fn grown(bounds: Bounds<Pixels>, by: f32) -> Bounds<Pixels> {
    Bounds {
        origin: point(
            px(f32::from(bounds.origin.x) - by),
            px(f32::from(bounds.origin.y) - by),
        ),
        size: gpui::Size {
            width: px(f32::from(bounds.size.width) + 2.0 * by),
            height: px(f32::from(bounds.size.height) + 2.0 * by),
        },
    }
}

/// The cut of a tile: the library's two control cuts, a wider one at the top
/// level and the keycap cut deeper.
fn tile_cut(tile: &Drawn) -> Pixels {
    if tile.band {
        ChamferCut::CONTROL
    } else {
        ChamferCut::KEYCAP
    }
}

/// Paints the mosaic: every tile's surface and hatch, then hover, then the
/// selection and the keyboard ring over the subtree they belong to.
fn paint_map(
    bounds: Bounds<Pixels>,
    drawn: &[Drawn],
    marks: Marks,
    view: View,
    palette: Palette,
    window: &mut Window,
) {
    window.paint_quad(gpui::fill(bounds, palette.background));
    let origin = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
    let on_screen = |rect: Rect| Bounds {
        origin: point(px(origin.0 + rect.x), px(origin.1 + rect.y)),
        size: gpui::Size {
            width: px(rect.w.max(0.0)),
            height: px(rect.h.max(0.0)),
        },
    };
    for tile in drawn {
        let screen = view.project(tile.rect);
        if screen.w < 0.5 || screen.h < 0.5 {
            continue;
        }
        let quad_bounds = on_screen(screen);
        // The gutter goes first and in the map's background, so a tile cuts its
        // own frame out of its parent's surface instead of sharing it.
        window.paint_quad(gpui::fill(grown(quad_bounds, GUTTER), palette.background));
        Chamfer::new(tile_cut(tile))
            .fill(palette.panel)
            .border(palette.line)
            .paint(quad_bounds, palette.panel, window);
        let band = band_height(tile, screen);
        if band > 0.0 {
            let rule = Bounds {
                origin: point(
                    px(f32::from(quad_bounds.origin.x) + 1.0),
                    px(f32::from(quad_bounds.origin.y) + band - 1.0),
                ),
                size: gpui::Size {
                    width: px((screen.w - 2.0).max(0.0)),
                    height: px(1.0),
                },
            };
            window.paint_quad(gpui::fill(rule, palette.line));
        }
        if tile.reclaim.is_some() {
            let hatch = palette.strong.opacity(HATCH_ALPHA);
            // The hatch covers the tile's body, under its name band, inside its
            // hairline -- the same body the artboards draw it in. The stripes
            // are clipped to that rectangle by hand instead of painted into a
            // layer: a layer sits above every fill of the frame, so a hatched
            // parent would hatch its children too, and the mosaic would read as
            // one mesh.
            let body = (
                origin.0 + screen.x + 1.0,
                origin.1 + screen.y + band,
                (screen.w - 2.0).max(0.0),
                (screen.h - band - 1.0).max(0.0),
            );
            for (from, to) in hatch_stripes(body) {
                let mut builder = PathBuilder::stroke(px(1.0));
                builder.move_to(point(px(from.0), px(from.1)));
                builder.line_to(point(px(to.0), px(to.1)));
                if let Ok(path) = builder.build() {
                    window.paint_path(path, hatch);
                }
            }
        }
        if marks.hovered == tile.id {
            window.paint_quad(gpui::fill(quad_bounds, palette.hover));
        }
    }
    for tile in drawn {
        if marks.selected != tile.id && marks.cursor != tile.id {
            continue;
        }
        let screen = view.project(tile.rect);
        let quad_bounds = on_screen(screen);
        if marks.selected == tile.id {
            window.paint_quad(quad(
                quad_bounds,
                Corners::default(),
                palette.tint.opacity(SELECTION_WASH),
                Edges::all(px(SELECTION_EDGE)),
                palette.tint,
                gpui::BorderStyle::Solid,
            ));
        }
        if marks.cursor == tile.id {
            let ring = Bounds {
                origin: point(
                    px(f32::from(quad_bounds.origin.x) + CURSOR_INSET),
                    px(f32::from(quad_bounds.origin.y) + CURSOR_INSET),
                ),
                size: gpui::Size {
                    width: px((f32::from(quad_bounds.size.width) - 2.0 * CURSOR_INSET).max(0.0)),
                    height: px((f32::from(quad_bounds.size.height) - 2.0 * CURSOR_INSET).max(0.0)),
                },
            };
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

/// Registers the pointer handlers of one map: the wheel, the hover, the drag
/// that pans and the press.
fn listen(weak: &WeakEntity<Explorer>, bounds: Bounds<Pixels>, window: &mut Window) {
    let wheel = weak.clone();
    window.on_mouse_event(move |event: &ScrollWheelEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble || !bounds.contains(&event.position) {
            return;
        }
        let delta = f32::from(event.delta.pixel_delta(px(16.0)).y);
        if delta == 0.0 {
            return;
        }
        if let Err(error) = wheel.update(cx, |this, cx| {
            this.usage_map_wheel(bounds, event.position, delta, window, cx);
        }) {
            log::debug!("the treemap outlived its explorer: {error}");
        }
    });
    let hover = weak.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _window, cx| {
        if phase != DispatchPhase::Bubble {
            return;
        }
        let position = bounds.contains(&event.position).then_some(event.position);
        let pressed = event.pressed_button == Some(MouseButton::Left);
        if let Err(error) = hover.update(cx, |this, cx| {
            this.usage_map_hover(bounds, position, pressed, cx);
        }) {
            log::debug!("the treemap outlived its explorer: {error}");
        }
    });
    let press = weak.clone();
    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble || !bounds.contains(&event.position) {
            return;
        }
        if let Err(error) = press.update(cx, |this, cx| {
            this.usage_map_press(bounds, event, window, cx);
        }) {
            log::debug!("the treemap outlived its explorer: {error}");
        }
    });
}

/// The tooltip of the hovered tile: its name, size, share of the drawn folder,
/// its item count and, when it can go, why. The same facts the chart's tooltip
/// shows.
fn tooltip(
    session: &UsageSession,
    drawn: &[Drawn],
    cx: &mut Context<Explorer>,
) -> Option<gpui::AnyElement> {
    let colors = bolt::colors(cx);
    let hover: TreemapHover = session.hover_tile?;
    let tile = drawn.iter().find(|tile| tile.id == Some(hover.tile))?;
    let total = session.shown_folder().map_or(0, |show| show.bytes);
    let share = if total == 0 {
        0.0
    } else {
        tile.bytes as f64 / total as f64 * 100.0
    };
    let mut card = div()
        .id("explorer-usage-map-tooltip")
        .absolute()
        .left(px(hover.at.0 + 12.0))
        .top(px(hover.at.1 + 12.0))
        .max_w(px(240.0))
        .flex()
        .flex_col()
        .gap(px(2.0))
        .p(px(8.0))
        .bg(colors.raised)
        .border_1()
        .border_color(colors.line)
        .child(
            div()
                .text_color(colors.strong)
                .truncate()
                .child(tile.name.clone()),
        )
        .child(
            div()
                .text_color(colors.muted)
                .child(format!("{} \u{b7} {share:.1}%", format_bytes(tile.bytes))),
        );
    if tile.items > 0 {
        card = card.child(
            div()
                .text_color(colors.muted)
                .child(items_label(tile.items)),
        );
    }
    if let Some(reclaim) = tile.reclaim {
        card = card.child(div().text_color(colors.muted).child(reclaim.label()));
    }
    Some(card.into_any_element())
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::indexing_slicing, clippy::panic)]
mod tests {
    use super::*;

    /// Distance from `point` to the 45 degree line the stripe starts on.
    fn distance(from: (f32, f32), point: (f32, f32)) -> f32 {
        ((point.0 - from.0) - (point.1 - from.1)).abs() / std::f32::consts::SQRT_2
    }

    #[test]
    fn the_hatch_covers_the_whole_tile() {
        let rect = (0.0, 0.0, 240.0, 140.0);
        let stripes = hatch_stripes(rect);
        assert!(!stripes.is_empty(), "a tile gets some stripes");

        for (from, to) in &stripes {
            for end in [from, to] {
                assert!(
                    end.0 >= -0.01 && end.0 <= rect.2 + 0.01,
                    "{end:?} leaves the tile sideways"
                );
                assert!(
                    end.1 >= -0.01 && end.1 <= rect.3 + 0.01,
                    "{end:?} leaves the tile vertically"
                );
            }
        }

        // The family is `HATCH_STEP` apart along the diagonal, so the farthest
        // any point of the tile can be from a stripe is half a step -- and only
        // if the stripes start at the bottom left corner, which is what makes
        // the whole tile hatched instead of one triangle of it.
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
    }

    #[test]
    fn a_tile_without_area_has_no_hatch() {
        assert!(hatch_stripes((0.0, 0.0, 0.0, 10.0)).is_empty());
        assert!(hatch_stripes((0.0, 0.0, 10.0, 0.0)).is_empty());
        assert!(stripe((0.0, 0.0, 10.0, 10.0), -1.0).is_none());
    }
}
