//! The shell of the disk usage view: the subbar (trail, the Usage and Cleanup
//! tabs, the Treemap and Rings toggle, Stop or Analyze again), whichever body
//! the tab and the chart ask for, and the ranked list the Rings chart is drawn
//! beside.
//!
//! The bodies live in their own modules, because they have little in common
//! beyond the session they read: the treemap and its findings panel in
//! [`super::usage::treemap_view`] and [`super::usage::panel`], the sunburst in
//! [`super::usage::rings`], the cleanup finder's table in
//! [`super::usage::cleanup`]. The list here is the one the Rings chart had
//! before the treemap, unchanged, and it shares the view's selection with
//! whatever chart is drawn.

use std::path::PathBuf;
use std::sync::Arc;

use bolt::controls::Button;
use bolt::primitives::{Icon, SegmentedControl, SegmentedItem};
use bolt::tokens::ChromeColors;
use fileflux::core::places::format_bytes;
use gpui::{
    App, ClickEvent, Context, Div, ElementId, Hsla, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, ParentElement, PathBuilder, Stateful, Styled, WeakEntity, canvas, div, point,
    prelude::*, px,
};
use gpui_component::ActiveTheme;

use super::icon;
use super::scale;
use super::usage::tip::FullText as _;
use super::usage::{self, ChartKind, ShownKind, ShownRow, TabPage, UsageSession};
use super::view::{ENTRIES_CONTEXT, Explorer};

/// The width of the chart column, its padding, and the side of the square
/// the chart is drawn in.
pub(super) const CHART_COLUMN: f32 = 360.0;
pub(super) const CHART_PADDING: f32 = 14.0;
pub(super) const CHART_SIZE: f32 = CHART_COLUMN - 2.0 * CHART_PADDING;
/// The heights of the header row, the list head, one list row and the footer.
const HEADER_HEIGHT: f32 = 44.0;
const HEAD_HEIGHT: f32 = 34.0;
const ROW_HEIGHT: f32 = 28.0;
const FOOTER_HEIGHT: f32 = 38.0;
/// The most the footer's note on what is left out takes before it is cut.
const BOUNDARY_WIDTH: f32 = 320.0;
/// The horizontal padding of every list cell.
const CELL_PADDING: f32 = 12.0;
/// The widths of the share, size-on-disk and items columns, padding
/// included; the size column fits "999.9 GB".
const SHARE_WIDTH: f32 = 170.0;
const SIZE_WIDTH: f32 = 110.0;
const ITEMS_WIDTH: f32 = 96.0;
/// The chevron cell before a row's glyph.
const LEAD_WIDTH: f32 = 14.0;
/// The indentation of one level of an expanded folder.
const INDENT: f32 = 16.0;

/// The usage view: the header with its trail and buttons, then the chart
/// beside the list.
pub(crate) fn render(this: &Explorer, cx: &mut Context<Explorer>) -> Stateful<Div> {
    let colors = bolt::colors(cx);
    let container = div()
        .id("explorer-usage")
        .key_context(ENTRIES_CONTEXT)
        .track_focus(this.entries_focus())
        .flex_1()
        .min_h_0()
        .min_w_0()
        .flex()
        .flex_col()
        .text_size(px(scale::row(cx)));
    let Some(session) = this.usage() else {
        return container.justify_center().child(
            div()
                .id("explorer-usage-loading")
                .text_color(colors.muted)
                .child("Loading\u{2026}"),
        );
    };
    let weak = cx.entity().downgrade();
    let body = div()
        .id("explorer-usage-body")
        .flex_1()
        .min_h_0()
        .min_w_0()
        .flex();
    let body = match (session.page, session.chart) {
        (TabPage::Cleanup, _) => body.child(usage::cleanup::render(this, session, &weak, cx)),
        (TabPage::Usage, ChartKind::Treemap) => body
            .child(usage::treemap_view::render(session, &weak, cx))
            .child(usage::panel::render(this, session, &weak, cx)),
        (TabPage::Usage, ChartKind::Rings) => body
            .child(usage::rings::chart_panel(this, session, &weak, cx))
            .child(list_panel(this, session, &weak, cx)),
    };
    container
        .child(subbar(session, &weak, cx))
        .child(body)
        .child(status(session, &weak, cx))
}

