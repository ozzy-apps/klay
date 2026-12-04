//! Document › Inca: the two-way bridge with the Inca 3D studio (like GoZ). Inca sends
//! meshes to sculpt; they come back with Send to Inca (as new objects) or Update in Inca
//! (into the linked ones), at the base level or the shown level.
//!
//! The wire format and sockets are the shared `inca-klay-bridge` crate, vendored in
//! `crates/klay-bridge` (Inca has the same copy). Klay listens on `klay.sock` in the
//! private bridge folder in normal runs; automated runs (self-tests, snapshots) do not take
//! the user's socket.
//!
//! Receiving: an Inca object Klay has no link for becomes a new subtool (its polygons
//! triangulated with quad pairs and the original polygons kept, its corner UVs, groups as
//! polygroups), placed by Inca's world matrix. One it has a link for updates its subtool:
//! when the base polygons are the same, only the base positions move and the subdivision
//! levels ride on them (Unfreeze's exact path); otherwise the subtool is rebuilt from the new
//! mesh. Either is one undo step (the stack before it). Links last for the session.
//!
//! Sending: the base level (its original polygons when it was imported, else quad pairs)
//! or the shown level (quad pairs, smoothed UVs when the levels carry them), in the space
//! Inca gave it: positions go back through the inverse of the matrix it came with.

use ::inca_klay_bridge as wire;
use glam::{Mat4, Vec2, Vec3};
use std::collections::{HashMap, VecDeque};
use std::sync::mpsc;
use wire::{
    BridgeObject, Endpoint, Package, Space,
    transport::{self, Incoming, PushMode, SendError, Server},
};

/// A subtool's link to an Inca object.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub id: String,
    /// Inca's id for the object ("object-42").
    pub inca: String,
    /// The matrix Inca placed it with: subtool positions are this times Inca's local ones.
    pub transform: Mat4,
    pub revision: u64,
}

/// Which level a send takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Base,
    Shown,
}

pub struct Request {
    pub ids: Vec<u64>,
    /// A level per id (the same for all from the interface).
    pub levels: Vec<Level>,
    /// Send to Inca (new links) or Update in Inca (existing ones).
    pub update: bool,
}

/// Geometry for a send, taken on the UI thread: ready, or a parked stack to unpack on the
/// worker.
enum Geometry {
    Ready(wire::Mesh, u32, u32, Option<String>),
    Parked(Box<crate::multires::Packed>, Level),
}

struct Source {
    id: u64,
    name: String,
    link: Link,
    geometry: Geometry,
}

struct Completed {
    result: Result<usize, String>,
    links: Vec<(u64, Link)>,
}

pub struct State {
    pub document_id: String,
    pub links: HashMap<u64, Link>,
    server: Option<Server>,
    pub server_error: Option<String>,
    /// Received and waiting for the subtools to be free.
    queue: VecDeque<Incoming>,
    pub pending: Option<Request>,
    running: Option<mpsc::Receiver<Completed>>,
    /// The last thing that happened, for the Inca section.
    pub note: String,
    /// `--inca-echo`: the scripted counterpart of Inca's round-trip test.
    pub echo: Option<Echo>,
    /// Packages applied this session.
    pub applied: usize,
}

impl Default for State {
    fn default() -> Self {
        State { document_id: wire::new_id(), links: HashMap::new(), server: None, server_error: None, queue: VecDeque::new(), pending: None, running: None, note: String::new(), echo: None, applied: 0 }
    }
}

impl State {
    /// Listen on Klay's socket in the bridge folder.
    pub fn start(&mut self) {
        match transport::directory().and_then(|d| Server::bind(&d, Endpoint::Klay, producer(), None)) {
            Ok(s) => {
                self.server = Some(s);
                self.server_error = None;
            }
            Err(e) => self.server_error = Some(e),
        }
    }

    pub fn listening(&self) -> bool {
        self.server.is_some()
    }

    pub fn busy(&self) -> bool {
        self.pending.is_some() || self.running.is_some()
    }

    /// A new or opened project: the subtools are other ones now.
    pub fn forget_links(&mut self) {
        self.links.clear();
        self.document_id = wire::new_id();
    }

    fn poll(&mut self) -> Option<Result<usize, String>> {
        let answer = self.running.as_ref()?.try_recv();
        match answer {
            Ok(done) => {
                self.running = None;
                if done.result.is_ok() {
                    self.links.extend(done.links);
                }
                Some(done.result)
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.running = None;
                Some(Err("the Inca transfer worker stopped".into()))
            }
            Err(mpsc::TryRecvError::Empty) => None,
        }
    }
}

