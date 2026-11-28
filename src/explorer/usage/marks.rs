//! The marked folders of a disk usage view, and the free-space projection they
//! feed.
//!
//! A mark is a folder the user means to remove later; marks are kept by path so
//! they survive an analysis the numbers changed under (a folder is re-sized
//! from the new tree, a folder the new tree does not hold is dropped). The
//! review dialog acts on exactly the paths it listed, so a mark never decides
//! what to delete on its own.
//!
//! A mark counts toward the projection only when it sits on the volume the
//! analysis measured. A volume is the mount source together with its type
//! (S2.4), read from `/proc/self/mountinfo`, not `st_dev`: two bind mounts of
//! one filesystem share `st_dev` but not a mount source, and a mark on another
//! disk must be listed without pretending its space is about to come back
//! here.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use fileflux::core::usage::UsageTree;

/// One mount point of `/proc/self/mountinfo`, as the volume test needs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Mount {
    pub(crate) mount_point: PathBuf,
    pub(crate) source: String,
    pub(crate) fstype: String,
}

/// The volume a path sits on: its mount's source and type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Volume {
    pub(crate) source: String,
    pub(crate) fstype: String,
}

/// A folder marked for a later review.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Mark {
    bytes: u64,
    /// The volume measured when it was marked; `None` when unknown.
    volume: Option<Volume>,
}

/// The marked folders of one view, by path.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Marks {
    by_path: BTreeMap<PathBuf, Mark>,
}

/// What the marks hold: the part on the analysed volume and the part that is
/// not.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct MarkedSummary {
    /// Marks on the analysed volume.
    pub(crate) count: usize,
    /// Their bytes.
    pub(crate) bytes: u64,
    /// Marks on another volume, or with no volume known.
    pub(crate) elsewhere: usize,
    pub(crate) elsewhere_bytes: u64,
}

/// The free space before and after removing the marks of the analysed volume.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Projection {
    pub(crate) free: Option<u64>,
    /// `free` after the marked bytes of this volume come back. `None` without
    /// a free-space reading.
    pub(crate) after: Option<u64>,
    /// The bytes the marks of this volume hold.
    pub(crate) marked: u64,
    /// The bytes marked on other volumes: listed, never counted.
    pub(crate) elsewhere: u64,
}

impl Marks {
    pub(crate) fn is_marked(&self, path: &Path) -> bool {
        self.by_path.contains_key(path)
    }

    /// Marks `path` or clears it, at `bytes` on `volume`. `true` when it is
    /// marked afterwards.
    #[cfg(test)]
    pub(crate) fn toggle(&mut self, path: &Path, bytes: u64, volume: Option<Volume>) -> bool {
        if self.by_path.remove(path).is_some() {
            return false;
        }
        self.by_path
            .insert(path.to_path_buf(), Mark { bytes, volume });
        true
    }

    /// Marks `path` (`on`) or clears it, without asking what was there.
    pub(crate) fn set(&mut self, path: &Path, bytes: u64, volume: Option<Volume>, on: bool) {
        if on {
            self.by_path
                .insert(path.to_path_buf(), Mark { bytes, volume });
        } else {
            self.by_path.remove(path);
        }
    }

    /// The marked paths, in path order.
    pub(crate) fn paths(&self) -> Vec<PathBuf> {
        self.by_path.keys().cloned().collect()
    }

