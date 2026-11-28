//! "Worth a look" findings, and the cleanup finder, over a measured tree.
//!
//! The list answers "what could go" with three kinds of finding, each one a
//! folder a person can judge in a second: space that can be had back
//! ([`Reclaim`]), a git worktree left behind, and an experiment nobody has
//! written to in a month. Findings never nest, so their space is space that
//! really exists once, and anything smaller than [`MIN_BYTES`] is not worth
//! a line.
//!
//! The cleanup finder is the same walk without the ranking: every folder it
//! recognises as reclaimable, grouped by reason, so the Cleanup tab can offer
//! `node_modules` everywhere at once.
//!
//! Dropped, for want of a rule that does not read the disk: sync clients'
//! version history, sandbox layers and snapshots, container images, and the
//! caches of other systems (Windows' `Temp`, macOS' `DerivedData`). The
//! Trash already has [`super::trash`].

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::time::SystemTime;

use super::classify::{Kind, Reclaim, UsageSource, is_worktree, kind_below, reclaim_below};

#[cfg(test)]
mod tests;

/// Findings smaller than this are not worth a line.
pub const MIN_BYTES: u64 = 64 * 1024 * 1024;

/// A folder whose newest entry is older than this many days is a stale
/// experiment.
pub const STALE_DAYS: u64 = 30;

/// Seconds in a day.
const DAY_SECS: u64 = 24 * 60 * 60;

/// Why a folder is on the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Finding {
    /// Its space can be had back, for this reason.
    Reclaimable(Reclaim),
    /// A checkout whose `.git` is a file: a linked worktree or a submodule,
    /// `age_days` since anything in it changed.
    GitWorktree { age_days: u64 },
    /// A folder of a code collection nobody has written to for
    /// [`STALE_DAYS`]: an experiment that stayed, `age_days` old.
    StaleExperiment { age_days: u64 },
}

impl Finding {
    /// The line's title: the reason itself for reclaimable space.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Reclaimable(reason) => reason.label(),
            Self::GitWorktree { .. } => "Git worktree",
            Self::StaleExperiment { .. } => "Stale experiment",
        }
    }
}

/// One line of the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Candidate<Id> {
    /// The folder, from [`UsageSource::root`].
    pub id: Id,
    /// What clearing it frees.
    pub bytes: u64,
    pub finding: Finding,
}

impl<Id> Candidate<Id> {
    /// The line's title, as the "Worth a look" list heads it.
    #[must_use]
    pub fn label(&self) -> &'static str {
        self.finding.label()
    }
}

/// One reclaimable folder of a [`CleanupGroup`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CleanupFolder<Id> {
    pub id: Id,
    /// The bytes the folder holds.
    pub bytes: u64,
}

/// Every reclaimable folder the walk found for one reason, largest first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CleanupGroup<Id> {
    /// The reason the group shares.
    pub reclaim: Reclaim,
    /// The folders, largest first; equally large ones keep the walk's order.
    pub folders: Vec<CleanupFolder<Id>>,
    /// What removing every folder of the group frees.
    pub total: u64,
}

impl<Id> CleanupGroup<Id> {
    /// The group's heading.
    #[must_use]
    pub fn label(&self) -> &'static str {
        self.reclaim.label()
    }
}

/// What a folder's parent already decided, so the walk classifies top-down
/// once instead of walking the ancestors for every node.
#[derive(Clone, Copy)]
struct Edge {
    kind: Kind,
    reclaim: Option<Reclaim>,
}

/// The `limit` largest findings beneath the root, largest first. `now` is
/// passed in so the answer is testable.
#[must_use]
pub fn worth_a_look<S: UsageSource>(
    src: &S,
    now: SystemTime,
    limit: usize,
) -> Vec<Candidate<S::Id>> {
    let root = src.root();
    let edge = Edge {
        kind: kind_below(src, root, Kind::Other),
        reclaim: reclaim_below(src, root, None),
    };
    let mut found = Vec::new();
    for child in src.children(root) {
        visit(src, child, edge, now, &mut found);
    }
    found.sort_by_key(|candidate| Reverse(candidate.bytes));
    found.truncate(limit);
    found
}

/// Every reclaimable folder beneath the root, grouped by reason, with no
/// size limit at all: the finder lists everything it recognises.
#[must_use]
pub fn cleanup_candidates<S: UsageSource>(src: &S) -> Vec<CleanupGroup<S::Id>> {
    cleanup_candidates_at_least(src, 0)
}

