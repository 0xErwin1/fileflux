//! Which folders below a root count toward it, shared by the disk usage
//! analyzer, the folder size and the search.
//!
//! An entry on the same device as its parent folder is always entered. Btrfs
//! gives every subvolume a device of its own, so on a btrfs root an entry on
//! another device is entered when it is a subvolume of that same filesystem
//! and not a snapshot, and each subvolume is counted once. Everything else
//! stays out, with a reason the view can show.

use std::collections::HashMap;
use std::fs::Metadata;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use rustix::fs::Access;
use rustix::io::Errno;

use super::places::{self, MountInfo};
use super::usage::DeviceOf;

/// The inode number of the root folder of every btrfs subvolume.
const SUBVOLUME_ROOT: u64 = 256;

/// The folders snapshot tools keep their snapshots in.
const SNAPSHOT_FOLDERS: [&str; 2] = [".snapshots", "timeshift-btrfs"];

/// Why a folder was not entered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Excluded {
    /// Another filesystem, or a second view of one counted elsewhere.
    OtherDrive,
    /// A snapshot: it shares its blocks with what it is a snapshot of.
    Snapshot,
    /// A virtual filesystem (`proc`, `sysfs`, `tmpfs`, ...).
    System,
}

impl Excluded {
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::OtherDrive => "other drive",
            Self::Snapshot => "snapshot",
            Self::System => "system",
        }
    }
}

/// What the rule reads from the system; injectable so the boundaries are
/// testable on one device.
pub(crate) struct Probe {
    pub(crate) device_of: DeviceOf,
    pub(crate) inode_of: fn(&Path, &Metadata) -> u64,
    /// Whether writing here fails because the filesystem is read-only.
    pub(crate) read_only: fn(&Path) -> bool,
    /// The mount table, in table order.
    pub(crate) mounts: Vec<MountInfo>,
}

impl Probe {
    /// The live system, reading the mount table once. An unreadable table
    /// leaves every other device out.
    pub(crate) fn system(device_of: DeviceOf) -> Self {
        let mounts = std::fs::read("/proc/self/mountinfo")
            .map(|table| places::parse_mountinfo(&table))
            .unwrap_or_else(|error| {
                log::warn!("cannot read the mount table, other devices are left out: {error}");
                Vec::new()
            });
        Self {
            device_of,
            inode_of: |_, meta| meta.ino(),
            read_only: |path| {
                matches!(rustix::fs::access(path, Access::WRITE_OK), Err(Errno::ROFS))
            },
            mounts,
        }
    }
}

/// An entry on another device than its parent folder, as plain data.
#[derive(Clone, Copy, Debug)]
struct Crossing<'a> {
    /// The path below the measured root.
    relative: &'a Path,
    inode: u64,
    /// What is mounted exactly here, when the entry is a mount point.
    mount: Option<&'a MountInfo>,
    /// The entry is a read-only subvolume (not merely on a read-only mount).
    read_only: bool,
    /// The same subvolume is counted at another path.
    counted_elsewhere: bool,
}

/// Why the entry stays out, `None` to enter it. `volume` is the device of the
/// measured root's filesystem when that is btrfs.
fn verdict(volume: Option<(u32, u32)>, crossing: &Crossing<'_>) -> Option<Excluded> {
    if crossing
        .mount
        .is_some_and(|mount| places::is_pseudo_filesystem(&mount.fs_type))
    {
        return Some(Excluded::System);
    }
    let Some(volume) = volume else {
        return Some(Excluded::OtherDrive);
    };
    let subvolume =
        crossing.inode == SUBVOLUME_ROOT && crossing.mount.is_none_or(|mount| is_on(mount, volume));
    if !subvolume {
        return Some(Excluded::OtherDrive);
    }
    // A mounted subvolume is where the user put it, snapshot or not.
    if crossing.mount.is_none() && (crossing.read_only || is_in_snapshot_folder(crossing.relative))
    {
        return Some(Excluded::Snapshot);
    }
    crossing.counted_elsewhere.then_some(Excluded::OtherDrive)
}

/// Whether `mount` is of the btrfs filesystem `volume`.
fn is_on(mount: &MountInfo, volume: (u32, u32)) -> bool {
    mount.fs_type == "btrfs" && mount.device == volume
}

fn is_in_snapshot_folder(relative: &Path) -> bool {
    relative.components().any(|part| {
        SNAPSHOT_FOLDERS
            .iter()
            .any(|name| part.as_os_str() == *name)
    })
}

