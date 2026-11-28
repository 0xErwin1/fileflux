//! The view transform of a laid out treemap: pan, zoom at a point, the
//! wheel's decision, and the animation of one region change.
//!
//! Everything here is base-space arithmetic on the unzoomed layout: a view
//! never re-lays out, it only says where a base-space rectangle lands in the
//! viewport. `screen = (base - origin) * scale`.

use super::{Kind, Rect, Size, Tile, TileId};

/// One notch of the wheel, as a factor on the scale.
pub const ZOOM_STEP: f32 = 1.25;

/// The treemap view transform: `screen = (base - origin) * scale`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub scale: f32,
    pub origin_x: f32,
    pub origin_y: f32,
}

impl Default for View {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl View {
    /// The whole layout, unzoomed: the layout is computed in viewport pixels.
    pub const IDENTITY: Self = Self {
        scale: 1.0,
        origin_x: 0.0,
        origin_y: 0.0,
    };
    /// The floor at which zooming out means going up a level.
    pub const MIN_SCALE: f32 = 1.0;
    /// Past this, zooming again descends into a folder instead of magnifying
    /// further: the continuous "keep zooming and you are inside" gesture.
    pub const MAX_SCALE: f32 = 5.0;

    /// The scale actually used: a view built by hand cannot divide by zero or
    /// paint a mirrored layout.
    fn bounded_scale(&self) -> f32 {
        if self.scale.is_finite() && self.scale >= Self::MIN_SCALE {
            self.scale.min(Self::MAX_SCALE)
        } else {
            Self::MIN_SCALE
        }
    }

    /// A base-space rectangle in viewport pixels.
    #[must_use]
    pub fn project(&self, rect: Rect) -> Rect {
        let scale = self.bounded_scale();
        Rect::new(
            (rect.x - self.origin_x) * scale,
            (rect.y - self.origin_y) * scale,
            rect.w * scale,
            rect.h * scale,
        )
    }

    /// A viewport point in base-space coordinates.
    #[must_use]
    pub fn unproject(&self, point: (f32, f32)) -> (f32, f32) {
        let scale = self.bounded_scale();
        (
            point.0 / scale + self.origin_x,
            point.1 / scale + self.origin_y,
        )
    }

    /// Zoom by `factor` toward `point`, keeping the base point under it in
    /// place.
    #[must_use]
    pub fn zoomed_at(&self, point: (f32, f32), factor: f32) -> Self {
        self.at_scale(point, self.bounded_scale() * factor)
    }

    /// The view at exactly `scale` that keeps the base point under `point`
    /// where it is. The scale is clamped to [`Self::MIN_SCALE`] and
    /// [`Self::MAX_SCALE`].
    #[must_use]
    pub fn at_scale(&self, point: (f32, f32), scale: f32) -> Self {
        let scale = if scale.is_finite() {
            scale.clamp(Self::MIN_SCALE, Self::MAX_SCALE)
        } else {
            Self::MIN_SCALE
        };
        let (base_x, base_y) = self.unproject(point);
        Self {
            scale,
            origin_x: base_x - point.0 / scale,
            origin_y: base_y - point.1 / scale,
        }
    }

    /// Keep the viewport inside the layout: no empty margins, ever.
    ///
    /// The layout is exactly as large as the viewport at scale `1`, so the
    /// origin may only travel the distance the zoom does not already cover.
    #[must_use]
    pub fn clamped(&self, viewport: Size) -> Self {
        let scale = self.bounded_scale();
        let along = |value: f32, extent: f32| {
            if !value.is_finite() {
                return 0.0;
            }
            let extent = extent.max(0.0);
            value.clamp(0.0, (extent - extent / scale).max(0.0))
        };
        Self {
            scale,
            origin_x: along(self.origin_x, viewport.w),
            origin_y: along(self.origin_y, viewport.h),
        }
    }

    /// The scale at which `rect` exactly fills `viewport`.
    ///
    /// Not clamped: a tile smaller than the viewport has a fit scale above
    /// [`Self::MAX_SCALE`], and the caller decides how far to honour it.
    #[must_use]
    pub fn fit_scale(rect: Rect, viewport: Size) -> f32 {
        if rect.w <= 0.0 || rect.h <= 0.0 {
            return Self::MIN_SCALE;
        }
        let width = viewport.w.max(1.0);
        let height = viewport.h.max(1.0);
        (width / rect.w).min(height / rect.h)
    }
}

/// What one wheel notch does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WheelOutcome {
    /// The new view, already clamped to the viewport.
    Zoom(View),
    /// The folder under the pointer already fills the view: make it the root
    /// of a new layout.
    Enter(TileId),
    /// Zoomed out at the floor: go up one level.
    Ascend,
}

