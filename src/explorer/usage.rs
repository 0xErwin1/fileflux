//! The disk usage view of a tab: the analysis session (what a walk of
//! [`fileflux::core::usage`] found and how the view stands on it), the
//! decisions that do not need a window (ranking, drill-down reuse, the
//! estimate after a cleanup, the menus, the marks, the treemap's cache) and
//! the explorer methods that drive the walk and the interactions.
//!
//! A tab on [`Location::Usage`] holds one [`UsageSession`]. Drilling into a
//! folder of a finished analysis only changes which folder is shown (the walk
//! measured every folder below the root), so it is instant; a folder outside
//! the analysis, or an analysis that is still walking, starts a new walk.
//! Leaving the view drops the session, which cancels the walk.
//!
//! Draws are split by what they draw, all from this module's state: the view
//! shell and the ranked list in [`super::usage_view`], the Rings chart in
//! [`rings`], the treemap in [`treemap_view`], the findings panel in
//! [`panel`], the Cleanup tab in [`cleanup`] and its review dialog in
//! [`review`]. [`marks`] holds the marked folders and the free-space
//! projection they feed.

pub(crate) mod cleanup;
pub(crate) mod list;
pub(crate) mod marks;
pub(crate) mod panel;
pub(crate) mod review;
pub(crate) mod rings;
pub(crate) mod session;
pub(crate) mod tip;
pub(crate) mod treemap;
pub(crate) mod treemap_paint;
pub(crate) mod treemap_view;

pub(crate) use list::*;
pub(crate) use session::*;
pub(crate) use treemap::{ChartKind, TabPage, WheelAction};

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use fileflux::core::Location;
use fileflux::core::classify::Reclaim;
use fileflux::core::places::{gvfs_root_from_env, volume_usage};
use fileflux::core::usage::{UsageEnd, UsageProgress, analyze};
use fileflux::core::usage_chart::Move;

use gpui::{Context, Pixels, Point, Task, Window};

use super::actions::MenuOn;
use super::menu_tree::Shown;
use super::state::Transition;
use super::tabs::Affected;
use super::view::{Explorer, TabId};

/// How often the UI collects the running totals of a walk.
const USAGE_TICK: Duration = Duration::from_millis(150);

/// The most rows the list builds for one folder (expanded folders included).
pub(crate) const MAX_LIST_ROWS: usize = 5_000;

/// The label of the entry-point row.
pub(crate) const ANALYZE_LABEL: &str = "Analyze Disk Usage";

// --- the explorer ------------------------------------------------------------------

/// The walk of a tab's session: dropping it cancels the walk.
pub(crate) struct UsageRun {
    cancel: Arc<AtomicBool>,
    _task: Task<()>,
}

