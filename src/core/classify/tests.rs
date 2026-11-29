//! What [`Kind`] and [`Reclaim`] decide, one rule per test: the positive
//! shape, the negative shape, and what is inherited.

#![allow(clippy::expect_used, clippy::indexing_slicing)]

use std::collections::HashSet;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt as _;

use super::fake::FakeTree;
use super::*;

fn folder_kind(name: &str) -> Option<Kind> {
    kind_of_folder_name(OsStr::new(name))
}

fn file_kind(name: &str) -> Kind {
    kind_of_file_name(OsStr::new(name))
}

#[test]
fn folder_names_announce_their_kind() {
    for (name, expected) in [
        ("src", Kind::Code),
        ("Projects", Kind::Code),
        ("worktrees", Kind::Code),
        (".cargo", Kind::Toolchain),
        (".local", Kind::Toolchain),
        ("node_modules", Kind::Toolchain),
        (".cache", Kind::Cache),
        ("Cache", Kind::Cache),
        ("__pycache__", Kind::Cache),
        ("Trash", Kind::Cache),
        ("target", Kind::Build),
        ("build", Kind::Build),
        ("dist", Kind::Build),
        (".next", Kind::Build),
        ("Pictures", Kind::Media),
        ("Music", Kind::Media),
        ("Documents", Kind::Documents),
        ("Downloads", Kind::Documents),
        ("Dropbox", Kind::Synced),
        ("OneDrive - Contoso", Kind::Synced),
        ("Dropbox (Contoso)", Kind::Synced),
        (".git", Kind::Git),
    ] {
        assert_eq!(folder_kind(name), Some(expected), "{name}");
    }
    assert_eq!(folder_kind("mystery"), None);
    assert_eq!(folder_kind("Documents 2024"), None);
}

#[test]
fn a_long_or_foreign_name_matches_nothing() {
    // Past the stack buffer for lowercasing: the prefix rule still works.
    let long = "OneDrive - Contoso Pharmaceuticals International";
    assert_eq!(folder_kind(long), Some(Kind::Synced));
    let unknown = "x".repeat(300);
    assert_eq!(folder_kind(&unknown), None);
    // A name that is not UTF-8 cannot be one of the curated names.
    assert_eq!(kind_of_folder_name(OsStr::from_bytes(b"\xffsrc")), None);
}

#[test]
fn a_file_takes_its_kind_from_the_file_categories() {
    for (name, expected) in [
        ("main.rs", Kind::Code),
        ("Cargo.toml", Kind::Code),
        ("a.PNG", Kind::Media),
        ("a.mkv", Kind::Media),
        ("a.flac", Kind::Media),
        ("tax.pdf", Kind::Documents),
        ("notes.md", Kind::Documents),
        ("backup.tar.gz", Kind::Archives),
        ("Makefile", Kind::Other),
        (".bashrc", Kind::Other),
        ("a.unknown", Kind::Other),
    ] {
        assert_eq!(file_kind(name), expected, "{name}");
    }
}

#[test]
fn a_files_category_wins_over_its_folder() {
    let mut tree = FakeTree::new();
    let cache = tree.folder(0, ".cache");
    let picture = tree.file(cache, "screenshot.png", 4096);
    assert_eq!(kind(&tree, cache), Kind::Cache);
    assert_eq!(kind(&tree, picture), Kind::Media);
    assert_eq!(
        kind_below(&tree, picture, Kind::Cache),
        Kind::Media,
        "a category beats the inherited kind"
    );
}

#[test]
fn a_file_without_a_category_inherits_its_folders_kind() {
    let mut tree = FakeTree::new();
    let target = tree.folder(0, "target");
    tree.file(0, "Cargo.toml", 10);
    let deps = tree.folder(target, "deps");
    let rlib = tree.file(deps, "libfoo.rlib", 4096);
    let rmeta = tree.file(deps, "libfoo.rmeta", 4096);
    let source = tree.file(deps, "foo.rs", 10);
    assert_eq!(kind(&tree, rlib), Kind::Build);
    assert_eq!(kind(&tree, rmeta), Kind::Build);
    assert_eq!(kind(&tree, source), Kind::Code, "a category still wins");
    assert_eq!(kind_below(&tree, rlib, Kind::Cache), Kind::Cache);
    assert_eq!(kind_of_file(OsStr::new("a.o"), Kind::Build), Kind::Build);
    assert_eq!(kind_of_file_name(OsStr::new("a.o")), Kind::Other);
    let loose = tree.file(0, "libfoo.rlib", 1);
    assert_eq!(
        kind(&tree, loose),
        Kind::Other,
        "the analysed root is nothing"
    );
}

