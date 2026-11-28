//! A tree arena for this module's tests: ids are positions in the arena, so a
//! test names a node by the order it was built in.

#![allow(clippy::expect_used, clippy::indexing_slicing)]

use super::{TileId, Tree};

/// A tree built for tests.
#[derive(Clone, Debug)]
pub(crate) struct Fixture {
    nodes: Vec<Node>,
}

#[derive(Clone, Debug)]
struct Node {
    bytes: u64,
    folder: bool,
    children: Vec<TileId>,
}

impl Fixture {
    fn push(&mut self, bytes: u64, folder: bool, children: Vec<TileId>) -> TileId {
        self.nodes.push(Node {
            bytes,
            folder,
            children,
        });
        (self.nodes.len() - 1) as TileId
    }

    fn build(&mut self, spec: &Spec) -> TileId {
        match spec {
            Spec::File(bytes) => self.push(*bytes, false, Vec::new()),
            Spec::Dir(children) => {
                let ids: Vec<TileId> = children.iter().map(|child| self.build(child)).collect();
                let bytes = ids.iter().map(|id| self.size_of(*id)).sum();
                self.push(bytes, true, ids)
            }
        }
    }

    pub(crate) fn size_of(&self, id: TileId) -> u64 {
        self.nodes[id as usize].bytes
    }

    pub(crate) fn children_of(&self, id: TileId) -> &[TileId] {
        &self.nodes[id as usize].children
    }
}

impl Tree for Fixture {
    fn size(&self, id: TileId) -> u64 {
        self.size_of(id)
    }

    fn is_folder(&self, id: TileId) -> bool {
        self.nodes[id as usize].folder
    }

    fn child_count(&self, id: TileId) -> usize {
        self.nodes[id as usize].children.len()
    }

    fn child(&self, id: TileId, index: usize) -> Option<TileId> {
        self.nodes[id as usize].children.get(index).copied()
    }
}

/// A tree to build, bottom-up.
#[derive(Clone, Debug)]
pub(crate) enum Spec {
    File(u64),
    Dir(Vec<Spec>),
}

pub(crate) fn file(bytes: u64) -> Spec {
    Spec::File(bytes)
}

pub(crate) fn dir(children: &[Spec]) -> Spec {
    Spec::Dir(children.to_vec())
}

/// Build `spec` into a fresh arena, and return it with the root's id.
pub(crate) fn tree(spec: &Spec) -> (Fixture, TileId) {
    let mut fixture = Fixture { nodes: Vec::new() };
    let root = fixture.build(spec);
    (fixture, root)
}
