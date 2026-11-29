//! What a folder is, and whether the space it holds can be had back.
//!
//! The treemap colours a tile by the kind of data it holds and hatches the
//! ones whose space can be had back, so "what is it" and "can I delete it"
//! read off a tile at a glance. Both answers come from names, plus one cheap
//! shape test: [`Kind`] matches a curated list of known folder names, a file
//! takes its kind from the categories [`super::kinds`] already decides from
//! its extension (or, with none, from its folder), and [`Reclaim`] adds the sibling check where a name alone
//! is too common to trust — `target` is a build directory only beside a
//! `Cargo.toml`, `node_modules` only beside a `package.json`.
//!
//! Top-down: a folder's own name wins, otherwise it takes the kind of the
//! folder holding it (`node_modules/left-pad` is a toolchain, not "other"),
//! and a folder nobody named takes the kind of its largest recognisable
//! child up to [`DOMINANT_LEVELS`] levels down (`~/world` is mostly `.git`,
//! so it is git). Reclaimable space is inherited the same way, so everything
//! under a cache is hatched.
//!
//! Pure: nothing here touches the filesystem. The tree is reached through
//! [`UsageSource`], which the caller implements over its own measurement.

use std::cmp::Reverse;
use std::ffi::OsStr;
use std::time::SystemTime;

use super::kinds::FileCategory;

mod names;

#[cfg(test)]
pub(crate) mod fake;
#[cfg(test)]
mod tests;

use names::{LOWERED, Shape, lowered};

/// How many levels down an unknown folder looks for a recognisable child.
pub const DOMINANT_LEVELS: usize = 3;

/// A read-only view of a measured folder tree: what [`kind`], [`reclaim`]
/// and [`super::insights`] need, and nothing else.
///
/// The disk usage analysis implements it over its own tree. Ids are cheap to
/// copy. A folder's bytes are the bytes of its whole subtree, so no child is
/// ever larger than its parent, and its modified time is the newest one in
/// that subtree.
pub trait UsageSource {
    /// A folder or file of the tree.
    type Id: Copy + Eq;

    /// The folder the analysis started at.
    fn root(&self) -> Self::Id;

    /// The name of one entry, as the disk has it.
    fn name(&self, id: Self::Id) -> &OsStr;

    /// The bytes of a folder's whole subtree, or of one file.
    fn bytes(&self, id: Self::Id) -> u64;

    /// Whether the entry is a folder; a file has no children and no reason
    /// to be kept.
    fn is_folder(&self, id: Self::Id) -> bool;

    /// The entry's children, in the order the source ranks them. The files a
    /// scan folded away have no id and are only visible to
    /// [`Self::has_entry`].
    fn children(&self, id: Self::Id) -> Vec<Self::Id>;

    /// The folder holding this entry; `None` for the root.
    fn parent(&self, id: Self::Id) -> Option<Self::Id>;

    /// Whether the folder holds a direct entry with exactly this name,
    /// folded-away files included: the shape rules need to see a manifest
    /// that is too small to keep.
    fn has_entry(&self, id: Self::Id, name: &str) -> bool;

    /// The newest modified time in the subtree, `None` when unknown.
    fn modified(&self, id: Self::Id) -> Option<SystemTime>;
}

/// A kind of data, for colour. The declaration order is the legend's order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    /// Source code and checkouts.
    Code,
    /// Version-control object stores.
    Git,
    /// Compilers, package managers and their installs.
    Toolchain,
    /// Compiler and bundler output.
    Build,
    /// Caches and other regenerable state.
    Cache,
    /// Pictures, music, video and games.
    Media,
    /// Documents, downloads and the desktop.
    Documents,
    /// Folders a sync client owns.
    Synced,
    /// Archives and disk images.
    Archives,
    /// Nothing recognisable.
    #[default]
    Other,
}

impl Kind {
    /// Every kind, in legend order.
    pub const ALL: [Self; 10] = [
        Self::Code,
        Self::Git,
        Self::Toolchain,
        Self::Build,
        Self::Cache,
        Self::Media,
        Self::Documents,
        Self::Synced,
        Self::Archives,
        Self::Other,
    ];

    /// The legend label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Code => "Code",
            Self::Git => "Git",
            Self::Toolchain => "Toolchains",
            Self::Build => "Build output",
            Self::Cache => "Cache",
            Self::Media => "Media",
            Self::Documents => "Documents",
            Self::Synced => "Synced",
            Self::Archives => "Archives",
            Self::Other => "Other",
        }
    }
}

