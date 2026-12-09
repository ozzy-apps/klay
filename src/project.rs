//! Project files (`.klay`): every subtool of the model, in the packed form parked subtools
//! already use (see [`crate::multires::Packed`]).
//!
//! Layout, little-endian, written as a few large blocks:
//!
//! ```text
//! magic "KLAYPRJ\0" · version u32 · subtool count u32 · active subtool u32
//! per subtool: name (u32 length + UTF-8) · visible u8 · packed stack
//!              · (version 2 on) the shown level's mask, inside the packed stack
//!              · (version 3 on) polygroups and hidden triangles of every level
//!              · (version 4 on) premultiplied vertex paint of every level
//!              · (version 5 on) sculpt layers (count; name · intensity · visible ·
//!                offsets of the highest level each) and the Morph Target (0, or 1 · level
//!                · positions)
//!              · (version 6 on) boolean operation u8 (0 Add, 1 Subtract, 2 Intersect)
//!              · (version 7 on) UVs of the base level's triangle corners (u64 count of
//!                triangles, 0 for none, then six f32 per triangle)
//!              · (version 8 on) creased edges: u32 count of levels (0 for none), then per
//!                level, base first, the creased triangles as u32 `triangle << 3 | bits`
//!              · (version 9 on) Freeze SubDivision Levels: u8 0, or 1 and the frozen stack
//!                laid out as above from the packed stack to its creases
//!              · (version 10 on) Dynamic Subdivision: u8 0, or 1 · smooth, flat and QGrid
//!                steps u8 each · thickness f32; then ZSpheres: u8 0, or 1 · centres ·
//!                radii · parents · roundness (see `Packed::write_zspheres`)
//! (version 12 on) the reference image: u8 0, or 1 · name · view u8 · opacity f32 ·
//!                size f32 · locked u8 · shown u8 · pose (centre, right, up: nine f32) ·
//!                the picture's file bytes (u64 count + bytes); then the Spotlight: u8 0,
//!                or 1 · name · centre x y, scale, angle, opacity f32 each · shown, edit,
//!                paint-through u8 each · the picture's file bytes
//! (version 14 on) the reference images as u32 count, then each as above from its name to
//!                its picture's file bytes, in place of the one u8-flagged reference
//! end marker "KLAYEND\0"
//! ```
//!
//! Version 1 files (no mask) and version 2 files (no polygroups, nothing hidden) still open.
//! Version 3 adds the polygroups and hidden triangles of every level as run-length blocks
//! (ZBrush keeps both in its tools).
//! Version 4 retains RGB paint; versions 1–3 still open as unpainted clay.
//!
//! Every length is checked against the bytes left in the file before anything is
//! allocated, so a truncated or foreign file is refused with a message, never a crash. The
//! topology itself is checked when a stack is rebuilt ([`Packed::try_unpack`]).

use crate::multires::Packed;
use bytemuck::{Pod, Zeroable};
use std::io::{self, Read, Write};
use std::path::Path;

pub const MAGIC: &[u8; 8] = b"KLAYPRJ\0";
pub const END: &[u8; 8] = b"KLAYEND\0";
/// 14: several reference images (Front, Side, Back...).
/// 13: subdivision rules, OBJ polygons and seams, layer paint and masks, folders and selection sets.
/// 12: the reference image and the Spotlight with their pictures; 11: quads (which triangles pair); 10: Dynamic Subdivision and ZSpheres; 9: frozen subdivision levels; 8: creases; 7: UVs; 6: boolean operation; 5: layers and
/// Morph Target; 4: vertex paint; 3: polygroups and hidden triangles; 2: mask. Every older version still opens.
pub const VERSION: u32 = 14;

/// A Document › Reference image as a project stores it (version 12; several from 14): the
/// plane and its picture.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedReference {
    pub name: String,
    pub view: crate::reference::View,
    pub opacity: f32,
    pub size: f32,
    pub locked: bool,
    pub shown: bool,
    pub pose: crate::reference::Pose,
    /// The picture's file (PNG, JPEG or BMP).
    pub image: std::sync::Arc<Vec<u8>>,
}

/// The Spotlight as a project stores it (version 12): its placement and its picture.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedSpotlight {
    pub name: String,
    pub place: crate::spotlight::Placement,
    pub shown: bool,
    pub edit: bool,
    pub paint_through: bool,
    pub image: std::sync::Arc<Vec<u8>>,
}

/// The pictures a project carries besides its subtools (version 12).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pictures {
    /// The reference images (versions 12 and 13 keep the first only).
    pub references: Vec<SavedReference>,
    pub spotlight: Option<SavedSpotlight>,
}


/// One subtool as stored in a project.
pub struct SavedTool {
    pub name: String,
    pub folder: String,
    pub sets: Vec<crate::selection_set::Set>,
    pub visible: bool,
    pub packed: Packed,
    /// Its sculpt layers (not recording) and Morph Target (level, positions); empty before
    /// version 5.
    pub layers: crate::layers::Layers,
    pub morph: Option<(usize, Vec<glam::Vec3>)>,
    /// How it joins the subtools above it (version 6; Add before).
    pub boolean: crate::boolean::BoolOp,
    /// Dynamic Subdivision while it is on (version 10).
    pub dynamic: Option<crate::dynamic::Settings>,
}

