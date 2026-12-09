//! The Cleanup tab: the folders the cleanup finder recognises, grouped by why
//! their space can be had back, with a checkbox per folder and per group.
//!
//! The groups are [`fileflux::core::insights::cleanup_candidates`]' work,
//! worked out once when an analysis finishes; while the walk runs they are
//! built from the candidates it streams ([`streamed_groups`]), each listed
//! with its final size when its own subtree is measured, and the finished list
//! replaces them. This module turns both into rows (a folder's path below the
//! analysis root, the project marker that makes it safe to remove, its item
//! count, age and size) and draws the table the artboards `06-cleanup-tab` and
//! `08-cleanup-measuring` show. Every folder of every group is a line of one
//! virtualized list: nothing is folded away.
//!
//! The group checkbox is the one control Bolt does not carry: its `Checkbox`
//! has no mixed state, so `design/system.md` derives `GroupCheckbox` from it --
//! Bolt's 16 px `KEYCAP` box, its unchecked ring and its checked accent fill
//! with the check glyph, plus a `--tint` wash, ring and dash for "some folders
//! of this group are marked". The rows themselves use Bolt's `Checkbox`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use bolt::controls::Checkbox;
use bolt::primitives::{Chamfer, ChamferRing, Icon, Progress};
use bolt::tokens::{ChamferCut, ChromeColors, Fields};
use fileflux::core::classify::Reclaim;
use fileflux::core::insights;
use fileflux::core::places::format_bytes;
use fileflux::core::usage::{StreamedCandidate, UsageTree};
use gpui::{
    App, Context, ParentElement, PathBuilder, Stateful, Styled, WeakEntity, div, point, prelude::*,
    px,
};
use gpui_component::ActiveTheme;

use super::session::{UsageSession, relative_path};
use super::tip::FullText as _;
use crate::explorer::scale;
use crate::explorer::util::format_modified;
use crate::explorer::view::Explorer;

/// The height of every row of the list, group headers included: Bolt's `Grid`
/// row. A virtualized list needs one height, so the two kinds of row differ in
/// surface, weight and indent, not in size.
const ROW_HEIGHT: f32 = 31.0;
/// The widths of the columns right of the folder name.
const CHECK_WIDTH: f32 = 40.0;
const HINT_WIDTH: f32 = 180.0;
const ITEMS_WIDTH: f32 = 96.0;
const MODIFIED_WIDTH: f32 = 126.0;
const SIZE_WIDTH: f32 = 116.0;
const CELL_PADDING: f32 = 12.0;
/// How far a folder row sits right of its group header: one cell padding.
const INDENT: f32 = CELL_PADDING;
/// The chevron cell before a group's label: the Ranked list's `LEAD_WIDTH`.
const CHEVRON_CELL: f32 = 14.0;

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
                .map(|folder| {
                    let parent = tree.parent_of(folder.id);
                    CleanupFolderRow {
                        path: tree.path_of(folder.id),
                        bytes: folder.bytes,
                        items: tree.item_count(folder.id),
                        modified: tree.modified(folder.id),
                        hint: marker_hint(group.reclaim, |marker| {
                            parent.is_some_and(|parent| tree.has_entry(parent, marker))
                        }),
                    }
                })
                .collect();
            group_row(group.reclaim, folders)
        })
        .collect()
}

/// The cleanup groups of the folders a running walk has finished, ranked as
/// [`groups`] ranks the finished ones: groups by their total, folders by their
/// size (ties by path, so a tick never shuffles equal folders).
pub(crate) fn streamed_groups(candidates: &[StreamedCandidate]) -> Vec<CleanupGroupRow> {
    let mut found: BTreeMap<Reclaim, Vec<CleanupFolderRow>> = BTreeMap::new();
    for candidate in candidates {
        found
            .entry(candidate.reclaim)
            .or_default()
            .push(CleanupFolderRow {
                path: candidate.path.clone(),
                bytes: candidate.bytes,
                items: candidate.items,
                modified: candidate.modified,
                hint: marker_hint(candidate.reclaim, |marker| candidate.has_beside(marker)),
            });
    }
    let mut groups: Vec<CleanupGroupRow> = found
        .into_iter()
        .map(|(reclaim, mut folders)| {
            folders.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
            group_row(reclaim, folders)
        })
        .collect();
    // Equally large groups keep the declaration order of the reasons.
    groups.sort_by_key(|group| std::cmp::Reverse(group.total));
    groups
}