/// The subbar: the trail of folders from the analysis root to the shown one (a
/// click shows that folder), the page tabs, the chart toggle, and Stop or
/// Analyze again.
fn subbar(
    session: &UsageSession,
    weak: &WeakEntity<Explorer>,
    cx: &mut Context<Explorer>,
) -> Stateful<Div> {
    let colors = bolt::colors(cx);
    let mut chain: Vec<PathBuf> = session
        .shown
        .ancestors()
        .take_while(|path| path.starts_with(&session.analysis_root))
        .map(std::path::Path::to_path_buf)
        .collect();
    chain.reverse();
    let last = chain.len().saturating_sub(1);
    let mut trail = div()
        .id("explorer-usage-trail")
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(6.0))
        .overflow_hidden()
        .font_family(bolt::fonts::editor_family(cx))
        .text_size(px(scale::mono(cx)));
    for (index, path) in chain.into_iter().enumerate() {
        let label = if index == 0 {
            path.to_string_lossy().into_owned()
        } else {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        if index > 0 {
            trail = trail.child(div().text_color(colors.line_2).child("/"));
        }
        let segment = div()
            .id(ElementId::Name(
                format!("explorer-usage-crumb-{index}").into(),
            ))
            .flex_none()
            .whitespace_nowrap()
            .text_color(if index == last {
                colors.strong
            } else {
                colors.muted
            })
            .child(label);
        trail = trail.child(if index == last || session.tree().is_none() {
            segment
        } else {
            segment
                .cursor_pointer()
                .hover(|style| style.text_color(colors.strong))
                .on_click(cx.listener(move |this, _event: &ClickEvent, window, cx| {
                    this.usage_drill(path.clone(), window, cx);
                }))
        });
    }
    let pages = SegmentedControl::new(
        TabPage::ALL
            .iter()
            .map(|page| SegmentedItem::new(page.id(), page.label()))
            .collect(),
        session.page.id(),
        cx.listener(|this, id: &gpui::SharedString, _window, cx| {
            let page = if id.as_ref() == TabPage::Cleanup.id() {
                TabPage::Cleanup
            } else {
                TabPage::Usage
            };
            this.usage_set_page(page, cx);
        }),
    )
    .group("usage-page")
    .tabs(true)
    .aria_label("Disk usage tabs");
    let charts = SegmentedControl::new(
        ChartKind::ALL
            .iter()
            .map(|chart| SegmentedItem::new(chart.id(), chart.label()))
            .collect(),
        session.chart.id(),
        cx.listener(|this, id: &gpui::SharedString, _window, cx| {
            let chart = if id.as_ref() == ChartKind::Rings.id() {
                ChartKind::Rings
            } else {
                ChartKind::Treemap
            };
            this.usage_set_chart(chart, cx);
        }),
    )
    .group("usage-chart")
    .aria_label("Chart")
    .disabled(session.page != TabPage::Usage);
    let action = if session.is_walking() {
        Button::new("explorer-usage-stop", "Stop")
            .inline()
            .secondary()
            .icon(icon(gpui_kit_assets::IconName::Square))
            .tooltip("Stop measuring; the totals counted so far stay")
            .on_click(cx.listener(|this, _event, _window, cx| this.stop_usage(cx)))
    } else {
        Button::new("explorer-usage-again", "Analyze again")
            .inline()
            .secondary()
            .icon(icon(gpui_kit_assets::IconName::RotateCcw))
            .tooltip("Measure the folder again")
            .on_click(cx.listener(|this, _event, _window, cx| this.reanalyze_usage(cx)))
    };
    let asking = session.is_asking();
    let mut header = div()
        .id("explorer-usage-header")
        .flex_none()
        .h(px(HEADER_HEIGHT))
        .flex()
        .items_center()
        .gap(px(10.0))
        .px(px(20.0))
        .border_b_1()
        .border_color(colors.row_divider)
        .child(
            div()
                .flex_none()
                .text_size(px(scale::scaled(cx, 16.0)))
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(colors.strong)
                .child("Disk usage"),
        )
        .child(trail);
    if session.stale {
        header = header.child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(6.0))
                .font_family(bolt::fonts::editor_family(cx))
                .text_size(px(scale::mono(cx)))
                .text_color(colors.warning)
                .child(
                    Icon::new(icon(gpui_kit_assets::IconName::TriangleAlert))
                        .size(px(12.0))
                        .color(colors.warning),
                )
                .child("freed space is an estimate"),
        );
    }
    let _ = weak;
    header
        .child(pages)
        .child(charts)
        .when(!asking, |header| header.child(action))
}

