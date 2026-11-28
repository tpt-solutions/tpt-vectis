// SPDX-License-Identifier: MIT OR Apache-2.0
//! OBJ mesh shaping: parse, clean, cluster into LODs, and write back.

use std::collections::BTreeMap;

use tpt_vectis_dag::{ImportError, Importer};

/// Triangle mesh with positions only.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Mesh {
    /// Vertex positions.
    pub positions: Vec<[f32; 3]>,
    /// Triangles as indices into `positions`.
    pub triangles: Vec<[u32; 3]>,
}

/// Axis-aligned bounding box.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aabb {
    /// Minimum corner.
    pub min: [f32; 3],
    /// Maximum corner.
    pub max: [f32; 3],
}

/// Parse OBJ text. Reads `v` and `f` lines and ignores everything else. Faces with more than
/// three corners are fan-triangulated. Negative indices count back from the last vertex.
pub fn parse_obj(text: &str) -> Result<Mesh, String> {
    let mut mesh = Mesh::default();
    for (i, raw) in text.lines().enumerate() {
        let line_no = i + 1;
        let line = raw.split('#').next().unwrap_or("").trim();
        let mut parts = line.split_whitespace();
        match parts.next() {
            Some("v") => {
                let mut coords = [0f32; 3];
                for (axis, slot) in coords.iter_mut().enumerate() {
                    let token = parts
                        .next()
                        .ok_or_else(|| format!("line {line_no}: vertex needs three coordinates"))?;
                    *slot = token
                        .parse::<f32>()
                        .map_err(|_| format!("line {line_no}: bad coordinate `{token}`"))?;
                    if !slot.is_finite() {
                        return Err(format!("line {line_no}: coordinate {axis} is not finite"));
                    }
                }
                mesh.positions.push(coords);
            }
            Some("f") => {
                let mut corners = Vec::new();
                for token in parts {
                    let index_text = token.split('/').next().unwrap_or("");
                    let raw_index: i64 = index_text
                        .parse()
                        .map_err(|_| format!("line {line_no}: bad face index `{token}`"))?;
                    let count = mesh.positions.len() as i64;
                    let zero_based = match raw_index {
                        0 => return Err(format!("line {line_no}: face indices start at 1")),
                        r if r > 0 => r - 1,
                        r => count + r,
                    };
                    if zero_based < 0 || zero_based >= count {
                        return Err(format!(
                            "line {line_no}: face index {raw_index} is out of range"
                        ));
                    }
                    corners.push(zero_based as u32);
                }
                if corners.len() < 3 {
                    return Err(format!("line {line_no}: face needs at least three corners"));
                }
                for k in 1..corners.len() - 1 {
                    mesh.triangles
                        .push([corners[0], corners[k], corners[k + 1]]);
                }
            }
            _ => {}
        }
    }
    Ok(mesh)
}

/// Write OBJ text with positions and triangles only. Coordinates use six decimals so the output
/// is stable across platforms.
pub fn write_obj(mesh: &Mesh) -> String {
    let mut out = String::new();
    for p in &mesh.positions {
        out.push_str(&format!("v {:.6} {:.6} {:.6}\n", p[0], p[1], p[2]));
    }
    for t in &mesh.triangles {
        out.push_str(&format!("f {} {} {}\n", t[0] + 1, t[1] + 1, t[2] + 1));
    }
    out
}

/// Bit pattern used to detect identical positions. `-0.0` is folded into `0.0`.
fn position_key(p: [f32; 3]) -> [u32; 3] {
    let fold = |c: f32| {
        if c == 0.0 {
            0.0f32.to_bits()
        } else {
            c.to_bits()
        }
    };
    [fold(p[0]), fold(p[1]), fold(p[2])]
}

/// Merge identical vertices, remap triangles, and drop degenerate ones (repeated corners or
/// zero area). Vertices keep their first-appearance order.
pub fn cleanup(mesh: &Mesh) -> Mesh {
    let mut index_of: BTreeMap<[u32; 3], u32> = BTreeMap::new();
    let mut positions = Vec::new();
    let mut remap = Vec::with_capacity(mesh.positions.len());
    for p in &mesh.positions {
        let idx = *index_of.entry(position_key(*p)).or_insert_with(|| {
            positions.push(*p);
            (positions.len() - 1) as u32
        });
        remap.push(idx);
    }

    let mut triangles = Vec::new();
    for t in &mesh.triangles {
        let a = remap[t[0] as usize];
        let b = remap[t[1] as usize];
        let c = remap[t[2] as usize];
        if a == b || b == c || a == c {
            continue;
        }
        let area = triangle_area(
            positions[a as usize],
            positions[b as usize],
            positions[c as usize],
        );
        if area <= 1e-12 {
            continue;
        }
        triangles.push([a, b, c]);
    }
    Mesh {
        positions,
        triangles,
    }
}

