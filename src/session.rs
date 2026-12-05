//! A sculpting session without a window: the document being sculpted (every subtool, the
//! active one's level stack and its undo history), the brush, and the stroke in progress.
//!
//! Klay's app and Inca's Sculpt mode both drive one. The host owns the window, the camera,
//! the GPU and the UI; it hands the session pointer positions in canvas pixels with the
//! camera that turns them into rays, and draws what the session changed.

use crate::camera::Camera;
use crate::polygons::{self, Polygons};
use crate::fmt_count;
use crate::mask::{self, MaskData, MaskOp, MaskStroke};
use crate::mesh::SculptMesh;
use crate::multires::Multires;
use crate::sculpt::{Brush, BrushKind, History, StampSettings, Stroke, UndoStep};
use crate::sculptris;
use crate::subtool::SubTool;
use crate::surface_tools::{self, Gesture, Screen};
use crate::symmetry::{Axis, MirrorPlane, Symmetry};
use crate::gizmo;
use crate::insert_mesh;
use crate::mesh::Extent;
use crate::primitive::Primitive;
use crate::transform::{self, ActionLine, Affine, AxisLock, Hit, Part, TransposeMode};
use glam::{Mat4, Vec2, Vec3};
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

/// Past this many vertices Sculptris Pro stops adding (sculpting goes on), so a long session
/// at the highest Detail cannot outgrow memory.
pub const SCULPTRIS_MAX_VERTICES: usize = 8_000_000;

/// The host's view: its camera as matrices and directions, and where its canvas is in
/// the pixels pointer positions come in (Klay: window pixels, with the canvas at
/// `origin`). Everything is in the space of the document's mesh: a host whose object has
/// its own placement passes [`View::in_object`].
#[derive(Clone, Copy, Debug)]
pub struct View {
    pub view_proj: Mat4,
    pub eye: Vec3,
    pub forward: Vec3,
    pub right: Vec3,
    pub up: Vec3,
    /// Canvas size in pixels.
    pub size: Vec2,
    /// Canvas top-left corner in pointer pixels.
    pub origin: Vec2,
}

impl View {
    /// Klay's orbit camera over a canvas of `size` at `origin`.
    pub fn from_camera(camera: &Camera, size: Vec2, origin: Vec2) -> Self {
        View { view_proj: camera.view_proj(), eye: camera.eye(), forward: camera.forward(), right: camera.right(), up: camera.up(), size, origin }
    }

    /// The same view in the space of an object placed by `world` (object to world).
    pub fn in_object(&self, world: Mat4) -> Self {
        let inv = world.inverse();
        let dir = |v: Vec3| inv.transform_vector3(v).normalize_or(v);
        View {
            view_proj: self.view_proj * world,
            eye: inv.transform_point3(self.eye),
            forward: dir(self.forward),
            right: dir(self.right),
            up: dir(self.up),
            ..*self
        }
    }

    /// The camera ray through pointer point `p`.
    pub fn ray(&self, p: Vec2) -> (Vec3, Vec3) {
        let p = p - self.origin;
        let ndc_x = (p.x / self.size.x.max(1.0)) * 2.0 - 1.0;
        let ndc_y = 1.0 - (p.y / self.size.y.max(1.0)) * 2.0;
        let inv = self.view_proj.inverse();
        let near = inv.project_point3(Vec3::new(ndc_x, ndc_y, 0.0));
        let far = inv.project_point3(Vec3::new(ndc_x, ndc_y, 1.0));
        (near, (far - near).normalize())
    }

    /// The size of one canvas pixel at `point`, in the view's space.
    pub fn pixel_size_at(&self, point: Vec3) -> f32 {
        let ndc = self.view_proj.project_point3(point);
        let inv = self.view_proj.inverse();
        let a = inv.project_point3(ndc);
        let b = inv.project_point3(ndc + Vec3::new(0.0, 2.0 / self.size.y.max(1.0), 0.0));
        a.distance(b)
    }

    /// The same view for the Transpose and gizmo maths, in canvas pixels (pointer pixels
    /// minus `origin`).
    pub fn canvas(&self) -> transform::View {
        // An orthographic projection leaves w at 1: its last row is (0, 0, 0, 1).
        let ortho = self.view_proj.row(3).truncate().length_squared() < 1e-12;
        transform::View { view_proj: self.view_proj, eye: self.eye, forward: self.forward, size: self.size, ortho, near: 1e-4 }
    }

    /// The projection gesture tools use: canvas pixels (pointer pixels minus `origin`).
    pub fn screen(&self) -> Screen {
        Screen { matrix: self.view_proj, size: self.size }
    }
}

/// How a stroke behaves, read from the UI when it starts.
#[derive(Clone)]
pub struct StrokeSettings {
    /// ZSub (Alt, or the Zsub button).
    pub invert: bool,
    pub symmetry: Symmetry,
    /// Drag brushes hand their move to the GPU (the host has a renderer that does it).
    pub gpu_grab: bool,
    /// Alpha, texture and Spotlight.
    pub assets: StampSettings,
    /// Stroke › Spacing: least distance between dabs, as a share of the radius.
    pub spacing: f32,
    /// LazyMouse on, with this string length in pointer pixels.
    pub lazy_radius: Option<f32>,
    /// Stroke › DragRect (`Some(true)`) or DragDot (`Some(false)`) for the UI brush.
    pub drag_stamp: Option<bool>,
    /// Sculptris Pro on, at this Detail.
    pub sculptris_detail: Option<f32>,
}

/// Sculptris Pro rebuilt the active mesh during a stroke step. The GPU copy (made for
/// `generation`) is still right before vertex `verts` and triangle `tris`.
#[derive(Clone, Copy, Debug)]
pub struct Retessellated {
    pub verts: usize,
    pub tris: usize,
    pub generation: u64,
}

/// A change of topology that runs on a thread of its own (seconds on a dense mesh).
#[derive(Clone, Debug)]
pub enum TopologyOp {
    /// Remesh (ZBrush: DynaMesh): an even new surface from the voxels inside the model.
    Remesh(crate::wedge::Settings),
    /// ZRemesher: clean quads that follow the forms (and the subtool's guide curves).
    ZRemesher(crate::zremesh::Settings),
    /// Decimation: fewer triangles where the surface is flat, the silhouette kept.
    Decimate(crate::decimate::Settings),
}

impl TopologyOp {
    pub fn name(&self) -> &'static str {
        match self {
            TopologyOp::Remesh(_) => "Remesh",
            TopologyOp::ZRemesher(_) => "ZRemesher",
            TopologyOp::Decimate(_) => "Decimation",
        }
    }
}

/// What a topology job hands back: the new mesh, and a detail for the status line.
pub type TopologyDone = (SculptMesh, String);

/// The work of a topology job, to run on a thread ([`crate::jobs::Job::spawn`]).
pub type TopologyWork = Box<dyn FnOnce() -> crate::jobs::Done<TopologyDone> + Send>;

/// The ZRemesher guide curves of a subtool as polylines.
pub fn guide_lines(guides: &[crate::curve::Curve]) -> Vec<Vec<Vec3>> {
    guides.iter().flat_map(|g| g.pieces.iter().map(|p| g.points[p.clone()].to_vec())).collect()
}

/// Mesh › Layers operations.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LayerOp {
    New,
    Delete(usize),
    Bake(usize),
    BakeAll,
    /// Start or stop recording into the layer.
    Rec(usize),
    /// Show or hide the layer.
    Eye(usize),
    /// Intensity while the slider moves, and on release with the value it started from.
    Intensity(usize, f32),
    IntensityDone(usize, f32),
}

/// One undo or redo step that was taken.
#[derive(Clone, Copy, Debug)]
pub struct HistoryStepped {
    /// The step mapped every level by this (a Transform: Deformation, Transpose, gizmo):
    /// the host maps what follows the model (a placed gizmo) and its GPU copy.
    pub map: Option<Affine>,
    /// With `map`: the shown level had nothing waiting for upload before the step, so its
    /// GPU copy can be mapped in place rather than uploaded again.
    pub gpu_clean: bool,
}

/// A left drag in Move / Scale / Rotate mode (ZBrush Transpose, see `transform.rs`).
#[derive(Clone, Copy, Debug)]
pub enum TransposeDrag {
    /// Drawing a new action line from the point on the surface under the press.
    Draw { start: Vec3, lock: AxisLock },
    /// Moving the line, or one end of it (`ends`: start, end), without touching the model.
    Line {
        line: ActionLine,
        press: Vec2,
        ends: [bool; 2],
        lock: AxisLock,
    },
    /// Moving, scaling or rotating the active subtool about `anchor` (`squash`: Scale's
    /// middle circle, along the line). `map` is only shown (the host's vertex shader applies
    /// it to the shown level, see [`Session::preview_map`]) until the release applies it to
    /// every level as one undo step.
    Act {
        mode: TransposeMode,
        squash: bool,
        anchor: Vec3,
        press: Vec2,
        line: ActionLine,
        map: Affine,
        lock: AxisLock,
    },
    /// Dragging a Gizmo 3D handle; `place` is where the gizmo stood at the press. `alone`
    /// (Alt): the drag moves or turns the gizmo, not the model.
    Gizmo {
        handle: gizmo::Handle,
        place: gizmo::Place,
        press: Vec2,
        map: Affine,
        alone: bool,
        lock: AxisLock,
    },
}

impl TransposeDrag {
    /// The axis Shift locked the drag to, if any.
    pub fn lock(&self) -> Option<Axis> {
        match self {
            TransposeDrag::Draw { lock, .. } | TransposeDrag::Line { lock, .. } | TransposeDrag::Act { lock, .. } | TransposeDrag::Gizmo { lock, .. } => lock.0,
        }
    }
}

/// A map applied to the active subtool ([`Session::apply_transform`]).
#[derive(Clone, Copy, Debug)]
pub struct TransformApplied {
    /// CPU time, ms.
    pub ms: f32,
    /// Every level was mapped whole (nothing masked or hidden): the host maps its GPU copy
    /// of the shown level by the same map ([`TransformApplied::gpu_clean`]) or fixes up its
    /// normals' scale. Otherwise the moved chunks are simply dirty.
    pub whole: bool,
    /// With `whole`: the shown level had nothing waiting for upload before the map.
    pub gpu_clean: bool,
}

/// What the release of a Transpose or gizmo drag did ([`Session::transpose_end`]).
#[derive(Clone, Debug)]
pub struct Transposed {
    pub map: Affine,
    /// "Moved by 0.120", "Gizmo moved" and so on (the host adds the time).
    pub what: String,
    /// The map was applied to the active subtool (`None`: only the gizmo moved).
    pub applied: Option<TransformApplied>,
    /// A gizmo handle drag: a host with Transpose-selected parked subtools maps them too.
    pub gizmo: bool,
}

/// What a press with Gizmo 3D on did ([`Session::gizmo_begin`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GizmoPress {
    /// A handle is being dragged.
    Grabbed,
    /// Alt + click on the model put the gizmo there, turned to the surface.
    Placed,
}

