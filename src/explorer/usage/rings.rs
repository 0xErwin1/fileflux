//! The Rings chart of the disk usage view: a sunburst where the rings are
//! depth and the angle of a slice is its share of its parent. It is the chart
//! the view had before the treemap, kept as the "Rings" segment of the chart
//! toggle; the ranked list beside it is [`super::usage_view`]'s.
//!
//! The geometry is [`fileflux::core::usage_chart`]'s. The chart follows the
//! design of zex's disk usage view (Apache-2.0,
//! https://github.com/ejalxndr/zex): rings by depth, hover tooltip, click to
//! drill down, click in the centre to go up. The code is Fileflux's own.

use std::f32::consts::PI;
use std::sync::Arc;

use fileflux::core::places::format_bytes;
use fileflux::core::usage::{Item, UsageTree};
use fileflux::core::usage_chart::{self, Segment, Target};
use gpui::{
    Bounds, Context, DispatchPhase, Div, Hsla, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, ParentElement, Path, PathBuilder, Pixels, Point, ScrollWheelEvent, Stateful,
    Styled, WeakEntity, Window, canvas, div, point, prelude::*, px,
};

use super::list::{ShownKind, ShownRow, item_path};
use super::session::{ChartHover, UsageSession};
use super::tip::floating_card;
use crate::explorer::scale;
use crate::explorer::usage_view::{CHART_COLUMN, CHART_PADDING, CHART_SIZE};
use crate::explorer::view::Explorer;

/// The chart's own slice of the palette: [`usage_chart`] declares its hue,
/// saturation and lightness ladders as plain numbers, so they become a colour
/// here.
fn hsla((h, s, l): (f32, f32, f32)) -> Hsla {
    Hsla { h, s, l, a: 1.0 }
}

fn lighter(color: Hsla) -> Hsla {
    Hsla {
        l: (color.l + 0.15).min(0.92),
        ..color
    }
}

/// The three largest slices, spelled out under the chart: the colour alone
/// says nothing without a name and a number.
fn legend(session: &UsageSession, cx: &mut Context<Explorer>) -> gpui::AnyElement {
    let colors = bolt::colors(cx);
    let rows: Vec<ShownRow> = session
        .rows()
        .into_iter()
        .filter(|row| row.depth == 0 && !matches!(row.kind, ShownKind::Excluded(_)))
        .take(3)
        .collect();
    if rows.is_empty() {
        return div().into_any_element();
    }
    let mono = bolt::fonts::editor_family(cx);
    let mut list = div()
        .id("explorer-usage-legend")
        .flex_none()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .text_size(px(scale::caption(cx)));
    for (index, row) in rows.iter().enumerate() {
        // The chart's branch of a top-level row is its position among them.
        let swatch = hsla(usage_chart::fill(row.kind == ShownKind::Other, index, 1));
        list = list.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(div().flex_none().w(px(8.0)).h(px(8.0)).bg(swatch))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(colors.foreground)
                        .child(row.name.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .font_family(mono.clone())
                        .text_color(colors.strong)
                        .child(format_bytes(row.bytes)),
                ),
        );
    }
    list.into_any_element()
}

// --- the chart ---------------------------------------------------------------

