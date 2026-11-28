// SPDX-License-Identifier: MIT OR Apache-2.0
//! 3D convex hull by incremental construction (quickhull without the conflict lists).
//!
//! Work is O(n * faces), which is fine for asset-sized point sets. Points are processed in input
//! order, so the output is deterministic. The hull's vertices are returned in input order, and
//! its faces are outward-facing triangles.

use std::collections::BTreeSet;

use crate::mesh::Mesh;

/// Why a hull cannot be built.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HullError {
    /// Fewer than four points that are not all on one plane.
    #[error("convex hull needs at least four points that are not coplanar")]
    Degenerate,
    /// A point is not finite.
    #[error("point {0} is not finite")]
    NotFinite(usize),
}

type V3 = [f64; 3];

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// Convex hull of `points`. Returns a mesh whose positions are the hull vertices (in input order)
/// and whose triangles face outward.
pub fn convex_hull(points: &[[f32; 3]]) -> Result<Mesh, HullError> {
    let pts: Vec<V3> = points
        .iter()
        .enumerate()
        .map(|(i, p)| {
            if p.iter().all(|c| c.is_finite()) {
                Ok([f64::from(p[0]), f64::from(p[1]), f64::from(p[2])])
            } else {
                Err(HullError::NotFinite(i))
            }
        })
        .collect::<Result<_, _>>()?;

    let scale = pts
        .iter()
        .flat_map(|p| p.iter().map(|c| c.abs()))
        .fold(1.0f64, f64::max);
    let eps = 1e-10 * scale;

    let (i0, i1, i2, i3) = initial_tetrahedron(&pts, eps)?;
    let centroid = {
        let c = [pts[i0], pts[i1], pts[i2], pts[i3]];
        [
            (c[0][0] + c[1][0] + c[2][0] + c[3][0]) / 4.0,
            (c[0][1] + c[1][1] + c[2][1] + c[3][1]) / 4.0,
            (c[0][2] + c[1][2] + c[2][2] + c[3][2]) / 4.0,
        ]
    };

    // Faces as (a, b, c) indices into `pts`, oriented outward.
    let mut faces: Vec<[usize; 3]> = Vec::new();
    for face in [[i0, i1, i2], [i0, i1, i3], [i0, i2, i3], [i1, i2, i3]] {
        faces.push(orient_outward(face, &pts, centroid));
    }

    let mut used: BTreeSet<usize> = [i0, i1, i2, i3].into_iter().collect();
    for (i, p) in pts.iter().enumerate() {
        if used.contains(&i) {
            continue;
        }
        let visible: Vec<usize> = faces
            .iter()
            .enumerate()
            .filter(|(_, f)| signed_distance(&pts, **f, *p) > eps)
            .map(|(k, _)| k)
            .collect();
        if visible.is_empty() {
            continue;
        }
        // Horizon: directed edges of visible faces whose reverse is not also a visible edge.
        let mut visible_edges: BTreeSet<(usize, usize)> = BTreeSet::new();
        for &k in &visible {
            let [a, b, c] = faces[k];
            visible_edges.extend([(a, b), (b, c), (c, a)]);
        }
        let horizon: Vec<(usize, usize)> = visible_edges
            .iter()
            .filter(|(a, b)| !visible_edges.contains(&(*b, *a)))
            .copied()
            .collect();

        let mut kept = Vec::with_capacity(faces.len());
        for (k, f) in faces.iter().enumerate() {
            if !visible.contains(&k) {
                kept.push(*f);
            }
        }
        for (a, b) in horizon {
            kept.push([a, b, i]);
        }
        faces = kept;
        used.insert(i);
    }

    // Emit only the vertices that are still on the hull, in input order.
    let on_hull: BTreeSet<usize> = faces.iter().flat_map(|f| f.iter().copied()).collect();
    let mut index_of = vec![u32::MAX; pts.len()];
    let mut positions = Vec::new();
    for (i, p) in points.iter().enumerate() {
        if on_hull.contains(&i) {
            index_of[i] = positions.len() as u32;
            positions.push(*p);
        }
    }
    let triangles = faces
        .iter()
        .map(|f| [index_of[f[0]], index_of[f[1]], index_of[f[2]]])
        .collect();
    Ok(Mesh {
        positions,
        triangles,
    })
}

/// Signed distance of `p` from the plane of face `f`, positive on the outward side.
fn signed_distance(pts: &[V3], f: [usize; 3], p: V3) -> f64 {
    let n = face_normal(pts, f);
    let len = dot(n, n).sqrt();
    if len == 0.0 {
        return 0.0;
    }
    dot(n, sub(p, pts[f[0]])) / len
}

fn face_normal(pts: &[V3], f: [usize; 3]) -> V3 {
    cross(sub(pts[f[1]], pts[f[0]]), sub(pts[f[2]], pts[f[0]]))
}

