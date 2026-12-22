//! The columns of the editor's bottom bar: the modes' row under the game's own rows.
//!
//! A bar of the game's is a grid of columns all as wide. Its own rows use few (6); the modes' row
//! has narrower buttons, so the grid gets more columns, and the game's widgets span several each:
//! they keep their place and width. When the modes and what the current one offers don't all fit
//! in one row at that width, what it offers gets a row of its own above the modes ([`rows`]).

/// What's in a part of the modes' row.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cell {
    /// The button of this index: the left ones first, then the right ones.
    Button(usize),
    /// Nothing, between the left and the right ones.
    Blank,
}

/// How many times more columns a grid of `game` columns needs for buttons a `share`th of its width
/// too, e.g. 4 (24 columns) for a grid of 6 and eighths.
pub fn finer(game: i32, share: i32) -> i32 {
    let (game, share) = (game.max(1), share.max(1));
    let (mut a, mut b) = (game, share);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    share / a
}

/// A row of `left` buttons from the left end and `right` ones up to the right end, with how many
/// of the grid's `columns` each part is wide: a `share`th of the row for a button, or less if they
/// don't all fit.
pub fn row(columns: i32, share: i32, left: usize, right: usize) -> Vec<(Cell, i32)> {
    let buttons = left + right;
    let Ok(count) = i32::try_from(buttons) else {
        return Vec::new();
    };
    if count == 0 || count > columns {
        return Vec::new();
    }
    let width = (columns / share.max(1)).clamp(1, columns / count);
    let blank = columns - width * count;
    let mut cells: Vec<_> = (0..left)
        .map(|index| (Cell::Button(index), width))
        .collect();
    if blank > 0 {
        cells.push((Cell::Blank, blank));
    }
    cells.extend((left..buttons).map(|index| (Cell::Button(index), width)));
    cells
}

/// The modes' rows, top to bottom: [`row`] if `left` and `right` buttons all fit at a `share`th of
/// the width, else the `right` ones up to the right end of a row of their own, above the `left`
/// ones from the left end. A button's index counts the left ones first, in both cases.
pub fn rows(columns: i32, share: i32, left: usize, right: usize) -> Vec<Vec<(Cell, i32)>> {
    let fits = i32::try_from(left + right).is_ok_and(|count| count <= share.max(1));
    if fits || left == 0 || right == 0 {
        return vec![row(columns, share, left, right)];
    }
    let mut offered = row(columns, share, 0, right);
    for (cell, _) in &mut offered {
        if let Cell::Button(index) = cell {
            *index += left;
        }
    }
    vec![offered, row(columns, share, left, 0)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use Cell::{Blank, Button};

    #[test]
    fn what_fits_stays_on_one_row() {
        assert_eq!(rows(24, 8, 4, 2), [row(24, 8, 4, 2)]);
        assert_eq!(rows(24, 8, 4, 4), [row(24, 8, 4, 4)]);
        assert_eq!(rows(24, 8, 9, 0), [row(24, 8, 9, 0)]);
    }

    #[test]
    fn too_many_put_the_submodes_on_a_row_above_at_full_width() {
        assert_eq!(
            rows(24, 8, 4, 5),
            [
                vec![
                    (Blank, 9),
                    (Button(4), 3),
                    (Button(5), 3),
                    (Button(6), 3),
                    (Button(7), 3),
                    (Button(8), 3),
                ],
                vec![
                    (Button(0), 3),
                    (Button(1), 3),
                    (Button(2), 3),
                    (Button(3), 3),
                    (Blank, 12),
                ],
            ]
        );
    }

    #[test]
    fn a_row_of_its_own_still_narrows_when_full() {
        let rows = rows(24, 8, 4, 10);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0][0], (Blank, 4));
        assert!(
            rows[0][1..]
                .iter()
                .all(|&(cell, width)| cell != Blank && width == 2)
        );
        assert_eq!(rows[0][1], (Button(4), 2));
    }

    #[test]
    fn a_grid_fits_both_shares() {
        assert_eq!(finer(6, 8), 4);
        assert_eq!(finer(6, 10), 5);
        assert_eq!(finer(6, 6), 1);
        assert_eq!(finer(6, 12), 2);
        assert_eq!(finer(6, 3), 1);
        assert_eq!(finer(4, 8), 2);
        for game in 1..=12 {
            for share in 1..=16 {
                let columns = game * finer(game, share);
                assert_eq!((columns % game, columns % share), (0, 0), "{game} {share}");
                assert!((1..columns).all(|fewer| fewer % game != 0 || fewer % share != 0));
            }
        }
    }

    #[test]
    fn modes_on_the_left_submodes_on_the_right() {
        assert_eq!(
            row(24, 8, 4, 2),
            [
                (Button(0), 3),
                (Button(1), 3),
                (Button(2), 3),
                (Button(3), 3),
                (Blank, 6),
                (Button(4), 3),
                (Button(5), 3),
            ]
        );
    }

    #[test]
    fn no_submodes_leaves_the_rest_blank() {
        assert_eq!(
            row(24, 8, 2, 0),
            [(Button(0), 3), (Button(1), 3), (Blank, 18)]
        );
    }

    #[test]
    fn a_full_row_has_no_blank() {
        let cells = row(24, 8, 5, 3);
        assert_eq!(cells.len(), 8);
        assert!(
            cells
                .iter()
                .all(|&(cell, width)| cell != Blank && width == 3)
        );
    }

    #[test]
    fn too_many_buttons_get_narrower() {
        let cells = row(24, 8, 7, 3);
        assert_eq!(cells.iter().filter(|(cell, _)| *cell != Blank).count(), 10);
        assert_eq!(cells[0], (Button(0), 2));
        assert_eq!(cells[7], (Blank, 4));
    }

    #[test]
    fn every_row_is_exactly_as_wide_as_the_grid() {
        for columns in [6, 24, 30] {
            for left in 0..8 {
                for right in 0..8 {
                    let cells = row(columns, 8, left, right);
                    let width: i32 = cells.iter().map(|(_, width)| width).sum();
                    let buttons: Vec<_> = cells
                        .iter()
                        .filter_map(|(cell, _)| match cell {
                            Button(index) => Some(*index),
                            Blank => None,
                        })
                        .collect();
                    if cells.is_empty() {
                        assert!(left + right == 0 || left + right > columns as usize);
                    } else {
                        assert_eq!(width, columns);
                        assert_eq!(buttons, (0..left + right).collect::<Vec<_>>());
                        assert!(cells.iter().all(|&(_, width)| width > 0));
                    }
                }
            }
        }
    }
}
