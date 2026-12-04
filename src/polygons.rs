//! Polygon meshes in and out of the engine, as plain arrays: what Inca's meshes and the
//! Inca bridge carry. In: polygons triangulated with quad pairs, the original polygons kept
//! on the document (`Multires::obj_layout`) with their corner UVs and groups. Out: the
//! original polygons while they still fit, else quad pairs, else triangles.

use crate::mesh::SculptMesh;
use glam::{Mat4, Vec2, Vec3};

/// A polygon mesh: the same fields as the bridge's wire mesh.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Polygons {
    pub positions: Vec<[f32; 3]>,
    /// Corners of each polygon (at least 3), counter-clockwise seen from outside.
    pub face_sizes: Vec<u32>,
    /// Vertex of each corner, face after face.
    pub indices: Vec<u32>,
    /// Texture coordinates per corner, parallel to `indices`.
    pub uvs: Option<Vec<[f32; 2]>>,
    /// Group per face (a polygroup).
    pub groups: Option<Vec<u32>>,
    /// Straight (not premultiplied) sRGB RGBA per vertex; alpha 0 means unpainted.
    pub colors: Option<Vec<[u8; 4]>>,
}

impl Polygons {
    pub fn face_count(&self) -> usize {
        self.face_sizes.len()
    }

    /// Where each face's corners start in `indices`, and the end.
    pub fn face_offsets(&self) -> Vec<usize> {
        let mut out = Vec::with_capacity(self.face_sizes.len() + 1);
        let mut at = 0;
        out.push(0);
        for &n in &self.face_sizes {
            at += n as usize;
            out.push(at);
        }
        out
    }
}

/// Straight sRGB from Klay's premultiplied polypaint (alpha 0: unpainted).
pub fn straight(c: [u8; 4]) -> [u8; 4] {
    let a = c[3] as u32;
    if a == 0 {
        return [0, 0, 0, 0];
    }
    let f = |v: u8| ((v as u32 * 255 + a / 2) / a).min(255) as u8;
    [f(c[0]), f(c[1]), f(c[2]), c[3]]
}

/// Klay's premultiplied polypaint from straight sRGB.
pub fn premultiplied(c: [u8; 4]) -> [u8; 4] {
    let a = c[3] as u32;
    let f = |v: u8| ((v as u32 * a + 127) / 255) as u8;
    [f(c[0]), f(c[1]), f(c[2]), c[3]]
}

/// A polygon of a Klay mesh: its corners as (triangle, corner) and the triangles it covers.
pub struct Face {
    pub corners: Vec<(u32, u8)>,
    pub tris: Vec<u32>,
}

/// The polygons a Klay mesh stands for: the original ones it was imported with (when
/// `layout` still fits), else its quad pairs, else its triangles.
pub fn polygons(mesh: &SculptMesh, layout: Option<&crate::obj::Layout>) -> Vec<Face> {
    let n = mesh.triangle_count();
    let tri = |t: u32| Face { corners: vec![(t, 0), (t, 1), (t, 2)], tris: vec![t] };
    if let Some(l) = layout.filter(|l| !l.ends.is_empty() && l.triangles.len() == n && l.ends.last() == Some(&(n as u32)) && l.boundary.len() == n + 2 * l.ends.len()) {
        let mut out = Vec::with_capacity(l.ends.len());
        let mut begin = 0;
        for (f, &end) in l.ends.iter().enumerate() {
            let tris = l.triangles[begin..end as usize].to_vec();
            let corners = l.boundary[begin + 2 * f..end as usize + 2 * (f + 1)].iter().map(|&c| (c / 3, (c % 3) as u8)).collect();
            begin = end as usize;
            out.push(Face { corners, tris });
        }
        return out;
    }
    if mesh.quads.iter().any(|&d| d != crate::mesh::LONE) {
        let mates = mesh.quad_mates();
        let mut out = Vec::with_capacity(n / 2 + 1);
        for (t, mate) in mates.into_iter().enumerate() {
            match mate {
                Some(q) if t < q => {
                    let (d, e) = (mesh.quads[t] as u8, mesh.quads[q] as u8);
                    let (t, q) = (t as u32, q as u32);
                    out.push(Face { corners: vec![(t, (d + 1) % 3), (t, (d + 2) % 3), (t, d), (q, (e + 2) % 3)], tris: vec![t, q] });
                }
                Some(_) => {}
                None => out.push(tri(t as u32)),
            }
        }
        return out;
    }
    (0..n as u32).map(tri).collect()
}

