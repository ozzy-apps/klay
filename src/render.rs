//! Klay's window renderer: the swapchain, the sculpt mesh renderer (`klay_core::mesh_render`,
//! shared with Inca) drawing into each frame, and the egui overlay over it, plus frame
//! captures for the self-tests and Document › Snapshot.

pub use klay_core::mesh_render::*;
use std::ops::{Deref, DerefMut};
use std::sync::Arc;
use winit::window::Window;

pub struct Gfx {
    surface: wgpu::Surface<'static>,
    pub config: wgpu::SurfaceConfiguration,
    /// The mesh renderer; `Gfx` derefs to it.
    pub renderer: MeshRenderer,
    pub egui_renderer: egui_wgpu::Renderer,
    pub adapter_name: String,
    /// Pixels (physical) to read back from the next presented frame (self-tests), and
    /// their RGBA once it is drawn.
    pub capture: Vec<[u32; 2]>,
    pub captured: Vec<[u8; 4]>,
    /// Document › Snapshot: a rectangle (x, y, width, height, physical pixels) of the next
    /// frame to copy before the interface is drawn over it, and its RGBA once drawn.
    pub snapshot: Option<[u32; 4]>,
    /// `--snapshot-ui`: copy the snapshot after the interface is drawn instead of before.
    pub snapshot_ui: bool,
    pub snapshot_image: Option<(u32, u32, Vec<u8>)>,
}

impl Deref for Gfx {
    type Target = MeshRenderer;
    fn deref(&self) -> &MeshRenderer {
        &self.renderer
    }
}

impl DerefMut for Gfx {
    fn deref_mut(&mut self) -> &mut MeshRenderer {
        &mut self.renderer
    }
}