/// Why a folder's space can be had back. The declaration order is the order
/// the cleanup finder lists groups of equal size in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Reclaim {
    /// Installed npm dependencies.
    NodeModules,
    /// A Rust build directory.
    CargoTarget,
    /// The build output of a project, whatever builds it.
    BuildOutput,
    /// Gradle's caches.
    GradleCache,
    /// A JavaScript framework's build cache.
    JavascriptBuild,
    /// Python's bytecode and tool caches.
    PythonCaches,
    /// An installed Python virtualenv.
    PythonVenv,
    /// Zig's build directories.
    ZigBuild,
    /// Elixir's build directory and dependencies.
    ElixirBuild,
    /// Dart's and Flutter's build directory.
    DartBuild,
    /// CocoaPods' installed dependencies.
    CocoaPods,
    /// A cache of another program.
    Cache,
    /// Already deleted, still on disk.
    Trash,
}

impl Reclaim {
    /// Every reason, in the cleanup finder's order.
    pub const ALL: [Self; 13] = [
        Self::NodeModules,
        Self::CargoTarget,
        Self::BuildOutput,
        Self::GradleCache,
        Self::JavascriptBuild,
        Self::PythonCaches,
        Self::PythonVenv,
        Self::ZigBuild,
        Self::ElixirBuild,
        Self::DartBuild,
        Self::CocoaPods,
        Self::Cache,
        Self::Trash,
    ];

    /// The human label: the Cleanup tab's group heading.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::NodeModules => "Node modules",
            Self::CargoTarget => "Rust build output",
            Self::BuildOutput => "Build output",
            Self::GradleCache => "Gradle cache",
            Self::JavascriptBuild => "JavaScript build cache",
            Self::PythonCaches => "Python caches",
            Self::PythonVenv => "Python virtualenv",
            Self::ZigBuild => "Zig build output",
            Self::ElixirBuild => "Elixir build output",
            Self::DartBuild => "Dart build output",
            Self::CocoaPods => "CocoaPods dependencies",
            Self::Cache => "Cache",
            Self::Trash => "Trash",
        }
    }

    /// The short safety note: how the space comes back.
    #[must_use]
    pub const fn note(self) -> &'static str {
        match self {
            Self::NodeModules => "npm install or yarn puts them back",
            Self::CargoTarget => "cargo build puts it back",
            Self::BuildOutput => "The project's own build puts it back",
            Self::GradleCache => "The next Gradle build rebuilds it",
            Self::JavascriptBuild => "The next build regenerates it",
            Self::PythonCaches => "The next Python run regenerates them",
            Self::PythonVenv => "Recreate it, then reinstall the packages",
            Self::ZigBuild => "zig build puts it back",
            Self::ElixirBuild => "mix deps.get and mix compile put it back",
            Self::DartBuild => "The next dart or flutter build regenerates it",
            Self::CocoaPods => "pod install puts them back",
            Self::Cache => "The programs that wrote it rebuild it as needed",
            Self::Trash => "Already deleted; emptying the Trash frees it",
        }
    }
}

/// The kind a folder name announces on its own, if any.
#[must_use]
pub fn kind_of_folder_name(name: &OsStr) -> Option<Kind> {
    let mut buffer = [0; LOWERED];
    let lower = lowered(name, &mut buffer)?;
    names::rules(&lower).kind
}

/// The kind a file's own extension announces, `None` when its name belongs to
/// no category.
#[must_use]
pub fn category_kind_of_file_name(name: &OsStr) -> Option<Kind> {
    match FileCategory::of_name(name, false) {
        FileCategory::Images | FileCategory::Videos | FileCategory::Audio => Some(Kind::Media),
        FileCategory::Documents => Some(Kind::Documents),
        FileCategory::Archives => Some(Kind::Archives),
        FileCategory::Code => Some(Kind::Code),
        // `of_name(…, false)` never says `Folders`, and what it cannot place
        // is not its own.
        FileCategory::Folders | FileCategory::Other => None,
    }
}

/// The kind of a file on its name alone: its category, or [`Kind::Other`]
/// when it has none. Use [`kind_of_file`] where the folder holding it is
/// known.
#[must_use]
pub fn kind_of_file_name(name: &OsStr) -> Kind {
    category_kind_of_file_name(name).unwrap_or(Kind::Other)
}

/// The kind of a file inside a folder of kind `parent`: its category when its
/// name has one, otherwise the folder's own kind, so the `.rlib` and `.o`
/// files of a `target` are build output and not "other".
#[must_use]
pub fn kind_of_file(name: &OsStr, parent: Kind) -> Kind {
    category_kind_of_file_name(name).unwrap_or(parent)
}

/// The kind of `id` when the kind of the folder holding it is already known:
/// a caller classifying a whole tree top-down passes it and pays one pass
/// instead of an ancestor walk per node.
#[must_use]
pub fn kind_below<S: UsageSource>(src: &S, id: S::Id, parent: Kind) -> Kind {
    if !src.is_folder(id) {
        return kind_of_file(src.name(id), parent);
    }
    if let Some(kind) = own_folder_kind(src, id) {
        // Inside build output or a cache, a name alone (`deps`) does not
        // make a folder a toolchain: only a shape-confirmed reclaim rule, or
        // a name that is itself build output or cache, keeps its own kind.
        let inherits = matches!(parent, Kind::Build | Kind::Cache)
            && !matches!(kind, Kind::Build | Kind::Cache | Kind::Git)
            && own_reclaim(src, id).is_none();
        return if inherits { parent } else { kind };
    }
    // The analysed root answers to nothing above it, so it does not guess.
    if src.parent(id).is_none() {
        return Kind::Other;
    }
    if parent == Kind::Other {
        return dominant_kind(src, id).unwrap_or(Kind::Other);
    }
    parent
}

