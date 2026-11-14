//! The Inca ⇄ Klay bridge (GoZ style): a shared, CPU-only exchange contract with no
//! graphics, windowing or sculpting dependencies.
//!
//! A transfer is a package file (a zip holding `manifest.json` and raw little-endian
//! arrays per object) written into a private per-user directory and announced over the
//! receiver's Unix socket (see [`transport`]). Both apps run a server, so either side can
//! push meshes to the other or ask it to send its linked ones back (pull).
//!
//! Meshes keep their polygons: face sizes plus corner indices, so quads and n-gons survive
//! the trip. Optional per-corner UVs, per-face groups (Inca material slots, Klay
//! polygroups) and per-vertex colours ride along. Each object carries a link id shared by
//! both apps, the sender's own id, a revision, its transform, the subdivision level it was
//! taken at, and two SHA-256 hashes: of everything, and of its topology alone (vertex
//! count, face sizes and corners), which is what decides whether an update can move the
//! vertices of the linked mesh or has to replace it (see [`match_topology`]).
//!
//! Identical copies live in Inca (`crates/klay-bridge`) and Klay (`crates/klay-bridge`).
//! Change both together; bump [`PROTOCOL_MINOR`] for compatible additions (new optional
//! fields with serde defaults) and [`PROTOCOL_MAJOR`] for anything an older reader would
//! misread.

use serde::{Deserialize, Serialize};
use std::{io::Write, path::Path};

mod storage;
pub mod transport;

pub use transport::Endpoint;

pub const PROTOCOL_MAJOR: u32 = 1;
pub const PROTOCOL_MINOR: u32 = 0;
/// Package file extension.
pub const EXTENSION: &str = "incaklay";
pub const MAX_OBJECTS: usize = 256;
pub const MAX_VERTICES: usize = 8_000_000;
pub const MAX_FACES: usize = 8_000_000;
pub const MAX_CORNERS: usize = 32_000_000;
/// Corners of the largest polygon.
pub const MAX_FACE_SIZE: usize = 4096;
/// Coordinates beyond this are refused as broken data.
pub const MAX_COORDINATE: f32 = 1.0e7;

/// One mesh: shared vertices and polygons.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mesh {
    pub positions: Vec<[f32; 3]>,
    /// Corners of each polygon (at least 3), counter-clockwise seen from outside.
    pub face_sizes: Vec<u32>,
    /// Vertex of each corner, face after face.
    pub indices: Vec<u32>,
    /// Texture coordinates per corner, parallel to `indices`.
    pub uvs: Option<Vec<[f32; 2]>>,
    /// Group per face: an Inca material slot or a Klay polygroup.
    pub groups: Option<Vec<u32>>,
    /// Straight (not premultiplied) sRGB RGBA per vertex; alpha 0 means unpainted.
    pub colors: Option<Vec<[u8; 4]>>,
}

impl Mesh {
    /// A mesh from polygons given as vertex lists.
    pub fn from_faces(positions: Vec<[f32; 3]>, faces: &[Vec<u32>]) -> Mesh {
        Mesh {
            positions,
            face_sizes: faces.iter().map(|f| f.len() as u32).collect(),
            indices: faces.iter().flatten().copied().collect(),
            ..Default::default()
        }
    }

    pub fn face_count(&self) -> usize {
        self.face_sizes.len()
    }

    /// Where each face's corners start in `indices`, plus the end.
    pub fn face_offsets(&self) -> Vec<usize> {
        let mut out = Vec::with_capacity(self.face_sizes.len() + 1);
        let mut at = 0usize;
        out.push(0);
        for &s in &self.face_sizes {
            at += s as usize;
            out.push(at);
        }
        out
    }

    /// The polygons as vertex lists.
    pub fn faces(&self) -> Vec<Vec<u32>> {
        let mut at = 0usize;
        self.face_sizes
            .iter()
            .map(|&s| {
                let f = self.indices[at..at + s as usize].to_vec();
                at += s as usize;
                f
            })
            .collect()
    }

    /// Triangles a fan triangulation of every polygon gives.
    pub fn triangle_count(&self) -> usize {
        self.face_sizes.iter().map(|&s| s as usize - 2).sum()
    }

