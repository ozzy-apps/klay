//! Geometry › Repair Mesh: a closed, manifold, consistently wound surface made from a broken
//! one, keeping every triangle it can. In order:
//!
//! 1. **Weld**: points on open borders that sit within a hair of each other (1e-5 of the
//!    model's size) become one, which closes seams (an import split at its UV seams, pieces
//!    that were meant to be joined).
//! 2. **Flat and repeated triangles** go. A face two solids share, there once each way
//!    round, goes from both so the solids become one.
//! 3. **Non-manifold edges** (three or more triangles) are split: the triangles round the
//!    edge are paired off by angle, each pair keeping the edge, the way a solid's inside lies
//!    between them. Points where pieces only touch (bow-ties) come apart the same way.
//! 4. Each piece is **wound one way** (the way most of its triangles already were).
//! 5. Stray triangles with no neighbour go, and the **holes** left are capped: a triangle for
//!    three sides, a fan round the middle for more. The caps get one new polygroup.
//! 6. Every closed piece is **turned outward** (positive volume).
//!
//! Self-intersections are left: Remesh rebuilds a surface through those.

use crate::mesh::{shared_edge, SculptMesh, LONE};
use glam::Vec3;
use rayon::prelude::*;
use std::collections::HashMap;

/// Border points closer than this, times the model's bounding diagonal, are welded.
pub const WELD: f32 = 1e-5;

/// What [`repaired`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// Border points welded onto another.
    pub welded: usize,
    /// Triangles taken out: flat, repeated, shared walls, strays.
    pub removed: usize,
    /// Edges of three or more triangles split into pairs.
    pub split_edges: usize,
    /// Points that came apart (each extra copy counted).
    pub split_points: usize,
    /// Triangles of the model turned round.
    pub flipped: usize,
    /// Holes capped.
    pub holes: usize,
}

impl Report {
    pub fn changed(&self) -> bool {
        *self != Self::default()
    }

    /// One line for the notice: "welded 12 points · 3 holes closed".
    pub fn summary(&self) -> String {
        let n = |x: usize, one: &str, many: &str| format!("{} {}", crate::fmt_count(x), if x == 1 { one } else { many });
        let mut parts = Vec::new();
        if self.welded > 0 {
            parts.push(format!("welded {}", n(self.welded, "point", "points")));
        }
        if self.split_edges > 0 {
            parts.push(format!("split {}", n(self.split_edges, "non-manifold edge", "non-manifold edges")));
        }
        if self.split_points > 0 && self.split_edges == 0 {
            parts.push(format!("split {}", n(self.split_points, "touching point", "touching points")));
        }
        if self.removed > 0 {
            parts.push(format!("removed {}", n(self.removed, "bad triangle", "bad triangles")));
        }
        if self.flipped > 0 {
            parts.push(format!("turned {}", n(self.flipped, "triangle", "triangles")));
        }
        if self.holes > 0 {
            parts.push(format!("closed {}", n(self.holes, "hole", "holes")));
        }
        if parts.is_empty() {
            "nothing to fix".into()
        } else {
            parts.join(" · ")
        }
    }
}

