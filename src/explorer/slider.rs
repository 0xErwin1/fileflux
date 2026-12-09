//! A horizontal slider: Bolt has none, so this is the small reusable one the
//! Settings screen's text-size sliders are made of. A 4 px `--line-2` track
//! with a `--tint` fill, a 10×18 `--strong` thumb with the top-left and
//! bottom-right corners cut (the family's chamfer), a ring while it has the
//! keyboard focus, and the usual keys: arrows, PageUp and PageDown, Home and
//! End. The value model ([`SliderSpec`]) is pure and tested without GPUI.

use std::rc::Rc;

use bolt::primitives::Chamfer;
use bolt::tokens::ChromeColors;
use gpui::{
    App, Bounds, DispatchPhase, ElementId, FocusHandle, Hsla, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, RenderOnce,
    Role, SharedString, Styled, Window, canvas, div, fill, point, prelude::*, px, size,
};
use gpui_component::ActiveTheme;

/// The thumb: 10 px wide, 18 px high, 3 px cuts.
const THUMB_WIDTH: f32 = 10.0;
const THUMB_HEIGHT: f32 = 18.0;
const THUMB_CUT: f32 = 3.0;
/// The track's thickness.
const TRACK: f32 = 4.0;
/// The room the focus ring needs around the control.
const RING_GAP: f32 = 3.0;

/// What a slider moves between and by: its range, the step of an arrow key
/// and the step of PageUp and PageDown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SliderSpec {
    pub(crate) min: f32,
    pub(crate) max: f32,
    pub(crate) step: f32,
    pub(crate) page: f32,
}

/// A key a focused slider answers to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SliderKey {
    /// Left or Down: one step down.
    Decrease,
    /// Right or Up: one step up.
    Increase,
    PageDown,
    PageUp,
    Home,
    End,
}

impl SliderKey {
    /// The slider key a keystroke is, when it is one: no modifier held.
    pub(crate) fn of(key: &str, modified: bool) -> Option<Self> {
        if modified {
            return None;
        }
        match key {
            "left" | "down" => Some(Self::Decrease),
            "right" | "up" => Some(Self::Increase),
            "pagedown" => Some(Self::PageDown),
            "pageup" => Some(Self::PageUp),
            "home" => Some(Self::Home),
            "end" => Some(Self::End),
            _ => None,
        }
    }
}

impl SliderSpec {
    /// `value` clamped to the range and snapped to the nearest step from the
    /// minimum. A value that is not a number is the minimum.
    pub(crate) fn snap(&self, value: f32) -> f32 {
        if value.is_nan() || self.step <= 0.0 {
            return self.min;
        }
        let value = value.clamp(self.min, self.max);
        let snapped = self.min + ((value - self.min) / self.step).round() * self.step;
        snapped.clamp(self.min, self.max)
    }

    /// The value after `key`: one step or one page from `value`, or an end
    /// of the range. It always stays on the grid and inside the range.
    pub(crate) fn after_key(&self, value: f32, key: SliderKey) -> f32 {
        let value = self.snap(value);
        match key {
            SliderKey::Decrease => self.snap(value - self.step),
            SliderKey::Increase => self.snap(value + self.step),
            SliderKey::PageDown => self.snap(value - self.page),
            SliderKey::PageUp => self.snap(value + self.page),
            SliderKey::Home => self.min,
            SliderKey::End => self.max,
        }
    }

    /// Where `value` sits in the range, `0.0` to `1.0`.
    pub(crate) fn fraction(&self, value: f32) -> f32 {
        if self.max <= self.min {
            return 0.0;
        }
        ((self.snap(value) - self.min) / (self.max - self.min)).clamp(0.0, 1.0)
    }

    /// The value at `fraction` of the range, snapped to the grid.
    pub(crate) fn value_at_fraction(&self, fraction: f32) -> f32 {
        if fraction.is_nan() {
            return self.min;
        }
        self.snap(self.min + fraction.clamp(0.0, 1.0) * (self.max - self.min))
    }
}