/// A group of `folders`, which are already in the order the table lists them.
fn group_row(reclaim: Reclaim, folders: Vec<CleanupFolderRow>) -> CleanupGroupRow {
    CleanupGroupRow {
        reclaim,
        label: reclaim.label(),
        note: reclaim.note(),
        total: folders.iter().map(|folder| folder.bytes).sum(),
        items: folders.iter().map(|folder| folder.items).sum(),
        folders,
    }
}

/// The marker that makes a folder safe to remove: the manifest beside it that
/// puts it back, which the analysis recorded during the walk (see
/// [`fileflux::core::usage::MARKER_NAMES`]). `has_beside` answers whether the
/// folder holding the candidate has an entry of that name.
fn marker_hint(reclaim: Reclaim, has_beside: impl Fn(&str) -> bool) -> String {
    const NONE: &str = "no project marker";
    let Some(markers) = reclaim_manifests(reclaim) else {
        return NONE.to_owned();
    };
    markers
        .iter()
        .find(|marker| has_beside(marker))
        .map_or_else(|| NONE.to_owned(), |marker| format!("beside {marker}"))
}

/// The manifests that regenerate the folder's contents, for the reasons where
/// the project itself says so.
fn reclaim_manifests(reclaim: Reclaim) -> Option<&'static [&'static str]> {
    match reclaim {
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

/// One line of the list: a group's header, or one folder of the group above.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Line {
    Group {
        group: usize,
        state: CheckState,
        /// Its folders are not listed: the header is the whole group.
        collapsed: bool,
    },
    Folder {
        group: usize,
        folder: usize,
        checked: bool,
    },
}

/// Every group's header followed by every one of its folders, except the
/// folders of the `collapsed` groups: those are their header alone (which still
/// says how the group's folders are marked).
pub(crate) fn lines(
    groups: &[CleanupGroupRow],
    collapsed: &BTreeSet<Reclaim>,
    is_marked: impl Fn(&Path) -> bool,
) -> Vec<Line> {
    let mut lines = Vec::with_capacity(groups.iter().map(|group| 1 + group.folders.len()).sum());
    for (group, row) in groups.iter().enumerate() {
        let checked: Vec<bool> = row
            .folders
            .iter()
            .map(|folder| is_marked(&folder.path))
            .collect();
        let marked = checked.iter().filter(|checked| **checked).count();
        let is_collapsed = collapsed.contains(&row.reclaim);
        lines.push(Line::Group {
            group,
            state: check_state(marked, row.folders.len()),
            collapsed: is_collapsed,
        });
        if is_collapsed {
            continue;
        }
        lines.extend(
            checked
                .into_iter()
                .enumerate()
                .map(|(folder, checked)| Line::Folder {
                    group,
                    folder,
                    checked,
                }),
        );
    }
    lines
}

/// The Cleanup tab: one table of groups and their folders, the column header
/// above a virtualized list of every group's header and every folder, and while
/// the walk runs the progress line under the list.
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
                .text_size(px(scale::caption(cx)))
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
    let walking = session.is_walking();
    if session.cleanup.is_empty() {
        // A walk with nothing found yet has no empty copy: the header and the
        // progress line say it is still looking.
        table = if walking {
            table.child(div().flex_1().min_h_0())
        } else {
            table.child(
                div()
                    .flex_1()
                    .flex()
                    .justify_center()
                    .items_center()
                    .child(
                        div()
                            .id("explorer-usage-cleanup-empty")
                            .text_color(colors.muted)
                            .child(
                                "Nothing to clean up here: no build output, dependency folder or cache.",
                            ),
                    ),
            )
        };
        return table.children(progress_line(session, cx));
    }
    let groups = Arc::clone(&session.cleanup);
    let lines = Arc::new(lines(&groups, &session.cleanup_collapsed, |path| {
        session.is_marked(path)
    }));
    let root = session.analysis_root.clone();
    let weak = weak.clone();
    let _ = this;
    let count = lines.len();
    let list = gpui::uniform_list(
        "explorer-usage-cleanup-rows",
        count,
        move |range, _window, cx: &mut App| {
            range
                .filter_map(|index| lines.get(index))
                .filter_map(|line| match *line {
                    Line::Group {
                        group,
                        state,
                        collapsed,
                    } => groups
                        .get(group)
                        .map(|row| group_line(group, row, state, collapsed, walking, &weak, cx)),
                    Line::Folder {
                        group,
                        folder,
                        checked,
                    } => groups
                        .get(group)
                        .and_then(|row| row.folders.get(folder))
                        .map(|row| folder_line(row, &root, checked, &weak, cx)),
                })
                .collect::<Vec<_>>()
        },
    )
    .flex_1()
    .min_h_0()
    .track_scroll(&session.cleanup_scroll.clone());
    let _ = mono;
    table.child(list).children(progress_line(session, cx))
}