/// The repaired mesh and what was done, or `None` when it was already closed, manifold and
/// wound outward (or nothing of it would be left).
pub fn repaired(mesh: &SculptMesh) -> Option<(SculptMesh, Report)> {
    let mut r = Report::default();
    let n_tris = mesh.triangle_count();
    let mut positions = mesh.positions.clone();
    let mut colors = mesh.colors.clone();
    let mut tris: Vec<[u32; 3]> = mesh.indices.chunks_exact(3).map(|t| [t[0], t[1], t[2]]).collect();
    // Which input triangle each one is (u32::MAX for a cap), its group, whether it was turned.
    let mut origin: Vec<u32> = (0..n_tris as u32).collect();
    let mut groups: Vec<u16> = (0..n_tris as u32).map(|t| mesh.group(t)).collect();
    let mut turned = vec![false; n_tris];

    // 1. Weld open seams.
    let (remap, welded) = weld_borders(&positions, &tris);
    r.welded = welded;
    if welded > 0 {
        for t in &mut tris {
            for v in t {
                *v = remap[*v as usize];
            }
        }
    }

    // 2. Flat and repeated triangles, shared walls.
    let keep = flat_and_repeated(&tris);
    r.removed += keep.iter().filter(|&&k| !k).count();
    retain(&keep, &mut tris, &mut origin, &mut groups, &mut turned);
    if tris.is_empty() {
        return None;
    }

    // 3. Non-manifold edges and touching points.
    let pairs = pair_sides(&positions, &tris, &mut r);
    split_points(&mut positions, &mut colors, &mut tris, &pairs, &mut r);

    // 4. One winding per piece; stray triangles out.
    let degree = orient_pieces(&mut tris, &pairs, &mut turned);
    if degree.iter().any(|&d| d > 0) {
        let keep: Vec<bool> = degree.iter().map(|&d| d > 0).collect();
        r.removed += keep.iter().filter(|&&k| !k).count();
        retain(&keep, &mut tris, &mut origin, &mut groups, &mut turned);
    }

    // 5. Cap the holes.
    let flat: Vec<u32> = tris.iter().flatten().copied().collect();
    let loops = crate::subtool_ops::border_loops(&flat, positions.len());
    let cap_group = groups.iter().copied().max().unwrap_or(0).saturating_add(1);
    for lp in loops {
        if lp.len() < 3 {
            continue;
        }
        r.holes += 1;
        let mut cap = |tri: [u32; 3], tris: &mut Vec<[u32; 3]>| {
            tris.push(tri);
            origin.push(u32::MAX);
            groups.push(cap_group);
            turned.push(false);
        };
        if lp.len() == 3 {
            cap([lp[2], lp[1], lp[0]], &mut tris);
            continue;
        }
        let centre = positions.len() as u32;
        positions.push(lp.iter().map(|&v| positions[v as usize]).sum::<Vec3>() / lp.len() as f32);
        if !colors.is_empty() {
            let sum = lp.iter().fold([0u32; 4], |acc, &v| {
                let c = colors[v as usize];
                [acc[0] + c[0] as u32, acc[1] + c[1] as u32, acc[2] + c[2] as u32, acc[3] + c[3] as u32]
            });
            colors.push(sum.map(|x| (x / lp.len() as u32) as u8));
        }
        for k in 0..lp.len() {
            // The border runs a → b in its triangle; the cap meets it as b → a.
            let (a, b) = (lp[k], lp[(k + 1) % lp.len()]);
            cap([b, a, centre], &mut tris);
        }
    }

    // 6. Closed pieces outward.
    turn_outward(&positions, &mut tris, &mut turned);
    r.flipped = turned.iter().zip(&origin).filter(|&(&t, &o)| t && o != u32::MAX).count();

    if !r.changed() {
        return None;
    }

    // Unused points (welded away) out; quads kept where both halves are.
    let mut used = vec![u32::MAX; positions.len()];
    let (mut out_p, mut out_c) = (Vec::new(), Vec::new());
    let mut indices = Vec::with_capacity(tris.len() * 3);
    for t in &tris {
        for &v in t {
            if used[v as usize] == u32::MAX {
                used[v as usize] = out_p.len() as u32;
                out_p.push(positions[v as usize]);
                if !colors.is_empty() {
                    out_c.push(colors[v as usize]);
                }
            }
            indices.push(used[v as usize]);
        }
    }
    let quads = if mesh.quads.is_empty() {
        Vec::new()
    } else {
        let mut now = vec![u32::MAX; n_tris];
        for (i, &o) in origin.iter().enumerate() {
            if o != u32::MAX {
                now[o as usize] = i as u32;
            }
        }
        origin
            .iter()
            .enumerate()
            .map(|(i, &o)| {
                let partner = (o != u32::MAX).then(|| mesh.quad_partner(o)).flatten().map(|p| now[p as usize]);
                match partner {
                    Some(j) if j != u32::MAX => {
                        let (a, b) = (&indices[3 * i..3 * i + 3], &indices[3 * j as usize..3 * j as usize + 3]);
                        shared_edge(a, b).unwrap_or(LONE)
                    }
                    _ => LONE,
                }
            })
            .collect()
    };
    Some((SculptMesh::from_raw_full(out_p, indices, groups, out_c, quads), r))
}