/// An Insert Mesh drag (ZBrush: IMM primitives): a mesh goes in on the surface under the
/// press and the drag sizes it; the release keeps it and masks the rest.
#[derive(Clone, Debug)]
pub struct InsertDrag {
    /// The subtool as it was; everything after it is the inserted mesh.
    pub keep: Extent,
    pub at: Vec3,
    pub normal: Vec3,
    /// The press, in pointer pixels.
    pub press: Vec2,
    pub radius: f32,
    pub group: u16,
    /// The model's mean edge length, for the inserted mesh's density.
    pub edge: f32,
    pub shape: Primitive,
    pub symmetry: Symmetry,
    /// The mask before (for undo).
    pub mask: Vec<u8>,
}

/// What one stroke step did, for the host to draw.
#[derive(Default, Debug)]
pub struct StrokeStep {
    /// The surface point under the brush.
    pub hover: Option<Vec3>,
    /// Sculptris Pro changed the topology: the host's GPU copy needs rewriting.
    pub retessellated: Option<Retessellated>,
}

/// Undo steps kept per subtool.
pub const HISTORY_STEPS: usize = 32;

pub struct Session {
    /// The level stack of the active subtool; its active level is shown and sculpted.
    pub doc: Multires,
    /// Every subtool, the active one included (its stack is `doc`).
    pub subtools: Vec<SubTool>,
    pub active_tool: usize,
    /// The id the next new subtool gets.
    pub next_tool_id: u64,
    /// The active subtool's undo history (a parked subtool keeps its own).
    pub history: History,
    /// The brush as set in the UI.
    pub brush: Brush,
    /// Mesh › Morph Target per subtool id: the level it was stored at and its positions.
    pub morph_targets: HashMap<u64, (usize, Arc<Vec<Vec3>>)>,

    /// The stroke in progress.
    pub stroke: Option<Stroke>,
    /// The brush the stroke in progress was started with (Shift's Smooth, Paint and so on
    /// already applied).
    pub stroke_brush: Brush,
    /// A grab or stamp preview waiting for the next frame, at the input event's pressure.
    pub stroke_pending: Option<Brush>,
    /// Canvas point (pixels) the stroke has reached.
    pub stroke_from: Vec2,
    /// LazyMouse: the brush point trailing the pointer (canvas pixels).
    pub lazy_point: Option<Vec2>,
    /// DragRect (true) / DragDot (false) stroke in progress: the press point (canvas
    /// pixels) and the surface under it (point, normal).
    pub drag_stamp: Option<(bool, Vec2, Option<(Vec3, Vec3)>)>,

    /// Sculptris Pro during a stroke: the subtool as it was before (the stroke's undo step
    /// once the mesh changed).
    pub sculptris_before: Option<Box<sculptris::Before>>,
    /// Through the stroke: for each chunk the chunk it was at the start (`None`: rebuilt),
    /// and for each vertex its number at the start (`u32::MAX`: new).
    pub sculptris_track: (Vec<Option<u32>>, Vec<u32>),
    /// The vertex cap was reached this stroke (told once).
    pub sculptris_capped: bool,
    /// The stroke has retessellated the mesh.
    pub sculptris_changed: bool,
    /// Where the last retessellation pass was centred.
    pub sculptris_at: Vec<Vec3>,
    /// Sculptris Pro's Detail for the stroke in progress.
    pub sculptris_detail: f32,
    /// LazyMouse string length (pointer pixels) for the stroke in progress.
    pub lazy_radius: f32,
    /// The mask brush stroke in progress.
    pub mask_stroke: Option<MaskStroke>,
    /// Messages for the user (the host shows and drains them: [`Session::take_notices`]).
    pub notices: Vec<String>,

    /// Transpose's action line, kept between drags (the host draws it in Move / Scale /
    /// Rotate mode).
    pub action_line: Option<ActionLine>,
    /// The Transpose or gizmo drag in progress.
    pub transpose: Option<TransposeDrag>,
    /// Where Gizmo 3D was put, for the subtool of this id.
    pub gizmo_place: Option<(u64, gizmo::Place)>,
    /// The Insert Mesh drag in progress.
    pub insert: Option<InsertDrag>,
}

impl Session {
    /// A document of one subtool, `name`, made of `mesh`, with up to `budget` vertices over
    /// all its levels.
    pub fn new(mesh: SculptMesh, name: String, budget: usize) -> Self {
        Self::with_doc(Multires::new(mesh, budget), name)
    }

    /// A document of one subtool, `name`, made of polygons (a host's mesh): triangulated
    /// with quad pairs, the original polygons kept for [`Session::to_polygons`].
    pub fn from_polygons(mesh: &Polygons, name: String, budget: usize) -> Self {
        Self::with_doc(polygons::imported(mesh, &[], Mat4::IDENTITY).into_doc(budget), name)
    }

    /// The active level as polygons: at the base level the original polygons (while they
    /// still fit) with their UVs, above it quad pairs with smoothed UVs.
    pub fn to_polygons(&self) -> Polygons {
        let doc = &self.doc;
        if doc.active() > 0 {
            let uvs = doc.subdivided_uvs(doc.active()).unwrap_or_default();
            polygons::to_polygons(doc.mesh(), None, &uvs, Mat4::IDENTITY)
        } else {
            polygons::to_polygons(doc.base_mesh(), Some(&doc.obj_layout), doc.uvs(), Mat4::IDENTITY)
        }
    }

    /// A document of one subtool, `name`, with the level stack `doc`.
    pub fn with_doc(doc: Multires, name: String) -> Self {
        let tool = SubTool {
            id: 1,
            name,
            folder: String::new(),
            transpose_selected: false,
            sets: Vec::new(),
            visible: true,
            bounds: doc.bounds(),
            parked: None,
            wedge: false,
            boolean: Default::default(),
            guides: Default::default(),
            dynamic: None,
        };
        Self {
            doc,
            subtools: vec![tool],
            active_tool: 0,
            next_tool_id: 2,
            history: History::new(HISTORY_STEPS),
            brush: Brush::default(),
            morph_targets: HashMap::new(),
            stroke: None,
            stroke_brush: Brush::default(),
            stroke_pending: None,
            stroke_from: Vec2::ZERO,
            lazy_point: None,
            drag_stamp: None,
            sculptris_before: None,
            sculptris_track: (Vec::new(), Vec::new()),
            sculptris_capped: false,
            sculptris_changed: false,
            sculptris_at: Vec::new(),
            sculptris_detail: 0.0,
            lazy_radius: 0.0,
            mask_stroke: None,
            action_line: None,
            transpose: None,
            gizmo_place: None,
            insert: None,
            notices: Vec::new(),
        }
    }

    /// The active level of the active subtool.
    pub fn mesh(&self) -> &SculptMesh {
        self.doc.mesh()
    }

