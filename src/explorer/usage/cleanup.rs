//! The Cleanup tab: the folders the cleanup finder recognises, grouped by why
//! their space can be had back, with a checkbox per folder and per group.
//!
//! The groups are [`fileflux::core::insights::cleanup_candidates`]' work,
//! worked out once when an analysis finishes; this module turns them into rows
//! (a folder's path below the analysis root, the project marker that makes it
//! safe to remove, its item count, age and size) and draws the table the
//! artboard `06-cleanup-tab` shows.
//!
//! The group checkbox is the one control Bolt does not carry: its `Checkbox`
//! has no mixed state, so `design/system.md` derives `GroupCheckbox` from it --
//! Bolt's 16 px `KEYCAP` box, its unchecked ring and its checked accent fill
//! with the check glyph, plus a `--tint` wash, ring and dash for "some folders
//! of this group are marked". The rows themselves use Bolt's `Checkbox`.

use std::path::PathBuf;
use std::time::SystemTime;

use bolt::controls::Checkbox;
use bolt::primitives::{Chamfer, ChamferRing, Icon};
use bolt::tokens::{ChamferCut, ChromeColors, Fields};
use fileflux::core::classify::Reclaim;
use fileflux::core::insights;
use fileflux::core::places::format_bytes;
use fileflux::core::usage::UsageTree;
use gpui::{
    App, Context, ParentElement, PathBuilder, Stateful, Styled, WeakEntity, div, point, prelude::*,
    px,
};
use gpui_component::ActiveTheme;
use gpui_component::scroll::ScrollableElement as _;

use super::session::UsageSession;
use super::tip::FullText as _;
use crate::explorer::util::format_modified;
use crate::explorer::view::Explorer;

/// The heights of a group row and of a folder row.
const GROUP_HEIGHT: f32 = 34.0;
const ROW_HEIGHT: f32 = 28.0;
/// The widths of the columns right of the folder name.
const CHECK_WIDTH: f32 = 40.0;
const HINT_WIDTH: f32 = 180.0;
const ITEMS_WIDTH: f32 = 96.0;
const MODIFIED_WIDTH: f32 = 126.0;
const SIZE_WIDTH: f32 = 116.0;
const CELL_PADDING: f32 = 12.0;
/// How many folders of a group are listed before the rest are counted.
const GROUP_ROWS: usize = 3;

/// One reclaimable folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CleanupFolderRow {
    pub(crate) path: PathBuf,
    pub(crate) bytes: u64,
    pub(crate) items: u64,
    pub(crate) modified: Option<SystemTime>,
    /// Why removing it is safe: the project marker beside it, or none.
    pub(crate) hint: String,
}

/// Every folder the finder found for one reason.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CleanupGroupRow {
    pub(crate) reclaim: Reclaim,
    pub(crate) label: &'static str,
    pub(crate) note: &'static str,
    pub(crate) folders: Vec<CleanupFolderRow>,
    pub(crate) total: u64,
    pub(crate) items: u64,
}

impl CleanupGroupRow {
    /// What the space comes back with, as the group's safety note.
    pub(crate) fn note(&self) -> &'static str {
        self.note
    }
}

/// The cleanup groups of a finished analysis, largest first.
pub(crate) fn groups(tree: &UsageTree) -> Vec<CleanupGroupRow> {
    insights::cleanup_candidates(tree)
        .into_iter()
        .map(|group| {
            let folders: Vec<CleanupFolderRow> = group
                .folders
                .iter()
                .map(|folder| CleanupFolderRow {
                    path: tree.path_of(folder.id),
                    bytes: folder.bytes,
                    items: tree.item_count(folder.id),
                    modified: tree.modified(folder.id),
                    hint: marker_hint(tree, folder.id),
                })
                .collect();
            let items = folders.iter().map(|folder| folder.items).sum();
            CleanupGroupRow {
                reclaim: group.reclaim,
                label: group.reclaim.label(),
                note: group.reclaim.note(),
                folders,
                total: group.total,
                items,
            }
        })
        .collect()
}

/// The marker that makes a folder safe to remove: the manifest beside it that
/// puts it back, which the analysis recorded during the walk (see
/// [`fileflux::core::usage::MARKER_NAMES`]).
fn marker_hint(tree: &UsageTree, folder: fileflux::core::usage::NodeId) -> String {
    let Some(parent) = tree.parent_of(folder) else {
        return "no project marker".to_owned();
    };
    let markers: &[&str] = match insights_reclaim_hint(tree, folder) {
        Some(markers) => markers,
        None => return "no project marker".to_owned(),
    };
    markers
        .iter()
        .find(|marker| tree.has_entry(parent, marker))
        .map_or_else(
            || "no project marker".to_owned(),
            |marker| format!("beside {marker}"),
        )
}

