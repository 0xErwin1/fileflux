//! The disk usage list: what one row of it is, the rows of a folder, and the
//! text the view puts beside them.
//!
//! The list ranks a folder's children by size, and the chart shares its
//! selection. Everything here is a value computed from the session and its
//! tree — the rows, the totals line, the menu of the view, the confirmation a
//! network mount needs and the free-space note after a cleanup — so each one is
//! checkable without a window (see [`super::tests`]).

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use fileflux::core::btrfs::Excluded;
use fileflux::core::places::format_bytes;
use fileflux::core::usage::{Item, PartialRow, Row, UsageTree};

use super::session::{Phase, UsageSession, VolumeFree};
use super::{ANALYZE_LABEL, MAX_LIST_ROWS};
use crate::explorer::inspector::du_auto_allowed;
use crate::explorer::ops::{MenuCommand, MenuItemSpec, MenuRow};
/// What a row is, for its icon and what activating it does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ShownKind {
    Folder,
    File,
    /// The files of a folder that are not listed one by one.
    Other,
    /// A folder the analysis did not enter; it has no size.
    Excluded(Excluded),
}

/// One row of the list, as drawn.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ShownRow {
    pub(crate) path: PathBuf,
    /// The name, lossy.
    pub(crate) name: String,
    pub(crate) kind: ShownKind,
    pub(crate) bytes: u64,
    /// Entries below a folder, files in the bucket, 0 for a file.
    pub(crate) items: u64,
    pub(crate) incomplete: bool,
    /// Share of the shown folder's total, for the bar (0 to 1).
    pub(crate) share: f32,
    /// How deep under the shown folder (expanded children are indented).
    pub(crate) depth: usize,
    pub(crate) expandable: bool,
    pub(crate) expanded: bool,
    /// The walk has not finished this row: its numbers are still growing.
    pub(crate) pending: bool,
}

/// The totals of the shown folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Summary {
    pub(crate) bytes: u64,
    pub(crate) items: u64,
    pub(crate) incomplete: bool,
}

/// What activating a row (double click, Enter) does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Activation {
    /// Show the usage of this folder.
    Drill(PathBuf),
    /// Open this file as usual.
    Open(PathBuf),
    None,
}

/// How many excluded folders the footer names before it cuts the list.
const NAMED_EXCLUSIONS: usize = 3;

impl UsageSession {
    /// What the footer says is left out: the folders excluded directly under
    /// the shown one, by name, or else the rule.
    pub(crate) fn boundary_note(&self) -> String {
        let names: Vec<&OsStr> = match &self.phase {
            Phase::Ready(tree) => tree.find(&self.shown).map_or_else(Vec::new, |id| {
                tree.excluded(id)
                    .into_iter()
                    .map(|(name, _)| name)
                    .collect()
            }),
            Phase::Walking(partial) | Phase::Stopped(partial) => partial
                .excluded
                .iter()
                .map(|(name, _)| name.as_os_str())
                .collect(),
            Phase::Ask | Phase::Failed(_) => Vec::new(),
        };
        if names.is_empty() {
            return "links and other drives are not entered".to_owned();
        }
        let mut listed: Vec<_> = names
            .iter()
            .take(NAMED_EXCLUSIONS)
            .map(|name| name.to_string_lossy())
            .collect();
        if names.len() > NAMED_EXCLUSIONS {
            listed.push("\u{2026}".into());
        }
        format!("not counted: {}", listed.join(", "))
    }
}

/// The row of a folder of `dir` that was not entered.
pub(super) fn excluded_row(dir: &Path, name: &OsStr, reason: Excluded, depth: usize) -> ShownRow {
    ShownRow {
        path: dir.join(name),
        name: format!("{} ({})", name.to_string_lossy(), reason.label()),
        kind: ShownKind::Excluded(reason),
        bytes: 0,
        items: 0,
        incomplete: false,
        share: 0.0,
        depth,
        expandable: false,
        expanded: false,
        pending: false,
    }
}

/// The path an item stands for.
pub(crate) fn item_path(tree: &UsageTree, item: Item) -> PathBuf {
    match item {
        Item::Folder(id) | Item::OtherFiles(id) => tree.path_of(id),
        Item::File { dir, index } => tree
            .items(dir)
            .into_iter()
            .find(|(candidate, _)| *candidate == Item::File { dir, index })
            .map(|(candidate, bytes)| tree.row(candidate, bytes, 0).path)
            .unwrap_or_default(),
    }
}

/// What the list says in place of numbers while the user is asked.
pub(super) const ASK_NOTICE: &str =
    "Not measured: a network or phone mount can be slow and wake the device";

/// Whether measuring `path` waits for the user's go-ahead: the details
/// panel's decision for its size (see [`du_auto_allowed`]), so both ask on
/// the same folders. `confirmed` is the folder the user said to go on with.
pub(super) fn needs_confirmation(
    path: &Path,
    gvfs_root: Option<&Path>,
    confirmed: Option<&Path>,
) -> bool {
    !du_auto_allowed(path, gvfs_root, confirmed)
}

/// The tail of the status line after a cleanup: the estimated freed bytes
/// against what the volume reports free now (and the change since the
/// analysis). Empty until the volume has answered.
pub(super) fn free_space_note(freed: u64, free: &VolumeFree) -> String {
    let Some(now) = free.now else {
        return String::new();
    };
    let mut note = format!(
        " \u{b7} {} estimated, {} free on the volume",
        format_bytes(freed),
        format_bytes(now)
    );
    if let Some(before) = free.baseline {
        let change = match now.cmp(&before) {
            std::cmp::Ordering::Greater => format!("{} more", format_bytes(now - before)),
            std::cmp::Ordering::Equal => "no change".to_owned(),
            std::cmp::Ordering::Less => format!("{} less", format_bytes(before - now)),
        };
        note.push_str(&format!(" ({change} since the analysis)"));
    }
    note
}