fn retain(keep: &[bool], tris: &mut Vec<[u32; 3]>, origin: &mut Vec<u32>, groups: &mut Vec<u16>, turned: &mut Vec<bool>) {
    let mut i = 0;
    let mut k = keep.iter();
    tris.retain(|_| *k.next().unwrap());
    origin.retain(|_| {
        i += 1;
        keep[i - 1]
    });
    i = 0;
    groups.retain(|_| {
        i += 1;
        keep[i - 1]
    });
    i = 0;
    turned.retain(|_| {
        i += 1;
        keep[i - 1]
    });
}

/// Every triangle side as its (low, high) vertex key and its corner `3t + k` (the side runs
/// from corner `k` to `k + 1`), sorted by key so each edge's sides are together.
fn sides(tris: &[[u32; 3]]) -> Vec<(u64, u32)> {
    let mut s: Vec<(u64, u32)> = tris
        .par_iter()
        .enumerate()
        .flat_map_iter(|(t, tri)| {
            (0..3).map(move |k| {
                let (a, b) = (tri[k], tri[(k + 1) % 3]);
                (((a.min(b) as u64) << 32) | a.max(b) as u64, (3 * t + k) as u32)
            })
        })
        .collect();
    s.par_sort_unstable();
    s
}

/// Border points (on an edge of one triangle) welded onto a point within [`WELD`] of the
/// model's size: the new id of every point, and how many moved.
fn weld_borders(positions: &[Vec3], tris: &[[u32; 3]]) -> (Vec<u32>, usize) {
    let mut remap: Vec<u32> = (0..positions.len() as u32).collect();
    let s = sides(tris);
    let mut border: Vec<u32> = s
        .chunk_by(|x, y| x.0 == y.0)
        .filter(|run| run.len() == 1)
        .flat_map(|run| [(run[0].0 >> 32) as u32, run[0].0 as u32])
        .collect();
    if border.is_empty() {
        return (remap, 0);
    }
    border.sort_unstable();
    border.dedup();
    let (lo, hi) = tris.iter().flatten().fold((Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)), |(lo, hi), &v| {
        let p = positions[v as usize];
        (lo.min(p), hi.max(p))
    });
    let eps = WELD * (hi - lo).length();
    if !(eps > 0.0 && eps.is_finite()) {
        return (remap, 0);
    }
    let cell = |p: Vec3| (p / eps).floor().as_ivec3();
    let mut grid: HashMap<glam::IVec3, Vec<u32>> = HashMap::new();
    let mut welded = 0;
    for &v in &border {
        let p = positions[v as usize];
        let c = cell(p);
        let mut found = None;
        'look: for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    for &w in grid.get(&(c + glam::IVec3::new(dx, dy, dz))).map_or(&[][..], |v| v) {
                        if positions[w as usize].distance_squared(p) <= eps * eps {
                            found = Some(w);
                            break 'look;
                        }
                    }
                }
            }
        }
        match found {
            Some(w) => {
                remap[v as usize] = w;
                welded += 1;
            }
            None => grid.entry(c).or_default().push(v),
        }
    }
    (remap, welded)
}

/// Which triangles to keep: not flat (two corners at one point), not a repeat of one kept.
/// Where the same three points carry a triangle each way round (a wall two solids share),
/// both go, unless that would take out half the model (a double-sided sheet), when one is
/// kept as for any repeat.
fn flat_and_repeated(tris: &[[u32; 3]]) -> Vec<bool> {
    let mut keep = vec![true; tris.len()];
    // Sorted points, and whether the triangle runs them round the even way.
    let mut keyed: Vec<([u32; 3], bool, u32)> = Vec::with_capacity(tris.len());
    for (t, tri) in tris.iter().enumerate() {
        let [a, b, c] = *tri;
        if a == b || b == c || a == c {
            keep[t] = false;
            continue;
        }
        let m = if a < b && a < c { 0 } else if b < c { 1 } else { 2 };
        let even = tri[(m + 1) % 3] < tri[(m + 2) % 3];
        let mut s = *tri;
        s.sort_unstable();
        keyed.push((s, even, t as u32));
    }
    keyed.par_sort_unstable();
    let mut walls = Vec::new();
    for run in keyed.chunk_by(|x, y| x.0 == y.0) {
        if run.len() == 1 {
            continue;
        }
        let both_ways = run.iter().any(|e| e.1) && run.iter().any(|e| !e.1);
        for e in &run[1..] {
            keep[e.2 as usize] = false;
        }
        if both_ways {
            walls.push(run[0].2);
        }
    }
    if walls.len() * 2 * 2 < tris.len() {
        for t in walls {
            keep[t as usize] = false;
        }
    }
    keep
}

