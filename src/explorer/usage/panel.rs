//! The findings panel beside the treemap: what the selection is, what is worth
//! a look, what is marked, and what the marked space would leave free.
//!
//! The facts come from [`fileflux::core::classify`] and
//! [`fileflux::core::insights`]; this module decides what the panel says and
//! draws it in the design's 320 px column: blocks separated by `--divider`
//! rows, a mono 16 size for the selection, Bolt's `Progress` for the volume
//! meter, and one filled control — Review… — as rule 4 of `design/system.md`
//! allows. The text of every row carries the line height the artboard sets, so
//! the panel keeps its rhythm instead of the text engine's default leading.
//!
//! A mark is a folder the user means to review, never a command: the panel only
//! offers Review…, and the review dialog is where anything is removed.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use bolt::controls::{Button, Checkbox};
use bolt::primitives::{Icon, Progress, Text, TextVariant};
use bolt::tokens::{ChromeColors, Spacing};
use fileflux::core::classify::{self, Kind, Reclaim};
use fileflux::core::insights::{self, Finding};
use fileflux::core::places::format_bytes;
use fileflux::core::usage::{NodeId, UsageTree};
use gpui::{
    Context, Hsla, IntoElement, ParentElement, Stateful, Styled, WeakEntity, div, prelude::*, px,
};
use gpui_component::ActiveTheme;

use super::session::{Phase, UsageSession};
use super::tip::FullText as _;
use super::treemap_view::kind_fill;
use crate::explorer::icon;
use crate::explorer::util::format_modified;
use crate::explorer::view::Explorer;

/// How many findings the panel lists: the largest ones, which is what a person
/// can judge in one look.
pub(crate) const FINDINGS_LIMIT: usize = 8;

/// The width of the column, the padding inside it, and the side of a kind
/// swatch.
const PANEL_WIDTH: f32 = 320.0;
const PANEL_PADDING: f32 = 14.0;
const SWATCH: f32 = 8.0;
/// The size of the panel's section label: the sidebar's sentence-case label
/// (`sidebar.rs` `section_label`, 11 px at the default weight), not Bolt's
/// uppercase `Label` role (`design/system.md` > Section label, rule 6).
const SECTION_LABEL_SIZE: f32 = 11.0;
/// The line heights of the panel's text, from the artboard's `05` panel: the
/// design sets them, so the rows keep its rhythm instead of the text engine's
/// default leading, which is three pixels taller per row.
const SECTION_LABEL_LINE: f32 = 18.0;
const PATH_LINE: f32 = 16.0;
const NAME_LINE: f32 = 18.0;
const SIZE_LINE: f32 = 20.0;
const TEXT_LINE: f32 = 16.0;

/// One line of "Worth a look": where it is, how much it holds and why it is
/// listed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Found {
    pub(crate) path: PathBuf,
    pub(crate) bytes: u64,
    pub(crate) finding: Finding,
    /// The line's title, as the panel heads the row.
    pub(crate) line: String,
}

/// The largest findings under the analysis root.
pub(crate) fn findings(tree: &UsageTree, now: SystemTime) -> Vec<Found> {
    insights::worth_a_look(tree, now, FINDINGS_LIMIT)
        .into_iter()
        .map(|candidate| Found {
            path: tree.path_of(candidate.id),
            bytes: candidate.bytes,
            finding: candidate.finding,
            line: finding_line(candidate.finding),
        })
        .collect()
}

/// The title of one finding: the reason itself for reclaimable space.
pub(crate) fn finding_line(finding: Finding) -> String {
    match finding {
        Finding::Reclaimable(reason) => reason.label().to_owned(),
        Finding::GitWorktree { age_days } => format!("Worktree, {age_days} days idle"),
        Finding::StaleExperiment { age_days } => format!("Untouched {age_days} days"),
    }
}

/// What the findings list says in place of the findings while there is no
/// tree: the list's standing measuring note (the same words the empty list and
/// the Rings hole use), or that the walk stopped before anything could be
/// checked.
pub(crate) const MEASURING_NOTE: &str = "Measuring\u{2026}";
pub(crate) const STOPPED_NOTE: &str = "Not checked: the walk stopped before it ended.";

/// The line the findings list shows instead of the findings, when there are
/// none to show yet.
pub(crate) fn findings_note(session: &UsageSession) -> Option<&'static str> {
    match &session.phase {
        Phase::Walking(_) => Some(MEASURING_NOTE),
        Phase::Stopped(_) => Some(STOPPED_NOTE),
        _ => None,
    }
}