pub fn producer() -> String {
    format!("Klay {}", env!("CARGO_PKG_VERSION"))
}

/// Straight sRGB from Klay's premultiplied polypaint (alpha 0: unpainted).
fn straight(c: [u8; 4]) -> [u8; 4] {
    let a = c[3] as u32;
    if a == 0 {
        return [0, 0, 0, 0];
    }
    let f = |v: u8| ((v as u32 * 255 + a / 2) / a).min(255) as u8;
    [f(c[0]), f(c[1]), f(c[2]), c[3]]
}

fn premultiplied(c: [u8; 4]) -> [u8; 4] {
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
/// `layout` still fits), else its quad pairs, else its triangles. Inca gets these, and an
/// update from Inca is matched against them.
pub fn polygons(mesh: &crate::mesh::SculptMesh, layout: Option<&crate::obj::Layout>) -> Vec<Face> {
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
fn topology(mesh: &crate::mesh::SculptMesh, faces: &[Face]) -> (Vec<u32>, Vec<u32>) {
    let sizes = faces.iter().map(|f| f.corners.len() as u32).collect();
    let idx = faces.iter().flat_map(|f| f.corners.iter().map(|&(t, k)| mesh.indices[3 * t as usize + k as usize])).collect();
    (sizes, idx)
}

/// A Klay mesh as polygons for Inca, positions through `to_inca`.
pub fn to_wire(mesh: &crate::mesh::SculptMesh, layout: Option<&crate::obj::Layout>, uvs: &[[Vec2; 3]], to_inca: Mat4) -> wire::Mesh {
    let faces = polygons(mesh, layout);
    let (face_sizes, indices) = topology(mesh, &faces);
    let with_uvs = !uvs.is_empty() && uvs.len() == mesh.triangle_count();
    wire::Mesh {
        positions: mesh.positions.iter().map(|&p| to_inca.transform_point3(p).to_array()).collect(),
        face_sizes,
        indices,
        uvs: with_uvs.then(|| faces.iter().flat_map(|f| f.corners.iter().map(|&(t, k)| uvs[t as usize][k as usize].to_array())).collect()),
        groups: (!mesh.groups.is_empty()).then(|| faces.iter().map(|f| mesh.group(f.tris[0]) as u32).collect()),
        colors: (!mesh.colors.is_empty() && mesh.colors.iter().any(|c| c[3] != 0)).then(|| mesh.colors.iter().map(|&c| straight(c)).collect()),
    }
}

/// Inca polygons as an import (triangles, quad pairs, original polygons and corner UVs),
/// positions through `to_klay`.
pub fn imported(mesh: &wire::Mesh, group_names: &[String], to_klay: Mat4) -> crate::obj::Imported {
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

/// The base of `old` with the incoming positions (and UVs, polygroups and colours when
/// they came) placed by `map` (incoming vertex → base vertex), carrying the subdivision
/// levels over (exactly: same triangles). `faces` are the base's polygons.
fn moved_stack(old: &crate::multires::Multires, faces: &[Face], mesh: &wire::Mesh, map: &[u32], to_klay: Mat4, settings: &crate::project_all::Settings) -> Result<crate::multires::Multires, String> {
    let mut base = old.base_mesh().clone();
    for (i, &to) in map.iter().enumerate() {
        if to != wire::UNUSED {
            base.positions[to as usize] = to_klay.transform_point3(Vec3::from(mesh.positions[i]));
        }
    }
    if let Some(groups) = &mesh.groups {
        let mut g = vec![0u16; base.triangle_count()];
        for (f, face) in faces.iter().enumerate() {
            for &t in &face.tris {
                g[t as usize] = groups[f].min(u16::MAX as u32) as u16;
            }
        }
        base.set_groups(g);
    }
    if let Some(colors) = &mesh.colors {
        let mut c = vec![[0u8; 4]; base.vertex_count()];
        for (i, &to) in map.iter().enumerate() {
            if to != wire::UNUSED {
                c[to as usize] = premultiplied(colors[i]);
            }
        }
        base.colors = c;
    }
    let uvs = match &mesh.uvs {
        Some(uv) => {
            // Each triangle corner takes the UV of the polygon corner at its vertex.
            let mut out = vec![[Vec2::ZERO; 3]; base.triangle_count()];
            let mut at = 0;
            for face in faces {
                let corner_uv: Vec<(u32, Vec2)> = face.corners.iter().enumerate().map(|(k, &(t, c))| (base.indices[3 * t as usize + c as usize], Vec2::from(uv[at + k]))).collect();
                at += face.corners.len();
                for &t in &face.tris {
                    for k in 0..3 {
                        let v = base.indices[3 * t as usize + k];
                        out[t as usize][k] = corner_uv.iter().find(|c| c.0 == v).map_or(Vec2::ZERO, |c| c.1);
                    }
                }
            }
            out
        }
        None => old.uvs().to_vec(),
    };
    let mut doc = crate::multires::Multires::new(base, old.budget);
    doc.swap_uvs(uvs);
    doc.obj_layout = old.obj_layout.clone();
    if old.top() == 0 {
        return Ok(doc);
    }
    doc.frozen = Some(Box::new(old.pack_copy()));
    let shown = old.active();
    doc.unfreeze(settings)?;
    doc.set_active(shown);
    Ok(doc)
}

/// The wire mesh of `doc` at `level`, with its subdivision level, level count and (above
/// the base) the base's topology hash.
fn level_mesh(doc: &crate::multires::Multires, level: Level, to_inca: Mat4) -> (wire::Mesh, u32, u32, Option<String>) {
    let levels = doc.top() as u32;
    let base_faces = || {
        let base = doc.base_mesh();
        let (s, i) = topology(base, &polygons(base, Some(&doc.obj_layout)));
        wire::topology_hash(base.vertex_count(), &s, &i)
    };
    match level {
        Level::Shown if doc.active() > 0 => {
            let uvs = doc.subdivided_uvs(doc.active()).unwrap_or_default();
            (to_wire(doc.mesh(), None, &uvs, to_inca), doc.active() as u32, levels, Some(base_faces()))
        }
        _ => (to_wire(doc.base_mesh(), Some(&doc.obj_layout), doc.uvs(), to_inca), 0, levels, None),
    }
}

fn package(document_id: String, sources: Vec<Source>) -> Result<Package, String> {
    let mut pkg = Package::new(Endpoint::Klay, producer(), document_id, Space::Y_UP_METERS);
    for s in sources {
        let (mesh, level, levels, base) = match s.geometry {
            Geometry::Ready(m, l, n, b) => (m, l, n, b),
            Geometry::Parked(p, level) => {
                let doc = p.try_unpack()?;
                level_mesh(&doc, level, s.link.transform.inverse())
            }
        };
        let mut b = BridgeObject::new(s.link.id.clone(), format!("subtool-{}", s.id), s.name);
        b.revision = s.link.revision;
        b.transform = s.link.transform.to_cols_array_2d();
        b.subdivision_level = level;
        b.subdivision_levels = levels;
        b.base_topology_hash = base;
        pkg.add(b, mesh)?;
    }
    Ok(pkg)
}

impl crate::App {
    /// The subtools the Inca section acts on: the active one, or every visible one.
    pub(crate) fn inca_ids(&self) -> Vec<u64> {
        self.session.subtools.iter().enumerate().filter(|(i, t)| *i == self.session.active_tool || (self.workspace.inca_visible && t.visible)).map(|(_, t)| t.id).collect()
    }

    /// Send to Inca (`update` false: as new objects) or Update in Inca.
    pub(crate) fn request_inca(&mut self, update: bool) {
        if self.inca.busy() {
            return;
        }
        let ids = self.inca_ids();
        if update && !ids.iter().all(|id| self.inca.links.contains_key(id)) {
            self.workspace.notify("Send these subtools to Inca first (or get them from Inca)");
            return;
        }
        let level = if self.workspace.inca_shown { Level::Shown } else { Level::Base };
        self.inca.pending = Some(Request { levels: vec![level; ids.len()], ids, update });
        self.status = "Send to Inca queued".into();
    }

    fn prepare_inca(&mut self, request: &Request) -> Result<Vec<Source>, String> {
        if request.ids.len() > wire::MAX_OBJECTS {
            return Err(format!("Inca takes at most {} subtools at once", wire::MAX_OBJECTS));
        }
        let mut out = Vec::new();
        for (&id, &level) in request.ids.iter().zip(&request.levels) {
            let (i, tool) = self.session.subtools.iter().enumerate().find(|(_, t)| t.id == id).ok_or("A subtool changed before it was sent")?;
            let mut link = match (request.update, self.inca.links.get(&id)) {
                (true, Some(l)) => l.clone(),
                (true, None) => return Err(format!("{} is not linked to Inca", tool.name)),
                (false, _) => Link { id: wire::new_id(), inca: String::new(), transform: Mat4::IDENTITY, revision: 0 },
            };
            // Send to Inca makes a new object where the subtool is, so a fresh link starts
            // at Klay's own placement.
            if !request.update {
                link.transform = self.inca.links.get(&id).map_or(Mat4::IDENTITY, |l| l.transform);
            }
            link.revision += 1;
            let inverse = link.transform.inverse();
            let geometry = if i == self.session.active_tool {
                let (m, l, n, b) = level_mesh(&self.session.doc, level, inverse);
                if m.positions.len() > wire::MAX_VERTICES {
                    return Err(format!("{}: choose a lower shown level (bridge limit {} vertices)", tool.name, wire::MAX_VERTICES));
                }
                Geometry::Ready(m, l, n, b)
            } else {
                let p = tool.parked.as_ref().ok_or("Missing parked subtool")?;
                let at = if level == Level::Shown { p.packed.active() } else { 0 };
                if p.packed.counts()[at] > wire::MAX_VERTICES {
                    return Err(format!("{}: choose a lower shown level", tool.name));
                }
                Geometry::Parked(Box::new(p.packed.clone()), level)
            };
            out.push(Source { id, name: tool.name.clone(), link, geometry });
        }
        if out.is_empty() {
            return Err("No subtool to send".into());
        }
        Ok(out)
    }

    /// Each frame: take what Inca sent, apply it when the subtools are free, and run sends.
    pub(crate) fn run_inca(&mut self) {
        if let Some(s) = &self.inca.server {
            self.inca.queue.extend(s.incoming.try_iter());
        }
        if let Some(result) = self.inca.poll() {
            self.status = match result {
                Ok(n) => format!("Sent {n} subtool{} to Inca", if n == 1 { "" } else { "s" }),
                Err(e) => format!("Send to Inca failed: {e}"),
            };
            self.inca.note = self.status.clone();
            self.workspace.notify(self.status.clone());
        }
        if self.busy() || self.geo.is_some() {
            return;
        }
        if let Some(incoming) = self.inca.queue.pop_front() {
            match incoming {
                Incoming::Package { package, mode, .. } => {
                    let msg = self.apply_inca(&package, mode);
                    self.inca.applied += 1;
                    self.status = msg.clone();
                    self.inca.note = msg.clone();
                    self.workspace.notify(msg);
                }
                Incoming::Pull { links, .. } => {
                    let ids: Vec<u64> = self.inca.links.iter().filter(|(_, l)| links.is_empty() || links.contains(&l.id)).map(|(&id, _)| id).filter(|id| self.session.subtools.iter().any(|t| t.id == *id)).collect();
                    if ids.is_empty() {
                        self.workspace.notify("Inca asked for subtools that are not linked in this session");
                    } else {
                        if let Some(e) = self.inca.echo.as_mut() {
                            e.pulled = true;
                        }
                        self.inca_echo_before_pull(&ids);
                        let level = if self.workspace.inca_shown { Level::Shown } else { Level::Base };
                        self.inca.pending = Some(Request { levels: vec![level; ids.len()], ids, update: true });
                    }
                }
            }
            return;
        }
        if self.inca.running.is_some() {
            return;
        }
        let Some(request) = self.inca.pending.take() else { return };
        let sources = match self.prepare_inca(&request) {
            Ok(s) => s,
            Err(e) => {
                self.status = format!("Send to Inca failed: {e}");
                self.inca.note = self.status.clone();
                self.workspace.notify(self.status.clone());
                return;
            }
        };
        let links = sources.iter().map(|s| (s.id, s.link.clone())).collect();
        let document_id = self.inca.document_id.clone();
        let mode = if request.update { PushMode::Update } else { PushMode::New };
        let (tx, rx) = mpsc::channel();
        self.inca.running = Some(rx);
        self.status = "Sending to Inca".into();
        std::thread::spawn(move || {
            let result = (|| {
                let pkg = package(document_id, sources)?;
                let dir = transport::directory()?;
                transport::push(&dir, Endpoint::Klay, Endpoint::Inca, &pkg, mode).map_err(|e| match e {
                    SendError::Unavailable(_) => "Inca is not running · open Inca and try again".to_string(),
                    e => e.to_string(),
                })
            })();
            let _ = tx.send(Completed { result, links });
        });
    }

    /// Apply a package from Inca: one undo step per subtool it changes. Returns a summary.
    pub(crate) fn apply_inca(&mut self, pkg: &Package, mode: PushMode) -> String {
        let to_klay = Mat4::from_cols_array_2d(&pkg.manifest.space.to(Space::Y_UP_METERS));
        let (mut added, mut moved, mut rebuilt, mut refused) = (Vec::new(), 0, 0, Vec::new());
        let budget = self.session.doc.budget;
        for (info, mesh) in pkg.objects() {
            let transform = to_klay * Mat4::from_cols_array_2d(&info.transform);
            let link_of = |l: &Link| Link { id: info.link_id.clone(), inca: info.source_id.clone(), transform, revision: l.revision.max(info.revision) };
            let target = (mode == PushMode::Update).then(|| self.inca.links.iter().find(|(_, l)| l.id == info.link_id).map(|(&id, l)| (id, l.clone()))).flatten().filter(|(id, _)| self.session.subtools.iter().any(|t| t.id == *id));
            let Some((id, old_link)) = target else {
                added.push((info.name.clone(), imported(mesh, &info.group_names, transform).into_doc(budget), link_of(&Link { id: String::new(), inca: String::new(), transform, revision: 0 })));
                continue;
            };
            let i = self.session.subtools.iter().position(|t| t.id == id).unwrap();
            if i != self.session.active_tool {
                self.select_subtool(i);
                if i != self.session.active_tool {
                    refused.push(format!("{} is busy", info.name));
                    continue;
                }
            }
            if !self.session.doc.layers.list.is_empty() || self.session.doc.frozen.is_some() || self.session.doc.zspheres.is_some() {
                refused.push(format!("{}: bake its layers and unfreeze it first", info.name));
                continue;
            }
            let base = self.session.doc.base_mesh();
            let faces = polygons(base, Some(&self.session.doc.obj_layout));
            let (sizes, idx) = topology(base, &faces);
            let map = wire::match_topology(base.vertex_count(), &sizes, &idx, mesh.positions.len(), &mesh.face_sizes, &mesh.indices);
            let top = self.session.doc.top();
            self.session.doc.sync_to(top);
            let next = match map {
                Some(map) => moved_stack(&self.session.doc, &faces, mesh, &map, transform, &self.workspace.project).map(|d| (d, true)),
                None => Ok((imported(mesh, &info.group_names, transform).into_doc(budget), false)),
            };
            match next {
                Ok((doc, exact)) => {
                    let old = std::mem::replace(&mut self.session.doc, doc);
                    self.replace_levels("Update from Inca", old.pack());
                    if exact {
                        moved += 1;
                    } else {
                        rebuilt += 1;
                        if top > 0 {
                            self.workspace.notify(format!("{}: new polygons from Inca, rebuilt without its subdivision levels · undo brings them back", info.name));
                        }
                    }
                    self.inca.links.insert(id, link_of(&old_link));
                }
                Err(e) => refused.push(format!("{}: {e}", info.name)),
            }
        }
        if !added.is_empty() {
            let n = added.len();
            let (name, doc, link) = added.pop().unwrap();
            self.park_active();
            for (name, doc, link) in added {
                let tool = self.parked_subtool(name, true, doc);
                self.inca.links.insert(tool.id, link);
                self.session.subtools.push(tool);
            }
            self.session.doc = doc;
            let id = self.new_tool_id();
            self.session.subtools.push(crate::subtool::SubTool { folder: String::new(), transpose_selected: false, sets: Vec::new(), guides: Default::default(), dynamic: None, boolean: Default::default(), id, name, visible: true, bounds: self.session.doc.bounds(), wedge: false, parked: None });
            self.inca.links.insert(id, link);
            self.session.active_tool = self.session.subtools.len() - 1;
            self.session.history = crate::sculpt::History::new(32);
            if let Some(gfx) = self.gfx.as_mut() {
                gfx.clear_levels();
            }
            self.show_active_level();
            self.frame_camera();
            let mut parts = vec![format!("{n} new subtool{}", if n == 1 { "" } else { "s" })];
            if moved > 0 {
                parts.push(format!("{moved} moved"));
            }
            if rebuilt > 0 {
                parts.push(format!("{rebuilt} rebuilt"));
            }
            return summary(parts, refused);
        }
        let mut parts = Vec::new();
        if moved > 0 {
            parts.push(format!("{moved} updated, levels kept"));
        }
        if rebuilt > 0 {
            parts.push(format!("{rebuilt} rebuilt from new polygons"));
        }
        summary(parts, refused)
    }

    /// The Inca section's state, each frame.
    pub(crate) fn inca_ui_state(&mut self) {
        self.workspace.inca_pending = self.inca.busy();
        let ids = self.inca_ids();
        self.workspace.inca_can_update = !ids.is_empty() && ids.iter().all(|id| self.inca.links.contains_key(id));
        self.workspace.inca_note = if let Some(e) = &self.inca.server_error {
            format!("Bridge off: {e}")
        } else if !self.inca.listening() {
            "Bridge off in this run".into()
        } else if !self.inca.note.is_empty() {
            self.inca.note.clone()
        } else {
            "Inca sends meshes here; send them back as new objects or into the linked ones".into()
        };
    }
}

fn summary(parts: Vec<String>, refused: Vec<String>) -> String {
    let mut s = format!("From Inca: {}", if parts.is_empty() { "nothing applied".into() } else { parts.join(", ") });
    if !refused.is_empty() {
        s += &format!(" · not applied: {}", refused.join("; "));
    }
    s
}

// ------------------------------------------------------------------ --inca-echo

/// `klay --inca-echo`: Klay's side of Inca's round-trip test (`inca --klay-e2e`). Without a
/// window it takes what Inca sends, makes cubes 10 % larger at the base level and divides
/// the rest once, sends both back (the base and the shown level), then answers Inca's Get
/// after raising every linked base by 0.05, and exits.
pub struct Echo {
    step: u8,
    pub pulled: bool,
}

impl crate::App {
    /// Scale (`by`) and raise (`up`) the base level of subtool `id` in Inca's local space,
    /// as one stroke.
    fn inca_echo_edit(&mut self, id: u64, by: f32, up: f32) {
        let Some(i) = self.session.subtools.iter().position(|t| t.id == id) else { return };
        self.select_subtool(i);
        let Some(link) = self.inca.links.get(&id).cloned() else { return };
        let shown = self.session.doc.active();
        self.session.doc.set_active(0);
        let (m, inv) = (link.transform, link.transform.inverse());
        let mesh = self.session.doc.mesh_mut();
        let all: Vec<u32> = (0..mesh.chunks.len() as u32).collect();
        let mut stroke = crate::sculpt::Stroke::begin(false, false, false);
        stroke.snapshot_now(mesh, &all);
        for p in mesh.positions.iter_mut() {
            *p = m.transform_point3(inv.transform_point3(*p) * by + Vec3::Y * up);
        }
        mesh.finish_edit(&all);
        self.commit_stroke_named(stroke, 0, "Inca echo");
        self.session.doc.set_active(shown);
        self.show_active_level();
    }

    fn inca_echo_before_pull(&mut self, ids: &[u64]) {
        if self.inca.echo.is_none() {
            return;
        }
        for &id in ids {
            self.inca_echo_edit(id, 1.0, 0.05);
        }
        self.workspace.inca_shown = false;
    }
}

/// Run `--inca-echo`; returns the exit code.
pub fn echo() -> i32 {
    let mut app = crate::App::with_primitive(crate::primitive::Settings::default(), false, crate::DEFAULT_BUDGET);
    app.automated = true;
    app.jobs_wait = true;
    app.workspace.persist = false;
    app.inca.echo = Some(Echo { step: 0, pulled: false });
    app.inca.start();
    if let Some(e) = &app.inca.server_error {
        eprintln!("klay --inca-echo: {e}");
        return 1;
    }
    println!("klay --inca-echo: listening");
    let start = std::time::Instant::now();
    let first = app.session.subtools.len();
    loop {
        app.run_inca();
        let step = app.inca.echo.as_ref().map_or(9, |e| e.step);
        match step {
            0 if app.inca.applied > 0 && !app.inca.busy() => {
                // What Inca sent are the subtools after the start-up sphere.
                let got: Vec<(u64, String)> = app.session.subtools[first..].iter().map(|t| (t.id, t.name.clone())).collect();
                println!("klay --inca-echo: received {}", got.iter().map(|g| g.1.as_str()).collect::<Vec<_>>().join(", "));
                let mut levels = Vec::new();
                for (id, name) in &got {
                    if name.to_lowercase().contains("cube") {
                        app.inca_echo_edit(*id, 1.1, 0.0);
                        levels.push(Level::Base);
                    } else {
                        let i = app.session.subtools.iter().position(|t| t.id == *id).unwrap();
                        app.select_subtool(i);
                        app.divide();
                        println!("klay --inca-echo: {name} divided to level {} ({} vertices)", app.session.doc.active(), app.mesh().vertex_count());
                        levels.push(Level::Shown);
                    }
                }
                app.inca.pending = Some(Request { ids: got.iter().map(|g| g.0).collect(), levels, update: true });
                app.inca.echo.as_mut().unwrap().step = 1;
            }
            1 if !app.inca.busy() => {
                println!("klay --inca-echo: {}", app.inca.note);
                app.inca.echo.as_mut().unwrap().step = 2;
            }
            2 if app.inca.echo.as_ref().is_some_and(|e| e.pulled) && !app.inca.busy() => {
                println!("klay --inca-echo: answered Get from Inca · {}", app.inca.note);
                return if app.inca.note.starts_with("Sent") { 0 } else { 1 };
            }
            _ => {}
        }
        if start.elapsed().as_secs() > 120 {
            eprintln!("klay --inca-echo: timed out at step {step} · {}", app.inca.note);
            return 1;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> crate::App {
        let mut app = crate::App::new(3, false, 32 << 20);
        app.automated = true;
        app
    }

    /// An Inca-style package: a cube of six quads with corner UVs, and a pentagon cap with
    /// triangles, placed by a translation.
    fn inca_package(link: &str, scale: f32) -> Package {
        let p: Vec<[f32; 3]> = [[-1., -1., -1.], [1., -1., -1.], [1., 1., -1.], [-1., 1., -1.], [-1., -1., 1.], [1., -1., 1.], [1., 1., 1.], [-1., 1., 1.]].iter().map(|v: &[f32; 3]| v.map(|c| c * 0.5 * scale)).collect();
        let faces = vec![vec![0, 3, 2, 1], vec![4, 5, 6, 7], vec![0, 1, 5, 4], vec![2, 3, 7, 6], vec![1, 2, 6, 5], vec![0, 4, 7, 3]];
        let mut m = wire::Mesh::from_faces(p, &faces);
        m.uvs = Some((0..24).map(|i| [i as f32 / 24.0, 0.25]).collect());
        let mut pkg = Package::new(Endpoint::Inca, "Inca test", "inca-doc", Space::Y_UP_METERS);
        let mut b = BridgeObject::new(link, "object-5", "Cube");
        b.transform = Mat4::from_translation(Vec3::new(3.0, 0.0, 0.0)).to_cols_array_2d();
        pkg.add(b, m).unwrap();
        let ring: Vec<[f32; 3]> = (0..5).map(|i| {
            let a = i as f32 * std::f32::consts::TAU / 5.0;
            [a.cos(), a.sin(), 0.0]
        }).chain([[0.0, 0.0, 1.0]]).collect();
        let mut cap = wire::Mesh::from_faces(ring, &[vec![4, 3, 2, 1, 0], vec![0, 1, 5], vec![1, 2, 5], vec![2, 3, 5], vec![3, 4, 5], vec![4, 0, 5]]);
        cap.groups = Some(vec![0, 1, 1, 1, 1, 1]);
        pkg.add(BridgeObject::new(format!("{link}-cap"), "object-6", "Cap"), cap).unwrap();
        pkg
    }

    #[test]
    fn inca_meshes_become_subtools_and_go_back_with_the_same_polygons() {
        let mut app = app();
        let n = app.session.subtools.len();
        let pkg = inca_package("link-1", 1.0);
        let msg = app.apply_inca(&pkg, PushMode::Update);
        assert_eq!(msg, "From Inca: 2 new subtools");
        assert_eq!(app.session.subtools.len(), n + 2);
        // The cap is active: one pentagon, five triangles, two polygroups.
        assert_eq!(app.session.subtools[app.session.active_tool].name, "Cap");
        assert_eq!(app.session.doc.base_mesh().triangle_count(), 3 + 5);
        assert_eq!(app.session.doc.base_mesh().group_count(), 2);
        // Both go back with exactly the polygons Inca sent, over Inca's vertex numbers once
        // renumbered: the topology matches.
        let ids: Vec<u64> = app.session.subtools[n..].iter().map(|t| t.id).collect();
        let sources = app.prepare_inca(&Request { ids: ids.clone(), levels: vec![Level::Base; 2], update: true }).unwrap();
        let back = package(app.inca.document_id.clone(), sources).unwrap();
        for ((o, m), (sent_o, sent)) in back.objects().zip(pkg.objects()) {
            assert_eq!(o.link_id, sent_o.link_id);
            assert_eq!(o.transform, sent_o.transform, "the matrix Inca placed it with");
            assert_eq!(m.face_sizes, sent.face_sizes, "{}: quads and the n-gon kept", o.name);
            let map = wire::match_topology(sent.positions.len(), &sent.face_sizes, &sent.indices, m.positions.len(), &m.face_sizes, &m.indices);
            let map = map.unwrap_or_else(|| panic!("{}: same polygons", o.name));
            for (i, &to) in map.iter().enumerate() {
                let (a, b) = (Vec3::from(m.positions[i]), Vec3::from(sent.positions[to as usize]));
                assert!(a.distance(b) < 1e-5, "{}: back in Inca's local space", o.name);
            }
            assert_eq!(m.uvs.is_some(), sent.uvs.is_some());
        }
        // Placed in Klay by Inca's matrix.
        let cube = &app.session.subtools[n];
        assert!((cube.bounds.center().x - 3.0).abs() < 1e-4, "{:?}", cube.bounds);
    }

    #[test]
    fn same_polygons_keep_the_subdivision_levels_and_new_ones_rebuild() {
        let mut app = app();
        app.apply_inca(&inca_package("link-2", 1.0), PushMode::Update);
        // Sculpt the cube at level 2.
        let cube = app.session.subtools.iter().position(|t| t.name == "Cube").unwrap();
        app.select_subtool(cube);
        app.divide();
        app.divide();
        assert_eq!(app.session.doc.top(), 2);
        let tops = app.session.doc.vertex_counts();
        let history = app.session.history.bytes();
        // Inca sends the cube again, twice as large: the stack stays, on the new cage.
        let msg = app.apply_inca(&inca_package("link-2", 2.0), PushMode::Update);
        assert_eq!(msg, "From Inca: 2 updated, levels kept");
        // The cap was updated last, so it is active: back to the cube.
        app.select_subtool(cube);
        assert!(app.session.history.bytes() > history, "one undo step on the cube");
        assert_eq!(app.session.doc.vertex_counts(), tops);
        assert_eq!(app.session.doc.active(), 2);
        let b = app.session.doc.base_mesh().bounds();
        assert!(((b.max.x - b.min.x) - 2.0).abs() < 1e-4, "{b:?}");
        assert_eq!(app.session.doc.uvs().len(), 12, "Inca's UVs on the base");
        // A cube with one face split is new topology: rebuilt, levels gone, undoable.
        let mut pkg = inca_package("link-2", 1.0);
        let m = &mut pkg.meshes[0];
        let mut faces = m.faces();
        let f = faces.remove(0);
        faces.push(vec![f[0], f[1], f[2]]);
        faces.push(vec![f[0], f[2], f[3]]);
        let mesh = wire::Mesh::from_faces(m.positions.clone(), &faces);
        let o = pkg.manifest.objects[0].clone();
        let mut one = Package::new(Endpoint::Inca, "Inca test", "inca-doc", Space::Y_UP_METERS);
        one.add(o, mesh).unwrap();
        let msg = app.apply_inca(&one, PushMode::Update);
        assert!(msg.contains("1 rebuilt"), "{msg}");
        assert_eq!(app.session.doc.top(), 0);
        assert_eq!(app.session.doc.base_mesh().triangle_count(), 12);
        app.session.history.undo(&mut app.session.doc);
        assert_eq!(app.session.doc.top(), 2, "undo brings the levels back");
    }

    #[test]
    fn send_to_inca_makes_new_links_and_the_shown_level_names_its_cage() {
        let mut app = app();
        let id = app.session.subtools[app.session.active_tool].id;
        app.divide();
        let sources = app.prepare_inca(&Request { ids: vec![id], levels: vec![Level::Shown], update: false }).unwrap();
        let pkg = package("doc".into(), sources).unwrap();
        let o = &pkg.manifest.objects[0];
        assert_eq!((o.subdivision_level, o.subdivision_levels), (1, 1));
        assert!(o.base_topology_hash.is_some());
        assert!(pkg.meshes[0].face_sizes.iter().all(|&s| s == 4), "the sphere's quads, divided");
        // Update needs a link.
        app.request_inca(true);
        assert!(app.inca.pending.is_none());
        // A new or opened project forgets them.
        app.inca.links.insert(id, Link { id: "x".into(), inca: String::new(), transform: Mat4::IDENTITY, revision: 1 });
        let doc = app.inca.document_id.clone();
        app.new_project();
        assert!(app.inca.links.is_empty() && app.inca.document_id != doc);
    }

    #[test]
    fn polypaint_converts_between_premultiplied_and_straight() {
        for c in [[200, 100, 50, 255], [100, 50, 25, 128], [0, 0, 0, 0]] {
            let back = premultiplied(straight(c));
            assert!(back.iter().zip(c).all(|(a, b)| (*a as i32 - b as i32).abs() <= 1), "{c:?} -> {back:?}");
        }
    }
}
