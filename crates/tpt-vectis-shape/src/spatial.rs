// SPDX-License-Identifier: MIT OR Apache-2.0
//! Spatial grid partitioning: group points by the uniform grid cell they fall in.
//!
//! Used for scene partitioning and for spatial indexes. The output is ordered by cell, and
//! points within a cell keep their input order, so the result is deterministic.

use std::collections::BTreeMap;

/// Integer grid coordinates of a cell.
pub type CellIndex = [i64; 3];

/// Group point indices by cell. `cell` is the edge length of a cube-shaped cell.
pub fn grid_partition(points: &[[f32; 3]], cell: f32) -> BTreeMap<CellIndex, Vec<usize>> {
    assert!(
        cell > 0.0 && cell.is_finite(),
        "cell size must be positive and finite"
    );
    let c = f64::from(cell);
    let mut cells: BTreeMap<CellIndex, Vec<usize>> = BTreeMap::new();
    for (i, p) in points.iter().enumerate() {
        let index = [
            (f64::from(p[0]) / c).floor() as i64,
            (f64::from(p[1]) / c).floor() as i64,
            (f64::from(p[2]) / c).floor() as i64,
        ];
        cells.entry(index).or_default().push(i);
    }
    cells
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_group_by_cell_in_input_order() {
        let points = [
            [0.1, 0.1, 0.1],
            [5.0, 0.0, 0.0],
            [0.9, 0.2, 0.4],
            [-0.5, 0.0, 0.0],
        ];
        let cells = grid_partition(&points, 1.0);
        assert_eq!(cells[&[0, 0, 0]], vec![0, 2]);
        assert_eq!(cells[&[5, 0, 0]], vec![1]);
        assert_eq!(
            cells[&[-1, 0, 0]],
            vec![3],
            "negative coordinates floor correctly"
        );
        assert_eq!(cells.len(), 3);
    }

    #[test]
    fn partition_is_deterministic() {
        let points: Vec<[f32; 3]> = (0..50)
            .map(|i| [i as f32 * 0.37, (i % 7) as f32, -(i as f32) * 0.2])
            .collect();
        assert_eq!(grid_partition(&points, 2.0), grid_partition(&points, 2.0));
    }
}
