//! Picking a folder's vehicles at once, where the vehicle menu picks a list of vehicles.

use std::collections::HashSet;

/// The indexes in `wanted` to add to the vehicles already `picked`: each vehicle once, none picked
/// already, in order, as many as fit in `limit` (the most vehicles picked; `None`: any number).
pub fn to_add(wanted: &[u64], picked: &[u64], limit: Option<usize>) -> Vec<usize> {
    let room = limit.map_or(usize::MAX, |limit| limit.saturating_sub(picked.len()));
    let mut known: HashSet<u64> = picked.iter().copied().collect();
    (0..wanted.len())
        .filter(|&index| known.insert(wanted[index]))
        .take(room)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_what_is_not_picked_yet() {
        assert_eq!(to_add(&[1, 2, 3], &[2, 9], None), [0, 2]);
        assert_eq!(to_add(&[1, 2], &[2, 1], None), [0usize; 0]);
        assert_eq!(to_add(&[], &[1], None), [0usize; 0]);
    }

    #[test]
    fn adds_a_vehicle_once() {
        assert_eq!(to_add(&[5, 5, 6], &[], None), [0, 2]);
    }

    #[test]
    fn stops_at_the_limit() {
        assert_eq!(to_add(&[1, 2, 3, 4], &[8, 9], Some(4)), [0, 1]);
        assert_eq!(to_add(&[8, 1, 2], &[8, 9], Some(3)), [1]);
        assert_eq!(to_add(&[1], &[8, 9], Some(2)), [0usize; 0]);
        // More than the limit already (a config file's list).
        assert_eq!(to_add(&[1], &[7, 8, 9], Some(2)), [0usize; 0]);
    }
}
