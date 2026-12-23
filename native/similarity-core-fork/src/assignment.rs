//! One-to-one matching of two lists.

use pathfinding::kuhn_munkres::kuhn_munkres;
use pathfinding::matrix::Matrix;

/// The pairs `(left, right)` of the one-to-one matching with the largest
/// sum of weights, in order of the left index. Pairs of no weight are left
/// out: they are not alike.
///
/// Taking the best partner for one element after the other gives it away to
/// whichever comes first, even where another needs it more, so what a pair
/// of declarations scores depended on the order of their members and on
/// which of the two came first.
pub(crate) fn best_assignment(
    left: usize,
    right: usize,
    weight: impl Fn(usize, usize) -> f64,
) -> Vec<(usize, usize)> {
    if left == 0 || right == 0 {
        return Vec::new();
    }
    // The algorithm takes exact numbers, and no more rows than columns.
    #[allow(clippy::cast_possible_truncation)]
    let exact = |weight: f64| (weight * 1e9).round() as i64;
    let is_flipped = left > right;
    let (rows, columns) = if is_flipped { (right, left) } else { (left, right) };
    let weights = Matrix::from_fn(rows, columns, |(row, column)| {
        exact(if is_flipped { weight(column, row) } else { weight(row, column) })
    });
    let (_, column_of) = kuhn_munkres(&weights);
    let mut pairs: Vec<(usize, usize)> = column_of
        .into_iter()
        .enumerate()
        .filter(|&(row, column)| weights[(row, column)] > 0)
        .map(|(row, column)| if is_flipped { (column, row) } else { (row, column) })
        .collect();
    pairs.sort_unstable();
    pairs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matched(weights: &[&[f64]]) -> Vec<(usize, usize)> {
        let columns = weights.first().map_or(0, |row| row.len());
        let pairs = best_assignment(weights.len(), columns, |row, column| weights[row][column]);
        let mut mirrored =
            best_assignment(columns, weights.len(), |column, row| weights[row][column]);
        mirrored.iter_mut().for_each(|pair| *pair = (pair.1, pair.0));
        mirrored.sort_unstable();
        let sum = |pairs: &[(usize, usize)]| -> f64 {
            pairs.iter().map(|&(row, column)| weights[row][column]).sum()
        };
        assert!((sum(&pairs) - sum(&mirrored)).abs() < 1e-9);
        pairs
    }

    #[test]
    fn the_first_does_not_take_what_another_needs() {
        // One after the other: 0.9 and nothing.
        assert_eq!(matched(&[&[0.9, 0.8], &[0.85, 0.0]]), [(0, 1), (1, 0)]);
        assert_eq!(matched(&[&[0.9, 0.2], &[0.8, 0.0]]), [(0, 1), (1, 0)]);
        // Sharing is not worth more than the best pair is.
        assert_eq!(matched(&[&[0.9, 0.05], &[0.8, 0.0]]), [(0, 0)]);
    }

    #[test]
    fn lists_of_any_length_are_matched() {
        assert!(matched(&[]).is_empty());
        assert!(best_assignment(2, 0, |_, _| 1.0).is_empty());
        assert_eq!(matched(&[&[0.1, 0.7, 0.3]]), [(0, 1)]);
        assert_eq!(matched(&[&[0.1], &[0.7], &[0.3]]), [(1, 0)]);
        assert!(matched(&[&[0.0, 0.0], &[0.0, 0.0]]).is_empty());
    }
}