/// [`cleanup_candidates`] for the folders of at least `min_bytes`.
#[must_use]
pub fn cleanup_candidates_at_least<S: UsageSource>(
    src: &S,
    min_bytes: u64,
) -> Vec<CleanupGroup<S::Id>> {
    let root = src.root();
    let inherited = reclaim_below(src, root, None);
    let mut found: BTreeMap<Reclaim, Vec<CleanupFolder<S::Id>>> = BTreeMap::new();
    for child in src.children(root) {
        collect(src, child, inherited, min_bytes, &mut found);
    }
    let mut groups: Vec<CleanupGroup<S::Id>> = found
        .into_iter()
        .map(|(reclaim, mut folders)| {
            folders.sort_by_key(|folder| Reverse(folder.bytes));
            let total: u64 = folders.iter().map(|folder| folder.bytes).sum();
            CleanupGroup {
                reclaim,
                folders,
                total,
            }
        })
        .collect();
    // Equally large groups keep the declaration order of the reasons.
    groups.sort_by_key(|group| Reverse(group.total));
    groups
}

/// One node of the "Worth a look" walk: what is beneath it is only looked at
/// when nothing about it is a finding, so findings never nest.
fn visit<S: UsageSource>(
    src: &S,
    id: S::Id,
    parent: Edge,
    now: SystemTime,
    found: &mut Vec<Candidate<S::Id>>,
) {
    if !src.is_folder(id) {
        return;
    }
    let bytes = src.bytes(id);
    // Nothing beneath a folder smaller than `MIN_BYTES` can reach it either.
    if bytes < MIN_BYTES {
        return;
    }
    if let Some(reason) = reclaim_below(src, id, parent.reclaim) {
        found.push(Candidate {
            id,
            bytes,
            finding: Finding::Reclaimable(reason),
        });
        return;
    }
    let kind = kind_below(src, id, parent.kind);
    if is_worktree(src, id) {
        found.push(Candidate {
            id,
            bytes,
            finding: Finding::GitWorktree {
                age_days: age_days(src, id, now),
            },
        });
        return;
    }
    // An experiment is a checkout of a code collection: an unnamed folder
    // inside a code-like one, where a named folder keeps its own kind.
    if parent.kind == Kind::Code
        && kind == Kind::Code
        && let Some(age) = stale_days(src, id, now)
    {
        found.push(Candidate {
            id,
            bytes,
            finding: Finding::StaleExperiment { age_days: age },
        });
        return;
    }
    let below = Edge {
        kind,
        reclaim: None,
    };
    for child in src.children(id) {
        visit(src, child, below, now, found);
    }
}

/// How long ago anything in the subtree changed, in days; 0 when unknown.
fn age_days<S: UsageSource>(src: &S, id: S::Id, now: SystemTime) -> u64 {
    src.modified(id)
        .and_then(|newest| now.duration_since(newest).ok())
        .map_or(0, |age| age.as_secs() / DAY_SECS)
}

/// The age of a folder untouched for longer than [`STALE_DAYS`], in days.
fn stale_days<S: UsageSource>(src: &S, id: S::Id, now: SystemTime) -> Option<u64> {
    let age = now.duration_since(src.modified(id)?).ok()?;
    (age.as_secs() > STALE_DAYS * DAY_SECS).then_some(age.as_secs() / DAY_SECS)
}

/// One node of the cleanup walk: the topmost reclaimable folders, grouped by
/// reason.
fn collect<S: UsageSource>(
    src: &S,
    id: S::Id,
    parent: Option<Reclaim>,
    min_bytes: u64,
    groups: &mut BTreeMap<Reclaim, Vec<CleanupFolder<S::Id>>>,
) {
    if !src.is_folder(id) {
        return;
    }
    let bytes = src.bytes(id);
    if let Some(reason) = reclaim_below(src, id, parent) {
        if bytes >= min_bytes {
            groups
                .entry(reason)
                .or_default()
                .push(CleanupFolder { id, bytes });
        }
        // Topmost only: a `node_modules` inside a `node_modules` goes with it.
        return;
    }
    for child in src.children(id) {
        collect(src, child, None, min_bytes, groups);
    }
}
