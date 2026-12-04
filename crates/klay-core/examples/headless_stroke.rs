//! Klay's engine with no window, GPU or UI: build a sphere, drag a Clay Buildup stroke across
//! its front with X symmetry, and report what moved. This is the shape of what a host app
//! (Inca's Sculpt mode) does per pointer event: cast the pointer ray, dab at the hit, end the
//! stroke for its undo data.
//!
//!     cargo run -p klay-core --example headless_stroke --release

use glam::Vec3;
use klay_core::{
    mesh::SculptMesh,
    primitive::Primitive,
    sculpt::{Brush, BrushKind, Stroke},
};

fn main() {
    let (positions, indices) = Primitive::Sphere.build(96, 1.0);
    let mut mesh = SculptMesh::from_raw(positions, indices);
    let before = mesh.positions.clone();
    println!("sphere: {} vertices, {} triangles", mesh.positions.len(), mesh.indices.len() / 3);

    let brush = Brush { kind: BrushKind::ClayBuildup, radius: 0.2, strength: 0.6, ..Brush::default() };
    let view_dir = -Vec3::Z;
    let mut stroke = Stroke::begin(false, false, true);
    // A pointer path from left to right, 4 units in front of the sphere.
    for step in 0..=40 {
        let x = -0.6 + 0.4 * step as f32 / 40.0;
        let origin = Vec3::new(x, 0.15, 4.0);
        let Some(hit) = mesh.raycast(origin, view_dir) else { continue };
        stroke.dab(&mut mesh, &brush, hit.point, hit.normal, view_dir, (origin, view_dir));
    }
    let dabs = stroke.dabs;
    let undo = stroke.end(&mut mesh);

    let moved = mesh.positions.iter().zip(&before).filter(|(a, b)| a.distance(**b) > 1e-6).count();
    let mirrored = mesh.positions.iter().zip(&before).filter(|(a, b)| a.x > 0.2 && a.distance(**b) > 1e-6).count();
    let raised = mesh.positions.iter().zip(&before).map(|(a, b)| a.length() - b.length()).fold(0.0f32, f32::max);
    println!("stroke: {dabs} dabs, {moved} vertices moved ({mirrored} on the mirrored side), up to {raised:.4} outward");
    println!("undo data recorded: {}", undo.is_some());
    assert!(moved > 0 && mirrored > 0 && raised > 0.0, "the stroke should build clay on both sides");
}
