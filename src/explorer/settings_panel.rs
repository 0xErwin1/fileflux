//! The Settings screen: a docked, non-modal panel at the right edge of the
//! window with a one-icon section rail (design/settings artboard 01). It has
//! one real section, Appearance, whose sliders edit the app-wide
//! [`TypeScale`] live; each change reaches the whole window at once and is
//! saved by the debounced preferences save. There is no Cancel: Close and
//! Esc keep the changes, and the resets undo them.
//!
//! The panel is fixed-size chrome: its own text uses literal sizes and never
//! follows the scale being edited, so nothing moves under the pointer while a
//! slider is dragged.

use std::rc::Rc;

use bolt::controls::Button;
use bolt::primitives::{Chamfer, Icon, Kbd};
use bolt::tokens::ChromeColors;
use fileflux::core::type_scale::{ScaleRole, TypeScale};
use gpui::{
    AnyElement, App, Context, Div, FontWeight, IntoElement, ParentElement, SharedString, Styled,
    deferred, div, prelude::*, px,
};
use gpui_component::ActiveTheme;

use super::icon;
use super::scale;
use super::slider::{OnChange, Slider, SliderSpec};
use super::view::Explorer;

/// The panel's width.
pub(crate) const WIDTH: f32 = 430.0;
/// The rail of section icons.
const RAIL: f32 = 48.0;

/// What a role's slider is called, what it sizes and the unit it shows.
fn caption_of(role: ScaleRole) -> (&'static str, &'static str) {
    match role {
        ScaleRole::Global => ("Global scale", "Multiplies every size below"),
        ScaleRole::Row => ("Rows", "File names, sidebar items"),
        ScaleRole::Header => ("Section headers", "Sidebar headers, column titles"),
        ScaleRole::Caption => ("Secondary text", "Protocol, captions, hints"),
        ScaleRole::Mono => ("Data / mono", "Sizes, dates, percentages"),
    }
}

/// A value as the panel shows it: `105 %` or `14 px` / `12.5 px`.
pub(crate) fn value_label(role: ScaleRole, value: f32) -> String {
    match role {
        ScaleRole::Global => format!("{value:.0} %"),
        _ => format!("{} px", trimmed(value)),
    }
}

/// `value` with a trailing `.0` dropped: `14`, `12.5`.
fn trimmed(value: f32) -> String {
    let text = format!("{value:.1}");
    text.strip_suffix(".0").map_or(text.clone(), str::to_owned)
}

/// The "Default 14 · Bolt 13" line under a slider (just the default for the
/// global multiplier, which Bolt does not have).
pub(crate) fn defaults_label(role: ScaleRole) -> String {
    match role {
        ScaleRole::Global => format!("Default {}", value_label(role, role.default_value())),
        _ => format!(
            "Default {} \u{b7} Bolt {}",
            trimmed(role.default_value()),
            trimmed(role.bolt_value())
        ),
    }
}

/// What the "effective" column shows when the global multiplier is not 100 %:
/// the size actually drawn, e.g. `\u{2192} 15.4 px`. Nothing at 100 %, and
/// nothing for the multiplier itself.
pub(crate) fn effective_label(scale: &TypeScale, role: ScaleRole) -> Option<String> {
    if role == ScaleRole::Global || scale.global_percent == 100 {
        return None;
    }
    let drawn = match role {
        ScaleRole::Row => scale.row_px(),
        ScaleRole::Header => scale.header_px(),
        ScaleRole::Caption => scale.caption_px(),
        _ => scale.mono_px(),
    };
    Some(format!("\u{2192} {} px", trimmed(drawn)))
}

/// The "13 / 11 / 12 / 12" summary beside "Use Bolt's original sizes".
pub(crate) fn bolt_summary() -> String {
    let bolt = TypeScale::BOLT;
    format!(
        "{} / {} / {} / {}",
        trimmed(bolt.row),
        trimmed(bolt.header),
        trimmed(bolt.caption),
        trimmed(bolt.mono)
    )
}

impl Explorer {
    /// Opens the Settings panel, or closes it when it is open (Ctrl+, and the
    /// gear button).
    pub(crate) fn toggle_settings(&mut self, cx: &mut Context<Self>) {
        self.settings_open = !self.settings_open;
        cx.notify();
    }

    /// Closes the panel; `true` when it was open. The changes stay.
    pub(crate) fn close_settings(&mut self, cx: &mut Context<Self>) -> bool {
        let was_open = std::mem::take(&mut self.settings_open);
        if was_open {
            cx.notify();
        }
        was_open
    }

    /// Makes `scale` the window's type scale: every view reads it from the
    /// next frame on, and the preferences save picks it up like any other
    /// preference. Unchanged scales do nothing.
    pub(crate) fn set_type_scale(&mut self, scale: TypeScale, cx: &mut Context<Self>) {
        let scale = scale.sanitized();
        if scale == self.type_scale {
            return;
        }
        self.type_scale = scale;
        scale::set(cx, scale);
        cx.notify();
    }
}