/// Face sizes and corner vertices of `faces` over `mesh`.
pub fn topology(mesh: &SculptMesh, faces: &[Face]) -> (Vec<u32>, Vec<u32>) {
    let sizes = faces.iter().map(|f| f.corners.len() as u32).collect();
    let idx = faces.iter().flat_map(|f| f.corners.iter().map(|&(t, k)| mesh.indices[3 * t as usize + k as usize])).collect();
    (sizes, idx)
}

/// A Klay mesh as polygons, positions through `to_host`; `uvs` per triangle (or empty).
pub fn to_polygons(mesh: &SculptMesh, layout: Option<&crate::obj::Layout>, uvs: &[[Vec2; 3]], to_host: Mat4) -> Polygons {
    let faces = polygons(mesh, layout);
    let (face_sizes, indices) = topology(mesh, &faces);
    let with_uvs = !uvs.is_empty() && uvs.len() == mesh.triangle_count();
    Polygons {
        positions: mesh.positions.iter().map(|&p| to_host.transform_point3(p).to_array()).collect(),
        face_sizes,
        indices,
        uvs: with_uvs.then(|| faces.iter().flat_map(|f| f.corners.iter().map(|&(t, k)| uvs[t as usize][k as usize].to_array())).collect()),
        groups: (!mesh.groups.is_empty()).then(|| faces.iter().map(|f| mesh.group(f.tris[0]) as u32).collect()),
        colors: (!mesh.colors.is_empty() && mesh.colors.iter().any(|c| c[3] != 0)).then(|| mesh.colors.iter().map(|&c| straight(c)).collect()),
    }
}

/// Polygons as an import (triangles, quad pairs, original polygons and corner UVs),
/// positions through `to_klay`. `Imported::into_doc` makes the level stack.
pub fn imported(mesh: &Polygons, group_names: &[String], to_klay: Mat4) -> crate::obj::Imported {
    let mut m = crate::obj::Imported { positions: mesh.positions.iter().map(|&p| to_klay.transform_point3(Vec3::from(p))).collect(), ..Default::default() };
    if let Some(c) = &mesh.colors {
        m.colors = c.iter().map(|&c| premultiplied(c)).collect();
    }
    let offsets = mesh.face_offsets();
    let fan = [[0, 1, 2], [0, 2, 3]];
    for f in 0..mesh.face_count() {
        let corners: Vec<(u32, Option<Vec2>)> = (offsets[f]..offsets[f + 1]).map(|c| (mesh.indices[c], mesh.uvs.as_ref().map(|u| Vec2::from(u[c])))).collect();
        let n = corners.len();
        let long;
        let tris: &[[usize; 3]] = if n <= 4 {
            &fan[..n - 2]
        } else {
            let points: Vec<Vec3> = corners.iter().map(|&(v, _)| m.positions[v as usize]).collect();
            let ear = crate::obj::triangulate(&points);
            long = if ear.len() == n - 2 { ear } else { (1..n - 1).map(|i| [0, i, i + 1]).collect() };
            &long
        };
        let group = mesh.groups.as_ref().map_or(0, |g| g[f].min(u16::MAX as u32) as u16);
        m.push_polygon(&corners, tris, group);
    }
    m.compact_attributes();
    if mesh.groups.is_some() {
        m.layout.groups = group_names.to_vec();
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quads_and_an_ngon_go_in_and_come_back_as_the_same_polygons() {
        // A quad, a pentagon and a triangle side by side in the z = 0 plane.
        let p = Polygons {
            positions: vec![[0., 0., 0.], [1., 0., 0.], [1., 1., 0.], [0., 1., 0.], [2., 0., 0.], [2.4, 0.6, 0.], [2., 1.2, 0.], [1.5, 2., 0.]],
            face_sizes: vec![4, 5, 3],
            indices: vec![0, 1, 2, 3, 1, 4, 5, 6, 2, 2, 6, 7],
            ..Default::default()
        };
        let doc = imported(&p, &[], Mat4::IDENTITY).into_doc(1_000_000);
        let back = to_polygons(doc.base_mesh(), Some(&doc.obj_layout), &[], Mat4::IDENTITY);
        assert_eq!(back.face_sizes, p.face_sizes);
        // The same corners, by position (the engine renumbers vertices).
        let corner = |m: &Polygons, c: usize| m.positions[m.indices[c] as usize];
        for c in 0..p.indices.len() {
            assert_eq!(corner(&back, c), corner(&p, c), "corner {c}");
        }
    }
}
