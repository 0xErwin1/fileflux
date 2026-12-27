//! The session of a disk usage view and the decisions that need no window:
//! the phase of the walk, the ranked rows, the plan a location commits to, the
//! menus of the view, and the marking and treemap state the view draws from.
//!
//! Everything here is a plain value: no GPUI element is built, no window is
//! touched, so each decision (which folder a drill reuses, what Up goes to,
//! what a wheel notch does to the view, which layout key a resize asks for,
//! what a mark does to the free-space projection) is checked as data in
//! [`super::tests`].

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use fileflux::core::classify::Reclaim;
use fileflux::core::places::format_bytes;
use fileflux::core::treemap::{Rect, Size, TileId, View, WheelOutcome};
use fileflux::core::usage::{Item, Partial, UsageTree};
use fileflux::core::usage_chart::{self, Move, Segment, Target};
use gpui::{Pixels, Point, ScrollStrategy, UniformListScrollHandle};

use super::cleanup::{self, CleanupGroupRow};
use super::list::{
    ASK_NOTICE, Activation, ShownKind, ShownRow, Summary, excluded_row, flatten, free_space_note,
    item_path, items_label, partial_row, share,
};
use super::marks::{MarkedSummary, Marks, Projection, Volume};
use super::panel::{self, Found};
use super::treemap::{ChartKind, Show, TabPage, TreemapCache, TreemapHover, WheelAction};
use super::treemap_view::Animation;

/// What the session holds of the walk.
pub(crate) enum Phase {
    /// Not started: the folder is on a network or phone mount, where a walk
    /// is slow and may wake the device, so the user is asked first (the
    /// same decision as the details panel's size, see
    /// [`needs_confirmation`]).
    Ask,
    /// Running: the per-child totals counted so far.
    Walking(Partial),
    /// Stopped by the user: what was counted before it stopped.
    Stopped(Partial),
    /// Finished. The analysis is shared, so the treemap's tile graph and its
    /// layout can hold it while the view keeps reading it.
    Ready(Arc<UsageTree>),
    Failed(String),
}

/// The pointer over a chart segment.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ChartHover {
    /// Index into [`UsageSession::segments`].
    pub(crate) segment: usize,
    /// The pointer, relative to the chart's top left corner.
    pub(crate) at: Point<Pixels>,
}

/// What the volume holding the analysis root reported as free (`statvfs`,
/// the sidebar meter's source), at the end of the analysis and after the
/// last cleanup.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct VolumeFree {
    pub(crate) baseline: Option<u64>,
    pub(crate) now: Option<u64>,
}

/// A reading of the volume's free space, from the background executor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FreeReading {
    /// At the end of the analysis.
    Before(Option<u64>),
    /// After a cleanup.
    Now(Option<u64>),
}

/// One analysis and the view's state on it.
pub(crate) struct UsageSession {
    /// The folder the walk measured.
    pub(crate) analysis_root: PathBuf,
    /// The folder whose children are ranked: the root, or a folder of the
    /// finished analysis the user drilled into.
    pub(crate) shown: PathBuf,
    pub(crate) phase: Phase,
    /// The selected item, shared by the chart and the list.
    pub(crate) selected: Option<PathBuf>,
    /// The folders the list shows opened.
    pub(crate) expanded: BTreeSet<PathBuf>,
    /// Something changed under the root that the numbers do not reflect and
    /// that was not a removal (an undo, a paste): analyze again to measure.
    pub(crate) stale: bool,
    pub(crate) hover: Option<ChartHover>,
    /// The chart's segments for the shown folder (empty until finished).
    pub(crate) segments: Arc<Vec<Segment>>,
    /// How many rings the chart draws (see [`usage_chart::zoom_rings`]).
    pub(crate) rings: u32,
    /// The slice the keyboard is on, an index into `segments`: drawn with a
    /// focus outline.
    pub(crate) cursor: Option<usize>,
    /// The folder whose folded "Other" slice is selected, instead of an item.
    pub(crate) other: Option<fileflux::core::usage::NodeId>,
    /// The list rows the selected "Other" slice stands for, as a path and
    /// whether the row is a folder's bucket of other files.
    pub(crate) marked: BTreeSet<(PathBuf, bool)>,
    /// Which page the view shows: the treemap and its panel, or the cleanup
    /// tab.
    pub(crate) page: TabPage,
    /// Which chart the Usage page draws.
    pub(crate) chart: ChartKind,
    /// The marked folders, and the free-space projection they feed.
    pub(crate) marks: Marks,
    /// The volume the analysis measured, once it is known.
    pub(crate) volume: Option<Volume>,
    /// The volume's size, for the marked meter.
    pub(crate) volume_total: Option<u64>,
    /// The treemap's cached layout: rebuilt only when its key changes.
    pub(crate) treemap: Option<TreemapCache>,
    /// The one-level map the walk draws from the rows counted so far.
    pub(crate) partial_map: Option<super::treemap::PartialMap>,
    /// Counts the layouts computed, so a test can tell a reuse from a rebuild.
    layouts: u64,
    /// The map's pan and zoom, applied when painting.
    pub(crate) view: View,
    /// The size the map measured, `None` before its first frame.
    pub(crate) map_size: Option<Size>,
    /// The tile the pointer is over.
    pub(crate) hover_tile: Option<TreemapHover>,
    /// The one region change being animated.
    pub(crate) anim: Option<Animation>,
    /// The pinch in progress already entered a folder or went up a level: it
    /// zooms within the new level and does not run through more of them.
    pub(crate) pinch_changed_level: bool,
    /// The map drag in progress: the view and the pointer it started from.
    pub(crate) pan: Option<(View, (f32, f32))>,
    /// The "Worth a look" findings of the finished analysis.
    pub(crate) findings: Vec<Found>,
    /// The cleanup finder's groups of the finished analysis.
    pub(crate) cleanup: Arc<Vec<CleanupGroupRow>>,
    /// The Cleanup groups the user collapsed, by reason: a group is its header
    /// line alone. Kept by kind, not by position, so the walk's streamed
    /// updates (which reorder groups) and the finished list keep it.
    pub(crate) cleanup_collapsed: BTreeSet<Reclaim>,
    /// The Cleanup list's scroll position.
    pub(crate) cleanup_scroll: UniformListScrollHandle,
    /// The review dialog is open.
    pub(crate) review: bool,
    pub(crate) free: VolumeFree,
    /// Which free-space reading is the awaited one; an older reading is
    /// dropped when it arrives.
    free_ticket: u64,
    pub(crate) list_scroll: UniformListScrollHandle,
}

