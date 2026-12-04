//! Klay's renderer with no window, hosted the way Inca's viewport hosts it: the host makes
//! the GPU device and its own multisampled colour and depth targets, a [`Session`] sculpts,
//! and [`MeshRenderer::encode_to`] draws the model into the host's targets. The frame is
//! written to a PNG.
//!
//!     cargo run -p klay-core --features render --example offscreen_render --release -- out.png

use glam::Vec2;
use klay_core::{
    camera::Camera,
    mesh::SculptMesh,
    mesh_render::{self, MeshRenderer, Setup, Target, Uniforms, DEPTH_FORMAT},
    primitive::Primitive,
    sculpt::{Brush, BrushKind, StampSettings, SPACING},
    session::{Session, StrokeSettings, View},
};

const W: u32 = 960;
const H: u32 = 720;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

fn main() {
    let out = std::env::args().nth(1).unwrap_or_else(|| "klay-offscreen.png".into());

    // The host's device: no surface. The renderer's optional features and the adapter's own
    // limits (dense meshes need large storage buffers).
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor { backends: wgpu::Backends::VULKAN | wgpu::Backends::GL, ..wgpu::InstanceDescriptor::new_without_display_handle() }.with_env());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, ..Default::default() })).expect("no GPU adapter");
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("host"),
        required_features: mesh_render::wanted_features(adapter.features()),
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .expect("request device");
    mesh_render::catch_gpu_errors(&device);
    let msaa = if mesh_render::msaa_supported(&adapter, FORMAT) { 4 } else { 1 };
    println!("adapter: {}, msaa {msaa}", adapter.get_info().name);

    // The host's targets.
    let target = |label, format, samples, usage| {
        device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: W, height: H, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: samples,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
    };
    let resolved = target("frame", FORMAT, 1, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC);
    let resolved_view = resolved.create_view(&Default::default());
    let colour = (msaa > 1).then(|| target("msaa colour", FORMAT, msaa, wgpu::TextureUsages::RENDER_ATTACHMENT).create_view(&Default::default()));
    let depth = target("depth", DEPTH_FORMAT, msaa, wgpu::TextureUsages::RENDER_ATTACHMENT).create_view(&Default::default());

    // A sculpted sphere.
    let (p, i) = Primitive::Sphere.build(192, 1.0);
    let mut session = Session::new(SculptMesh::from_raw(p, i), "Sphere 1".into(), 64_000_000);
    let camera = Camera { yaw: 0.35, pitch: 0.2, aspect: W as f32 / H as f32, ..Camera::new() };
    let view = View { camera: &camera, size: Vec2::new(W as f32, H as f32), origin: Vec2::ZERO };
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
    for (kind, y, radius) in [(BrushKind::ClayBuildup, 300.0, 0.16), (BrushKind::DamStandard, 420.0, 0.08)] {
        let brush = Brush { kind, radius, strength: 0.8, ..Brush::default() };
        session.stroke_begin(&view, Vec2::new(380.0, y), brush, brush, settings.clone());
        for k in 1..=50 {
            session.stroke_move(&view, Vec2::new(380.0 + k as f32 * 2.0, y + (k as f32 * 0.2).sin() * 30.0), brush);
        }
        session.stroke_end();
    }
    println!("sculpted: {} vertices, history {:?}", session.mesh().vertex_count(), session.history.names().0);

    // The renderer, drawing into the host's targets.
    let mut renderer = MeshRenderer::new(device.clone(), queue.clone(), Setup { format: FORMAT, width: W, height: H, msaa, indirect_execution: adapter.get_downlevel_capabilities().flags.contains(wgpu::DownlevelFlags::INDIRECT_EXECUTION) });
    assert!(renderer.show_level(session.doc.mesh_mut(), 0), "the level fits on the GPU");
    renderer.upload_dirty(session.doc.mesh_mut(), false);
    let uniforms = Uniforms::for_view(&camera, [0.0, 0.0, W as f32, H as f32], klay_core::matcap::FIRST + 1);
    let mut encoder = device.create_command_encoder(&Default::default());
    let (colour_view, resolve) = match &colour {
        Some(c) => (c, Some(&resolved_view)),
        None => (&resolved_view, None),
    };
    renderer.encode_to(&mut encoder, Target { colour: colour_view, resolve, depth: &depth, clear: true, store_depth: true }, &uniforms, &[], false);

    // Read the frame back.
    let row = (W * 4).div_ceil(256) * 256;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor { label: Some("readback"), size: (row * H) as u64, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
    encoder.copy_texture_to_buffer(
        resolved.as_image_copy(),
        wgpu::TexelCopyBufferInfo { buffer: &buffer, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(H) } },
        wgpu::Extent3d { width: W, height: H, depth_or_array_layers: 1 },
    );
    queue.submit([encoder.finish()]);
    renderer.after_submit();
    buffer.map_async(wgpu::MapMode::Read, .., |_| {});
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    let data = buffer.get_mapped_range(..).expect("mapped");
    let mut rgba = Vec::with_capacity((W * H * 4) as usize);
    for line in data.chunks(row as usize).take(H as usize) {
        rgba.extend_from_slice(&line[..(W * 4) as usize]);
    }
    let lit = rgba.chunks(4).filter(|p| p[0].abs_diff(p[1]) > 8 || p[0] > 120).count();
    image::RgbaImage::from_raw(W, H, rgba).expect("frame").save(&out).expect("write png");
    println!("wrote {out}: {W} × {H}, {lit} model pixels, GPU error: {}", MeshRenderer::take_gpu_error());
    assert!(lit > 10_000, "the model is in the frame");
}