impl Drop for UsageRun {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl UsageRun {
    pub(crate) fn stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Explorer {
    /// The active tab's session, while it shows a disk usage view.
    pub(crate) fn usage(&self) -> Option<&UsageSession> {
        let tab = self.tab();
        matches!(tab.state.current(), Location::Usage { .. })
            .then_some(tab.usage.as_ref())
            .flatten()
    }

    /// The item selected in the active tab's finished analysis.
    pub(crate) fn usage_selected_path(&self) -> Option<PathBuf> {
        let session = self.usage()?;
        session.tree()?;
        session.selected.clone()
    }

    /// Up inside a finished analysis goes to the parent folder's usage.
    pub(crate) fn usage_up_transition(&self, transition: Transition) -> Transition {
        if transition == Transition::Up
            && let Some(parent) = self.usage().and_then(UsageSession::up_target)
        {
            return Transition::Visit(Location::Usage { root: parent });
        }
        transition
    }

    /// Brings tab `id`'s session in line with the location it committed:
    /// none off a usage view, a walk, or the cached folder.
    pub(crate) fn sync_usage(&mut self, id: TabId, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.by_id_mut(id) else {
            return;
        };
        let Location::Usage { root } = tab.state.current().clone() else {
            tab.usage = None;
            tab.usage_run = None;
            return;
        };
        match plan(tab.usage.as_ref(), &root) {
            Plan::Keep => {}
            Plan::Reuse => {
                if let Some(session) = tab.usage.as_mut() {
                    session.show(&root);
                }
            }
            Plan::Walk => {
                let gvfs = gvfs_root_from_env();
                if needs_confirmation(&root, gvfs.as_deref(), tab.usage_confirmed.as_deref()) {
                    tab.usage = Some(UsageSession::asking(root));
                    tab.usage_run = None;
                } else {
                    self.start_usage(id, root, cx);
                }
            }
        }
        cx.notify();
    }

    /// "Measure anyway" on a network or phone mount: remembers the go-ahead
    /// for that folder and starts the walk.
    pub(crate) fn confirm_usage(&mut self, cx: &mut Context<Self>) {
        let id = self.active_id();
        let Some(root) = self
            .usage()
            .filter(|session| session.is_asking())
            .map(|session| session.analysis_root.clone())
        else {
            return;
        };
        self.tab_mut().usage_confirmed = Some(root.clone());
        self.start_usage(id, root, cx);
        cx.notify();
    }

    /// Reads the free space of the volume holding tab `id`'s analysis root
    /// off the UI thread, the way the sidebar meter does (`statvfs`), and
    /// stores it (`after_cleanup` tells which reading it is). A gvfs mount
    /// is not read: its `statvfs` can hang on a sleeping device.
    fn read_volume_free(&mut self, id: TabId, after_cleanup: bool, cx: &mut Context<Self>) {
        let Some(session) = self.tabs.by_id_mut(id).and_then(|tab| tab.usage.as_mut()) else {
            return;
        };
        let root = session.analysis_root.clone();
        let gvfs = gvfs_root_from_env();
        if needs_confirmation(&root, gvfs.as_deref(), None) {
            return;
        }
        let ticket = session.next_free_ticket();
        let read = cx.background_executor().spawn(async move {
            let usage = volume_usage(&root);
            // The volume's identity (mount source and type) is what decides
            // whether a mark counts, so it is read here, off the UI thread,
            // together with the free space.
            let volume = super::usage::marks::volume_of(&root, &super::usage::marks::mounts());
            (usage, volume)
        });
        cx.spawn(async move |this, cx| {
            let (usage, volume) = read.await;
            let free = usage.map(|usage| usage.free);
            let reading = if after_cleanup {
                FreeReading::Now(free)
            } else {
                FreeReading::Before(free)
            };
            if let Err(error) = this.update(cx, |this, cx| {
                let Some(session) = this.tabs.by_id_mut(id).and_then(|tab| tab.usage.as_mut())
                else {
                    return;
                };
                session.volume_total = usage.map(|usage| usage.total);
                session.set_volume(volume);
                let stored = session.accept_free(ticket, reading);
                if stored {
                    cx.notify();
                }
            }) {
                log::debug!("the explorer closed before the free space was read: {error}");
            }
        })
        .detach();
    }

    /// Measures `root` for tab `id` off the UI thread, streaming the totals.
    fn start_usage(&mut self, id: TabId, root: PathBuf, cx: &mut Context<Self>) {
        let cancel = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(UsageProgress::default());
        let walker = {
            let (root, cancel, progress) =
                (root.clone(), Arc::clone(&cancel), Arc::clone(&progress));
            cx.background_executor()
                .spawn(async move { analyze(&root, &cancel, &progress) })
        };
        let flag = Arc::clone(&cancel);
        let task = cx.spawn(async move |this, cx| {
            let current = |this: &Self| {
                this.tabs
                    .iter()
                    .find(|tab| tab.id == id)
                    .and_then(|tab| tab.usage_run.as_ref())
                    .is_some_and(|run| Arc::ptr_eq(&run.cancel, &flag))
            };
            while !progress.is_finished() {
                cx.background_executor().timer(USAGE_TICK).await;
                let partial = progress.snapshot();
                let alive = this.update(cx, |this, cx| {
                    if current(this)
                        && let Some(session) =
                            this.tabs.by_id_mut(id).and_then(|tab| tab.usage.as_mut())
                    {
                        session.progress(partial);
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
            let result = walker.await;
            let last = progress.snapshot();
            if let Err(error) = this.update(cx, |this, cx| {
                if !current(this) {
                    return;
                }
                let Some(tab) = this.tabs.by_id_mut(id) else {
                    return;
                };
                tab.usage_run = None;
                let Some(session) = tab.usage.as_mut() else {
                    return;
                };
                match result {
                    Ok(UsageEnd::Done(tree)) => {
                        session.finish(tree);
                        this.read_volume_free(id, false, cx);
                    }
                    Ok(UsageEnd::Cancelled) => {
                        session.progress(last);
                        session.stop();
                    }
                    Err(error) => {
                        log::debug!(
                            "could not analyze {}: {error}",
                            session.analysis_root.display()
                        );
                        session.fail(error.to_string());
                    }
                }
                cx.notify();
            }) {
                log::debug!("the explorer closed before the analysis settled: {error}");
            }
        });
        if let Some(tab) = self.tabs.by_id_mut(id) {
            tab.usage = Some(UsageSession::again(tab.usage.take(), root));
            tab.usage_run = Some(UsageRun {
                cancel,
                _task: task,
            });
        }
    }

    /// The Stop button: ends the walk, keeping the totals counted so far.
    pub(crate) fn stop_usage(&mut self, cx: &mut Context<Self>) {
        if let Some(run) = self.tab().usage_run.as_ref() {
            run.stop();
        }
        cx.notify();
    }

    /// "Analyze again": measures the analysis root afresh.
    pub(crate) fn reanalyze_usage(&mut self, cx: &mut Context<Self>) {
        let id = self.active_id();
        let Some(root) = self
            .usage()
            .filter(|session| !session.is_asking())
            .map(|session| session.analysis_root.clone())
        else {
            return;
        };
        self.start_usage(id, root, cx);
        cx.notify();
    }

    /// A press on a list row or chart segment: selects it; the second click
    /// of a double click activates it.
    pub(crate) fn usage_click(
        &mut self,
        path: PathBuf,
        click_count: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.entries_focus().focus(window, cx);
        if let Some(session) = self.tab_mut().usage.as_mut() {
            session.select(&path);
        }
        if click_count >= 2 {
            self.usage_activate(&path, window, cx);
        }
        cx.notify();
    }

    pub(crate) fn usage_toggle(&mut self, path: &Path, cx: &mut Context<Self>) {
        if let Some(session) = self.tab_mut().usage.as_mut() {
            session.toggle(path);
        }
        cx.notify();
    }

    /// Enter on the selection, a double click, a chart click: a folder is
    /// drilled into, a file opens as usual.
    pub(crate) fn usage_activate(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.usage_activate_in(path, Shown::Here, window, cx);
    }

    /// [`Self::usage_activate`] that shows a drilled folder's usage where
    /// `shown` says (a new background tab under Shift); a file opens as ever.
    pub(crate) fn usage_activate_in(
        &mut self,
        path: &Path,
        shown: Shown,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let activation = self
            .usage()
            .map_or(Activation::None, |session| session.activation(path));
        match activation {
            Activation::Drill(folder) => {
                self.show_location(Location::Usage { root: folder }, shown, window, cx);
            }
            Activation::Open(file) => self.open_file(&file, cx),
            Activation::None => {}
        }
    }

    /// An arrow key in the entries area while a usage view shows: moves the
    /// chart cursor (see [`UsageSession::move_cursor`]) and shows the
    /// selection in the list. `true` when a usage view has the key, whether
    /// or not the cursor could move.
    pub(crate) fn usage_key(&mut self, movement: Move, cx: &mut Context<Self>) -> bool {
        let Some(session) = self.tab_mut().usage.as_mut() else {
            return false;
        };
        if session.move_cursor(movement) {
            session.reveal_selection();
            cx.notify();
        }
        true
    }

    /// A press on slice `index` of the chart: selects what it stands for.
    pub(crate) fn usage_select_segment(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.entries_focus().focus(window, cx);
        if let Some(session) = self.tab_mut().usage.as_mut()
            && session.select_segment(index)
        {
            session.reveal_selection();
        }
        cx.notify();
    }

    /// Ctrl+= / Ctrl+- or the wheel over the chart: more or fewer rings.
    /// `true` when a usage view has the gesture.
    pub(crate) fn usage_zoom(&mut self, delta: i32, cx: &mut Context<Self>) -> bool {
        let Some(session) = self.tab_mut().usage.as_mut() else {
            return false;
        };
        if session.zoom_rings(delta) {
            cx.notify();
        }
        true
    }

    /// Backspace in a usage view: Up, like the Up button. `true` when a
    /// usage view has the key.
    pub(crate) fn usage_backspace(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.usage().is_none() {
            return false;
        }
        self.navigate(Transition::Up, window, cx);
        true
    }

    /// Escape in a usage view that is drilled into a folder: up to its
    /// parent. At the analysis root Escape keeps its usual meaning.
    pub(crate) fn usage_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.usage().and_then(UsageSession::up_target).is_none() {
            return false;
        }
        self.navigate(Transition::Up, window, cx);
        true
    }

    /// Enter in the entries area while a usage view shows; `true` when it
    /// was handled.
    pub(crate) fn usage_open_selected(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.usage().is_none() {
            return false;
        }
        if let Some(path) = self.usage_selected_path() {
            self.usage_activate(&path, window, cx);
        } else if let Some(folder) = self.usage().and_then(UsageSession::other_activation) {
            self.usage_drill(folder, window, cx);
        }
        true
    }

    /// Shows the usage of `folder`: instant inside the analysis, a new walk
    /// outside it (see [`plan`]).
    pub(crate) fn usage_drill(
        &mut self,
        folder: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.navigate(
            Transition::Visit(Location::Usage { root: folder }),
            window,
            cx,
        );
    }

    /// The menu of the item at `path`, which is selected first.
    pub(crate) fn open_usage_menu(
        &mut self,
        position: Point<Pixels>,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.tab_mut().usage.as_mut() else {
            return;
        };
        if session.tree().is_none() {
            return;
        }
        session.select(path);
        let title = path
            .file_name()
            .map_or_else(|| path.to_string_lossy(), |name| name.to_string_lossy())
            .into_owned();
        self.show_menu(
            position,
            usage_menu_rows(),
            (MenuOn::Entries, Some(title)),
            window,
            cx,
        );
    }

    /// A job finished: the removed items leave the totals of every usage
    /// view (marked an estimate), and any other change under an analysis
    /// root marks it as possibly out of date.
    pub(crate) fn usage_after_job(
        &mut self,
        removed: &[PathBuf],
        affected: Option<&Affected>,
        cx: &mut Context<Self>,
    ) {
        let mut cleaned = Vec::new();
        for tab in self.tabs.iter_mut() {
            let Some(session) = tab.usage.as_mut() else {
                continue;
            };
            let subtracted = session.removed(removed);
            if subtracted > 0 {
                cleaned.push(tab.id);
            }
            if removed.is_empty()
                && affected.is_none_or(|affected| touches_root(affected, &session.analysis_root))
            {
                session.mark_stale();
            } else if subtracted == 0 && !removed.is_empty() {
                // Removed something the analysis does not hold individually
                // (a file folded into a bucket): the totals are out of date.
                if removed
                    .iter()
                    .any(|path| path.starts_with(&session.analysis_root))
                {
                    session.mark_stale();
                }
            }
        }
        // What the volume now reports free, to set beside the estimate.
        for id in cleaned {
            self.read_volume_free(id, true, cx);
        }
    }
}

/// The map's own handlers: measuring, the wheel, the hover, the drag and the
/// press.
impl Explorer {
    /// The map measured itself: the layout is computed for that size, and
    /// again whenever the folder drawn or the size changed (the cache decides).
    pub(crate) fn usage_map_size(
        &mut self,
        size: fileflux::core::treemap::Size,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(session) = self.tab_mut().usage.as_mut() else {
            return false;
        };
        let resized = session.set_map_size(size);
        // Laying the map out here is what puts it on screen: the frame being
        // measured drew the cache from before this call, whether it was absent
        // or belonged to another folder. While the walk runs there is no tree
        // yet, so the map is the one level of tiles counted so far.
        let before = session.layouts();
        let laid = if session.tree().is_some() {
            session.treemap_layout(size).is_some()
        } else {
            session.partial_layout(size).is_some()
        };
        let rebuilt = laid && (session.layouts() != before || resized);
        if rebuilt {
            // A notify from inside the layout pass schedules no frame of its
            // own, so the repaint is asked for out of band, the way the
            // running totals are.
            let id = self.active_id();
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(8))
                    .await;
                if let Err(error) = this.update(cx, |this, cx| {
                    if this
                        .tabs
                        .iter()
                        .any(|tab| tab.id == id && tab.usage.is_some())
                    {
                        cx.notify();
                    }
                }) {
                    log::debug!("the explorer closed before the map was laid out: {error}");
                }
            })
            .detach();
        }
        rebuilt
    }

    /// A wheel or trackpad scroll over the map: pan it by the delta, as a map
    /// moves. With the whole map in view there is nothing to pan.
    pub(crate) fn usage_map_scroll(&mut self, dx: f32, dy: f32, cx: &mut Context<Self>) {
        let Some(size) = self.usage().map(UsageSession::map_size) else {
            return;
        };
        let Some(session) = self.tab_mut().usage.as_mut() else {
            return;
        };
        if session.treemap_scroll(dx, dy, size) {
            cx.notify();
        }
    }

    /// A pinch over the map (the window's coordinates): zoom toward the
    /// pinch by the gesture's own delta. Entering a folder or going up is one
    /// step per gesture, so a long pinch does not run through levels.
    pub(crate) fn usage_map_pinch(
        &mut self,
        bounds: gpui::Bounds<Pixels>,
        event: &gpui::PinchEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.tab_mut().usage.as_mut() else {
            return;
        };
        if matches!(
            event.phase,
            gpui::TouchPhase::Started | gpui::TouchPhase::Ended
        ) {
            session.pinch_changed_level = false;
        }
        let level = !session.pinch_changed_level;
        // A zoom delta of 0.1 is 10 % more: in notches of `ZOOM_STEP`.
        let steps =
            (1.0 + event.delta).max(f32::EPSILON).ln() / fileflux::core::treemap::ZOOM_STEP.ln();
        if self.usage_map_zoom_by(bounds, event.position, steps, level, window, cx)
            && let Some(session) = self.tab_mut().usage.as_mut()
        {
            session.pinch_changed_level = true;
        }
    }

    /// Ctrl+wheel over the map: zoom toward the pointer, enter the folder that
    /// already fills it, or go up a level.
    pub(crate) fn usage_map_zoom(
        &mut self,
        bounds: gpui::Bounds<Pixels>,
        position: Point<Pixels>,
        steps: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.usage_map_zoom_by(bounds, position, steps, true, window, cx);
    }

    /// Zooms by `delta` notches; `true` when that changed the level (entered a
    /// folder or went up) and not only the magnification. With `level` false
    /// the magnification still changes but the level never does.
    fn usage_map_zoom_by(
        &mut self,
        bounds: gpui::Bounds<Pixels>,
        position: Point<Pixels>,
        delta: f32,
        level: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(size) = self.usage().map(UsageSession::map_size) else {
            return false;
        };
        let pointer = (
            f32::from(position.x - bounds.origin.x),
            f32::from(position.y - bounds.origin.y),
        );
        let Some(session) = self.tab_mut().usage.as_mut() else {
            return false;
        };
        match session.treemap_wheel(pointer, delta, size) {
            WheelAction::Redraw => {
                cx.notify();
                false
            }
            WheelAction::Enter { .. } | WheelAction::Ascend if !level => false,
            WheelAction::Enter { path, from } => {
                self.usage_drill(path, window, cx);
                if let Some(session) = self.tab_mut().usage.as_mut() {
                    session.enter_animation(from, size);
                }
                self.usage_animate(cx);
                true
            }
            WheelAction::Ascend => {
                let Some(child) = self.usage().map(|session| session.shown.clone()) else {
                    return false;
                };
                self.navigate(Transition::Up, window, cx);
                if let Some(session) = self.tab_mut().usage.as_mut() {
                    session.ascend_animation(&child, size);
                }
                self.usage_animate(cx);
                true
            }
        }
    }

    /// The pointer over the map: hover what is under it, and pan the zoomed
    /// map while a left press drags it.
    pub(crate) fn usage_map_hover(
        &mut self,
        bounds: gpui::Bounds<Pixels>,
        position: Option<Point<Pixels>>,
        pressed: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(size) = self.usage().map(UsageSession::map_size) else {
            return;
        };
        let pointer = position.map(|position| {
            (
                f32::from(position.x - bounds.origin.x),
                f32::from(position.y - bounds.origin.y),
            )
        });
        let Some(session) = self.tab_mut().usage.as_mut() else {
            return;
        };
        let mut changed = session.hover_map(pointer, size);
        match (pressed, pointer) {
            (true, Some(pointer)) => changed |= session.drag_to(pointer, size),
            (false, _) => session.end_pan(),
            _ => {}
        }
        if changed {
            cx.notify();
        }
    }

    /// A press on the map: start a pan from wherever it lands, select the
    /// node under it, enter a folder on a double click, open an item's menu
    /// on the right press.
    pub(crate) fn usage_map_press(
        &mut self,
        bounds: gpui::Bounds<Pixels>,
        event: &gpui::MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pointer = (
            f32::from(event.position.x - bounds.origin.x),
            f32::from(event.position.y - bounds.origin.y),
        );
        let left = event.button == gpui::MouseButton::Left;
        // The pan starts wherever the press lands; only a node answers the
        // click (an `Others` tile or a gap selects nothing).
        let hit = {
            let Some(session) = self.tab_mut().usage.as_mut() else {
                return;
            };
            session.press_map(pointer, left)
        };
        self.entries_focus().focus(window, cx);
        let Some(path) = hit else {
            return;
        };
        match event.button {
            gpui::MouseButton::Right => self.open_usage_menu(event.position, &path, window, cx),
            gpui::MouseButton::Left => {
                self.usage_click(path, event.click_count, window, cx);
            }
            _ => {}
        }
    }

    /// Up a level: inside a finished analysis, the parent folder's usage; at
    /// its root, the plain parent folder.
    pub(crate) fn usage_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.navigate(Transition::Up, window, cx);
    }