/// What reaching a [`Location::Usage`] does to the tab's session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Plan {
    /// The walk for this root is already running.
    Keep,
    /// The folder is inside the finished analysis: only show it.
    Reuse,
    /// Measure it.
    Walk,
}

/// Decides what a tab does on reaching `Usage { root }` with its `session`.
pub(crate) fn plan(session: Option<&UsageSession>, root: &Path) -> Plan {
    let Some(session) = session else {
        return Plan::Walk;
    };
    match &session.phase {
        Phase::Ready(tree) if tree.find(root).is_some() => Plan::Reuse,
        Phase::Walking(_) if session.analysis_root == root => Plan::Keep,
        _ => Plan::Walk,
    }
}

/// The path as the panel and the cleanup rows name it: below `root`, with the
/// root itself as its own last component.
pub(crate) fn relative_path(root: &Path, path: &Path) -> String {
    let below = path
        .strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned();
    if !below.is_empty() {
        return below;
    }
    root.file_name().map_or_else(
        || root.to_string_lossy().into_owned(),
        |name| name.to_string_lossy().into_owned(),
    )
}

impl UsageSession {
    /// A new walk of `root` that replaces `previous`. Marks belong to the
    /// folders, not to one measurement: a walk of the same root keeps them,
    /// the collapsed groups, the tab and the chart,
    /// and [`Self::finish`] re-sizes them from the new tree. The collapsed
    /// Cleanup groups are kept the same way; another root opens every group.
    pub(crate) fn again(previous: Option<Self>, root: PathBuf) -> Self {
        let mut session = Self::walking(root);
        if let Some(previous) =
            previous.filter(|previous| previous.analysis_root == session.analysis_root)
        {
            session.marks = previous.marks;
            session.cleanup_collapsed = previous.cleanup_collapsed;
            // Analyze again stays where the user was: the same tab and chart.
            session.page = previous.page;
            session.chart = previous.chart;
        }
        session
    }

    /// A session whose walk of `root` has just started.
    pub(crate) fn walking(root: PathBuf) -> Self {
        Self {
            shown: root.clone(),
            analysis_root: root,
            phase: Phase::Walking(Partial::default()),
            selected: None,
            expanded: BTreeSet::new(),
            stale: false,
            hover: None,
            segments: Arc::new(Vec::new()),
            rings: usage_chart::RING_DEPTH,
            cursor: None,
            other: None,
            marked: BTreeSet::new(),
            page: TabPage::default(),
            chart: ChartKind::default(),
            marks: Marks::default(),
            volume: None,
            volume_total: None,
            treemap: None,
            partial_map: None,
            layouts: 0,
            view: View::IDENTITY,
            map_size: None,
            hover_tile: None,
            pinch_changed_level: false,
            anim: None,
            pan: None,
            findings: Vec::new(),
            cleanup: Arc::default(),
            cleanup_collapsed: BTreeSet::new(),
            cleanup_scroll: UniformListScrollHandle::new(),
            review: false,
            free: VolumeFree::default(),
            free_ticket: 0,
            list_scroll: UniformListScrollHandle::new(),
        }
    }

    /// A session that waits for the user's go-ahead before walking `root`.
    pub(crate) fn asking(root: PathBuf) -> Self {
        Self {
            phase: Phase::Ask,
            ..Self::walking(root)
        }
    }

    pub(crate) fn is_asking(&self) -> bool {
        matches!(self.phase, Phase::Ask)
    }

    /// Takes the next free-space reading's ticket: any reading asked for
    /// before it is out of date.
    pub(crate) fn next_free_ticket(&mut self) -> u64 {
        self.free_ticket += 1;
        self.free_ticket
    }

    /// Stores a reading made for `ticket`; `false` (and nothing stored) when
    /// a newer one was asked for since.
    pub(crate) fn accept_free(&mut self, ticket: u64, reading: FreeReading) -> bool {
        if ticket != self.free_ticket {
            return false;
        }
        match reading {
            FreeReading::Before(free) => self.set_free_before(free),
            FreeReading::Now(free) => self.set_free_now(free),
        }
        true
    }