/// The panel, drawn above everything and not covering the rest of the
/// window; `None` while it is closed.
pub(crate) fn render(this: &Explorer, cx: &mut Context<Explorer>) -> Option<AnyElement> {
    if !this.settings_open {
        return None;
    }
    let colors = bolt::colors(cx);
    let tint = ChromeColors::tint(cx.theme());
    let panel = div()
        .id("explorer-settings")
        .absolute()
        .right(px(16.0))
        .top(px(64.0))
        .bottom(px(54.0))
        .w(px(WIDTH))
        .flex()
        .flex_row()
        // The panel owns the pointer over it; the rest of the window stays
        // live, so the changes can be watched.
        .occlude()
        .font_family(bolt::fonts::ui_family(cx))
        .text_size(px(13.0))
        .text_color(colors.foreground)
        .child(
            Chamfer::new(px(12.0))
                .fill(colors.panel)
                .border(colors.line_2),
        )
        .child(rail(tint, cx))
        .child(main_column(this, cx));
    Some(deferred(panel).with_priority(2).into_any_element())
}

/// The one-icon section rail: Appearance, current (a wash and a 2 px tint
/// edge).
fn rail(tint: gpui::Hsla, cx: &App) -> Div {
    let colors = bolt::colors(cx);
    div()
        .relative()
        .flex_none()
        .w(px(RAIL))
        .flex()
        .flex_col()
        .items_center()
        .py(px(10.0))
        .border_r_1()
        .border_color(colors.line)
        .child(
            div()
                .id("settings-section-appearance")
                .relative()
                .w(px(RAIL))
                .h(px(40.0))
                .flex()
                .items_center()
                .justify_center()
                .bg(tint.opacity(0.12))
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(px(2.0))
                        .bg(tint),
                )
                .child(
                    Icon::new(icon(gpui_kit_assets::IconName::ALargeSmall))
                        .size(px(16.0))
                        .color(tint),
                )
                .tooltip(|window, cx| {
                    gpui_component::tooltip::Tooltip::new("Appearance").build(window, cx)
                }),
        )
}

/// Header, the scrolling Appearance content and the footer.
fn main_column(this: &Explorer, cx: &mut Context<Explorer>) -> Div {
    let colors = bolt::colors(cx);
    let header = div()
        .flex_none()
        .h(px(46.0))
        .px(px(18.0))
        .flex()
        .items_center()
        .gap(px(10.0))
        .border_b_1()
        .border_color(colors.line)
        .child(
            div()
                .text_size(px(14.0))
                .font_weight(FontWeight::BOLD)
                .text_color(colors.strong)
                .child("Settings"),
        )
        .child(div().text_color(colors.muted).child("/ Appearance"))
        .child(div().flex_1())
        .child(Kbd::new("Esc"))
        .child(
            Button::new("explorer-settings-close-x", "Close settings")
                .ghost()
                .icon_only()
                .icon(icon(gpui_kit_assets::IconName::X))
                .tooltip("Close settings (Esc)")
                .on_click(cx.listener(|this, _event, _window, cx| {
                    this.close_settings(cx);
                })),
        );
    let footer = div()
        .flex_none()
        .px(px(18.0))
        .py(px(12.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .border_t_1()
        .border_color(colors.line)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(px(12.0))
                .text_color(colors.muted)
                .child(
                    Icon::new(icon(gpui_kit_assets::IconName::Check))
                        .size(px(14.0))
                        .color(colors.success),
                )
                .child("Saved automatically"),
        )
        .child(div().flex_1())
        .child(
            Button::new("explorer-settings-close", "Close")
                .primary()
                .on_click(cx.listener(|this, _event, _window, cx| {
                    this.close_settings(cx);
                })),
        );
    div()
        .relative()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .child(header)
        .child(appearance(this, cx))
        .child(footer)
}

/// The Appearance section: the five sliders, the resets and the note.
fn appearance(this: &Explorer, cx: &mut Context<Explorer>) -> impl IntoElement {
    let colors = bolt::colors(cx);
    let scale = this.type_scale;
    let rule = || div().flex_none().h(px(1.0)).bg(colors.line);
    let mut body = div()
        .id("explorer-settings-body")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .px(px(18.0))
        .py(px(16.0))
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_size(px(14.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(colors.strong)
                        .child("Appearance"),
                )
                .child(
                    div()
                        .mt(px(2.0))
                        .text_size(px(12.0))
                        .text_color(colors.muted)
                        .child("Text size across Fileflux. The window updates as you drag."),
                ),
        )
        .child(
            div()
                .text_size(px(12.0))
                .text_color(colors.muted)
                .child("Text size"),
        );
    for (index, role) in ScaleRole::ALL.into_iter().enumerate() {
        body = body.child(slider_row(this, role, cx));
        if index == 0 {
            body = body.child(rule());
        }
    }
    let at_defaults = scale.is_default_scale();
    let at_bolt = scale == TypeScale::BOLT;
    body.child(rule())
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .child(
                    Button::new("explorer-settings-reset-all", "Reset to defaults")
                        .secondary()
                        .disabled(at_defaults)
                        .on_click(cx.listener(|this, _event, _window, cx| {
                            this.set_type_scale(this.type_scale.reset_all(), cx);
                        })),
                )
                .child(
                    Button::new("explorer-settings-use-bolt", "Use Bolt's original sizes")
                        .ghost()
                        .disabled(at_bolt)
                        .on_click(cx.listener(|this, _event, _window, cx| {
                            this.set_type_scale(this.type_scale.use_bolt(), cx);
                        })),
                )
                .child(
                    div()
                        .font_family(bolt::fonts::editor_family(cx))
                        .text_size(px(12.0))
                        .text_color(colors.muted)
                        .child(bolt_summary()),
                ),
        )
        .child(
            div()
                .text_size(px(12.0))
                .line_height(px(17.0))
                .text_color(colors.muted)
                .child(
                    "Changes apply to the window and are saved as you go. Close or Esc keeps \
                     them; to undo, use a reset button.",
                ),
        )
}

