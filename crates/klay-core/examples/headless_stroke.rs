//! Klay's engine with no window, GPU or UI, driven the way a host app (Inca's Sculpt mode)
//! drives it: a [`Session`] gets pointer positions in canvas pixels with the camera, sculpts,
//! and keeps the undo history. Here a Clay Buildup stroke crosses a sphere with X symmetry,
//! then is undone.
//!
//!     cargo run -p klay-core --example headless_stroke --release

use glam::{Vec2, Vec3};
use klay_core::{
    camera::Camera,
    mesh::SculptMesh,
    primitive::Primitive,
    sculpt::{Brush, BrushKind, StampSettings, SPACING},
    session::{Session, StrokeSettings, View},
};

fn main() {
    let (positions, indices) = Primitive::Sphere.build(96, 1.0);
    let mut session = Session::new(SculptMesh::from_raw(positions, indices), "Sphere 1".into(), 64_000_000);
    let before = session.mesh().positions.clone();
    println!("sphere: {} vertices, {} triangles", before.len(), session.mesh().triangle_count());

    // The host's camera and an 800 × 600 canvas.
    let camera = Camera { yaw: 0.0, pitch: 0.0, aspect: 800.0 / 600.0, ..Camera::new() };
    let view = View { camera: &camera, size: Vec2::new(800.0, 600.0), origin: Vec2::ZERO };
    let brush = Brush { kind: BrushKind::ClayBuildup, radius: 0.2, strength: 0.6, ..Brush::default() };
    let settings = StrokeSettings {
        invert: false,
        symmetry: true.into(),
        gpu_grab: false,
        assets: StampSettings::default(),
        spacing: SPACING,
        lazy_radius: None,
        drag_stamp: None,
        sculptris_detail: None,
    };

    // Pointer down, moves, up: what the host forwards from its input events.
    let mut hover = session.stroke_begin(&view, Vec2::new(300.0, 280.0), brush, brush, settings).hover;
    for k in 1..=30 {
        hover = session.stroke_move(&view, Vec2::new(300.0 + k as f32 * 3.0, 280.0), brush).hover.or(hover);
    }
    session.stroke_end();

    let moved = session.mesh().positions.iter().zip(&before).filter(|(a, b)| a.distance(**b) > 1e-6).count();
    let mirrored = session.mesh().positions.iter().zip(&before).filter(|(a, b)| a.x > 0.2 && a.distance(**b) > 1e-6).count();
    let raised = session.mesh().positions.iter().zip(&before).map(|(a, b)| a.length() - b.length()).fold(0.0f32, f32::max);
    println!("stroke: {moved} vertices moved ({mirrored} on the mirrored side), up to {raised:.4} outward, last hover {:?}", hover.map(|h| (h * 100.0).round() / 100.0));
    println!("history: {:?}", session.history.names().0);
    assert!(moved > 0 && mirrored > 0 && raised > 0.0 && hover.is_some_and(|h: Vec3| h.z > 0.0));

    session.history.undo(&mut session.doc);
    assert_eq!(session.mesh().positions, before);
    println!("undo: back to the sphere");
}