    pub fn validate(&self) -> Result<(), String> {
        let n = self.positions.len();
        if n == 0 || self.face_sizes.is_empty() {
            return Err("The mesh has no polygons".into());
        }
        if n > MAX_VERTICES || self.face_sizes.len() > MAX_FACES || self.indices.len() > MAX_CORNERS {
            return Err(format!(
                "The mesh is larger than the bridge limit ({} vertices, {} polygons); choose a lower subdivision level",
                MAX_VERTICES, MAX_FACES
            ));
        }
        if self.positions.iter().flatten().any(|v| !v.is_finite() || v.abs() > MAX_COORDINATE) {
            return Err("The mesh has invalid vertex coordinates".into());
        }
        let mut corners = 0usize;
        for &s in &self.face_sizes {
            if !(3..=MAX_FACE_SIZE as u32).contains(&s) {
                return Err(format!("A polygon has {s} corners (3 to {MAX_FACE_SIZE} allowed)"));
            }
            corners += s as usize;
        }
        if corners != self.indices.len() {
            return Err("Polygon sizes do not match the corner list".into());
        }
        if self.indices.iter().any(|&i| i as usize >= n) {
            return Err("A polygon corner names a vertex the mesh does not have".into());
        }
        let mut at = 0usize;
        for &s in &self.face_sizes {
            let f = &self.indices[at..at + s as usize];
            at += s as usize;
            // Small faces: compare pairs; large ones: sort a copy.
            let repeated = if f.len() <= 16 {
                (1..f.len()).any(|k| f[..k].contains(&f[k]))
            } else {
                let mut c = f.to_vec();
                c.sort_unstable();
                c.windows(2).any(|w| w[0] == w[1])
            };
            if repeated {
                return Err("A polygon uses the same vertex twice".into());
            }
        }
        if let Some(uvs) = &self.uvs {
            if uvs.len() != self.indices.len() {
                return Err("UVs do not match the polygon corners".into());
            }
            if uvs.iter().flatten().any(|v| !v.is_finite() || v.abs() > MAX_COORDINATE) {
                return Err("The mesh has invalid UVs".into());
            }
        }
        if self.groups.as_ref().is_some_and(|g| g.len() != self.face_sizes.len()) {
            return Err("Groups do not match the polygons".into());
        }
        if self.colors.as_ref().is_some_and(|c| c.len() != n) {
            return Err("Colours do not match the vertices".into());
        }
        Ok(())
    }

    /// SHA-256 of everything in the mesh.
    pub fn hash(&self) -> String {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        h.update(b"INCA-KLAY-MESH-v1\0");
        topology_into(&mut h, self.positions.len(), &self.face_sizes, &self.indices);
        feed(&mut h, self.positions.iter().flatten().map(|v| v.to_le_bytes()));
        match &self.uvs {
            Some(uv) => {
                h.update([1]);
                feed(&mut h, uv.iter().flatten().map(|v| v.to_le_bytes()));
            }
            None => h.update([0]),
        }
        match &self.groups {
            Some(g) => {
                h.update([1]);
                feed(&mut h, g.iter().map(|v| v.to_le_bytes()));
            }
            None => h.update([0]),
        }
        match &self.colors {
            Some(c) => {
                h.update([1]);
                feed(&mut h, c.iter().copied());
            }
            None => h.update([0]),
        }
        format!("{:x}", h.finalize())
    }

    /// SHA-256 of the topology alone (see [`topology_hash`]).
    pub fn topology_hash(&self) -> String {
        topology_hash(self.positions.len(), &self.face_sizes, &self.indices)
    }
}

/// Hash bytes in blocks, not one call per value.
fn feed<const N: usize>(h: &mut sha2::Sha256, values: impl Iterator<Item = [u8; N]>) {
    use sha2::Digest;
    let mut buf = Vec::with_capacity(1 << 16);
    for v in values {
        buf.extend_from_slice(&v);
        if buf.len() >= (1 << 16) - N {
            h.update(&buf);
            buf.clear();
        }
    }
    h.update(&buf);
}