    pub(crate) fn set_free_before(&mut self, free: Option<u64>) {
        self.free.baseline = free;
    }

    pub(crate) fn set_free_now(&mut self, free: Option<u64>) {
        self.free.now = free;
    }

    /// Collapses the Cleanup group of `reclaim`, or opens it when it is
    /// collapsed.
    pub(crate) fn toggle_cleanup_group(&mut self, reclaim: Reclaim) {
        if !self.cleanup_collapsed.remove(&reclaim) {
            self.cleanup_collapsed.insert(reclaim);
        }
    }

    /// The streamed totals of the running walk.
    pub(crate) fn progress(&mut self, partial: Partial) {
        if let Phase::Walking(current) = &self.phase {
            // A candidate whose subtree just finished joins its group: the
            // Cleanup tab fills as the walk goes, like the map.
            if !Arc::ptr_eq(&current.candidates, &partial.candidates) {
                self.cleanup = Arc::new(cleanup::streamed_groups(&partial.candidates));
            }
            if *current != partial {
                // The rows grew: the map's one level of tiles is laid out from
                // them again (see [`Self::partial_layout`]).
                self.partial_map = None;
            }
            self.phase = Phase::Walking(partial);
        } else {
            return;
        }
        // The map is measured once, when its bounds change, and a tick does not
        // change them: laying the rows out here is what makes the tiles grow
        // with the count instead of staying empty for the whole walk.
        if let Some(size) = self.map_size {
            self.partial_layout(size);
        }
    }

    /// How many of the folder's children the walk has finished, of how many it
    /// has found: the progress line under the map and the status line both
    /// say it.
    pub(crate) fn children_measured(&self) -> Option<(usize, usize)> {
        let Phase::Walking(partial) = &self.phase else {
            return None;
        };
        let done = partial.rows.iter().filter(|row| row.done).count();
        Some((done, partial.rows.len()))
    }

    /// The walk finished: the tree replaces the streamed totals, the findings
    /// and the cleanup groups are worked out once, and the marks are brought
    /// in line with the tree they were made against.
    pub(crate) fn finish(&mut self, tree: UsageTree) {
        self.phase = Phase::Ready(Arc::new(tree));
        self.treemap = None;
        self.partial_map = None;
        self.view = View::IDENTITY;
        self.hover_tile = None;
        self.refresh_chart();
        self.refresh_derived();
    }

    /// The finished analysis, shared with whoever needs it while the view
    /// keeps reading it.
    pub(crate) fn shared(&self) -> Option<Arc<UsageTree>> {
        match &self.phase {
            Phase::Ready(tree) => Some(Arc::clone(tree)),
            _ => None,
        }
    }

    /// Works out what the finished tree says about what could go: the
    /// findings the panel lists and the cleanup groups the Cleanup tab draws.
    fn refresh_derived(&mut self) {
        let volume = self.volume.clone();
        let Some(tree) = self.shared() else {
            self.findings.clear();
            self.cleanup = Arc::default();
            return;
        };
        self.findings = panel::findings(&tree, SystemTime::now());
        self.cleanup = Arc::new(cleanup::groups(&tree));
        self.marks.reconcile(&tree, volume.as_ref());
    }

    /// The volume the analysis measured, once a background read knows it: the
    /// marks made before it was known are re-assigned to it.
    pub(crate) fn set_volume(&mut self, volume: Option<Volume>) {
        self.volume = volume;
        if let Some(tree) = self.shared() {
            self.marks.reconcile(&tree, self.volume.as_ref());
        }
    }

    /// The walk was stopped: the last streamed totals stay.
    pub(crate) fn stop(&mut self) {
        if let Phase::Walking(partial) = &self.phase {
            self.phase = Phase::Stopped(partial.clone());
        }
    }

    pub(crate) fn fail(&mut self, message: String) {
        self.phase = Phase::Failed(message);
    }

    pub(crate) fn is_walking(&self) -> bool {
        matches!(self.phase, Phase::Walking(_))
    }

    /// The finished analysis, when there is one.
    pub(crate) fn tree(&self) -> Option<&UsageTree> {
        match &self.phase {
            Phase::Ready(tree) => Some(tree.as_ref()),
            _ => None,
        }
    }

    /// The totals were adjusted by subtraction after a cleanup.
    pub(crate) fn is_estimate(&self) -> bool {
        self.tree().is_some_and(UsageTree::is_estimate)
    }

    /// Shows the usage of `folder` of the finished analysis.
    pub(crate) fn show(&mut self, folder: &Path) {
        self.shown = folder.to_path_buf();
        self.selected = None;
        self.drop_other();
        self.expanded.clear();
        self.hover = None;
        self.hover_tile = None;
        self.view = View::IDENTITY;
        self.anim = None;
        // A drag that began on the folder just left must not carry its old
        // view over to this one.
        self.pan = None;
        self.refresh_chart();
    }

    pub(crate) fn select(&mut self, path: &Path) {
        self.selected = Some(path.to_path_buf());
        self.cursor = None;
        self.drop_other();
    }