pub(crate) fn chart_panel(
    this: &Explorer,
    session: &UsageSession,
    weak: &WeakEntity<Explorer>,
    cx: &mut Context<Explorer>,
) -> Stateful<Div> {
    let colors = bolt::colors(cx);
    let panel = div()
        .id("explorer-usage-chart-panel")
        .flex_none()
        .w(px(CHART_COLUMN))
        .min_h_0()
        .p(px(CHART_PADDING))
        .border_r_1()
        .border_color(colors.line)
        .flex()
        .flex_col()
        .items_center()
        .justify_between()
        .gap(px(12.0));
    let Some(tree) = session.tree() else {
        // While the analysis runs there is no tree yet, but the per-child
        // totals measured so far are enough for one ring: the chart grows
        // with the measurement instead of waiting for it.
        let rows = session.rows();
        let shares: Vec<f32> = rows.iter().map(|row| row.share).collect();
        let segments = usage_chart::layout_rows(&shares);
        if segments.is_empty() {
            return panel.child(
                div()
                    .id("explorer-usage-chart-wait")
                    .h(px(CHART_SIZE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(colors.muted)
                    .child(if session.is_walking() {
                        "Measuring\u{2026}"
                    } else if session.is_asking() {
                        "Not measured"
                    } else {
                        "No chart"
                    }),
            );
        }
        let measured = rows
            .iter()
            .fold(0_u64, |sum, row| sum.saturating_add(row.bytes));
        let canvas = canvas(
            move |bounds, _window, _cx| bounds,
            move |bounds, _prepaint, window, _cx| {
                paint(bounds, &segments, Marks::default(), window);
            },
        )
        .size_full();
        return panel
            .child(div().flex_1())
            .child(
                div()
                    .id("explorer-usage-chart")
                    .relative()
                    .w(px(CHART_SIZE))
                    .h(px(CHART_SIZE))
                    .child(canvas)
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(scale::scaled(cx, 15.0)))
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(colors.strong)
                                    .child(format_bytes(measured)),
                            )
                            .child(
                                div()
                                    .font_family(bolt::fonts::editor_family(cx))
                                    .text_size(px(scale::mono(cx)))
                                    .text_color(colors.muted)
                                    .child("measuring"),
                            ),
                    ),
            )
            .child(div().flex_1())
            .child(legend(session, cx));
    };
    if session.segments.is_empty() {
        return panel.child(
            div()
                .id("explorer-usage-chart-empty")
                .h(px(CHART_SIZE))
                .flex()
                .items_center()
                .justify_center()
                .text_color(colors.muted)
                .child("Nothing to chart: no space is used here"),
        );
    }
    let segments = Arc::clone(&session.segments);
    let hovered = session.hover.map(|hover| hover.segment);
    let marks = Marks {
        hovered,
        selected: session.selected_segment(),
        cursor: session.cursor,
    };
    let weak_for_events = weak.clone();
    let canvas = canvas(
        move |bounds, _window, _cx| bounds,
        move |bounds, _prepaint, window, _cx| {
            paint(bounds, &segments, marks, window);
            let wheel = weak_for_events.clone();
            window.on_mouse_event(move |event: &ScrollWheelEvent, phase, _window, cx| {
                // Wheel up shows more rings, wheel down fewer.
                let lines = f32::from(event.delta.pixel_delta(px(16.0)).y);
                if phase == DispatchPhase::Bubble
                    && bounds.contains(&event.position)
                    && lines != 0.0
                    && let Err(error) = wheel.update(cx, |this, cx| {
                        this.usage_zoom(if lines > 0.0 { 1 } else { -1 }, cx);
                    })
                {
                    log::debug!("the chart outlived its explorer: {error}");
                }
            });
            let hover = weak_for_events.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _window, cx| {
                if phase == DispatchPhase::Bubble
                    && let Err(error) = hover.update(cx, |this, cx| {
                        this.usage_chart_hover(bounds, event.position, cx);
                    })
                {
                    log::debug!("the chart outlived its explorer: {error}");
                }
            });
            let press = weak_for_events.clone();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble
                    && bounds.contains(&event.position)
                    && let Err(error) = press.update(cx, |this, cx| {
                        this.usage_chart_press(bounds, event, window, cx);
                    })
                {
                    log::debug!("the chart outlived its explorer: {error}");
                }
            });
        },
    )
    .size_full();
    let root = tree.find(&session.shown).unwrap_or(UsageTree::ROOT);
    let centre_name = session
        .shown
        .file_name()
        .map_or_else(
            || session.shown.to_string_lossy(),
            |name| name.to_string_lossy(),
        )
        .into_owned();
    let tooltip = session
        .hover
        .filter(|_| !this.usage_pointer_blocked())
        .and_then(|hover| chart_tooltip(tree, session, hover, cx));
    panel
        .child(div().flex_1())
        .child(
            div()
                .id("explorer-usage-chart")
                .relative()
                .w(px(CHART_SIZE))
                .h(px(CHART_SIZE))
                .child(canvas)
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(2.0))
                        .child(
                            div()
                                .max_w(px(120.0))
                                .truncate()
                                .text_size(px(scale::scaled(cx, 15.0)))
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(colors.strong)
                                .child(centre_name),
                        )
                        .child(
                            div()
                                .font_family(bolt::fonts::editor_family(cx))
                                .text_size(px(scale::mono(cx)))
                                .text_color(colors.muted)
                                .child(format_bytes(tree.total(root))),
                        ),
                )
                .children(tooltip),
        )
        .child(div().flex_1())
        .child(legend(session, cx))
}