/// The manifests that regenerate the folder's contents, for the reasons where
/// the project itself says so.
fn insights_reclaim_hint(
    tree: &UsageTree,
    folder: fileflux::core::usage::NodeId,
) -> Option<&'static [&'static str]> {
    match fileflux::core::classify::reclaim(tree, folder)? {
        Reclaim::NodeModules => Some(&["package.json", "yarn.lock", "pnpm-lock.yaml"]),
        Reclaim::CargoTarget => Some(&["Cargo.toml"]),
        Reclaim::BuildOutput => Some(&[
            "CMakeLists.txt",
            "Makefile",
            "go.mod",
            "pom.xml",
            "build.gradle",
            "build.gradle.kts",
            "meson.build",
            "build.zig",
            "mix.exs",
            "pubspec.yaml",
            "composer.json",
            "Gemfile",
            "Package.swift",
        ]),
        Reclaim::PythonVenv => Some(&["pyproject.toml", "setup.py", "requirements.txt"]),
        _ => None,
    }
}

/// The Cleanup tab: one table of groups and their folders.
pub(crate) fn render(
    this: &Explorer,
    session: &UsageSession,
    weak: &WeakEntity<Explorer>,
    cx: &mut Context<Explorer>,
) -> Stateful<gpui::Div> {
    let colors = bolt::colors(cx);
    let mono = bolt::fonts::editor_family(cx);
    let header = |width: f32, label: String, right: bool| {
        div()
            .flex_none()
            .w(px(width))
            .px(px(CELL_PADDING))
            .when(right, |div| div.text_right())
            .child(label)
    };
    let mut table = div()
        .id("explorer-usage-cleanup")
        .flex_1()
        .min_h_0()
        .min_w_0()
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(
            div()
                .id("explorer-usage-cleanup-head")
                .flex_none()
                .h(px(34.0))
                .flex()
                .items_center()
                .border_b_1()
                .border_color(colors.line)
                .text_size(px(12.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(colors.muted)
                .child(div().flex_none().w(px(CHECK_WIDTH)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .px(px(CELL_PADDING))
                        .child("Folder"),
                )
                .child(header(HINT_WIDTH, "Project marker".to_owned(), false))
                .child(header(ITEMS_WIDTH, "Items".to_owned(), true))
                .child(header(MODIFIED_WIDTH, "Last modified".to_owned(), true))
                .child(header(SIZE_WIDTH, "Size on disk".to_owned(), true)),
        );
    if session.cleanup.is_empty() {
        table = table.justify_center().items_center().child(
            div()
                .id("explorer-usage-cleanup-empty")
                .text_color(colors.muted)
                .child("Nothing to clean up here: no build output, dependency folder or cache."),
        );
        return table;
    }
    let mut rows = div()
        .id("explorer-usage-cleanup-rows")
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .overflow_y_scrollbar();
    for (group_index, group) in session.cleanup.iter().enumerate() {
        let marked = group
            .folders
            .iter()
            .filter(|folder| session.is_marked(&folder.path))
            .count();
        let state = check_state(marked, group.folders.len());
        let weak_for_group = weak.clone();
        let paths: Vec<(PathBuf, u64)> = group
            .folders
            .iter()
            .map(|folder| (folder.path.clone(), folder.bytes))
            .collect();
        rows = rows.child(
            div()
                .id(gpui::ElementId::Name(
                    format!("explorer-usage-cleanup-group-{group_index}").into(),
                ))
                .flex_none()
                .h(px(GROUP_HEIGHT))
                .flex()
                .items_center()
                .border_t_1()
                .border_b_1()
                .border_color(colors.line)
                .child(
                    div()
                        .flex_none()
                        .w(px(CHECK_WIDTH))
                        .pl(px(CELL_PADDING))
                        .child(mark_box(state, cx).on_click(move |_event, _window, cx| {
                            let on = state != CheckState::On;
                            if let Err(error) = weak_for_group.update(cx, |this, cx| {
                                for (path, bytes) in &paths {
                                    this.usage_set_mark(path, *bytes, on, cx);
                                }
                            }) {
                                log::debug!("the cleanup tab outlived its explorer: {error}");
                            }
                        })),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_baseline()
                        .gap(px(8.0))
                        .px(px(CELL_PADDING))
                        .text_size(px(13.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(colors.strong)
                        .child(group.label)
                        .child(
                            div()
                                .flex_none()
                                .font_family(mono.clone())
                                .text_size(px(12.0))
                                .font_weight(gpui::FontWeight::NORMAL)
                                .child(format!(
                                    "{} {}",
                                    group.folders.len(),
                                    if group.folders.len() == 1 {
                                        "folder"
                                    } else {
                                        "folders"
                                    }
                                )),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_size(px(12.0))
                                .font_weight(gpui::FontWeight::NORMAL)
                                .text_color(colors.muted)
                                .child(group.note()),
                        ),
                )
                .child(header(HINT_WIDTH, String::new(), false))
                .child(header(ITEMS_WIDTH, group.items.to_string(), true))
                .child(header(MODIFIED_WIDTH, String::new(), true))
                .child(
                    div()
                        .flex_none()
                        .w(px(SIZE_WIDTH))
                        .px(px(CELL_PADDING))
                        .text_right()
                        .font_family(mono.clone())
                        .text_size(px(12.0))
                        .text_color(colors.strong)
                        .child(format_bytes(group.total)),
                ),
        );
        for folder in group.folders.iter().take(GROUP_ROWS) {
            let weak_for_row = weak.clone();
            let path = folder.path.clone();
            let bytes = folder.bytes;
            let checked = session.is_marked(&path);
            let relative = session.relative(&path);
            let row = div()
                .id(gpui::ElementId::Name(
                    format!("explorer-usage-cleanup-row-{relative}").into(),
                ))
                .flex_none()
                .h(px(ROW_HEIGHT))
                .flex()
                .items_center()
                .border_b_1()
                .border_color(colors.row_divider)
                .when(checked, |row| row.bg(super::panel::selection_wash(cx)))
                .child(
                    div()
                        .flex_none()
                        .w(px(CHECK_WIDTH))
                        .pl(px(CELL_PADDING))
                        .child(
                            Checkbox::new(gpui::ElementId::Name(
                                format!("explorer-usage-cleanup-box-{relative}").into(),
                            ))
                            .checked(checked)
                            .aria_label(format!("Mark {}", folder.path.to_string_lossy()))
                            .on_click(
                                move |checked: &bool, _window, cx| {
                                    let on = *checked;
                                    if let Err(error) = weak_for_row.update(cx, |this, cx| {
                                        this.usage_set_mark(&path, bytes, on, cx);
                                    }) {
                                        log::debug!(
                                            "the cleanup tab outlived its explorer: {error}"
                                        );
                                    }
                                },
                            ),
                        ),
                )
                .child(
                    div()
                        .full_text(
                            gpui::ElementId::Name(
                                format!("explorer-usage-cleanup-path-{relative}").into(),
                            ),
                            relative.clone(),
                        )
                        .flex_1()
                        .min_w_0()
                        .px(px(CELL_PADDING))
                        .truncate()
                        .font_family(mono.clone())
                        .text_size(px(12.0))
                        .text_color(if checked {
                            colors.strong
                        } else {
                            colors.foreground
                        })
                        .child(relative.clone()),
                )
                .child(
                    div()
                        .full_text(
                            gpui::ElementId::Name(
                                format!("explorer-usage-cleanup-hint-{relative}").into(),
                            ),
                            folder.hint.clone(),
                        )
                        .flex_none()
                        .w(px(HINT_WIDTH))
                        .px(px(CELL_PADDING))
                        .truncate()
                        .text_size(px(12.0))
                        .text_color(colors.muted)
                        .child(folder.hint.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .w(px(ITEMS_WIDTH))
                        .px(px(CELL_PADDING))
                        .text_right()
                        .font_family(mono.clone())
                        .text_size(px(12.0))
                        .text_color(colors.muted)
                        .child(folder.items.to_string()),
                )
                .child(
                    div()
                        .flex_none()
                        .w(px(MODIFIED_WIDTH))
                        .px(px(CELL_PADDING))
                        .text_right()
                        .font_family(mono.clone())
                        .text_size(px(12.0))
                        .text_color(colors.muted)
                        .child(format_modified(folder.modified, &chrono::Local::now())),
                )
                .child(
                    div()
                        .flex_none()
                        .w(px(SIZE_WIDTH))
                        .px(px(CELL_PADDING))
                        .text_right()
                        .font_family(mono.clone())
                        .text_size(px(12.0))
                        .text_color(colors.strong)
                        .child(format_bytes(folder.bytes)),
                );
            rows = rows.child(row);
        }
        if group.folders.len() > GROUP_ROWS {
            let more: u64 = group
                .folders
                .iter()
                .skip(GROUP_ROWS)
                .map(|folder| folder.bytes)
                .sum();
            rows = rows.child(
                div()
                    .flex_none()
                    .h(px(ROW_HEIGHT))
                    .flex()
                    .items_center()
                    .text_size(px(12.0))
                    .text_color(colors.muted)
                    .child(div().flex_none().w(px(CHECK_WIDTH)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .pl(px(CHECK_WIDTH + CELL_PADDING))
                            .font_family(mono.clone())
                            .child(format!(
                                "{} more folders in this group \u{b7} {}",
                                group.folders.len() - GROUP_ROWS,
                                format_bytes(more)
                            )),
                    ),
            );
        }
    }
    let _ = this;
    table.child(rows)
}

/// The three states of a group's checkbox.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CheckState {
    Off,
    On,
    Mixed,
}

/// The state a group's box shows: nothing marked, every folder marked, or the
/// mixed state in between (which Bolt's `Checkbox` cannot draw).
fn check_state(marked: usize, folders: usize) -> CheckState {
    match marked {
        0 => CheckState::Off,
        marked if marked >= folders => CheckState::On,
        _ => CheckState::Mixed,
    }
}

/// The wash of the mixed state: the selection wash, as `GroupCheckbox` in
/// `design/system.md` documents it.
const MIXED_WASH: f32 = 0.12;

/// The group checkbox: Bolt's keycap box with the mixed state Bolt's `Checkbox`
/// does not draw (`design/system.md` > GroupCheckbox).
///
/// The box is `Checkbox`'s own geometry and colours: the 16 px `KEYCAP` cut, an
/// inset 1.5 px `theme.input` ring when off, the `theme.primary` fill and the
/// 12 px check glyph in `theme.primary_foreground` when on. Mixed -- some
/// folders of the group marked -- adds the derived state: the tint wash, a 1 px
/// tint ring and a 1.5 px tint dash.
fn mark_box(state: CheckState, cx: &App) -> Stateful<gpui::Div> {
    let on_accent = cx.theme().primary_foreground;
    div()
        .id("explorer-usage-group-box")
        .relative()
        .flex_none()
        .size(Fields::CHECKBOX_SIZE)
        .cursor_pointer()
        .child(
            gpui::canvas(
                move |bounds, _window, _cx| bounds,
                move |bounds, _state, window, cx| {
                    let theme = cx.theme();
                    let tint = ChromeColors::tint(theme);
                    let (box_shape, fill) = match state {
                        CheckState::Off => (
                            Chamfer::new(ChamferCut::KEYCAP)
                                .ring(ChamferRing::outline(theme.input)),
                            gpui::transparent_black(),
                        ),
                        CheckState::Mixed => (
                            Chamfer::new(ChamferCut::KEYCAP)
                                .fill(tint.opacity(MIXED_WASH))
                                .ring(ChamferRing {
                                    color: tint,
                                    thickness: px(1.0),
                                    offset: px(-1.0),
                                    focus_visible: false,
                                }),
                            tint.opacity(MIXED_WASH),
                        ),
                        CheckState::On => (
                            Chamfer::new(ChamferCut::KEYCAP).fill(theme.primary),
                            theme.primary,
                        ),
                    };
                    box_shape.paint(bounds, fill, window);
                    if state != CheckState::Mixed {
                        return;
                    }
                    let (x, y) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
                    let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                    let mut dash = PathBuilder::stroke(px(1.5));
                    dash.move_to(point(px(x + w * 0.25), px(y + h / 2.0)));
                    dash.line_to(point(px(x + w * 0.75), px(y + h / 2.0)));
                    if let Ok(path) = dash.build() {
                        window.paint_path(path, tint);
                    }
                },
            )
            .size_full(),
        )
        .when(state == CheckState::On, |box_| {
            box_.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        Icon::new(gpui_component::IconName::Check)
                            .size(Fields::CHECK_MARK)
                            .color(on_accent),
                    ),
            )
        })
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::indexing_slicing, clippy::panic)]
mod tests {
    use super::{CheckState, check_state};

    #[test]
    fn a_group_box_says_off_on_or_mixed() {
        assert_eq!(check_state(0, 3), CheckState::Off);
        assert_eq!(check_state(3, 3), CheckState::On);
        assert_eq!(check_state(1, 3), CheckState::Mixed);
        assert_eq!(check_state(2, 3), CheckState::Mixed);
        // A group of one marked folder is checked, not mixed: the dash means
        // "some of them", which one out of one is not.
        assert_eq!(check_state(1, 1), CheckState::On);
        // A stale count never reads as mixed either.
        assert_eq!(check_state(4, 3), CheckState::On);
    }
}
