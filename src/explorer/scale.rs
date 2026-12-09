//! The type scale as the views read it. The window's [`TypeScale`] lives in
//! the explorer (it is saved with the preferences and the Settings screen
//! edits it), and a copy is kept as a GPUI global so any view can read a
//! size with the `cx` it already has, without threading the scale through
//! every function. [`set`] updates both in one place.
//!
//! Only text Fileflux sizes itself goes through here: Bolt's own components
//! (buttons, menus, dialogs' chrome) keep their sizes, and so does the
//! Settings screen, whose fixed-size chrome must not move under the pointer
//! while a slider is dragged.

use fileflux::core::type_scale::TypeScale;
use gpui::{App, Global};

/// The scale the views read, mirrored from the explorer's own.
#[derive(Clone, Copy)]
struct CurrentScale(TypeScale);

impl Global for CurrentScale {}

/// Makes `scale` the one the views read.
pub(crate) fn set(cx: &mut App, scale: TypeScale) {
    cx.set_global(CurrentScale(scale));
}

/// The scale the views read; the defaults before any [`set`].
pub(crate) fn current(cx: &App) -> TypeScale {
    cx.try_global::<CurrentScale>()
        .map_or_else(TypeScale::default, |current| current.0)
}

/// Names in lists and rows, form values and panel body text, in px.
pub(crate) fn row(cx: &App) -> f32 {
    current(cx).row_px()
}

/// Section labels and small headings, in px.
pub(crate) fn header(cx: &App) -> f32 {
    current(cx).header_px()
}

/// Secondary text: captions, hints, muted cells, in px.
pub(crate) fn caption(cx: &App) -> f32 {
    current(cx).caption_px()
}

/// Monospace data: sizes, dates, counts, addresses, in px.
pub(crate) fn mono(cx: &App) -> f32 {
    current(cx).mono_px()
}

/// A size no role covers (a large number, a title) with only the global
/// multiplier applied, in px.
pub(crate) fn scaled(cx: &App, base: f32) -> f32 {
    current(cx).scaled_px(base)
}

#[cfg(test)]
mod tests {
    /// Every view that sets its own text sizes reads them from the type
    /// scale, so the global multiplier and the Settings sliders reach the
    /// whole window. A literal size here would silently stay behind when the
    /// scale changes: use `scale::row`, `header`, `caption`, `mono` or
    /// `scaled` (a size no role covers) instead. The Settings panel and the
    /// slider are fixed-size chrome and are not listed.
    #[test]
    fn views_never_set_a_literal_text_size() {
        let sources = [
            ("sidebar.rs", include_str!("sidebar.rs")),
            ("table.rs", include_str!("table.rs")),
            ("entries.rs", include_str!("entries.rs")),
            ("view.rs", include_str!("view.rs")),
            ("toolbar.rs", include_str!("toolbar.rs")),
            ("tabstrip.rs", include_str!("tabstrip.rs")),
            ("progress.rs", include_str!("progress.rs")),
            ("overlay.rs", include_str!("overlay.rs")),
            ("dnd.rs", include_str!("dnd.rs")),
            ("inspector.rs", include_str!("inspector.rs")),
            ("permissions.rs", include_str!("permissions.rs")),
            ("connect_form.rs", include_str!("connect_form.rs")),
            ("usage_view.rs", include_str!("usage_view.rs")),
            ("usage/panel.rs", include_str!("usage/panel.rs")),
            ("usage/review.rs", include_str!("usage/review.rs")),
            ("usage/rings.rs", include_str!("usage/rings.rs")),
            (
                "usage/treemap_view.rs",
                include_str!("usage/treemap_view.rs"),
            ),
            ("usage/cleanup.rs", include_str!("usage/cleanup.rs")),
        ];
        let mut literals = Vec::new();
        for (name, text) in sources {
            for (number, line) in text.lines().enumerate() {
                let code = line.split("//").next().unwrap_or_default();
                for call in ["text_size(px(", "font_size(px("] {
                    let literal = code
                        .split(call)
                        .skip(1)
                        .any(|rest| rest.starts_with(|c: char| c.is_ascii_digit()));
                    if literal {
                        literals.push(format!("{name}:{}: {}", number + 1, line.trim()));
                    }
                }
            }
        }
        assert!(
            literals.is_empty(),
            "text sizes must come from explorer::scale, not literals:\n{}",
            literals.join("\n")
        );
    }

    /// The Settings shortcut is bound once, in the shell context, so it opens
    /// the panel whether the files, the search field or the sidebar has the
    /// focus.
    #[test]
    fn ctrl_comma_toggles_settings_from_anywhere_in_the_shell() {
        let bindings = include_str!("view.rs");
        assert!(
            bindings.contains("KeyBinding::new(\"ctrl-,\", ToggleSettings, shell)"),
            "Ctrl+, must toggle the Settings panel in the shell context"
        );
        assert_eq!(bindings.matches("KeyBinding::new(\"ctrl-,\"").count(), 1);
    }
}