fn triangle_area(a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> f64 {
    let sub = |p: [f32; 3], q: [f32; 3]| {
        [
            f64::from(p[0] - q[0]),
            f64::from(p[1] - q[1]),
            f64::from(p[2] - q[2]),
        ]
    };
    let u = sub(b, a);
    let v = sub(c, a);
    let cross = [
        u[1] * v[2] - u[2] * v[1],
        u[2] * v[0] - u[0] * v[2],
        u[0] * v[1] - u[1] * v[0],
    ];
    0.5 * (cross[0] * cross[0] + cross[1] * cross[1] + cross[2] * cross[2]).sqrt()
}

/// Vertex-clustering LOD: vertices in the same `cell`-sized box merge into their average, then the
/// mesh is cleaned again. Larger cells give coarser LODs.
pub fn cluster_lod(mesh: &Mesh, cell: f32) -> Mesh {
    assert!(
        cell > 0.0 && cell.is_finite(),
        "cell size must be positive and finite"
    );
    let cell_of = |p: [f32; 3]| -> [i64; 3] {
        let c = f64::from(cell);
        [
            (f64::from(p[0]) / c).floor() as i64,
            (f64::from(p[1]) / c).floor() as i64,
            (f64::from(p[2]) / c).floor() as i64,
        ]
    };

    // One cluster per occupied cell, numbered by first appearance. Sums are kept in f64.
    let mut cluster_of_cell: BTreeMap<[i64; 3], usize> = BTreeMap::new();
    let mut sums: Vec<([f64; 3], f64)> = Vec::new();
    let mut vertex_cluster = Vec::with_capacity(mesh.positions.len());
    for p in &mesh.positions {
        let idx = *cluster_of_cell.entry(cell_of(*p)).or_insert_with(|| {
            sums.push(([0.0; 3], 0.0));
            sums.len() - 1
        });
        let (sum, n) = &mut sums[idx];
        for axis in 0..3 {
            sum[axis] += f64::from(p[axis]);
        }
        *n += 1.0;
        vertex_cluster.push(idx as u32);
    }

    let positions = sums
        .iter()
        .map(|(sum, n)| {
            [
                (sum[0] / n) as f32,
                (sum[1] / n) as f32,
                (sum[2] / n) as f32,
            ]
        })
        .collect();
    let triangles = mesh
        .triangles
        .iter()
        .map(|t| {
            [
                vertex_cluster[t[0] as usize],
                vertex_cluster[t[1] as usize],
                vertex_cluster[t[2] as usize],
            ]
        })
        .collect();
    cleanup(&Mesh {
        positions,
        triangles,
    })
}

/// Axis-aligned bounds of the mesh's positions. `None` for an empty mesh.
pub fn collision_bounds(mesh: &Mesh) -> Option<Aabb> {
    let first = *mesh.positions.first()?;
    let mut bounds = Aabb {
        min: first,
        max: first,
    };
    for p in &mesh.positions[1..] {
        for axis in 0..3 {
            bounds.min[axis] = bounds.min[axis].min(p[axis]);
            bounds.max[axis] = bounds.max[axis].max(p[axis]);
        }
    }
    Some(bounds)
}

/// Importer for OBJ files: cleanup, and optionally one LOD level by vertex clustering.
#[derive(Debug, Clone)]
pub struct ObjShaper {
    name: String,
    lod_cell: Option<f32>,
}

impl ObjShaper {
    /// Cleanup only. `name` is the importer id, for example `obj-clean`.
    pub fn cleanup(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            lod_cell: None,
        }
    }

    /// Cleanup followed by a clustering LOD with cells of size `cell`.
    pub fn lod(name: impl Into<String>, cell: f32) -> Self {
        Self {
            name: name.into(),
            lod_cell: Some(cell),
        }
    }
}

impl Importer for ObjShaper {
    fn name(&self) -> &str {
        &self.name
    }

    fn accepts(&self, extension: &str) -> bool {
        extension == "obj"
    }