    /// Messages for the user since the last call.
    pub fn take_notices(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notices)
    }

    fn notify(&mut self, text: impl Into<String>) {
        self.notices.push(text.into());
    }

    /// The stored Morph Target of the active subtool, when it fits its active level.
    pub fn morph_target(&self) -> Option<Arc<Vec<Vec3>>> {
        let (level, t) = self.morph_targets.get(&self.subtools[self.active_tool].id)?;
        (*level == self.doc.active() && t.len() == self.doc.mesh().vertex_count()).then(|| t.clone())
    }

    /// Start a stroke with `brush` (the UI brush with Shift's Smooth or Paint already
    /// applied) at pointer point `at`, and make its first dabs with `first` (`brush` at the
    /// pen's pressure).
    pub fn stroke_begin(&mut self, view: &View, at: Vec2, brush: Brush, first: Brush, settings: StrokeSettings) -> StrokeStep {
        self.stroke_brush = brush;
        log::trace!("stroke {:?} invert={} symmetry={}", brush.kind, settings.invert, settings.symmetry.label());
        self.stroke = Some(
            Stroke::begin(settings.invert, settings.gpu_grab && brush.kind.gpu_drag(), settings.symmetry)
                .with_assets(settings.assets)
                .with_spacing(settings.spacing)
                .with_morph(self.morph_target()),
        );
        if brush.kind == BrushKind::Morph && self.morph_target().is_none() {
            self.notify("Morph brush: no Morph Target for this level · Mesh › Morph Target › StoreMT");
        }
        self.stroke_from = at;
        self.lazy_radius = settings.lazy_radius.unwrap_or(0.0);
        // LazyMouse trails sculpt and paint brushes; drag brushes follow the cursor.
        self.lazy_point = (settings.lazy_radius.is_some() && !brush.kind.is_drag()).then_some(at);
        // DragRect / DragDot (Stroke): one stamp, placed and sized (or slid) by the drag.
        self.drag_stamp = match settings.drag_stamp {
            Some(rect) if brush.kind == self.brush.kind => {
                let (o, d) = view.ray(at);
                let under = self.doc.mesh().raycast(o, d).map(|h| (h.point, h.normal));
                Some((rect, at, under))
            }
            _ => None,
        };
        if self.drag_stamp.is_some() {
            self.lazy_point = None;
        }
        self.begin_sculptris(settings.sculptris_detail);
        self.stroke_move(view, at, first)
    }

    /// Sculptris Pro, at the start of a stroke that can use it: keep the subtool for undo.
    fn begin_sculptris(&mut self, detail: Option<f32>) {
        self.sculptris_before = None;
        self.sculptris_changed = false;
        self.sculptris_at.clear();
        let kind = self.stroke_brush.kind;
        let Some(detail) = detail else { return };
        if !Stroke::retessellates(kind) || self.drag_stamp.is_some() || !self.stroke_brush.sculpt {
            return;
        }
        if self.doc.count() > 1 {
            self.notify("Sculptris Pro needs a subtool without subdivision levels · Del Lower first; this stroke sculpts as usual");
            return;
        }
        if !self.doc.layers.list.is_empty() {
            self.notify("Sculptris Pro: bake or delete the layers first · Mesh › Layers; this stroke sculpts as usual");
            return;
        }
        self.sculptris_detail = detail;
        self.sculptris_capped = false;
        self.sculptris_before = Some(Box::new(sculptris::Before::of(self.doc.mesh())));
        let mesh = self.doc.mesh();
        self.sculptris_track = ((0..mesh.chunks.len() as u32).map(Some).collect(), (0..mesh.vertex_count() as u32).collect());
    }

    /// Where the stroke goes next: the pointer at `to`, or with LazyMouse the brush point
    /// pulled along behind it on its string (it stays put while the pointer moves inside
    /// the string). The points from the last one reached to it, a few pixels apart, so a
    /// fast stroke leaves no gaps (Stroke › Spacing thins the dabs).
    fn stroke_path(&mut self, to: Vec2) -> Vec<Vec2> {
        let target = match self.lazy_point.as_mut() {
            Some(lazy) => {
                let d = to - *lazy;
                let r = self.lazy_radius;
                if d.length() > r {
                    *lazy += d * ((d.length() - r) / d.length());
                }
                *lazy
            }
            None => to,
        };
        let from = std::mem::replace(&mut self.stroke_from, target);
        let steps = ((target.distance(from) / 3.0).ceil() as usize).clamp(1, 96);
        (1..=steps).map(|k| from.lerp(target, k as f32 / steps as f32)).collect()
    }

    /// The pointer moved to `at` during a stroke: dab along the way with `brush` (the
    /// stroke's brush at the pen's pressure; a drag brush keeps what it picked up with).
    pub fn stroke_move(&mut self, view: &View, at: Vec2, brush: Brush) -> StrokeStep {
        let mut out = StrokeStep::default();
        let fwd = view.forward;
        let ray = view.ray(at);
        let Some(stroke) = self.stroke.as_mut() else {
            return out;
        };
        if let Some((rect, anchor, under)) = self.drag_stamp {
            let mut brush = brush;
            let (stamp, axis, ray) = if rect {
                // DragRect: centred on the press, as wide as the drag, turned along it.
                let Some((hit, normal)) = under else { return out };
                let drag = at - anchor;
                if drag.length() < 2.0 {
                    return out;
                }
                brush.radius = drag.length() * view.pixel_size_at(hit);
                let axis = (view.right * drag.x - view.up * drag.y).normalize_or(Vec3::Y);
                ((hit, normal), Some(axis), view.ray(anchor))
            } else {
                // DragDot: the stamp follows the pointer.
                let Some(h) = self.doc.mesh().raycast(ray.0, ray.1) else { return out };
                ((h.point, h.normal), None, ray)
            };
            self.stroke_brush.radius = brush.radius;
            out.hover = Some(stamp.0);
            if let Some(stroke) = self.stroke.as_mut() {
                stroke.restamp(self.doc.mesh_mut(), &brush, stamp.0, stamp.1, fwd, ray, axis);
            }
            return out;
        }
        if stroke.grabbing() {
            stroke.dab(self.doc.mesh_mut(), &self.stroke_brush, Vec3::ZERO, Vec3::Y, fwd, ray);
            return out;
        }
        let path = self.stroke_path(at);
        if self.sculptris_before.is_some() {
            out.retessellated = self.sculptris_pass(view, &path, brush.radius);
        }
        for p in path {
            let ray = view.ray(p);
            let Some(hit) = self.doc.mesh().raycast(ray.0, ray.1) else {
                continue;
            };
            out.hover = Some(hit.point);
            if let Some(stroke) = self.stroke.as_mut() {
                stroke.dab(self.doc.mesh_mut(), &brush, hit.point, hit.normal, fwd, ray);
            }
        }
        out
    }

    /// Sculptris Pro before the dabs at `path`: retessellate around where they land (and
    /// their symmetry images) when the brush has moved on from the last pass.
    fn sculptris_pass(&mut self, view: &View, path: &[Vec2], radius: f32) -> Option<Retessellated> {
        if self.doc.mesh().vertex_count() > SCULPTRIS_MAX_VERTICES {
            if !self.sculptris_capped {
                self.sculptris_capped = true;
                self.notify(format!("Sculptris Pro stops adding past {} vertices · lower Detail or ZRemesher first", fmt_count(SCULPTRIS_MAX_VERTICES)));
            }
            return None;
        }
        let hits: Vec<Vec3> = path
            .iter()
            .filter_map(|&p| {
                let (o, d) = view.ray(p);
                self.doc.mesh().raycast(o, d).map(|h| h.point)
            })
            .collect();
        let fresh = hits.iter().any(|h| self.sculptris_at.iter().all(|c| c.distance(*h) > radius * 0.3));
        if !fresh {
            return None;
        }
        let images = self.stroke.as_ref()?.symmetry_images();
        let centres: Vec<Vec3> = hits.iter().flat_map(|&h| images.of(h)).collect();
        let target = sculptris::target_edge(radius, self.sculptris_detail);
        self.sculptris_at = hits;
        let t = Instant::now();
        let (mesh, stats, origin, carried) = sculptris::retessellated_tracked(self.doc.mesh(), &centres, radius * 1.15, target, &self.sculptris_track.1)?;
        let chunks: Vec<Option<u32>> = origin.iter().map(|o| o.and_then(|c| self.sculptris_track.0[c as usize])).collect();
        self.sculptris_track = (chunks, carried);
        if let Some(s) = self.stroke.as_mut() {
            s.rebase();
        }
        // What the GPU copy must take again: vertices from the first chunk that changed,
        // triangles from the first that differs.
        let old = self.doc.mesh();
        let verts = old.chunks.iter().zip(&mesh.chunks).position(|(a, b)| a.vert_end != b.vert_end).map_or(old.vertex_count().min(mesh.vertex_count()), |c| old.chunks[c].vert_start as usize);
        let verts = (0..verts).into_par_iter().find_first(|&v| old.positions[v] != mesh.positions[v]).unwrap_or(verts);
        let shared = old.indices.len().min(mesh.indices.len());
        let tris = (0..shared).into_par_iter().find_first(|&i| old.indices[i] != mesh.indices[i]).unwrap_or(shared) / 3;
        let generation = self.doc.generation;
        let budget = self.doc.budget;
        let frozen = self.doc.frozen.take();
        self.doc = Multires::new(mesh, budget);
        self.doc.frozen = frozen;
        self.sculptris_changed = true;
        log::debug!("sculptris: {stats:?} in {:.1} ms", t.elapsed().as_secs_f32() * 1000.0);
        Some(Retessellated { verts, tris, generation })
    }

    /// End the stroke in progress: one undo step named after its brush. Returns a status
    /// line when Sculptris Pro changed the mesh.
    pub fn stroke_end(&mut self) -> Option<String> {
        let status = self.end_sculptris();
        if let Some(stroke) = self.stroke.take() {
            let level = self.doc.active();
            self.commit_stroke(stroke, level);
        }
        self.lazy_point = None;
        self.drag_stamp = None;
        status
    }

    /// Sculptris Pro at the end of a stroke that changed the mesh: one undo step that puts
    /// the whole subtool back. Returns its status line when it took the stroke.
    fn end_sculptris(&mut self) -> Option<String> {
        let before = self.sculptris_before.take()?;
        let changed = std::mem::take(&mut self.sculptris_changed);
        self.sculptris_at.clear();
        if !changed {
            return None;
        }
        if let Some(stroke) = self.stroke.take() {
            let _ = stroke.end(self.doc.mesh_mut());
        }
        let tris = (before.idx.len() / 3, self.doc.mesh().triangle_count());
        // Only the chunks the stroke rebuilt (and the vertices it moved elsewhere) are kept
        // for undo, and undo puts the layout back exactly.
        let t = Instant::now();
        let (origin, orig) = std::mem::take(&mut self.sculptris_track);
        let step = match sculptris::stroke_undo(&before, self.doc.mesh(), &origin, &orig) {
            Some(undo) => {
                log::info!(
                    "sculptris: undo keeps {:.1} MB (a full copy: {:.1} MB), {:.0} ms",
                    undo.bytes() as f32 / 1e6,
                    (before.pos.len() * 12 + before.idx.len() * 4) as f32 / 1e6,
                    t.elapsed().as_secs_f32() * 1000.0
                );
                UndoStep::Region(Box::new(undo))
            }
            // Should not happen; a whole copy is always right.
            None => {
                log::warn!("sculptris: the stroke's undo is kept as a whole copy");
                let mesh = SculptMesh::from_chunked(before.pos.clone(), before.idx.clone(), &before.ranges);
                let mut doc = Multires::new(mesh, self.doc.budget);
                {
                    let m = doc.mesh_mut();
                    m.mask = before.mask.clone();
                    m.colors = before.colors.clone();
                    if !before.groups.is_empty() {
                        m.set_groups(before.groups.clone());
                    }
                    if !before.hidden.is_empty() {
                        m.set_hidden(before.hidden.clone());
                    }
                }
                UndoStep::Replace(Box::new(doc.pack()))
            }
        };
        self.history.push(step);
        self.history.name_last(self.stroke_brush.kind.name());
        self.morph_targets.remove(&self.subtools[self.active_tool].id);
        self.subtools[self.active_tool].bounds = self.doc.bounds();
        Some(format!("Sculptris Pro: {} → {} triangles", fmt_count(tris.0), fmt_count(tris.1)))
    }

    /// One undo step for a finished stroke at `level`: its positions and its paint, named
    /// after the brush in Edit › History.
    pub fn commit_stroke(&mut self, stroke: Stroke, level: usize) {
        let name = self.stroke_brush.kind.name();
        self.commit_stroke_named(stroke, level, name);
    }

    /// [`commit_stroke`](Self::commit_stroke) under `name` in Edit › History.
    pub fn commit_stroke_named(&mut self, mut stroke: Stroke, level: usize, name: &str) {
        let paint = stroke.take_paint();
        let mut steps = Vec::new();
        if let Some(snapshot) = stroke.end(self.doc.mesh_mut()) {
            let chunks = self.doc.finish_stroke(level, snapshot);
            steps.push(UndoStep::Stroke { level, chunks });
        }
        if !paint.is_empty() {
            steps.push(UndoStep::Paint(self.doc.finish_paint(level, paint)));
        }
        match steps.len() {
            0 => return,
            1 => self.history.push(steps.pop().unwrap()),
            _ => self.history.push(UndoStep::Steps(steps.into_iter().rev().collect())),
        }
        self.history.name_last(name);
    }

    /// Mask › Mask All, Invert, Clear, Blur, Sharpen, Grow, Shrink and the rest, as one
    /// undo step. Invert and Mask All act on what is shown: vertices of hidden polygons
    /// keep their mask. Returns false when the mask did not change (no undo step).
    pub fn mask_op(&mut self, op: MaskOp) -> bool {
        let level = self.doc.active();
        let mesh = self.doc.mesh_mut();
        let new = mask::apply(mesh, op);
        let new = if matches!(op, MaskOp::Invert | MaskOp::All) && !mesh.shown.is_empty() && !new.is_empty() {
            let (old, shown) = (&mesh.mask, &mesh.shown);
            new.par_iter()
                .enumerate()
                .map(|(v, &m)| if shown[v] != 0 { m } else { old.get(v).copied().unwrap_or(0) })
                .collect()
        } else {
            new
        };
        let unchanged = new == mesh.mask
            || (new.is_empty() && mesh.mask.iter().all(|&m| m == 0))
            || (mesh.mask.is_empty() && new.iter().all(|&m| m == 0));
        if unchanged {
            return false;
        }
        let old = mask::replace(mesh, new);
        self.history.push(UndoStep::Mask { level, data: MaskData::Whole(old) });
        true
    }

    /// Start a mask brush stroke with mask brush `kind` (`erase`: Alt, unmask).
    pub fn mask_begin(&mut self, erase: bool, symmetry: Symmetry, kind: BrushKind, assets: StampSettings) {
        self.mask_stroke = Some(MaskStroke::begin(erase, symmetry).with_brush(kind, assets));
    }

    /// One mask dab at surface point `hit` with normal `normal`.
    pub fn mask_dab_at(&mut self, brush: &Brush, hit: Vec3, normal: Vec3) {
        if let Some(stroke) = self.mask_stroke.as_mut() {
            stroke.dab_normal(self.doc.mesh_mut(), brush, hit, normal);
        }
    }

    /// One mask dab under pointer point `at`; the surface point, or `None` off the model.
    pub fn mask_move(&mut self, view: &View, at: Vec2, brush: &Brush) -> Option<Vec3> {
        let (o, d) = view.ray(at);
        let hit = self.doc.mesh().raycast(o, d)?;
        self.mask_dab_at(brush, hit.point, hit.normal);
        Some(hit.point)
    }

    /// End the mask stroke: one undo step when it changed the mask.
    pub fn mask_end(&mut self) -> bool {
        let Some(chunks) = self.mask_stroke.take().and_then(MaskStroke::end) else {
            return false;
        };
        self.history.push(UndoStep::Mask { level: self.doc.active(), data: MaskData::Chunks(chunks) });
        true
    }

    /// A finished cut that kept the topology (Clip brushes): one undo step named `name`.
    fn finish_shape_stroke(&mut self, before: Option<crate::multires::ChunkData>, name: &str) -> bool {
        let Some(before) = before else { return false };
        let level = self.doc.active();
        let chunks = self.doc.finish_stroke(level, before);
        self.history.push(UndoStep::Stroke { level, chunks });
        self.history.name_last(name);
        self.subtools[self.active_tool].bounds = self.doc.bounds();
        true
    }

    /// ClipLine: flatten what lies beyond the drawn line onto its plane. `side` keeps X
    /// symmetry: the mirror plane and the half (±1) the line was drawn on
    /// ([`Session::clip_side`]).
    pub fn clip_line(&mut self, screen: Screen, g: &Gesture, side: Option<(MirrorPlane, f32)>) -> bool {
        let before = surface_tools::clip_line(self.doc.mesh_mut(), screen, g, side);
        self.finish_shape_stroke(before, g.kind.name())
    }

    /// ClipRect / ClipCircle: push what lies outside the shape onto its border.
    pub fn clip_shape(&mut self, screen: Screen, g: &Gesture, symmetry: Symmetry) -> bool {
        let before = surface_tools::clip_shape(self.doc.mesh_mut(), screen, g, symmetry);
        self.finish_shape_stroke(before, g.kind.name())
    }

    /// MaskRect, MaskLasso and the other mask shapes: mask (or with `g.alternate` unmask)
    /// what the shape covers at `strength`, as one undo step.
    pub fn mask_shape(&mut self, screen: Screen, g: &Gesture, strength: f32, symmetry: Symmetry) -> bool {
        let Some(new) = surface_tools::mask_shape(self.doc.mesh(), screen, g, strength, symmetry) else {
            return false;
        };
        let level = self.doc.active();
        let old = mask::replace(self.doc.mesh_mut(), new);
        self.history.push(UndoStep::Mask { level, data: MaskData::Whole(old) });
        true
    }

    /// The half (+1 or -1 along X) a line gesture was drawn on, for X symmetry: the side of
    /// most of the surface under the line, or, with no surface under it or as much on each
    /// side, the side the camera is on.
    pub fn clip_side(&self, view: &View, g: &Gesture) -> (MirrorPlane, f32) {
        let mesh = self.doc.mesh();
        let plane = MirrorPlane { axis: Axis::X, at: self.doc.bounds().center().x };
        let sum: f32 = (0..=64)
            .into_par_iter()
            .filter_map(|k| {
                let (o, d) = view.ray(g.start.lerp(g.end, k as f32 / 64.0) + view.origin);
                mesh.raycast(o, d).map(|h| plane.distance(h.point).signum())
            })
            .sum();
        let side = if sum != 0.0 { sum } else { plane.distance(view.eye) };
        (plane, if side < 0.0 { -1.0 } else { 1.0 })
    }

    /// Every chunk of the shown level is on the GPU as it is (nothing waits for upload).
    pub fn gpu_clean(&self) -> bool {
        self.doc.mesh().chunks.iter().all(|c| !c.dirty_pos && !c.dirty_nrm)
    }

    /// Undo (`undo`) or redo one step of the active subtool's history, ZRemesher guides
    /// included. `None` when there is nothing to undo or redo. The host shows the active
    /// level again afterwards (a step can change the level or rebuild the stack).
    pub fn history_step(&mut self, undo: bool) -> Option<HistoryStepped> {
        let (can, map) = if undo {
            (self.history.can_undo(), self.history.next_undo_map())
        } else {
            (self.history.can_redo(), self.history.next_redo_map())
        };
        if !can {
            return None;
        }
        let gpu_clean = map.is_some() && self.gpu_clean();
        let guides = &mut self.subtools[self.active_tool].guides;
        self.history.step_with_guides(&mut self.doc, guides, undo);
        self.subtools[self.active_tool].bounds = self.doc.bounds();
        Some(HistoryStepped { map, gpu_clean })
    }

    /// Add a subdivision level above the top one and make it active (ZBrush: Ctrl + D),
    /// as one undo step. `smooth` / `smooth_uv`: Geometry › SMT / SUV. Returns how long it
    /// took (ms), or why it cannot.
    pub fn divide(&mut self, smooth: bool, smooth_uv: bool) -> Result<f32, String> {
        if !self.doc.layers.list.is_empty() {
            return Err("Bake or delete the layers before Divide · Mesh › Layers".into());
        }
        if !self.doc.can_divide() {
            return Err(format!(
                "Next level would have {} vertices, over the budget of {}",
                fmt_count(self.doc.next_vertex_count()),
                fmt_count(self.doc.budget)
            ));
        }
        if let Some(why) = self.doc.divide_blocker() {
            return Err(format!("Divide: the mesh {why}"));
        }
        let t = Instant::now();
        self.doc.divide_with(smooth, smooth_uv);
        self.history.push(UndoStep::Divide(None));
        Ok(t.elapsed().as_secs_f32() * 1000.0)
    }

    /// Make subdivision level `level` the active one (ZBrush: D up, Shift + D down).
    /// `Ok(None)` when it already is or there is no such level; otherwise how long it took
    /// (ms), or why it cannot.
    pub fn set_level(&mut self, level: usize) -> Result<Option<f32>, String> {
        if level == self.doc.active() || level > self.doc.top() {
            return Ok(None);
        }
        if self.doc.layers.rec.is_some() {
            return Err("A layer is recording · stop REC to change the level (layers live on the highest one)".into());
        }
        let t = Instant::now();
        self.doc.set_active(level);
        Ok(Some(t.elapsed().as_secs_f32() * 1000.0))
    }

    /// What a job started now runs on: the active subtool, its edit count and level. A
    /// result for another key is out of date.
    pub fn job_key(&self) -> (u64, u64, usize) {
        (self.subtools[self.active_tool].id, self.history.edits(), self.doc.active())
    }

    /// Whether the active subtool's topology may change (no subdivision levels, no layers),
    /// or why not.
    pub fn topology_allowed(&self, what: &str) -> Result<(), String> {
        if self.doc.count() > 1 {
            return Err(format!("{what} needs a subtool without subdivision levels · Geometry: Del Higher / Del Lower"));
        }
        if !self.doc.layers.list.is_empty() {
            return Err(format!("{what}: bake or delete the layers first · Mesh › Layers"));
        }
        Ok(())
    }

    /// The thread work of `op` on the active subtool (what it reads is copied out now), or
    /// why it cannot run.
    pub fn topology_work(&self, op: TopologyOp) -> Result<TopologyWork, String> {
        let mesh = self.doc.mesh().clone();
        match op {
            TopologyOp::Remesh(settings) => {
                if self.doc.count() > 1 {
                    return Err("Remesh needs a subtool without subdivision levels · Geometry: Del Higher / Del Lower".into());
                }
                if !crate::wedge::closed(&mesh) {
                    return Err("Remesh needs a closed surface (this one has a border)".into());
                }
                Ok(Box::new(move || {
                    // An internal inconsistency is reported, not allowed to take the model down.
                    let out = crate::wedge::remesh(&mesh, &settings).map_err(|e| format!("{e} (on this mesh)"))?;
                    drop(mesh);
                    let (grid, flips) = (out.stats.grid, out.stats.flips);
                    crate::jobs::check()?;
                    let mesh = SculptMesh::from_raw_painted(out.positions, out.indices, out.groups, out.colors);
                    Ok((mesh, format!(" · at {}, grid {}×{}×{}, {flips} corners turned", settings.resolution, grid[0], grid[1], grid[2])))
                }))
            }
            TopologyOp::ZRemesher(settings) => {
                self.topology_allowed("ZRemesher")?;
                let guides = guide_lines(&self.subtools[self.active_tool].guides);
                Ok(Box::new(move || {
                    let (out, stats) = crate::zremesh::zremesh(&mesh, &settings, &guides)?;
                    log::info!("ZRemesher: {stats:?}");
                    let mirror = settings.mirror.map_or(String::new(), |plane| format!(" · {} symmetry", plane.axis.name()));
                    let plan = if !settings.layout {
                        String::new()
                    } else if stats.planned {
                        " · planned layout".to_string()
                    } else {
                        format!(" · layout not planned ({})", stats.fallback.as_deref().unwrap_or("unknown"))
                    };
                    Ok((out, format!(" · {} quads{mirror}{plan}", fmt_count(stats.quads))))
                }))
            }
            TopologyOp::Decimate(settings) => {
                if !self.doc.layers.list.is_empty() {
                    return Err("Decimation: bake or delete the layers first · Mesh › Layers".into());
                }
                let raw = crate::decimate::Raw::of(&mesh);
                drop(mesh);
                Ok(Box::new(move || {
                    let d = crate::decimate::decimate_raw(&raw, &settings).ok_or("nothing to decimate at this percentage")?;
                    Ok((d.mesh, String::new()))
                }))
            }
        }
    }

    /// The active subtool's whole stack replaced by `mesh` (one level), as one undo step
    /// that keeps the old stack. The new stack has a new generation: the host uploads it
    /// afresh. Returns the status line.
    pub fn replace_topology(&mut self, what: &str, mesh: SculptMesh) -> String {
        let (before, after) = (self.doc.mesh().triangle_count(), mesh.triangle_count());
        let budget = self.doc.budget;
        let old = std::mem::replace(&mut self.doc, Multires::new(mesh, budget));
        // Frozen subdivision levels stay frozen through topology changes.
        self.doc.frozen = old.frozen.clone();
        self.history.push(UndoStep::Replace(Box::new(old.pack())));
        self.history.name_last(what);
        self.morph_targets.remove(&self.subtools[self.active_tool].id);
        self.subtools[self.active_tool].bounds = self.doc.bounds();
        format!("{what}: {} → {} triangles", fmt_count(before), fmt_count(after))
    }

    /// A topology job's result, put in when it is still for the model as it is (`key` from
    /// [`Session::job_key`] when it started). Returns the status line, or why it was dropped.
    pub fn finish_topology(&mut self, what: &str, key: (u64, u64, usize), done: TopologyDone, secs: f32) -> Result<String, String> {
        if key != self.job_key() {
            return Err(format!("{what} dropped: the subtool changed while it ran · run it again"));
        }
        let levels = self.doc.count() > 1;
        let (mesh, detail) = done;
        let status = self.replace_topology(what, mesh);
        if levels {
            self.notify(format!("{what} replaced the subdivision levels with its result · undo brings them back"));
        }
        Ok(format!("{status} in {secs:.1} s{detail}"))
    }

    /// A change of topology made at once (Close Holes, Del Hidden, Mirror And Weld, Panel
    /// Loops…): `f` gives the new mesh, or `None` when there is nothing to do. One undo step.
    pub fn topology_op(&mut self, what: &str, f: impl FnOnce(&SculptMesh) -> Option<SculptMesh>) -> Result<String, String> {
        self.topology_allowed(what)?;
        let mesh = f(self.doc.mesh()).ok_or_else(|| format!("{what}: nothing to do on this subtool"))?;
        Ok(self.replace_topology(what, mesh))
    }

    /// Delete the levels above (`higher`) or below the active one (ZBrush: Del Higher, Del
    /// Lower). Not undoable: the undo list, whose steps name levels, is cleared.
    pub fn delete_levels(&mut self, higher: bool) -> Result<String, String> {
        if higher && !self.doc.layers.list.is_empty() {
            return Err("Bake or delete the layers before Del Higher · Mesh › Layers".into());
        }
        let n = if higher { self.doc.delete_higher() } else { self.doc.delete_lower() };
        if n == 0 {
            return Err(if higher { "No levels above this one".into() } else { "No levels below this one".into() });
        }
        self.history.clear();
        self.subtools[self.active_tool].bounds = self.doc.bounds();
        Ok(format!(
            "{}: {n} level{} deleted, {} vertices at the base · undo history cleared",
            if higher { "Del Higher" } else { "Del Lower" },
            if n == 1 { "" } else { "s" },
            fmt_count(self.doc.vertex_counts()[0])
        ))
    }

    /// Mesh › Layers (ZBrush: Tool › Layers), on the highest subdivision level: each
    /// change is one undo step. `Ok(Some(i))` when the layers changed (`i`: the new layer
    /// for New, else the layer the op was on), `Ok(None)` for nothing to do or an intensity
    /// still moving, or why not.
    pub fn layer_op(&mut self, op: LayerOp) -> Result<Option<usize>, String> {
        if self.doc.active() != self.doc.top() {
            return Err("Layers work at the highest subdivision level · D or the level bar".into());
        }
        self.doc.freeze_layers();
        let mut target = self.doc.layers.clone();
        let count = target.list.len();
        let valid = |i: usize| i < count;
        // Removing layer `i` shifts the recording index.
        let without = |t: &mut crate::layers::Layers, i: usize| {
            t.list.remove(i);
            t.rec = match t.rec.take() {
                Some((r, _)) if r == i => None,
                Some((r, b)) if r > i => Some((r - 1, b)),
                other => other,
            };
        };
        let (reshape, name, at) = match op {
            LayerOp::New => {
                let n = self.doc.mesh().vertex_count();
                let number = (1..).find(|k| !target.list.iter().any(|l| l.name == format!("Layer {k}"))).unwrap();
                target.list.push(crate::layers::SculptLayer { name: format!("Layer {number}"), delta: vec![Vec3::ZERO; n], intensity: 1.0, visible: true, paint: Vec::new(), mask: Vec::new() });
                target.rec = Some((target.list.len() - 1, crate::layers::Recording::default()));
                (true, "New layer", target.list.len() - 1)
            }
            LayerOp::Delete(i) if valid(i) => {
                without(&mut target, i);
                (true, "Delete layer", i)
            }
            LayerOp::Bake(i) if valid(i) => {
                without(&mut target, i);
                (false, "Bake layer", i)
            }
            LayerOp::BakeAll if count > 0 => {
                target = crate::layers::Layers::default();
                (false, "Bake all layers", 0)
            }
            LayerOp::Rec(i) if valid(i) => {
                target.rec = if target.rec.as_ref().is_some_and(|(r, _)| *r == i) { None } else { Some((i, crate::layers::Recording::default())) };
                (true, "Record", i)
            }
            LayerOp::Eye(i) if valid(i) => {
                target.list[i].visible = !target.list[i].visible;
                (true, "Show / hide layer", i)
            }
            LayerOp::Intensity(i, v) if valid(i) => {
                self.doc.set_layer_intensity(i, v.clamp(-1.0, 2.0));
                return Ok(Some(i));
            }
            LayerOp::IntensityDone(i, start) if valid(i) => {
                if (self.doc.layers.list[i].intensity - start).abs() > 1e-6 {
                    self.history.push(UndoStep::LayerIntensity { index: i, intensity: start });
                }
                return Ok(None);
            }
            _ => return Ok(None),
        };
        let old = self.doc.swap_layers(target, reshape);
        self.history.push(UndoStep::Layers { state: Box::new(old), reshape });
        self.history.name_last(name);
        self.subtools[self.active_tool].bounds = self.doc.bounds();
        Ok(Some(at))
    }

    /// Color › FillObject: polypaint the whole active level with `color`, as one undo step.
    /// False when it already was that colour.
    pub fn fill_color(&mut self, color: [u8; 3]) -> bool {
        let level = self.doc.active();
        let before = crate::paint::fill(self.doc.mesh_mut(), color);
        if before.is_empty() {
            return false;
        }
        let step = self.doc.finish_paint(level, before);
        self.history.push(UndoStep::Paint(step));
        self.history.name_last("Fill Color");
        true
    }
}