fn segment_color(segment: &Segment, highlighted: bool) -> Hsla {
    let color = hsla(segment.fill());
    if highlighted { lighter(color) } else { color }
}

fn chart_geometry(bounds: Bounds<Pixels>) -> (Point<Pixels>, f32) {
    let radius = f32::from(bounds.size.width).min(f32::from(bounds.size.height)) / 2.0 * 0.95;
    (bounds.center(), radius)
}

/// Which slices are drawn apart from the rest.
#[derive(Clone, Copy, Default)]
struct Marks {
    hovered: Option<usize>,
    selected: Option<usize>,
    /// The slice the keyboard is on: outlined, so focus is visible.
    cursor: Option<usize>,
}

/// The width of the keyboard cursor's outline.
const CURSOR_OUTLINE: f32 = 2.5;

fn paint(bounds: Bounds<Pixels>, segments: &[Segment], marks: Marks, window: &mut Window) {
    let (center, max_radius) = chart_geometry(bounds);
    for (index, segment) in segments.iter().enumerate() {
        let lit = Some(index) == marks.hovered || Some(index) == marks.selected;
        let color = segment_color(segment, lit);
        if let Some(path) = segment_path(center, max_radius, segment, PathBuilder::fill()) {
            window.paint_path(path, color);
        }
    }
    if let Some(segment) = marks.cursor.and_then(|index| segments.get(index)) {
        let outline = PathBuilder::stroke(px(CURSOR_OUTLINE));
        if let Some(path) = segment_path(center, max_radius, segment, outline) {
            window.paint_path(path, hsla((0.0, 0.0, 0.96)));
        }
    }
}

fn on_circle(center: Point<Pixels>, radius: f32, angle: f32) -> Point<Pixels> {
    point(
        center.x + px(radius * angle.sin()),
        center.y - px(radius * angle.cos()),
    )
}

fn segment_path(
    center: Point<Pixels>,
    max_radius: f32,
    segment: &Segment,
    mut builder: PathBuilder,
) -> Option<Path<Pixels>> {
    let inner = segment.inner * max_radius;
    let outer = segment.outer * max_radius;
    // A full circle is one arc that cannot say where it ends: stop a hair
    // short of the start.
    let end = segment.end.min(segment.start + 2.0 * PI - 1e-3);
    let large = end - segment.start > PI;
    builder.move_to(on_circle(center, inner, segment.start));
    builder.line_to(on_circle(center, outer, segment.start));
    builder.arc_to(
        point(px(outer), px(outer)),
        px(0.0),
        large,
        true,
        on_circle(center, outer, end),
    );
    builder.line_to(on_circle(center, inner, end));
    builder.arc_to(
        point(px(inner), px(inner)),
        px(0.0),
        large,
        false,
        on_circle(center, inner, segment.start),
    );
    builder.close();
    builder.build().ok()
}