    fn drop_other(&mut self) {
        self.other = None;
        self.marked.clear();
    }

    /// Selects what the slice `index` stands for, shared with the list: an
    /// item is the selection; the "Other" slice marks the folded items in
    /// the list (opening their folder there). The keyboard cursor moves to
    /// it. `false` for a slice that stands for neither (a streamed row).
    pub(crate) fn select_segment(&mut self, index: usize) -> bool {
        let Some(target) = self.segments.get(index).map(|segment| segment.target) else {
            return false;
        };
        match target {
            Target::Item(item) => {
                let Some(tree) = self.tree() else {
                    return false;
                };
                let path = item_path(tree, item);
                self.select(&path);
            }
            Target::Other { dir, count, .. } => self.select_other(dir, count),
            Target::Row(_) => return false,
        }
        self.cursor = Some(index);
        true
    }

    fn select_other(&mut self, dir: fileflux::core::usage::NodeId, count: u64) {
        let Some(tree) = self.tree() else {
            return;
        };
        let folder = tree.path_of(dir);
        let marked: BTreeSet<(PathBuf, bool)> = usage_chart::folded_items(tree, dir, count)
            .into_iter()
            .map(|item| (item_path(tree, item), matches!(item, Item::OtherFiles(_))))
            .collect();
        // The folded items are rows of their folder: it and every folder
        // between it and the shown one open, so the rows are in the list.
        let opened: Vec<PathBuf> = folder
            .ancestors()
            .take_while(|path| *path != self.shown && path.starts_with(&self.shown))
            .map(Path::to_path_buf)
            .collect();
        self.selected = None;
        self.other = Some(dir);
        self.marked = marked;
        self.expanded.extend(opened);
    }

    /// Whether the row is one of the items the selected "Other" slice folds.
    pub(crate) fn row_folded(&self, row: &ShownRow) -> bool {
        !self.marked.is_empty()
            && self
                .marked
                .contains(&(row.path.clone(), row.kind == ShownKind::Other))
    }

    /// Where Enter goes on the selected "Other" slice: into its folder,
    /// unless that is the one shown.
    pub(crate) fn other_activation(&self) -> Option<PathBuf> {
        let tree = self.tree()?;
        let folder = tree.path_of(self.other?);
        (folder != self.shown).then_some(folder)
    }

    /// A key moved the chart cursor: selects the slice it reaches. `false`
    /// when there is nothing to move on or nowhere to go.
    pub(crate) fn move_cursor(&mut self, movement: Move) -> bool {
        if self.tree().is_none() {
            return false;
        }
        if self.chart == ChartKind::Treemap {
            return self.treemap_step(movement);
        }
        let from = self
            .cursor
            .filter(|index| *index < self.segments.len())
            .or_else(|| self.selected_segment());
        match usage_chart::step(&self.segments, from, movement) {
            Some(index) => self.select_segment(index),
            None => false,
        }
    }

    /// Scrolls the list to the first row of the selection (the selected item
    /// or the items the "Other" slice folds).
    pub(crate) fn reveal_selection(&self) {
        let rows = self.rows();
        let first = rows
            .iter()
            .position(|row| self.selected.as_ref() == Some(&row.path) || self.row_folded(row));
        if let Some(index) = first {
            self.list_scroll
                .scroll_to_item(index, ScrollStrategy::Center);
        }
    }

    /// Zooms the chart by `delta` rings; `false` when it stays as it is.
    pub(crate) fn zoom_rings(&mut self, delta: i32) -> bool {
        let rings = usage_chart::zoom_rings(self.rings, delta);
        if rings == self.rings {
            return false;
        }
        self.rings = rings;
        self.refresh_chart();
        true
    }

    /// Opens or closes a folder row of the list.
    pub(crate) fn toggle(&mut self, folder: &Path) {
        if !self.expanded.remove(folder) {
            self.expanded.insert(folder.to_path_buf());
        }
    }

    pub(crate) fn mark_stale(&mut self) {
        self.stale = true;
    }

    fn shown_id(&self) -> Option<fileflux::core::usage::NodeId> {
        let tree = self.tree()?;
        Some(tree.find(&self.shown).unwrap_or(UsageTree::ROOT))
    }

    /// Lays the chart out again for the shown folder.
    pub(crate) fn refresh_chart(&mut self) {
        self.hover = None;
        let segments = match (self.tree(), self.shown_id()) {
            (Some(tree), Some(id)) => usage_chart::layout(tree, id, self.rings),
            _ => Vec::new(),
        };
        self.segments = Arc::new(segments);
        // The cursor stays on what is selected, wherever it now is drawn.
        self.cursor = self.selected_segment();
    }

    /// The totals of the shown folder.
    pub(crate) fn summary(&self) -> Option<Summary> {
        match &self.phase {
            Phase::Ready(tree) => {
                let id = self.shown_id()?;
                Some(Summary {
                    bytes: tree.total(id),
                    items: tree.item_count(id),
                    incomplete: tree.is_incomplete(id),
                })
            }
            Phase::Walking(partial) | Phase::Stopped(partial) => Some(Summary {
                bytes: partial.bytes,
                items: partial.items,
                incomplete: partial.incomplete,
            }),
            Phase::Ask | Phase::Failed(_) => None,
        }
    }