/// Decide what one wheel notch does, without touching any state.
///
/// Zooming in stops at the scale where the deepest folder under the pointer
/// fills the viewport; the next notch enters it. At the moment the level
/// changes, that folder is therefore already as large as it will get, so
/// entering continues the same motion instead of starting a smaller one.
/// Zooming out descends in the same way and, at the floor, asks to go up.
pub fn wheel(
    view: &View,
    tiles: &[Tile],
    pointer: (f32, f32),
    delta: f32,
    viewport: Size,
) -> WheelOutcome {
    if delta == 0.0 {
        return WheelOutcome::Zoom(view.clamped(viewport));
    }
    let scale = view.bounded_scale();

    // At the bottom of the zoom, zooming out goes up a level.
    if delta < 0.0 {
        if scale <= View::MIN_SCALE + f32::EPSILON {
            return WheelOutcome::Ascend;
        }
        let zoomed = view.at_scale(pointer, scale * ZOOM_STEP.recip());
        return WheelOutcome::Zoom(zoomed.clamped(viewport));
    }

    // One folder decides both how far the wheel magnifies and where it then
    // goes: the deepest one under the pointer. Its body, not its name band,
    // is what has to fill the view, because that is the region its children
    // occupy at every level.
    let (base_x, base_y) = view.unproject(pointer);
    let folder = tiles
        .iter()
        .rev()
        .find(|tile| tile.kind == Kind::Folder && tile.rect.contains(base_x, base_y));
    let ceiling = folder
        .map_or(View::MAX_SCALE, |tile| {
            View::fit_scale(tile.body(), viewport)
        })
        .clamp(View::MIN_SCALE, View::MAX_SCALE);

    if scale >= ceiling - f32::EPSILON
        && let Some(id) = folder.and_then(|tile| tile.id)
    {
        return WheelOutcome::Enter(id);
    }
    let zoomed = view.at_scale(pointer, (scale * ZOOM_STEP).clamp(View::MIN_SCALE, ceiling));
    WheelOutcome::Zoom(zoomed.clamped(viewport))
}

/// One animated region change: the region that was being looked at, and where
/// the same region sits in the layout being switched to.
///
/// Drawn by interpolation instead of by moving a camera, so descending reads
/// as the folder's contents growing into place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transition {
    pub from: Rect,
    pub to: Rect,
}

impl Transition {
    #[must_use]
    pub const fn new(from: Rect, to: Rect) -> Self {
        Self { from, to }
    }

    /// The rectangle at `t` of the way from [`Self::from`] to [`Self::to`],
    /// eased so the motion starts fast and settles. `t` outside `0..=1` is
    /// clamped, and so is a `NaN`.
    #[must_use]
    pub fn at(&self, t: f32) -> Rect {
        let t = if t.is_nan() { 0.0 } else { t.clamp(0.0, 1.0) };
        let eased = 1.0 - (1.0 - t).powi(3);
        let lerp = |from: f32, to: f32| from * (1.0 - eased) + to * eased;
        Rect::new(
            lerp(self.from.x, self.to.x),
            lerp(self.from.y, self.to.y),
            lerp(self.from.w, self.to.w),
            lerp(self.from.h, self.to.h),
        )
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::indexing_slicing, clippy::panic)]
mod tests {
    use super::*;
    use crate::core::treemap::fixtures::{Spec, dir, file, tree};
    use crate::core::treemap::{Options, hit, layout};

    fn viewport() -> Size {
        Size::new(800.0, 600.0)
    }

    fn area() -> Rect {
        Rect::new(0.0, 0.0, 800.0, 600.0)
    }

    fn laid_out(spec: &Spec) -> Vec<Tile> {
        let (fixture, root) = tree(spec);
        layout(&fixture, root, area(), &Options::default())
    }

    fn centre(rect: Rect) -> (f32, f32) {
        (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0)
    }

