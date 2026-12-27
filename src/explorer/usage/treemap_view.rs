//! The treemap column the Usage page draws: the header, the map and the
//! legend, and the pointer's way into the map.
//!
//! The map itself is [`treemap_paint`](super::treemap_paint)'s: flat quads
//! coloured by kind, hatched where space can be had back, labelled where a
//! label fits, from a layout computed once per folder and size
//! ([`fileflux::core::treemap`]). This module hands that painter its frame and
//! turns the pointer into the session's vocabulary: the wheel and the
//! trackpad pan a zoomed or overflowing map like a map (Shift for sideways), Ctrl+wheel and
//! the pinch zoom toward the pointer, a drag pans, a press selects, and the
//! hover washes the deepest tile under the pointer.
//!
//! Every colour is a Bolt token or the documented kind ladder of
//! `design/system.md` ("App patterns > Treemap").

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use bolt::controls::Button;
use bolt::primitives::Progress;
use bolt::tokens::ChromeColors;
use fileflux::core::classify::{Kind, Reclaim};
use fileflux::core::places::format_bytes;
use fileflux::core::treemap::{Rect, Size, Transition, View};
use gpui::{
    App, Bounds, Context, DispatchPhase, Div, Hsla, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, ParentElement, PathBuilder, PinchEvent, Pixels, ScrollDelta,
    ScrollWheelEvent, Stateful, Styled, WeakEntity, Window, canvas, div, point, px,
};
use gpui_component::ActiveTheme;

use super::session::UsageSession;
use super::tip::{FullText as _, floating_card};
use super::treemap::{TreemapHover, Under};
use super::treemap_paint::{self, Marks, Mosaic, Palette, hatch_stripes};
use crate::explorer::scale;
use crate::explorer::view::Explorer;

/// The padding of the treemap column, the gap between its rows, and the
/// heights of its header and legend.
const MAP_PADDING: f32 = 14.0;
const MAP_GAP: f32 = 12.0;
const MAP_HEADER_HEIGHT: f32 = 24.0;
const LEGEND_HEIGHT: f32 = 18.0;
/// How far one line of a wheel notch pans the map, in pixels.
const SCROLL_LINE: f32 = 40.0;
/// The pixels of a smooth (trackpad) scroll that count as one zoom notch.
const SCROLL_NOTCH: f32 = 40.0;
/// How long one region change takes. The app has no reduced-motion setting, so
/// the animation is kept short enough to read as a transition, not a move.
pub(crate) const ANIMATION: Duration = Duration::from_millis(140);
/// The hatch of the legend's swatch: the tile's, at 8 px.
const HATCH_ALPHA: f32 = 0.10;
/// The swatches the legend names, in the design's order: the ladder's hues,
/// then "no kind". Build output and caches share one hue, so they share one
/// swatch, "Cache & build".
const LEGEND: [(Kind, &str); 6] = [
    (Kind::Code, "Code"),
    (Kind::Cache, "Cache & build"),
    (Kind::Toolchain, "Toolchains"),
    (Kind::Git, "Git"),
    (Kind::Media, "Media"),
    (Kind::Other, "Other"),
];

