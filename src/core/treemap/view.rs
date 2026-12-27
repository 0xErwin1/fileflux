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

    /// The view after the content moved by `(dx, dy)` screen pixels, as a
    /// drag or a scroll moves it: a positive `dx` brings what was to the left
    /// into view. Clamped to the layout, so where nothing is out of view it
    /// never moves.
    #[must_use]
    pub fn panned_by(&self, dx: f32, dy: f32, viewport: Size, content: Size) -> Self {
        let scale = self.bounded_scale();
        let finite = |value: f32| if value.is_finite() { value } else { 0.0 };
        Self {
            scale,
            origin_x: self.origin_x - finite(dx) / scale,
            origin_y: self.origin_y - finite(dy) / scale,
        }
        .clamped(viewport, content)
    }

    /// Keep the viewport inside the layout: no empty margins, ever.
    ///
    /// `content` is the layout's size at scale `1`, at least the viewport (see
    /// [`super::layout_wide`]): the origin may only travel the distance the
    /// viewport does not already cover.
    #[must_use]
    pub fn clamped(&self, viewport: Size, content: Size) -> Self {
        let scale = self.bounded_scale();
        let along = |value: f32, visible: f32, extent: f32| {
            if !value.is_finite() {
                return 0.0;
            }
            value.clamp(0.0, (extent - visible.max(0.0) / scale).max(0.0))
        };
        Self {
            scale,
            origin_x: along(self.origin_x, viewport.w, content.w),
            origin_y: along(self.origin_y, viewport.h, content.h),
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
    content: Size,
) -> WheelOutcome {
    let steps = if delta == 0.0 || delta.is_nan() {
        0.0
    } else {
        delta.signum()
    };
    zoom(view, tiles, pointer, steps, viewport, content)
}

/// Decide what zooming by `steps` notches does: [`wheel`] for a fraction of a
/// notch, which is what a pinch or a trackpad's smooth scroll delivers. A
/// positive `steps` zooms in, a negative one out, and the rules at the two
/// ends are the wheel's.
pub fn zoom(
    view: &View,
    tiles: &[Tile],
    pointer: (f32, f32),
    steps: f32,
    viewport: Size,
    content: Size,
) -> WheelOutcome {
    if steps == 0.0 || !steps.is_finite() {
        return WheelOutcome::Zoom(view.clamped(viewport, content));
    }
    let factor = ZOOM_STEP.powf(steps.abs());
    let scale = view.bounded_scale();

    // At the bottom of the zoom, zooming out goes up a level.
    if steps < 0.0 {
        if scale <= View::MIN_SCALE + f32::EPSILON {
            return WheelOutcome::Ascend;
        }
        let zoomed = view.at_scale(pointer, scale * factor.recip());
        return WheelOutcome::Zoom(zoomed.clamped(viewport, content));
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
    let zoomed = view.at_scale(pointer, (scale * factor).clamp(View::MIN_SCALE, ceiling));
    WheelOutcome::Zoom(zoomed.clamped(viewport, content))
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
            match wheel(&view, tiles, pointer, 1.0, viewport(), viewport()) {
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
        .clamped(viewport(), viewport());
        assert_eq!((pulled_out.origin_x, pulled_out.origin_y), (0.0, 0.0));

        let pulled_in = View {
            scale: 2.0,
            origin_x: 10_000.0,
            origin_y: 10_000.0,
        }
        .clamped(viewport(), viewport());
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
        .clamped(viewport(), viewport());
        assert_eq!((identity.origin_x, identity.origin_y), (0.0, 0.0));
    }

    #[test]
    fn scrolling_pans_the_zoomed_view_by_the_delta_and_clamps_it() {
        let zoomed = View {
            scale: 2.0,
            origin_x: 100.0,
            origin_y: 80.0,
        };
        // Content moves 40 px right and 20 px down on screen: the view moves
        // 20 and 10 base pixels toward the origin.
        let moved = zoomed.panned_by(40.0, 20.0, viewport(), viewport());
        assert_eq!(moved.scale, 2.0);
        assert!((moved.origin_x - 80.0).abs() < 1e-3);
        assert!((moved.origin_y - 70.0).abs() < 1e-3);
        // The other way.
        let back = moved.panned_by(-40.0, -20.0, viewport(), viewport());
        assert!((back.origin_x - 100.0).abs() < 1e-3);
        assert!((back.origin_y - 80.0).abs() < 1e-3);

        // Never past the layout: no empty margin at either end.
        let start = zoomed.panned_by(100_000.0, 100_000.0, viewport(), viewport());
        assert_eq!((start.origin_x, start.origin_y), (0.0, 0.0));
        let end = zoomed.panned_by(-100_000.0, -100_000.0, viewport(), viewport());
        assert!((end.origin_x - 400.0).abs() < 1e-3);
        assert!((end.origin_y - 300.0).abs() < 1e-3);

        // A horizontal scroll leaves the vertical position alone, and the
        // other way round.
        let sideways = zoomed.panned_by(-30.0, 0.0, viewport(), viewport());
        assert!((sideways.origin_x - 115.0).abs() < 1e-3);
        assert_eq!(sideways.origin_y, zoomed.origin_y);
        let down = zoomed.panned_by(0.0, -30.0, viewport(), viewport());
        assert_eq!(down.origin_x, zoomed.origin_x);
        assert!((down.origin_y - 95.0).abs() < 1e-3);

        // Not a number: no move.
        let nan = zoomed.panned_by(f32::NAN, f32::INFINITY, viewport(), viewport());
        assert_eq!((nan.origin_x, nan.origin_y), (100.0, 80.0));
    }

    #[test]
    fn at_the_fit_scale_there_is_nothing_to_scroll() {
        let still = View::IDENTITY.panned_by(120.0, -80.0, viewport(), viewport());
        assert_eq!(still, View::IDENTITY);
    }

    #[test]
    fn a_fraction_of_a_notch_zooms_a_fraction_toward_the_pointer() {
        // No folder under the pointer: the magnification is not capped by one.
        let tiles: Vec<Tile> = Vec::new();
        let pointer = (300.0, 200.0);
        let WheelOutcome::Zoom(half) = zoom(
            &View::IDENTITY,
            &tiles,
            pointer,
            0.5,
            viewport(),
            viewport(),
        ) else {
            panic!("half a notch zooms");
        };
        let WheelOutcome::Zoom(whole) = zoom(
            &View::IDENTITY,
            &tiles,
            pointer,
            1.0,
            viewport(),
            viewport(),
        ) else {
            panic!("a notch zooms");
        };
        assert!((half.scale - ZOOM_STEP.sqrt()).abs() < 1e-3);
        assert!((whole.scale - ZOOM_STEP).abs() < 1e-3);
        // A notch through `zoom` is a notch through `wheel`.
        assert_eq!(
            WheelOutcome::Zoom(whole),
            wheel(
                &View::IDENTITY,
                &tiles,
                pointer,
                1.0,
                viewport(),
                viewport()
            )
        );
        // The point under the pointer stays under it.
        let (x, y) = half.unproject(pointer);
        assert!((x - pointer.0).abs() < 1e-3 && (y - pointer.1).abs() < 1e-3);
        // Zooming out by a fraction at the floor still asks to go up.
        assert_eq!(
            zoom(
                &View::IDENTITY,
                &tiles,
                pointer,
                -0.25,
                viewport(),
                viewport()
            ),
            WheelOutcome::Ascend
        );
        assert_eq!(
            zoom(
                &View::IDENTITY,
                &tiles,
                pointer,
                f32::NAN,
                viewport(),
                viewport()
            ),
            WheelOutcome::Zoom(View::IDENTITY)
        );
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
            wheel(
                &View::IDENTITY,
                &tiles,
                pointer,
                -1.0,
                viewport(),
                viewport()
            ),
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
            match wheel(&view, &tiles, pointer, -1.0, viewport(), viewport()) {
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

    #[test]
    fn zooming_at_the_end_of_a_wider_content_keeps_the_point_under_the_pointer() {
        let content = Size::new(1600.0, 600.0);
        let end = View::IDENTITY.panned_by(-100_000.0, 0.0, viewport(), content);
        let pointer = (600.0, 300.0);
        let before = end.unproject(pointer);
        let WheelOutcome::Zoom(zoomed) = zoom(&end, &[], pointer, 1.0, viewport(), content) else {
            panic!("nothing under the pointer: a notch only magnifies");
        };
        let after = zoomed.unproject(pointer);
        assert!((after.0 - before.0).abs() < 1e-2, "{before:?} {after:?}");
        assert!((after.1 - before.1).abs() < 1e-2, "{before:?} {after:?}");
    }

    #[test]
    fn a_wider_content_pans_to_its_end_and_no_further() {
        let content = Size::new(1152.0, 600.0);
        let end = View::IDENTITY.panned_by(-100_000.0, -100_000.0, viewport(), content);
        assert_eq!((end.origin_x, end.origin_y), (352.0, 0.0));
        let back = end.panned_by(100_000.0, 0.0, viewport(), content);
        assert_eq!(back, View::IDENTITY);

        // Zoomed, the end is still the content's right edge.
        let zoomed = View {
            scale: 2.0,
            origin_x: 100_000.0,
            origin_y: 100_000.0,
        }
        .clamped(viewport(), content);
        assert_eq!((zoomed.origin_x, zoomed.origin_y), (752.0, 300.0));
    }
}