/// One slider: its label, the size drawn when the global multiplier is not
/// 100 %, its value and its reset (only while it is not at the default), the
/// slider, and the hint with the default and Bolt's value.
fn slider_row(this: &Explorer, role: ScaleRole, cx: &mut Context<Explorer>) -> Div {
    let colors = bolt::colors(cx);
    let scale = this.type_scale;
    let mono = bolt::fonts::editor_family(cx);
    let (label, hint) = caption_of(role);
    let (min, max) = role.range();
    let spec = SliderSpec {
        min,
        max,
        step: role.step(),
        page: role.page(),
    };
    let weak = cx.entity().downgrade();
    let on_change: OnChange = Rc::new(move |value, _window, cx| {
        if let Err(error) = weak.update(cx, |this, cx| {
            let next = this.type_scale.with(role, value);
            this.set_type_scale(next, cx);
        }) {
            log::debug!("the explorer closed under a settings slider: {error}");
        }
    });
    let reset = if scale.is_default(role) {
        div().flex_none().size(px(24.0))
    } else {
        let tooltip = format!("Reset to {}", value_label(role, role.default_value()));
        div().flex_none().child(
            Button::new(
                SharedString::from(format!("explorer-settings-reset-{role:?}")),
                tooltip.clone(),
            )
            .ghost()
            .inline()
            .icon_only()
            .icon(icon(gpui_kit_assets::IconName::Undo2))
            .tooltip(tooltip)
            .on_click(cx.listener(move |this, _event, _window, cx| {
                this.set_type_scale(this.type_scale.reset(role), cx);
            })),
        )
    };
    div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .min_h(px(24.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(colors.strong)
                        .child(label),
                )
                .children(effective_label(&scale, role).map(|text| {
                    div()
                        .font_family(mono.clone())
                        .text_size(px(12.0))
                        .text_color(colors.muted)
                        .child(text)
                }))
                .child(
                    div()
                        .min_w(px(52.0))
                        .flex()
                        .justify_end()
                        .font_family(mono.clone())
                        .text_size(px(12.5))
                        .text_color(colors.strong)
                        .child(value_label(role, scale.value(role))),
                )
                .child(reset),
        )
        .child(Slider::new(
            format!("explorer-settings-slider-{role:?}"),
            spec,
            scale.value(role),
            on_change,
        ))
        .child(
            div()
                .flex()
                .flex_wrap()
                .justify_between()
                .gap_x(px(12.0))
                .text_size(px(12.0))
                .text_color(colors.muted)
                .child(hint)
                .child(div().font_family(mono).child(defaults_label(role))),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The values read the way the artboard writes them.
    #[test]
    fn values_read_with_their_unit() {
        assert_eq!(value_label(ScaleRole::Global, 100.0), "100 %");
        assert_eq!(value_label(ScaleRole::Row, 14.0), "14 px");
        assert_eq!(value_label(ScaleRole::Mono, 12.5), "12.5 px");
        assert_eq!(defaults_label(ScaleRole::Global), "Default 100 %");
        assert_eq!(defaults_label(ScaleRole::Row), "Default 14 \u{b7} Bolt 13");
        assert_eq!(
            defaults_label(ScaleRole::Mono),
            "Default 12.5 \u{b7} Bolt 12"
        );
        assert_eq!(bolt_summary(), "13 / 11 / 12 / 12");
    }

    /// The effective size shows only while the global multiplier changes it.
    #[test]
    fn the_effective_size_shows_only_off_one_hundred_percent() {
        let plain = TypeScale::default();
        assert_eq!(effective_label(&plain, ScaleRole::Row), None);
        let bigger = TypeScale {
            global_percent: 110,
            ..plain
        };
        assert_eq!(
            effective_label(&bigger, ScaleRole::Row).as_deref(),
            Some("\u{2192} 15.4 px")
        );
        assert_eq!(
            effective_label(&bigger, ScaleRole::Mono).as_deref(),
            Some("\u{2192} 13.8 px")
        );
        assert_eq!(effective_label(&bigger, ScaleRole::Global), None);
    }

    /// Every role has a caption, so no slider is drawn nameless.
    #[test]
    fn every_role_is_named() {
        for role in ScaleRole::ALL {
            let (label, hint) = caption_of(role);
            assert!(!label.is_empty() && !hint.is_empty(), "{role:?}");
        }
    }
}