fn topology_into(h: &mut sha2::Sha256, vertex_count: usize, face_sizes: &[u32], indices: &[u32]) {
    use sha2::Digest;
    h.update((vertex_count as u64).to_le_bytes());
    h.update((face_sizes.len() as u64).to_le_bytes());
    feed(h, face_sizes.iter().map(|v| v.to_le_bytes()));
    feed(h, indices.iter().map(|v| v.to_le_bytes()));
}

/// SHA-256 of a mesh's vertex count, face sizes and corners: equal hashes mean the same
/// polygons over the same vertex numbers.
pub fn topology_hash(vertex_count: usize, face_sizes: &[u32], indices: &[u32]) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(b"INCA-KLAY-TOPOLOGY-v1\0");
    topology_into(&mut h, vertex_count, face_sizes, indices);
    format!("{:x}", h.finalize())
}

/// Marks a vertex of the incoming mesh that no polygon uses, in [`match_topology`].
pub const UNUSED: u32 = u32::MAX;

/// Whether an incoming mesh has the same polygons as the current one, allowing its
/// vertices to be numbered differently (Klay stores vertices in its own order): the same
/// faces in the same order, each with the same number of corners in the same cyclic order
/// starting at the same corner, over a consistent one-to-one vertex mapping. Returns, per
/// incoming vertex, the current vertex it is ([`UNUSED`] for one no polygon uses).
///
/// Vertices the current mesh has but no polygon uses are left alone by an update.
pub fn match_topology(current_vertices: usize, current_sizes: &[u32], current_indices: &[u32], incoming_vertices: usize, incoming_sizes: &[u32], incoming_indices: &[u32]) -> Option<Vec<u32>> {
    if current_sizes != incoming_sizes || current_indices.len() != incoming_indices.len() {
        return None;
    }
    let mut forward = vec![UNUSED; incoming_vertices];
    let mut back = vec![UNUSED; current_vertices];
    for (&c, &i) in current_indices.iter().zip(incoming_indices) {
        let (c, i) = (c as usize, i as usize);
        if c >= current_vertices || i >= incoming_vertices {
            return None;
        }
        match (forward[i], back[c]) {
            (UNUSED, UNUSED) => {
                forward[i] = c as u32;
                back[c] = i as u32;
            }
            (f, b) if f == c as u32 && b == i as u32 => {}
            _ => return None,
        }
    }
    Some(forward)
}

/// Axis convention and unit of a sender's coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Space {
    pub up_axis: UpAxis,
    /// Metres one unit of the coordinates stands for.
    pub meters_per_unit: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpAxis {
    Y,
    Z,
}

impl Space {
    /// Right-handed, Y up, metres: what Inca and Klay both use.
    pub const Y_UP_METERS: Space = Space { up_axis: UpAxis::Y, meters_per_unit: 1.0 };

    /// The column-major matrix taking coordinates in this space to `to`.
    pub fn to(self, to: Space) -> [[f32; 4]; 4] {
        let s = self.meters_per_unit / to.meters_per_unit;
        // Columns: where this space's X, Y and Z axes land in the target.
        let (x, y, z) = match (self.up_axis, to.up_axis) {
            (UpAxis::Y, UpAxis::Y) | (UpAxis::Z, UpAxis::Z) => ([1., 0., 0.], [0., 1., 0.], [0., 0., 1.]),
            // Z up to Y up: up becomes +Y, forward (+Y) becomes -Z.
            (UpAxis::Z, UpAxis::Y) => ([1., 0., 0.], [0., 0., -1.], [0., 1., 0.]),
            (UpAxis::Y, UpAxis::Z) => ([1., 0., 0.], [0., 0., 1.], [0., -1., 0.]),
        };
        let c = |a: [f32; 3]| [a[0] * s, a[1] * s, a[2] * s, 0.0];
        [c(x), c(y), c(z), [0., 0., 0., 1.]]
    }

    fn valid(&self) -> bool {
        self.meters_per_unit.is_finite() && self.meters_per_unit > 1e-9 && self.meters_per_unit < 1e9
    }
}

impl Default for Space {
    fn default() -> Self {
        Space::Y_UP_METERS
    }
}

/// Column-major 4×4 identity.
pub const IDENTITY: [[f32; 4]; 4] = [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.], [0., 0., 0., 1.]];

/// A fresh, practically unique id (time, process, counter).
pub fn new_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    format!(
        "{:x}-{:x}-{:x}",
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos(),
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    )
}

