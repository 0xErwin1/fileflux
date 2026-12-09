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
}