/// The mount point each mounted subvolume below `root` is counted at: the
/// first by path, so the choice does not depend on the order of the walk. A
/// mount below something that is not entered is not a candidate.
fn counted_mounts(root: &Path, volume: (u32, u32), probe: &Probe) -> HashMap<u64, PathBuf> {
    let entered =
        |path: &Path| mounted_at(&probe.mounts, path).is_none_or(|mount| is_on(mount, volume));
    let mut points: Vec<&Path> = probe
        .mounts
        .iter()
        .map(|mount| mount.point.as_path())
        .filter(|point| {
            point.starts_with(root)
                && point
                    .ancestors()
                    .take_while(|path| *path != root)
                    .all(entered)
        })
        .collect();
    points.sort_unstable();
    let mut counted = HashMap::new();
    for point in points {
        let Ok(meta) = std::fs::symlink_metadata(point) else {
            continue;
        };
        if (probe.inode_of)(point, &meta) == SUBVOLUME_ROOT {
            counted
                .entry((probe.device_of)(point, &meta))
                .or_insert_with(|| point.to_path_buf());
        }
    }
    counted
}

/// The boundary of one walk below one root.
pub(crate) struct Boundary {
    probe: Probe,
    /// The root as the walk names it, and as the mount table does.
    root: PathBuf,
    canonical: PathBuf,
    /// The device of the root's filesystem, when it is btrfs.
    volume: Option<(u32, u32)>,
    /// The mount point under which each mounted subvolume is counted.
    counted: HashMap<u64, PathBuf>,
}

impl Boundary {
    pub(crate) fn new(root: &Path, probe: Probe) -> Self {
        // A root that does not resolve (a dangling link) is never walked into.
        let canonical = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        let volume = containing(&probe.mounts, &canonical)
            .filter(|mount| mount.fs_type == "btrfs")
            .map(|mount| mount.device);
        let counted = volume.map_or_else(HashMap::new, |volume| {
            counted_mounts(&canonical, volume, &probe)
        });
        Self {
            probe,
            root: root.to_path_buf(),
            canonical,
            volume,
            counted,
        }
    }

    pub(crate) fn device(&self, path: &Path, meta: &Metadata) -> u64 {
        (self.probe.device_of)(path, meta)
    }

    /// Why the entry at `path`, on `device`, stays out of a folder on
    /// `parent_device`; `None` when it counts.
    pub(crate) fn excluded(
        &self,
        path: &Path,
        meta: &Metadata,
        device: u64,
        parent_device: u64,
    ) -> Option<Excluded> {
        if device == parent_device {
            return None;
        }
        let relative = path.strip_prefix(&self.root).unwrap_or(path);
        let point = self.point(path);
        let inode = (self.probe.inode_of)(path, meta);
        let mount = mounted_at(&self.probe.mounts, &point);
        let read_only = mount.is_none()
            && inode == SUBVOLUME_ROOT
            && self.volume.is_some()
            && !containing(&self.probe.mounts, &point).is_some_and(|mount| mount.read_only)
            && (self.probe.read_only)(path);
        verdict(
            self.volume,
            &Crossing {
                relative,
                inode,
                mount,
                read_only,
                counted_elsewhere: self.counted_elsewhere(path, device),
            },
        )
    }

    /// Whether the subvolume on `device` is counted at a path other than
    /// `path`.
    pub(crate) fn counted_elsewhere(&self, path: &Path, device: u64) -> bool {
        self.counted
            .get(&device)
            .is_some_and(|counted| *counted != self.point(path))
    }

    /// `path` as the mount table names it.
    fn point(&self, path: &Path) -> PathBuf {
        self.canonical
            .join(path.strip_prefix(&self.root).unwrap_or(path))
    }
}

/// The mount on top at exactly `path`: the last one of the table.
fn mounted_at<'a>(mounts: &'a [MountInfo], path: &Path) -> Option<&'a MountInfo> {
    mounts.iter().rev().find(|mount| mount.point == path)
}