    /// The status line: the total and the item count, and what qualifies it.
    pub(crate) fn status_text(&self) -> String {
        let counted = |summary: &Summary| {
            format!(
                "{} in {}",
                format_bytes(summary.bytes),
                items_label(summary.items)
            )
        };
        match (&self.phase, self.summary()) {
            (Phase::Failed(message), _) => format!("Could not analyze: {message}"),
            (Phase::Ask, _) => ASK_NOTICE.to_owned(),
            (Phase::Walking(_), Some(summary)) => {
                format!("Measuring\u{2026} {} so far", counted(&summary))
            }
            (Phase::Stopped(_), Some(summary)) => {
                format!("Stopped \u{2014} {} counted so far", counted(&summary))
            }
            (Phase::Ready(_), Some(summary)) => {
                let mut text = counted(&summary);
                if self.is_estimate() {
                    text.push_str(" (estimate after cleanup)");
                    if let Some(tree) = self.tree() {
                        text.push_str(&free_space_note(tree.removed_bytes(), &self.free));
                    }
                }
                if summary.incomplete {
                    text.push_str(" \u{b7} some folders could not be read");
                }
                if self.stale {
                    text.push_str(" \u{b7} may have changed since the analysis");
                }
                text
            }
            _ => String::new(),
        }
    }

    /// The footer line of the usage view: the status, and while measuring,
    /// how many children are done because the final total is not known yet.
    pub(crate) fn status_line(&self) -> String {
        let mut text = self.status_text();
        if let Some((done, total)) = self.children_measured() {
            text.push_str(&format!(" \u{b7} {done} of {total} children measured"));
        }
        text
    }

    /// The rows of the list, in order: the shown folder's children ranked,
    /// with the opened folders' children under them.
    pub(crate) fn rows(&self) -> Vec<ShownRow> {
        match &self.phase {
            Phase::Ready(tree) => {
                let Some(id) = self.shown_id() else {
                    return Vec::new();
                };
                let mut out = Vec::new();
                flatten(tree, id, tree.total(id), &self.expanded, 0, &mut out);
                out
            }
            Phase::Walking(partial) | Phase::Stopped(partial) => {
                let walking = matches!(self.phase, Phase::Walking(_));
                let total = partial.bytes.max(1);
                let mut rows: Vec<ShownRow> = partial
                    .ranked()
                    .iter()
                    .map(|row| partial_row(&self.shown, row, total, walking))
                    .collect();
                if partial.other_files > 0 {
                    rows.push(ShownRow {
                        path: self.shown.clone(),
                        name: format!("{} other files", partial.other_files),
                        kind: ShownKind::Other,
                        bytes: partial.other_bytes,
                        items: partial.other_files,
                        incomplete: false,
                        share: share(partial.other_bytes, total),
                        depth: 0,
                        expandable: false,
                        expanded: false,
                        pending: false,
                    });
                    rows.sort_by_key(|row| std::cmp::Reverse(row.bytes));
                }
                rows.extend(
                    partial
                        .excluded
                        .iter()
                        .map(|(name, reason)| excluded_row(&self.shown, name, *reason, 0)),
                );
                rows
            }
            Phase::Ask | Phase::Failed(_) => Vec::new(),
        }
    }

    /// What activating the item at `path` does.
    pub(crate) fn activation(&self, path: &Path) -> Activation {
        let Some(tree) = self.tree() else {
            return Activation::None;
        };
        if tree.find(path).is_some() {
            return if path == self.analysis_root {
                Activation::None
            } else {
                Activation::Drill(path.to_path_buf())
            };
        }
        let Some(parent) = path.parent().and_then(|parent| tree.find(parent)) else {
            return Activation::None;
        };
        // A folder the walk left out opens as an analysis of its own.
        let name = path.file_name();
        if tree
            .excluded(parent)
            .iter()
            .any(|(excluded, _)| Some(*excluded) == name)
        {
            return Activation::Drill(path.to_path_buf());
        }
        let is_file = {
            tree.rows(parent)
                .iter()
                .any(|row| row.path == path && matches!(row.item, Item::File { .. }))
        };
        if is_file {
            Activation::Open(path.to_path_buf())
        } else {
            Activation::None
        }
    }

    /// Where Up goes inside the analysis (the parent of the shown folder),
    /// `None` at its root, where Up is the plain parent folder.
    pub(crate) fn up_target(&self) -> Option<PathBuf> {
        if self.shown == self.analysis_root {
            return None;
        }
        self.shown
            .parent()
            .filter(|parent| parent.starts_with(&self.analysis_root))
            .map(Path::to_path_buf)
    }

