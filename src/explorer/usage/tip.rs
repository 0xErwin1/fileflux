//! The tooltip the usage view puts on text that can be cut: the full text on
//! hover, through the app's one tooltip (`gpui_component::tooltip::Tooltip`,
//! as `toolbar.rs` and `tabstrip.rs` use it). `design/system.md`, "App
//! patterns > Tooltip".

use gpui::{
    Div, ElementId, InteractiveElement as _, SharedString, Stateful,
    StatefulInteractiveElement as _,
};
use gpui_component::tooltip::Tooltip;

/// A tooltip with the whole of a text that its element may have cut.
pub(crate) trait FullText {
    /// Gives the element `id` (a tooltip needs one) and shows `text` whole on
    /// hover.
    fn full_text(self, id: impl Into<ElementId>, text: impl Into<SharedString>) -> Stateful<Div>;
}

impl FullText for Div {
    fn full_text(self, id: impl Into<ElementId>, text: impl Into<SharedString>) -> Stateful<Div> {
        let text: SharedString = text.into();
        self.id(id)
            .tooltip(move |window, cx| Tooltip::new(text.clone()).build(window, cx))
    }
}