/// The footer: the totals of the shown folder and how much of the walk they
/// cover (the numbers are read here, not guessed from the chart), then the
/// counting rules.
fn status(
    session: &UsageSession,
    weak: &WeakEntity<Explorer>,
    cx: &mut Context<Explorer>,
) -> gpui::AnyElement {
    let colors = bolt::colors(cx);
    let footer = div()
        .id("explorer-usage-status")
        .flex_none()
        .h(px(FOOTER_HEIGHT))
        .flex()
        .items_center()
        .gap(px(14.0))
        .px(px(16.0))
        .border_t_1()
        .border_color(colors.line)
        .text_size(px(scale::caption(cx)))
        .text_color(colors.muted);
    // The one status line of the view (the window's status bar leaves it
    // here): the totals with what qualifies them, and while measuring, how
    // many children are done because the final total is not known yet.
    let text = match session.page {
        TabPage::Usage => session.status_line(),
        TabPage::Cleanup => cleanup_status(session),
    };
    let rules = match session.page {
        TabPage::Usage => {
            let note = session.boundary_note();
            div()
                .flex_none()
                .flex()
                .gap(px(14.0))
                .child("hard links count once")
                .child(
                    div()
                        .full_text("explorer-usage-footer-boundary", note.clone())
                        .max_w(px(BOUNDARY_WIDTH))
                        .truncate()
                        .child(note),
                )
        }
        TabPage::Cleanup => div()
            .flex_none()
            .flex()
            .gap(px(14.0))
            .child("marks survive Analyze again")
            .child("only folders on the analysed volume count"),
    };
    let review = (session.page == TabPage::Cleanup).then(|| {
        let enabled = session.review_ready();
        // The same filled control as the findings panel's Review…: the
        // view's one primary action (design/system.md rule 4).
        let mut button = Button::new("explorer-usage-cleanup-review", "Review\u{2026}")
            .inline()
            .primary();
        button = if enabled {
            button.on_click(cx.listener(|this, _event, _window, cx| {
                this.usage_open_review(cx);
            }))
        } else {
            button.disabled(true)
        };
        button
    });
    let _ = weak;
    footer
        .child(
            div()
                .full_text("explorer-usage-footer-text", text.clone())
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(colors.foreground)
                .child(text),
        )
        .children(review)
        .child(rules.ml_auto())
        .into_any_element()
}

/// The Cleanup tab's status line: what is marked and what the finder found,
/// `so far` while the walk runs, ending with the count of children measured
/// the Usage tab's line ends with.
pub(super) fn cleanup_status(session: &UsageSession) -> String {
    let summary = session.marked_summary();
    let reclaimable: u64 = session.cleanup.iter().map(|group| group.total).sum();
    let folders: usize = session
        .cleanup
        .iter()
        .map(|group| group.folders.len())
        .sum();
    let word = |count: usize| if count == 1 { "folder" } else { "folders" };
    let mut text = format!(
        "{} selected in {} {} \u{b7} {} reclaimable{} in {folders} {}",
        format_bytes(summary.bytes),
        summary.count,
        word(summary.count),
        format_bytes(reclaimable),
        if session.is_walking() { " so far" } else { "" },
        word(folders),
    );
    if let Some((done, total)) = session.children_measured() {
        text.push_str(&format!(" \u{b7} {done} of {total} children measured"));
    }
    text
}