/// What the selection block says about one entry.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Selection {
    pub(crate) path: PathBuf,
    pub(crate) name: String,
    pub(crate) kind: Kind,
    pub(crate) bytes: u64,
    /// The share of the analysis root, 0 to 1.
    pub(crate) share: f32,
    pub(crate) items: u64,
    pub(crate) modified: Option<SystemTime>,
    /// Why the space at or below the selection can be had back, and how much
    /// the topmost folder of that kind holds.
    pub(crate) reclaim: Option<(Reclaim, u64, String)>,
}

/// The facts of the selection: the selected entry, or the folder the view
/// shows when nothing is selected.
pub(crate) fn selection(
    tree: &UsageTree,
    analysis_root: &Path,
    shown: &Path,
    selected: Option<&Path>,
) -> Option<Selection> {
    let path = selected.unwrap_or(shown);
    let root_total = tree.total(tree.find(analysis_root).unwrap_or(UsageTree::ROOT));
    let share = |bytes: u64| {
        if root_total == 0 {
            0.0
        } else {
            (bytes as f64 / root_total as f64).min(1.0) as f32
        }
    };
    if let Some(id) = tree.find(path) {
        let bytes = tree.total(id);
        return Some(Selection {
            path: path.to_path_buf(),
            name: tree.name_of(id).to_string_lossy().into_owned(),
            kind: classify::kind(tree, id),
            bytes,
            share: share(bytes),
            items: tree.item_count(id),
            modified: tree.modified(id),
            reclaim: reclaim_owner(tree, id).map(|(owner, reason)| {
                (
                    reason,
                    tree.total(owner),
                    tree.name_of(owner).to_string_lossy().into_owned(),
                )
            }),
        });
    }
    // A file or a folder's folded bucket: the row names it.
    let parent = tree.find(path.parent()?)?;
    let row = tree
        .rows(parent)
        .into_iter()
        .find(|row| row.path == path && row.is_real())?;
    Some(Selection {
        path: path.to_path_buf(),
        kind: classify::kind_of_file(&row.name, classify::kind(tree, parent)),
        name: row.name.to_string_lossy().into_owned(),
        bytes: row.bytes,
        share: share(row.bytes),
        items: row.items,
        modified: None,
        reclaim: classify::reclaim(tree, parent).map(|reason| {
            (
                reason,
                tree.total(parent),
                tree.name_of(parent).to_string_lossy().into_owned(),
            )
        }),
    })
}

/// The topmost folder at or above `id` whose space can be had back, and why.
fn reclaim_owner(tree: &UsageTree, id: NodeId) -> Option<(NodeId, Reclaim)> {
    let reason = classify::reclaim(tree, id)?;
    let mut owner = id;
    let mut at = id;
    while let Some(parent) = tree.parent_of(at) {
        if classify::reclaim(tree, parent) != Some(reason) {
            break;
        }
        owner = parent;
        at = parent;
    }
    Some((owner, reason))
}

/// The findings column beside the treemap.
pub(crate) fn render(
    this: &Explorer,
    session: &UsageSession,
    weak: &WeakEntity<Explorer>,
    cx: &mut Context<Explorer>,
) -> Stateful<gpui::Div> {
    let colors = bolt::colors(cx);
    let mut panel = div()
        .id("explorer-usage-panel")
        .flex_none()
        .w(px(PANEL_WIDTH))
        .min_h_0()
        .p(px(PANEL_PADDING))
        .flex()
        .flex_col()
        .gap(px(PANEL_PADDING))
        .overflow_hidden()
        .border_l_1()
        .border_color(colors.line);
    panel = panel.child(selection_block(session, cx));
    panel = panel.child(findings_block(this, session, weak, cx));
    panel.child(marked_block(this, session, cx))
}

/// The section label of the design: the sidebar's sentence-case label,
/// drawn through Bolt's text role machinery.
fn section(text: &'static str, cx: &mut Context<Explorer>) -> gpui::AnyElement {
    let colors = bolt::colors(cx);
    div()
        .flex_none()
        .line_height(px(SECTION_LABEL_LINE))
        .child(
            Text::new(TextVariant::Body, text)
                .font_size(px(SECTION_LABEL_SIZE))
                .font_weight(gpui::FontWeight::NORMAL)
                .text_color(colors.muted),
        )
        .into_any_element()
}