impl Gfx {
    pub fn new(window: Arc<Window>, vsync: bool) -> Self {
        let instance = wgpu::Instance::new(
            wgpu::InstanceDescriptor {
                backends: wgpu::Backends::VULKAN | wgpu::Backends::GL,
                ..wgpu::InstanceDescriptor::new_with_display_handle(Box::new(window.clone()))
            }
            .with_env(),
        );
        let surface = instance
            .create_surface(window.clone())
            .expect("create surface");
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            ..Default::default()
        }))
        .expect("no compatible GPU adapter");
        let info = adapter.get_info();
        let adapter_name = format!("{} ({:?})", info.name, info.backend);
        log::info!("adapter: {adapter_name}");

        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("klay"),
            // PRIMITIVE_INDEX: the polygroup pass; INDIRECT_FIRST_INSTANCE lets it work under
            // GPU culling; 64-bit atomics: point splats (ALL_OPS lets them skip a lost write).
            required_features: wanted_features(adapter.features()),
            required_limits: adapter.limits(),
            ..Default::default()
        }))
        .expect("request device");
        // A GPU error (most often memory running out under a huge mesh) is logged and
        // reported, not fatal: wgpu's default handler panics.
        catch_gpu_errors(&device);

        let size = window.inner_size();
        let caps = surface.get_capabilities(&adapter);
        // egui prefers a non-sRGB swapchain; the mesh shader applies gamma itself.
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| !f.is_srgb())
            .unwrap_or(caps.formats[0]);
        let mut config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .expect("surface unsupported");
        config.format = format;
        // `--selftest-materials` reads pixels of a presented frame back.
        if caps.usages.contains(wgpu::TextureUsages::COPY_SRC) {
            config.usage |= wgpu::TextureUsages::COPY_SRC;
        }
        config.present_mode = if vsync {
            wgpu::PresentMode::AutoVsync
        } else {
            wgpu::PresentMode::AutoNoVsync
        };
        surface.configure(&device, &config);

        let msaa = {
            let off = std::env::var("KLAY_MSAA").is_ok_and(|v| v.trim() == "1");
            if !off && msaa_supported(&adapter, config.format) { 4 } else { 1 }
        };
        let mut renderer = MeshRenderer::new(
            device.clone(),
            queue,
            Setup {
                format: config.format,
                width: config.width,
                height: config.height,
                msaa,
                indirect_execution: adapter.get_downlevel_capabilities().flags.contains(wgpu::DownlevelFlags::INDIRECT_EXECUTION),
            },
        );
        let b = crate::workspace::BACKGROUND;
        renderer.background = wgpu::Color { r: b.r() as f64 / 255.0, g: b.g() as f64 / 255.0, b: b.b() as f64 / 255.0, a: 1.0 };
        let egui_renderer = egui_wgpu::Renderer::new(
            &device,
            config.format,
            egui_wgpu::RendererOptions {
                msaa_samples: 1,
                depth_stencil_format: None,
                ..Default::default()
            },
        );
        Self {
            surface,
            config,
            renderer,
            egui_renderer,
            adapter_name,
            capture: Vec::new(),
            captured: Vec::new(),
            snapshot: None,
            snapshot_ui: false,
            snapshot_image: None,
        }
    }

    /// Whether the GPU reported an error since the last call.
    pub fn take_gpu_error() -> bool {
        MeshRenderer::take_gpu_error()
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.renderer.device, &self.config);
        self.renderer.resize(width, height);
    }

    /// Draw a frame: the model, then the interface, and present it.
    pub fn render(
        &mut self,
        uniforms: &Uniforms,
        parked: &[(u64, u32)],
        polyframe: bool,
        paint_jobs: &[egui::ClippedPrimitive],
        mut textures_delta: egui::TexturesDelta,
        pixels_per_point: f32,
    ) {
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f)
            | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.renderer.device, &self.config);
                return;
            }
            _ => return,
        };
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("frame"),
            });
        self.renderer.encode(&mut encoder, &view, uniforms, parked, polyframe);

        // Document › Snapshot: the canvas as drawn, before the interface goes over it.
        let mut snapshot = if self.snapshot_ui { None } else { self.copy_snapshot(&mut encoder, &frame.texture) };

        // egui pass.
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [self.config.width, self.config.height],
            pixels_per_point,
        };
        for (id, deltas) in textures_delta.set.drain() {
            for delta in deltas {
                self.egui_renderer
                    .update_texture(&self.renderer.device, &self.renderer.queue, id, &delta);
            }
        }
        let egui_cmds = self.egui_renderer.update_buffers(
            &self.renderer.device,
            &self.renderer.queue,
            &mut encoder,
            paint_jobs,
            &screen,
        );
        {
            let mut pass = encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("egui"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    ..Default::default()
                })
                .forget_lifetime();
            self.egui_renderer.render(&mut pass, paint_jobs, &screen);
        }
        let capture = self.copy_capture(&mut encoder, &frame.texture);
        if self.snapshot_ui {
            snapshot = self.copy_snapshot(&mut encoder, &frame.texture);
        }
        self.queue.submit(
            egui_cmds
                .into_iter()
                .chain(std::iter::once(encoder.finish())),
        );
        self.renderer.after_submit();
        if let Some(buffer) = capture {
            self.read_capture(&buffer);
        }
        if let Some((buffer, w, h)) = snapshot {
            self.read_snapshot(&buffer, w, h);
        }
        self.queue.present(frame);
        for id in textures_delta.free.drain() {
            self.egui_renderer.free_texture(&id);
        }
    }

    /// Copy the pixels asked for in `capture` from the finished frame (self-tests): one
    /// pixel per 256-byte row, the copy alignment.
    fn copy_capture(&self, encoder: &mut wgpu::CommandEncoder, texture: &wgpu::Texture) -> Option<wgpu::Buffer> {
        if self.capture.is_empty() || !self.config.usage.contains(wgpu::TextureUsages::COPY_SRC) {
            return None;
        }
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("frame capture"),
            size: self.capture.len() as u64 * 256,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        for (k, &[x, y]) in self.capture.iter().enumerate() {
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: x.min(self.config.width - 1),
                        y: y.min(self.config.height - 1),
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: &buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: k as u64 * 256,
                        bytes_per_row: Some(256),
                        rows_per_image: Some(1),
                    },
                },
                wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            );
        }
        Some(buffer)
    }

    fn copy_snapshot(&mut self, encoder: &mut wgpu::CommandEncoder, texture: &wgpu::Texture) -> Option<(wgpu::Buffer, u32, u32)> {
        let [x, y, w, h] = self.snapshot.take()?;
        if !self.config.usage.contains(wgpu::TextureUsages::COPY_SRC) {
            return None;
        }
        let x = x.min(self.config.width - 1);
        let y = y.min(self.config.height - 1);
        let (w, h) = (w.clamp(1, self.config.width - x), h.clamp(1, self.config.height - y));
        let row = (w * 4).div_ceil(256) * 256;
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("snapshot"),
            size: row as u64 * h as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { texture, mip_level: 0, origin: wgpu::Origin3d { x, y, z: 0 }, aspect: wgpu::TextureAspect::All },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(h) },
            },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        Some((buffer, w, h))
    }

    fn read_snapshot(&mut self, buffer: &wgpu::Buffer, w: u32, h: u32) {
        buffer.map_async(wgpu::MapMode::Read, .., |_| {});
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        let bgra = matches!(self.config.format, wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb);
        let row = ((w * 4).div_ceil(256) * 256) as usize;
        if let Ok(view) = buffer.get_mapped_range(..) {
            let mut rgba = Vec::with_capacity((w * h * 4) as usize);
            for line in view.chunks(row).take(h as usize) {
                for p in line[..w as usize * 4].chunks(4) {
                    rgba.extend_from_slice(&if bgra { [p[2], p[1], p[0], 255] } else { [p[0], p[1], p[2], 255] });
                }
            }
            self.snapshot_image = Some((w, h, rgba));
        }
        buffer.unmap();
    }

    fn read_capture(&mut self, buffer: &wgpu::Buffer) {
        buffer.map_async(wgpu::MapMode::Read, .., |_| {});
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        let bgra = matches!(self.config.format, wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb);
        if let Ok(view) = buffer.get_mapped_range(..) {
            self.captured = view
                .chunks(256)
                .map(|p| if bgra { [p[2], p[1], p[0], p[3]] } else { [p[0], p[1], p[2], p[3]] })
                .collect();
        }
        buffer.unmap();
        self.capture.clear();
    }
}