    fn folder_at(tiles: &[Tile], depth: u32) -> &Tile {
        tiles
            .iter()
            .find(|tile| tile.kind == Kind::Folder && tile.depth == depth)
            .expect("a folder at that depth")
    }

    /// Zoom in until the view stops zooming, and report what it decided.
    fn zoom_until_entered(tiles: &[Tile], pointer: (f32, f32)) -> (View, WheelOutcome) {
        let mut view = View::IDENTITY;
        for _ in 0..50 {
            match wheel(&view, tiles, pointer, 1.0, viewport()) {
                WheelOutcome::Zoom(next) => view = next,
                decided => return (view, decided),
            }
        }
        panic!("the wheel never entered the folder");
    }

    #[test]
    fn projection_round_trips() {
        let view = View {
            scale: 2.0,
            origin_x: 30.0,
            origin_y: 20.0,
        };
        let rect = Rect::new(40.0, 50.0, 100.0, 80.0);
        let projected = view.project(rect);
        assert_eq!(projected, Rect::new(20.0, 60.0, 200.0, 160.0));

        let (x, y) = view.unproject((projected.x, projected.y));
        assert!((x - rect.x).abs() < 1e-3);
        assert!((y - rect.y).abs() < 1e-3);
        let (right, bottom) = view.unproject((projected.right(), projected.bottom()));
        assert!((right - rect.right()).abs() < 1e-3);
        assert!((bottom - rect.bottom()).abs() < 1e-3);
    }

    #[test]
    fn zooming_keeps_the_point_under_the_pointer() {
        let pointer = (300.0, 200.0);
        let zoomed = View::IDENTITY.zoomed_at(pointer, 2.0);
        assert!((zoomed.scale - 2.0).abs() < f32::EPSILON);

        let (x, y) = zoomed.unproject(pointer);
        assert!((x - pointer.0).abs() < 1e-3);
        assert!((y - pointer.1).abs() < 1e-3);

        // A small rect around that base point still covers the pointer.
        let around = Rect::new(pointer.0, pointer.1, 10.0, 10.0);
        assert!(zoomed.project(around).contains(pointer.0, pointer.1));
    }

    #[test]
    fn the_scale_stays_between_its_bounds() {
        assert_eq!(
            View::IDENTITY.zoomed_at((0.0, 0.0), 100.0).scale,
            View::MAX_SCALE
        );
        assert_eq!(
            View::IDENTITY.zoomed_at((0.0, 0.0), 0.01).scale,
            View::MIN_SCALE
        );
        let hand_built = View {
            scale: 0.0,
            origin_x: 10.0,
            origin_y: 10.0,
        };
        assert!(hand_built.unproject((10.0, 10.0)).0.is_finite());
        assert_eq!(hand_built.at_scale((0.0, 0.0), -1.0).scale, View::MIN_SCALE);
    }

    #[test]
    fn clamping_leaves_no_empty_margin() {
        let pulled_out = View {
            scale: 2.0,
            origin_x: -50.0,
            origin_y: -50.0,
        }
        .clamped(viewport());
        assert_eq!((pulled_out.origin_x, pulled_out.origin_y), (0.0, 0.0));

        let pulled_in = View {
            scale: 2.0,
            origin_x: 10_000.0,
            origin_y: 10_000.0,
        }
        .clamped(viewport());
        assert!((pulled_in.origin_x - 400.0).abs() < 1e-3);
        assert!((pulled_in.origin_y - 300.0).abs() < 1e-3);

        // The pushed corner of the layout lands exactly on the viewport's.
        let (x, y) = pulled_in.unproject((viewport().w, viewport().h));
        assert!((x - area().right()).abs() < 1e-3);
        assert!((y - area().bottom()).abs() < 1e-3);

        // Unzoomed, the layout is the viewport: panning is impossible.
        let identity = View {
            scale: 1.0,
            origin_x: 40.0,
            origin_y: 40.0,
        }
        .clamped(viewport());
        assert_eq!((identity.origin_x, identity.origin_y), (0.0, 0.0));
    }

    #[test]
    fn the_fit_scale_fills_the_view() {
        assert!(
            (View::fit_scale(Rect::new(0.0, 0.0, 400.0, 300.0), viewport()) - 2.0).abs() < 1e-4
        );
        assert!(
            (View::fit_scale(Rect::new(0.0, 0.0, 200.0, 600.0), viewport()) - 1.0).abs() < 1e-4
        );
        assert_eq!(View::fit_scale(Rect::EMPTY, viewport()), View::MIN_SCALE);
    }