// --- the list ----------------------------------------------------------------

fn list_panel(
    this: &Explorer,
    session: &UsageSession,
    weak: &WeakEntity<Explorer>,
    cx: &mut Context<Explorer>,
) -> Stateful<Div> {
    let colors = bolt::colors(cx);
    let rows: Arc<Vec<ShownRow>> = Arc::new(session.rows());
    let mut panel = div()
        .id("explorer-usage-list-panel")
        .flex_1()
        .min_w_0()
        .min_h_0()
        .overflow_hidden()
        .flex()
        .flex_col();
    if rows.is_empty() {
        if session.is_asking() {
            return panel
                .justify_center()
                .items_center()
                .gap(px(12.0))
                .px(px(24.0))
                .child(
                    div()
                        .id("explorer-usage-ask")
                        .max_w(px(420.0))
                        .text_center()
                        .text_color(colors.muted)
                        .child(
                            "This folder is on a network or phone mount. Measuring it reads every folder below it, which can be slow and wake a sleeping device.",
                        ),
                )
                .child(
                    Button::new("explorer-usage-confirm", "Measure anyway")
                        .secondary()
                        .tooltip("Walk this folder")
                        .on_click(cx.listener(|this, _event, _window, cx| this.confirm_usage(cx))),
                );
        }
        let note = match (&session.phase, session.is_walking()) {
            (super::usage::Phase::Failed(message), _) => format!("Could not analyze: {message}"),
            (_, true) => "Measuring\u{2026}".to_owned(),
            _ => "This folder is empty".to_owned(),
        };
        return panel.justify_center().items_center().child(
            div()
                .id("explorer-usage-empty")
                .text_color(colors.muted)
                .child(note),
        );
    }
    let head_cell = |width: f32, label: &'static str| {
        div()
            .flex_none()
            .w(px(width))
            .px(px(CELL_PADDING))
            .whitespace_nowrap()
            .text_right()
            .child(label)
    };
    panel = panel.child(
        div()
            .id("explorer-usage-head")
            .flex_none()
            .h(px(HEAD_HEIGHT))
            .flex()
            .items_center()
            .border_b_1()
            .border_color(colors.line)
            .text_size(px(scale::caption(cx)))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(colors.muted)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px(px(CELL_PADDING))
                    .truncate()
                    .child("Name"),
            )
            .child(head_cell(SHARE_WIDTH, "Share"))
            .child(head_cell(SIZE_WIDTH, "Size on disk"))
            .child(head_cell(ITEMS_WIDTH, "Items")),
    );
    let lit: Vec<bool> = rows
        .iter()
        .map(|row| session.selected.as_ref() == Some(&row.path) || session.row_folded(row))
        .collect();
    let actionable = session.tree().is_some();
    let weak_for_rows = weak.clone();
    let count = rows.len();
    let _ = this;
    panel.child(
        gpui::uniform_list(
            "explorer-usage-rows",
            count,
            move |range, _window, cx: &mut App| {
                range
                    .filter_map(|index| rows.get(index).map(|row| (index, row)))
                    .map(|(index, row)| {
                        render_row(
                            row,
                            lit.get(index).copied().unwrap_or(false),
                            actionable,
                            &weak_for_rows,
                            cx,
                        )
                    })
                    .collect::<Vec<_>>()
            },
        )
        .flex_1()
        .min_h_0()
        .track_scroll(&session.list_scroll.clone()),
    )
}

/// The size of a row's glyph.
const GLYPH_SIZE: f32 = 14.0;