/// Seconds since 1970, for "last sync" times.
pub fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub protocol_major: u32,
    pub protocol_minor: u32,
    pub transfer_id: String,
    /// Which app wrote it.
    pub sender: Endpoint,
    /// "Inca 0.16.0", "Klay 0.50.2".
    pub producer: String,
    /// The sender's scene or project session.
    pub document_id: String,
    pub space: Space,
    pub objects: Vec<BridgeObject>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BridgeObject {
    /// The link both apps keep for this mesh. A new link id means a new linked pair.
    pub link_id: String,
    /// The sender's own id for it ("object-42", "subtool-7").
    pub source_id: String,
    pub name: String,
    /// Counts the sender's transfers of this link.
    pub revision: u64,
    pub mesh_hash: String,
    pub topology_hash: String,
    /// When the mesh is a subdivision level above the base: the base cage's topology hash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_topology_hash: Option<String>,
    pub vertex_count: usize,
    pub face_count: usize,
    pub corner_count: usize,
    pub has_uvs: bool,
    pub has_groups: bool,
    pub has_colors: bool,
    /// Names of the groups (material slots, polygroups), by group number, when known.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub group_names: Vec<String>,
    /// Column-major local-to-world matrix in the sender: positions are local to it.
    pub transform: [[f32; 4]; 4],
    /// The subdivision level the mesh was taken at (0: the base cage).
    pub subdivision_level: u32,
    /// Subdivision levels the source has above its base.
    pub subdivision_levels: u32,
}