/// The line under the list while the walk runs: how many of the folder's
/// children are done, as the treemap's own progress line says it (Bolt's
/// `Progress` with the count in mono beside it).
fn progress_line(session: &UsageSession, cx: &mut Context<Explorer>) -> Option<gpui::AnyElement> {
    let (done, total) = session.children_measured()?;
    if total == 0 {
        return None;
    }
    let colors = bolt::colors(cx);
    let label = format!("{done} of {total} measured");
    Some(
        div()
            .id("explorer-usage-cleanup-progress")
            .flex_none()
            .h(px(18.0))
            .my(px(8.0))
            .px(px(CELL_PADDING))
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(
                div().flex_1().min_w_0().child(
                    Progress::new(
                        "explorer-usage-cleanup-progress-bar",
                        done as f32 / total as f32,
                    )
                    .label(label.clone()),
                ),
            )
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

/// A group's header: a raised band between two rules, with the group's
/// checkbox, its label, how many folders it holds, its safety note and, right,
/// its items and its total (which says `so far` while the walk runs).
fn group_line(
    index: usize,
    group: &CleanupGroupRow,
    state: CheckState,
    collapsed: bool,
    walking: bool,
    weak: &WeakEntity<Explorer>,
    cx: &mut App,
) -> gpui::AnyElement {
    let colors = bolt::colors(cx);
    let mono = bolt::fonts::editor_family(cx);
    let weak_for_group = weak.clone();
    let weak_for_toggle = weak.clone();
    let reclaim = group.reclaim;
    let paths: Vec<(PathBuf, u64)> = group
        .folders
        .iter()
        .map(|folder| (folder.path.clone(), folder.bytes))
        .collect();
    let cell = |width: f32| {
        div()
            .flex_none()
            .w(px(width))
            .px(px(CELL_PADDING))
            .text_right()
            .font_family(mono.clone())
            .text_size(px(scale::mono(cx)))
    };
    div()
        .id(gpui::ElementId::Name(
            format!("explorer-usage-cleanup-group-{index}").into(),
        ))
        .flex_none()
        .w_full()
        .h(px(ROW_HEIGHT))
        .flex()
        .items_center()
        .bg(colors.raised)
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
                .id(gpui::ElementId::Name(
                    format!("explorer-usage-cleanup-toggle-{index}").into(),
                ))
                .flex_1()
                .min_w_0()
                .flex()
                .items_baseline()
                .gap(px(8.0))
                .px(px(CELL_PADDING))
                .text_size(px(scale::row(cx)))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(colors.strong)
                .cursor_pointer()
                .on_click(move |_event, _window, cx| {
                    if let Err(error) = weak_for_toggle.update(cx, |this, cx| {
                        this.usage_toggle_cleanup_group(reclaim, cx);
                    }) {
                        log::debug!("the cleanup tab outlived its explorer: {error}");
                    }
                })
                .child(
                    // The Ranked list's row chevron: 12 px, `--muted`, in a
                    // 14 px cell; down while open, right while collapsed.
                    div()
                        .flex_none()
                        .self_center()
                        .w(px(CHEVRON_CELL))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            Icon::new(crate::explorer::icon(if collapsed {
                                gpui_kit_assets::IconName::ChevronRight
                            } else {
                                gpui_kit_assets::IconName::ChevronDown
                            }))
                            .size(px(12.0))
                            .color(colors.muted),
                        ),
                )
                .child(group.label)
                .child(
                    div()
                        .flex_none()
                        .font_family(mono.clone())
                        .text_size(px(scale::mono(cx)))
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
                        .min_w_0()
                        .truncate()
                        .text_size(px(scale::caption(cx)))
                        .font_weight(gpui::FontWeight::NORMAL)
                        .text_color(colors.muted)
                        .child(group.note()),
                ),
        )
        .child(div().flex_none().w(px(HINT_WIDTH)))
        .child(
            cell(ITEMS_WIDTH)
                .text_color(colors.strong)
                .child(group.items.to_string()),
        )
        .child(
            cell(MODIFIED_WIDTH)
                .text_color(colors.muted)
                .child(if walking { "so far" } else { "" }),
        )
        .child(
            cell(SIZE_WIDTH)
                .text_color(colors.strong)
                .child(format_bytes(group.total)),
        )
        .into_any_element()
}