/// The pairs of triangle corners whose sides share an edge (`3t + k`, the side from corner
/// `k` to `k + 1`). An edge of two triangles pairs them; one of three or more pairs them
/// off by their angle round the edge.
fn pair_sides(positions: &[Vec3], tris: &[[u32; 3]], r: &mut Report) -> Vec<(u32, u32)> {
    let s = sides(tris);
    let mut pairs = Vec::with_capacity(s.len() / 2);
    for run in s.chunk_by(|x, y| x.0 == y.0) {
        match run.len() {
            1 => {}
            2 => pairs.push((run[0].1, run[1].1)),
            _ => {
                r.split_edges += 1;
                pairs.extend(pair_round_edge(positions, tris, run));
            }
        }
    }
    pairs
}

/// Pair off the triangles round one edge of three or more: sorted by angle round it, each
/// with a neighbour, choosing the pairing that runs the edge both ways in most pairs and,
/// next, has a solid's inside between its pairs (each triangle's normal facing away). An
/// odd one out stays unpaired: its side becomes a border.
fn pair_round_edge(positions: &[Vec3], tris: &[[u32; 3]], run: &[(u64, u32)]) -> Vec<(u32, u32)> {
    let (a, b) = ((run[0].0 >> 32) as u32, run[0].0 as u32);
    let (pa, pb) = (positions[a as usize], positions[b as usize]);
    let d = (pb - pa).normalize_or_zero();
    let x = if d == Vec3::ZERO { Vec3::X } else { d.any_orthonormal_vector() };
    let y = d.cross(x);
    struct Side {
        corner: u32,
        angle: f32,
        forward: bool,
        /// The solid's inside lies counter-clockwise (round `d`) of the triangle / clockwise.
        inside_ccw: bool,
        inside_cw: bool,
    }
    let mut round: Vec<Side> = run
        .iter()
        .map(|&(_, corner)| {
            let tri = tris[corner as usize / 3];
            let k = corner as usize % 3;
            let p = tri.map(|v| positions[v as usize]);
            let u = (p[(k + 2) % 3] - pa).reject_from_normalized(d).normalize_or_zero();
            let n = (p[1] - p[0]).cross(p[2] - p[0]);
            let w = d.cross(u);
            Side { corner, angle: u.dot(y).atan2(u.dot(x)), forward: tri[k] == a, inside_ccw: n.dot(w) < 0.0, inside_cw: n.dot(w) > 0.0 }
        })
        .collect();
    round.sort_by(|p, q| p.angle.total_cmp(&q.angle));
    let k = round.len();
    let mut best = (0, i32::MIN);
    for start in 0..k {
        let score: i32 = (0..k / 2)
            .map(|i| {
                let (f, g) = (&round[(start + 2 * i) % k], &round[(start + 2 * i + 1) % k]);
                2 * (f.forward != g.forward) as i32 + f.inside_ccw as i32 + g.inside_cw as i32
            })
            .sum();
        if score > best.1 {
            best = (start, score);
        }
    }
    (0..k / 2).map(|i| (round[(best.0 + 2 * i) % k].corner, round[(best.0 + 2 * i + 1) % k].corner)).collect()
}

fn find(parent: &mut [u32], mut x: u32) -> u32 {
    while parent[x as usize] != x {
        parent[x as usize] = parent[parent[x as usize] as usize];
        x = parent[x as usize];
    }
    x
}

