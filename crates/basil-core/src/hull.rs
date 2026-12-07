//! 3D convex hulls (incremental algorithm), for outlining what a group contains.
//!
//! Works relative to the points' centroid, so survey-scale coordinates keep full precision.
//! The result is validated (closed, every input point inside or on it); degenerate input
//! (fewer than four non-coplanar points) yields `None`.

use crate::coords::Vec3;
use std::collections::HashMap;

/// A closed convex polyhedron: triangles over `vertices`, counter-clockwise seen from outside.
#[derive(Clone, Debug, PartialEq)]
pub struct Hull {
    pub vertices: Vec<Vec3>,
    pub faces: Vec<[usize; 3]>,
}

impl Hull {
    /// The box `bounds` as a closed polyhedron (8 vertices, 12 triangles).
    pub fn cuboid(bounds: &crate::geom::Aabb) -> Hull {
        let vertices = bounds.corners().to_vec();
        // Corner index bits: 1 = max x, 2 = max y, 4 = max z (see `Aabb::corners`).
        let at = |x: usize, y: usize, z: usize| {
            vertices
                .iter()
                .position(|c| {
                    (c.x == if x == 1 { bounds.max.x } else { bounds.min.x })
                        && (c.y == if y == 1 { bounds.max.y } else { bounds.min.y })
                        && (c.z == if z == 1 { bounds.max.z } else { bounds.min.z })
                })
                .expect("Aabb::corners has every min/max combination")
        };
        // Each face as a quad, counter-clockwise from outside.
        let quads = [
            [at(0, 0, 0), at(0, 1, 0), at(1, 1, 0), at(1, 0, 0)], // bottom
            [at(0, 0, 1), at(1, 0, 1), at(1, 1, 1), at(0, 1, 1)], // top
            [at(0, 0, 0), at(1, 0, 0), at(1, 0, 1), at(0, 0, 1)], // south
            [at(0, 1, 0), at(0, 1, 1), at(1, 1, 1), at(1, 1, 0)], // north
            [at(0, 0, 0), at(0, 0, 1), at(0, 1, 1), at(0, 1, 0)], // west
            [at(1, 0, 0), at(1, 1, 0), at(1, 1, 1), at(1, 0, 1)], // east
        ];
        let faces = quads
            .iter()
            .flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]])
            .collect();
        Hull { vertices, faces }
    }

    /// Outward unit normal of face `i`.
    pub fn normal(&self, i: usize) -> Vec3 {
        let [a, b, c] = self.faces[i].map(|k| self.vertices[k]);
        (b - a).cross(c - a).normalize_or_zero()
    }

    /// Whether `p` is inside or on the hull, within `tolerance` meters.
    pub fn contains(&self, p: Vec3, tolerance: f64) -> bool {
        (0..self.faces.len()).all(|i| {
            let n = self.normal(i);
            n.dot(p - self.vertices[self.faces[i][0]]) <= tolerance
        })
    }

    /// Every undirected edge once, with the two faces that share it.
    pub fn edges(&self) -> Vec<((usize, usize), [usize; 2])> {
        let mut by_edge: HashMap<(usize, usize), usize> = HashMap::new();
        for (f, tri) in self.faces.iter().enumerate() {
            for k in 0..3 {
                by_edge.insert((tri[k], tri[(k + 1) % 3]), f);
            }
        }
        let mut out = Vec::new();
        for (&(a, b), &f) in &by_edge {
            if a < b
                && let Some(&g) = by_edge.get(&(b, a))
            {
                out.push(((a, b), [f, g]));
            }
        }
        out.sort_unstable();
        out
    }
}

struct Face {
    v: [usize; 3],
    n: Vec3,
    d: f64,
    alive: bool,
}

fn face(p: &[Vec3], v: [usize; 3]) -> Face {
    let n = (p[v[1]] - p[v[0]])
        .cross(p[v[2]] - p[v[0]])
        .normalize_or_zero();
    Face {
        v,
        n,
        d: n.dot(p[v[0]]),
        alive: true,
    }
}