    #[test]
    fn zooming_in_stops_where_the_folder_fills_the_view_then_enters_it() {
        let tiles = laid_out(&dir(&[dir(&[file(150), file(90)]), file(60)]));
        let folder = *folder_at(&tiles, 0);
        let id = folder.id.expect("a folder drawn from an id");
        let pointer = centre(folder.body());
        let expected =
            View::fit_scale(folder.body(), viewport()).clamp(View::MIN_SCALE, View::MAX_SCALE);
        assert!(
            expected > View::MIN_SCALE,
            "the fixture leaves room to zoom"
        );

        let (view, decided) = zoom_until_entered(&tiles, pointer);
        assert_eq!(decided, WheelOutcome::Enter(id));
        assert!(
            (view.scale - expected).abs() < 1e-3,
            "landed at {} instead of the fit scale {expected}",
            view.scale
        );
    }

    #[test]
    fn the_deepest_folder_under_the_pointer_is_the_one_entered() {
        let tiles = laid_out(&dir(&[dir(&[dir(&[file(100)]), file(50)]), file(50)]));
        let inner = *folder_at(&tiles, 1);
        let id = inner.id.expect("a folder drawn from an id");
        let pointer = centre(inner.body());

        // The pointer is over the file inside it, and the file is the tile
        // that hit-tests deepest.
        let deepest = hit(&tiles, pointer.0, pointer.1).expect("a tile");
        assert_eq!(deepest.kind, Kind::File);
        assert_eq!(deepest.depth, 2);

        let (_, decided) = zoom_until_entered(&tiles, pointer);
        assert_eq!(decided, WheelOutcome::Enter(id));
    }

    #[test]
    fn zooming_out_goes_back_down_and_then_ascends() {
        let tiles = laid_out(&dir(&[dir(&[file(150), file(90)]), file(60)]));
        let pointer = centre(folder_at(&tiles, 0).rect);

        assert_eq!(
            wheel(&View::IDENTITY, &tiles, pointer, -1.0, viewport()),
            WheelOutcome::Ascend
        );

        let mut view = View {
            scale: 2.0,
            origin_x: 100.0,
            origin_y: 80.0,
        };
        let mut notches = 0;
        loop {
            notches += 1;
            assert!(notches < 50, "zooming out never reached the floor");
            match wheel(&view, &tiles, pointer, -1.0, viewport()) {
                WheelOutcome::Zoom(next) => {
                    assert!(next.scale < view.scale, "every notch zooms out");
                    assert!(next.scale >= View::MIN_SCALE);
                    view = next;
                }
                decided => {
                    assert_eq!(decided, WheelOutcome::Ascend);
                    break;
                }
            }
        }
        assert!((view.scale - View::MIN_SCALE).abs() < 1e-4);
    }

    #[test]
    fn a_transition_moves_from_one_region_to_the_other() {
        let from = Rect::new(0.0, 0.0, 100.0, 100.0);
        let to = Rect::new(200.0, 100.0, 400.0, 300.0);
        let transition = Transition::new(from, to);
        assert_eq!(transition.at(0.0), from);
        assert_eq!(transition.at(1.0), to);
        assert_eq!(transition.at(-1.0), from);
        assert_eq!(transition.at(2.0), to);
        assert_eq!(transition.at(f32::NAN), from);

        // Eased: past the linear middle, but still between the two regions.
        let middle = transition.at(0.5);
        assert!(middle.x > from.x && middle.x < to.x);
        assert!((middle.x - 175.0).abs() < 1e-3, "midpoint x {}", middle.x);
        assert!((middle.y - 87.5).abs() < 1e-3);
        assert!((middle.w - 362.5).abs() < 1e-3);
        assert!((middle.h - 275.0).abs() < 1e-3);

        let quarter = transition.at(0.25);
        let three_quarters = transition.at(0.75);
        assert!(quarter.x < middle.x && middle.x < three_quarters.x);
        assert!(three_quarters.x < to.x && three_quarters.right() < to.right());
        assert!(three_quarters.right() > middle.right());
    }
}
