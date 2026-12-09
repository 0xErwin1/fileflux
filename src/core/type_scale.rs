//! The Fileflux-local type scale: the text sizes the app sets itself, kept
//! in `settings.toml` so one place decides how big the sidebar, the lists,
//! the grid and the status bar read. Bolt's own component sizes are not
//! touched; only where Fileflux calls `text_size` does the scale apply.
//!
//! It is a pure value type, free of GPUI: the Settings modal edits a copy
//! live and the views read the effective sizes from it.

use serde::{Deserialize, Serialize};

/// The range of the global multiplier, in percent.
pub const GLOBAL_PERCENT_RANGE: (u32, u32) = (85, 120);
/// The range of the row text size, in px.
pub const ROW_RANGE: (f32, f32) = (11.0, 18.0);
/// The range of the section header size, in px.
pub const HEADER_RANGE: (f32, f32) = (10.0, 16.0);
/// The range of the secondary (caption) size, in px.
pub const CAPTION_RANGE: (f32, f32) = (10.0, 16.0);
/// The range of the monospace size, in px.
pub const MONO_RANGE: (f32, f32) = (10.0, 16.0);

/// One of the five values of a [`TypeScale`], as a Settings slider edits it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScaleRole {
    /// The multiplier over every size, in percent.
    Global,
    Row,
    Header,
    Caption,
    Mono,
}

impl ScaleRole {
    /// The roles in the order the Settings screen lists them.
    pub const ALL: [Self; 5] = [
        Self::Global,
        Self::Row,
        Self::Header,
        Self::Caption,
        Self::Mono,
    ];

    /// The smallest and the largest value (percent for [`Self::Global`], px
    /// for the others): the clamps of [`TypeScale::sanitized`].
    #[must_use]
    pub fn range(self) -> (f32, f32) {
        match self {
            Self::Global => (GLOBAL_PERCENT_RANGE.0 as f32, GLOBAL_PERCENT_RANGE.1 as f32),
            Self::Row => ROW_RANGE,
            Self::Header => HEADER_RANGE,
            Self::Caption => CAPTION_RANGE,
            Self::Mono => MONO_RANGE,
        }
    }

    /// What one arrow key press moves the slider by.
    #[must_use]
    pub fn step(self) -> f32 {
        match self {
            Self::Global => 5.0,
            _ => 0.5,
        }
    }

    /// What PageUp and PageDown move the slider by.
    #[must_use]
    pub fn page(self) -> f32 {
        match self {
            Self::Global => 10.0,
            _ => 1.0,
        }
    }

    /// The value of the default scale.
    #[must_use]
    pub fn default_value(self) -> f32 {
        TypeScale::default().value(self)
    }

    /// The value Bolt's own components use.
    #[must_use]
    pub fn bolt_value(self) -> f32 {
        TypeScale::BOLT.value(self)
    }
}

/// The text sizes of the app: a global multiplier over four roles.
///
/// The defaults are one step above Bolt's own 13/11/12/12 px, which read
/// small on this app's dense surfaces.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TypeScale {
    /// The multiplier applied to every role, in percent.
    pub global_percent: u32,
    /// Names in lists, the grid and the sidebar rows, in px.
    pub row: f32,
    /// The uppercase section headers of the sidebar, in px.
    pub header: f32,
    /// Secondary text: captions, muted cells, the status bar, in px.
    pub caption: f32,
    /// Monospace text: sizes, percentages, sub-lines, in px.
    pub mono: f32,
}

// `sanitized` removes every NaN, and `Preferences::sanitized` runs it on
// load and before save, so the values the app holds are reflexive.
impl Eq for TypeScale {}

impl Default for TypeScale {
    fn default() -> Self {
        Self {
            global_percent: 100,
            row: 14.0,
            header: 12.0,
            caption: 13.0,
            mono: 12.5,
        }
    }
}

/// `value` clamped to `range`, or `fallback` when it is not a number.
fn clamped(value: f32, range: (f32, f32), fallback: f32) -> f32 {
    if value.is_nan() {
        fallback
    } else {
        value.clamp(range.0, range.1)
    }
}