/// The mount holding `path`: the deepest one above it, the last of equals.
fn containing<'a>(mounts: &'a [MountInfo], path: &Path) -> Option<&'a MountInfo> {
    mounts
        .iter()
        .filter(|mount| path.starts_with(&mount.point))
        .max_by_key(|mount| mount.point.components().count())
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    const VOLUME: (u32, u32) = (0, 39);

    fn mount(fs_type: &str, device: (u32, u32)) -> MountInfo {
        MountInfo {
            point: PathBuf::from("/x"),
            device,
            fs_type: fs_type.into(),
            source: "/dev/nvme0n1p2".into(),
            read_only: false,
        }
    }

    fn crossing<'a>(path: &'a str, inode: u64, mount: Option<&'a MountInfo>) -> Crossing<'a> {
        Crossing {
            relative: Path::new(path),
            inode,
            mount,
            read_only: false,
            counted_elsewhere: false,
        }
    }

    #[test]
    fn a_mounted_subvolume_of_the_root_filesystem_is_entered() {
        let home = mount("btrfs", VOLUME);
        assert_eq!(
            verdict(Some(VOLUME), &crossing("home", 256, Some(&home))),
            None
        );
    }

    #[test]
    fn a_mount_of_anything_else_is_another_drive() {
        let vfat = mount("vfat", (259, 1));
        let other_btrfs = mount("btrfs", (0, 50));
        let same = mount("btrfs", VOLUME);
        for (mount, inode) in [(&vfat, 1), (&other_btrfs, 256), (&same, 1234)] {
            assert_eq!(
                verdict(Some(VOLUME), &crossing("boot", inode, Some(mount))),
                Some(Excluded::OtherDrive),
                "{mount:?} {inode}"
            );
        }
    }

    #[test]
    fn a_virtual_filesystem_is_system_on_any_root() {
        for fs_type in ["proc", "sysfs", "devtmpfs", "tmpfs", "cgroup2"] {
            let mount = mount(fs_type, (0, 5));
            for volume in [Some(VOLUME), None] {
                assert_eq!(
                    verdict(volume, &crossing("proc", 1, Some(&mount))),
                    Some(Excluded::System),
                    "{fs_type}"
                );
            }
        }
    }

    #[test]
    fn a_root_that_is_not_btrfs_enters_no_other_device() {
        let home = mount("btrfs", VOLUME);
        assert_eq!(
            verdict(None, &crossing("home", 256, Some(&home))),
            Some(Excluded::OtherDrive)
        );
        assert_eq!(
            verdict(None, &crossing("srv", 256, None)),
            Some(Excluded::OtherDrive)
        );
    }

    #[test]
    fn a_nested_subvolume_is_entered() {
        assert_eq!(verdict(Some(VOLUME), &crossing("srv", 256, None)), None);
        assert_eq!(
            verdict(Some(VOLUME), &crossing("srv", 7, None)),
            Some(Excluded::OtherDrive),
            "not a subvolume root"
        );
    }

    #[test]
    fn a_read_only_subvolume_or_one_in_a_snapshot_folder_is_a_snapshot() {
        let read_only = Crossing {
            read_only: true,
            ..crossing("backups/monday", 256, None)
        };
        assert_eq!(verdict(Some(VOLUME), &read_only), Some(Excluded::Snapshot));
        for path in [
            ".snapshots",
            ".snapshots/1/snapshot",
            "run/timeshift-btrfs/snapshots/today/@",
        ] {
            assert_eq!(
                verdict(Some(VOLUME), &crossing(path, 256, None)),
                Some(Excluded::Snapshot),
                "{path}"
            );
        }
    }

    #[test]
    fn a_read_only_mount_does_not_make_its_subvolumes_snapshots() {
        let root = Path::new("/no-such-measured-root");
        let meta = std::fs::symlink_metadata("/").expect("the root folder");
        let excluded = |read_only| {
            let probe = Probe {
                device_of: |_, _| 1,
                inode_of: |_, _| SUBVOLUME_ROOT,
                read_only: |_| true,
                mounts: vec![MountInfo {
                    point: root.to_path_buf(),
                    read_only,
                    ..mount("btrfs", VOLUME)
                }],
            };
            Boundary::new(root, probe).excluded(&root.join("srv"), &meta, 2, 1)
        };
        assert_eq!(excluded(false), Some(Excluded::Snapshot));
        assert_eq!(excluded(true), None, "read-only because of its mount");
    }

    #[test]
    fn a_subvolume_counted_elsewhere_is_not_counted_again() {
        let home = mount("btrfs", VOLUME);
        for mount in [None, Some(&home)] {
            let twice = Crossing {
                counted_elsewhere: true,
                ..crossing("top/@home", 256, mount)
            };
            assert_eq!(verdict(Some(VOLUME), &twice), Some(Excluded::OtherDrive));
        }
    }
}
