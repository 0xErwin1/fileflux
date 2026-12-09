//! The review dialog: the marked folders, their sizes, the total and the
//! projection, with the two ways to remove them.
//!
//! It lists exactly the paths it is about to act on, the way every dialog of
//! this window does, and it removes nothing itself: **Move to Trash** is the
//! default and runs the same undoable job Del runs, **Delete permanently…**
//! hands the same paths to the confirmation every permanent deletion asks for
//! (see `docs/architecture.md`, "Safety invariants"). Escape, a click on the
//! scrim and Cancel all keep the marks.
//!
//! The dialog is an island over the desk scrim, as `design/refined-usage/06`
//! draws it: Bolt's `Modal`, whose footer holds the actions. It is rendered at
//! the window's root (see [`crate::explorer::view`]), so the scrim covers the
//! whole window, not just the disk usage view.

use bolt::controls::Button;
use bolt::modals::Modal;
use fileflux::core::places::format_bytes;
use gpui::{Context, IntoElement, ParentElement, Styled, WeakEntity, div, prelude::*, px};
use gpui_component::scroll::ScrollableElement as _;

use super::tip::FullText as _;
use crate::explorer::icon;
use crate::explorer::scale;
use crate::explorer::view::Explorer;

/// The width of the dialog's card.
const DIALOG_WIDTH: f32 = 560.0;

/// The review dialog, when it is open.
pub(crate) fn render(this: &Explorer, cx: &mut Context<Explorer>) -> Option<gpui::AnyElement> {
    let session = this.usage()?;
    if !session.review {
        return None;
    }
    let colors = bolt::colors(cx);
    let mono = bolt::fonts::editor_family(cx);
    let entries = session.marks.entries();
    let summary = session.marked_summary();
    let projection = session.projection();
    let total: u64 = entries.iter().map(|(_, bytes)| bytes).sum();
    let title = match entries.len() {
        1 => "Review 1 marked folder".to_owned(),
        count => format!("Review {count} marked folders"),
    };
    let mut list = div()
        .id("explorer-usage-review-list")
        .flex()
        .flex_col()
        .max_h(px(232.0))
        .overflow_y_scrollbar();
    for (path, bytes) in &entries {
        let counted = session.marks.on_volume(path, session.volume.as_ref());
        list = list.child(
            div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .h(px(28.0))
                .flex_none()
                .border_b_1()
                .border_color(colors.row_divider)
                .child(
                    div()
                        .full_text(
                            gpui::ElementId::Name(
                                format!("explorer-usage-review-path-{}", session.relative(path))
                                    .into(),
                            ),
                            session.relative(path),
                        )
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(mono.clone())
                        .text_size(px(scale::mono(cx)))
                        .text_color(if counted {
                            colors.foreground
                        } else {
                            colors.muted
                        })
                        .child(session.relative(path)),
                )
                .child(
                    div()
                        .flex_none()
                        .font_family(mono.clone())
                        .text_size(px(scale::mono(cx)))
                        .text_color(colors.strong)
                        .child(format_bytes(*bytes)),
                ),
        );
    }
    let mut body = div()
        .id("explorer-usage-review-body")
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .text_size(px(scale::caption(cx)))
                .text_color(colors.muted)
                .child(
                    "Only folders on the analysed volume count in the projection. A folder moved or renamed since the scan is skipped, not deleted.",
                ),
        )
        .child(list)
        .child(
            div()
                .flex()
                .items_baseline()
                .gap(px(12.0))
                .text_size(px(scale::row(cx)))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(colors.foreground)
                .child("Total")
                .child(
                    div()
                        .ml_auto()
                        .font_family(mono.clone())
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(colors.strong)
                        .child(format_bytes(total)),
                ),
        )
        .child(
            div()
                .font_family(mono.clone())
                .text_size(px(scale::mono(cx)))
                .text_color(colors.muted)
                .child(match projection.free {
                    Some(free) => format!(
                        "{} free now \u{b7} {} after removing {}",
                        format_bytes(free),
                        format_bytes(projection.after.unwrap_or(free)),
                        format_bytes(projection.marked)
                    ),
                    None => format!(
                        "{} marked \u{b7} free space not read",
                        format_bytes(projection.marked)
                    ),
                }),
        );
    if summary.elsewhere > 0 {
        body = body.child(
            div()
                .text_size(px(scale::caption(cx)))
                .text_color(colors.warning)
                .child(format!(
                    "{} marked elsewhere: listed, not counted in the projection",
                    format_bytes(summary.elsewhere_bytes)
                )),
        );
    }
    let weak = cx.entity().downgrade();
    let close = weak.clone();
    let trash = weak.clone();
    let remove = weak.clone();
    let cancel = weak.clone();
    let footer = div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(
            Button::new("explorer-usage-review-cancel", "Cancel")
                .secondary()
                .on_click(move |_event, _window, cx| {
                    if let Err(error) = cancel.update(cx, |this, cx| this.usage_close_review(cx)) {
                        log::debug!("the review dialog outlived its explorer: {error}");
                    }
                }),
        )
        .child(
            Button::new("explorer-usage-review-delete", "Delete permanently\u{2026}")
                .danger()
                .on_click(move |_event, window, cx| {
                    if let Err(error) = remove.update(cx, |this, cx| {
                        this.usage_review_delete(window, cx);
                    }) {
                        log::debug!("the review dialog outlived its explorer: {error}");
                    }
                }),
        )
        .child(div().flex_1())
        .child(
            Button::new("explorer-usage-review-trash", "Move to Trash")
                .primary()
                .on_click(move |_event, window, cx| {
                    if let Err(error) = trash.update(cx, |this, cx| {
                        this.usage_review_trash(window, cx);
                    }) {
                        log::debug!("the review dialog outlived its explorer: {error}");
                    }
                }),
        );
    Some(
        Modal::new(title)
            .id("explorer-usage-review")
            .width(px(DIALOG_WIDTH))
            .icon(icon(gpui_kit_assets::IconName::Trash))
            .body(body)
            .footer(footer)
            .focus_handle(&this.dialog_focus)
            .on_close(move |_window, cx| {
                if let Err(error) = close.update(cx, |this, cx| this.usage_close_review(cx)) {
                    log::debug!("the review dialog outlived its explorer: {error}");
                }
            })
            .on_confirm(move |window, cx| {
                if let Err(error) = confirm(&weak, window, cx) {
                    log::debug!("{error}");
                }
            })
            .into_any_element(),
    )
}

/// The dialog's default action, which Enter runs: the marks go to the Trash.
fn confirm(
    weak: &WeakEntity<Explorer>,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) -> anyhow::Result<()> {
    weak.update(cx, |this, cx| this.usage_review_trash(window, cx))
}