impl BridgeObject {
    /// An object description with an identity transform at the base level; the counts and
    /// hashes are filled in by [`Package::add`].
    pub fn new(link_id: impl Into<String>, source_id: impl Into<String>, name: impl Into<String>) -> Self {
        BridgeObject {
            link_id: link_id.into(),
            source_id: source_id.into(),
            name: name.into(),
            revision: 1,
            mesh_hash: String::new(),
            topology_hash: String::new(),
            base_topology_hash: None,
            vertex_count: 0,
            face_count: 0,
            corner_count: 0,
            has_uvs: false,
            has_groups: false,
            has_colors: false,
            group_names: Vec::new(),
            transform: IDENTITY,
            subdivision_level: 0,
            subdivision_levels: 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Package {
    pub manifest: Manifest,
    pub meshes: Vec<Mesh>,
}

impl Package {
    pub fn new(sender: Endpoint, producer: impl Into<String>, document_id: impl Into<String>, space: Space) -> Self {
        Package {
            manifest: Manifest {
                protocol_major: PROTOCOL_MAJOR,
                protocol_minor: PROTOCOL_MINOR,
                transfer_id: new_id(),
                sender,
                producer: producer.into(),
                document_id: document_id.into(),
                space,
                objects: Vec::new(),
            },
            meshes: Vec::new(),
        }
    }

    /// Add an object, filling in its counts, flags and hashes from `mesh`.
    pub fn add(&mut self, mut object: BridgeObject, mesh: Mesh) -> Result<(), String> {
        mesh.validate().map_err(|e| format!("{}: {e}", object.name))?;
        if self.meshes.len() >= MAX_OBJECTS {
            return Err(format!("The bridge sends at most {MAX_OBJECTS} objects at once"));
        }
        object.mesh_hash = mesh.hash();
        object.topology_hash = mesh.topology_hash();
        object.vertex_count = mesh.positions.len();
        object.face_count = mesh.face_sizes.len();
        object.corner_count = mesh.indices.len();
        object.has_uvs = mesh.uvs.is_some();
        object.has_groups = mesh.groups.is_some();
        object.has_colors = mesh.colors.is_some();
        self.manifest.objects.push(object);
        self.meshes.push(mesh);
        Ok(())
    }

    pub fn objects(&self) -> impl Iterator<Item = (&BridgeObject, &Mesh)> {
        self.manifest.objects.iter().zip(&self.meshes)
    }
}

fn entry(i: usize, what: &str) -> String {
    format!("objects/{i}/{what}.bin")
}

/// Write a package file (atomically). Data entries are stored, not compressed: packages
/// travel between processes on one machine.
pub fn write_package(path: &Path, package: &Package) -> Result<(), String> {
    let m = &package.manifest;
    if package.meshes.len() != m.objects.len() || m.objects.is_empty() {
        return Err("The package has no objects, or objects without meshes".into());
    }
    for (o, mesh) in package.objects() {
        mesh.validate()?;
        if mesh.hash() != o.mesh_hash || mesh.positions.len() != o.vertex_count || mesh.face_sizes.len() != o.face_count || mesh.indices.len() != o.corner_count {
            return Err("The package's mesh descriptions do not match its meshes".into());
        }
    }
    storage::atomic_write(path, |f| {
        let mut z = zip::ZipWriter::new(std::io::BufWriter::with_capacity(1 << 20, f));
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored).large_file(true);
        let e = |e: zip::result::ZipError| e.to_string();
        let io = |e: std::io::Error| e.to_string();
        z.start_file("manifest.json", opts).map_err(e)?;
        serde_json::to_writer(&mut z, m).map_err(|e| e.to_string())?;
        for (i, mesh) in package.meshes.iter().enumerate() {
            z.start_file(entry(i, "positions"), opts).map_err(e)?;
            put(&mut z, mesh.positions.as_flattened(), f32::to_le_bytes).map_err(io)?;
            z.start_file(entry(i, "face_sizes"), opts).map_err(e)?;
            put(&mut z, &mesh.face_sizes, u32::to_le_bytes).map_err(io)?;
            z.start_file(entry(i, "indices"), opts).map_err(e)?;
            put(&mut z, &mesh.indices, u32::to_le_bytes).map_err(io)?;
            if let Some(uv) = &mesh.uvs {
                z.start_file(entry(i, "uvs"), opts).map_err(e)?;
                put(&mut z, uv.as_flattened(), f32::to_le_bytes).map_err(io)?;
            }
            if let Some(g) = &mesh.groups {
                z.start_file(entry(i, "groups"), opts).map_err(e)?;
                put(&mut z, g, u32::to_le_bytes).map_err(io)?;
            }
            if let Some(c) = &mesh.colors {
                z.start_file(entry(i, "colors"), opts).map_err(e)?;
                z.write_all(c.as_flattened()).map_err(io)?;
            }
        }
        let mut w = z.finish().map_err(e)?;
        w.flush().map_err(io)?;
        Ok(())
    })
}

/// Write values little-endian, a block at a time.
fn put<T: Copy, const N: usize>(w: &mut impl Write, values: &[T], le: fn(T) -> [u8; N]) -> std::io::Result<()> {
    let mut buf = Vec::with_capacity(1 << 16);
    for chunk in values.chunks((1 << 16) / N) {
        buf.clear();
        for &v in chunk {
            buf.extend_from_slice(&le(v));
        }
        w.write_all(&buf)?;
    }
    Ok(())
}

fn f32s(bytes: &[u8]) -> impl Iterator<Item = f32> + '_ {
    bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn u32s(bytes: &[u8]) -> Vec<u32> {
    bytes.chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect()
}

/// Read and fully check a package file: protocol version, identities, sizes, every mesh's
/// validity and its hash.
pub fn read_package(path: &Path) -> Result<Package, String> {
    let mut z = storage::open_archive(path)?;
    let bytes = storage::read_entry(&mut z, "manifest.json", 8 * 1024 * 1024)?;
    let manifest: Manifest = serde_json::from_slice(&bytes).map_err(|e| format!("Invalid package manifest: {e}"))?;
    if manifest.protocol_major != PROTOCOL_MAJOR {
        return Err(format!(
            "The package uses bridge protocol {}.{}; this build reads {}.x · update the older app",
            manifest.protocol_major, manifest.protocol_minor, PROTOCOL_MAJOR
        ));
    }
    if manifest.transfer_id.is_empty() || manifest.document_id.is_empty() || !manifest.space.valid() {
        return Err("Invalid package identity or space".into());
    }
    if manifest.objects.is_empty() || manifest.objects.len() > MAX_OBJECTS {
        return Err(format!("A package holds 1 to {MAX_OBJECTS} objects"));
    }
    let mut links = std::collections::HashSet::new();
    let mut meshes = Vec::with_capacity(manifest.objects.len());
    for (i, o) in manifest.objects.iter().enumerate() {
        if o.link_id.is_empty() || o.link_id.len() > 200 || !links.insert(o.link_id.clone()) {
            return Err("Missing or repeated link id in the package".into());
        }
        let hex = |s: &str| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit());
        if !hex(&o.mesh_hash) || !hex(&o.topology_hash) || o.base_topology_hash.as_deref().is_some_and(|h| !hex(h)) {
            return Err("Invalid mesh hash in the package".into());
        }
        if o.vertex_count > MAX_VERTICES || o.face_count > MAX_FACES || o.corner_count > MAX_CORNERS {
            return Err(format!("{}: larger than the bridge limit", o.name));
        }
        if o.transform.iter().flatten().any(|v| !v.is_finite()) || o.transform[0][3] != 0.0 || o.transform[1][3] != 0.0 || o.transform[2][3] != 0.0 || o.transform[3][3] != 1.0 {
            return Err(format!("{}: invalid transform", o.name));
        }
        let read = |z: &mut zip::ZipArchive<std::fs::File>, name: &str, len: usize| -> Result<Vec<u8>, String> {
            let b = storage::read_entry(z, &entry(i, name), len as u64)?;
            if b.len() != len {
                return Err(format!("{}: {name} has the wrong length", o.name));
            }
            Ok(b)
        };
        let p = read(&mut z, "positions", o.vertex_count * 12)?;
        let face_sizes = u32s(&read(&mut z, "face_sizes", o.face_count * 4)?);
        let indices = u32s(&read(&mut z, "indices", o.corner_count * 4)?);
        let flagged = |z: &zip::ZipArchive<std::fs::File>, flag: bool, name: &str| -> Result<bool, String> {
            if flag != storage::has_entry(z, &entry(i, name)) {
                return Err(format!("{}: {name} does not match the manifest", o.name));
            }
            Ok(flag)
        };
        let uvs = if flagged(&z, o.has_uvs, "uvs")? {
            let b = read(&mut z, "uvs", o.corner_count * 8)?;
            let v: Vec<f32> = f32s(&b).collect();
            Some(v.chunks_exact(2).map(|c| [c[0], c[1]]).collect())
        } else {
            None
        };
        let groups = if flagged(&z, o.has_groups, "groups")? { Some(u32s(&read(&mut z, "groups", o.face_count * 4)?)) } else { None };
        let colors = if flagged(&z, o.has_colors, "colors")? {
            let b = read(&mut z, "colors", o.vertex_count * 4)?;
            Some(b.chunks_exact(4).map(|c| [c[0], c[1], c[2], c[3]]).collect())
        } else {
            None
        };
        let v: Vec<f32> = f32s(&p).collect();
        let mesh = Mesh { positions: v.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect(), face_sizes, indices, uvs, groups, colors };
        mesh.validate().map_err(|e| format!("{}: {e}", o.name))?;
        if mesh.hash() != o.mesh_hash || mesh.topology_hash() != o.topology_hash {
            return Err(format!("{}: the mesh does not match its hash (damaged package)", o.name));
        }
        meshes.push(mesh);
    }
    Ok(Package { manifest, meshes })
}

/// Apply a column-major matrix to a point.
pub fn transform_point(m: &[[f32; 4]; 4], p: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|r| m[0][r] * p[0] + m[1][r] * p[1] + m[2][r] * p[2] + m[3][r])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cube of six quads, a triangle fan cap and a pentagon: quads, triangles and an n-gon.
    pub(crate) fn sample() -> Mesh {
        let p = vec![[-1., -1., -1.], [1., -1., -1.], [1., 1., -1.], [-1., 1., -1.], [-1., -1., 1.], [1., -1., 1.], [1., 1., 1.], [-1., 1., 1.]];
        let faces = vec![vec![0, 3, 2, 1], vec![4, 5, 6, 7], vec![0, 1, 5, 4], vec![2, 3, 7, 6], vec![1, 2, 6, 5], vec![0, 4, 7, 3]];
        let mut m = Mesh::from_faces(p, &faces);
        m.uvs = Some((0..m.indices.len()).map(|i| [i as f32 * 0.1, 1.0 - i as f32 * 0.05]).collect());
        m.groups = Some(vec![0, 0, 1, 1, 2, 2]);
        m.colors = Some((0..8).map(|i| [i * 30, 255 - i * 30, 7, 255]).collect());
        m
    }