fn union(parent: &mut [u32], a: u32, b: u32) {
    let (a, b) = (find(parent, a), find(parent, b));
    if a != b {
        parent[a.max(b) as usize] = a.min(b);
    }
}

/// Give each fan of triangles round a point its own copy of the point: corners are joined
/// across paired sides only, so the pieces of a split edge and pieces touching at a point
/// come apart.
fn split_points(positions: &mut Vec<Vec3>, colors: &mut Vec<[u8; 4]>, tris: &mut [[u32; 3]], pairs: &[(u32, u32)], r: &mut Report) {
    let mut parent: Vec<u32> = (0..3 * tris.len() as u32).collect();
    // The corner of the triangle of side `c` that holds point `v`.
    let corner_at = |tris: &[[u32; 3]], c: u32, v: u32| {
        let t = c / 3;
        3 * t + tris[t as usize].iter().position(|&x| x == v).unwrap() as u32
    };
    for &(c1, c2) in pairs {
        let tri = tris[c1 as usize / 3];
        let k = c1 as usize % 3;
        for v in [tri[k], tri[(k + 1) % 3]] {
            let (x, y) = (corner_at(tris, c1, v), corner_at(tris, c2, v));
            union(&mut parent, x, y);
        }
    }
    let mut owner = vec![u32::MAX; positions.len()];
    let mut id_of_root = vec![u32::MAX; parent.len()];
    for c in 0..parent.len() as u32 {
        let root = find(&mut parent, c);
        let v = tris[c as usize / 3][c as usize % 3];
        if id_of_root[root as usize] == u32::MAX {
            id_of_root[root as usize] = if owner[v as usize] == u32::MAX {
                owner[v as usize] = root;
                v
            } else {
                positions.push(positions[v as usize]);
                if !colors.is_empty() {
                    colors.push(colors[v as usize]);
                }
                r.split_points += 1;
                positions.len() as u32 - 1
            };
        }
        tris[c as usize / 3][c as usize % 3] = id_of_root[root as usize];
    }
}

/// Wind every piece (triangles joined by paired sides) one way: the way most of its
/// triangles already run. Returns how many paired sides each triangle has (0: a stray).
fn orient_pieces(tris: &mut [[u32; 3]], pairs: &[(u32, u32)], turned: &mut [bool]) -> Vec<u32> {
    let n = tris.len();
    let mut degree = vec![0u32; n];
    for &(a, b) in pairs {
        degree[a as usize / 3] += 1;
        degree[b as usize / 3] += 1;
    }
    let mut offsets = vec![0u32; n + 1];
    for t in 0..n {
        offsets[t + 1] = offsets[t] + degree[t];
    }
    let mut fill = offsets.clone();
    // Neighbour and whether the two run the shared edge the same way (one must turn).
    let mut adj = vec![(0u32, false); offsets[n] as usize];
    let runs = |tris: &[[u32; 3]], c: u32| {
        let tri = tris[c as usize / 3];
        let k = c as usize % 3;
        (tri[k], tri[(k + 1) % 3])
    };
    for &(a, b) in pairs {
        let same = runs(tris, a) == runs(tris, b);
        let (ta, tb) = (a / 3, b / 3);
        adj[fill[ta as usize] as usize] = (tb, same);
        fill[ta as usize] += 1;
        adj[fill[tb as usize] as usize] = (ta, same);
        fill[tb as usize] += 1;
    }
    let mut flip: Vec<Option<bool>> = vec![None; n];
    let mut piece = Vec::new();
    for seed in 0..n {
        if flip[seed].is_some() {
            continue;
        }
        piece.clear();
        flip[seed] = Some(false);
        piece.push(seed as u32);
        let mut i = 0;
        while i < piece.len() {
            let t = piece[i] as usize;
            i += 1;
            let f = flip[t].unwrap();
            for &(o, same) in &adj[offsets[t] as usize..offsets[t + 1] as usize] {
                if flip[o as usize].is_none() {
                    flip[o as usize] = Some(f ^ same);
                    piece.push(o);
                }
            }
        }
        let turning = piece.iter().filter(|&&t| flip[t as usize] == Some(true)).count();
        let invert = turning * 2 > piece.len();
        for &t in &piece {
            if flip[t as usize].unwrap() != invert {
                tris[t as usize].swap(1, 2);
                turned[t as usize] ^= true;
            }
        }
    }
    degree
}

