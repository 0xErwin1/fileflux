//! The curated folder names behind [`super::Kind`] and [`super::Reclaim`],
//! and the case folding that matches them.
//!
//! One `match` decides both, so a name cannot mean one kind here and another
//! reason there. The list is curated for a general desktop — source trees,
//! toolchains, caches, sync clients, and the build directories of the common
//! ecosystems — not copied from any one machine or tool: a folder a
//! particular program invents falls back to the dominant-child rule instead
//! of being named here.

use std::borrow::Cow;
use std::ffi::OsStr;

use super::{Kind, Reclaim};

/// Bytes a name up to this length is lowercased in, on the stack: a whole
/// disk is looked up twice for every folder, and a `String` per lookup is
/// most of what classifying costs. A longer name is rare enough to allocate.
pub(super) const LOWERED: usize = 32;

/// `name` in ASCII lowercase, without allocating when it fits in
/// [`LOWERED`]. `None` for a name that is not UTF-8: no curated name is, so
/// it can match nothing.
pub(super) fn lowered<'a>(name: &'a OsStr, buffer: &'a mut [u8; LOWERED]) -> Option<Cow<'a, str>> {
    let name = name.to_str()?;
    let Some(bytes) = buffer.get_mut(..name.len()) else {
        return Some(Cow::Owned(name.to_ascii_lowercase()));
    };
    bytes.copy_from_slice(name.as_bytes());
    bytes.make_ascii_lowercase();
    // ASCII lowercasing keeps UTF-8, and a non-ASCII name matches no entry
    // below anyway.
    Some(Cow::Borrowed(
        std::str::from_utf8(bytes).unwrap_or_default(),
    ))
}

/// What a folder name says about a folder on its own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Rules {
    pub(super) kind: Option<Kind>,
    pub(super) reclaim: Option<Shape>,
}

/// How a folder name makes a folder reclaimable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Shape {
    /// Reclaimable by its name alone.
    Always(Reclaim),
    /// Reclaimable only beside one of these entries in the folder holding it.
    Beside(Reclaim, &'static [&'static str]),
    /// Reclaimable only when the folder itself holds this entry.
    Holds(Reclaim, &'static str),
}

/// Files that mark a folder as a project whose `build`, `dist` or `out` is
/// output rather than documents.
const PROJECT_MARKERS: &[&str] = &[
    "package.json",
    "build.gradle",
    "build.gradle.kts",
    "settings.gradle",
    "settings.gradle.kts",
    "pom.xml",
    "CMakeLists.txt",
    "meson.build",
    "pyproject.toml",
    "setup.py",
    "setup.cfg",
    "Makefile",
];

/// The rules for a folder name, already lowercased.
pub(super) fn rules(lower: &str) -> Rules {
    let named = |kind: Kind| Rules {
        kind: Some(kind),
        reclaim: None,
    };
    let reclaimed = |kind: Kind, shape: Shape| Rules {
        kind: Some(kind),
        reclaim: Some(shape),
    };
    // A work or school account's sync folder carries the organisation:
    // `OneDrive - Contoso`, `Dropbox (Contoso)`.
    if lower.starts_with("onedrive - ") || lower.starts_with("dropbox (") {
        return named(Kind::Synced);
    }
    match lower {
        // Source trees, and the folders people keep them in.
        "src" | "source" | "sources" | "code" | "projects" | "repos" | "dev" | "work"
        | "workspace" | "workspaces" | "worktrees" | "sites" | "www" | "crates" | "packages"
        | "lib" | "app" | "apps" => named(Kind::Code),
        // Version-control stores. A bare repository has no `.git` name, so
        // its shape decides (see `is_git_store`).
        ".git" | ".hg" | ".svn" => named(Kind::Git),
        // Compilers, package managers, and the state they keep.
        ".cargo" | ".rustup" | ".npm" | ".yarn" | ".pnpm-store" | ".bun" | ".deno" | ".local"
        | ".m2" | ".pyenv" | ".nvm" | ".rbenv" | ".gem" | "go" | ".cabal" | ".ghcup" | ".stack"
        | ".opam" | ".julia" | ".dotnet" | ".android" | ".sdkman" | ".volta" | ".nuget"
        | ".conda" | "anaconda3" | "miniconda3" | ".espressif" | ".arduino15" | ".config" => {
            named(Kind::Toolchain)
        }
        // Installed dependencies: beside the manifest that installs them, or
        // holding the marker that says the folder really is what it is
        // called. `env` and `Pods` alone are too common to trust.
        "node_modules" => reclaimed(
            Kind::Toolchain,
            Shape::Beside(Reclaim::NodeModules, &["package.json"]),
        ),
        ".venv" | "venv" | "env" => reclaimed(
            Kind::Toolchain,
            Shape::Holds(Reclaim::PythonVenv, "pyvenv.cfg"),
        ),
        "deps" => reclaimed(
            Kind::Toolchain,
            Shape::Beside(Reclaim::ElixirBuild, &["mix.exs"]),
        ),
        "pods" => reclaimed(
            Kind::Toolchain,
            Shape::Beside(Reclaim::CocoaPods, &["Podfile"]),
        ),
        // Build output: only beside the manifest that builds it.
        "target" => reclaimed(
            Kind::Build,
            Shape::Beside(Reclaim::CargoTarget, &["Cargo.toml"]),
        ),
        "build" | "dist" | "out" => reclaimed(
            Kind::Build,
            Shape::Beside(Reclaim::BuildOutput, PROJECT_MARKERS),
        ),
        "_build" => reclaimed(
            Kind::Build,
            Shape::Beside(Reclaim::ElixirBuild, &["mix.exs"]),
        ),
        "zig-cache" | ".zig-cache" | "zig-out" => reclaimed(
            Kind::Build,
            Shape::Beside(Reclaim::ZigBuild, &["build.zig"]),
        ),
        ".dart_tool" => reclaimed(
            Kind::Build,
            Shape::Beside(Reclaim::DartBuild, &["pubspec.yaml"]),
        ),
        // Framework build caches, named by the framework that writes them.
        ".next" | ".nuxt" | ".turbo" | ".parcel-cache" | ".svelte-kit" | ".angular" => {
            reclaimed(Kind::Build, Shape::Always(Reclaim::JavascriptBuild))
        }
        // Python's bytecode and tool caches.
        "__pycache__" | ".pytest_cache" | ".mypy_cache" | ".ruff_cache" | ".tox" => {
            reclaimed(Kind::Cache, Shape::Always(Reclaim::PythonCaches))
        }
        ".gradle" => reclaimed(Kind::Cache, Shape::Always(Reclaim::GradleCache)),
        // Caches: whatever wrote them writes them again.
        ".cache" | "cache" | "caches" | ".ccache" | ".sccache" | "_cacache" => {
            reclaimed(Kind::Cache, Shape::Always(Reclaim::Cache))
        }
        // Already deleted, still on disk.
        "trash" | ".trash" => reclaimed(Kind::Cache, Shape::Always(Reclaim::Trash)),
        "pictures" | "photos" | "music" | "videos" | "movies" | "media" | "games" | "steam"
        | "steamlibrary" | "steamapps" | "emulation" => named(Kind::Media),
        "documents" | "desktop" | "downloads" | "books" | "notes" | "public" | "templates" => {
            named(Kind::Documents)
        }
        // Sync clients, including the folder a desktop client mounts.
        "sync" | "dropbox" | "nextcloud" | "onedrive" | "google drive" | "pclouddrive" | "mega"
        | "icloud drive" | "mobile documents" | "cloudstorage" => named(Kind::Synced),
        _ => Rules::default(),
    }
}
