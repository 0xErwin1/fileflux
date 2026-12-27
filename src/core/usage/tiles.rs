//! The tile graph of an analysis: what the treemap draws, and all it needs.
//!
//! [`crate::core::treemap`] is display-independent on purpose: it lays out any
//! tree that answers its [`Tree`] trait and reports the ids it was given. An
//! analysis indexes folders with [`NodeId`] and keeps a folder's files inside
//! that folder, so its own ids cannot name a file tile. This module builds the
//! missing layer: one [`UsageTiles`] per drawn folder, whose ids are dense
//! `u32` indices into a vector of nodes, folders and files alike.
//!
//! The graph is built lazily, because the treemap only asks for a node's
//! children when it draws it (down to the depth it draws): a folder nobody
//! looks at costs nothing beyond its parent's entry, however big the analysis
//! is. Each node carries what the view needs to draw it — bytes, item count,
//! name, kind and whether its space can be had back — so a tile is one lookup
//! away from its label, and a tile's path is recomposed from its ancestors.

use std::cell::RefCell;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;

use crate::core::classify::{self, Kind, Reclaim, UsageSource};
use crate::core::treemap::{Options, Size, Tile, TileId, Tree};
use crate::core::usage::{Item, NodeId, UsageTree};

/// What a folder's folded files are called on a tile: the analysis keeps them
/// as one bucket (see [`crate::core::usage::MAX_FILES_PER_FOLDER`]), and the
/// artboard names that bucket's tile `other`.
const OTHER_LABEL: &str = "other";

/// One node of the tile graph: a folder, a file the analysis kept, or a
/// folder's bucket of folded files.
#[derive(Debug)]
struct Node {
    size: u64,
    items: u64,
    /// The folder behind the node; `None` for a file or the folded bucket.
    folder: Option<NodeId>,
    kind: Kind,
    reclaim: Option<Reclaim>,
    name: OsString,
    /// The node this one is drawn inside; `None` for the graph's root.
    parent: Option<TileId>,
    /// The children, once the layout has asked for them.
    children: Option<Vec<TileId>>,
    /// A folder's folded files: it stands for no single entry, so it has no
    /// path of its own (its parent's folder holds them).
    bucket: bool,
}

impl Node {
    fn new(
        size: u64,
        items: u64,
        folder: Option<NodeId>,
        kind: Kind,
        reclaim: Option<Reclaim>,
        name: OsString,
        parent: Option<TileId>,
    ) -> Self {
        Self {
            size,
            items,
            folder,
            kind,
            reclaim,
            name,
            parent,
            children: None,
            bucket: false,
        }
    }

    /// The same node, marked as a folder's bucket of folded files.
    fn folded(mut self) -> Self {
        self.bucket = true;
        self
    }

    const fn is_folder(&self) -> bool {
        self.folder.is_some()
    }
}

/// The drawn subtree of one analysis, as the treemap sees it.
///
/// The root node stands for the folder being drawn (the analysis root, or one
/// it was drilled into); its children are that folder's ranked items. The
/// analysis is shared, not copied, so a graph can outlive the frame that built
/// it and be cached beside the layout it belongs to.
pub struct UsageTiles {
    tree: Arc<UsageTree>,
    nodes: RefCell<Vec<Node>>,
}

impl std::fmt::Debug for UsageTiles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UsageTiles")
            .field("root", &UsageSource::root(&*self.tree))
            .field("nodes", &self.nodes.borrow().len())
            .finish()
    }
}

impl UsageTiles {
    /// A graph of the folder `shown` of `tree`.
    pub fn new(tree: Arc<UsageTree>, shown: NodeId) -> Self {
        let kind = classify::kind(&*tree, shown);
        let reclaim = classify::reclaim(&*tree, shown);
        Self {
            nodes: RefCell::new(vec![Node::new(
                tree.total(shown),
                tree.item_count(shown),
                Some(shown),
                kind,
                reclaim,
                tree.path_of(shown)
                    .file_name()
                    .map_or_else(OsString::new, OsString::from),
                None,
            )]),
            tree,
        }
    }

    /// The node standing for the folder the view shows.
    pub const fn root(&self) -> TileId {
        0
    }