    /// Takes the removed `paths` out of the totals (see
    /// [`UsageTree::remove`]) and returns how many were held. The numbers
    /// become an estimate: they are the measured sizes, not what the removal
    /// freed.
    pub(crate) fn removed(&mut self, paths: &[PathBuf]) -> usize {
        // The cached layout holds the analysis; drop it first, so the removal
        // can edit the tree in place instead of copying it.
        self.treemap = None;
        let mut fallback = None;
        let subtracted = {
            let Phase::Ready(tree) = &mut self.phase else {
                return 0;
            };
            let Some(tree) = Arc::get_mut(tree) else {
                return 0;
            };
            let subtracted = paths
                .iter()
                .filter(|path| tree.remove(path).is_some())
                .count();
            if subtracted > 0 {
                // A folder that went with the removal, the one being shown
                // included, takes the view up to the nearest one the tree
                // still holds.
                if tree.find(&self.shown).is_none() {
                    fallback = self
                        .shown
                        .ancestors()
                        .skip(1)
                        .find(|ancestor| tree.find(ancestor).is_some())
                        .map(Path::to_path_buf);
                }
            }
            subtracted
        };
        if subtracted > 0 {
            if self
                .selected
                .as_ref()
                .is_some_and(|selected| paths.iter().any(|path| selected.starts_with(path)))
            {
                self.selected = None;
            }
            self.expanded
                .retain(|open| !paths.iter().any(|path| open.starts_with(path)));
            self.drop_other();
            self.refresh_chart();
            self.marks.forget_removed(paths);
            self.refresh_derived();
            if let Some(parent) = fallback {
                self.show(&parent);
            }
        }
        subtracted
    }

    // --- pages and charts ---------------------------------------------------

    /// Shows `page`; `true` when it changed.
    pub(crate) fn set_page(&mut self, page: TabPage) -> bool {
        if self.page == page {
            return false;
        }
        self.page = page;
        true
    }

    /// Draws `chart`; `true` when it changed.
    pub(crate) fn set_chart(&mut self, chart: ChartKind) -> bool {
        if self.chart == chart {
            return false;
        }
        self.chart = chart;
        true
    }

    // --- marks and the projection -------------------------------------------

    pub(crate) fn is_marked(&self, path: &Path) -> bool {
        self.marks.is_marked(path)
    }

    /// Marks `path` or clears the mark; `true` when it is marked afterwards.
    #[cfg(test)]
    pub(crate) fn toggle_mark(&mut self, path: &Path, bytes: u64) -> bool {
        let volume = self.volume.clone();
        self.marks.toggle(path, bytes, volume)
    }

    /// Marks or clears `path`, for a group checkbox that sets every folder of
    /// its group at once.
    pub(crate) fn set_mark(&mut self, path: &Path, bytes: u64, on: bool) {
        let volume = self.volume.clone();
        self.marks.set(path, bytes, volume, on);
    }

    pub(crate) fn marked_summary(&self) -> MarkedSummary {
        self.marks.summary(self.volume.as_ref())
    }

    /// Whether there is anything for Review… to act on: a mark on the analysed
    /// volume. A button with nothing behind it is disabled (the panel's rule).
    ///
    /// Not while the walk runs (or was stopped): a folder removed under it
    /// would change the totals the walk is still counting, and there is no
    /// finished tree to take it out of. Marks made meanwhile wait.
    pub(crate) fn review_ready(&self) -> bool {
        self.tree().is_some() && self.marked_summary().count > 0
    }

    /// The free space now and after removing the marks of this volume.
    pub(crate) fn projection(&self) -> Projection {
        self.marks
            .projection(self.volume.as_ref(), self.free.now.or(self.free.baseline))
    }

    /// The path as the panel and the cleanup rows name it: below the analysis
    /// root, with the root itself as its own last component.
    pub(crate) fn relative(&self, path: &Path) -> String {
        relative_path(&self.analysis_root, path)
    }

    // --- the treemap --------------------------------------------------------

    /// The folder the map draws and its totals.
    pub(crate) fn shown_folder(&self) -> Option<Show> {
        let tree = self.tree()?;
        let folder = tree.find(&self.shown)?;
        Some(Show {
            folder,
            bytes: tree.total(folder),
            items: tree.item_count(folder),
        })
    }

    /// The map's size, as the last frame measured it.
    pub(crate) fn map_size(&self) -> Size {
        self.map_size.unwrap_or(Size::new(640.0, 480.0))
    }

    /// The one-level map of the walk so far, laid out again only when the rows
    /// counted or the map's size changed. `None` once the tree exists.
    pub(crate) fn partial_layout(&mut self, size: Size) -> Option<&super::treemap::PartialMap> {
        let Self {
            phase,
            partial_map,
            shown,
            layouts,
            ..
        } = self;
        let partial = match phase {
            Phase::Walking(partial) | Phase::Stopped(partial) => partial,
            _ => return None,
        };
        // A newer count drops the map when it arrives (`progress`), so the
        // stamp only has the folder and the size to compare.
        let current = partial_map
            .as_ref()
            .is_some_and(|map| map.stamp.size == size && map.stamp.shown == *shown);
        if !current {
            *layouts += 1;
            *partial_map = Some(super::treemap::PartialMap::new(partial, shown, size));
        }
        if let Some(content) = partial_map.as_ref().map(|map| map.content) {
            self.view = self.view.clamped(size, content);
        }
        self.partial_map.as_ref()
    }

    /// The laid out size of the map drawn for `size`: `size` itself while
    /// there is none.
    pub(crate) fn map_content(&self, size: Size) -> Size {
        let laid = if self.tree().is_some() {
            self.treemap
                .as_ref()
                .filter(|cache| cache.stamp.size == size && cache.stamp.shown == self.shown)
                .map(|cache| cache.content)
        } else {
            self.partial_map
                .as_ref()
                .filter(|map| map.stamp.size == size && map.stamp.shown == self.shown)
                .map(|map| map.content)
        };
        laid.unwrap_or(size)
    }

