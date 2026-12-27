//! Squarified treemap layout of a usage tree, and the view that pans and zooms
//! it when painting.
//!
//! Pure geometry: no GPUI, no filesystem, and no dependency on
//! [`crate::core::usage`], so a layout can be checked as numbers. The tree is
//! read through the small [`Tree`] trait (an id, a size in bytes, folder or
//! file, its children) and every tile repeats one of the ids the caller
//! reports, so a caller maps a tile back to its own arena.
//!
//! Layout runs once, in the unzoomed pixels of the viewport, with Bruls,
//! Huizing and van Wijk's squarified algorithm: grow a row while the worst
//! aspect ratio inside it keeps improving, then start a new row in what is
//! left. That is what produces the legible mosaic of a disk usage treemap
//! instead of the slivers a naive slice-and-dice gives. [`View`] then applies
//! its pan and zoom at paint time, so only a resize or another root asks for a
//! new layout.

mod layout;
mod view;

#[cfg(test)]
mod fixtures;

pub use layout::{Options, Tree, band_fits, hit, layout, layout_wide};
pub use view::{Transition, View, WheelOutcome, ZOOM_STEP, wheel, zoom};

/// The identifier of one node of the tree being laid out.
///
/// The layout never invents ids: it only repeats the ones [`Tree`] reports,
/// so any arena can answer, whether it indexes with `u32` or with
/// `NonZeroU32`.
pub type TileId = u32;

/// An axis-aligned rectangle in pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    /// The empty rectangle at the origin.
    pub const EMPTY: Self = Self {
        x: 0.0,
        y: 0.0,
        w: 0.0,
        h: 0.0,
    };

    #[must_use]
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    #[must_use]
    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    #[must_use]
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    #[must_use]
    pub fn area(&self) -> f32 {
        self.w.max(0.0) * self.h.max(0.0)
    }

    /// Whether `(x, y)` falls inside: left and top included, right and bottom
    /// excluded, so the seam between two neighbours belongs to exactly one of
    /// them.
    #[must_use]
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    /// Shrink on every side, never past empty.
    #[must_use]
    pub fn inset(&self, padding: f32) -> Self {
        Self::new(
            self.x + padding,
            self.y + padding,
            padding.mul_add(-2.0, self.w).max(0.0),
            padding.mul_add(-2.0, self.h).max(0.0),
        )
    }

    /// The part of the rectangle from `y` down.
    #[must_use]
    pub fn with_top(&self, y: f32) -> Self {
        Self::new(self.x, y, self.w, (self.bottom() - y).max(0.0))
    }
}

/// The viewport a [`View`] fills, in pixels, with its origin at `(0, 0)`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size {
    pub w: f32,
    pub h: f32,
}

impl Size {
    #[must_use]
    pub const fn new(w: f32, h: f32) -> Self {
        Self { w, h }
    }
}

/// What a tile stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A folder. It is drawn open, with its own name band, when it had room
    /// for one.
    Folder,
    File,
    /// The children that got no tile of their own: those beyond
    /// [`Options::max_children`] and those too small to read, together. They
    /// keep their share of the area so the parent stays honest about where
    /// its bytes are.
    Others {
        count: usize,
        bytes: u64,
    },
}

/// One rectangle of the mosaic.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tile {
    /// The node drawn; `None` only for an [`Kind::Others`] tile, which stands
    /// for no single node.
    pub id: Option<TileId>,
    /// The tile in unzoomed layout pixels: a [`View`] projects it to paint.
    pub rect: Rect,
    /// `0` for a child of the root being drawn.
    pub depth: u32,
    pub kind: Kind,
    /// The band the folder keeps for its own name, at the top of `rect`.
    ///
    /// Its children are laid out below it, so no child is drawn under the
    /// name, and the band belongs to the folder for hit testing: a folder is
    /// reachable without aiming at its border.
    pub header: Option<Rect>,
}

impl Tile {
    /// The part of the tile its children occupy: below its name band, if it
    /// has one.
    #[must_use]
    pub fn body(&self) -> Rect {
        match self.header {
            Some(header) => self.rect.with_top(header.bottom()),
            None => self.rect,
        }
    }
}