/// What a subtool has besides its stack (version 5): layers and a Morph Target.
#[derive(Clone, Copy, Default)]
pub struct Extras<'a> {
    pub folder: &'a str,
    pub sets: &'a [crate::selection_set::Set],
    pub layers: Option<&'a crate::layers::Layers>,
    pub morph: Option<(usize, &'a [glam::Vec3])>,
    pub boolean: crate::boolean::BoolOp,
    pub dynamic: Option<crate::dynamic::Settings>,
}

pub struct Project {
    pub tools: Vec<SavedTool>,
    pub active: usize,
    /// The reference image and the Spotlight (none before version 12).
    pub pictures: Pictures,
}

/// Writer for the file layout: plain values and whole slices of plain data.
pub struct Out<W: Write> {
    w: W,
}

impl<W: Write> Out<W> {
    pub fn new(w: W) -> Self {
        Self { w }
    }

    pub fn u8(&mut self, v: u8) -> io::Result<()> {
        self.w.write_all(&[v])
    }

    pub fn u32(&mut self, v: u32) -> io::Result<()> {
        self.w.write_all(&v.to_le_bytes())
    }

    pub fn u64(&mut self, v: u64) -> io::Result<()> {
        self.w.write_all(&v.to_le_bytes())
    }

    /// Element count, then the elements as raw bytes.
    pub fn slice<T: Pod>(&mut self, s: &[T]) -> io::Result<()> {
        self.u64(s.len() as u64)?;
        self.w.write_all(bytemuck::cast_slice(s))
    }

    pub fn bytes(&mut self, b: &[u8]) -> io::Result<()> {
        self.w.write_all(b)
    }

    pub fn into_inner(self) -> W {
        self.w
    }
}

/// Reader for the file layout. `left` is the number of bytes the source still holds; every
/// read and every allocation is checked against it.
pub struct In<R: Read> {
    r: R,
    left: u64,
}

pub type Fail = String;

impl<R: Read> In<R> {
    pub fn new(r: R, len: u64) -> Self {
        Self { r, left: len }
    }

    fn take(&mut self, n: u64) -> Result<(), Fail> {
        if n > self.left {
            return Err("the file ends early (truncated or not a Klay project)".into());
        }
        self.left -= n;
        Ok(())
    }

    fn fill(&mut self, buf: &mut [u8]) -> Result<(), Fail> {
        self.take(buf.len() as u64)?;
        self.r.read_exact(buf).map_err(|e| format!("read failed: {e}"))
    }

    /// Fill `buf` with the next bytes, checked against what is left.
    pub fn fill_raw(&mut self, buf: &mut [u8]) -> Result<(), Fail> {
        self.fill(buf)
    }

    pub fn u8(&mut self) -> Result<u8, Fail> {
        let mut b = [0u8; 1];
        self.fill(&mut b)?;
        Ok(b[0])
    }

    pub fn u32(&mut self) -> Result<u32, Fail> {
        let mut b = [0u8; 4];
        self.fill(&mut b)?;
        Ok(u32::from_le_bytes(b))
    }

    pub fn u64(&mut self) -> Result<u64, Fail> {
        let mut b = [0u8; 8];
        self.fill(&mut b)?;
        Ok(u64::from_le_bytes(b))
    }

    /// A slice written by [`Out::slice`].
    pub fn vec<T: Pod + Zeroable>(&mut self) -> Result<Vec<T>, Fail> {
        let n = self.u64()?;
        let size = std::mem::size_of::<T>() as u64;
        let bytes = n
            .checked_mul(size)
            .filter(|&b| b <= self.left)
            .ok_or("a block is longer than the file (truncated or corrupt)")?;
        let mut v = vec![T::zeroed(); n as usize];
        let buf: &mut [u8] = bytemuck::cast_slice_mut(&mut v);
        debug_assert_eq!(buf.len() as u64, bytes);
        self.fill(buf)?;
        Ok(v)
    }

    pub fn exact(&mut self, expect: &[u8], what: &str) -> Result<(), Fail> {
        let mut b = vec![0u8; expect.len()];
        self.fill(&mut b)?;
        if b != expect {
            return Err(format!("{what} not found (not a Klay project, or corrupt)"));
        }
        Ok(())
    }

    pub fn left(&self) -> u64 {
        self.left
    }
}

/// Serialise a project into `w` (no layers or Morph Targets).
#[cfg(test)]
pub fn write_to<W: Write>(w: W, tools: &[(&str, bool, &Packed)], active: usize) -> io::Result<W> {
    write_version(w, tools, active, VERSION)
}

/// Serialise with each subtool's layers and Morph Target (`extras`, one per tool or none).
pub fn write_with<W: Write>(w: W, tools: &[(&str, bool, &Packed)], extras: &[Extras], active: usize) -> io::Result<W> {
    write_full(w, tools, extras, active, VERSION, &Pictures::default())
}