/// Transpose (ZBrush: Move, Scale and Rotate with the action line) and Gizmo 3D. The host
/// hands canvas-pixel positions with its view ([`View::canvas`]) and draws the action line,
/// the gizmo and [`Session::preview_map`] on the shown level while a drag is on.
impl Session {
    /// Start a Transpose drag for a left press at `press` (canvas pixels) in `mode`: on the
    /// action line's circles or the line itself if the press is there, else a new line when
    /// the press is on the active subtool. `ppp`: pixels per point, for the circles' size.
    /// False when the press is on neither (the host navigates).
    pub fn transpose_begin(&mut self, view: &transform::View, mode: TransposeMode, press: Vec2, ppp: f32) -> bool {
        if let Some(line) = self.action_line
            && let Some(hit) = transform::hit_test(view, &line, press, ppp)
        {
            let act = |anchor| TransposeDrag::Act {
                mode,
                squash: mode == TransposeMode::Scale && hit == Hit::Inner(Part::Middle),
                anchor,
                press,
                line,
                map: Affine::IDENTITY,
                lock: Default::default(),
            };
            let drag_line = |ends| TransposeDrag::Line { line, press, ends, lock: Default::default() };
            // ZBrush: the middle circle moves (Scale: squashes or stretches along the line),
            // the end circle scales or rotates about the start (the start circle about the
            // end); the rings and the line move the line itself.
            use TransposeMode::*;
            let drag = match (mode, hit) {
                (Move | Scale, Hit::Inner(Part::Middle)) => act(line.mid()),
                (Scale | Rotate, Hit::Inner(Part::End)) => act(line.start),
                (Scale | Rotate, Hit::Inner(Part::Start)) => act(line.end),
                (_, Hit::Inner(Part::Start) | Hit::Ring(Part::Start)) => drag_line([true, false]),
                (_, Hit::Inner(Part::End) | Hit::Ring(Part::End)) => drag_line([false, true]),
                _ => drag_line([true, true]),
            };
            log::debug!("transpose: {hit:?} in {} mode", mode.name());
            self.transpose = Some(drag);
            return true;
        }
        let (o, d) = view.ray(press);
        let Some(hit) = self.doc.mesh().raycast(o, d) else {
            return false;
        };
        self.transpose = Some(TransposeDrag::Draw { start: hit.point, lock: Default::default() });
        self.action_line = Some(ActionLine { start: hit.point, end: hit.point });
        true
    }