/// Turn every piece whose triangles enclose a negative volume.
fn turn_outward(positions: &[Vec3], tris: &mut [[u32; 3]], turned: &mut [bool]) {
    let mut parent: Vec<u32> = (0..positions.len() as u32).collect();
    for t in tris.iter() {
        union(&mut parent, t[0], t[1]);
        union(&mut parent, t[0], t[2]);
    }
    let mut volume: HashMap<u32, f64> = HashMap::new();
    let roots: Vec<u32> = tris.iter().map(|t| find(&mut parent, t[0])).collect();
    for (t, &root) in tris.iter().zip(&roots) {
        let [a, b, c] = t.map(|v| positions[v as usize].as_dvec3());
        *volume.entry(root).or_insert(0.0) += a.dot(b.cross(c));
    }
    for ((t, turn), root) in tris.iter_mut().zip(turned.iter_mut()).zip(&roots) {
        if volume[root] < 0.0 {
            t.swap(1, 2);
            *turn ^= true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::print::check;

    fn cube() -> (Vec<Vec3>, Vec<u32>) {
        let (p, i, _) = crate::primitive::Settings { kind: crate::primitive::Primitive::Cube, ..Default::default() }.build(1.0);
        (p, i)
    }

    fn mesh(p: Vec<Vec3>, i: Vec<u32>) -> SculptMesh {
        let groups = vec![0; i.len() / 3];
        SculptMesh::from_raw_with_groups(p, i, groups)
    }

    fn volume(m: &SculptMesh) -> f64 {
        m.indices.chunks_exact(3).map(|t| {
            let [a, b, c] = [t[0], t[1], t[2]].map(|v| m.positions[v as usize].as_dvec3());
            a.dot(b.cross(c)) / 6.0
        }).sum()
    }

    fn assert_watertight(m: &SculptMesh) {
        let c = check(&m.indices);
        assert!(c.watertight(), "{c:?}");
        assert!(volume(m) > 0.0, "wound outward");
    }

    #[test]
    fn a_closed_mesh_needs_nothing() {
        let (p, i) = cube();
        assert!(repaired(&mesh(p, i)).is_none());
    }

    #[test]
    fn holes_are_capped_and_seams_welded() {
        let (p, i) = cube();
        // Unweld every triangle (an STL-like soup), nudged a hair, and drop two triangles.
        let mut soup_p = Vec::new();
        let mut soup_i = Vec::new();
        for (n, t) in i.chunks_exact(3).enumerate() {
            if n == 3 || n == 7 {
                continue;
            }
            for &v in t {
                soup_i.push(soup_p.len() as u32);
                soup_p.push(p[v as usize] + Vec3::splat(1e-7 * (n % 3) as f32));
            }
        }
        let (out, r) = repaired(&mesh(soup_p, soup_i)).unwrap();
        assert!(r.welded > 0 && r.holes >= 1, "{r:?}");
        assert_watertight(&out);
    }

    #[test]
    fn an_inside_out_mesh_is_turned_and_flipped_triangles_agree() {
        let (p, mut i) = cube();
        for t in i.chunks_exact_mut(3) {
            t.swap(1, 2);
        }
        let (out, r) = repaired(&mesh(p.clone(), i.clone())).unwrap();
        assert_eq!(r.flipped, i.len() / 3, "{r:?}");
        assert_watertight(&out);
        // One triangle turned the wrong way round.
        let (p, mut i) = cube();
        i.swap(1, 2);
        let (out, r) = repaired(&mesh(p, i)).unwrap();
        assert_eq!(r.flipped, 1, "{r:?}");
        assert_watertight(&out);
    }

    /// Two cubes sharing one edge (four triangles on it): split into two closed cubes.
    #[test]
    fn a_shared_edge_is_split() {
        let (p, i) = cube();
        let lo = p.iter().fold(Vec3::MAX, |a, &b| a.min(b));
        let hi = p.iter().fold(Vec3::MIN, |a, &b| a.max(b));
        let size = hi - lo;
        let mut pos = p.clone();
        let shift = Vec3::new(size.x, size.y, 0.0);
        pos.extend(p.iter().map(|&q| q + shift));
        let mut idx = i.clone();
        idx.extend(i.iter().map(|&v| v + p.len() as u32));
        // STL-style weld joins the two cubes along their shared edge.
        let corners: Vec<[f32; 3]> = idx.iter().map(|&v| pos[v as usize].to_array()).collect();
        let (wp, wi, _) = crate::stl::weld(&corners);
        assert!(check(&wi).non_manifold > 0, "the cubes share an edge");
        let (out, r) = repaired(&mesh(wp, wi)).unwrap();
        assert!(r.split_edges > 0, "{r:?}");
        assert_eq!(r.holes, 0, "{r:?}");
        assert_watertight(&out);
        assert_eq!(check(&out.indices).shells, 2);
    }

    /// Two cubes face to face, the shared face welded and kept once (a wall): one solid.
    #[test]
    fn a_shared_wall_becomes_one_solid() {
        let (p, i) = cube();
        let lo = p.iter().fold(Vec3::MAX, |a, &b| a.min(b));
        let hi = p.iter().fold(Vec3::MIN, |a, &b| a.max(b));
        let mut pos = p.clone();
        pos.extend(p.iter().map(|&q| q + Vec3::new(hi.x - lo.x, 0.0, 0.0)));
        let mut idx = i.clone();
        idx.extend(i.iter().map(|&v| v + p.len() as u32));
        let corners: Vec<[f32; 3]> = idx.iter().map(|&v| pos[v as usize].to_array()).collect();
        // Weld without dropping the repeat: the shared face is there both ways round.
        let mut index: HashMap<[u32; 3], u32> = HashMap::new();
        let mut wp = Vec::new();
        let wi: Vec<u32> = corners.iter().map(|c| *index.entry(c.map(|x| if x == 0.0 { 0 } else { x.to_bits() })).or_insert_with(|| {
            wp.push(Vec3::from_array(*c));
            wp.len() as u32 - 1
        })).collect();
        assert!(check(&wi).non_manifold > 0);
        let (out, r) = repaired(&mesh(wp, wi)).unwrap();
        assert!(r.removed > 0, "{r:?}");
        assert_watertight(&out);
        assert_eq!(check(&out.indices).shells, 1);
    }

    #[test]
    fn an_open_sphere_with_a_stray_triangle_closes() {
        let (mut p, i) = crate::primitive::Primitive::Sphere.build(12, 1.0);
        // Cut the top cap off and add a floating triangle.
        let mut i: Vec<u32> = i.chunks_exact(3).filter(|t| t.iter().all(|&v| p[v as usize].y < 0.7)).flatten().copied().collect();
        let base = p.len() as u32;
        p.extend([Vec3::new(3.0, 0.0, 0.0), Vec3::new(3.1, 0.0, 0.0), Vec3::new(3.0, 0.1, 0.0)]);
        i.extend([base, base + 1, base + 2]);
        let (out, r) = repaired(&mesh(p, i)).unwrap();
        assert_eq!((r.holes, r.removed), (1, 1), "{r:?}");
        assert_watertight(&out);
        assert_eq!(check(&out.indices).shells, 1);
    }

    #[test]
    fn quads_survive_where_both_halves_do() {
        let (p, i, groups) = crate::primitive::Settings { kind: crate::primitive::Primitive::Cube, ..Default::default() }.build(1.0);
        let mut i = i;
        for t in i.chunks_exact_mut(3) {
            t.swap(1, 2);
        }
        let m = SculptMesh::from_raw_paired(p, i, groups);
        assert!(!m.quads.is_empty());
        let (out, _) = repaired(&m).unwrap();
        let halves = out.quads.iter().filter(|&&q| q < LONE).count();
        assert_eq!(halves, m.quads.iter().filter(|&&q| q < LONE).count());
        for t in 0..out.triangle_count() as u32 {
            if out.quads[t as usize] < LONE {
                assert!(out.quad_partner(t).is_some());
            }
        }
    }
}