    /// Redraws the map until the region change it is animating settles.
    fn usage_animate(&mut self, cx: &mut Context<Self>) {
        let id = self.active_id();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let running = this.update(cx, |this, cx| {
                    let session = this.tabs.by_id_mut(id).and_then(|tab| tab.usage.as_mut());
                    let Some(session) = session else {
                        return false;
                    };
                    match session.anim {
                        Some(anim) if anim.view(std::time::Instant::now()).is_some() => {
                            cx.notify();
                            true
                        }
                        Some(_) => {
                            session.settle_animation();
                            cx.notify();
                            false
                        }
                        None => false,
                    }
                });
                match running {
                    Ok(true) => continue,
                    _ => break,
                }
            }
        })
        .detach();
    }

    /// Marks a folder for review, or clears the mark.
    pub(crate) fn usage_set_mark(
        &mut self,
        path: &Path,
        bytes: u64,
        on: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.tab_mut().usage.as_mut() else {
            return;
        };
        session.set_mark(path, bytes, on);
        cx.notify();
    }

    /// Collapses the Cleanup group of `reclaim`, or opens it again.
    pub(crate) fn usage_toggle_cleanup_group(&mut self, reclaim: Reclaim, cx: &mut Context<Self>) {
        let Some(session) = self.tab_mut().usage.as_mut() else {
            return;
        };
        session.toggle_cleanup_group(reclaim);
        cx.notify();
    }

    /// Opens the review dialog over the marks.
    pub(crate) fn usage_open_review(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.tab_mut().usage.as_mut() else {
            return;
        };
        if !session.review_ready() {
            return;
        }
        session.review = true;
        cx.notify();
    }

    /// Whether something drawn over the map owns the pointer: a dialog, the
    /// review or a context menu. Their scrims do not occlude the map's
    /// window-level handlers, so the map asks before it hovers, pans, zooms or
    /// selects; otherwise the map behind a dialog keeps reacting.
    pub(crate) fn usage_pointer_blocked(&self) -> bool {
        self.dialogs.is_open()
            || self.menu.is_some()
            || self.usage().is_some_and(|session| session.review)
    }

    /// Forgets what the pointer was over once something covers the map: the
    /// hover card is painted over everything, a dialog opened from the
    /// keyboard included. `true` when there was a hover to forget.
    pub(crate) fn usage_drop_blocked_hover(&mut self) -> bool {
        if !self.usage_pointer_blocked() {
            return false;
        }
        self.tab_mut()
            .usage
            .as_mut()
            .is_some_and(|session| session.hover_tile.take().is_some())
    }

    /// Closes the review dialog, keeping the marks.
    pub(crate) fn usage_close_review(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = self.tab_mut().usage.as_mut() {
            session.review = false;
        }
        cx.notify();
    }

    /// The review dialog's default: the marked folders go to the Trash through
    /// the same job Del uses.
    pub(crate) fn usage_review_trash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.tab_mut().usage.as_mut() else {
            return;
        };
        let paths = session.marks.paths();
        session.review = false;
        self.trash_paths(paths, window, cx);
        cx.notify();
    }

    /// The review dialog's "Delete permanently…": the marked folders, through
    /// the confirmation every permanent deletion asks for.
    pub(crate) fn usage_review_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.tab_mut().usage.as_mut() else {
            return;
        };
        let paths = session.marks.paths();
        session.review = false;
        if paths.is_empty() {
            cx.notify();
            return;
        }
        let names: Vec<String> = paths
            .iter()
            .map(|path| {
                path.file_name()
                    .map_or_else(|| path.to_string_lossy(), |name| name.to_string_lossy())
                    .into_owned()
            })
            .collect();
        self.open_dialog(
            crate::explorer::ops::DialogKind::DeletePermanently,
            &names,
            crate::explorer::ops::DialogAction::DeletePermanently(paths),
            window,
            cx,
        );
        cx.notify();
    }

    /// Switches the view's page.
    pub(crate) fn usage_set_page(
        &mut self,
        page: crate::explorer::usage::TabPage,
        cx: &mut Context<Self>,
    ) {
        if let Some(session) = self.tab_mut().usage.as_mut()
            && session.set_page(page)
        {
            cx.notify();
        }
    }

    /// Switches the chart the Usage page draws.
    pub(crate) fn usage_set_chart(
        &mut self,
        chart: crate::explorer::usage::ChartKind,
        cx: &mut Context<Self>,
    ) {
        if let Some(session) = self.tab_mut().usage.as_mut()
            && session.set_chart(chart)
        {
            cx.notify();
        }
    }
}

fn touches_root(affected: &Affected, root: &Path) -> bool {
    match affected {
        Affected::Everything => true,
        Affected::Folders(folders) => folders.iter().any(|folder| {
            matches!(folder, Location::Directory(path) if path.starts_with(root) || root.starts_with(path))
        }),
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::indexing_slicing)]
#[path = "usage_tests.rs"]
mod tests;

#[cfg(test)]
mod plan_tests;