/// The kind of `id` on its own, walking the folders above it to inherit.
#[must_use]
pub fn kind<S: UsageSource>(src: &S, id: S::Id) -> Kind {
    let parent = src
        .parent(id)
        .map_or(Kind::Other, |parent| kind(src, parent));
    kind_below(src, id, parent)
}

/// Whether the folder is a git object store by its shape whatever it is
/// called: a bare repository, or a `.git` directory, holds `objects`, `refs`
/// and `HEAD`.
#[must_use]
pub fn is_git_store<S: UsageSource>(src: &S, id: S::Id) -> bool {
    src.is_folder(id)
        && src.has_entry(id, "objects")
        && src.has_entry(id, "refs")
        && src.has_entry(id, "HEAD")
}

/// Whether the folder is a checkout whose `.git` is a file rather than a
/// folder: a linked worktree, or a submodule.
#[must_use]
pub fn is_worktree<S: UsageSource>(src: &S, id: S::Id) -> bool {
    let native_git = OsStr::new(".git");
    src.is_folder(id)
        && src.has_entry(id, ".git")
        && !src
            .children(id)
            .into_iter()
            .any(|child| src.is_folder(child) && src.name(child) == native_git)
}

/// Why the space of `id` can be had back, given what the folder holding it
/// already decided. Reclaimable space is inherited: everything under a cache
/// is hatched too, files included, so a tile drawn inside one is hatched with
/// it.
#[must_use]
pub fn reclaim_below<S: UsageSource>(
    src: &S,
    id: S::Id,
    parent: Option<Reclaim>,
) -> Option<Reclaim> {
    if !src.is_folder(id) {
        // A file has no rule of its own: it is not a folder to delete.
        return parent;
    }
    own_reclaim(src, id).or(parent)
}

/// Why the space of `id` can be had back, walking the folders above it.
#[must_use]
pub fn reclaim<S: UsageSource>(src: &S, id: S::Id) -> Option<Reclaim> {
    let parent = src.parent(id).and_then(|parent| reclaim(src, parent));
    reclaim_below(src, id, parent)
}

/// The kind a folder's own name, or its shape, announces.
fn own_folder_kind<S: UsageSource>(src: &S, id: S::Id) -> Option<Kind> {
    kind_of_folder_name(src.name(id)).or_else(|| is_git_store(src, id).then_some(Kind::Git))
}

/// The kind of an unnamed folder, from what fills it: the kind of its largest
/// recognisable child, down the largest child for up to [`DOMINANT_LEVELS`].
fn dominant_kind<S: UsageSource>(src: &S, id: S::Id) -> Option<Kind> {
    let mut cursor = id;
    for _ in 0..DOMINANT_LEVELS {
        let mut folders: Vec<S::Id> = src
            .children(cursor)
            .into_iter()
            .filter(|&child| src.is_folder(child))
            .collect();
        folders.sort_by_key(|&child| Reverse(src.bytes(child)));
        let mut largest = None;
        for child in folders {
            if let Some(kind) = own_folder_kind(src, child) {
                return Some(kind);
            }
            if largest.is_none() {
                largest = Some(child);
            }
        }
        cursor = largest?;
    }
    None
}

/// Why a folder's own name makes it reclaimable, when the shape agrees.
fn own_reclaim<S: UsageSource>(src: &S, id: S::Id) -> Option<Reclaim> {
    let parent = src.parent(id);
    folder_reclaim(
        src.name(id),
        |marker| parent.is_some_and(|parent| src.has_entry(parent, marker)),
        |marker| src.has_entry(id, marker),
    )
}

/// Why a folder called `name` is reclaimable, given what its neighbourhood
/// holds: `beside` answers whether the folder holding it has an entry of a
/// name, `holds` whether the folder itself does. The one place the shape rules
/// are applied, for a tree already measured ([`reclaim`]) and for a walk that
/// sees a folder's entries as it lists them (the streamed cleanup candidates).
#[must_use]
pub fn folder_reclaim(
    name: &OsStr,
    beside: impl Fn(&str) -> bool,
    holds: impl Fn(&str) -> bool,
) -> Option<Reclaim> {
    let mut buffer = [0; LOWERED];
    let lower = lowered(name, &mut buffer)?;
    match names::rules(&lower).reclaim? {
        Shape::Always(reason) => Some(reason),
        Shape::Beside(reason, markers) => markers
            .iter()
            .any(|marker| beside(marker))
            .then_some(reason),
        Shape::Holds(reason, marker) => holds(marker).then_some(reason),
    }
}
