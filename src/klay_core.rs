//! Klay's sculpting engine, shared by the Klay app and Inca's Sculpt mode.
//!
//! Everything here runs without a window, GPU or UI: the sculpt mesh and its multires stack,
//! every brush, masking, polygroups, layers, polypaint, the remeshers (ZRemesher, DynaMesh,
//! Sculptris Pro, Decimate), ZModeler, ZSpheres, curves, booleans, UVs, bakes, the `.klay`
//! project format and model import/export. The files live in Klay's `src/`; the app's
//! `main.rs` re-exports these modules so its own code keeps using `crate::mesh` and friends.

pub mod brush_asset;
pub mod asset_library;
pub mod alpha_library;
pub mod model_import;
pub mod paint;
pub mod camera;
pub mod mask;
pub mod matcap;
pub mod surface_tools;
pub mod symmetry;
pub mod detail_brush;
pub mod curve;
pub mod curve_tube;
pub mod cut;
pub mod deform;
pub mod dynamics;
pub mod fiber;
pub mod gizmo;
pub mod insert_mesh;
pub mod jobs;
pub mod sculptris;
pub mod session;
pub mod spotlight;
pub mod reference;
pub mod fx;
pub mod boolean;
pub mod bpr;
pub mod zremesh;
pub mod crease;
pub mod reconstruct;
pub mod project_all;
pub mod quad_subdiv;
pub mod bake;
pub mod decimate;
pub mod dynamic;
pub mod uv;
pub mod zmodeler;
pub mod layers;
pub mod obj;
pub mod gltf;
pub mod panel;
pub mod pressure;
pub mod print;
pub mod stl;
pub mod subtool_ops;
pub mod repair;
pub mod mesh;
/// The sculpt mesh renderer on a host's wgpu device (feature `render`).
#[cfg(feature = "render")]
pub mod mesh_render;
pub mod multires;
pub mod polygroup;
pub mod polygons;
pub mod primitive;
pub mod project;
pub mod sculpt;
pub mod selection_set;
pub mod subtool;
pub mod transform;
pub mod wedge;
pub mod zsphere;

/// `1234567` → `"1 234 567"`: counts in status lines and reports.
pub fn fmt_count(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(' ');
        }
        out.push(c);
    }
    out
}