/// The height of the scroll thumb of an overflowing map.
const THUMB_HEIGHT: f32 = 4.0;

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

    /// Leaving a folder: the folder shrinks back into its place in the parent,
    /// `child` in layout pixels and `at` on screen.
    pub(crate) fn ascend(child: Rect, at: Rect, size: Size) -> Self {
        let whole = Rect::new(0.0, 0.0, size.w, size.h);
        Self {
            base: child,
            transition: Transition::new(whole, at),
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

/// The scroll thumb along the bottom of a map whose content is wider than it,
/// in map pixels; `None` on a map that does not overflow.
pub(crate) fn scroll_thumb(view: &View, viewport: Size, content: Size) -> Option<Rect> {
    if content.w <= viewport.w {
        return None;
    }
    let share = viewport.w / content.w;
    Some(Rect::new(
        view.origin_x * share,
        viewport.h - THUMB_HEIGHT,
        viewport.w / view.scale.max(View::MIN_SCALE) * share,
        THUMB_HEIGHT,
    ))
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

/// The map to paint for `size`: the finished layout when it is the one for
/// the folder and size drawn, the walk's one-level map while it runs.
fn mosaic_of(session: &UsageSession, size: Size) -> Option<Rc<Mosaic>> {
    if session.tree().is_some() {
        return session
            .treemap
            .as_ref()
            .filter(|cache| cache.stamp.size == size && cache.stamp.shown == session.shown)
            .map(|cache| Rc::clone(&cache.mosaic));
    }
    session
        .partial_map
        .as_ref()
        .filter(|map| map.stamp.size == size && map.stamp.shown == session.shown)
        .map(|map| Rc::clone(&map.mosaic))
}

/// The treemap column: the header row, the map and the legend.
pub(crate) fn render(
    session: &UsageSession,
    weak: &WeakEntity<Explorer>,
    cx: &mut Context<Explorer>,
) -> Stateful<Div> {
    let size = session.map_size();
    let palette = Palette::new(cx, ChromeColors::tint(cx.theme()));
    let view = session
        .anim
        .and_then(|anim| anim.view(Instant::now()))
        .unwrap_or(session.view);
    let mosaic = mosaic_of(session, size);
    let marks = Marks {
        hovered: session.hover_tile.and_then(|hover| hover.tile()),
        hovered_others: session.hover_tile.and_then(|hover| match hover.under {
            Under::Others { index, .. } => Some(index),
            Under::Tile(_) => None,
        }),
        selected: session.selected_tile(),
        cursor: session.selected_tile(),
    };
    let thumb = mosaic
        .as_ref()
        .and_then(|_| scroll_thumb(&view, size, session.map_content(size)));
    let thumb_colour = bolt::colors(cx).muted;
    let measure = weak.clone();
    let events = weak.clone();
    let pinch = weak.clone();
    // Where the map was last placed, for the pinch, which reports the window's
    // coordinates.
    let placed = Rc::new(Cell::new(Bounds::<Pixels>::default()));
    let at = Rc::clone(&placed);
    let mut body = div()
        .id("explorer-usage-map")
        .relative()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .overflow_hidden()
        .on_pinch(move |event: &PinchEvent, window, cx| {
            let bounds = placed.get();
            if let Err(error) = pinch.update(cx, |this, cx| {
                this.usage_map_pinch(bounds, event, window, cx);
            }) {
                log::debug!("the treemap outlived its explorer: {error}");
            }
        })
        .child(
            canvas(
                move |bounds, window, cx| {
                    at.set(bounds);
                    // The measured size is what the layout is computed in: laying the map
                    // out mid-layout would leave this frame drawing the cache
                    // from before it.
                    let measured =
                        Size::new(f32::from(bounds.size.width), f32::from(bounds.size.height));
                    if let Err(error) = measure.update(cx, |this, cx| {
                        let resized = this.usage_map_size(measured, cx);
                        if this.usage_drop_blocked_hover() || resized {
                            window.request_animation_frame();
                        }
                    }) {
                        log::debug!("the treemap outlived its explorer: {error}");
                    }
                    bounds
                },
                move |bounds, _state, window, cx| {
                    match &mosaic {
                        Some(mosaic) => {
                            treemap_paint::paint(mosaic, bounds, view, palette, marks, window, cx);
                        }
                        None => window.paint_quad(gpui::fill(bounds, palette.background())),
                    }
                    if let Some(thumb) = thumb {
                        let origin = bounds.origin + point(px(thumb.x), px(thumb.y));
                        let extent = gpui::size(px(thumb.w), px(thumb.h));
                        window.paint_quad(gpui::fill(Bounds::new(origin, extent), thumb_colour));
                    }
                    listen(&events, bounds, window);
                },
            )
            .size_full(),
        );
    if let Some(tooltip) = tooltip(session, cx) {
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
                    .text_size(px(scale::mono(cx)))
                    .text_color(colors.muted)
                    .child(label),
            )
            .into_any_element(),
    )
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
                .full_text("explorer-usage-map-header-name", name.clone())
                .flex_none()
                .max_w(px(220.0))
                .truncate()
                .text_size(px(scale::header(cx)))
                .font_weight(gpui::FontWeight::EXTRA_BOLD)
                .text_color(colors.muted)
                .child(name.to_uppercase()),
        )
        .child(
            div()
                .full_text("explorer-usage-map-header-meta", meta.clone())
                .flex_1()
                .min_w_0()
                .truncate()
                .font_family(bolt::fonts::editor_family(cx))
                .text_size(px(scale::mono(cx)))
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
    let neutral = kind_fill(Kind::Other, 1, cx);
    let hatch_colour = colors.strong.opacity(HATCH_ALPHA);
    let mut row = div()
        .id("explorer-usage-map-legend")
        .flex_none()
        .h(px(LEGEND_HEIGHT))
        .flex()
        .items_center()
        .gap(px(16.0))
        .text_size(px(scale::caption(cx)))
        .text_color(colors.muted);
    for (kind, label) in LEGEND {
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
                        .bg(kind_fill(kind, 1, cx)),
                )
                .child(label),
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
    treemap_paint::kind_fill(kind, depth, cx, ChromeColors::tint(cx.theme()))
}

/// Registers the pointer handlers of one map: the wheel (pan, or zoom with
/// Ctrl), the hover, the drag that pans and the press.
fn listen(weak: &WeakEntity<Explorer>, bounds: Bounds<Pixels>, window: &mut Window) {
    let wheel = weak.clone();
    window.on_mouse_event(move |event: &ScrollWheelEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble || !bounds.contains(&event.position) {
            return;
        }
        let (dx, dy, smooth) = match event.delta {
            ScrollDelta::Pixels(pixels) => (f32::from(pixels.x), f32::from(pixels.y), true),
            ScrollDelta::Lines(lines) => (lines.x * SCROLL_LINE, lines.y * SCROLL_LINE, false),
        };
        if dx == 0.0 && dy == 0.0 {
            return;
        }
        if event.modifiers.control {
            // One notch of a wheel, a fraction of one for a smooth scroll.
            let steps = if smooth {
                (dy / SCROLL_NOTCH).clamp(-1.0, 1.0)
            } else {
                if dy == 0.0 { 0.0 } else { dy.signum() }
            };
            if let Err(error) = wheel.update(cx, |this, cx| {
                if this.usage_pointer_blocked() {
                    return;
                }
                this.usage_map_zoom(bounds, event.position, steps, window, cx);
            }) {
                log::debug!("the treemap outlived its explorer: {error}");
            }
            return;
        }
        // Shift turns a vertical wheel into a sideways one.
        let (dx, dy) = if event.modifiers.shift && dx == 0.0 {
            (dy, 0.0)
        } else {
            (dx, dy)
        };
        if let Err(error) = wheel.update(cx, |this, cx| {
            if this.usage_pointer_blocked() {
                return;
            }
            this.usage_map_scroll(dx, dy, cx);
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
            // Behind a dialog the pointer is over the dialog, not the map.
            let position = position.filter(|_| !this.usage_pointer_blocked());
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
            if this.usage_pointer_blocked() {
                return;
            }
            this.usage_map_press(bounds, event, window, cx);
        }) {
            log::debug!("the treemap outlived its explorer: {error}");
        }
    });
}

/// The hover card of what is under the pointer: its name, size, share of the
/// drawn folder, its item count and, when it can go, why. An `Others` tile
/// says what it folds: how many entries, and their bytes. The name is set
/// whole (it wraps), because the card is gone the moment the pointer moves
/// onto it, so there is nothing to hover for a tooltip.
fn tooltip(session: &UsageSession, cx: &mut Context<Explorer>) -> Option<gpui::AnyElement> {
    let colors = bolt::colors(cx);
    let hover: TreemapHover = session.hover_tile?;
    let finished = session
        .treemap
        .as_ref()
        .filter(|_| session.tree().is_some());
    let (name, bytes, items, reclaim): (String, u64, u64, Option<Reclaim>) = match hover.under {
        Under::Others { count, bytes, .. } => ("Others".to_owned(), bytes, count as u64, None),
        Under::Tile(id) => match finished {
            Some(cache) => (
                cache.graph.name(id),
                cache.graph.size(id),
                cache.graph.items(id),
                cache.graph.reclaim(id),
            ),
            None => {
                let (name, bytes, _) = session.partial_map.as_ref()?.card(id)?;
                (name, bytes, 0, None)
            }
        },
    };
    let others = matches!(hover.under, Under::Others { .. });
    let total = session.shown_folder().map_or_else(
        || session.summary().map_or(0, |counted| counted.bytes),
        |show| show.bytes,
    );
    let share = if total == 0 {
        0.0
    } else {
        bytes as f64 / total as f64 * 100.0
    };
    let mut card = div()
        .id("explorer-usage-map-tooltip")
        .max_w(px(240.0))
        .flex()
        .flex_col()
        .gap(px(2.0))
        .p(px(8.0))
        .bg(colors.raised)
        .border_1()
        .border_color(colors.line)
        .child(div().text_color(colors.strong).child(name))
        .child(
            div()
                .text_color(colors.muted)
                .child(format!("{} \u{b7} {share:.1}%", format_bytes(bytes))),
        );
    if items > 0 {
        let line = if others {
            format!("{items} smaller items folded")
        } else {
            items_label(items)
        };
        card = card.child(div().text_color(colors.muted).child(line));
    }
    if let Some(reclaim) = reclaim {
        card = card.child(div().text_color(colors.muted).child(reclaim.label()));
    }
    let at = point(px(hover.at.0), px(hover.at.1));
    Some(floating_card(at, card).into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scroll_thumb_shows_where_an_overflowing_map_is() {
        let map = Size::new(800.0, 600.0);
        assert_eq!(scroll_thumb(&View::IDENTITY, map, map), None);

        let content = Size::new(1600.0, 600.0);
        assert_eq!(
            scroll_thumb(&View::IDENTITY, map, content),
            Some(Rect::new(0.0, 596.0, 400.0, 4.0))
        );
        let end = View::IDENTITY.panned_by(-10_000.0, 0.0, map, content);
        assert_eq!(
            scroll_thumb(&end, map, content),
            Some(Rect::new(400.0, 596.0, 400.0, 4.0))
        );
        // Zoomed, less of the content is in view.
        let zoomed = View::IDENTITY.at_scale((0.0, 0.0), 2.0);
        assert_eq!(
            scroll_thumb(&zoomed, map, content),
            Some(Rect::new(0.0, 596.0, 200.0, 4.0))
        );
    }
}