    /// Records the map's measured size; `true` when it changed.
    pub(crate) fn set_map_size(&mut self, size: Size) -> bool {
        let changed = self.map_size != Some(size);
        self.map_size = Some(size);
        changed
    }

    /// The cached layout for `size`, laid out again only when the folder
    /// drawn, the size or the drawn limits changed.
    pub(crate) fn treemap_layout(&mut self, size: Size) -> Option<&TreemapCache> {
        let show = self.shown_folder()?;
        let tree = self.shared()?;
        let stamp = super::treemap::Stamp {
            shown: self.shown.clone(),
            size,
            options: super::treemap::options(),
        };
        if self
            .treemap
            .as_ref()
            .is_some_and(|cache| cache.stamp == stamp)
        {
            return self.treemap.as_ref();
        }
        self.layouts += 1;
        let cache = TreemapCache::new(&tree, &self.shown, show.folder, size);
        self.view = self.view.clamped(size, cache.content);
        self.treemap = Some(cache);
        self.treemap.as_ref()
    }

    /// How many layouts were computed: the view tells a rebuild from a reuse,
    /// and a test pins it.
    pub(crate) fn layouts(&self) -> u64 {
        self.layouts
    }

    /// Zooming over the map by `delta` notches (a fraction of one for a pinch),
    /// in map pixels: magnify toward the pointer, enter the folder that already
    /// fills the map, or go up at the bottom of the zoom.
    pub(crate) fn treemap_wheel(
        &mut self,
        pointer: (f32, f32),
        delta: f32,
        size: Size,
    ) -> WheelAction {
        let mut zoom = None;
        let mut enter = None;
        let mut ascend = false;
        let view = self.view;
        let shown = self.shown.clone();
        {
            let Some(cache) = self.treemap_layout(size) else {
                return WheelAction::Redraw;
            };
            match fileflux::core::treemap::zoom(
                &view,
                cache.tiles(),
                pointer,
                delta,
                size,
                cache.content,
            ) {
                WheelOutcome::Zoom(view) => zoom = Some(view),
                WheelOutcome::Enter(id) => {
                    let path = cache.graph.path_of(id);
                    let enters = cache.graph.is_folder(id) && path != shown;
                    enter = enters.then(|| WheelAction::Enter {
                        path,
                        from: cache.screen_rect(&view, id).unwrap_or(Rect::EMPTY),
                    });
                }
                WheelOutcome::Ascend => ascend = true,
            }
        }
        if ascend {
            // The analysis root has nothing above it to zoom out to: leaving
            // the view is Up's job, never a wheel's.
            return if self.up_target().is_some() {
                WheelAction::Ascend
            } else {
                WheelAction::Redraw
            };
        }
        if let Some(view) = zoom {
            self.view = view;
            self.anim = None;
            self.rehover(size);
            return WheelAction::Redraw;
        }
        enter.unwrap_or(WheelAction::Redraw)
    }

    /// Scrolls the map by `(dx, dy)` screen pixels, as a trackpad or a wheel
    /// moves a map: the content follows the delta. `true` when the view moved;
    /// with the whole content in view it never does. Unzoomed there is nothing
    /// to pan vertically, so on an overflowing map a plain vertical wheel pans
    /// sideways.
    pub(crate) fn treemap_scroll(&mut self, dx: f32, dy: f32, size: Size) -> bool {
        let content = self.map_content(size);
        let unzoomed = self.view.scale <= View::MIN_SCALE;
        let (dx, dy) = if dx == 0.0 && unzoomed && content.w > size.w {
            (dy, 0.0)
        } else {
            (dx, dy)
        };
        let moved = self.view.panned_by(dx, dy, size, content);
        if moved == self.view {
            return false;
        }
        self.view = moved;
        self.anim = None;
        self.rehover(size);
        true
    }

    /// Points the hover at what is now under the pointer after the view moved
    /// beneath it, so the wash and the tooltip never describe the tile that
    /// was there a scroll ago.
    fn rehover(&mut self, size: Size) {
        if let Some(hover) = self.hover_tile {
            self.hover_map(Some(hover.at), size);
        }
    }

    /// Points the map at `pointer`: the hovered tile, `true` when it changed.
    pub(crate) fn hover_map(&mut self, pointer: Option<(f32, f32)>, size: Size) -> bool {
        let view = self.view;
        let next = pointer.and_then(|pointer| {
            // The finished map when there is one, the walk's partial map
            // while it runs: both answer what is under the pointer.
            let under = if self.tree().is_some() {
                self.treemap_layout(size)?.under(&view, pointer)?
            } else {
                self.partial_map.as_ref()?.under(&view, pointer)?
            };
            Some(TreemapHover { under, at: pointer })
        });
        match (&self.hover_tile, &next) {
            (None, None) => false,
            (Some(old), Some(new)) if old == new => false,
            _ => {
                self.hover_tile = next;
                true
            }
        }
    }

    /// Animates from where the entered folder was to the whole map.
    pub(crate) fn enter_animation(&mut self, from: Rect, size: Size) {
        self.view = View::IDENTITY;
        self.anim = Some(Animation::enter(from, size));
    }