    /// A press with Gizmo 3D on (canvas pixels): start dragging the handle under it (with
    /// `alone`, Alt, the gizmo itself). Alt + click on the model puts the gizmo there,
    /// turned to the surface. `None` when it is on neither (the host navigates).
    pub fn gizmo_begin(&mut self, view: &transform::View, press: Vec2, alone: bool) -> Option<GizmoPress> {
        let place = self.gizmo_place();
        let Some(handle) = gizmo::hit(view, &place, press) else {
            if alone {
                let (o, d) = view.ray(press);
                if let Some(hit) = self.doc.mesh().raycast(o, d) {
                    let normal = if hit.normal.dot(d) > 0.0 { -hit.normal } else { hit.normal };
                    self.gizmo_place = Some((self.subtools[self.active_tool].id, gizmo::Place::on_surface(hit.point, normal)));
                    return Some(GizmoPress::Placed);
                }
            }
            return None;
        };
        self.transpose = Some(TransposeDrag::Gizmo { handle, place, press, map: Affine::IDENTITY, alone, lock: Default::default() });
        Some(GizmoPress::Grabbed)
    }

    /// Follow the pointer (canvas pixels) during a Transpose or gizmo drag; `shift` locks
    /// it to the axis nearest its direction on screen.
    pub fn transpose_move(&mut self, view: &transform::View, to: Vec2, shift: bool) {
        let Some(drag) = self.transpose.as_mut() else {
            return;
        };
        let world = Axis::ALL.map(Axis::unit);
        let constrained = |lock: &mut AxisLock, anchor, delta, axes, preferred| {
            if shift {
                Some(lock.constrain(view, anchor, delta, axes, preferred))
            } else {
                lock.0 = None;
                None
            }
        };
        match drag {
            TransposeDrag::Draw { start, lock } => {
                let end = constrained(lock, *start, to - view.project(*start), world, None)
                    .map_or_else(|| view.unproject_at(to, *start), |delta| *start + delta);
                self.action_line = Some(ActionLine { start: *start, end });
            }
            TransposeDrag::Line { line, press, ends, lock } => {
                let drag = to - *press;
                self.action_line = Some(match *ends {
                    [true, true] => {
                        let anchor = line.mid();
                        if let Some(delta) = constrained(lock, anchor, drag, world, None) {
                            line.mapped(&Affine::translation(delta))
                        } else {
                            let follow = |end| view.unproject_at(view.project(end) + drag, end);
                            ActionLine { start: follow(line.start), end: follow(line.end) }
                        }
                    }
                    [start, _] => {
                        let (anchor, end) = if start { (line.end, line.start) } else { (line.start, line.end) };
                        let end_px = view.project(end) + drag;
                        let moved = constrained(lock, anchor, end_px - view.project(anchor), world, None)
                            .map_or_else(|| view.unproject_at(end_px, end), |delta| anchor + delta);
                        if start { ActionLine { start: moved, ..*line } } else { ActionLine { end: moved, ..*line } }
                    }
                });
            }
            TransposeDrag::Gizmo { handle, place, press, map, alone, lock } => {
                let delta = if *handle == gizmo::Handle::Free {
                    constrained(lock, place.centre, to - *press, [0, 1, 2].map(|a| place.axis(a)), None)
                } else {
                    None
                };
                *map = delta.map_or_else(|| gizmo::drag_map(view, place, *handle, *press, to), Affine::translation);
                if *alone {
                    // The gizmo alone only moves and turns, about its own centre.
                    map.scale = 1.0;
                    map.stretch = 1.0;
                }
            }
            TransposeDrag::Act { mode, squash, anchor, press, line, map, lock } => {
                *map = match mode {
                    TransposeMode::Move => constrained(lock, *anchor, to - *press, world, line.aligned_axis())
                        .map_or_else(|| transform::move_map(view, *anchor, *press, to), Affine::translation),
                    TransposeMode::Scale if *squash => transform::stretch_map(line, *press, to),
                    TransposeMode::Scale => transform::scale_map(view, *anchor, *press, to),
                    TransposeMode::Rotate => transform::rotate_map(view, *anchor, *press, to),
                };
                self.action_line = Some(line.mapped(map));
            }
        }
    }