    fn ngon() -> Mesh {
        let p: Vec<[f32; 3]> = (0..5).map(|i| {
            let a = i as f32 * std::f32::consts::TAU / 5.0;
            [a.cos(), a.sin(), 0.0]
        }).chain([[0.0, 0.0, 1.0]]).collect();
        Mesh::from_faces(p, &[vec![0, 1, 2, 3, 4], vec![1, 0, 5], vec![2, 1, 5], vec![3, 2, 5], vec![4, 3, 5], vec![0, 4, 5]])
    }

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("inca-klay-bridge-test-{name}-{}", new_id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn packages_round_trip_polygons_and_attributes() {
        let d = dir("roundtrip");
        let mut pkg = Package::new(Endpoint::Inca, "Inca test", "doc", Space::Y_UP_METERS);
        let mut cube = BridgeObject::new("link-a", "object-1", "Cube");
        cube.transform[3] = [1.0, 2.0, 3.0, 1.0];
        cube.revision = 7;
        cube.group_names = vec!["Clay".into(), "Metal".into(), "Glass".into()];
        pkg.add(cube, sample()).unwrap();
        let mut dense = BridgeObject::new("link-b", "object-2", "Fan");
        dense.subdivision_level = 2;
        dense.subdivision_levels = 3;
        dense.base_topology_hash = Some(sample().topology_hash());
        pkg.add(dense, ngon()).unwrap();
        let path = d.join(format!("t.{EXTENSION}"));
        write_package(&path, &pkg).unwrap();
        let back = read_package(&path).unwrap();
        assert_eq!(back, pkg);
        assert_eq!(back.meshes[1].face_sizes, vec![5, 3, 3, 3, 3, 3]);
        assert_eq!(back.meshes[1].triangle_count(), 8);
        assert_eq!(back.manifest.objects[0].transform[3], [1.0, 2.0, 3.0, 1.0]);
        assert!(back.meshes[1].uvs.is_none() && back.meshes[1].groups.is_none());
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn validation_refuses_broken_meshes() {
        let ok = sample();
        assert!(ok.validate().is_ok());
        let mut m = ok.clone();
        m.indices[3] = 99;
        assert!(m.validate().unwrap_err().contains("vertex the mesh does not have"));
        let mut m = ok.clone();
        m.face_sizes[0] = 5;
        assert!(m.validate().is_err());
        let mut m = ok.clone();
        m.face_sizes[0] = 2;
        m.face_sizes.push(2);
        assert!(m.validate().is_err(), "two-corner faces");
        let mut m = ok.clone();
        m.indices[1] = m.indices[0];
        assert!(m.validate().unwrap_err().contains("same vertex twice"));
        let mut m = ok.clone();
        m.positions[2][1] = f32::NAN;
        assert!(m.validate().is_err());
        let mut m = ok.clone();
        m.uvs.as_mut().unwrap().pop();
        assert!(m.validate().is_err());
        let mut m = ok.clone();
        m.groups.as_mut().unwrap().push(1);
        assert!(m.validate().is_err());
        let mut m = ok.clone();
        m.colors.as_mut().unwrap().pop();
        assert!(m.validate().is_err());
        assert!(Mesh::default().validate().is_err());
    }

    #[test]
    fn damaged_or_foreign_packages_are_refused() {
        let d = dir("damaged");
        let mut pkg = Package::new(Endpoint::Klay, "Klay test", "doc", Space::Y_UP_METERS);
        pkg.add(BridgeObject::new("l", "s", "n"), sample()).unwrap();
        // Metadata that does not match the mesh is refused when writing.
        let mut bad = pkg.clone();
        bad.manifest.objects[0].vertex_count += 1;
        assert!(write_package(&d.join("bad.incaklay"), &bad).is_err());
        // A newer major version is refused when reading, naming both versions.
        let mut newer = pkg.clone();
        newer.manifest.protocol_major = 2;
        let p = d.join("newer.incaklay");
        // Write it by hand (write_package does not check the version).
        write_package(&p, &newer).unwrap();
        let e = read_package(&p).unwrap_err();
        assert!(e.contains("protocol 2.0") && e.contains("1.x"), "{e}");
        // A changed position byte is caught (by the zip checksum or the mesh hash).
        let p = d.join("tamper.incaklay");
        write_package(&p, &pkg).unwrap();
        let mut bytes = std::fs::read(&p).unwrap();
        let at = bytes.windows(4).position(|w| w == (-1.0f32).to_le_bytes()).unwrap();
        bytes[at..at + 4].copy_from_slice(&(-1.5f32).to_le_bytes());
        std::fs::write(&p, bytes).unwrap();
        assert!(read_package(&p).is_err());
        // Not a zip at all.
        let p = d.join("junk.incaklay");
        std::fs::write(&p, b"hello").unwrap();
        assert!(read_package(&p).is_err());
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn topology_matches_through_renumbered_vertices_only() {
        let a = sample();
        // Same mesh: identity mapping.
        let map = match_topology(8, &a.face_sizes, &a.indices, 8, &a.face_sizes, &a.indices).unwrap();
        assert_eq!(map, (0..8).collect::<Vec<u32>>());
        // Vertices renumbered (as Klay stores them): still a match, with the permutation.
        let perm = [5u32, 2, 7, 0, 1, 6, 3, 4];
        let renumbered: Vec<u32> = a.indices.iter().map(|&v| perm[v as usize]).collect();
        let map = match_topology(8, &a.face_sizes, &a.indices, 8, &a.face_sizes, &renumbered).unwrap();
        for (old, &new) in perm.iter().enumerate() {
            assert_eq!(map[new as usize], old as u32);
        }
        // A face split, a different corner order, or two corners merged is not a match.
        let mut sizes = a.face_sizes.clone();
        sizes[0] = 3;
        sizes.push(3);
        let mut idx = a.indices.clone();
        idx.splice(0..4, [0, 3, 2, 0, 2, 1]);
        assert!(match_topology(8, &a.face_sizes, &a.indices, 8, &sizes, &idx).is_none());
        let mut rotated = a.indices.clone();
        rotated[0..4].rotate_left(1);
        assert!(match_topology(8, &a.face_sizes, &a.indices, 8, &a.face_sizes, &rotated).is_none());
        let mut merged = a.indices.clone();
        merged[4] = 0;
        assert!(match_topology(8, &a.face_sizes, &a.indices, 8, &a.face_sizes, &merged).is_none());
        // An extra loose vertex on either side is allowed and marked unused.
        let map = match_topology(9, &a.face_sizes, &a.indices, 9, &a.face_sizes, &a.indices).unwrap();
        assert_eq!(map[8], UNUSED);
        // Hashes agree with the matching.
        assert_eq!(a.topology_hash(), topology_hash(8, &a.face_sizes, &a.indices));
        assert_ne!(a.topology_hash(), topology_hash(8, &a.face_sizes, &renumbered));
        let mut moved = a.clone();
        moved.positions[0][0] += 1.0;
        assert_eq!(moved.topology_hash(), a.topology_hash());
        assert_ne!(moved.hash(), a.hash());
    }

    #[test]
    fn spaces_convert_axes_and_units() {
        assert_eq!(Space::Y_UP_METERS.to(Space::Y_UP_METERS), IDENTITY);
        let z_up_cm = Space { up_axis: UpAxis::Z, meters_per_unit: 0.01 };
        let m = z_up_cm.to(Space::Y_UP_METERS);
        // 100 cm up in Z-up is 1 m up in Y-up; 100 cm forward (+Y) is 1 m toward -Z.
        let up = transform_point(&m, [0.0, 0.0, 100.0]);
        let fwd = transform_point(&m, [0.0, 100.0, 0.0]);
        assert!((up[1] - 1.0).abs() < 1e-6 && up[0].abs() < 1e-6 && up[2].abs() < 1e-6, "{up:?}");
        assert!((fwd[2] + 1.0).abs() < 1e-6, "{fwd:?}");
        // And back.
        let back = Space::Y_UP_METERS.to(z_up_cm);
        let p = transform_point(&back, up);
        assert!((p[2] - 100.0).abs() < 1e-3, "{p:?}");
    }
}