#[test]
fn a_name_only_rule_does_not_override_inherited_build_output() {
    let mut tree = FakeTree::new();
    let target = tree.folder(0, "target");
    tree.file(0, "Cargo.toml", 10);
    let deps = tree.folder(target, "deps");
    assert_eq!(kind(&tree, deps), Kind::Build, "no mix.exs beside it");
    assert_eq!(kind_below(&tree, deps, Kind::Build), Kind::Build);
    // Reclaim rules are unchanged: still not reclaimable by itself, but
    // inherited from the target.
    assert_eq!(reclaim(&tree, deps), Some(Reclaim::CargoTarget));
    // Beside a mix.exs `deps` is the Elixir dependencies folder, as before.
    let mut elixir = FakeTree::new();
    elixir.file(0, "mix.exs", 10);
    let deps = elixir.folder(0, "deps");
    assert_eq!(kind(&elixir, deps), Kind::Toolchain);
    assert_eq!(reclaim(&elixir, deps), Some(Reclaim::ElixirBuild));
    // Outside build output the name still decides.
    let mut plain = FakeTree::new();
    let deps = plain.folder(0, "deps");
    assert_eq!(kind(&plain, deps), Kind::Toolchain);
}

#[test]
fn an_unknown_folder_inherits_the_kind_of_the_folder_holding_it() {
    let mut tree = FakeTree::new();
    let cache = tree.folder(0, ".cache");
    let app = tree.folder(cache, "some-app");
    let store = tree.folder(app, "store");
    assert_eq!(kind(&tree, app), Kind::Cache);
    assert_eq!(kind(&tree, store), Kind::Cache);
    assert_eq!(
        kind_below(&tree, store, Kind::Cache),
        Kind::Cache,
        "the top-down form agrees"
    );
    // A more specific name wins over the inherited kind.
    let target = tree.folder(cache, "target");
    assert_eq!(kind(&tree, target), Kind::Build);
    assert_eq!(kind_below(&tree, target, Kind::Cache), Kind::Build);
}

#[test]
fn an_unknown_folder_takes_the_kind_of_its_largest_recognisable_child() {
    let mut tree = FakeTree::new();
    let world = tree.folder(0, "world");
    let git = tree.folder(world, ".git");
    tree.file(git, "pack", 900);
    let documents = tree.folder(world, "Documents");
    tree.file(documents, "a.pdf", 100);
    assert_eq!(kind(&tree, world), Kind::Git);

    let mut other = FakeTree::new();
    let world = other.folder(0, "world");
    let git = other.folder(world, ".git");
    other.file(git, "pack", 100);
    let documents = other.folder(world, "Documents");
    other.file(documents, "a.pdf", 900);
    assert_eq!(kind(&other, world), Kind::Documents);

    // Two levels down is still within the fallback's reach.
    let mut deep = FakeTree::new();
    let checkout = deep.folder(0, "mystery");
    let inner = deep.folder(checkout, "big-checkout");
    let src = deep.folder(inner, "src");
    deep.file(src, "main.rs", 500);
    assert_eq!(kind(&deep, checkout), Kind::Code);
}

#[test]
fn the_dominant_fallback_looks_three_levels_down_and_no_further() {
    let mut tree = FakeTree::new();
    let unknown = tree.folder(0, "unknown");
    let mut cursor = unknown;
    for _ in 0..DOMINANT_LEVELS {
        cursor = tree.folder(cursor, "level");
    }
    let src = tree.folder(cursor, "src");
    tree.file(src, "main.rs", 500);
    assert_eq!(kind(&tree, unknown), Kind::Other);
}

#[test]
fn the_analysed_root_is_other_unless_its_name_says_otherwise() {
    let mut tree = FakeTree::new();
    let src = tree.folder(0, "src");
    tree.file(src, "main.rs", 500);
    assert_eq!(kind(&tree, 0), Kind::Other, "the root does not guess");
    assert_eq!(kind(&tree, src), Kind::Code, "its child still does");

    let named = FakeTree::rooted("Projects");
    assert_eq!(kind(&named, 0), Kind::Code);
}

#[test]
fn a_bare_git_store_is_git_whatever_it_is_called() {
    let mut tree = FakeTree::new();
    let store = tree.folder(0, "monorepo.git");
    tree.folded(store, "HEAD");
    tree.folder(store, "refs");
    tree.folder(store, "objects");
    assert!(is_git_store(&tree, store));
    assert_eq!(kind(&tree, store), Kind::Git);
    assert_eq!(reclaim(&tree, store), None, "a git store is not disposable");

    let mut other = FakeTree::new();
    let lookalike = other.folder(0, "lookalike");
    other.folded(lookalike, "HEAD");
    other.folder(lookalike, "objects");
    assert!(!is_git_store(&other, lookalike), "no refs");
    assert_ne!(kind(&other, lookalike), Kind::Git);
}