/// The fraction of the range the pointer at `x` stands for on a track that
/// starts at `left` and is `width` wide: the thumb's center travels between
/// half a thumb inside either end, so the ends of the range are reachable by
/// pressing the ends of the track.
pub(crate) fn fraction_at(x: f32, left: f32, width: f32, thumb: f32) -> f32 {
    let travel = width - thumb;
    if travel <= 0.0 || x.is_nan() {
        return 0.0;
    }
    ((x - left - thumb / 2.0) / travel).clamp(0.0, 1.0)
}

/// What a slider does with a new value.
pub(crate) type OnChange = Rc<dyn Fn(f32, &mut Window, &mut App)>;

/// What a slider keeps between frames: its keyboard focus, where its track
/// was last laid out, and whether the pointer is dragging it.
struct SliderState {
    focus: FocusHandle,
    bounds: Bounds<Pixels>,
    dragging: bool,
}

/// One slider: a value in a [`SliderSpec`] range. Pressing the track moves
/// the thumb there and focuses the slider; dragging follows the pointer even
/// outside the track; the keys of [`SliderKey`] work while it is focused.
/// `on_change` receives every new value, already on the grid and in range.
#[derive(IntoElement)]
pub(crate) struct Slider {
    id: SharedString,
    spec: SliderSpec,
    value: f32,
    on_change: OnChange,
}

impl Slider {
    pub(crate) fn new(
        id: impl Into<SharedString>,
        spec: SliderSpec,
        value: f32,
        on_change: OnChange,
    ) -> Self {
        Self {
            id: id.into(),
            spec,
            value,
            on_change,
        }
    }
}

impl RenderOnce for Slider {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, cx| SliderState {
            focus: cx.focus_handle(),
            bounds: Bounds::default(),
            dragging: false,
        });
        let focus = state.read(cx).focus.clone().tab_stop(true);
        let focused = focus.is_focused(window);
        let dragging = state.read(cx).dragging;
        let theme = cx.theme();
        let ring = ChromeColors::tint(theme);
        let colors = bolt::colors(cx);
        let (track, fill_color, thumb_fill) = (colors.line_2, ring, colors.strong);
        let Slider {
            id,
            spec,
            value,
            on_change,
        } = self;
        let fraction = spec.fraction(value);

        // The value the pointer at `x` stands for, on the last laid-out track.
        let value_at = {
            let state = state.clone();
            move |x: Pixels, cx: &App| {
                let bounds = state.read(cx).bounds;
                spec.value_at_fraction(fraction_at(
                    f32::from(x),
                    f32::from(bounds.origin.x),
                    f32::from(bounds.size.width),
                    THUMB_WIDTH,
                ))
            }
        };

        let paint_state = state.clone();
        let paint_change = Rc::clone(&on_change);
        let paint_value = value_at.clone();
        let shape = canvas(
            {
                let state = state.clone();
                move |bounds, _window, cx| {
                    state.update(cx, |state, _| state.bounds = bounds);
                }
            },
            move |bounds, (), window, _cx| {
                paint_track(bounds, fraction, (track, fill_color, thumb_fill), window);
                if !dragging {
                    return;
                }
                // The pointer is followed wherever it goes while the button
                // is down, then the drag ends.
                let (state, change, value_at) = (
                    paint_state.clone(),
                    Rc::clone(&paint_change),
                    paint_value.clone(),
                );
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    if event.pressed_button != Some(MouseButton::Left) {
                        state.update(cx, |state, cx| {
                            state.dragging = false;
                            cx.notify();
                        });
                        return;
                    }
                    change(value_at(event.position.x, cx), window, cx);
                });
                let state = paint_state.clone();
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _window, cx| {
                    if phase == DispatchPhase::Capture {
                        state.update(cx, |state, cx| {
                            state.dragging = false;
                            cx.notify();
                        });
                    }
                });
            },
        )
        .size_full();

        let press_state = state.clone();
        let press_focus = focus.clone();
        let press_change = Rc::clone(&on_change);
        div()
            .id(ElementId::Name(id))
            .role(Role::Slider)
            .track_focus(&focus)
            .flex_none()
            .w_full()
            .h(px(THUMB_HEIGHT + 2.0 * RING_GAP + 2.0))
            .p(px(RING_GAP))
            // The ring is the focus: transparent until the key focus lands.
            .border_1()
            .border_color(if focused {
                ring
            } else {
                gpui::transparent_black()
            })
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                move |event: &MouseDownEvent, window, cx| {
                    press_focus.focus(window, cx);
                    press_state.update(cx, |state, cx| {
                        state.dragging = true;
                        cx.notify();
                    });
                    press_change(value_at(event.position.x, cx), window, cx);
                },
            )
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                let Some(key) =
                    SliderKey::of(&event.keystroke.key, event.keystroke.modifiers.modified())
                else {
                    return;
                };
                cx.stop_propagation();
                on_change(spec.after_key(value, key), window, cx);
            })
            .child(shape)
    }
}