/// [`write_with`] with the reference image and the Spotlight.
pub fn write_pictures<W: Write>(w: W, tools: &[(&str, bool, &Packed)], extras: &[Extras], active: usize, pictures: &Pictures) -> io::Result<W> {
    write_full(w, tools, extras, active, VERSION, pictures)
}

/// Serialise in the layout of `version` for compatibility fixtures.
#[cfg(any(test, feature = "test-support"))]
pub fn write_version<W: Write>(w: W, tools: &[(&str, bool, &Packed)], active: usize, version: u32) -> io::Result<W> {
    write_full(w, tools, &[], active, version, &Pictures::default())
}

fn write_full<W: Write>(w: W, tools: &[(&str, bool, &Packed)], extras: &[Extras], active: usize, version: u32, pictures: &Pictures) -> io::Result<W> {
    let mut out = Out::new(w);
    out.bytes(MAGIC)?;
    out.u32(version)?;
    out.u32(tools.len() as u32)?;
    out.u32(active as u32)?;
    for (k, (name, visible, packed)) in tools.iter().enumerate() {
        out.slice(name.as_bytes())?;
        out.u8(*visible as u8)?;
        packed.write_to(&mut out, version)?;
        if version >= 3 {
            packed.write_marks(&mut out)?;
        }
        if version >= 4 {packed.write_colors(&mut out)?;}
        if version >= 5 {
            let extra = extras.get(k).copied().unwrap_or_default();
            let layers = extra.layers.map_or(&[][..], |l| &l.list[..]);
            out.u32(layers.len() as u32)?;
            for l in layers {
                out.slice(l.name.as_bytes())?;
                out.u32(l.intensity.to_bits())?;
                out.u8(l.visible as u8)?;
                out.slice(&l.delta)?;
                if version >= 13 {
                    out.slice(&l.paint)?;
                    out.slice(&l.mask)?;
                }
            }
            if version >= 13 {
                out.slice(extra.layers.map_or(&[], |l| l.paint_remainder.as_slice()))?;
                out.slice(extra.layers.map_or(&[], |l| l.mask_remainder.as_slice()))?;
                out.slice(extra.layers.map_or(&[], |l| l.top_mask.as_slice()))?;
            }
            match extra.morph {
                Some((level, positions)) => {
                    out.u8(1)?;
                    out.u32(level as u32)?;
                    out.slice(positions)?;
                }
                None => out.u8(0)?,
            }
        }
        if version >= 6 {
            out.u8(extras.get(k).map_or(0, |e| e.boolean.code()))?;
        }
        if version >= 7 {
            packed.write_uvs(&mut out)?;
        }
        if version >= 8 {
            packed.write_creases(&mut out)?;
        }
        if version >= 9 {
            packed.write_frozen(&mut out, version)?;
        }
        if version >= 10 {
            match extras.get(k).and_then(|e| e.dynamic) {
                Some(d) => {
                    out.u8(1)?;
                    out.u8(d.smooth)?;
                    out.u8(d.flat)?;
                    out.u8(d.qgrid)?;
                    out.u32(d.thickness.to_bits())?;
                }
                None => out.u8(0)?,
            }
            packed.write_zspheres(&mut out)?;
        }
        if version >= 13 {
            packed.write_obj_layout(&mut out)?;
            out.slice(extras.get(k).map_or("", |e| e.folder).as_bytes())?;
            crate::selection_set::write(extras.get(k).map_or(&[], |e| e.sets), &mut out)?;
        }
    }
    if version >= 12 {
        let write_reference = |out: &mut Out<_>, r: &SavedReference| -> io::Result<()> {
            out.slice(r.name.as_bytes())?;
            out.u8(r.view.code())?;
            out.u32(r.opacity.to_bits())?;
            out.u32(r.size.to_bits())?;
            out.u8(r.locked as u8)?;
            out.u8(r.shown as u8)?;
            for v in [r.pose.center, r.pose.right, r.pose.up] {
                for x in v.to_array() {
                    out.u32(x.to_bits())?;
                }
            }
            out.slice(&r.image)
        };
        if version >= 14 {
            out.u32(pictures.references.len() as u32)?;
            for r in &pictures.references {
                write_reference(&mut out, r)?;
            }
        } else {
            match pictures.references.first() {
                Some(r) => {
                    out.u8(1)?;
                    write_reference(&mut out, r)?;
                }
                None => out.u8(0)?,
            }
        }
        match &pictures.spotlight {
            Some(sp) => {
                out.u8(1)?;
                out.slice(sp.name.as_bytes())?;
                for x in [sp.place.center.x, sp.place.center.y, sp.place.scale, sp.place.angle, sp.place.opacity] {
                    out.u32(x.to_bits())?;
                }
                out.u8(sp.shown as u8)?;
                out.u8(sp.edit as u8)?;
                out.u8(sp.paint_through as u8)?;
                out.slice(&sp.image)?;
            }
            None => out.u8(0)?,
        }
    }
    out.bytes(END)?;
    Ok(out.into_inner())
}

