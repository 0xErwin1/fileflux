//! The floating card of the usage view's charts, and the tooltip it puts on
//! text that can be cut: the full text on hover, through the app's one tooltip (`gpui_component::tooltip::Tooltip`,
//! as `toolbar.rs` and `tabstrip.rs` use it). `design/system.md`, "App
//! patterns > Tooltip".

use gpui::{
    AnchoredPositionMode, Div, ElementId, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, Point, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, anchored,
    deferred, div, point, px,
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

/// The hover card of a chart, 12 px off the pointer at `at` (relative to the
/// chart's top left corner). It is painted after the whole tree and kept
/// inside the window, so neither the chart's clip nor the panel beside it cuts
/// it. The result goes in a `relative` chart.
pub(crate) fn floating_card(at: Point<Pixels>, card: impl IntoElement) -> Div {
    // As large as the chart: a zero sized box would wrap the card's text at
    // every word.
    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .child(deferred(
            anchored()
                .position_mode(AnchoredPositionMode::Local)
                .position(at + point(px(12.0), px(12.0)))
                .snap_to_window_with_margin(px(8.0))
                .child(card),
        ))
}
