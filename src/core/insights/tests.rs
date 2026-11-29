//! The rules of "Worth a look" and of the cleanup finder: ranking, pruning,
//! what nests and what does not, and the boundaries (64 MiB, 30 days).

#![allow(clippy::expect_used, clippy::indexing_slicing)]

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::*;
use crate::core::classify::fake::FakeTree;

const GIB: u64 = 1024 * 1024 * 1024;
const SECS_PER_DAY: u64 = 24 * 60 * 60;
const NOW_SECS: u64 = 1_800_000_000;

fn now() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(NOW_SECS)
}

fn days_ago(days: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(NOW_SECS - days * SECS_PER_DAY)
}

/// A project of `bytes` in `node_modules`, beside its `package.json`.
fn project(tree: &mut FakeTree, name: &str, bytes: u64) -> (usize, usize) {
    let project = tree.folder(0, name);
    tree.folded(project, "package.json");
    let modules = tree.folder(project, "node_modules");
    tree.file(modules, "blob", bytes);
    (project, modules)
}

#[test]
fn findings_are_ranked_by_the_space_they_free() {
    let mut tree = FakeTree::new();
    let (_, modules) = project(&mut tree, "app", 5 * GIB);

    let projects = tree.folder(0, "projects");
    let old = tree.folder(projects, "old-checkout");
    tree.file(old, "main.rs", 3 * GIB);
    tree.set_modified(old, days_ago(90));

    let worktrees = tree.folder(0, "worktrees");
    let worktree = tree.folder(worktrees, "fix");
    tree.folded(worktree, ".git");
    tree.file(worktree, "main.rs", GIB);
    tree.set_modified(worktree, days_ago(45));

    let found = worth_a_look(&tree, now(), 10);
    let findings: Vec<Finding> = found.iter().map(|candidate| candidate.finding).collect();
    assert_eq!(
        findings,
        vec![
            Finding::Reclaimable(Reclaim::NodeModules),
            Finding::StaleExperiment { age_days: 90 },
            Finding::GitWorktree { age_days: 45 },
        ]
    );
    assert_eq!(found[0].id, modules);
    assert_eq!(found[0].bytes, 5 * GIB);
    assert_eq!(found[0].label(), "Node modules");
    assert_eq!(found[2].bytes, GIB);
}

#[test]
fn a_reclaimable_folder_is_reported_once_and_nothing_inside_it() {
    let mut tree = FakeTree::new();
    let (_, modules) = project(&mut tree, "app", 4 * GIB);
    let old = tree.folder(modules, ".cache");
    tree.file(old, "blob", 2 * GIB);
    let nested = tree.folder(modules, "left-pad");
    tree.folded(nested, "package.json");
    let nested_modules = tree.folder(nested, "node_modules");
    tree.file(nested_modules, "blob", GIB);

    let found = worth_a_look(&tree, now(), 10);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id, modules);
    assert_eq!(found[0].bytes, 7 * GIB, "the whole subtree counts once");
}

#[test]
fn findings_below_64_mib_are_pruned() {
    let mut tree = FakeTree::new();
    project(&mut tree, "app", MIN_BYTES - 1);
    assert!(worth_a_look(&tree, now(), 10).is_empty());

    let mut exact = FakeTree::new();
    project(&mut exact, "app", MIN_BYTES);
    assert_eq!(
        worth_a_look(&exact, now(), 10).len(),
        1,
        "the threshold includes its own size"
    );

    // Reclaimable folders whose total stays small are pruned as a group.
    let mut spread = FakeTree::new();
    for name in ["one", "two", "three"] {
        project(&mut spread, name, MIN_BYTES / 4);
    }
    assert!(worth_a_look(&spread, now(), 10).is_empty());
}

#[test]
fn a_stale_experiment_is_older_than_thirty_days() {
    let mut tree = FakeTree::new();
    let projects = tree.folder(0, "projects");
    let fresh = tree.folder(projects, "fresh");
    tree.file(fresh, "main.rs", GIB);
    tree.set_modified(fresh, days_ago(STALE_DAYS));
    let stale = tree.folder(projects, "stale");
    tree.file(stale, "main.rs", GIB);
    tree.set_modified(stale, days_ago(STALE_DAYS) - Duration::from_secs(1));

    let found = worth_a_look(&tree, now(), 10);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id, stale);
    assert_eq!(found[0].finding, Finding::StaleExperiment { age_days: 30 });
    assert_eq!(found[0].label(), "Stale experiment");
}