/// Write a project file next to `path` and move it into place, so a failed save never
/// leaves a half-written file where the previous one was. Returns the size in bytes.
#[cfg(test)]
pub fn save(path: &Path, tools: &[(&str, bool, &Packed)], active: usize) -> io::Result<u64> {
    save_with(path, tools, &[], active)
}

/// [`save`] with each subtool's layers and Morph Target.
pub fn save_with(path: &Path, tools: &[(&str, bool, &Packed)], extras: &[Extras], active: usize) -> io::Result<u64> {
    save_pictures(path, tools, extras, active, &Pictures::default())
}

/// [`save_with`] with the reference image and the Spotlight.
pub fn save_pictures(path: &Path, tools: &[(&str, bool, &Packed)], extras: &[Extras], active: usize, pictures: &Pictures) -> io::Result<u64> {
    let tmp = path.with_extension("klay-saving");
    let file = std::fs::File::create(&tmp)?;
    let w = write_pictures(io::BufWriter::with_capacity(8 << 20, file), tools, extras, active, pictures)?;
    let file = w.into_inner().map_err(|e| e.into_error())?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp, path)?;
    Ok(std::fs::metadata(path)?.len())
}

/// Parse a project from `r` holding `len` bytes. Lengths and markers are checked here;
/// the topology is checked when each stack is rebuilt.
pub fn read_from<R: Read>(r: R, len: u64) -> Result<Project, Fail> {
    let mut input = In::new(r, len);
    input.exact(MAGIC, "Klay project header")?;
    let version = input.u32()?;
    if version == 0 || version > VERSION {
        return Err(format!("project version {version} is not supported (this build reads 1 to {VERSION})"));
    }
    let count = input.u32()? as usize;
    let active = input.u32()? as usize;
    if count == 0 || active >= count {
        return Err("the project lists no usable subtools".into());
    }
    let mut tools = Vec::with_capacity(count.min(4096));
    for _ in 0..count {
        let name: Vec<u8> = input.vec()?;
        let name = String::from_utf8(name).map_err(|_| "a subtool name is not valid text")?;
        let visible = input.u8()? != 0;
        let mut packed = Packed::read_from(&mut input, version)?;
        if version >= 3 {
            packed.read_marks(&mut input)?;
        }
        if version >= 4 {packed.read_colors(&mut input)?;}
        let (mut layers, mut morph) = (crate::layers::Layers::default(), None);
        if version >= 5 {
            let count = input.u32()?;
            for _ in 0..count {
                let name: Vec<u8> = input.vec()?;
                let name = String::from_utf8(name).map_err(|_| "a layer name is not valid text")?;
                let intensity = f32::from_bits(input.u32()?);
                let visible = input.u8()? != 0;
                let delta: Vec<glam::Vec3> = input.vec()?;
                if !intensity.is_finite() {
                    return Err("a layer's intensity is not a number".into());
                }
                let (paint, mask) = if version >= 13 { (input.vec()?, input.vec()?) } else { (Vec::new(), Vec::new()) };
                let n = packed.top_vertices();
                if (!paint.is_empty() && paint.len() != n) || (!mask.is_empty() && mask.len() != n)
                    || paint.iter().flatten().chain(&mask).any(|v: &f32| !v.is_finite())
                {
                    return Err("Layer paint or mask does not fit the highest level".into());
                }
                layers.list.push(crate::layers::SculptLayer { name, delta, intensity, visible, paint, mask });
            }
            if version >= 13 {
                layers.paint_remainder = input.vec()?;
                layers.mask_remainder = input.vec()?;
                layers.top_mask = input.vec()?;
                let n = packed.top_vertices();
                if (!layers.top_mask.is_empty() && layers.top_mask.len() != n)
                    || (!layers.paint_remainder.is_empty() && layers.paint_remainder.len() != n)
                    || (!layers.mask_remainder.is_empty() && layers.mask_remainder.len() != n)
                    || layers.paint_remainder.iter().flatten().chain(&layers.mask_remainder).any(|v| !v.is_finite())
                {
                    return Err("Layer remainder does not fit the highest level".into());
                }
            }
            if input.u8()? != 0 {
                let level = input.u32()? as usize;
                morph = Some((level, input.vec()?));
            }
        }
        let boolean = if version >= 6 { crate::boolean::BoolOp::from_code(input.u8()?) } else { Default::default() };
        if version >= 7 {
            packed.read_uvs(&mut input)?;
        }
        if version >= 8 {
            packed.read_creases(&mut input)?;
        }
        if version >= 9 {
            packed.read_frozen(&mut input, version)?;
        }
        let dynamic = if version >= 10 && input.u8()? != 0 {
            let (smooth, flat, qgrid) = (input.u8()?.min(4), input.u8()?.min(3), input.u8()?.min(3));
            let thickness = f32::from_bits(input.u32()?);
            let thickness = if thickness.is_finite() { thickness.clamp(0.0, 1.0) } else { 0.0 };
            Some(crate::dynamic::Settings { smooth, flat, qgrid, thickness })
        } else {
            None
        };
        if version >= 10 {
            packed.read_zspheres(&mut input)?;
        }
        let folder = if version >= 13 {
            packed.read_obj_layout(&mut input)?;
            String::from_utf8(input.vec()?).map_err(|_| "Invalid SubTool folder name")?
        } else { String::new() };
        let sets = if version >= 13 { crate::selection_set::read(&mut input)? } else { Vec::new() };
        tools.push(SavedTool {
            name,
            folder,
            sets,
            visible,
            packed,
            layers,
            morph,
            boolean,
            dynamic,
        });
    }
    let mut pictures = Pictures::default();
    if version >= 12 {
        let f32_of = |input: &mut In<R>| -> Result<f32, Fail> {
            let x = f32::from_bits(input.u32()?);
            if !x.is_finite() {
                return Err("a picture's placement is not a number".into());
            }
            Ok(x)
        };
        let text = |input: &mut In<R>| -> Result<String, Fail> {
            let name: Vec<u8> = input.vec()?;
            String::from_utf8(name).map_err(|_| "a picture's name is not valid text".into())
        };
        let image = |input: &mut In<R>| -> Result<std::sync::Arc<Vec<u8>>, Fail> { Ok(std::sync::Arc::new(input.vec()?)) };
        let reference = |input: &mut In<R>| -> Result<SavedReference, Fail> {
            let name = text(input)?;
            let view = crate::reference::View::from_code(input.u8()?);
            let opacity = f32_of(input)?.clamp(0.0, 1.0);
            let size = f32_of(input)?.clamp(0.01, 1e6);
            let locked = input.u8()? != 0;
            let shown = input.u8()? != 0;
            let mut v = [glam::Vec3::ZERO; 3];
            for k in 0..3 {
                v[k] = glam::Vec3::new(f32_of(input)?, f32_of(input)?, f32_of(input)?);
            }
            let (right, up) = (v[1].normalize_or(glam::Vec3::X), v[2].normalize_or(glam::Vec3::Y));
            if right.dot(up).abs() > 1e-3 {
                return Err("the reference plane's axes are not perpendicular".into());
            }
            let pose = crate::reference::Pose { center: v[0], right, up };
            Ok(SavedReference { name, view, opacity, size, locked, shown, pose, image: image(input)? })
        };
        let count = if version >= 14 { input.u32()? } else { input.u8()?.min(1) as u32 };
        for _ in 0..count {
            pictures.references.push(reference(&mut input)?);
        }
        if input.u8()? != 0 {
            let name = text(&mut input)?;
            let mut x = [0.0f32; 5];
            for v in &mut x {
                *v = f32_of(&mut input)?;
            }
            let place = crate::spotlight::Placement { center: glam::Vec2::new(x[0], x[1]), scale: x[2].clamp(0.01, 100.0), angle: x[3], opacity: x[4].clamp(0.0, 1.0) };
            let (shown, edit, paint_through) = (input.u8()? != 0, input.u8()? != 0, input.u8()? != 0);
            pictures.spotlight = Some(SavedSpotlight { name, place, shown, edit, paint_through, image: image(&mut input)? });
        }
    }
    input.exact(END, "end of project marker")?;
    if input.left() != 0 {
        return Err("unexpected data after the end of the project".into());
    }
    Ok(Project { tools, active, pictures })
}