/// The design's folder (`M3 6.5h6l2 2.5h10v10.5H3z` in a 24 unit box) as its
/// corners inside a box of `size` whose top left is `origin`. The icon set
/// only has outlined folders, and the design fills this one.
pub(in crate::explorer) fn folder_outline(origin: (f32, f32), size: f32) -> [(f32, f32); 6] {
    const CORNERS: [(f32, f32); 6] = [
        (3.0, 6.5),
        (9.0, 6.5),
        (11.0, 9.0),
        (21.0, 9.0),
        (21.0, 19.5),
        (3.0, 19.5),
    ];
    let scale = size / 24.0;
    CORNERS.map(|(x, y)| (origin.0 + x * scale, origin.1 + y * scale))
}

/// A row's glyph: folders are filled like the design, files and the folded
/// rest keep their outlined icons.
fn row_glyph(
    kind: ShownKind,
    outlined: gpui_kit_assets::IconName,
    color: Hsla,
) -> gpui::AnyElement {
    if kind != ShownKind::Folder {
        return Icon::new(icon(outlined))
            .size(px(GLYPH_SIZE))
            .color(color)
            .into_any_element();
    }
    canvas(
        move |bounds, _window, _cx| bounds,
        move |bounds, _prepaint, window, _cx| {
            let origin = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
            let corners = folder_outline(origin, GLYPH_SIZE);
            let mut builder = PathBuilder::fill();
            for (index, (x, y)) in corners.iter().enumerate() {
                let corner = point(px(*x), px(*y));
                if index == 0 {
                    builder.move_to(corner);
                } else {
                    builder.line_to(corner);
                }
            }
            builder.close();
            if let Ok(path) = builder.build() {
                window.paint_path(path, color);
            }
        },
    )
    .flex_none()
    .size(px(GLYPH_SIZE))
    .into_any_element()
}