#[test]
fn a_stale_folder_outside_a_code_collection_is_not_an_experiment() {
    let mut tree = FakeTree::new();
    let documents = tree.folder(0, "Documents");
    let taxes = tree.folder(documents, "taxes");
    tree.file(taxes, "return.pdf", 4 * GIB);
    tree.set_modified(taxes, days_ago(400));
    assert!(worth_a_look(&tree, now(), 10).is_empty());

    // A named folder of another kind inside a code collection is not one
    // either, however old it is.
    let mut collection = FakeTree::new();
    let projects = collection.folder(0, "projects");
    let papers = collection.folder(projects, "Documents");
    collection.file(papers, "a.pdf", 4 * GIB);
    collection.set_modified(papers, days_ago(400));
    assert!(worth_a_look(&collection, now(), 10).is_empty());
}

#[test]
fn stale_findings_do_not_nest() {
    let mut tree = FakeTree::new();
    let projects = tree.folder(0, "projects");
    let outer = tree.folder(projects, "old");
    let inner = tree.folder(outer, "older");
    tree.file(inner, "main.rs", 2 * GIB);
    tree.set_modified(inner, days_ago(120));
    tree.set_modified(outer, days_ago(100));

    let found = worth_a_look(&tree, now(), 10);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id, outer);
    assert_eq!(found[0].bytes, 2 * GIB);
    assert_eq!(found[0].finding, Finding::StaleExperiment { age_days: 100 });
}

#[test]
fn findings_of_the_same_size_keep_the_walk_order() {
    let mut tree = FakeTree::new();
    let (_, first) = project(&mut tree, "app", 2 * GIB);
    let (_, second) = project(&mut tree, "web", 2 * GIB);
    let found = worth_a_look(&tree, now(), 10);
    assert_eq!(
        found
            .iter()
            .map(|candidate| candidate.id)
            .collect::<Vec<_>>(),
        vec![first, second]
    );
}

#[test]
fn the_limit_keeps_the_largest_findings() {
    let mut tree = FakeTree::new();
    let (_, small) = project(&mut tree, "app", GIB);
    let (_, big) = project(&mut tree, "web", 4 * GIB);
    let found = worth_a_look(&tree, now(), 1);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id, big);
    assert_ne!(found[0].id, small);
    assert!(worth_a_look(&tree, now(), 0).is_empty());
}

#[test]
fn everything_beneath_the_analysed_root_is_judged_but_the_root_is_not() {
    let mut tree = FakeTree::rooted(".cache");
    let app = tree.folder(0, "app");
    tree.file(app, "blob", 4 * GIB);
    let found = worth_a_look(&tree, now(), 10);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id, app);
    assert_eq!(found[0].finding, Finding::Reclaimable(Reclaim::Cache));
}

#[test]
fn the_cleanup_finder_groups_by_reason_biggest_group_first() {
    let mut tree = FakeTree::new();
    let (_, modules) = project(&mut tree, "app", 3 * GIB);
    let (_, more) = project(&mut tree, "web", GIB);
    let rust = tree.folder(0, "rust");
    tree.folded(rust, "Cargo.toml");
    let target = tree.folder(rust, "target");
    tree.file(target, "blob", 2 * GIB);

    let groups = cleanup_candidates(&tree);
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0].reclaim, Reclaim::NodeModules);
    assert_eq!(groups[0].label(), "Node modules");
    assert_eq!(groups[0].total, 4 * GIB);
    assert_eq!(
        groups[0]
            .folders
            .iter()
            .map(|folder| folder.id)
            .collect::<Vec<_>>(),
        vec![modules, more],
        "largest first"
    );
    assert_eq!(groups[1].reclaim, Reclaim::CargoTarget);
    assert_eq!(groups[1].total, 2 * GIB);
    assert_eq!(groups[1].folders[0].id, target);
}