fn selection_block(session: &UsageSession, cx: &mut Context<Explorer>) -> gpui::AnyElement {
    let colors = bolt::colors(cx);
    let Some(tree) = session.tree() else {
        return div().into_any_element();
    };
    let Some(facts) = selection(
        tree,
        &session.analysis_root,
        &session.shown,
        session.selected.as_deref(),
    ) else {
        return div().into_any_element();
    };
    let mono = bolt::fonts::editor_family(cx);
    let mut block = div()
        .id("explorer-usage-panel-selection")
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(section("Selection", cx))
        .child(
            div()
                .full_text(
                    "explorer-usage-panel-selection-path",
                    session.relative(&facts.path),
                )
                .font_family(mono.clone())
                .text_size(px(12.0))
                .line_height(px(PATH_LINE))
                .text_color(colors.muted)
                .truncate()
                .child(session.relative(&facts.path)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .line_height(px(NAME_LINE))
                .child(
                    div()
                        .full_text("explorer-usage-panel-selection-name", facts.name.clone())
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(13.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(colors.strong)
                        .child(facts.name.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .text_size(px(12.0))
                        .text_color(colors.muted)
                        .child(
                            div()
                                .flex_none()
                                .w(px(SWATCH))
                                .h(px(SWATCH))
                                .bg(kind_fill(facts.kind, 1, cx)),
                        )
                        .child(facts.kind.label()),
                ),
        )
        .child(
            div()
                .flex()
                .items_baseline()
                .gap(px(10.0))
                .line_height(px(SIZE_LINE))
                .child(
                    div()
                        .font_family(mono.clone())
                        .text_size(px(16.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(colors.strong)
                        .child(format_bytes(facts.bytes)),
                )
                .child(
                    div()
                        .font_family(mono.clone())
                        .text_size(px(12.0))
                        .text_color(colors.muted)
                        .child(format!("{:.1}% of the analysis", facts.share * 100.0)),
                ),
        );
    let fact = |label: &'static str, value: String| {
        div()
            .flex()
            .items_baseline()
            .gap(px(10.0))
            .line_height(px(TEXT_LINE))
            .child(
                div()
                    .flex_1()
                    .text_size(px(12.0))
                    .text_color(colors.muted)
                    .child(label),
            )
            .child(
                div()
                    .flex_none()
                    .font_family(mono.clone())
                    .text_size(px(12.0))
                    .text_color(colors.foreground)
                    .child(value),
            )
    };
    block = block.child(
        div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(fact("Items", facts.items.to_string()))
            .child(fact(
                "Last modified",
                format_modified(facts.modified, &chrono::Local::now()),
            ))
            .child(fact(
                "Regenerable",
                match &facts.reclaim {
                    Some((_, bytes, name)) => format!("{} in {}", format_bytes(*bytes), name),
                    None => "\u{2014}".to_owned(),
                },
            )),
    );
    block.into_any_element()
}

fn findings_block(
    this: &Explorer,
    session: &UsageSession,
    weak: &WeakEntity<Explorer>,
    cx: &mut Context<Explorer>,
) -> gpui::AnyElement {
    let colors = bolt::colors(cx);
    let mono = bolt::fonts::editor_family(cx);
    let mut list = div()
        .id("explorer-usage-panel-findings")
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .overflow_hidden()
        .child(section("Worth a look", cx));
    if let Some(note) = findings_note(session) {
        list = list.child(
            div()
                .text_size(px(12.0))
                .text_color(colors.muted)
                .child(note),
        );
        return list.into_any_element();
    }
    if session.findings.is_empty() {
        list = list.child(
            div()
                .text_size(px(12.0))
                .text_color(colors.muted)
                .child("Nothing stands out: no regenerable folder, no stale worktree."),
        );
        return list.into_any_element();
    }
    for found in &session.findings {
        let weak = weak.clone();
        let path = found.path.clone();
        let bytes = found.bytes;
        let checked = session.is_marked(&path);
        let relative = session.relative(&path);
        list = list.child(
            div()
                .id(gpui::ElementId::Name(
                    format!("explorer-usage-finding-{relative}").into(),
                ))
                .flex()
                .gap(px(8.0))
                .items_start()
                .py(px(6.0))
                .border_b_1()
                .border_color(colors.row_divider)
                .child(
                    Checkbox::new(gpui::ElementId::Name(
                        format!("explorer-usage-finding-box-{relative}").into(),
                    ))
                    .checked(checked)
                    .aria_label(format!("Mark {}", found.path.to_string_lossy()))
                    .on_click(move |checked: &bool, _window, cx| {
                        let on = *checked;
                        if let Err(error) = weak.update(cx, |this, cx| {
                            this.usage_set_mark(&path, bytes, on, cx);
                        }) {
                            log::debug!("the panel outlived its explorer: {error}");
                        }
                    }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .flex()
                                .items_baseline()
                                .gap(px(8.0))
                                .line_height(px(TEXT_LINE))
                                .child(
                                    div()
                                        .full_text(
                                            gpui::ElementId::Name(
                                                format!("explorer-usage-finding-line-{relative}")
                                                    .into(),
                                            ),
                                            found.line.clone(),
                                        )
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(12.0))
                                        .text_color(colors.muted)
                                        .child(found.line.clone()),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .font_family(mono.clone())
                                        .text_size(px(12.0))
                                        .text_color(colors.strong)
                                        .child(format_bytes(found.bytes)),
                                ),
                        )
                        .child(
                            div()
                                .full_text(
                                    gpui::ElementId::Name(
                                        format!("explorer-usage-finding-path-{relative}").into(),
                                    ),
                                    relative.clone(),
                                )
                                .font_family(mono.clone())
                                .text_size(px(12.0))
                                .line_height(px(TEXT_LINE))
                                .text_color(colors.foreground)
                                .truncate()
                                .child(relative),
                        ),
                ),
        );
    }
    let _ = this;
    list.into_any_element()
}

fn marked_block(
    this: &Explorer,
    session: &UsageSession,
    cx: &mut Context<Explorer>,
) -> gpui::AnyElement {
    let colors = bolt::colors(cx);
    let mono = bolt::fonts::editor_family(cx);
    let summary = session.marked_summary();
    let projection = session.projection();
    let total = session.volume_total;
    // How much of the volume the analysis sits on is in use. Bolt's `Progress`
    // is the documented meter: a 4 px track of tint at 25 % and one tint fill,
    // with the numbers beside it rather than on it (rule 10).
    let used = match (total, projection.free) {
        (Some(total), Some(free)) if total > 0 => {
            ((total - free.min(total)) as f64 / total as f64) as f32
        }
        _ => 0.0,
    };
    let meter = Progress::new("explorer-usage-panel-meter", used)
        .label(format!("{:.0}% of the volume in use", used * 100.0));
    let folder_word = if summary.count == 1 {
        "folder"
    } else {
        "folders"
    };
    let mut footer = div()
        .id("explorer-usage-panel-marked")
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .pt(px(12.0))
        .border_t_1()
        .border_color(colors.line)
        .child(section("Marked", cx))
        .child(
            div()
                .flex()
                .items_baseline()
                .gap(px(10.0))
                .line_height(px(TEXT_LINE))
                .text_size(px(12.0))
                .text_color(colors.muted)
                .child(format!("{} {folder_word}", summary.count))
                .child(
                    div()
                        .ml_auto()
                        .font_family(mono.clone())
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(colors.strong)
                        .child(format_bytes(summary.bytes)),
                ),
        )
        .child(meter)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .line_height(px(TEXT_LINE))
                .font_family(mono.clone())
                .text_size(px(12.0))
                .text_color(colors.muted)
                .child(match projection.free {
                    Some(free) => format!("{} free", format_bytes(free)),
                    None => "free space not read".to_owned(),
                })
                .child(match projection.after {
                    Some(after) => format!(
                        "{} after removing {}",
                        format_bytes(after),
                        format_bytes(projection.marked)
                    ),
                    None => format!("{} marked", format_bytes(projection.marked)),
                }),
        );
    if summary.elsewhere > 0 {
        footer = footer.child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .line_height(px(TEXT_LINE))
                .text_size(px(11.0))
                .font_family(mono.clone())
                .text_color(colors.warning)
                .child(
                    Icon::new(icon(gpui_kit_assets::IconName::TriangleAlert))
                        .size(px(12.0))
                        .color(colors.warning),
                )
                .child(format!(
                    "{} elsewhere, not counted",
                    format_bytes(summary.elsewhere_bytes)
                )),
        );
    }
    let mut review = Button::new("explorer-usage-review", "Review\u{2026}").primary();
    if !session.review_ready() {
        review = review.disabled(true);
    } else {
        review = review.on_click(cx.listener(|this, _event, _window, cx| {
            this.usage_open_review(cx);
        }));
    }
    footer = footer.child(review).child(
        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .text_size(px(12.0))
            .text_color(colors.warning)
            .child(
                Icon::new(icon(gpui_kit_assets::IconName::TriangleAlert))
                    .size(px(12.0))
                    .color(colors.warning),
            )
            .child("freed space is an estimate"),
    );
    let _ = (this, Spacing::MD, &mut *cx);
    footer.into_any_element()
}

/// The wash of a marked row: the selection wash of the design's row rule.
pub(crate) fn selection_wash(cx: &mut Context<Explorer>) -> Hsla {
    ChromeColors::tint(cx.theme()).opacity(0.12)
}
