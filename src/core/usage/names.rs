//! The names of one analysis, interned in a single contiguous buffer.
//!
//! Every folder and every kept file names its entry through a four-byte
//! [`NameId`] into this pool instead of owning an `OsString`, so a tree of a
//! million folders pays one buffer and one offset table, not a million
//! allocations. A name that repeats (`src`, `Cargo.toml`, `.git`) is stored
//! once; the deduplication table is dropped once the walk is over.

use std::collections::HashMap;
use std::collections::hash_map::Entry as HashEntry;
use std::ffi::OsStr;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::num::NonZeroU32;
use std::os::unix::ffi::OsStrExt as _;

/// A name of [`Names`]: its index plus one, so `Option<NameId>` is four bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct NameId(NonZeroU32);

impl NameId {
    fn index(self) -> usize {
        // Stored plus one, so the subtraction cannot underflow.
        (self.0.get() - 1) as usize
    }
}

/// The id of the name at `index`, saturating past the four billionth name.
fn id_of(index: u32) -> NameId {
    NameId(NonZeroU32::new(index.saturating_add(1)).unwrap_or(NonZeroU32::MIN))
}

/// The deduplicated names of one analysis.
///
/// `offsets` holds one more entry than there are names: name `i` is
/// `data[offsets[i]..offsets[i + 1]]`. The offsets are 32-bit, so one analysis
/// holds at most 4 GiB of names. The deduplication table is a boxed value the
/// walk drops once it is over, so a finished tree does not carry it.
#[derive(Clone, Debug)]
pub(crate) struct Names {
    data: Vec<u8>,
    offsets: Vec<u32>,
    lookup: Option<Box<Lookup>>,
}

/// The deduplication table while the walk runs.
#[derive(Clone, Debug, Default)]
struct Lookup {
    /// The hash of a name to the first name with that hash.
    index: HashMap<u64, u32>,
    /// The names whose hash was already taken.
    collisions: Vec<(u64, u32)>,
}

impl Default for Names {
    fn default() -> Self {
        Self {
            data: Vec::new(),
            // One offset more than there are names: an empty pool names none.
            offsets: vec![0],
            lookup: None,
        }
    }
}

impl Names {
    /// The id of `name`, added once.
    pub(crate) fn intern(&mut self, name: &OsStr) -> NameId {
        let hash = hash_of(name);
        if let Some(found) = self.find(hash, name) {
            return found;
        }
        let index = u32::try_from(self.offsets.len().saturating_sub(1)).unwrap_or(u32::MAX - 1);
        self.data.extend_from_slice(name.as_bytes());
        self.offsets
            .push(u32::try_from(self.data.len()).unwrap_or(u32::MAX));
        let lookup = self.lookup.get_or_insert_with(Box::default);
        match lookup.index.entry(hash) {
            HashEntry::Vacant(slot) => {
                slot.insert(index);
            }
            HashEntry::Occupied(_) => lookup.collisions.push((hash, index)),
        }
        id_of(index)
    }

    /// The name of `id`; empty for an id this pool never handed out.
    pub(crate) fn get(&self, id: NameId) -> &OsStr {
        self.at(id.index())
    }

    /// Releases the deduplication table: the walk is over.
    pub(crate) fn finish(&mut self) {
        self.lookup = None;
        self.data.shrink_to_fit();
        self.offsets.shrink_to_fit();
    }

    fn at(&self, index: usize) -> &OsStr {
        let (Some(start), Some(end)) = (self.offsets.get(index), self.offsets.get(index + 1))
        else {
            return OsStr::new("");
        };
        match self.data.get(*start as usize..*end as usize) {
            Some(bytes) => OsStr::from_bytes(bytes),
            None => OsStr::new(""),
        }
    }

    fn find(&self, hash: u64, name: &OsStr) -> Option<NameId> {
        let lookup = self.lookup.as_deref()?;
        let first = *lookup.index.get(&hash)?;
        if self.at(first as usize) == name {
            return Some(id_of(first));
        }
        lookup
            .collisions
            .iter()
            .filter(|(candidate, _)| *candidate == hash)
            .find_map(|(_, index)| {
                let index = *index;
                (self.at(index as usize) == name).then(|| id_of(index))
            })
    }
}

/// The stable hash the deduplication index is keyed by.
fn hash_of(name: &OsStr) -> u64 {
    let mut hasher = DefaultHasher::new();
    name.hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repeated_name_is_stored_once() {
        let mut names = Names::default();
        let first = names.intern(OsStr::new("src"));
        let again = names.intern(OsStr::new("src"));
        let other = names.intern(OsStr::new("Cargo.toml"));
        assert_eq!(first, again);
        assert_ne!(first, other);
        assert_eq!(names.get(first), OsStr::new("src"));
        assert_eq!(names.get(other), OsStr::new("Cargo.toml"));
        assert_eq!(names.data, b"srcCargo.toml", "once, back to back");
    }

    #[test]
    fn a_name_that_is_not_utf8_survives_the_round_trip() {
        let mut names = Names::default();
        let raw = OsStr::from_bytes(b"caf\xe9");
        let id = names.intern(raw);
        assert_eq!(names.get(id), raw);
    }

    #[test]
    fn finishing_releases_the_index_and_keeps_every_name() {
        let mut names = Names::default();
        let id = names.intern(OsStr::new("a"));
        names.finish();
        assert!(names.lookup.is_none(), "the deduplication table is gone");
        assert_eq!(names.get(id), OsStr::new("a"));
        assert_eq!(
            names.intern(OsStr::new("b")),
            id_of(1),
            "a pool can be filled again after finishing"
        );
    }

    #[test]
    fn an_id_the_pool_never_handed_out_reads_empty() {
        let mut names = Names::default();
        names.intern(OsStr::new("a"));
        assert_eq!(names.get(id_of(7)), OsStr::new(""));
    }
}