pub fn open(path: &Path) -> Result<Project, Fail> {
    let file = std::fs::File::open(path).map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    let len = file.metadata().map_err(|e| e.to_string())?.len();
    read_from(io::BufReader::with_capacity(8 << 20, file), len)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::{SculptMesh, cube_sphere};
    use crate::multires::Multires;
    use glam::Vec3;

    fn sphere(segments: u32, r: f32) -> SculptMesh {
        let (p, i) = cube_sphere(segments, r);
        SculptMesh::from_raw(p, i)
    }

    /// Move the vertex nearest `p` by `d` at the active level, as a stroke would.
    fn nudge(mr: &mut Multires, p: Vec3, d: Vec3) {
        let level = mr.active();
        let mesh = mr.mesh_mut();
        let v = (0..mesh.vertex_count())
            .min_by(|&a, &b| (mesh.positions[a] - p).length_squared().total_cmp(&(mesh.positions[b] - p).length_squared()))
            .unwrap();
        let c = mesh.vert_chunk[v];
        let snapshot = mesh.snapshot_chunks(&[c]);
        mesh.positions[v] += d;
        mesh.finish_edit(&[c]);
        mr.finish_stroke(level, snapshot);
    }

    fn sample_stacks() -> (Multires, Multires) {
        let mut a = Multires::new(sphere(10, 1.0), usize::MAX);
        nudge(&mut a, Vec3::X, Vec3::X * 0.2);
        assert!(a.divide());
        nudge(&mut a, Vec3::Y, Vec3::Y * 0.1);
        assert!(a.divide());
        nudge(&mut a, Vec3::Z, Vec3::Z * 0.05);
        a.set_active(1);
        let b = Multires::new(sphere(6, 0.5), 1234);
        (a, b)
    }

    fn bytes_of(tools: &[(&str, bool, &Packed)], active: usize) -> Vec<u8> {
        write_to(Vec::new(), tools, active).unwrap()
    }

    #[test]
    fn projects_round_trip_byte_for_byte_and_rebuild_the_same_levels() {
        let (a, b) = sample_stacks();
        let (pa, pb) = (a.pack_copy(), b.pack_copy());
        let bytes = bytes_of(&[("Body", true, &pa), ("Eye", false, &pb)], 0);
        let project = read_from(&bytes[..], bytes.len() as u64).expect("reads back");
        assert_eq!(project.active, 0);
        assert_eq!(project.tools.len(), 2);
        assert_eq!((project.tools[0].name.as_str(), project.tools[0].visible), ("Body", true));
        assert_eq!((project.tools[1].name.as_str(), project.tools[1].visible), ("Eye", false));
        let again: Vec<(&str, bool, &Packed)> =
            project.tools.iter().map(|t| (t.name.as_str(), t.visible, &t.packed)).collect();
        assert_eq!(bytes_of(&again, 0), bytes, "the format is deterministic and lossless");

        let back = project.tools.into_iter().next().unwrap().packed.try_unpack().expect("valid");
        let reference = pa.unpack();
        assert_eq!(back.count(), 3);
        assert_eq!(back.active(), 1);
        for l in 0..3 {
            assert_eq!(back.level_mesh(l).positions, reference.level_mesh(l).positions, "level {l}");
            assert_eq!(back.level_mesh(l).indices, reference.level_mesh(l).indices);
        }
    }

    #[test]
    fn truncated_files_are_refused() {
        let (a, b) = sample_stacks();
        let (pa, pb) = (a.pack_copy(), b.pack_copy());
        let bytes = bytes_of(&[("Body", true, &pa), ("Eye", true, &pb)], 1);
        for cut in [0, 4, 8, 12, 20, 100, bytes.len() / 3, bytes.len() / 2, bytes.len() - 9, bytes.len() - 1] {
            let r = read_from(&bytes[..cut], cut as u64);
            assert!(r.is_err(), "a file cut at {cut} of {} bytes was accepted", bytes.len());
        }
        let mut longer = bytes.clone();
        longer.push(0);
        assert!(read_from(&longer[..], longer.len() as u64).is_err());
        assert!(read_from(&b"PK\x03\x04 not a project"[..], 21).is_err());
    }

    #[test]
    fn corrupt_files_never_crash() {
        let (a, b) = sample_stacks();
        let (pa, pb) = (a.pack_copy(), b.pack_copy());
        let bytes = bytes_of(&[("Body", true, &pa), ("Eye", true, &pb)], 0);
        // Silence the panic messages that the rebuild guard turns into errors.
        let hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let mut state = 0x2545_f491_4f6c_dd1du64;
        let mut refused = 0;
        for _ in 0..300 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let mut bad = bytes.clone();
            let at = (state % bad.len() as u64) as usize;
            bad[at] ^= (state >> 32) as u8 | 1;
            match read_from(&bad[..], bad.len() as u64) {
                Err(_) => refused += 1,
                Ok(p) => {
                    for t in p.tools {
                        if t.packed.try_unpack().is_err() {
                            refused += 1;
                        }
                    }
                }
            }
        }
        std::panic::set_hook(hook);
        // Most flips land in positions or offsets, which are any float; the rest must be
        // caught, and nothing may panic out of here.
        assert!(refused > 0);
    }

    #[test]
    fn targeted_corruptions_are_reported() {
        let mr = Multires::new(sphere(6, 1.0), 99);
        let p = mr.pack_copy();
        let bytes = bytes_of(&[("A", true, &p)], 0);
        // Header (8 + 4 + 4 + 4), name (8 + 1), visible (1), active (4), budget (8), then
        // the positions block: count (8) + data, then the index block.
        let n_pos = mr.mesh().vertex_count();
        let idx_data = 8 + 4 + 4 + 4 + 8 + 1 + 1 + 4 + 8 + 8 + n_pos * 12 + 8;
        let mut bad = bytes.clone();
        bad[idx_data..idx_data + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        let project = read_from(&bad[..], bad.len() as u64).expect("sizes are still fine");
        let err = project.tools.into_iter().next().unwrap().packed.try_unpack().err();
        assert!(err.is_some_and(|e| e.contains("missing vertices")));
        let mut wrong_version = bytes.clone();
        wrong_version[8] = (VERSION + 1) as u8;
        assert!(read_from(&wrong_version[..], bytes.len() as u64).is_err_and(|e| e.contains("version")));
    }

    #[test]
    fn version_1_files_open_and_version_3_keeps_groups_and_visibility() {
        let mut a = Multires::new(sphere(8, 1.0), usize::MAX);
        assert!(a.divide());
        let n = a.mesh().triangle_count();
        a.set_groups(1, (0..n).map(|t| (t % 4) as u16).collect());
        a.set_hidden(1, (0..n).map(|t| (t % 9 == 0) as u8).collect());
        let p = a.pack_copy();
        // Version 1: the same stack, no polygroups or visibility.
        let v1 = write_version(Vec::new(), &[("Old", true, &p)], 0, 1).unwrap();
        let project = read_from(&v1[..], v1.len() as u64).expect("version 1 opens");
        let old = project.tools.into_iter().next().unwrap().packed.try_unpack().unwrap();
        assert_eq!(old.level_mesh(1).positions, a.level_mesh(1).positions);
        assert!(old.marks().iter().all(|m| m.groups.lens.is_empty() && m.hidden.is_empty()));
        // Version 3: both come back on every level.
        let v3 = bytes_of(&[("New", true, &p)], 0);
        let project = read_from(&v3[..], v3.len() as u64).unwrap();
        let back = project.tools.into_iter().next().unwrap().packed.try_unpack().unwrap();
        assert_eq!(back.marks(), a.marks());
        // A run table that does not cover its level is refused, not trusted.
        let mut bad = p.clone();
        let mut marks = a.marks();
        marks[1].hidden[0] += 1;
        bad.set_marks_for_test(marks);
        assert!(bad.try_unpack().is_err());
    }

    #[test]
    fn uvs_round_trip_from_version_7_and_version_6_files_open_without() {
        let mut a = Multires::new(sphere(8, 1.0), usize::MAX);
        let n = a.base_mesh().triangle_count();
        let uvs: Vec<[glam::Vec2; 3]> = (0..n).map(|t| {
            let f = t as f32 / n as f32;
            [glam::Vec2::new(f, 0.1), glam::Vec2::new(f, 0.5), glam::Vec2::new(f * 0.5, 0.9)]
        }).collect();
        a.set_uvs(uvs.clone());
        assert!(a.divide(), "levels above keep the base's UVs");
        let p = a.pack_copy();
        let bytes = bytes_of(&[("Mapped", true, &p)], 0);
        let project = read_from(&bytes[..], bytes.len() as u64).expect("reads back");
        let again: Vec<(&str, bool, &Packed)> = project.tools.iter().map(|t| (t.name.as_str(), t.visible, &t.packed)).collect();
        assert_eq!(bytes_of(&again, 0), bytes);
        let back = project.tools.into_iter().next().unwrap().packed.try_unpack().unwrap();
        assert_eq!(back.uvs(), &uvs[..]);
        // Version 6: no UVs stored, the rest opens.
        let v6 = write_version(Vec::new(), &[("Old", true, &p)], 0, 6).unwrap();
        let project = read_from(&v6[..], v6.len() as u64).expect("version 6 opens");
        let old = project.tools.into_iter().next().unwrap().packed.try_unpack().unwrap();
        assert!(old.uvs().is_empty());
        assert_eq!(old.level_mesh(1).positions, a.level_mesh(1).positions);
        // UVs for the wrong number of triangles are refused.
        let mut wrong = Multires::new(sphere(6, 1.0), usize::MAX);
        let m = wrong.base_mesh().triangle_count();
        wrong.set_uvs(vec![[glam::Vec2::ZERO; 3]; m]);
        let mut bytes = write_version(Vec::new(), &[("Wrong", true, &wrong.pack_copy())], 0, 12).unwrap();
        // The UV count is the u64 right before the UV data, which the crease count (a u32,
        // 0), the frozen flag (a u8, 0) and the Dynamic Subdivision and ZSphere flags (a u8,
        // 0, each) follow at the end of the subtool, then the reference and Spotlight
        // flags (a u8, 0, each) of the project.
        let at = bytes.len() - END.len() - 2 - 1 - 1 - 1 - 4 - m * 24 - 8;
        assert_eq!(u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap()), m as u64);
        bytes.drain(at + 8..at + 8 + 24);
        bytes[at..at + 8].copy_from_slice(&((m - 1) as u64).to_le_bytes());
        assert!(read_from(&bytes[..], bytes.len() as u64).is_err());
    }

    #[test]
    fn dynamic_subdivision_round_trips_and_version_9_opens_without() {
        let a = Multires::new(sphere(6, 1.0), usize::MAX);
        let p = a.pack_copy();
        let d = crate::dynamic::Settings { smooth: 3, flat: 1, qgrid: 2, thickness: 0.05 };
        let extras = [Extras { dynamic: Some(d), ..Default::default() }];
        let bytes = write_full(Vec::new(), &[("Dyn", true, &p)], &extras, 0, VERSION, &Pictures::default()).unwrap();
        let project = read_from(&bytes[..], bytes.len() as u64).expect("reads back");
        assert_eq!(project.tools[0].dynamic, Some(d));
        let v9 = write_full(Vec::new(), &[("Old", true, &p)], &extras, 0, 9, &Pictures::default()).unwrap();
        let project = read_from(&v9[..], v9.len() as u64).expect("version 9 opens");
        assert_eq!(project.tools[0].dynamic, None);
    }

    #[test]
    fn the_reference_image_and_spotlight_round_trip_from_version_12_and_version_11_opens_without() {
        use crate::reference::{Pose, View};
        let a = Multires::new(sphere(6, 1.0), usize::MAX);
        let p = a.pack_copy();
        let png = {
            let mut out = std::io::Cursor::new(Vec::new());
            image::RgbaImage::from_pixel(3, 2, image::Rgba([10, 200, 30, 255])).write_to(&mut out, image::ImageFormat::Png).unwrap();
            std::sync::Arc::new(out.into_inner())
        };
        let side = SavedReference {
            name: "sheet.png".into(),
            view: View::Side,
            opacity: 0.35,
            size: 4.5,
            locked: true,
            shown: true,
            pose: Pose { center: Vec3::new(-1.2, 0.1, 0.0), right: -Vec3::Z, up: Vec3::Y },
            image: png.clone(),
        };
        let back = SavedReference {
            name: "back.png".into(),
            view: View::Back,
            opacity: 0.6,
            size: 3.0,
            locked: false,
            shown: false,
            pose: Pose { center: Vec3::new(0.0, 0.0, 1.1), right: -Vec3::X, up: Vec3::Y },
            image: png.clone(),
        };
        let pictures = Pictures {
            references: vec![side.clone(), back],
            spotlight: Some(SavedSpotlight {
                name: "photo.jpg".into(),
                place: crate::spotlight::Placement { center: glam::Vec2::new(0.3, 0.7), scale: 0.8, angle: 0.4, opacity: 0.9 },
                shown: true,
                edit: false,
                paint_through: true,
                image: png.clone(),
            }),
        };
        let bytes = write_pictures(Vec::new(), &[("A", true, &p)], &[], 0, &pictures).unwrap();
        let project = read_from(&bytes[..], bytes.len() as u64).expect("reads back");
        assert_eq!(project.pictures, pictures);
        // The pictures decode again.
        let pic = crate::spotlight::Picture::decode(project.pictures.references[0].image.to_vec()).unwrap();
        assert_eq!((pic.width, pic.height, pic.rgba[0]), (3, 2, [10, 200, 30, 255]));
        // Without pictures, the project says so.
        let plain = write_to(Vec::new(), &[("A", true, &p)], 0).unwrap();
        assert_eq!(read_from(&plain[..], plain.len() as u64).unwrap().pictures, Pictures::default());
        // Version 11 has no trailer, and still opens.
        let v11 = write_full(Vec::new(), &[("Old", true, &p)], &[], 0, 11, &pictures).unwrap();
        let project = read_from(&v11[..], v11.len() as u64).expect("version 11 opens");
        assert_eq!(project.pictures, Pictures::default());
        assert!(project.tools[0].packed.clone().try_unpack().is_ok());
        // Version 13 keeps the first reference only.
        let v13 = write_full(Vec::new(), &[("Old", true, &p)], &[], 0, 13, &pictures).unwrap();
        let project = read_from(&v13[..], v13.len() as u64).expect("version 13 opens");
        assert_eq!(project.pictures.references, vec![side]);
        assert!(project.pictures.spotlight.is_some());
        // A plane whose axes are not perpendicular, or a picture longer than the file, is
        // refused.
        let mut bad = pictures.clone();
        bad.references[1].pose.up = Vec3::new(0.7, 0.7, 0.0);
        let bytes = write_pictures(Vec::new(), &[("A", true, &p)], &[], 0, &bad).unwrap();
        assert!(read_from(&bytes[..], bytes.len() as u64).is_err());
        let mut cut = write_pictures(Vec::new(), &[("A", true, &p)], &[], 0, &pictures).unwrap();
        cut.truncate(cut.len() - END.len() - 3);
        assert!(read_from(&cut[..], cut.len() as u64).is_err());
    }

    #[test]
    fn zsphere_trees_round_trip_and_broken_trees_are_refused() {
        let mut tree = crate::zsphere::Tree::default();
        let a = tree.add(0, glam::Vec3::new(0.6, 0.0, 0.0), 0.3);
        tree.add(a, glam::Vec3::new(1.1, 0.2, 0.0), 0.2);
        tree.spheres[2].roundness = 0.0;
        let mut doc = Multires::new(tree.display(), usize::MAX);
        doc.zspheres = Some(tree.clone());
        let bytes = bytes_of(&[("ZSphere", true, &doc.pack_copy())], 0);
        let project = read_from(&bytes[..], bytes.len() as u64).expect("reads back");
        assert_eq!(project.tools[0].packed.zspheres(), Some(&tree));
        let back = project.tools.into_iter().next().unwrap().packed.try_unpack().unwrap();
        assert_eq!(back.zspheres.as_ref(), Some(&tree));
        // A parent after its child is refused.
        let mut bad = tree.clone();
        bad.spheres[1].parent = 2;
        doc.zspheres = Some(bad);
        let bytes = bytes_of(&[("Bad", true, &doc.pack_copy())], 0);
        assert!(read_from(&bytes[..], bytes.len() as u64).is_err());
    }
}