impl TypeScale {
    /// Bolt's own sizes (13, 11, 12 and 12 px at 100 %): "Use Bolt's
    /// original sizes".
    pub const BOLT: Self = Self {
        global_percent: 100,
        row: 13.0,
        header: 11.0,
        caption: 12.0,
        mono: 12.0,
    };

    /// The value of `role`: percent for the global multiplier, px otherwise.
    #[must_use]
    pub fn value(&self, role: ScaleRole) -> f32 {
        match role {
            ScaleRole::Global => self.global_percent as f32,
            ScaleRole::Row => self.row,
            ScaleRole::Header => self.header,
            ScaleRole::Caption => self.caption,
            ScaleRole::Mono => self.mono,
        }
    }

    /// The scale with `role` set to `value`, clamped to the role's range. A
    /// value that is not a number changes nothing.
    #[must_use]
    pub fn with(self, role: ScaleRole, value: f32) -> Self {
        if value.is_nan() {
            return self;
        }
        let mut scale = self;
        match role {
            ScaleRole::Global => scale.global_percent = value.round().max(0.0) as u32,
            ScaleRole::Row => scale.row = value,
            ScaleRole::Header => scale.header = value,
            ScaleRole::Caption => scale.caption = value,
            ScaleRole::Mono => scale.mono = value,
        }
        scale.sanitized()
    }

    /// The scale with `role` back at its default.
    #[must_use]
    pub fn reset(self, role: ScaleRole) -> Self {
        self.with(role, role.default_value())
    }

    /// Whether `role` is at its default.
    #[must_use]
    pub fn is_default(&self, role: ScaleRole) -> bool {
        self.value(role) == role.default_value()
    }

    /// Whether every role is at its default.
    #[must_use]
    pub fn is_default_scale(&self) -> bool {
        *self == Self::default()
    }

    /// "Reset to defaults": every role back at its default.
    #[must_use]
    pub fn reset_all(self) -> Self {
        Self::default()
    }

    /// "Use Bolt's original sizes".
    #[must_use]
    pub fn use_bolt(self) -> Self {
        Self::BOLT
    }

    /// The scale with every value clamped to its range; a value that is not
    /// a number takes its default, so a hand-edited file cannot produce an
    /// unreadable window.
    #[must_use]
    pub fn sanitized(self) -> Self {
        let default = Self::default();
        Self {
            global_percent: self
                .global_percent
                .clamp(GLOBAL_PERCENT_RANGE.0, GLOBAL_PERCENT_RANGE.1),
            row: clamped(self.row, ROW_RANGE, default.row),
            header: clamped(self.header, HEADER_RANGE, default.header),
            caption: clamped(self.caption, CAPTION_RANGE, default.caption),
            mono: clamped(self.mono, MONO_RANGE, default.mono),
        }
    }

    /// A role's size after the global multiplier, in px.
    fn effective(self, base: f32) -> f32 {
        let scale = self.sanitized();
        let percent = scale.global_percent as f32;
        // Whole tenths of a pixel: the same size on every machine.
        (base * percent / 10.0).round() / 10.0
    }

    /// `base` px with only the global multiplier applied: for a size no role
    /// covers, such as a title or a large number.
    #[must_use]
    pub fn scaled_px(self, base: f32) -> f32 {
        self.effective(base)
    }

    /// The row text size, in px, with the global multiplier applied.
    #[must_use]
    pub fn row_px(self) -> f32 {
        self.effective(self.sanitized().row)
    }

    /// The section header size, in px, with the global multiplier applied.
    #[must_use]
    pub fn header_px(self) -> f32 {
        self.effective(self.sanitized().header)
    }

    /// The secondary text size, in px, with the global multiplier applied.
    #[must_use]
    pub fn caption_px(self) -> f32 {
        self.effective(self.sanitized().caption)
    }