fn render_row(
    row: &ShownRow,
    selected: bool,
    actionable: bool,
    weak: &WeakEntity<Explorer>,
    cx: &mut App,
) -> gpui::AnyElement {
    let colors = bolt::colors(cx);
    let tint = ChromeColors::tint(cx.theme());
    let (glyph, glyph_color) = match row.kind {
        ShownKind::Folder => (gpui_kit_assets::IconName::Folder, colors.info),
        ShownKind::File => (gpui_kit_assets::IconName::File, colors.muted),
        ShownKind::Other => (gpui_kit_assets::IconName::Files, colors.muted),
        ShownKind::Excluded(_) => (gpui_kit_assets::IconName::Folder, colors.muted),
    };
    let path = row.path.clone();
    let id = ElementId::Name(format!("explorer-usage-row-{}", path.to_string_lossy()).into());
    let chevron = if row.expandable && actionable {
        let toggle_path = row.path.clone();
        let weak = weak.clone();
        div()
            .id(ElementId::Name(
                format!("explorer-usage-chevron-{}", path.to_string_lossy()).into(),
            ))
            .flex_none()
            .w(px(LEAD_WIDTH))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .on_click(move |_event, _window, cx| {
                cx.stop_propagation();
                if let Err(error) = weak.update(cx, |this, cx| this.usage_toggle(&toggle_path, cx))
                {
                    log::debug!("the row outlived its explorer: {error}");
                }
            })
            .child(
                Icon::new(icon(if row.expanded {
                    gpui_kit_assets::IconName::ChevronDown
                } else {
                    gpui_kit_assets::IconName::ChevronRight
                }))
                .size(px(12.0))
                .color(colors.muted),
            )
    } else {
        div()
            .id(ElementId::Name(
                format!("explorer-usage-spacer-{}", path.to_string_lossy()).into(),
            ))
            .flex_none()
            .w(px(LEAD_WIDTH))
    };
    let mut name = row.name.clone();
    if row.incomplete {
        name.push_str(" (incomplete)");
    }
    let bar_width = SHARE_WIDTH - 2.0 * CELL_PADDING;
    let bar_fill =
        (row.share.clamp(0.0, 1.0) * bar_width).max(if row.bytes > 0 { 2.0 } else { 0.0 });
    let excluded = matches!(row.kind, ShownKind::Excluded(_));
    let mono = bolt::fonts::editor_family(cx);
    let number_cell = |width: f32| {
        div()
            .flex_none()
            .w(px(width))
            .px(px(CELL_PADDING))
            .whitespace_nowrap()
            .text_right()
            .font_family(mono.clone())
            .text_size(px(scale::mono(cx)))
    };
    let mut element = div()
        .id(id)
        .relative()
        .w_full()
        .h(px(ROW_HEIGHT))
        .flex_none()
        .overflow_hidden()
        .flex()
        .items_center()
        .border_b_1()
        .border_color(colors.row_divider)
        .when(selected, |element| {
            element.bg(tint.opacity(0.12)).child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(2.0))
                    .bg(tint),
            )
        })
        .hover(|style| style.bg(colors.hover))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(8.0))
                .pl(px(CELL_PADDING - 4.0 + row.depth as f32 * INDENT))
                .pr(px(CELL_PADDING))
                .child(chevron)
                .child(row_glyph(row.kind, glyph, glyph_color))
                .child(
                    div()
                        .full_text(
                            gpui::ElementId::Name(
                                format!("explorer-usage-name-{}", row.path.to_string_lossy())
                                    .into(),
                            ),
                            name.clone(),
                        )
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(if row.pending || excluded {
                            colors.muted
                        } else if selected {
                            colors.strong
                        } else {
                            colors.foreground
                        })
                        .child(name),
                ),
        )
        .child(
            div()
                .flex_none()
                .w(px(SHARE_WIDTH))
                .px(px(CELL_PADDING))
                .when(!excluded, |cell| {
                    cell.child(div().w_full().h(px(6.0)).bg(colors.line).child(
                        div().h_full().w(px(bar_fill)).bg(if row.pending {
                            colors.muted
                        } else {
                            colors.info
                        }),
                    ))
                }),
        )
        .child(
            number_cell(SIZE_WIDTH)
                .text_color(if excluded {
                    colors.muted
                } else {
                    colors.strong
                })
                .child(if excluded {
                    "\u{2014}".to_owned()
                } else {
                    format_bytes(row.bytes)
                }),
        )
        .child(
            number_cell(ITEMS_WIDTH)
                .text_color(colors.muted)
                .child(match row.kind {
                    ShownKind::File | ShownKind::Excluded(_) => "\u{2014}".to_owned(),
                    _ => row.items.to_string(),
                }),
        );
    if actionable && excluded {
        // Never selected, so Del and the menu cannot reach it; a double click
        // opens its own analysis.
        let click_path = row.path.clone();
        let click_weak = weak.clone();
        element = element.on_click(move |event: &ClickEvent, window, cx| {
            if event.click_count() < 2 {
                return;
            }
            if let Err(error) = click_weak.update(cx, |this, cx| {
                this.usage_activate(&click_path, window, cx);
            }) {
                log::debug!("the row outlived its explorer: {error}");
            }
        });
    } else if actionable && row.kind != ShownKind::Other {
        let click_path = row.path.clone();
        let click_weak = weak.clone();
        let menu_path = row.path.clone();
        let menu_weak = weak.clone();
        element = element
            .on_click(move |event: &ClickEvent, window, cx| {
                let count = event.click_count();
                if let Err(error) = click_weak.update(cx, |this, cx| {
                    this.usage_click(click_path.clone(), count, window, cx);
                }) {
                    log::debug!("the row outlived its explorer: {error}");
                }
            })
            .on_mouse_down(
                MouseButton::Right,
                move |event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    if let Err(error) = menu_weak.update(cx, |this, cx| {
                        this.entries_focus().focus(window, cx);
                        this.open_usage_menu(event.position, &menu_path, window, cx);
                    }) {
                        log::debug!("the row outlived its explorer: {error}");
                    }
                },
            );
    }
    element.into_any_element()
}