/// Draws the track, its fill up to the thumb and the chamfered thumb.
fn paint_track(
    bounds: Bounds<Pixels>,
    fraction: f32,
    (track, fill_color, thumb_fill): (Hsla, Hsla, Hsla),
    window: &mut Window,
) {
    let (left, width) = (bounds.origin.x, bounds.size.width);
    let middle = bounds.origin.y + bounds.size.height / 2.0;
    let thumb_x = left + (width - px(THUMB_WIDTH)) * fraction;
    let bar = |x: Pixels, length: Pixels| {
        Bounds::new(point(x, middle - px(TRACK / 2.0)), size(length, px(TRACK)))
    };
    window.paint_quad(fill(bar(left, width), track));
    window.paint_quad(fill(
        bar(left, thumb_x - left + px(THUMB_WIDTH / 2.0)),
        fill_color,
    ));
    let thumb = Bounds::new(
        point(thumb_x, middle - px(THUMB_HEIGHT / 2.0)),
        size(px(THUMB_WIDTH), px(THUMB_HEIGHT)),
    );
    Chamfer::new(px(THUMB_CUT))
        .fill(thumb_fill)
        .paint(thumb, thumb_fill, window);
}

#[cfg(test)]
mod tests {
    use super::*;

    const PX: SliderSpec = SliderSpec {
        min: 12.0,
        max: 18.0,
        step: 0.5,
        page: 1.0,
    };
    const PERCENT: SliderSpec = SliderSpec {
        min: 85.0,
        max: 120.0,
        step: 5.0,
        page: 10.0,
    };

    /// An arrow moves one step, a page key one page, and neither leaves the
    /// range.
    #[test]
    fn arrows_and_pages_move_by_their_steps_and_stop_at_the_ends() {
        use SliderKey::*;
        assert_eq!(PX.after_key(14.0, Increase), 14.5);
        assert_eq!(PX.after_key(14.0, Decrease), 13.5);
        assert_eq!(PX.after_key(14.0, PageUp), 15.0);
        assert_eq!(PX.after_key(14.0, PageDown), 13.0);
        assert_eq!(PX.after_key(18.0, Increase), 18.0, "the top stops");
        assert_eq!(PX.after_key(12.0, Decrease), 12.0, "the bottom stops");
        assert_eq!(PX.after_key(17.5, PageUp), 18.0);
        assert_eq!(PX.after_key(12.5, PageDown), 12.0);
        assert_eq!(PERCENT.after_key(100.0, Increase), 105.0);
        assert_eq!(PERCENT.after_key(100.0, PageUp), 110.0);
        assert_eq!(PERCENT.after_key(115.0, PageUp), 120.0);
        assert_eq!(PERCENT.after_key(90.0, PageDown), 85.0);
    }

