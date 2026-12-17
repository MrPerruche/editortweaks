//! The game's `TSet<FName>` (Unreal 4.27, default allocators), laid out as it lies in memory.
//!
//! Elements lie in a sparse array, linked into the chains of a hash table. Finding a name walks the
//! chain of its bucket, `hash & (buckets - 1)`: with a single bucket, every name is in the same
//! chain whatever its hash, so a set can be made without the game's hash function. Looking through
//! a chain of a few dozen names is nothing for a set asked once per action when keys are bound.

/// `FSetElementId` of no element: the end of a chain.
const NONE: i32 = -1;

/// `TSetElement<FName>`: a name, the next element of its chain, and its bucket.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Element {
    /// The name's index and number.
    name: [u32; 2],
    next: i32,
    bucket: i32,
}

/// `TSet<FName>`: `TSparseArray` (its elements, then which of their slots are used, as bits), then
/// the hash table (one bucket inside the set itself, more in memory of their own).
#[repr(C)]
#[derive(Debug)]
pub struct NameSet {
    data: *mut Element,
    count: i32,
    capacity: i32,
    /// `TBitArray`: the first 128 bits inside the set, more in memory of their own.
    used: [u32; 4],
    more_used: *mut u32,
    used_count: i32,
    used_capacity: i32,
    first_free: i32,
    free_count: i32,
    /// The only bucket if there's one: the first element of its chain.
    bucket: i32,
    more_buckets: *mut i32,
    bucket_count: i32,
}

const _: () = assert!(size_of::<Element>() == 0x10);
const _: () = assert!(size_of::<NameSet>() == 0x50);
const _: () = assert!(core::mem::offset_of!(NameSet, more_used) == 0x20);
const _: () = assert!(core::mem::offset_of!(NameSet, first_free) == 0x30);
const _: () = assert!(core::mem::offset_of!(NameSet, more_buckets) == 0x40);
const _: () = assert!(core::mem::offset_of!(NameSet, bucket_count) == 0x48);

impl NameSet {
    /// How many names [`Self::fill`] can put in: those whose used bits fit inside the set.
    pub const MAX: usize = 128;

    /// Whether nothing was ever put in: no elements, no memory of its own, as the game makes it.
    pub fn is_new(&self) -> bool {
        self.data.is_null()
            && self.count == 0
            && self.capacity == 0
            && self.more_used.is_null()
            && self.used_count == 0
            && self.more_buckets.is_null()
            && self.bucket_count == 0
    }