/// Reverse the face if its normal points toward the interior (`centroid`).
fn orient_outward(f: [usize; 3], pts: &[V3], centroid: V3) -> [usize; 3] {
    if dot(face_normal(pts, f), sub(pts[f[0]], centroid)) < 0.0 {
        [f[0], f[2], f[1]]
    } else {
        f
    }
}

/// Pick four affinely independent points, deterministically: the first point, the farthest
/// from it, the farthest from that line, and the farthest from that plane.
fn initial_tetrahedron(pts: &[V3], eps: f64) -> Result<(usize, usize, usize, usize), HullError> {
    if pts.len() < 4 {
        return Err(HullError::Degenerate);
    }
    let dist2 = |a: V3, b: V3| {
        let d = sub(a, b);
        dot(d, d)
    };
    let i0 = 0;
    let i1 = (0..pts.len())
        .max_by(|&a, &b| dist2(pts[a], pts[i0]).total_cmp(&dist2(pts[b], pts[i0])))
        .expect("non-empty");
    if dist2(pts[i1], pts[i0]).sqrt() <= eps {
        return Err(HullError::Degenerate);
    }
    let line = sub(pts[i1], pts[i0]);
    let line_len = dist2(pts[i1], pts[i0]).sqrt();
    // Distance of p from the line through i0 and i1.
    let line_dist = |p: V3| {
        let v = cross(line, sub(p, pts[i0]));
        dot(v, v).sqrt() / line_len
    };
    let i2 = (0..pts.len())
        .max_by(|&a, &b| line_dist(pts[a]).total_cmp(&line_dist(pts[b])))
        .expect("non-empty");
    if line_dist(pts[i2]) <= eps {
        return Err(HullError::Degenerate);
    }
    let normal = cross(line, sub(pts[i2], pts[i0]));
    // Distance of p from the plane through i0, i1, and i2.
    let plane_dist = |p: V3| dot(normal, sub(p, pts[i0])).abs() / dot(normal, normal).sqrt();
    let i3 = (0..pts.len())
        .max_by(|&a, &b| plane_dist(pts[a]).total_cmp(&plane_dist(pts[b])))
        .expect("non-empty");
    if plane_dist(pts[i3]) <= eps {
        return Err(HullError::Degenerate);
    }
    Ok((i0, i1, i2, i3))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube_with_interior() -> Vec<[f32; 3]> {
        let mut pts = Vec::new();
        for x in [0.0, 1.0] {
            for y in [0.0, 1.0] {
                for z in [0.0, 1.0] {
                    pts.push([x, y, z]);
                }
            }
        }
        pts.push([0.5, 0.5, 0.5]);
        pts.push([0.2, 0.7, 0.3]);
        pts
    }

    #[test]
    fn cube_hull_has_eight_vertices_and_twelve_faces() {
        let hull = convex_hull(&cube_with_interior()).unwrap();
        assert_eq!(hull.positions.len(), 8, "interior points are excluded");
        assert_eq!(hull.triangles.len(), 12);
    }

    #[test]
    fn every_face_points_outward() {
        let hull = convex_hull(&cube_with_interior()).unwrap();
        let center = [0.5f64, 0.5, 0.5];
        for t in &hull.triangles {
            let p = |i: u32| {
                let q = hull.positions[i as usize];
                [f64::from(q[0]), f64::from(q[1]), f64::from(q[2])]
            };
            let (a, b, c) = (p(t[0]), p(t[1]), p(t[2]));
            let n = cross(sub(b, a), sub(c, a));
            assert!(dot(n, sub(a, center)) > 0.0, "face {t:?} faces inward");
        }
    }

    #[test]
    fn tetrahedron_is_its_own_hull() {
        let pts = [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
        ];
        let hull = convex_hull(&pts).unwrap();
        assert_eq!(hull.positions.len(), 4);
        assert_eq!(hull.triangles.len(), 4);
    }

    #[test]
    fn coplanar_points_are_degenerate() {
        let flat = [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [1.0, 1.0, 0.0],
        ];
        assert_eq!(convex_hull(&flat), Err(HullError::Degenerate));
        assert_eq!(convex_hull(&flat[..3]), Err(HullError::Degenerate));
    }

    #[test]
    fn non_finite_input_is_refused() {
        let pts = [
            [0.0, 0.0, 0.0],
            [f32::NAN, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
        ];
        assert_eq!(convex_hull(&pts), Err(HullError::NotFinite(1)));
    }

    #[test]
    fn hull_is_deterministic() {
        let a = convex_hull(&cube_with_interior()).unwrap();
        let b = convex_hull(&cube_with_interior()).unwrap();
        assert_eq!(a, b);
    }
}