fn chart_tooltip(
    tree: &UsageTree,
    session: &UsageSession,
    hover: ChartHover,
    cx: &mut Context<Explorer>,
) -> Option<gpui::AnyElement> {
    let colors = bolt::colors(cx);
    let segment = session.segments.get(hover.segment)?;
    let (name, bytes, items) = match segment.target {
        Target::Item(item) => {
            let row = tree.row(item, segment.bytes(tree), segment.parent_bytes);
            (
                row.name.to_string_lossy().into_owned(),
                row.bytes,
                row.items,
            )
        }
        Target::Other { bytes, count, .. } => ("Other".to_owned(), bytes, count),
        // Only the chart drawn while measuring carries row segments, and it
        // has no tooltip.
        Target::Row(_) => return None,
    };
    let share = bytes as f64 / segment.parent_bytes.max(1) as f64 * 100.0;
    Some(
        floating_card(
            hover.at,
            div()
                .id("explorer-usage-tooltip")
                .max_w(px(240.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .p(px(8.0))
                .bg(colors.raised)
                .border_1()
                .border_color(colors.line)
                .child(div().text_color(colors.strong).truncate().child(name))
                .child(
                    div()
                        .text_color(colors.muted)
                        .child(format!("{} \u{b7} {share:.1}%", format_bytes(bytes))),
                )
                .when(items > 0, |tip| {
                    tip.child(
                        div()
                            .text_color(colors.muted)
                            .child(format!("{items} items")),
                    )
                }),
        )
        .into_any_element(),
    )
}

impl Explorer {
    /// The pointer moved over (or off) the chart.
    pub(crate) fn usage_chart_hover(
        &mut self,
        bounds: Bounds<Pixels>,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.tab_mut().usage.as_mut() else {
            return;
        };
        let found =
            chart_hit(bounds, position, &session.segments).and_then(|hit| hit.segment_index);
        let next = found.map(|segment| ChartHover {
            segment,
            at: point(position.x - bounds.origin.x, position.y - bounds.origin.y),
        });
        match (&session.hover, &next) {
            (None, None) => {}
            (Some(old), Some(new)) if old.segment == new.segment && old.at == new.at => {}
            _ => {
                session.hover = next;
                cx.notify();
            }
        }
    }

    /// A press on the chart: a left press drills into a folder slice, selects
    /// a file slice, goes up from the centre; a right press opens the menu
    /// of the slice's item.
    pub(crate) fn usage_chart_press(
        &mut self,
        bounds: Bounds<Pixels>,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.tab().usage.as_ref() else {
            return;
        };
        let Some(tree) = session.tree() else {
            return;
        };
        let Some(hit) = chart_hit(bounds, event.position, &session.segments) else {
            return;
        };
        let up = session.up_target();
        let target = hit
            .segment_index
            .and_then(|index| session.segments.get(index))
            .map(|segment| segment.target);
        let item = match target {
            Some(Target::Item(item)) => Some((item_path(tree, item), item)),
            _ => None,
        };
        let is_other = matches!(target, Some(Target::Other { .. }));
        self.entries_focus().focus(window, cx);
        match event.button {
            MouseButton::Left if hit.center => {
                if let Some(parent) = up {
                    self.usage_drill(parent, window, cx);
                }
            }
            MouseButton::Left => {
                if let Some((path, Item::Folder(_))) = item {
                    self.usage_click(path.clone(), 1, window, cx);
                    self.usage_activate(&path, window, cx);
                } else if let Some((path, _)) = item {
                    self.usage_click(path, event.click_count, window, cx);
                } else if is_other && let Some(index) = hit.segment_index {
                    // The "Other" slice is selected: its items are marked in
                    // the list. A double click goes into its folder.
                    self.usage_select_segment(index, window, cx);
                    if event.click_count >= 2
                        && let Some(dir) = self.usage().and_then(UsageSession::other_activation)
                    {
                        self.usage_drill(dir, window, cx);
                    }
                }
            }
            MouseButton::Right => {
                if let Some((path, _)) = item {
                    self.open_usage_menu(event.position, &path, window, cx);
                }
            }
            _ => {}
        }
    }
}

/// What a point of the chart is over.
struct ChartHit {
    /// The empty centre.
    center: bool,
    /// Index of the slice under the point, if one.
    segment_index: Option<usize>,
}

fn chart_hit(
    bounds: Bounds<Pixels>,
    position: Point<Pixels>,
    segments: &[Segment],
) -> Option<ChartHit> {
    let (center, max_radius) = chart_geometry(bounds);
    let offset = (
        f32::from(position.x - center.x),
        f32::from(position.y - center.y),
    );
    let (angle, radius) = usage_chart::polar(offset, max_radius);
    if usage_chart::in_center(radius) {
        return Some(ChartHit {
            center: true,
            segment_index: None,
        });
    }
    let found = usage_chart::hit_test(segments, angle, radius)?;
    Some(ChartHit {
        center: false,
        segment_index: segments
            .iter()
            .position(|segment| std::ptr::eq(segment, found)),
    })
}