#[test]
fn the_cleanup_finder_lists_the_topmost_folder_only() {
    let mut tree = FakeTree::new();
    let (_, modules) = project(&mut tree, "app", 3 * GIB);
    let package = tree.folder(modules, "left-pad");
    tree.folded(package, "package.json");
    let nested = tree.folder(package, "node_modules");
    tree.file(nested, "blob", 2 * GIB);

    let groups = cleanup_candidates(&tree);
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].folders.len(), 1);
    assert_eq!(groups[0].folders[0].id, modules);
    assert_eq!(groups[0].total, 5 * GIB);
}

#[test]
fn the_cleanup_finder_lists_even_tiny_folders() {
    let mut tree = FakeTree::new();
    let (_, modules) = project(&mut tree, "app", 1024);
    let groups = cleanup_candidates(&tree);
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].folders[0].id, modules);
    assert_eq!(groups[0].total, 1024);

    assert!(cleanup_candidates_at_least(&tree, MIN_BYTES).is_empty());
    assert_eq!(cleanup_candidates_at_least(&tree, 1024).len(), 1);
    assert!(cleanup_candidates_at_least(&tree, 1025).is_empty());
}

#[test]
fn the_cleanup_finder_keeps_a_group_per_reason_and_each_group_whole() {
    let mut tree = FakeTree::new();
    project(&mut tree, "app", 3 * GIB);
    let python = tree.folder(0, "python");
    let pycache = tree.folder(python, "__pycache__");
    tree.file(pycache, "module.pyc", GIB);
    let venv = tree.folder(python, "venv");
    tree.folded(venv, "pyvenv.cfg");
    tree.file(venv, "python", GIB);

    let groups = cleanup_candidates(&tree);
    assert_eq!(
        groups
            .iter()
            .map(|group| (group.reclaim, group.total))
            .collect::<Vec<_>>(),
        vec![
            (Reclaim::NodeModules, 3 * GIB),
            (Reclaim::PythonCaches, GIB),
            (Reclaim::PythonVenv, GIB),
        ]
    );
    assert_eq!(groups[1].label(), "Python caches");
}

/// A worktree of `bytes` with a `target` of `target_bytes` beside its Cargo.toml.
fn worktree_with_target(tree: &mut FakeTree, bytes: u64, target_bytes: u64) -> (usize, usize) {
    let worktrees = tree.folder(0, "worktrees");
    let worktree = tree.folder(worktrees, "fix");
    tree.folded(worktree, ".git");
    tree.folded(worktree, "Cargo.toml");
    tree.file(worktree, "main.rs", bytes);
    let target = tree.folder(worktree, "target");
    tree.file(target, "blob", target_bytes);
    (worktree, target)
}

#[test]
fn a_fresh_worktree_is_not_a_finding_and_its_target_surfaces() {
    let mut tree = FakeTree::new();
    let (worktree, target) = worktree_with_target(&mut tree, GIB, 2 * GIB);
    tree.set_modified(worktree, days_ago(2));
    let found = worth_a_look(&tree, now(), 10);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id, target);
    assert_eq!(found[0].finding, Finding::Reclaimable(Reclaim::CargoTarget));
}

#[test]
fn a_worktree_untouched_for_more_than_thirty_days_is_a_finding() {
    let mut tree = FakeTree::new();
    let (worktree, _) = worktree_with_target(&mut tree, GIB, 2 * GIB);
    tree.set_modified(worktree, days_ago(31));
    let found = worth_a_look(&tree, now(), 10);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id, worktree);
    assert_eq!(found[0].finding, Finding::GitWorktree { age_days: 31 });
    // Exactly thirty days is still the stale rule's boundary: not yet.
    tree.set_modified(worktree, days_ago(30));
    assert_eq!(
        worth_a_look(&tree, now(), 10)[0].finding,
        Finding::Reclaimable(Reclaim::CargoTarget)
    );
}

#[test]
fn a_worktree_of_unknown_age_is_not_zero_days_idle() {
    let mut tree = FakeTree::new();
    let (_, target) = worktree_with_target(&mut tree, GIB, 2 * GIB);
    let found = worth_a_look(&tree, now(), 10);
    assert_eq!(found.len(), 1, "no worktree line for an unknown age");
    assert_eq!(found[0].id, target);
}