pub(super) fn items_label(count: u64) -> String {
    if count == 1 {
        "1 item".to_owned()
    } else {
        format!("{count} items")
    }
}

pub(super) fn share(bytes: u64, total: u64) -> f32 {
    if total == 0 {
        0.0
    } else {
        (bytes as f64 / total as f64).min(1.0) as f32
    }
}

pub(super) fn partial_row(shown: &Path, row: &PartialRow, total: u64, walking: bool) -> ShownRow {
    ShownRow {
        path: shown.join(&row.name),
        name: row.name.to_string_lossy().into_owned(),
        kind: if row.is_folder {
            ShownKind::Folder
        } else {
            ShownKind::File
        },
        bytes: row.bytes,
        items: row.items,
        incomplete: row.incomplete,
        share: share(row.bytes, total),
        depth: 0,
        expandable: false,
        expanded: false,
        pending: walking && !row.done,
    }
}

pub(super) fn shown_row(row: Row, depth: usize, expanded: &BTreeSet<PathBuf>) -> ShownRow {
    let kind = match row.item {
        Item::Folder(_) => ShownKind::Folder,
        Item::File { .. } => ShownKind::File,
        Item::OtherFiles(_) => ShownKind::Other,
    };
    ShownRow {
        name: row.name.to_string_lossy().into_owned(),
        kind,
        bytes: row.bytes,
        items: row.items,
        incomplete: row.incomplete,
        share: row.share,
        depth,
        expandable: kind == ShownKind::Folder && row.items > 0,
        expanded: expanded.contains(&row.path),
        pending: false,
        path: row.path,
    }
}

pub(super) fn flatten(
    tree: &UsageTree,
    dir: fileflux::core::usage::NodeId,
    share_of: u64,
    expanded: &BTreeSet<PathBuf>,
    depth: usize,
    out: &mut Vec<ShownRow>,
) {
    for (item, bytes) in tree.items(dir) {
        if out.len() >= MAX_LIST_ROWS {
            return;
        }
        let row = shown_row(tree.row(item, bytes, share_of), depth, expanded);
        let open = row.expandable && row.expanded;
        out.push(row);
        if let (true, Item::Folder(child)) = (open, item) {
            flatten(tree, child, share_of, expanded, depth + 1, out);
        }
    }
    let excluded = tree.excluded(dir);
    if !excluded.is_empty() {
        let path = tree.path_of(dir);
        let room = MAX_LIST_ROWS.saturating_sub(out.len());
        out.extend(
            excluded
                .into_iter()
                .take(room)
                .map(|(name, reason)| excluded_row(&path, name, reason, depth)),
        );
    }
}

// --- menus ----------------------------------------------------------------------

/// The menu of a row of the list or a chart segment: the folder or file it
/// stands for, opened, shown where it lives, copied, trashed or deleted.
pub(crate) fn usage_menu_rows() -> Vec<MenuRow> {
    let item = |command, label, shortcut, danger| {
        MenuRow::Item(MenuItemSpec {
            shortcut,
            danger,
            ..MenuItemSpec::new(command, label)
        })
    };
    vec![
        item(MenuCommand::Open, "Open", Some("Enter"), false),
        item(
            MenuCommand::OpenContainingFolder,
            "Open containing folder",
            None,
            false,
        ),
        MenuRow::Separator,
        item(
            MenuCommand::CopyPath,
            "Copy path",
            Some("Ctrl+Shift+C"),
            false,
        ),
        MenuRow::Separator,
        item(MenuCommand::MoveToTrash, "Move to Trash", Some("Del"), true),
        item(
            MenuCommand::DeletePermanently,
            "Delete permanently\u{2026}",
            Some("Shift+Del"),
            true,
        ),
    ]
}

/// Where "Analyze Disk Usage" is offered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AnalyzeOffer {
    /// On the empty space of a real folder.
    pub(crate) folder: bool,
    /// On the one selected folder.
    pub(crate) selected_folder: bool,
}

/// What a menu offers: only a real folder (not the Trash, Recent, search
/// results or another usage view) has a folder to measure, either itself
/// (nothing selected) or the one selected folder.
pub(crate) fn analyze_offer(
    in_folder: bool,
    selected: usize,
    folder_selected: bool,
) -> AnalyzeOffer {
    AnalyzeOffer {
        folder: in_folder && selected == 0,
        selected_folder: in_folder && selected == 1 && folder_selected,
    }
}

/// Adds the row: at the end of the empty-space menu, and before the first
/// separator of a selected folder's menu (with its open-in rows).
pub(crate) fn add_analyze_row(rows: &mut Vec<MenuRow>, offer: AnalyzeOffer) {
    if !offer.folder && !offer.selected_folder {
        return;
    }
    let row = MenuRow::Item(MenuItemSpec::new(
        MenuCommand::AnalyzeDiskUsage,
        ANALYZE_LABEL,
    ));
    if offer.folder {
        rows.push(row);
    } else {
        let at = rows
            .iter()
            .position(|row| matches!(row, MenuRow::Separator))
            .unwrap_or(rows.len());
        rows.insert(at, row);
    }
}