    /// Home and End jump to the ends whatever the value.
    #[test]
    fn home_and_end_jump_to_the_ends() {
        assert_eq!(PX.after_key(14.0, SliderKey::Home), 12.0);
        assert_eq!(PX.after_key(14.0, SliderKey::End), 18.0);
        assert_eq!(PERCENT.after_key(100.0, SliderKey::End), 120.0);
    }

    /// A value off the grid, outside the range or not a number is brought
    /// onto the grid first, so a key never leaves it.
    #[test]
    fn values_are_clamped_and_snapped() {
        assert_eq!(PX.snap(14.2), 14.0);
        assert_eq!(PX.snap(14.3), 14.5);
        assert_eq!(PX.snap(99.0), 18.0);
        assert_eq!(PX.snap(-3.0), 12.0);
        assert_eq!(PX.snap(f32::NAN), 12.0);
        assert_eq!(PX.after_key(14.2, SliderKey::Increase), 14.5);
        assert_eq!(PERCENT.snap(102.0), 100.0);
    }

    /// The fraction and the value are each other's inverse on the grid.
    #[test]
    fn a_value_and_its_fraction_round_trip() {
        assert_eq!(PX.fraction(12.0), 0.0);
        assert_eq!(PX.fraction(18.0), 1.0);
        assert_eq!(PX.fraction(15.0), 0.5);
        for index in 0..=12 {
            let value = 12.0 + index as f32 * 0.5;
            assert_eq!(PX.value_at_fraction(PX.fraction(value)), value);
        }
        assert_eq!(PX.value_at_fraction(-1.0), 12.0);
        assert_eq!(PX.value_at_fraction(2.0), 18.0);
        assert_eq!(PX.value_at_fraction(f32::NAN), 12.0);
        assert_eq!(
            PERCENT.value_at_fraction(0.5),
            105.0,
            "snapped to the 5 % grid"
        );
    }

    /// The pointer position on the track maps to a value: the thumb's center
    /// reaches either end half a thumb inside the track, and a drag past the
    /// track clamps.
    #[test]
    fn the_pointer_position_maps_to_a_value() {
        // A track from x 100, 210 wide, with a 10 px thumb: centers 105..305.
        let at = |x| PX.value_at_fraction(fraction_at(x, 100.0, 210.0, 10.0));
        assert_eq!(at(105.0), 12.0);
        assert_eq!(at(205.0), 15.0, "the middle");
        assert_eq!(at(305.0), 18.0);
        assert_eq!(at(0.0), 12.0, "dragged past the left end");
        assert_eq!(at(9999.0), 18.0, "dragged past the right end");
        assert_eq!(fraction_at(f32::NAN, 100.0, 210.0, 10.0), 0.0);
        assert_eq!(
            fraction_at(150.0, 100.0, 8.0, 10.0),
            0.0,
            "a track narrower than its thumb"
        );
    }

    /// Only the plain arrow, page and end keys are slider keys; a chord is
    /// left to the window's shortcuts.
    #[test]
    fn only_unmodified_slider_keys_are_recognised() {
        assert_eq!(SliderKey::of("left", false), Some(SliderKey::Decrease));
        assert_eq!(SliderKey::of("down", false), Some(SliderKey::Decrease));
        assert_eq!(SliderKey::of("right", false), Some(SliderKey::Increase));
        assert_eq!(SliderKey::of("up", false), Some(SliderKey::Increase));
        assert_eq!(SliderKey::of("pageup", false), Some(SliderKey::PageUp));
        assert_eq!(SliderKey::of("pagedown", false), Some(SliderKey::PageDown));
        assert_eq!(SliderKey::of("home", false), Some(SliderKey::Home));
        assert_eq!(SliderKey::of("end", false), Some(SliderKey::End));
        assert_eq!(SliderKey::of("right", true), None);
        assert_eq!(SliderKey::of("a", false), None);
        assert_eq!(SliderKey::of("tab", false), None);
    }
}