    /// The monospace size, in px, with the global multiplier applied.
    #[must_use]
    pub fn mono_px(self) -> f32 {
        self.effective(self.sanitized().mono)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The proposed defaults of the sidebar refresh: row 14, header 12,
    /// caption 13, mono 12.5 at 100 %.
    #[test]
    fn the_defaults_are_the_proposed_bump() {
        let scale = TypeScale::default();
        assert_eq!(scale.global_percent, 100);
        assert_eq!(
            (
                scale.row_px(),
                scale.header_px(),
                scale.caption_px(),
                scale.mono_px()
            ),
            (14.0, 12.0, 13.0, 12.5)
        );
    }

    /// The global multiplier scales every role, rounded to a tenth of a px.
    #[test]
    fn the_global_multiplier_scales_every_role() {
        let scale = TypeScale {
            global_percent: 110,
            ..TypeScale::default()
        };
        assert_eq!(scale.row_px(), 15.4);
        assert_eq!(scale.header_px(), 13.2);
        assert_eq!(scale.caption_px(), 14.3);
        assert_eq!(scale.mono_px(), 13.8);
        let smaller = TypeScale {
            global_percent: 90,
            ..TypeScale::default()
        };
        assert_eq!(smaller.row_px(), 12.6);
    }

    /// Out-of-range values clamp, never panic and never produce zero.
    #[test]
    fn values_clamp_to_their_ranges() {
        let wild = TypeScale {
            global_percent: 1000,
            row: 99.0,
            header: 0.0,
            caption: -4.0,
            mono: f32::INFINITY,
        }
        .sanitized();
        assert_eq!(wild.global_percent, GLOBAL_PERCENT_RANGE.1);
        assert_eq!(wild.row, ROW_RANGE.1);
        assert_eq!(wild.header, HEADER_RANGE.0);
        assert_eq!(wild.caption, CAPTION_RANGE.0);
        assert_eq!(wild.mono, MONO_RANGE.1);
        let tiny = TypeScale {
            global_percent: 0,
            ..TypeScale::default()
        };
        assert_eq!(tiny.sanitized().global_percent, GLOBAL_PERCENT_RANGE.0);
    }

    /// The effective size reads the clamped scale, so an unsanitized value
    /// handed straight to a view still draws within range.
    #[test]
    fn the_effective_sizes_are_clamped_too() {
        let wild = TypeScale {
            global_percent: 500,
            row: 99.0,
            ..TypeScale::default()
        };
        assert_eq!(wild.row_px(), 21.6, "18 px at 120 %");
    }

    /// A value that is not a number takes the default instead of poisoning
    /// the layout.
    #[test]
    fn a_nan_takes_the_default() {
        let scale = TypeScale {
            row: f32::NAN,
            mono: f32::NAN,
            ..TypeScale::default()
        }
        .sanitized();
        assert_eq!(scale, TypeScale::default());
    }

    /// A scale inside its ranges is left alone, and sanitizing is idempotent.
    #[test]
    fn a_valid_scale_is_unchanged() {
        let scale = TypeScale {
            global_percent: 95,
            row: 15.0,
            header: 11.0,
            caption: 12.0,
            mono: 13.0,
        };
        assert_eq!(scale.sanitized(), scale);
        assert_eq!(scale.sanitized().sanitized(), scale);
    }
    /// A size no role covers follows the global multiplier alone.
    #[test]
    fn a_size_without_a_role_follows_only_the_global_multiplier() {
        let scale = TypeScale {
            global_percent: 110,
            ..TypeScale::default()
        };
        assert_eq!(scale.scaled_px(16.0), 17.6);
        assert_eq!(TypeScale::BOLT.scaled_px(16.0), 16.0);
        assert_eq!(TypeScale::default().scaled_px(28.0), 28.0);
    }

    // --- editing one role at a time (the Settings sliders) -----------------------

    /// Every role has a range inside which its slider moves, a step, a page
    /// step, a default and Bolt's own value, and the defaults and Bolt's
    /// values are reachable on the slider's grid.
    #[test]
    fn each_role_has_a_reachable_default_and_bolt_value() {
        for role in ScaleRole::ALL {
            let (min, max) = role.range();
            assert!(min < max, "{role:?}");
            assert!(role.step() > 0.0 && role.page() >= role.step(), "{role:?}");
            for value in [role.default_value(), role.bolt_value()] {
                assert!((min..=max).contains(&value), "{role:?} {value}");
                let steps = (value - min) / role.step();
                assert_eq!(steps, steps.round(), "{role:?} {value} is on the grid");
            }
        }
        assert_eq!(ScaleRole::Global.range(), (85.0, 120.0));
        assert_eq!(ScaleRole::Row.range(), ROW_RANGE);
        assert_eq!(ScaleRole::Header.range(), HEADER_RANGE);
        assert_eq!(ScaleRole::Caption.range(), CAPTION_RANGE);
        assert_eq!(ScaleRole::Mono.range(), MONO_RANGE);
    }

    /// The defaults per role are the defaults of the whole scale, and Bolt's
    /// values are Bolt's own 13, 11, 12 and 12 px at 100 %.
    #[test]
    fn the_role_values_match_the_defaults_and_bolts_sizes() {
        let default = TypeScale::default();
        let bolt = TypeScale::BOLT;
        assert_eq!(
            ScaleRole::ALL.map(|role| default.value(role)),
            [100.0, 14.0, 12.0, 13.0, 12.5]
        );
        assert_eq!(
            ScaleRole::ALL.map(|role| bolt.value(role)),
            [100.0, 13.0, 11.0, 12.0, 12.0]
        );
        for role in ScaleRole::ALL {
            assert_eq!(default.value(role), role.default_value(), "{role:?}");
            assert_eq!(bolt.value(role), role.bolt_value(), "{role:?}");
        }
        assert_eq!(bolt.sanitized(), bolt, "Bolt's sizes are inside the ranges");
    }

    /// Setting one role changes that role alone and clamps to its range.
    #[test]
    fn setting_a_role_changes_only_that_role_and_clamps() {
        let base = TypeScale::default();
        let bigger = base.with(ScaleRole::Row, 16.0);
        assert_eq!(bigger.row, 16.0);
        assert_eq!(
            (bigger.header, bigger.caption, bigger.mono),
            (12.0, 13.0, 12.5)
        );
        assert_eq!(bigger.global_percent, 100);
        assert_eq!(base.with(ScaleRole::Row, 99.0).row, ROW_RANGE.1);
        assert_eq!(base.with(ScaleRole::Mono, 0.0).mono, MONO_RANGE.0);
        assert_eq!(base.with(ScaleRole::Global, 105.0).global_percent, 105);
        assert_eq!(base.with(ScaleRole::Global, 500.0).global_percent, 120);
        assert_eq!(base.with(ScaleRole::Global, 87.6).global_percent, 88);
        assert_eq!(
            base.with(ScaleRole::Caption, f32::NAN),
            base,
            "nan is ignored"
        );
    }

    /// A role's reset puts back its default and leaves the others where the
    /// user set them; the whole-scale resets set every role.
    #[test]
    fn the_resets_undo_one_role_or_all_of_them() {
        let edited = TypeScale {
            global_percent: 110,
            row: 16.0,
            header: 11.0,
            caption: 15.0,
            mono: 14.0,
        };
        let one = edited.reset(ScaleRole::Row);
        assert_eq!(one.row, 14.0);
        assert_eq!(
            (one.global_percent, one.header, one.caption, one.mono),
            (110, 11.0, 15.0, 14.0)
        );
        assert!(one.is_default(ScaleRole::Row));
        assert!(!one.is_default(ScaleRole::Global));
        assert!(!edited.is_default(ScaleRole::Row));
        assert_eq!(edited.reset_all(), TypeScale::default());
        assert_eq!(edited.use_bolt(), TypeScale::BOLT);
        assert!(TypeScale::default().is_default_scale());
        assert!(!TypeScale::BOLT.is_default_scale());
    }
}