/// One folder of a group: indented under its header, on the panel's own
/// surface, with a checkbox that marks it.
fn folder_line(
    folder: &CleanupFolderRow,
    root: &Path,
    checked: bool,
    weak: &WeakEntity<Explorer>,
    cx: &mut App,
) -> gpui::AnyElement {
    let colors = bolt::colors(cx);
    let mono = bolt::fonts::editor_family(cx);
    let weak_for_row = weak.clone();
    let path = folder.path.clone();
    let bytes = folder.bytes;
    let relative = relative_path(root, &folder.path);
    let cell = |width: f32| {
        div()
            .flex_none()
            .w(px(width))
            .px(px(CELL_PADDING))
            .text_right()
            .font_family(mono.clone())
            .text_size(px(scale::mono(cx)))
    };
    div()
        .id(gpui::ElementId::Name(
            format!("explorer-usage-cleanup-row-{relative}").into(),
        ))
        .flex_none()
        .w_full()
        .h(px(ROW_HEIGHT))
        .flex()
        .items_center()
        .border_b_1()
        .border_color(colors.row_divider)
        .when(checked, |row| row.bg(super::panel::selection_wash(cx)))
        .child(
            div()
                .flex_none()
                .w(px(CHECK_WIDTH + INDENT))
                .pl(px(CELL_PADDING + INDENT))
                .child(
                    Checkbox::new(gpui::ElementId::Name(
                        format!("explorer-usage-cleanup-box-{relative}").into(),
                    ))
                    .checked(checked)
                    .aria_label(format!("Mark {}", folder.path.to_string_lossy()))
                    .on_click(move |checked: &bool, _window, cx| {
                        let on = *checked;
                        if let Err(error) = weak_for_row.update(cx, |this, cx| {
                            this.usage_set_mark(&path, bytes, on, cx);
                        }) {
                            log::debug!("the cleanup tab outlived its explorer: {error}");
                        }
                    }),
                ),
        )
        .child(
            div()
                .full_text(
                    gpui::ElementId::Name(format!("explorer-usage-cleanup-path-{relative}").into()),
                    relative.clone(),
                )
                .flex_1()
                .min_w_0()
                .px(px(CELL_PADDING))
                .truncate()
                .font_family(mono.clone())
                .text_size(px(scale::mono(cx)))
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
                    gpui::ElementId::Name(format!("explorer-usage-cleanup-hint-{relative}").into()),
                    folder.hint.clone(),
                )
                .flex_none()
                .w(px(HINT_WIDTH))
                .px(px(CELL_PADDING))
                .truncate()
                .text_size(px(scale::caption(cx)))
                .text_color(colors.muted)
                .child(folder.hint.clone()),
        )
        .child(
            cell(ITEMS_WIDTH)
                .text_color(colors.muted)
                .child(folder.items.to_string()),
        )
        .child(
            cell(MODIFIED_WIDTH)
                .text_color(colors.muted)
                .child(format_modified(folder.modified, &chrono::Local::now())),
        )
        .child(
            cell(SIZE_WIDTH)
                .text_color(colors.strong)
                .child(format_bytes(folder.bytes)),
        )
        .into_any_element()
}

/// The three states of a group's checkbox.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CheckState {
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