    fn import(&self, path: &str, bytes: &[u8]) -> Result<Vec<u8>, ImportError> {
        let fail = |reason: String| ImportError {
            path: path.to_owned(),
            reason,
        };
        let text = std::str::from_utf8(bytes).map_err(|_| fail("OBJ must be UTF-8 text".into()))?;
        let mesh = cleanup(&parse_obj(text).map_err(fail)?);
        let mesh = match self.lod_cell {
            Some(cell) => cluster_lod(&mesh, cell),
            None => mesh,
        };
        Ok(write_obj(&mesh).into_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DUPLICATES: &str = "\
v 0 0 0
v 1 0 0
v 1 1 0
v 0 1 0
v 0 0 0
f 1 2 3
f 1 3 4
f 5 2 3
f 1 1 2
";

    #[test]
    fn parse_fan_triangulates_and_resolves_negative_indices() {
        let mesh =
            parse_obj("v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nf 1 2 3 4\nf -1 -2 -3\n").unwrap();
        assert_eq!(mesh.triangles, vec![[0, 1, 2], [0, 2, 3], [3, 2, 1]]);
    }

    #[test]
    fn parse_rejects_bad_input_with_line_numbers() {
        assert!(parse_obj("v 0 0\n").unwrap_err().contains("line 1"));
        assert!(parse_obj("v 0 0 0\nf 1 2 3\n")
            .unwrap_err()
            .contains("out of range"));
        assert!(parse_obj("v 0 0 0\nv nan 0 0\n")
            .unwrap_err()
            .contains("line 2"));
        assert!(parse_obj("v 0 0 0\nf 0 1 1\n")
            .unwrap_err()
            .contains("start at 1"));
    }

    #[test]
    fn cleanup_merges_vertices_and_drops_degenerate_triangles() {
        let cleaned = cleanup(&parse_obj(DUPLICATES).unwrap());
        assert_eq!(cleaned.positions.len(), 4, "the duplicate origin merges");
        // Fan gives [0,1,2], [0,2,3], [4,1,2] (= [0,1,2]), [0,0,1] (dropped: repeated corner).
        assert_eq!(cleaned.triangles.len(), 3);
    }

    #[test]
    fn zero_area_triangles_are_dropped() {
        let line = parse_obj("v 0 0 0\nv 1 0 0\nv 2 0 0\nf 1 2 3\n").unwrap();
        assert!(cleanup(&line).triangles.is_empty());
    }

    #[test]
    fn cleaned_output_round_trips_and_is_stable() {
        let cleaned = cleanup(&parse_obj(DUPLICATES).unwrap());
        let text = write_obj(&cleaned);
        assert_eq!(parse_obj(&text).unwrap(), cleaned);
        assert_eq!(write_obj(&cleaned), text);
    }

    #[test]
    fn clustering_reduces_a_dense_grid() {
        // 11 x 11 grid, spacing 0.1, so 121 vertices over [0, 1] x [0, 1].
        let mut mesh = Mesh::default();
        for y in 0..11 {
            for x in 0..11 {
                mesh.positions.push([x as f32 * 0.1, y as f32 * 0.1, 0.0]);
            }
        }
        for y in 0..10u32 {
            for x in 0..10u32 {
                let a = y * 11 + x;
                mesh.triangles.push([a, a + 1, a + 11]);
                mesh.triangles.push([a + 1, a + 12, a + 11]);
            }
        }
        let original = cleanup(&mesh);
        let lod = cluster_lod(&mesh, 0.5);
        assert_eq!(original.positions.len(), 121);
        assert!(lod.positions.len() < 20, "got {}", lod.positions.len());
        assert!(!lod.triangles.is_empty());
    }

    #[test]
    fn collision_bounds_cover_all_points() {
        let mesh = parse_obj("v -1 2 0\nv 3 -4 5\nv 0 0 0\n").unwrap();
        let b = collision_bounds(&mesh).unwrap();
        assert_eq!(b.min, [-1.0, -4.0, 0.0]);
        assert_eq!(b.max, [3.0, 2.0, 5.0]);
        assert!(collision_bounds(&Mesh::default()).is_none());
    }

    #[test]
    fn importer_accepts_obj_and_is_deterministic() {
        let shaper = ObjShaper::cleanup("obj-clean");
        assert!(shaper.accepts("obj"));
        assert!(!shaper.accepts("png"));
        let a = shaper.import("rock.obj", DUPLICATES.as_bytes()).unwrap();
        let b = shaper.import("rock.obj", DUPLICATES.as_bytes()).unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn importer_reports_bad_meshes_with_the_path() {
        let err = ObjShaper::cleanup("obj-clean")
            .import("broken.obj", b"v 0 0\n")
            .unwrap_err();
        assert_eq!(err.path, "broken.obj");
    }
}