#[test]
fn a_checkout_whose_git_is_a_file_is_a_worktree() {
    let mut tree = FakeTree::new();
    let worktrees = tree.folder(0, "worktrees");
    let linked = tree.folder(worktrees, "fix");
    tree.folded(linked, ".git");
    let repo = tree.folder(worktrees, "repo");
    tree.folder(repo, ".git");
    assert!(is_worktree(&tree, linked));
    assert!(
        !is_worktree(&tree, repo),
        "an ordinary checkout has a folder"
    );
    assert!(!is_worktree(&tree, worktrees), "no .git at all");
}

#[test]
fn node_modules_is_reclaimable_only_beside_a_package_json() {
    let mut tree = FakeTree::new();
    let project = tree.folder(0, "app");
    tree.folded(project, "package.json");
    let modules = tree.folder(project, "node_modules");
    assert_eq!(reclaim(&tree, modules), Some(Reclaim::NodeModules));
    assert_eq!(
        reclaim_below(&tree, modules, None),
        Some(Reclaim::NodeModules)
    );
    let package = tree.folder(modules, "left-pad");
    assert_eq!(
        reclaim(&tree, package),
        Some(Reclaim::NodeModules),
        "inherited, so the treemap hatches it too"
    );

    let mut other = FakeTree::new();
    let loose = other.folder(0, "loose");
    let orphan = other.folder(loose, "node_modules");
    assert_eq!(reclaim(&other, orphan), None, "no package.json beside it");
}

#[test]
fn target_is_rust_build_output_only_beside_a_cargo_manifest() {
    let mut tree = FakeTree::new();
    let rust = tree.folder(0, "rust-thing");
    tree.folded(rust, "Cargo.toml");
    let target = tree.folder(rust, "target");
    assert_eq!(reclaim(&tree, target), Some(Reclaim::CargoTarget));
    assert_eq!(
        reclaim(&tree, target).map(Reclaim::label),
        Some("Rust build output")
    );

    let mut other = FakeTree::new();
    let javascript = other.folder(0, "js-thing");
    other.folded(javascript, "package.json");
    let target = other.folder(javascript, "target");
    assert_eq!(reclaim(&other, target), None);
}

#[test]
fn build_output_folders_need_a_project_marker_beside_them() {
    for marker in [
        "package.json",
        "build.gradle",
        "build.gradle.kts",
        "settings.gradle",
        "pom.xml",
        "CMakeLists.txt",
        "meson.build",
        "pyproject.toml",
        "setup.py",
    ] {
        for name in ["build", "dist", "out"] {
            let mut tree = FakeTree::new();
            let project = tree.folder(0, "project");
            tree.folded(project, marker);
            let output = tree.folder(project, name);
            assert_eq!(
                reclaim(&tree, output),
                Some(Reclaim::BuildOutput),
                "{name} beside {marker}"
            );
        }
    }

    let mut tree = FakeTree::new();
    let loose = tree.folder(0, "loose");
    for name in ["build", "dist", "out"] {
        let output = tree.folder(loose, name);
        assert_eq!(reclaim(&tree, output), None, "{name} with no marker");
        assert_eq!(
            kind(&tree, output),
            Kind::Build,
            "still coloured as build output"
        );
    }
}

#[test]
fn framework_build_caches_are_reclaimable_by_name() {
    for name in [
        ".next",
        ".nuxt",
        ".turbo",
        ".parcel-cache",
        ".svelte-kit",
        ".angular",
    ] {
        let mut tree = FakeTree::new();
        let cache = tree.folder(0, name);
        assert_eq!(
            reclaim(&tree, cache),
            Some(Reclaim::JavascriptBuild),
            "{name}"
        );
        assert_eq!(kind(&tree, cache), Kind::Build, "{name}");
    }
}

#[test]
fn python_caches_are_reclaimable_by_name() {
    for name in [
        "__pycache__",
        ".pytest_cache",
        ".mypy_cache",
        ".ruff_cache",
        ".tox",
    ] {
        let mut tree = FakeTree::new();
        let cache = tree.folder(0, name);
        assert_eq!(reclaim(&tree, cache), Some(Reclaim::PythonCaches), "{name}");
        assert_eq!(kind(&tree, cache), Kind::Cache, "{name}");
    }
}

#[test]
fn a_virtualenv_needs_its_pyvenv_cfg_inside_it() {
    for name in [".venv", "venv", "env"] {
        let mut tree = FakeTree::new();
        let project = tree.folder(0, "project");
        let venv = tree.folder(project, name);
        assert_eq!(
            reclaim(&tree, venv),
            None,
            "{name} with no pyvenv.cfg is just a folder"
        );
        tree.folded(venv, "pyvenv.cfg");
        assert_eq!(reclaim(&tree, venv), Some(Reclaim::PythonVenv), "{name}");
        assert_eq!(kind(&tree, venv), Kind::Toolchain, "{name}");
    }
}