    /// Release of a Transpose or gizmo drag: a move / scale / rotate is applied to every
    /// level of the active subtool as one undo step. `None` when nothing changed.
    pub fn transpose_end(&mut self, view: &transform::View) -> Option<Transposed> {
        match self.transpose.take()? {
            TransposeDrag::Draw { .. } => {
                // A click without a drag leaves no line.
                if let Some(line) = self.action_line
                    && (view.project(line.end) - view.project(line.start)).length() < 2.0
                {
                    self.action_line = None;
                }
                None
            }
            TransposeDrag::Line { .. } => None,
            TransposeDrag::Gizmo { handle, place, map, alone, .. } => {
                if map.is_identity() {
                    return None;
                }
                let id = self.subtools[self.active_tool].id;
                if alone {
                    self.gizmo_place = Some((id, place.mapped(&map)));
                    return Some(Transposed { map, what: "Gizmo moved".into(), applied: None, gizmo: false });
                }
                // The gizmo stays on the model: carried along and turned with it.
                if self.gizmo_place.is_some() || map.rotation != glam::Quat::IDENTITY {
                    self.gizmo_place = Some((id, place.mapped(&map)));
                }
                let applied = self.apply_transform(map);
                self.history.name_last("Gizmo");
                let axis = |a: usize| ["X", "Y", "Z"][a.min(2)];
                let what = match handle {
                    gizmo::Handle::Move(a) => format!("Gizmo: moved along {}", axis(a)),
                    gizmo::Handle::Stretch(a) => format!("Gizmo: stretched along {} to {:.3}", axis(a), map.stretch),
                    gizmo::Handle::Rotate(a) => format!("Gizmo: turned {:.1}° about {}", map.rotation.to_axis_angle().1.to_degrees(), axis(a)),
                    gizmo::Handle::RotateView => format!("Gizmo: turned {:.1}° about the view", map.rotation.to_axis_angle().1.to_degrees()),
                    gizmo::Handle::Free => format!("Gizmo: moved by {:.3}", map.translate.length()),
                    gizmo::Handle::Scale => format!("Gizmo: scaled by {:.3}", map.scale),
                };
                Some(Transposed { map, what, applied: Some(applied), gizmo: true })
            }
            TransposeDrag::Act { mode, line, map, .. } => {
                if map.is_identity() {
                    return None;
                }
                let applied = self.apply_transform(map);
                self.history.name_last(&format!("Transpose {}", mode.name()));
                self.action_line = Some(line.mapped(&map));
                let what = match mode {
                    TransposeMode::Move => format!("Moved by {:.3}", map.translate.length()),
                    TransposeMode::Scale if map.stretch != 1.0 => format!("Squashed along the line to {:.3}", map.stretch),
                    TransposeMode::Scale => format!("Scaled by {:.3}", map.scale),
                    TransposeMode::Rotate => format!("Rotated by {:.1}°", map.rotation.to_axis_angle().1.to_degrees()),
                };
                Some(Transposed { map, what, applied: Some(applied), gizmo: false })
            }
        }
    }

    /// Map every level of the active subtool by `map` as one undo step. Masked vertices stay
    /// and partly masked ones move part of the way (ZBrush), and so do the vertices of
    /// hidden polygons: Transpose moves what is shown.
    pub fn apply_transform(&mut self, map: Affine) -> TransformApplied {
        let t = Instant::now();
        let mesh = self.doc.mesh();
        let hidden = !mesh.shown.is_empty();
        if hidden || mesh.mask.iter().any(|&m| m > 0) {
            let level = self.doc.active();
            let mask: Vec<u8> = if hidden {
                (0..mesh.vertex_count())
                    .into_par_iter()
                    .map(|v| if mesh.shown[v] == 0 { 255 } else { mesh.mask.get(v).copied().unwrap_or(0) })
                    .collect()
            } else {
                mesh.mask.clone()
            };
            self.doc.transform_masked(&map, level, &mask);
            self.history.push(UndoStep::MaskedTransform { map: map.inverse(), level, mask });
            self.subtools[self.active_tool].bounds = self.doc.bounds();
            return TransformApplied { ms: t.elapsed().as_secs_f32() * 1000.0, whole: false, gpu_clean: false };
        }
        let gpu_clean = self.gpu_clean();
        self.doc.transform(&map);
        let tool = &mut self.subtools[self.active_tool];
        tool.bounds = self.doc.bounds();
        // Guides ride along with the whole subtool.
        for g in &mut tool.guides {
            g.apply_affine(&map);
        }
        // History entries hold what undoes them: the inverse map.
        self.history.push(UndoStep::Transform(map.inverse()));
        TransformApplied { ms: t.elapsed().as_secs_f32() * 1000.0, whole: true, gpu_clean }
    }

    /// The map the host's vertex shader applies to the shown level: the Transpose or gizmo
    /// drag's while one is in progress (identity otherwise).
    pub fn preview_map(&self) -> Affine {
        match self.transpose {
            Some(TransposeDrag::Act { map, .. }) | Some(TransposeDrag::Gizmo { map, alone: false, .. }) => map,
            _ => Affine::IDENTITY,
        }
    }

    /// Where Gizmo 3D stands: where it was put for the active subtool, else its centre.
    pub fn gizmo_place(&self) -> gizmo::Place {
        match self.gizmo_place {
            Some((id, place)) if id == self.subtools[self.active_tool].id => place,
            _ => {
                let b = self.doc.bounds();
                gizmo::Place::at((b.min + b.max) * 0.5)
            }
        }
    }

    /// Gizmo 3D's buttons: to the centre of what is unmasked and shown (keeping its turn),
    /// or back to the subtool's centre, world-aligned. Returns what to tell the user.
    pub fn gizmo_pivot(&mut self, to_unmasked: bool) -> &'static str {
        if !to_unmasked {
            self.gizmo_place = None;
            return "Gizmo reset: subtool centre, world axes";
        }
        let mesh = self.doc.mesh();
        let free = |v: usize| mesh.mask.get(v).is_none_or(|&m| m < 128) && mesh.shown.get(v).is_none_or(|&s| s != 0);
        let (sum, n) = (0..mesh.vertex_count()).filter(|&v| free(v)).fold((Vec3::ZERO, 0usize), |(s, n), v| (s + mesh.positions[v], n + 1));
        if n == 0 {
            return "Everything is masked";
        }
        let place = gizmo::Place { centre: sum / n as f32, rotation: self.gizmo_place().rotation };
        self.gizmo_place = Some((self.subtools[self.active_tool].id, place));
        "Gizmo at the unmasked centre"
    }
}

/// Insert Mesh. While a drag places the mesh, the stack keeps its generation and only its
/// tail changes: the host writes it with `MeshRenderer::show_swapped_part` and the extent
/// these calls return. Undoing the insert swaps the part out and gives the stack a new
/// generation.
impl Session {
    /// A press at pointer point `p`: `shape` goes in on the surface there with `radius`,
    /// mirrored by `symmetry`. `Ok(None)` off the model; `Err` with levels (it adds
    /// geometry).
    pub fn insert_begin(&mut self, view: &View, p: Vec2, shape: Primitive, radius: f32, symmetry: Symmetry) -> Result<Option<Extent>, String> {
        if self.doc.count() > 1 {
            return Err("Insert Mesh adds geometry, which needs a subtool without subdivision levels · Del Lower first, or Append a subtool for it".into());
        }
        let (o, d) = view.ray(p);
        let Some(hit) = self.doc.mesh().raycast(o, d) else {
            return Ok(None);
        };
        let normal = if hit.normal.dot(d) > 0.0 { -hit.normal } else { hit.normal };
        let mesh = self.doc.mesh();
        self.insert = Some(InsertDrag {
            keep: mesh.extent(),
            at: hit.point,
            normal,
            press: p,
            radius,
            group: mesh.max_group().saturating_add(1),
            edge: insert_mesh::mean_edge(mesh),
            shape,
            symmetry,
            mask: mesh.mask.clone(),
        });
        Ok(self.place_insert())
    }

    /// The drag sizes the mesh: its radius reaches from the press point to the pointer (in
    /// the view plane through it). A click keeps the radius it started with. `Some` when
    /// the mesh was placed again.
    pub fn insert_move(&mut self, view: &View, p: Vec2) -> Option<Extent> {
        let d = self.insert.as_ref()?;
        if (p - d.press).length() < 4.0 {
            return None;
        }
        let radius = (view.canvas().unproject_at(p - view.origin, d.at) - d.at).length().max(d.edge);
        if (radius / d.radius - 1.0).abs() <= 0.01 {
            return None;
        }
        self.insert.as_mut().unwrap().radius = radius;
        self.place_insert()
    }

    /// Put the dragged mesh in again at its current size.
    fn place_insert(&mut self) -> Option<Extent> {
        let d = self.insert.as_ref()?;
        let segments = insert_mesh::segments_for(d.shape, d.radius, d.edge);
        let part = insert_mesh::inserted(d.shape, segments, d.at, d.normal, d.radius, d.symmetry, d.group);
        let keep = d.keep;
        self.doc.swap_part_in_place(keep, Some(&part));
        self.subtools[self.active_tool].bounds = self.doc.bounds();
        Some(keep)
    }