    /// The node standing for the folder `shown`.
    pub fn size(&self, id: TileId) -> u64 {
        self.with(id, |node| node.size).unwrap_or(0)
    }

    pub fn items(&self, id: TileId) -> u64 {
        self.with(id, |node| node.items).unwrap_or(0)
    }

    pub fn is_folder(&self, id: TileId) -> bool {
        self.with(id, Node::is_folder).unwrap_or(false)
    }

    pub fn kind(&self, id: TileId) -> Kind {
        self.with(id, |node| node.kind).unwrap_or_default()
    }

    pub fn reclaim(&self, id: TileId) -> Option<Reclaim> {
        self.with(id, |node| node.reclaim).unwrap_or(None)
    }

    /// The node's name, lossy.
    pub fn name(&self, id: TileId) -> String {
        self.with(id, |node| node.name.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// The folder behind the node, when it is a folder the analysis holds:
    /// what a drill opens and a selection names.
    pub fn folder(&self, id: TileId) -> Option<NodeId> {
        self.with(id, |node| node.folder).unwrap_or(None)
    }

    /// The node's path on disk, recomposed from its ancestors. A folder's
    /// bucket of folded files is that folder, so it answers with its path.
    pub fn path_of(&self, id: TileId) -> PathBuf {
        let mut names = Vec::new();
        let mut at = Some(id);
        while let Some(current) = at {
            let Some((name, parent, folder, bucket)) = self.with(current, |node| {
                (node.name.clone(), node.parent, node.folder, node.bucket)
            }) else {
                break;
            };
            let Some(parent) = parent else {
                names.push(self.tree.path_of(folder.unwrap_or(UsageTree::ROOT)).into());
                break;
            };
            if !bucket {
                names.push(name);
            }
            at = Some(parent);
        }
        let mut path = PathBuf::new();
        for name in names.into_iter().rev() {
            path.push(name);
        }
        path
    }

    /// Lays the drawn folder out for a map of `viewport`, in unzoomed pixels,
    /// and says how large the laid out content is (see
    /// [`crate::core::treemap::layout_wide`]).
    pub fn layout(&self, viewport: Size, options: &Options) -> (Vec<Tile>, Size) {
        crate::core::treemap::layout_wide(self, self.root(), viewport, options)
    }

    /// How many children the node has, as the layout asks for them.
    pub fn child_count(&self, id: TileId) -> usize {
        self.ensure(id);
        self.children_of(id).map_or(0, |children| children.len())
    }

    /// The child at `index`, in the order the folder ranks its entries.
    pub fn child(&self, id: TileId, index: usize) -> Option<TileId> {
        self.ensure(id);
        self.children_of(id)?.get(index).copied()
    }

    /// The node this one is drawn inside; `None` for the graph's root.
    pub fn parent(&self, id: TileId) -> Option<TileId> {
        self.with(id, |node| node.parent).unwrap_or(None)
    }

    /// Reads one node without copying it.
    fn with<T>(&self, id: TileId, read: impl FnOnce(&Node) -> T) -> Option<T> {
        self.nodes.borrow().get(id as usize).map(read)
    }

    /// The children of `id`, built once, the first time the layout asks for
    /// them.
    fn ensure(&self, id: TileId) {
        let Some((folder, kind, reclaim)) =
            self.with(id, |node| (node.folder, node.kind, node.reclaim))
        else {
            return;
        };
        let Some(folder) = folder else {
            return;
        };
        if self.with(id, |node| node.children.is_some()) != Some(false) {
            return;
        }
        let items = self.tree.items(folder);
        let mut built = Vec::with_capacity(items.len());
        let mut nodes = self.nodes.borrow_mut();
        for (item, bytes) in items {
            let offset = TileId::try_from(nodes.len()).unwrap_or(TileId::MAX);
            let child = offset;
            let (name, folder, kind, reclaim, counted, bucket) = match item {
                Item::Folder(child) => (
                    self.tree.name_of(child).to_owned(),
                    Some(child),
                    classify::kind_below(&*self.tree, child, kind),
                    classify::reclaim_below(&*self.tree, child, reclaim),
                    self.tree.item_count(child),
                    false,
                ),
                Item::File { .. } => {
                    let name = self.tree.item_name(item);
                    (
                        name.to_owned(),
                        None,
                        classify::kind_of_file(name, kind),
                        reclaim,
                        0,
                        false,
                    )
                }
                Item::OtherFiles(_) => (
                    OsString::from(OTHER_LABEL),
                    None,
                    kind,
                    reclaim,
                    self.tree.row(item, bytes, 0).items,
                    true,
                ),
            };
            let node = Node::new(bytes, counted, folder, kind, reclaim, name, Some(id));
            nodes.push(if bucket { node.folded() } else { node });
            built.push(child);
        }
        if let Some(node) = nodes.get_mut(id as usize) {
            node.children = Some(built);
        }
    }

    fn children_of(&self, id: TileId) -> Option<Vec<TileId>> {
        self.with(id, |node| node.children.clone()).flatten()
    }
}

impl Tree for UsageTiles {
    fn size(&self, id: TileId) -> u64 {
        UsageTiles::size(self, id)
    }

    fn is_folder(&self, id: TileId) -> bool {
        UsageTiles::is_folder(self, id)
    }

    fn child_count(&self, id: TileId) -> usize {
        UsageTiles::child_count(self, id)
    }

    fn child(&self, id: TileId, index: usize) -> Option<TileId> {
        UsageTiles::child(self, id, index)
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::indexing_slicing, clippy::panic)]
mod tests {
    use super::*;
    use crate::core::treemap::Kind as TileKind;
    use crate::core::usage::tests::{Scratch, run};
    use std::fs;
    use std::path::Path;

    fn tiles(root: &Path) -> (Arc<UsageTree>, UsageTiles) {
        let tree = Arc::new(run(root).expect("an analysis"));
        let shown = tree.find(root).expect("the root");
        let tiles = UsageTiles::new(Arc::clone(&tree), shown);
        (tree, tiles)
    }

    fn children(tiles: &UsageTiles, id: TileId) -> Vec<TileId> {
        (0..tiles.child_count(id))
            .filter_map(|index| tiles.child(id, index))
            .collect()
    }

    fn child_named(tiles: &UsageTiles, id: TileId, name: &str) -> TileId {
        children(tiles, id)
            .into_iter()
            .find(|child| tiles.name(*child) == name)
            .unwrap_or_else(|| panic!("no child named {name}"))
    }

    #[test]
    fn the_children_of_a_folder_are_its_ranked_items() {
        let scratch = Scratch::new("tiles-ranked").expect("scratch");
        let root = scratch.path();
        fs::create_dir_all(root.join("big")).expect("big");
        fs::create_dir_all(root.join("small")).expect("small");
        fs::write(root.join("big/far.bin"), vec![1u8; 300_000]).expect("far");
        fs::write(root.join("small/one.bin"), vec![1u8; 40_000]).expect("one");
        fs::write(root.join("loose.bin"), vec![1u8; 20_000]).expect("loose");
        let (tree, tiles) = tiles(root);

        let ranked = children(&tiles, tiles.root());
        let names: Vec<String> = ranked.iter().map(|id| tiles.name(*id)).collect();
        assert_eq!(names, ["big", "small", "loose.bin"]);

        let folder = ranked[0];
        assert!(tiles.is_folder(folder));
        assert_eq!(tiles.path_of(folder), root.join("big"));
        assert_eq!(
            tiles.folder(folder).map(|id| tree.path_of(id)),
            Some(root.join("big"))
        );
        assert_eq!(
            tiles.size(folder),
            tree.total(tree.find(&root.join("big")).expect("big"))
        );
        assert_eq!(tiles.items(folder), 1, "far.bin");

        let file = ranked[2];
        assert!(!tiles.is_folder(file));
        assert_eq!(tiles.folder(file), None, "a file is not a folder to open");
        assert_eq!(tiles.path_of(file), root.join("loose.bin"));
        assert_eq!(tiles.child_count(file), 0);
        assert!(tiles.size(file) > 0);

        // Every byte of the folder is in exactly one of its tiles.
        let drawn: u64 = ranked.iter().map(|id| tiles.size(*id)).sum();
        assert_eq!(
            drawn + tree.own_bytes(UsageTree::ROOT),
            tree.total(UsageTree::ROOT)
        );
    }

    #[test]
    fn a_tile_carries_the_kind_and_the_reclaim_of_its_folder() {
        let scratch = Scratch::new("tiles-kind").expect("scratch");
        let root = scratch.path();
        fs::create_dir_all(root.join("project/target/debug")).expect("target");
        fs::write(root.join("project/Cargo.toml"), b"[package]").expect("manifest");
        fs::write(root.join("project/target/debug/app"), vec![3u8; 120_000]).expect("app");
        let (_, tiles) = tiles(root);

        let project = child_named(&tiles, tiles.root(), "project");
        let target = child_named(&tiles, project, "target");

        assert_eq!(tiles.reclaim(target), Some(Reclaim::CargoTarget));
        let deeper = children(&tiles, target)
            .into_iter()
            .next()
            .expect("a child of the build output");
        assert_eq!(
            tiles.reclaim(deeper),
            Some(Reclaim::CargoTarget),
            "reclaimable space is inherited, so everything under a target is hatched"
        );
    }

    #[test]
    fn a_build_output_file_and_its_deps_folder_are_build_not_other_or_toolchain() {
        use crate::core::classify::Kind;
        let scratch = Scratch::new("tiles-cargo-kind").expect("scratch");
        let root = scratch.path();
        let deps = root.join("proj/target/debug/deps");
        fs::create_dir_all(&deps).expect("deps");
        fs::write(root.join("proj/Cargo.toml"), b"[package]").expect("manifest");
        fs::write(deps.join("libfoo.rlib"), vec![1u8; 100_000]).expect("rlib");
        fs::write(deps.join("libfoo.rmeta"), vec![1u8; 90_000]).expect("rmeta");
        let (_tree, tiles) = tiles(root);
        let mut at = child_named(&tiles, tiles.root(), "proj");
        for name in ["target", "debug", "deps"] {
            at = child_named(&tiles, at, name);
            assert_eq!(tiles.kind(at), Kind::Build, "{name}");
        }
        for name in ["libfoo.rlib", "libfoo.rmeta"] {
            let file = child_named(&tiles, at, name);
            assert_eq!(tiles.kind(file), Kind::Build, "{name}");
        }
    }

    #[test]
    fn the_folded_files_are_one_tile_that_keeps_its_count() {
        let scratch = Scratch::new("tiles-others").expect("scratch");
        let root = scratch.path();
        let report = crate::core::usage::MAX_FILES_PER_FOLDER + 7;
        for index in 0..report {
            fs::write(root.join(format!("file-{index:04}.bin")), vec![1u8; 4_000]).expect("a file");
        }
        let (tree, tiles) = tiles(root);

        let bucket = child_named(&tiles, tiles.root(), OTHER_LABEL);
        assert!(!tiles.is_folder(bucket));
        assert_eq!(tiles.items(bucket), 7, "the files the walk folded");
        assert_eq!(tiles.path_of(bucket), root);
        assert!(tiles.size(bucket) > 0);

        let drawn: u64 = children(&tiles, tiles.root())
            .iter()
            .map(|id| tiles.size(*id))
            .sum();
        assert_eq!(
            drawn + tree.own_bytes(UsageTree::ROOT),
            tree.total(UsageTree::ROOT)
        );
    }

    #[test]
    fn the_analysis_answers_as_a_usage_source() {
        let scratch = Scratch::new("tiles-source").expect("scratch");
        let root = scratch.path();
        fs::create_dir_all(root.join("big")).expect("big");
        fs::create_dir_all(root.join("small")).expect("small");
        fs::write(root.join("Cargo.toml"), b"[package]").expect("manifest");
        fs::write(root.join("big/far.bin"), vec![1u8; 300_000]).expect("far");
        fs::write(root.join("small/one.bin"), vec![1u8; 40_000]).expect("one");
        let tree = run(root).expect("an analysis");

        assert_eq!(tree.root(), UsageTree::ROOT);
        assert_eq!(tree.name(tree.root()), root.file_name().expect("a name"));
        assert_eq!(tree.parent(tree.root()), None);
        assert!(tree.is_folder(tree.root()));
        assert_eq!(tree.bytes(tree.root()), tree.total(UsageTree::ROOT));
        assert_eq!(tree.modified(tree.root()), tree.modified(UsageTree::ROOT));
        assert!(tree.has_entry(tree.root(), "Cargo.toml"));

        let children = tree.children(tree.root());
        let names: Vec<String> = children
            .iter()
            .map(|id| tree.name(*id).to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["big", "small"]);
        assert_eq!(tree.parent(children[0]), Some(tree.root()));
        assert_eq!(tree.name(children[0]), "big");
        assert_eq!(
            tree.children(children[0]).len(),
            0,
            "its only entry is a file"
        );
    }

    #[test]
    fn the_findings_and_the_cleanup_finder_walk_the_measured_tree() {
        use crate::core::classify::Reclaim;
        use crate::core::insights::{Finding, cleanup_candidates, worth_a_look};

        let scratch = Scratch::new("tiles-findings").expect("scratch");
        let root = scratch.path();
        fs::create_dir_all(root.join("project/target/debug")).expect("target");
        fs::write(root.join("project/Cargo.toml"), b"[package]").expect("manifest");
        // Only a finding of at least `MIN_BYTES` is worth a line, and the
        // analysis counts allocated blocks, so the build output has to be real
        // bytes rather than a sparse file.
        fs::write(
            root.join("project/target/debug/app"),
            vec![3u8; usize::try_from(crate::core::insights::MIN_BYTES).expect("64 MiB")],
        )
        .expect("app");
        fs::create_dir_all(root.join("web/node_modules/left-pad")).expect("modules");
        fs::write(root.join("web/package.json"), b"{}").expect("manifest");
        fs::write(
            root.join("web/node_modules/left-pad/index.js"),
            vec![1u8; 800_000],
        )
        .expect("module");
        let tree = run(root).expect("an analysis");

        let candidates = worth_a_look(&tree, std::time::SystemTime::now(), 8);
        let paths: Vec<PathBuf> = candidates
            .iter()
            .map(|candidate| tree.path_of(candidate.id))
            .collect();
        assert!(paths.contains(&root.join("project/target")), "{paths:?}");
        assert!(
            candidates
                .iter()
                .all(|candidate| candidate.bytes >= crate::core::insights::MIN_BYTES),
            "nothing small is worth a line"
        );
        assert!(
            matches!(candidates[0].finding, Finding::Reclaimable(_)),
            "the biggest finding is reclaimable space"
        );

        let groups = cleanup_candidates(&tree);
        let target = groups
            .iter()
            .find(|group| group.reclaim == Reclaim::CargoTarget)
            .expect("the build output is a group");
        assert_eq!(
            target.folders.first().map(|folder| tree.path_of(folder.id)),
            Some(root.join("project/target"))
        );
    }

    #[test]
    fn a_layout_over_the_tiles_fills_the_area_with_their_paths() {
        let scratch = Scratch::new("tiles-layout").expect("scratch");
        let root = scratch.path();
        fs::create_dir_all(root.join("a/deep")).expect("deep");
        fs::create_dir_all(root.join("b")).expect("b");
        fs::write(root.join("a/deep/two.bin"), vec![2u8; 90_000]).expect("two");
        fs::write(root.join("b/three.bin"), vec![3u8; 60_000]).expect("three");
        fs::write(root.join("top.bin"), vec![1u8; 30_000]).expect("top");
        let (_, tiles) = tiles(root);

        let (laid, _) = tiles.layout(Size::new(800.0, 600.0), &Options::default());
        assert!(laid.len() >= 4, "the fixture draws two levels");
        for tile in &laid {
            match tile.kind {
                TileKind::Folder => assert!(tile.id.is_some_and(|id| tiles.is_folder(id))),
                TileKind::File => assert!(tile.id.is_some_and(|id| !tiles.is_folder(id))),
                TileKind::Others { .. } => assert_eq!(tile.id, None),
            }
            if let Some(id) = tile.id {
                let path = tiles.path_of(id);
                assert!(path.starts_with(root), "{path:?} is not below the analysis");
            }
        }
        for tile in &laid {
            assert!(
                tile.rect.x >= -0.01
                    && tile.rect.y >= -0.01
                    && tile.rect.right() <= 800.01
                    && tile.rect.bottom() <= 600.01,
                "{:?} is outside the area",
                tile.rect
            );
        }
    }
}