/// The convex hull of `points`, or `None` if they don't span a volume.
pub fn convex_hull(points: &[Vec3]) -> Option<Hull> {
    if points.len() < 4 || points.iter().any(|p| !p.is_finite()) {
        return None;
    }
    let center = points.iter().copied().sum::<Vec3>() / points.len() as f64;
    // Deduplicate (adjacent boxes share corners) and work centered.
    let mut p: Vec<Vec3> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let extent = points
        .iter()
        .map(|q| (*q - center).length())
        .fold(0.0, f64::max);
    let eps = (extent * 1e-9).max(1e-12);
    let quantum = eps * 16.0;
    for q in points {
        let r = *q - center;
        let key = (
            (r.x / quantum).round() as i64,
            (r.y / quantum).round() as i64,
            (r.z / quantum).round() as i64,
        );
        if seen.insert(key) {
            p.push(r);
        }
    }
    // Far points first: the hull settles quickly and fewer faces get rebuilt.
    p.sort_by(|a, b| b.length_squared().total_cmp(&a.length_squared()));

    // A non-degenerate starting tetrahedron.
    let i0 = 0;
    let i1 = (0..p.len()).max_by(|&a, &b| {
        (p[a] - p[i0])
            .length_squared()
            .total_cmp(&(p[b] - p[i0]).length_squared())
    })?;
    let line = (p[i1] - p[i0]).normalize_or_zero();
    let off_line = |k: usize| (p[k] - p[i0]).reject_from_normalized(line).length();
    let i2 = (0..p.len()).max_by(|&a, &b| off_line(a).total_cmp(&off_line(b)))?;
    if off_line(i2) <= eps * 100.0 {
        return None;
    }
    let plane = (p[i1] - p[i0]).cross(p[i2] - p[i0]).normalize();
    let off_plane = |k: usize| plane.dot(p[k] - p[i0]);
    let i3 = (0..p.len()).max_by(|&a, &b| off_plane(a).abs().total_cmp(&off_plane(b).abs()))?;
    if off_plane(i3).abs() <= eps * 100.0 {
        return None;
    }
    let mut faces: Vec<Face> = if off_plane(i3) < 0.0 {
        vec![
            face(&p, [i0, i1, i2]),
            face(&p, [i0, i3, i1]),
            face(&p, [i1, i3, i2]),
            face(&p, [i2, i3, i0]),
        ]
    } else {
        vec![
            face(&p, [i0, i2, i1]),
            face(&p, [i0, i1, i3]),
            face(&p, [i1, i2, i3]),
            face(&p, [i2, i0, i3]),
        ]
    };

    for k in 0..p.len() {
        if [i0, i1, i2, i3].contains(&k) {
            continue;
        }
        let visible: Vec<usize> = faces
            .iter()
            .enumerate()
            .filter(|(_, f)| f.alive && f.n.dot(p[k]) - f.d > eps)
            .map(|(i, _)| i)
            .collect();
        if visible.is_empty() {
            continue;
        }
        // Horizon: directed edges of visible faces whose twin belongs to a hidden face.
        let mut owner: HashMap<(usize, usize), usize> = HashMap::new();
        for (i, f) in faces.iter().enumerate().filter(|(_, f)| f.alive) {
            for e in 0..3 {
                owner.insert((f.v[e], f.v[(e + 1) % 3]), i);
            }
        }
        let mut horizon = Vec::new();
        for &i in &visible {
            let v = faces[i].v;
            for e in 0..3 {
                let (a, b) = (v[e], v[(e + 1) % 3]);
                if owner.get(&(b, a)).is_some_and(|o| !visible.contains(o)) {
                    horizon.push((a, b));
                }
            }
        }
        for &i in &visible {
            faces[i].alive = false;
        }
        for (a, b) in horizon {
            faces.push(face(&p, [a, b, k]));
        }
    }

    // Compact, translate back, and validate.
    let live: Vec<[usize; 3]> = faces.iter().filter(|f| f.alive).map(|f| f.v).collect();
    let mut remap: HashMap<usize, usize> = HashMap::new();
    let mut vertices = Vec::new();
    let faces: Vec<[usize; 3]> = live
        .iter()
        .map(|tri| {
            tri.map(|v| {
                *remap.entry(v).or_insert_with(|| {
                    vertices.push(p[v] + center);
                    vertices.len() - 1
                })
            })
        })
        .collect();
    let hull = Hull { vertices, faces };
    let closed = hull.edges().len() * 2 == hull.faces.len() * 3;
    let tolerance = (extent * 1e-6).max(1e-9);
    (closed && points.iter().all(|q| hull.contains(*q, tolerance))).then_some(hull)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube(c: Vec3, s: f64) -> Vec<Vec3> {
        let mut v = Vec::new();
        for x in [-0.5, 0.5] {
            for y in [-0.5, 0.5] {
                for z in [-0.5, 0.5] {
                    v.push(c + Vec3::new(x, y, z) * s);
                }
            }
        }
        v
    }

    #[test]
    fn cuboid_is_a_closed_outward_box() {
        let b = crate::geom::Aabb::new(Vec3::new(1.0, 2.0, 3.0), Vec3::new(4.0, 7.0, 5.0));
        let h = Hull::cuboid(&b);
        assert_eq!(
            (h.vertices.len(), h.faces.len(), h.edges().len()),
            (8, 12, 18)
        );
        let center = (b.min + b.max) * 0.5;
        for i in 0..h.faces.len() {
            let c = h.faces[i].map(|k| h.vertices[k]).iter().sum::<Vec3>() / 3.0;
            assert!(h.normal(i).dot(c - center) > 0.0, "face {i} points outward");
        }
        assert!(h.contains(center, 0.0));
        assert!(!h.contains(Vec3::new(4.1, 3.0, 4.0), 1e-9));
    }

    #[test]
    fn hull_of_a_cube_is_the_cube() {
        let h = convex_hull(&cube(Vec3::ZERO, 2.0)).unwrap();
        assert_eq!(h.vertices.len(), 8);
        assert_eq!(h.faces.len(), 12);
        assert_eq!(h.edges().len(), 18, "closed: V - E + F = 2");
        for i in 0..h.faces.len() {
            let n = h.normal(i);
            let centroid = h.faces[i].map(|k| h.vertices[k]).iter().sum::<Vec3>() / 3.0;
            assert!(n.dot(centroid) > 0.0, "faces point outward");
        }
    }

    #[test]
    fn hull_of_many_boxes_contains_every_corner() {
        // Columns in a grid, a slab above, one far-off box, at survey coordinates: lots of
        // coplanar and collinear corners.
        let origin = Vec3::new(612_300.0, 4_123_400.0, 30.0);
        let mut pts = Vec::new();
        for x in [-12.0, -4.0, 4.0, 12.0] {
            for y in [-8.0, 0.0, 8.0] {
                pts.extend(cube(origin + Vec3::new(x, y, 2.0), 0.5));
            }
        }
        pts.extend(cube(origin + Vec3::new(0.0, 0.0, 4.0), 3.0));
        pts.extend(cube(origin + Vec3::new(30.0, 2.0, 0.0), 1.0));
        let h = convex_hull(&pts).unwrap();
        assert!(pts.iter().all(|p| h.contains(*p, 1e-6)));
        assert!(
            h.vertices.iter().all(|v| pts.contains(v)),
            "vertices are input points"
        );
        let v = h.vertices.len() as i64;
        let e = h.edges().len() as i64;
        let f = h.faces.len() as i64;
        assert_eq!(v - e + f, 2);
    }

    #[test]
    fn flat_input_has_no_hull() {
        let flat: Vec<Vec3> = (0..10)
            .map(|i| Vec3::new(i as f64, (i * i) as f64, 5.0))
            .collect();
        assert!(convex_hull(&flat).is_none());
        assert!(convex_hull(&flat[..3]).is_none());
    }
}