#[test]
fn project_output_needs_its_own_manifest_beside_it() {
    let cases: [(&str, &[&str], Reclaim); 4] = [
        (
            "build.zig",
            &["zig-cache", ".zig-cache", "zig-out"],
            Reclaim::ZigBuild,
        ),
        ("mix.exs", &["_build", "deps"], Reclaim::ElixirBuild),
        ("pubspec.yaml", &[".dart_tool"], Reclaim::DartBuild),
        ("Podfile", &["Pods"], Reclaim::CocoaPods),
    ];
    for (marker, folders, reason) in cases {
        for name in folders {
            let mut tree = FakeTree::new();
            let project = tree.folder(0, "project");
            tree.folded(project, marker);
            let output = tree.folder(project, name);
            assert_eq!(
                reclaim(&tree, output),
                Some(reason),
                "{name} beside {marker}"
            );

            let mut other = FakeTree::new();
            let loose = other.folder(0, "loose");
            let orphan = other.folder(loose, name);
            assert_eq!(reclaim(&other, orphan), None, "{name} with no {marker}");
        }
    }
}

#[test]
fn caches_and_trash_are_reclaimable_by_name() {
    for name in [".cache", "cache", "Cache", "caches", ".ccache", ".sccache"] {
        let mut tree = FakeTree::new();
        let cache = tree.folder(0, name);
        assert_eq!(reclaim(&tree, cache), Some(Reclaim::Cache), "{name}");
        assert_eq!(kind(&tree, cache), Kind::Cache, "{name}");
    }
    for name in ["Trash", ".trash"] {
        let mut tree = FakeTree::new();
        let trash = tree.folder(0, name);
        assert_eq!(reclaim(&tree, trash), Some(Reclaim::Trash), "{name}");
    }
    let mut tree = FakeTree::new();
    let gradle = tree.folder(0, ".gradle");
    assert_eq!(reclaim(&tree, gradle), Some(Reclaim::GradleCache));
}

#[test]
fn everything_inside_a_reclaimable_folder_is_reclaimable_too() {
    let mut tree = FakeTree::new();
    let project = tree.folder(0, "app");
    tree.folded(project, "package.json");
    let modules = tree.folder(project, "node_modules");
    let package = tree.folder(modules, "left-pad");
    let dist = tree.folder(package, "dist");
    assert_eq!(reclaim(&tree, package), Some(Reclaim::NodeModules));
    assert_eq!(reclaim(&tree, dist), Some(Reclaim::NodeModules));
    assert_eq!(
        reclaim_below(&tree, dist, Some(Reclaim::NodeModules)),
        Some(Reclaim::NodeModules)
    );

    // A more specific reason inside wins over the inherited one.
    let rust = tree.folder(package, "native");
    tree.folded(rust, "Cargo.toml");
    let target = tree.folder(rust, "target");
    assert_eq!(reclaim(&tree, target), Some(Reclaim::CargoTarget));
}

#[test]
fn ordinary_folders_and_files_are_not_reclaimable() {
    let mut tree = FakeTree::new();
    let src = tree.folder(0, "src");
    tree.file(src, "main.rs", 500);
    assert_eq!(reclaim(&tree, src), None);
    assert_eq!(reclaim_below(&tree, src, None), None);
    let file = tree.file(0, "node_modules", 10);
    assert_eq!(
        reclaim(&tree, file),
        None,
        "a file is never a folder to delete"
    );
    assert_eq!(kind(&tree, file), Kind::Other);
}

#[test]
fn a_file_is_hatched_with_the_folder_holding_it() {
    let mut tree = FakeTree::new();
    let project = tree.folder(0, "app");
    tree.folded(project, "package.json");
    let modules = tree.folder(project, "node_modules");
    let kept = tree.file(modules, "index.js", 4096);
    assert_eq!(reclaim(&tree, kept), Some(Reclaim::NodeModules));
    assert_eq!(reclaim_below(&tree, kept, None), None, "nothing above it");
}

#[test]
fn every_kind_has_a_label_of_its_own() {
    let mut labels = HashSet::new();
    for kind in Kind::ALL {
        assert!(labels.insert(kind.label()), "{kind:?} reuses a label");
        assert!(!kind.label().is_empty());
    }
    assert_eq!(Kind::ALL.len(), labels.len());
    assert_eq!(Kind::ALL[Kind::ALL.len() - 1], Kind::Other);
    assert_eq!(Kind::default(), Kind::Other);
}

#[test]
fn every_reason_has_a_label_and_a_safety_note() {
    let mut labels = HashSet::new();
    for reason in Reclaim::ALL {
        assert!(labels.insert(reason.label()), "{reason:?} reuses a label");
        assert!(!reason.label().is_empty());
        assert!(!reason.note().is_empty(), "{reason:?} has no note");
    }
    assert_eq!(Reclaim::ALL.len(), labels.len());
}