    /// Animates the parent layout into place, out of the child that filled the
    /// map.
    pub(crate) fn ascend_animation(&mut self, child: &Path, size: Size) {
        let rect = {
            let Some(cache) = self.treemap_layout(size) else {
                return;
            };
            cache.tile_of(child).and_then(|id| cache.rect_of(id))
        };
        let Some(rect) = rect else {
            return;
        };
        self.view = View::IDENTITY;
        self.reveal(rect, size);
        self.anim = Some(Animation::ascend(rect, self.view.project(rect), size));
    }

    /// Drops a finished animation and keeps the view it settled on.
    pub(crate) fn settle_animation(&mut self) {
        self.anim = None;
    }

    /// A press at `pointer` inside the map: the path of the node under it,
    /// `None` over an `Others` tile or anywhere no node is. A left press
    /// starts a drag-pan wherever it lands, so the map moves from any point
    /// of it, not only from a tile that answers a click.
    pub(crate) fn press_map(&mut self, pointer: (f32, f32), left: bool) -> Option<PathBuf> {
        if left {
            self.begin_pan(pointer);
        }
        let view = self.view;
        let cache = self.treemap.as_ref()?;
        cache
            .at(&view, pointer)
            .map(|tile| cache.graph.path_of(tile))
    }

    /// Records where a drag over the map started.
    pub(crate) fn begin_pan(&mut self, pointer: (f32, f32)) {
        self.pan = Some((self.view, pointer));
    }

    /// Pans the map by the drag so far; `true` when the view moved.
    pub(crate) fn drag_to(&mut self, pointer: (f32, f32), size: Size) -> bool {
        let Some((view, start)) = self.pan else {
            return false;
        };
        let scale = view.scale.max(f32::EPSILON);
        let moved = View {
            scale: view.scale,
            origin_x: view.origin_x - (pointer.0 - start.0) / scale,
            origin_y: view.origin_y - (pointer.1 - start.1) / scale,
        }
        .clamped(size, self.map_content(size));
        if moved == self.view {
            return false;
        }
        self.view = moved;
        true
    }

    /// Ends a drag over the map.
    pub(crate) fn end_pan(&mut self) {
        self.pan = None;
    }

    /// The tile the selection stands for, when the map draws it.
    pub(crate) fn selected_tile(&self) -> Option<TileId> {
        let path = self.selected.as_ref()?;
        let cache = self.treemap.as_ref()?;
        cache.tile_for(path)
    }

    /// One arrow key over the map: into a folder's children, out to the folder
    /// that holds the selection, or along its siblings.
    fn treemap_step(&mut self, movement: Move) -> bool {
        let Some(cache) = self.treemap.as_ref() else {
            return false;
        };
        let root = cache.graph.root();
        let current = self.selected_tile();
        let next = match (movement, current) {
            (_, None) => cache.graph.child(root, 0),
            (Move::Inward, Some(id)) => {
                if self.selected.as_deref() == Some(self.shown.as_path()) {
                    None
                } else {
                    cache.graph.parent(id)
                }
            }
            (Move::Outward, Some(id)) => cache.graph.child(id, 0),
            (Move::Previous, Some(id)) | (Move::Next, Some(id)) => {
                let parent = cache.graph.parent(id).unwrap_or(root);
                let siblings: Vec<TileId> = (0..cache.graph.child_count(parent))
                    .filter_map(|index| cache.graph.child(parent, index))
                    .collect();
                match (siblings.iter().position(|sibling| *sibling == id), movement) {
                    (Some(at), Move::Previous) => at
                        .checked_sub(1)
                        .and_then(|before| siblings.get(before).copied()),
                    (Some(at), _) => siblings.get(at + 1).copied(),
                    (None, _) => None,
                }
            }
        };
        let Some(next) = next else {
            return false;
        };
        let path = cache.graph.path_of(next);
        let shown = cache.rect_of(next).zip(Some(cache.stamp.size));
        self.select(&path);
        if let Some((rect, size)) = shown {
            self.reveal(rect, size);
        }
        true
    }

    /// Pans an overflowing map the least that shows `rect` (in layout pixels);
    /// its left and top edges win when it is larger than the map.
    fn reveal(&mut self, rect: Rect, size: Size) {
        let content = self.map_content(size);
        if content.w <= size.w {
            return;
        }
        let shown = self.view.project(rect);
        let along = |start: f32, extent: f32, room: f32| {
            if start < 0.0 || extent > room {
                -start
            } else {
                (room - start - extent).min(0.0)
            }
        };
        let dx = along(shown.x, shown.w, size.w);
        let dy = along(shown.y, shown.h, size.h);
        let moved = self.view.panned_by(dx, dy, size, content);
        if moved != self.view {
            self.view = moved;
            self.anim = None;
            self.rehover(size);
        }
    }

    /// The segment of the chart that stands for the selected item.
    pub(crate) fn selected_segment(&self) -> Option<usize> {
        let tree = self.tree()?;
        self.segments
            .iter()
            .position(|segment| match (segment.target, &self.selected) {
                (Target::Item(item), Some(selected)) => item_path(tree, item) == *selected,
                (Target::Other { dir, .. }, None) => self.other == Some(dir),
                _ => false,
            })
    }
}