    /// Puts `names` (index and number, each once) in the set, if it [is new](Self::is_new) and
    /// they're no more than [`Self::MAX`]; whether it did. `allocate` gives memory for that many
    /// elements, which the set owns from then on.
    ///
    /// # Safety
    /// `allocate` must return memory for as many [`Element`]s as it's asked for (or null: then
    /// nothing is put in), from the allocator that will free the set.
    pub unsafe fn fill(
        &mut self,
        names: &[[u32; 2]],
        allocate: impl FnOnce(usize) -> *mut Element,
    ) -> bool {
        if !self.is_new() || names.is_empty() || names.len() > Self::MAX {
            return false;
        }
        let data = allocate(names.len());
        if data.is_null() {
            return false;
        }
        for (index, &name) in names.iter().enumerate() {
            let element = Element {
                name,
                // Each one before the last: the chain starts at the last.
                next: index as i32 - 1,
                bucket: 0,
            };
            // SAFETY: per the contract, `data` has room for every name.
            unsafe { data.add(index).write(element) };
            self.used[index / 32] |= 1 << (index % 32);
        }
        let count = names.len() as i32;
        self.data = data;
        self.count = count;
        self.capacity = count;
        self.used_count = count;
        self.used_capacity = Self::MAX as i32;
        self.first_free = NONE;
        self.free_count = 0;
        self.bucket = count - 1;
        self.bucket_count = 1;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As the game makes it: zeros, but for the bits' capacity and no free element.
    fn new_set() -> NameSet {
        NameSet {
            data: core::ptr::null_mut(),
            count: 0,
            capacity: 0,
            used: [0; 4],
            more_used: core::ptr::null_mut(),
            used_count: 0,
            used_capacity: 128,
            first_free: NONE,
            free_count: 0,
            bucket: 0,
            more_buckets: core::ptr::null_mut(),
            bucket_count: 0,
        }
    }

    /// `TSet::FindId`, as the game does it (with a hash of ours: any will do).
    fn find(set: &NameSet, name: [u32; 2]) -> Option<i32> {
        if set.count == set.free_count {
            return None;
        }
        let hash = name[0].wrapping_mul(0x9E37_79B9) ^ name[1];
        let bucket = hash & (set.bucket_count as u32 - 1);
        let buckets = if set.more_buckets.is_null() {
            &raw const set.bucket
        } else {
            set.more_buckets
        };
        // SAFETY: the bucket is one of the set's, the chain's elements were written by `fill`.
        unsafe {
            let mut id = buckets.add(bucket as usize).read();
            while id != NONE {
                assert!((0..set.count).contains(&id));
                let element = set.data.add(id as usize).read();
                if element.name == name {
                    return Some(id);
                }
                id = element.next;
            }
        }
        None
    }

    /// Fills a new set with `names`; the set and the memory it uses (kept by the caller).
    fn filled(names: &[[u32; 2]]) -> (NameSet, Vec<Element>) {
        let mut memory = Vec::with_capacity(names.len());
        let mut set = new_set();
        // SAFETY: the vector has room for the names, and outlives the set.
        assert!(unsafe {
            set.fill(names, |count| {
                assert_eq!(count, names.len());
                memory.as_mut_ptr()
            })
        });
        (set, memory)
    }

    #[test]
    fn finds_every_name_put_in_and_no_other() {
        for count in [1, 2, 18, 31, 32, 33, 127, 128] {
            let names: Vec<[u32; 2]> = (0..count)
                .map(|index| [index * 37 + 5, index % 3])
                .collect();
            let (set, _memory) = filled(&names);
            for (index, &name) in names.iter().enumerate() {
                assert_eq!(find(&set, name), Some(index as i32));
            }
            assert_eq!(find(&set, [4, 0]), None);
            assert_eq!(
                find(&set, [5, 1]),
                None,
                "the same name with another number"
            );
        }
    }

    #[test]
    fn marks_the_slots_used() {
        let names: Vec<[u32; 2]> = (0..40).map(|index| [index + 1, 0]).collect();
        let (set, _memory) = filled(&names);
        assert_eq!(set.used, [u32::MAX, 0xFF, 0, 0]);
        assert_eq!((set.used_count, set.used_capacity), (40, 128));
        assert_eq!((set.first_free, set.free_count), (NONE, 0));
        assert_eq!((set.count, set.capacity), (40, 40));
    }

    #[test]
    fn a_set_already_used_is_left_alone() {
        let (mut set, _memory) = filled(&[[1, 0]]);
        assert!(!set.is_new());
        // SAFETY: nothing is allocated, as the closure says.
        assert!(!unsafe { set.fill(&[[2, 0]], |_| panic!("asked for memory")) });
        assert_eq!(find(&set, [1, 0]), Some(0));
        assert_eq!(find(&set, [2, 0]), None);
    }

    #[test]
    fn nothing_too_much_or_no_memory_leaves_it_new() {
        let mut set = new_set();
        let many = [[1, 0]; NameSet::MAX + 1];
        // SAFETY: no memory is written to: none is asked for, or null is given.
        unsafe {
            assert!(!set.fill(&[], |_| panic!("asked for memory")));
            assert!(!set.fill(&many, |_| panic!("asked for memory")));
            assert!(!set.fill(&[[1, 0]], |_| core::ptr::null_mut()));
        }
        assert!(set.is_new());
    }
}