    /// The marked paths with their bytes, in path order.
    pub(crate) fn entries(&self) -> Vec<(PathBuf, u64)> {
        self.by_path
            .iter()
            .map(|(path, mark)| (path.clone(), mark.bytes))
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn clear(&mut self) {
        self.by_path.clear();
    }

    /// Brings the marks in line with a finished analysis: a folder still in
    /// the tree is re-sized from it and takes the volume it was measured on, a
    /// folder the tree no longer holds is dropped.
    pub(crate) fn reconcile(&mut self, tree: &UsageTree, volume: Option<&Volume>) {
        self.by_path.retain(|path, mark| match tree.find(path) {
            Some(id) => {
                mark.bytes = tree.total(id);
                mark.volume = volume.cloned();
                true
            }
            None => false,
        });
    }

    /// Drops the marks a completed removal took out, and returns how many.
    pub(crate) fn forget_removed(&mut self, removed: &[PathBuf]) -> usize {
        let before = self.by_path.len();
        self.by_path
            .retain(|path, _| !removed.iter().any(|gone| path.starts_with(gone)));
        before - self.by_path.len()
    }

    /// Whether `path` is marked and sits on `volume`. A mark made before the
    /// volume was read counts for an analysis that has not read it either.
    pub(crate) fn on_volume(&self, path: &Path, volume: Option<&Volume>) -> bool {
        self.by_path
            .get(path)
            .is_some_and(|mark| mark.volume.as_ref() == volume)
    }

    /// Splits the marks by the volume being analysed.
    pub(crate) fn summary(&self, volume: Option<&Volume>) -> MarkedSummary {
        let mut summary = MarkedSummary::default();
        for mark in self.by_path.values() {
            if mark.volume.as_ref() == volume {
                summary.count += 1;
                summary.bytes = summary.bytes.saturating_add(mark.bytes);
            } else {
                summary.elsewhere += 1;
                summary.elsewhere_bytes = summary.elsewhere_bytes.saturating_add(mark.bytes);
            }
        }
        summary
    }

    /// The free space now, and after removing the marks of this volume.
    pub(crate) fn projection(&self, volume: Option<&Volume>, free: Option<u64>) -> Projection {
        let summary = self.summary(volume);
        Projection {
            free,
            after: free.map(|free| free.saturating_add(summary.bytes)),
            marked: summary.bytes,
            elsewhere: summary.elsewhere_bytes,
        }
    }
}

/// The mounts `/proc/self/mountinfo` lists; empty when it cannot be read.
pub(crate) fn mounts() -> Vec<Mount> {
    std::fs::read_to_string("/proc/self/mountinfo")
        .map(|text| text.lines().filter_map(parse_mount).collect())
        .unwrap_or_default()
}

/// One line of `mountinfo`, with its octal escapes decoded.
fn parse_mount(line: &str) -> Option<Mount> {
    let mut fields = line.split(' ');
    // `36 35 98:0 /mnt1 /mnt2 rw,noatime master:1 - ext3 /dev/root rw,errors=continue`
    let _id = fields.next()?;
    let _parent = fields.next()?;
    let _device = fields.next()?;
    let _root = fields.next()?;
    let mount_point = decode(fields.next()?);
    // The options, then an optional run of `tag:value` pairs, then `-`.
    let mut separator = fields.by_ref().skip_while(|field| *field != "-");
    separator.next()?;
    let fstype = fields.next()?.to_owned();
    let source = decode(fields.next()?);
    Some(Mount {
        mount_point: PathBuf::from(mount_point),
        source,
        fstype,
    })
}

/// Decodes the `\040` style escapes mountinfo writes for space, tab, newline
/// and backslash.
fn decode(field: &str) -> String {
    let mut out = String::with_capacity(field.len());
    let mut chars = field.chars();
    while let Some(char) = chars.next() {
        if char != '\\' {
            out.push(char);
            continue;
        }
        let digits: String = chars.by_ref().take(3).collect();
        match u8::from_str_radix(&digits, 8).ok().map(char::from) {
            Some(decoded) => out.push(decoded),
            None => {
                out.push('\\');
                out.push_str(&digits);
            }
        }
    }
    out
}

/// The volume holding `path`: the mount with the longest mount point above it,
/// the way the kernel resolves a path. `None` when no mount covers it.
pub(crate) fn volume_of(path: &Path, mounts: &[Mount]) -> Option<Volume> {
    mounts
        .iter()
        .filter(|mount| path.starts_with(&mount.mount_point))
        .max_by_key(|mount| mount.mount_point.as_os_str().len())
        .map(|mount| Volume {
            source: mount.source.clone(),
            fstype: mount.fstype.clone(),
        })
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn mounts() -> Vec<Mount> {
        vec![
            Mount {
                mount_point: PathBuf::from("/"),
                source: "/dev/nvme0n1p2".to_owned(),
                fstype: "ext4".to_owned(),
            },
            Mount {
                mount_point: PathBuf::from("/home"),
                source: "/dev/nvme0n1p3".to_owned(),
                fstype: "ext4".to_owned(),
            },
            Mount {
                mount_point: PathBuf::from("/home/iperez/usb"),
                source: "/dev/sda1".to_owned(),
                fstype: "vfat".to_owned(),
            },
        ]
    }

    #[test]
    fn a_path_is_on_the_longest_mount_above_it() {
        let table = mounts();
        let home = volume_of(Path::new("/home/iperez/dev"), &table).expect("a volume");
        assert_eq!(home.source, "/dev/nvme0n1p3");
        let root = volume_of(Path::new("/etc"), &table).expect("a volume");
        assert_eq!(root.source, "/dev/nvme0n1p2");
        let usb = volume_of(Path::new("/home/iperez/usb/photos"), &table).expect("a volume");
        assert_eq!(
            usb,
            Volume {
                source: "/dev/sda1".to_owned(),
                fstype: "vfat".to_owned()
            },
            "a nested mount wins over its parent"
        );
    }

    #[test]
    fn a_mount_line_is_read_with_its_escapes() {
        let line = "36 35 98:0 / /home/my\\040disk rw,noatime master:1 - ext4 /dev/sdb1 rw";
        let mount = parse_mount(line).expect("a mount");
        assert_eq!(mount.mount_point, PathBuf::from("/home/my disk"));
        assert_eq!(mount.source, "/dev/sdb1");
        assert_eq!(mount.fstype, "ext4");
        assert_eq!(parse_mount("nonsense"), None);
    }
}
