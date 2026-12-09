//! Which sidebar sections are collapsed, remembered in `settings.toml`.
//!
//! Every section (and the Unmounted group inside Devices) folds from its
//! header. The default is all expanded except Unmounted, so a file written
//! before the key existed shows the sidebar as it always did, with the
//! unmounted devices tucked away.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

/// A part of the sidebar that folds from its header.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SidebarSection {
    Places,
    Favorites,
    Network,
    /// The analysis the active tab shows; only drawn while one is open.
    Analyzed,
    Devices,
    /// The devices that are not mounted, a group inside Devices.
    Unmounted,
}

/// The collapsed parts of the sidebar. Stored as a list of names, so an
/// empty list in the file means everything is expanded, while a missing key
/// takes the default.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CollapsedSections(BTreeSet<SidebarSection>);

impl Default for CollapsedSections {
    fn default() -> Self {
        Self(BTreeSet::from([SidebarSection::Unmounted]))
    }
}

impl CollapsedSections {
    /// Everything expanded.
    #[must_use]
    pub fn none() -> Self {
        Self(BTreeSet::new())
    }

    /// Whether `section` is folded.
    #[must_use]
    pub fn is_collapsed(&self, section: SidebarSection) -> bool {
        self.0.contains(&section)
    }

    /// Folds `section` when it is open and opens it when it is folded;
    /// returns whether it is collapsed now.
    pub fn toggle(&mut self, section: SidebarSection) -> bool {
        if self.0.remove(&section) {
            false
        } else {
            self.0.insert(section);
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// All expanded except Unmounted, the default of a file without the key.
    #[test]
    fn only_unmounted_starts_collapsed() {
        let sections = CollapsedSections::default();
        assert!(sections.is_collapsed(SidebarSection::Unmounted));
        for open in [
            SidebarSection::Places,
            SidebarSection::Favorites,
            SidebarSection::Network,
            SidebarSection::Analyzed,
            SidebarSection::Devices,
        ] {
            assert!(!sections.is_collapsed(open), "{open:?}");
        }
    }

    /// A header folds an open section and opens a folded one, and reports
    /// the state it left.
    #[test]
    fn toggling_flips_one_section_and_leaves_the_rest() {
        let mut sections = CollapsedSections::default();
        assert!(sections.toggle(SidebarSection::Network), "now folded");
        assert!(sections.is_collapsed(SidebarSection::Network));
        assert!(sections.is_collapsed(SidebarSection::Unmounted));
        assert!(!sections.toggle(SidebarSection::Network), "open again");
        assert!(
            !sections.toggle(SidebarSection::Unmounted),
            "Unmounted opens"
        );
        assert_eq!(sections, CollapsedSections::none());
    }
}