    /// Release: the inserted mesh stays and the rest of the subtool is masked (ZBrush), as
    /// one undo step. Returns what to tell the user.
    pub fn insert_end(&mut self) -> Option<String> {
        let d = self.insert.take()?;
        let n = self.doc.mesh().vertex_count();
        let mut mask = vec![255u8; d.keep.verts];
        mask.resize(n, 0);
        mask::replace(self.doc.mesh_mut(), mask);
        self.history.push(UndoStep::Steps(vec![
            UndoStep::Part { keep: d.keep, part: None },
            UndoStep::Mask { level: 0, data: MaskData::Whole(d.mask) },
        ]));
        self.history.name_last(&format!("Insert {}", d.shape.short()));
        Some(format!("Inserted {} (radius {:.3}): {} vertices as polygroup {}", d.shape.name(), d.radius, fmt_count(n - d.keep.verts), d.group))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitive::Primitive;

    fn sphere(segments: u32) -> Session {
        let (p, i) = Primitive::Sphere.build(segments, 1.0);
        Session::new(SculptMesh::from_raw(p, i), "Sphere 1".into(), 64_000_000)
    }

    fn camera() -> Camera {
        Camera { yaw: 0.0, pitch: 0.0, aspect: 1.0, ..Camera::new() }
    }

    fn settings() -> StrokeSettings {
        StrokeSettings {
            invert: false,
            symmetry: true.into(),
            gpu_grab: false,
            assets: StampSettings::default(),
            spacing: crate::sculpt::SPACING,
            lazy_radius: None,
            drag_stamp: None,
            sculptris_detail: None,
        }
    }

    /// A stroke across the front, in pointer pixels of a 400 × 400 canvas at (100, 50).
    fn drag(s: &mut Session, brush: Brush, settings: StrokeSettings) -> (Option<Vec3>, bool) {
        let camera = camera();
        let view = View::from_camera(&camera, Vec2::splat(400.0), Vec2::new(100.0, 50.0));
        let at = |x: f32| Vec2::new(100.0 + x, 50.0 + 190.0);
        let mut hover = s.stroke_begin(&view, at(170.0), brush, brush, settings).hover;
        let mut retessellated = false;
        for k in 1..=20 {
            let step = s.stroke_move(&view, at(170.0 + k as f32 * 3.0), brush);
            hover = step.hover.or(hover);
            retessellated |= step.retessellated.is_some();
        }
        s.stroke_end();
        (hover, retessellated)
    }

    #[test]
    fn a_stroke_sculpts_both_sides_and_undoes_in_one_step() {
        let mut s = sphere(64);
        let before = s.mesh().positions.clone();
        let brush = Brush { kind: BrushKind::ClayBuildup, radius: 0.15, strength: 0.6, ..Brush::default() };
        let (hover, _) = drag(&mut s, brush, settings());
        assert!(hover.is_some_and(|h| h.z > 0.5), "the brush is on the front: {hover:?}");
        let moved: Vec<_> = s.mesh().positions.iter().zip(&before).filter(|(a, b)| a.distance(**b) > 1e-6).map(|(a, _)| *a).collect();
        assert!(moved.iter().any(|p| p.x > 0.05) && moved.iter().any(|p| p.x < -0.05), "X symmetry sculpts both sides");
        assert!(s.stroke.is_none() && s.history.can_undo());
        assert_eq!(s.history.names().0.last().map(String::as_str), Some(BrushKind::ClayBuildup.name()));
        s.history.undo(&mut s.doc);
        assert_eq!(s.mesh().positions, before);
    }

    #[test]
    fn lazy_mouse_holds_the_brush_back_inside_its_string() {
        let mut s = sphere(64);
        let before = s.mesh().positions.clone();
        let brush = Brush { kind: BrushKind::Draw, radius: 0.1, strength: 0.6, ..Brush::default() };
        // A 100-pixel string: the 60-pixel drag never pulls the brush point along.
        let (_, _) = drag(&mut s, brush, StrokeSettings { lazy_radius: Some(100.0), ..settings() });
        let first = s.mesh().positions.iter().zip(&before).filter(|(a, b)| a.distance(**b) > 1e-6).count();
        s.history.undo(&mut s.doc);
        let (_, _) = drag(&mut s, brush, settings());
        let whole = s.mesh().positions.iter().zip(&before).filter(|(a, b)| a.distance(**b) > 1e-6).count();
        assert!(first > 0 && first < whole, "lazy {first} vs whole {whole}");
    }

    #[test]
    fn sculptris_pro_retessellates_and_undo_puts_the_mesh_back() {
        let mut s = sphere(24);
        let (positions, triangles) = (s.mesh().positions.clone(), s.mesh().triangle_count());
        let brush = Brush { kind: BrushKind::ClayBuildup, radius: 0.3, strength: 0.6, ..Brush::default() };
        let (_, retessellated) = drag(&mut s, brush, StrokeSettings { sculptris_detail: Some(1.0), ..settings() });
        assert!(retessellated, "the stroke retessellated");
        assert_ne!(s.mesh().triangle_count(), triangles, "the stroke changed the topology");
        assert!(s.history.can_undo());
        s.history.undo(&mut s.doc);
        assert_eq!(s.mesh().triangle_count(), triangles);
        assert_eq!(s.mesh().positions, positions);
    }

    #[test]
    fn sculptris_pro_waits_for_a_stack_without_levels() {
        let mut s = sphere(24);
        assert!(s.doc.divide());
        let triangles = s.mesh().triangle_count();
        let brush = Brush { kind: BrushKind::ClayBuildup, radius: 0.3, ..Brush::default() };
        let (_, retessellated) = drag(&mut s, brush, StrokeSettings { sculptris_detail: Some(1.0), ..settings() });
        assert!(!retessellated && s.mesh().triangle_count() == triangles);
        assert!(s.take_notices().iter().any(|n| n.starts_with("Sculptris Pro needs")));
    }

    fn masked(s: &Session) -> usize {
        s.mesh().mask.iter().filter(|&&m| m > 0).count()
    }

    #[test]
    fn mask_ops_are_undo_steps_and_clearing_nothing_is_not() {
        let mut s = sphere(32);
        assert!(s.mask_op(MaskOp::All));
        assert_eq!(masked(&s), s.mesh().vertex_count());
        assert!(s.mask_op(MaskOp::Clear));
        assert!(!s.mask_op(MaskOp::Clear), "clearing nothing is not an undo step");
        s.history.undo(&mut s.doc);
        assert_eq!(masked(&s), s.mesh().vertex_count());
    }

    #[test]
    fn a_mask_stroke_masks_under_the_pointer_and_undoes() {
        let mut s = sphere(48);
        let camera = camera();
        let view = View::from_camera(&camera, Vec2::splat(400.0), Vec2::ZERO);
        let brush = Brush { kind: BrushKind::MaskPen, radius: 0.15, strength: 1.0, ..Brush::default() };
        s.mask_begin(false, false.into(), BrushKind::MaskPen, StampSettings::default());
        for k in 0..10 {
            // Off the equator: a ray in the plane of an edge ring can slip between triangles.
            assert!(s.mask_move(&view, Vec2::new(170.0 + k as f32 * 6.0, 207.0), &brush).is_some(), "dab {k}");
        }
        assert!(s.mask_end());
        let n = masked(&s);
        assert!(n > 0 && n < s.mesh().vertex_count() / 4, "{n}");
        assert!(s.mesh().positions.iter().zip(&s.mesh().mask).all(|(p, &m)| m == 0 || p.z > 0.0), "only the front is masked");
        s.history.undo(&mut s.doc);
        assert_eq!(masked(&s), 0);
    }

    #[test]
    fn a_mask_rect_masks_what_it_covers() {
        let mut s = sphere(48);
        let camera = camera();
        let view = View::from_camera(&camera, Vec2::splat(400.0), Vec2::ZERO);
        let mut g = Gesture::new(BrushKind::MaskRect, Vec2::new(0.0, 0.0), false);
        g.update(Vec2::new(200.0, 400.0), false, false);
        assert!(s.mask_shape(view.screen(), &g, 1.0, Symmetry::default()));
        let left = s.mesh().positions.iter().zip(&s.mesh().mask).filter(|(p, m)| **m > 0 && p.x < 0.0).count();
        let right = s.mesh().positions.iter().zip(&s.mesh().mask).filter(|(p, m)| **m > 0 && p.x > 0.05).count();
        assert!(left > 0 && right == 0, "left {left}, right {right}");
    }

    #[test]
    fn undo_and_redo_step_through_strokes_and_levels() {
        let mut s = sphere(24);
        let base = s.mesh().positions.clone();
        assert!(s.divide(true, false).is_ok());
        assert_eq!(s.doc.active(), 1);
        let divided = s.mesh().positions.clone();
        let brush = Brush { kind: BrushKind::Inflate, radius: 0.3, strength: 0.6, ..Brush::default() };
        drag(&mut s, brush, settings());
        let sculpted = s.mesh().positions.clone();
        assert_ne!(sculpted, divided);
        assert!(s.set_level(0).unwrap().is_some());
        assert_eq!(s.doc.active(), 0);
        assert_eq!(s.set_level(0), Ok(None), "already there");
        assert!(s.set_level(1).unwrap().is_some());
        let back = s.mesh().positions.clone();
        let drift = back.iter().zip(&sculpted).map(|(a, b)| a.distance(*b)).fold(0.0f32, f32::max);
        assert!(drift < 1e-5, "down a level and back rebuilds level 1 from its details: {drift}");
        let sculpted = back;
        let stepped = s.history_step(true).expect("the stroke undoes");
        assert!(stepped.map.is_none());
        assert_eq!(s.mesh().positions, divided);
        s.history_step(false).expect("and redoes");
        // Redo replays the stroke onto the level: equal up to float rounding.
        let redone = s.mesh().positions.iter().zip(&sculpted).map(|(a, b)| a.distance(*b)).fold(0.0f32, f32::max);
        assert!(redone < 1e-6, "{redone}");
        s.history_step(true);
        s.history_step(true).expect("Divide undoes");
        assert_eq!((s.doc.count(), s.doc.active()), (1, 0));
        assert_eq!(s.mesh().positions, base);
        assert!(s.history_step(true).is_none(), "nothing left to undo");
    }

    #[test]
    fn divide_refuses_past_the_budget() {
        let (p, i) = Primitive::Sphere.build(24, 1.0);
        let mut s = Session::new(SculptMesh::from_raw(p, i), "Sphere 1".into(), 5_000);
        let err = s.divide(true, false).unwrap_err();
        assert!(err.starts_with("Next level would have"), "{err}");
        assert_eq!(s.doc.count(), 1);
    }

    #[test]
    fn a_host_mesh_goes_in_and_comes_back_with_its_polygons() {
        let p = Polygons {
            positions: vec![[0., 0., 0.], [1., 0., 0.], [1., 1., 0.], [0., 1., 0.], [2., 0., 0.], [2., 1., 0.]],
            face_sizes: vec![4, 4],
            indices: vec![0, 1, 2, 3, 1, 4, 5, 2],
            ..Default::default()
        };
        let s = Session::from_polygons(&p, "Plane".into(), 1_000_000);
        assert_eq!(s.mesh().triangle_count(), 4);
        let back = s.to_polygons();
        assert_eq!(back.face_sizes, p.face_sizes);
        let corner = |m: &Polygons, c: usize| m.positions[m.indices[c] as usize];
        assert!((0..p.indices.len()).all(|c| corner(&back, c) == corner(&p, c)));
    }

    #[test]
    fn a_view_in_an_objects_space_casts_the_same_ray() {
        let camera = camera();
        let view = View::from_camera(&camera, Vec2::splat(400.0), Vec2::ZERO);
        let world = Mat4::from_scale_rotation_translation(Vec3::splat(2.0), glam::Quat::from_rotation_y(0.7), Vec3::new(0.5, -0.2, 0.1));
        let local = view.in_object(world);
        let p = Vec2::new(230.0, 180.0);
        let (o, d) = view.ray(p);
        let (lo, ld) = local.ray(p);
        assert!(world.transform_point3(lo).distance(o) < 1e-3);
        assert!(world.transform_vector3(ld).normalize().distance(d) < 1e-4);
        // A pixel at the target is twice as small in an object scaled by 2.
        let at = Vec3::ZERO;
        let ratio = view.pixel_size_at(at) / local.pixel_size_at(world.inverse().transform_point3(at));
        assert!((ratio - 2.0).abs() < 1e-3, "{ratio}");
        // Same as the camera's own pixel size.
        assert!((view.pixel_size_at(at) - camera.pixel_size_at(at, 400.0)).abs() < 1e-5);
    }

    fn run(s: &mut Session, op: TopologyOp) -> Result<String, String> {
        let work = s.topology_work(op.clone())?;
        let job = crate::jobs::Job::spawn(op.name(), s.job_key(), work);
        let done = job.poll(true).unwrap()?;
        s.finish_topology(op.name(), job.key, done, job.secs())
    }

    #[test]
    fn remesh_zremesher_and_decimation_run_as_jobs_and_undo() {
        let mut s = sphere(48);
        let tris = s.mesh().triangle_count();
        let status = run(&mut s, TopologyOp::Remesh(crate::wedge::Settings { resolution: 48, ..Default::default() })).unwrap();
        assert!(status.starts_with("Remesh:"), "{status}");
        assert_ne!(s.mesh().triangle_count(), tris);
        run(&mut s, TopologyOp::ZRemesher(crate::zremesh::Settings { target_k: 0.5, ..Default::default() })).unwrap();
        assert!(s.mesh().quads.iter().any(|&q| q != crate::mesh::LONE), "ZRemesher made quads");
        let before = s.mesh().triangle_count();
        run(&mut s, TopologyOp::Decimate(crate::decimate::Settings { keep_percent: 30.0, ..Default::default() })).unwrap();
        assert!(s.mesh().triangle_count() < before);
        for _ in 0..3 {
            s.history_step(true).unwrap();
        }
        assert_eq!(s.mesh().triangle_count(), tris, "three undos bring the sphere back");
    }

    #[test]
    fn a_job_for_a_model_that_changed_is_dropped() {
        let mut s = sphere(32);
        let op = TopologyOp::Decimate(Default::default());
        let work = s.topology_work(op.clone()).unwrap();
        let job = crate::jobs::Job::spawn(op.name(), s.job_key(), work);
        assert!(s.mask_op(MaskOp::All), "an edit while it runs");
        let done = job.poll(true).unwrap().unwrap();
        assert!(s.finish_topology(op.name(), job.key, done, 0.0).unwrap_err().contains("dropped"));
    }

    #[test]
    fn topology_waits_for_a_stack_without_levels_and_del_lower_gives_one() {
        let mut s = sphere(24);
        assert!(s.divide(true, false).is_ok());
        assert!(s.topology_work(TopologyOp::Remesh(Default::default())).is_err());
        let msg = s.delete_levels(false).unwrap();
        assert!(msg.starts_with("Del Lower: 1 level deleted"), "{msg}");
        assert_eq!(s.doc.count(), 1);
        assert!(s.topology_work(TopologyOp::Remesh(Default::default())).is_ok());
    }

    #[test]
    fn a_recorded_layer_holds_the_stroke_and_its_intensity_scales_it() {
        let mut s = sphere(24);
        assert!(s.layer_op(LayerOp::New).unwrap().is_some());
        let before = s.mesh().positions.clone();
        let brush = Brush { kind: BrushKind::Inflate, radius: 0.4, strength: 0.8, ..Brush::default() };
        drag(&mut s, brush, settings());
        let moved = |s: &Session| s.mesh().positions.iter().zip(&before).map(|(a, b)| a.distance(*b)).fold(0.0f32, f32::max);
        let full = moved(&s);
        assert!(full > 1e-3);
        s.layer_op(LayerOp::Rec(0)).unwrap();
        s.layer_op(LayerOp::Intensity(0, 0.0)).unwrap();
        assert!(moved(&s) < full * 0.05, "intensity 0 takes the layer out: {}", moved(&s));
        s.layer_op(LayerOp::IntensityDone(0, 1.0)).unwrap();
        s.history_step(true).unwrap();
        assert!((moved(&s) - full).abs() < full * 0.05, "undo puts the intensity back");
        s.layer_op(LayerOp::BakeAll).unwrap();
        assert!(s.doc.layers.list.is_empty());
    }

    #[test]
    fn layers_wait_for_the_highest_level_and_fill_paints_everything() {
        let mut s = sphere(24);
        assert!(s.divide(true, false).is_ok());
        s.set_level(0).unwrap();
        assert!(s.layer_op(LayerOp::New).is_err());
        assert!(s.fill_color([200, 40, 40]));
        assert!(!s.fill_color([200, 40, 40]), "already that colour");
        assert!(s.mesh().colors.iter().all(|c| c[3] == 255 && c[0] > c[1]));
        s.history_step(true).unwrap();
        assert!(s.mesh().colors.iter().all(|c| c[3] == 0), "undo takes the paint off");
    }

    #[test]
    fn a_paint_stroke_colours_the_surface_without_moving_it() {
        let mut s = sphere(48);
        let before = s.mesh().positions.clone();
        let brush = Brush { kind: BrushKind::Paint, radius: 0.2, paint: true, sculpt: false, color: [30, 90, 220], rgb_intensity: 1.0, ..Brush::default() };
        drag(&mut s, brush, settings());
        assert_eq!(s.mesh().positions, before);
        assert!(s.mesh().colors.iter().any(|c| c[3] > 0 && c[2] > c[0]), "blue paint landed");
        s.history_step(true).unwrap();
        assert!(s.mesh().colors.iter().all(|c| c[3] == 0));
    }

    #[test]
    fn the_canvas_view_matches_the_orbit_cameras() {
        let camera = camera();
        let view = View::from_camera(&camera, Vec2::new(400.0, 300.0), Vec2::new(30.0, 20.0));
        let (a, b) = (view.canvas(), transform::View::new(&camera, Vec2::new(400.0, 300.0)));
        for p in [Vec3::ZERO, Vec3::new(0.3, -0.2, 0.5)] {
            assert!((a.project(p) - b.project(p)).length() < 1e-3);
            assert!((a.pixel_size_at(p) / b.pixel_size_at(p) - 1.0).abs() < 1e-3);
        }
        assert_eq!(a.ortho, camera.ortho);
    }

    #[test]
    fn transpose_draws_a_line_then_moves_the_subtool_as_one_undo_step() {
        let mut s = sphere(24);
        let camera = camera();
        let view = View::from_camera(&camera, Vec2::splat(400.0), Vec2::ZERO).canvas();
        let before = s.mesh().positions.clone();
        // Draw the action line across the front of the sphere.
        assert!(s.transpose_begin(&view, TransposeMode::Move, Vec2::new(200.0, 207.0), 1.0));
        s.transpose_move(&view, Vec2::new(260.0, 207.0), false);
        assert!(s.transpose_end(&view).is_none() && s.action_line.is_some() && !s.history.can_undo());
        // Its middle circle moves the subtool.
        let mid = view.project(s.action_line.unwrap().mid());
        assert!(s.transpose_begin(&view, TransposeMode::Move, mid, 1.0));
        s.transpose_move(&view, mid + Vec2::new(40.0, 0.0), false);
        let preview = s.preview_map();
        assert!(preview.translate.x > 0.0 && s.mesh().positions == before, "only shown while dragging");
        let done = s.transpose_end(&view).expect("moved");
        assert!(done.applied.is_some_and(|a| a.whole) && done.what.starts_with("Moved"));
        assert!(s.preview_map().is_identity());
        let moved = s.mesh().positions[0] - before[0];
        assert!((moved - preview.translate).length() < 1e-5, "{moved}");
        assert_eq!(s.history.names().0.last().map(String::as_str), Some("Transpose Move"));
        let stepped = s.history_step(true).expect("undo");
        assert!(stepped.map.is_some());
        assert!(s.mesh().positions.iter().zip(&before).all(|(a, b)| a.distance(*b) < 1e-5));
    }

    #[test]
    fn transpose_keeps_masked_vertices_where_they_are() {
        let mut s = sphere(24);
        let n = s.mesh().vertex_count();
        let mask: Vec<u8> = s.mesh().positions.iter().map(|p| if p.x < 0.0 { 255 } else { 0 }).collect();
        s.doc.mesh_mut().mask = mask.clone();
        let before = s.mesh().positions.clone();
        let applied = s.apply_transform(Affine::translation(Vec3::Y));
        assert!(!applied.whole);
        for v in 0..n {
            let d = s.mesh().positions[v] - before[v];
            if mask[v] == 255 {
                assert!(d.length() < 1e-6);
            } else {
                assert!((d - Vec3::Y).length() < 1e-5);
            }
        }
    }

    #[test]
    fn the_gizmo_turns_the_subtool_and_alt_moves_only_the_gizmo() {
        let mut s = sphere(24);
        let camera = camera();
        let view = View::from_camera(&camera, Vec2::splat(400.0), Vec2::ZERO).canvas();
        let place = s.gizmo_place();
        let c = view.project(place.centre);
        // The free circle with Alt: the gizmo alone.
        let free = c + Vec2::new(gizmo::FREE_RING, 0.0);
        assert_eq!(s.gizmo_begin(&view, free, true), Some(GizmoPress::Grabbed));
        s.transpose_move(&view, free + Vec2::new(30.0, 0.0), false);
        assert!(s.preview_map().is_identity(), "the model stays");
        let done = s.transpose_end(&view).unwrap();
        assert!(done.applied.is_none() && !s.history.can_undo());
        assert!(s.gizmo_place().centre.x > place.centre.x);
        // Without Alt the free circle moves the subtool too.
        let c = view.project(s.gizmo_place().centre);
        let free = c + Vec2::new(gizmo::FREE_RING, 0.0);
        let x0 = s.doc.bounds().center().x;
        assert_eq!(s.gizmo_begin(&view, free, false), Some(GizmoPress::Grabbed));
        s.transpose_move(&view, free + Vec2::new(30.0, 0.0), false);
        assert!(s.transpose_end(&view).unwrap().gizmo);
        assert!(s.doc.bounds().center().x > x0 + 1e-3);
        assert_eq!(s.gizmo_pivot(false), "Gizmo reset: subtool centre, world axes");
        assert!((s.gizmo_place().centre - s.doc.bounds().center()).length() < 1e-5);
    }

    #[test]
    fn insert_mesh_goes_in_on_the_surface_sized_by_the_drag_and_undoes() {
        let mut s = sphere(24);
        let camera = camera();
        let view = View::from_camera(&camera, Vec2::splat(400.0), Vec2::ZERO);
        let n = s.mesh().vertex_count();
        let keep = s.insert_begin(&view, Vec2::new(200.0, 207.0), Primitive::Sphere, 0.05, Symmetry::default()).unwrap().expect("on the model");
        assert_eq!(keep.verts, n);
        let small = s.mesh().vertex_count();
        assert!(small > n);
        assert!(s.insert_move(&view, Vec2::new(200.0, 207.0)).is_none(), "a click keeps the size");
        assert!(s.insert_move(&view, Vec2::new(260.0, 207.0)).is_some());
        let r = s.insert.as_ref().unwrap().radius;
        assert!(r > 0.1, "{r}");
        let said = s.insert_end().unwrap();
        assert!(said.starts_with("Inserted"), "{said}");
        let mesh = s.mesh();
        assert!(mesh.mask[..n].iter().all(|&m| m == 255) && mesh.mask[n..].iter().all(|&m| m == 0), "the rest is masked");
        assert_eq!(s.history.names().0.last().map(String::as_str), Some("Insert Sphere"));
        let generation = s.doc.generation;
        s.history_step(true).unwrap();
        assert_eq!(s.mesh().vertex_count(), n);
        assert_ne!(s.doc.generation, generation, "the host uploads afresh");
        // Not with levels.
        s.divide(true, false).unwrap();
        assert!(s.insert_begin(&view, Vec2::new(200.0, 207.0), Primitive::Cube, 0.05, Symmetry::default()).is_err());
    }
}
