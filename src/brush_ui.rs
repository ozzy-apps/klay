//! Brush catalog, image pickers and the compact Space palette.
use super::*;
use crate::brush_asset::{BrushImage, Pattern};
use crate::brush_preset::{self, Preset};
use crate::sculpt::StampSettings;
use std::sync::mpsc::{self, Receiver};

#[derive(Clone, Copy, PartialEq)]
enum BrushGroup {
    All,
    Sculpt,
    Mask,
    Detail,
    Clip,
    Curve,
}
impl BrushGroup {
    const ALL: [Self; 6] = [
        Self::All,
        Self::Sculpt,
        Self::Mask,
        Self::Detail,
        Self::Clip,
        Self::Curve,
    ];
    fn accepts(self, k: BrushKind) -> bool {
        match self {
            Self::All => true,
            Self::Mask => k.is_mask(),
            Self::Detail => k.is_detail(),
            Self::Clip => k.is_gesture(),
            Self::Curve => k.is_insert() || k.is_imm() || k.is_zmodeler(),
            Self::Sculpt => !k.is_mask() && !k.is_detail() && !k.is_insert() && !k.is_imm() && !k.is_zmodeler() && !k.is_gesture(),
        }
    }
}

pub(super) struct BrushUi {
    library: crate::asset_library::Library,
    recent: Vec<BrushKind>,
    catalog: Option<Pos2>,
    /// ZBrush brush keys: the first letter typed in the catalog, waiting for the second.
    code: Option<char>,
    /// The catalog was opened this frame: the B that opened it is not a code letter.
    code_fresh: bool,
    filter: Option<char>,
    group: BrushGroup,
    search: String,
    palette_masks: bool,
    last_sculpt: BrushKind,
    preview: Option<BrushKind>,
    images: HashMap<(u64, bool), TextureHandle>,
    import: Option<Receiver<(bool, Result<Option<Pattern>, String>)>>,
    path_dialog: Option<bool>,
    path: String,
    save_preset: Option<SavePreset>,
    active_preset: Option<(BrushKind, String)>,
}

struct SavePreset {
    name: String,
    focus: bool,
    replace: bool,
    error: Option<String>,
}

impl BrushUi {
    pub(super) fn new(path: PathBuf) -> Self {
        Self {
            library: crate::asset_library::Library::load(path),
            recent: vec![
                BrushKind::Draw,
                BrushKind::DamStandard,
                BrushKind::ClayBuildup,
                BrushKind::Grab,
                BrushKind::Smooth,
                BrushKind::Pinch,
            ],
            catalog: None,
            code: None,
            code_fresh: false,
            filter: None,
            group: BrushGroup::All,
            search: String::new(),
            palette_masks: false,
            last_sculpt: BrushKind::Draw,
            preview: None,
            images: HashMap::new(),
            import: None,
            path_dialog: None,
            path: String::new(),
            save_preset: None,
            active_preset: None,
        }
    }
    pub(super) fn settings(&self) -> StampSettings {
        self.library.settings.clone()
    }
}

/// The Draw settings each brush keeps for itself (ZBrush: every Draw palette setting but
/// Draw Size is stored per brush; Draw Size is shared).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct DrawSettings {
    /// Z Intensity.
    pub strength: f32,
    pub focal_shift: f32,
    pub rgb_intensity: f32,
    /// Zsub.
    pub subtract: bool,
}

impl DrawSettings {
    /// A brush's settings before it is first changed: ZBrush starts Smooth and the mask
    /// brushes at full intensity; Klay's other brushes start at half.
    pub fn default_for(kind: BrushKind) -> Self {
        let full = kind.is_mask() || matches!(kind, BrushKind::Smooth | BrushKind::SmoothValleys | BrushKind::SmoothPeaks);
        let b = Brush::default();
        Self {
            strength: if full { 1.0 } else { b.strength },
            focal_shift: b.focal_shift,
            rgb_intensity: b.rgb_intensity,
            subtract: false,
        }
    }
}

/// What the brush panels showed before a held modifier swapped in the brush it strokes
/// with (see [`Workspace::held_brush`]).
pub(super) struct HeldBrush {
    kind: BrushKind,
    shown: BrushKind,
    sculpt: bool,
    paint: bool,
    masks: bool,
}

impl Workspace {
    /// ZBrush shows the brush a held modifier strokes with: the panels show `held_brush`
    /// (the Ctrl mask brush, Smooth for Shift) for this frame instead of the brush.
    pub(super) fn begin_held_brush(&mut self, brush: &mut Brush) -> Option<HeldBrush> {
        let shown = self.held_brush.filter(|&k| k != brush.kind)?;
        let held = HeldBrush { kind: brush.kind, shown, sculpt: brush.sculpt, paint: brush.paint, masks: self.brush_ui.palette_masks };
        // The sliders show and change the held brush's own settings.
        self.store_settings(brush);
        self.load_settings(brush, shown);
        brush.kind = shown;
        brush.sculpt = !shown.is_mask();
        brush.paint = false;
        self.brush_ui.palette_masks = shown.is_mask();
        Some(held)
    }

    /// Put the brush back after the frame. A brush picked meanwhile stays the brush,
    /// except a mask brush: it becomes the Ctrl mask brush (as in ZBrush) and the brush
    /// stays what it was.
    pub(super) fn end_held_brush(&mut self, brush: &mut Brush, held: Option<HeldBrush>) {
        let Some(h) = held else {
            return;
        };
        if brush.kind != h.shown && !brush.kind.is_mask() {
            // Picked meanwhile: `select_brush` kept the held brush's settings and loaded
            // the new brush's; the brush's own were kept when it was swapped out.
            return;
        }
        self.store_settings(brush);
        self.load_settings(brush, h.kind);
        brush.kind = h.kind;
        brush.sculpt = h.sculpt;
        brush.paint = h.paint;
        self.brush_ui.palette_masks = h.masks;
    }

    pub fn brush_catalog_open(&self) -> bool {
        self.brush_ui.catalog.is_some()
            || self.brush_ui.path_dialog.is_some()
            || self.brush_ui.import.is_some()
    }

    pub fn open_brush_catalog(&mut self, pos: Pos2) {
        if self.about_open {
            return;
        }
        self.brush_ui.catalog = Some(pos);
        self.brush_ui.code = None;
        self.brush_ui.code_fresh = true;
        self.brush_ui.filter = None;
        self.brush_ui.search.clear();
        self.brush_ui.group = if self.brush_ui.palette_masks {
            BrushGroup::Mask
        } else {
            BrushGroup::All
        };
        self.brush_ui.preview = if self.brush_ui.palette_masks {
            Some(self.mask_brush)
        } else {
            None
        };
        self.dropdown = None;
        self.popup = None;
    }

    pub(super) fn choose_brush(&mut self, m: &mut Model<'_>, kind: BrushKind) {
        self.select_brush(m.brush, kind);
    }

    /// The settings `kind` strokes with: the live ones when it is the brush in use.
    pub fn settings_of(&self, brush: &Brush, kind: BrushKind) -> DrawSettings {
        if kind == brush.kind {
            DrawSettings { strength: brush.strength, focal_shift: brush.focal_shift, rgb_intensity: brush.rgb_intensity, subtract: self.subtract }
        } else {
            self.draw_settings.get(&kind).copied().unwrap_or_else(|| DrawSettings::default_for(kind))
        }
    }

    /// `brush` as `kind` with that brush's own settings, sharing Draw Size, colour and
    /// stroke modes (Shift's Smooth, the Ctrl mask brush).
    pub fn brush_for(&self, brush: &Brush, kind: BrushKind) -> Brush {
        let s = self.settings_of(brush, kind);
        Brush { kind, strength: s.strength, focal_shift: s.focal_shift, rgb_intensity: s.rgb_intensity, ..*brush }
    }

    /// Keep the live settings as the brush's own.
    fn store_settings(&mut self, brush: &Brush) {
        let s = self.settings_of(brush, brush.kind);
        self.draw_settings.insert(brush.kind, s);
    }

    /// Make `kind`'s own settings the live ones.
    fn load_settings(&mut self, brush: &mut Brush, kind: BrushKind) {
        let s = self.draw_settings.get(&kind).copied().unwrap_or_else(|| DrawSettings::default_for(kind));
        brush.strength = s.strength;
        brush.focal_shift = s.focal_shift;
        brush.rgb_intensity = s.rgb_intensity;
        self.subtract = s.subtract;
    }

    pub fn select_brush(&mut self, brush: &mut Brush, kind: BrushKind) {
        self.brush_ui.active_preset = None;
        // Z Intensity, Focal Shift, RGB Intensity and Zadd / Zsub follow the brush.
        if kind != brush.kind {
            self.store_settings(brush);
            self.load_settings(brush, kind);
        }
        let was_special = brush.kind == BrushKind::Paint
            || brush.kind.is_mask()
            || brush.kind.is_gesture();
        brush.kind = kind;
        self.brush_ui.palette_masks = kind.is_mask();
        if !kind.is_mask() {
            self.brush_ui.last_sculpt = kind;
        }
        if kind.is_mask() {
            self.mask_brush = kind;
            brush.sculpt = false;
            brush.paint = false;
            self.mode = Mode::Draw;
        } else if kind.is_gesture() {
            // Picking one also makes it the Ctrl + Shift tool, as in ZBrush.
            self.gesture_tool = kind;
            brush.sculpt = true;
            brush.paint = false;
            self.mode = Mode::Draw;
        } else if kind == BrushKind::Paint {
            brush.sculpt = false;
            brush.paint = true;
        } else if was_special {
            brush.sculpt = true;
            brush.paint = false;
        }
        self.brush_ui.recent.retain(|k| *k != kind);
        self.brush_ui.recent.insert(0, kind);
        self.brush_ui.recent.truncate(6);
    }

    pub(super) fn brush_display_name(&self, kind: BrushKind) -> &str {
        self.brush_ui
            .active_preset
            .as_ref()
            .filter(|(base, _)| *base == kind)
            .map_or(kind.name(), |(_, name)| name.as_str())
    }

    pub(super) fn save_brush_open(&self) -> bool {
        self.brush_ui.save_preset.is_some()
    }

    pub(super) fn open_save_brush(&mut self, kind: BrushKind) {
        self.brush_ui.save_preset = Some(SavePreset {
            name: self.brush_display_name(kind).to_string(),
            focus: true,
            replace: false,
            error: None,
        });
        self.dropdown = None;
    }

    pub(super) fn brush_preset(&self, mut brush: Brush) -> Preset {
        brush.color = self.color.to_srgb();
        let assets = StampSettings { spotlight: None, ..self.assets.clone() };
        Preset {
            brush,
            alternate: self.color2.to_srgb(),
            subtract: self.subtract,
            dynamic: self.dynamic,
            assets,
            pressure: self.tablet(brush.kind),
            stroke: self.stroke_mode(brush.kind),
            spacing: self.spacing,
            lazy_mouse: self.lazy_mouse,
            lazy_radius: self.lazy_radius,
            curve_smooth: self.curve_smooth,
            curve_step: self.curve_step,
            tube_taper: self.tube_taper,
            tube_sides: self.tube_sides,
            sculptris: self.sculptris,
            sculptris_detail: self.sculptris_detail,
            insert_shape: self.insert_shape,
            poly_action: self.zm_poly,
            poly_target: self.zm_target,
            edge_action: self.zm_edge,
            edge_loop: self.zm_edge_loop,
            point_action: self.zm_point,
        }
    }

    pub(super) fn load_brush_preset(
        &mut self,
        path: &std::path::Path,
        brush: &mut Brush,
    ) -> Result<(), String> {
        // Validate the complete preset before touching any live settings.
        let p = brush_preset::load(path)?;
        let kind = p.brush.kind;
        self.select_brush(brush, kind);
        *brush = p.brush;
        self.color = PickerColor::from_srgb(brush.color);
        self.color2 = PickerColor::from_srgb(p.alternate);
        self.subtract = p.subtract;
        self.dynamic = p.dynamic;
        self.assets = p.assets;
        if matches!(self.assets.alpha, Pattern::Image(_)) {
            self.assets.alpha = self.brush_ui.library.import(self.assets.alpha.clone(), false);
        }
        if matches!(self.assets.texture, Pattern::Image(_)) {
            self.assets.texture = self.brush_ui.library.import(self.assets.texture.clone(), true);
        }
        self.brush_pressure.insert(kind, p.pressure);
        self.set_stroke_mode(kind, p.stroke);
        self.spacing = p.spacing;
        self.lazy_mouse = p.lazy_mouse;
        self.lazy_radius = p.lazy_radius;
        self.curve_smooth = p.curve_smooth;
        self.curve_step = p.curve_step;
        self.tube_taper = p.tube_taper;
        self.tube_sides = p.tube_sides;
        self.sculptris = p.sculptris;
        self.sculptris_detail = p.sculptris_detail;
        self.insert_shape = p.insert_shape;
        self.zm_poly = p.poly_action;
        self.zm_target = p.poly_target;
        self.zm_edge = p.edge_action;
        self.zm_edge_loop = p.edge_loop;
        self.zm_point = p.point_action;
        self.mode = Mode::Draw;
        let name = path
            .file_stem()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned();
        self.notify(format!("Loaded brush {name}"));
        self.brush_ui.active_preset = Some((kind, name));
        Ok(())
    }

    pub(super) fn save_brush_dialog(&mut self, ctx: &Context, brush: Brush) {
        let Some(mut dialog) = self.brush_ui.save_preset.take() else {
            return;
        };
        let mut submit = false;
        let mut cancel = false;
        let response = egui::Modal::new(Id::unique("save-brush"))
            .frame(popup_frame().inner_margin(14))
            .show(ctx, |ui| {
                ui.set_width(340.0);
                ui.label(RichText::new("Save Brush").strong());
                let name = ui.add(
                    egui::TextEdit::singleline(&mut dialog.name)
                        .desired_width(ui.available_width())
                        .hint_text("Brush name"),
                );
                if std::mem::take(&mut dialog.focus) {
                    name.request_focus();
                }
                if name.changed() {
                    dialog.replace = false;
                    dialog.error = None;
                }
                if let Some(error) = &dialog.error {
                    ui.label(error);
                }
                ui.horizontal(|ui| {
                    cancel = ui.button("Cancel").clicked();
                    submit = ui.button(if dialog.replace { "Replace" } else { "Save" }).clicked();
                });
                submit |= !dialog.replace
                    && name.lost_focus()
                    && ui.input(|i| i.key_pressed(egui::Key::Enter));
            });
        if cancel || response.should_close() {
            return;
        }
        if submit {
            let result = brush_preset::path_for(&self.lightbox.brush_folder(), &dialog.name)
                .and_then(|path| brush_preset::save(&path, &self.brush_preset(brush), dialog.replace));
            match result {
                Ok(()) => {
                    let name = dialog.name.trim().to_string();
                    self.notify(format!("Saved brush {name}"));
                    self.brush_ui.active_preset = Some((brush.kind, name));
                    return;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    dialog.replace = true;
                    dialog.error = Some("A brush with this name already exists.".into());
                }
                Err(e) => dialog.error = Some(format!("Could not save brush: {e}")),
            }
        }
        self.brush_ui.save_preset = Some(dialog);
    }

    pub(super) fn paint_modes(&mut self, ui: &mut Ui, m: &mut Model<'_>) {
        if m.brush.kind.is_mask() || m.brush.kind.is_gesture() {
            ui.label(if m.brush.kind.is_mask() { "Mask" } else { m.brush.kind.name() });
            return;
        }
        let selected = if m.brush.paint {
            if m.brush.sculpt { 0 } else { 1 }
        } else {
            2
        };
        if let Some(i) = seg(ui, &["Z+RGB", "RGB", "Z"], selected, false) {
            m.brush.paint = i != 2;
            m.brush.sculpt = i != 1;
            if m.brush.sculpt && m.brush.kind == BrushKind::Paint {
                m.brush.kind = BrushKind::Draw;
            }
        }
    }

    pub(super) fn brush_assets_frame(&mut self, ctx: &Context) {
        if let Some(rx) = &self.brush_ui.import {
            match rx.try_recv() {
                Ok((texture, Ok(Some(p)))) => {
                    let p = self.brush_ui.library.import(p, texture);
                    if texture {
                        self.assets.texture = p;
                    } else {
                        self.assets.alpha = p;
                    }
                    self.brush_ui.import = None;
                }
                Ok((_, Ok(None))) => self.brush_ui.import = None,
                Ok((texture, Err(e))) => {
                    self.brush_ui.import = None;
                    self.brush_ui.path_dialog = Some(texture);
                    self.flash(ctx, e);
                }
                Err(mpsc::TryRecvError::Disconnected) => self.brush_ui.import = None,
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(100))
                }
            }
        }
        if let Some(e) = self.brush_ui.library.error.take() {
            self.flash(ctx, e);
        }
    }

    pub(super) fn save_brush_assets(&mut self) {
        self.brush_ui.library.save(&self.assets);
    }

    fn start_import(&mut self, texture: bool) {
        if self.brush_ui.import.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.brush_ui.import = Some(rx);
        std::thread::spawn(move || {
            let result = (|| -> Result<Option<Pattern>, String> {
                // Windows has no zenity: the system's own file picker.
                #[cfg(windows)]
                {
                    let picked = rfd::FileDialog::new()
                        .set_title(if texture { "Import Texture" } else { "Import Alpha" })
                        .add_filter("Images", &["png", "jpg", "jpeg", "bmp"])
                        .pick_file();
                    return match picked {
                        Some(p) => BrushImage::load(&p).map(|i| Some(Pattern::Image(i))),
                        None => Ok(None),
                    };
                }
                #[allow(unreachable_code)]
                let output = std::process::Command::new("zenity")
                    .args([
                        "--file-selection",
                        "--title",
                        if texture {
                            "Import Texture"
                        } else {
                            "Import Alpha"
                        },
                        "--file-filter=Images | *.png *.jpg *.jpeg *.bmp *.PNG *.JPG *.JPEG *.BMP",
                    ])
                    .output()
                    .map_err(|_| "Enter the image path to import".to_string())?;
                if !output.status.success() {
                    return if output.status.code() == Some(1) {
                        Ok(None)
                    } else {
                        Err("Enter the image path to import".into())
                    };
                }
                let path =
                    String::from_utf8(output.stdout).map_err(|_| "Image path is not valid text")?;
                let p = path.trim_end_matches(['\r', '\n']);
                if p.is_empty() {
                    return Ok(None);
                }
                BrushImage::load(std::path::Path::new(p)).map(|i| Some(Pattern::Image(i)))
            })();
            let _ = tx.send((texture, result));
        });
    }

    pub(super) fn lightbox_patterns(&self, texture: bool, user: bool) -> Vec<Pattern> {
        let list = if texture { &self.brush_ui.library.textures } else { &self.brush_ui.library.alphas };
        list.iter().filter(|p| matches!(p, Pattern::Image(_)) == user).cloned().collect()
    }

    pub(super) fn load_lightbox_pattern(&mut self, path: &std::path::Path, texture: bool) -> Result<(), String> {
        let pattern = self.brush_ui.library.import(Pattern::Image(BrushImage::load(path)?), texture);
        if texture {
            self.assets.texture = pattern;
        } else {
            self.assets.alpha = pattern;
        }
        Ok(())
    }

    pub(super) fn pattern_texture(&mut self, ctx: &Context, p: &Pattern, color: bool) -> TextureId {
        let key = (p.key(), color);
        self.brush_ui
            .images
            .entry(key)
            .or_insert_with(|| {
                let n = 96;
                let mut data = Vec::with_capacity(n * n * 4);
                for c in p.thumbnail(n) {
                    let rgb = if color {
                        c.truncate()
                    } else {
                        glam::Vec3::splat(c.truncate().dot(glam::Vec3::new(0.2126, 0.7152, 0.0722)) * c.w)
                    };
                    data.extend([
                        (rgb.x * 255.0) as u8,
                        (rgb.y * 255.0) as u8,
                        (rgb.z * 255.0) as u8,
                        if color { (c.w * 255.0) as u8 } else { 255 },
                    ]);
                }
                ctx.load_texture(
                    format!("brush-asset-{}-{color}", p.key()),
                    ColorImage::from_rgba_unmultiplied([n, n], &data),
                    TextureOptions::LINEAR,
                )
            })
            .id()
    }

    /// The controls above the alpha or texture grid: Alpha rotation (how each dab's stamp
    /// turns), or Relief, Tiling and the texture's own turn.
    pub(super) fn asset_controls(&mut self, ui: &mut Ui, texture: bool) {
        if texture {
            zslider(ui, "Relief", &mut self.assets.texture_strength, 0.0..=1.0, false, false, 2);
            zslider(ui, "Tiling", &mut self.assets.texture_scale, 0.25..=16.0, true, false, 2);
            zslider(ui, "Rotate", &mut self.assets.texture_angle, -180.0..=180.0, false, false, 0);
            wrap_slider(ui, &mut self.assets.wrap);
        } else {
            // How each dab's alpha and texture are turned (ZBrush: Roll, spray strokes).
            ui.label(RichText::new("Alpha rotation").size(12.0).color(FG2()));
            let turns = crate::sculpt::AlphaTurn::ALL;
            let names: Vec<&str> = turns.iter().map(|t| t.name()).collect();
            let at = turns.iter().position(|t| *t == self.assets.turn).unwrap_or(0);
            if let Some(i) = seg(ui, &names, at, false) {
                self.assets.turn = turns[i];
            }
            zslider(ui, "Angle", &mut self.assets.angle, -180.0..=180.0, false, false, 0);
            wrap_slider(ui, &mut self.assets.wrap);
        }
        ui.add_space(2.0);
    }

    pub(super) fn asset_grid(&mut self, ui: &mut Ui, texture: bool) {
        let selected = if texture {
            self.assets.texture.clone()
        } else {
            self.assets.alpha.clone()
        };
        let list = if texture {
            self.brush_ui.library.textures.clone()
        } else {
            self.brush_ui.library.alphas.clone()
        };
        let cols = ((ui.available_width() + 4.0) / 74.0).floor().max(1.0) as usize;
        let width = (ui.available_width() - 4.0 * (cols - 1) as f32) / cols as f32;
        for row in list.chunks(cols) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for p in row {
                    let tex = self.pattern_texture(ui.ctx(), p, texture);
                    let (r, resp) =
                        ui.allocate_exact_size(vec2(width, width + 22.0), Sense::click());
                    let on = p == &selected;
                    let painter = ui.painter();
                    painter.rect_filled(r, 2, if on { ACC_DIM() } else { BG3() });
                    painter.rect_stroke(
                        r,
                        2,
                        Stroke::new(1.0, if on { ACC_LINE() } else { LINE() }),
                        StrokeKind::Inside,
                    );
                    if p != &Pattern::Off {
                        painter.image(
                            tex,
                            Rect::from_min_size(
                                r.min + vec2(4.0, 4.0),
                                vec2(width - 8.0, width - 8.0),
                            ),
                            Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    } else {
                        glyph_large(painter, r.center() - vec2(0.0, 9.0), "alpha", FG3());
                    }
                    let mut job = egui::text::LayoutJob::simple(
                        p.name().to_owned(),
                        FontId::proportional(11.5),
                        FG(),
                        width - 6.0,
                    );
                    job.wrap.max_rows = 1;
                    job.wrap.break_anywhere = true;
                    let galley = painter.layout_job(job);
                    painter
                        .with_clip_rect(r.intersect(painter.clip_rect()))
                        .galley(
                            pos2(r.center().x - galley.size().x * 0.5, r.bottom() - 19.0),
                            galley,
                            FG(),
                        );
                    let resp = resp.on_hover_text(p.name());
                    if resp.clicked() {
                        if texture {
                            self.assets.texture = p.clone();
                        } else {
                            self.assets.alpha = p.clone();
                        }
                    }
                }
            });
        }
        if full_button(
            ui,
            if texture {
                "Import Texture…"
            } else {
                "Import Alpha…"
            },
        )
        .clicked()
        {
            self.start_import(texture);
        }
    }

    pub(super) fn asset_shelf(&mut self, ui: &mut Ui, texture: bool) {
        let p = if texture {
            self.assets.texture.clone()
        } else {
            self.assets.alpha.clone()
        };
        let label = p.name().to_string();
        let tex = self.pattern_texture(ui.ctx(), &p, texture);
        let resp = thumb(
            ui,
            if texture { "Texture" } else { "Alpha" },
            if p == Pattern::Off {
                Thumb::Glyph(if texture { "texture" } else { "alpha" })
            } else {
                Thumb::Texture(tex)
            },
            &label,
            false,
            p == Pattern::Off,
        );
        egui::Popup::from_toggle_button_response(&resp)
            .align(egui::RectAlign::RIGHT_START)
            .gap(6.0)
            .frame(popup_frame())
            .show(|ui| {
                ui.set_width(280.0);
                // The sliders stay above the grid while it scrolls.
                self.asset_controls(ui, texture);
                ScrollArea::vertical()
                    .id_salt(("shelf-assets", texture))
                    .scroll_source(egui::scroll_area::ScrollSource::ALL)
                    .max_height((ui.ctx().content_rect().height() - 140.0).min(680.0))
                    .show(ui, |ui| self.asset_grid(ui, texture));
            });
    }

    pub(super) fn brush_palette(&mut self, ui: &mut Ui, m: &mut Model<'_>) {
        let all = format!("All ({})", BrushKind::ALL.len());
        let at = self.brush_ui.palette_masks as usize;
        let tabs = ui.scope(|ui| seg(ui, &["Sculpt", "Mask", &all], at, false));
        match tabs.inner {
            Some(2) => self.open_brush_catalog(tabs.response.rect.right_top() + vec2(6.0, 0.0)),
            Some(i) if i != at => {
                let kind = if i == 1 {
                    self.mask_brush
                } else {
                    self.brush_ui.last_sculpt
                };
                self.select_brush(m.brush, kind);
            }
            _ => {}
        }
        ui.add_space(2.0);
        // A fixed working set keeps the side palette small and its tiles in place as the
        // full catalog grows; the last row holds the active and recent brushes from outside it.
        if self.brush_ui.palette_masks {
            self.mask_picker(ui, m);
            return;
        }
        let fixed = [
            BrushKind::Draw,
            BrushKind::Clay,
            BrushKind::ClayBuildup,
            BrushKind::DamStandard,
            BrushKind::Pinch,
            BrushKind::Grab,
            BrushKind::SnakeHook,
            BrushKind::Layer,
            BrushKind::FormSoft,
            BrushKind::Zipper,
            BrushKind::ClipLine,
            BrushKind::Smooth,
            BrushKind::Paint,
        ];
        let mut kinds = fixed.to_vec();
        let active = m.brush.kind;
        let recent = std::iter::once(active).chain(self.brush_ui.recent.iter().copied());
        // Fill the last row from the active and recent brushes, then common ones.
        let common = [BrushKind::Inflate, BrushKind::ClayTubes, BrushKind::Flatten, BrushKind::HPolish];
        for k in recent.chain(common) {
            if kinds.len() == 15 {
                break;
            }
            if !kinds.contains(&k) && !k.is_mask() {
                kinds.push(k);
            }
        }
        self.brush_grid(ui, m, &kinds, |k| active == k);
    }

    /// Three-column grid of brush tiles; a click chooses the brush.
    fn brush_grid(&mut self, ui: &mut Ui, m: &mut Model<'_>, kinds: &[BrushKind], on: impl Fn(BrushKind) -> bool) {
        let gap = 6.0;
        let width = ((ui.available_width() - 2.0 * gap) / 3.0).floor();
        for row in kinds.chunks(3) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for &k in row {
                    let tex = self.texture(ui.ctx(), Some(k), self.subtract && !k.is_mask());
                    if compact_brush_tile(ui, tex, k, on(k), width).shelf(ui, &super::custom_shelf::brush_id(k)).clicked() {
                        self.choose_brush(m, k);
                    }
                }
            });
        }
    }

    pub(super) fn mask_picker(&mut self, ui: &mut Ui, m: &mut Model<'_>) {
        let kinds = [
            BrushKind::MaskPen,
            BrushKind::MaskSoft,
            BrushKind::MaskRect,
            BrushKind::MaskLasso,
            BrushKind::MaskCircle,
            BrushKind::MaskLine,
        ];
        let active = self.mask_brush;
        self.brush_grid(ui, m, &kinds, |k| active == k);
    }

    pub(super) fn brush_catalog_ui(&mut self, ui: &mut Ui, m: &mut Model<'_>) {
        let Some(anchor) = self.brush_ui.catalog else {
            return;
        };
        let ctx = ui.ctx().clone();
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.brush_ui.catalog = None;
            return;
        }
        // ZBrush: B, then the brush's two letters (B D S: Dam Standard). The first letter
        // keeps only the brushes whose code starts with it; Backspace takes it back.
        let fresh = std::mem::take(&mut self.brush_ui.code_fresh);
        if !fresh && !ctx.egui_wants_keyboard_input() {
            let keys: Vec<char> = ctx.input(|i| {
                i.events
                    .iter()
                    .filter_map(|e| match e {
                        egui::Event::Key { key, pressed: true, repeat: false, modifiers, .. }
                            if modifiers.is_none() =>
                        {
                            let name = key.name();
                            let c = name.chars().next()?;
                            (name.len() == 1 && c.is_ascii_alphabetic()).then_some(c)
                                .or((*key == egui::Key::Backspace).then_some('\u{8}'))
                        }
                        _ => None,
                    })
                    .collect()
            });
            for c in keys {
                match (c, self.brush_ui.code) {
                    ('\u{8}', _) => self.brush_ui.code = None,
                    (c, None) => {
                        if BrushKind::ALL.iter().any(|k| k.code().starts_with(c)) {
                            self.brush_ui.code = Some(c);
                        }
                    }
                    (c, Some(first)) => {
                        if let Some(k) = BrushKind::from_code(first, c) {
                            self.brush_ui.catalog = None;
                            self.brush_ui.code = None;
                            self.choose_brush(m, k);
                            return;
                        }
                    }
                }
            }
        }
        let typed = self.brush_ui.code;
        let bounds = ctx.content_rect().shrink(10.0);
        let width = (bounds.width() - 12.0).min(850.0);
        let height = bounds.height().min(620.0);
        let pos = pos2(
            anchor
                .x
                .min(bounds.right() - width - 8.0)
                .max(bounds.left()),
            anchor.y.min(bounds.bottom() - height).max(bounds.top()),
        );
        let mut chosen = None;
        let mut close = false;
        let area = egui::Area::new(Id::unique("brush-catalog"))
            .order(egui::Order::Foreground)
            .default_size(vec2(width + 8.0, height))
            .fixed_pos(pos)
            .show(&ctx, |ui| {
                popup_frame().show(ui, |ui| {
                    ui.set_width(width);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("Brushes ({})", BrushKind::ALL.len()))
                                .font(font(14.0, Weight::SemiBold)),
                        );
                        ui.add_space(12.0);
                        let hint = match typed {
                            Some(c) => format!("{c} …  second letter picks · Backspace goes back"),
                            None => "Type a brush's two letters: D S Dam Standard, C B Clay Buildup".to_string(),
                        };
                        ui.label(
                            RichText::new(hint)
                                .font(font(12.5, Weight::Regular))
                                .color(if typed.is_some() { ACC_TEXT() } else { FG3() }),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            close |= ui.button("Close").clicked();
                        });
                    });
                    ui.horizontal(|ui| {
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut self.brush_ui.search)
                                    .hint_text("Search brushes")
                                    .desired_width(170.0),
                            )
                            .changed()
                        {
                            self.brush_ui.group = BrushGroup::All;
                            self.brush_ui.filter = None;
                        }
                        if let Some(i) = seg(
                            ui,
                            &["All", "Sculpt", "Mask", "Detail", "Clip", "Insert"],
                            BrushGroup::ALL
                                .iter()
                                .position(|g| *g == self.brush_ui.group)
                                .unwrap(),
                            false,
                        ) {
                            self.brush_ui.group = BrushGroup::ALL[i];
                            self.brush_ui.filter = None;
                            if self.brush_ui.group == BrushGroup::Mask {
                                self.brush_ui.preview = Some(self.mask_brush);
                            }
                        }
                    });
                    ui.separator();
                    ui.horizontal_top(|ui| {
                        let grid_width = width - 158.0;
                        ui.vertical(|ui| {
                            ui.set_width(grid_width);
                            ScrollArea::vertical()
                                .id_salt(("brush-catalog-scroll", self.brush_ui.group as u8))
                                .scroll_source(egui::scroll_area::ScrollSource::ALL)
                                .max_height(height - 76.0)
                                .show(ui, |ui| {
                                    let group = self.brush_ui.group;
                                    let recent: Vec<_> = self
                                        .brush_ui
                                        .recent
                                        .iter()
                                        .copied()
                                        .filter(|k| group.accepts(*k))
                                        .collect();
                                    if !recent.is_empty() && self.brush_ui.search.is_empty() && typed.is_none() {
                                        ui.label(RichText::new("Quick Pick").size(12.0).color(FG2()));
                                        ui.horizontal(|ui| {
                                            for k in recent {
                                                let tex =
                                                    self.texture(ui.ctx(), Some(k), self.subtract);
                                                let r = brush_tile(
                                                    ui,
                                                    tex,
                                                    k.name(),
                                                    0,
                                                    (k.code(), None),
                                                    m.brush.kind == k,
                                                    70.0,
                                                );
                                                let r = r.shelf(ui, &super::custom_shelf::brush_id(k));
                                                if r.hovered() {
                                                    self.brush_ui.preview = Some(k);
                                                }
                                                if r.clicked() {
                                                    chosen = Some(k);
                                                }
                                            }
                                        });
                                        ui.separator();
                                    }
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().button_padding = vec2(3.0, 1.0);
                                        ui.spacing_mut().item_spacing.x = 1.0;
                                        if ui
                                            .selectable_label(self.brush_ui.filter.is_none(), "All")
                                            .clicked()
                                        {
                                            self.brush_ui.filter = None;
                                        }
                                        for letter in 'A'..='Z' {
                                            let exists = BrushKind::ALL.iter().any(|k| {
                                                group.accepts(*k) && k.name().starts_with(letter)
                                            });
                                            if ui
                                                .add_enabled(
                                                    exists,
                                                    egui::Button::new(letter.to_string())
                                                        .selected(
                                                            self.brush_ui.filter == Some(letter),
                                                        )
                                                        .frame_when_inactive(false),
                                                )
                                                .clicked()
                                            {
                                                self.brush_ui.filter = Some(letter);
                                            }
                                        }
                                    });
                                    let search = self.brush_ui.search.trim().to_lowercase();
                                    let mut list: Vec<_> = BrushKind::ALL
                                        .into_iter()
                                        .filter(|k| match typed {
                                            // A typed code letter looks through every brush.
                                            Some(c) => k.code().starts_with(c),
                                            None => {
                                                group.accepts(*k)
                                                    && k.name().to_lowercase().contains(&search)
                                                    && self
                                                        .brush_ui
                                                        .filter
                                                        .is_none_or(|c| k.name().starts_with(c))
                                            }
                                        })
                                        .collect();
                                    list.sort_by_key(|k| k.name());
                                    let cols =
                                        ((grid_width + 4.0) / 84.0).floor().max(1.0) as usize;
                                    let tile = (grid_width - 4.0 * (cols - 1) as f32) / cols as f32;
                                    if list.is_empty() {
                                        ui.label("No brushes found");
                                    }
                                    for row in list.chunks(cols) {
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 4.0;
                                            for &k in row {
                                                let tex =
                                                    self.texture(ui.ctx(), Some(k), self.subtract);
                                                let key = BrushKind::ALL
                                                    .iter()
                                                    .position(|x| *x == k)
                                                    .unwrap()
                                                    + 1;
                                                let r = brush_tile(
                                                    ui,
                                                    tex,
                                                    k.name(),
                                                    key,
                                                    (k.code(), typed),
                                                    m.brush.kind == k,
                                                    tile,
                                                );
                                                let r = r.shelf(ui, &super::custom_shelf::brush_id(k));
                                                if r.hovered() {
                                                    self.brush_ui.preview = Some(k);
                                                }
                                                if r.clicked() {
                                                    chosen = Some(k);
                                                }
                                            }
                                        });
                                    }
                                });
                        });
                        ui.separator();
                        ui.vertical(|ui| {
                            ui.set_width(142.0);
                            let k = self.brush_ui.preview.unwrap_or(m.brush.kind);
                            let tex = self.texture(ui.ctx(), Some(k), self.subtract);
                            ui.add(egui::Image::new((tex, vec2(136.0, 136.0))));
                            ui.label(RichText::new(k.name()).size(15.0).color(FG()));
                            ui.label(
                                RichText::new(format!("Base type: {}", k.base_type()))
                                    .size(12.0)
                                    .color(FG2()),
                            );
                            ui.label(RichText::new(k.description()).size(12.0).color(FG2()));
                        });
                    });
                });
            });
        if let Some(k) = chosen {
            self.choose_brush(m, k);
            close = true;
        }
        if ctx.input(|i| {
            i.pointer.any_pressed()
                && i.pointer
                    .latest_pos()
                    .is_some_and(|p| !area.response.rect.contains(p))
        }) {
            close = true;
        }
        if close {
            self.brush_ui.catalog = None;
        }
    }

    pub(super) fn draw_quick_menu(&mut self, ui: &mut Ui, m: &mut Model<'_>, a: &mut Actions) {
        let Some((pos, held)) = self.quick_menu else {
            return;
        };
        let ctx = ui.ctx().clone();
        if !held && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.quick_menu = None;
            return;
        }
        let area = egui::Area::new(Id::unique("quick-menu"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos - vec2(208.0, 20.0))
            .show(&ctx, |ui| {
                popup_frame().show(ui, |ui| {
                    ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                    ui.horizontal_top(|ui| {
                        ui.vertical(|ui| {
                            // A big square, the hue bar under it, then the colour line and
                            // the buttons underneath.
                            let width = 172.0;
                            ui.set_width(width);
                            ui.spacing_mut().item_spacing.y = 6.0;
                            color_picker_stacked(ui, &mut self.color, width);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                let (r, _) =
                                    ui.allocate_exact_size(vec2(22.0, 22.0), Sense::hover());
                                ui.painter().rect_filled(r, 3, Color32::from(self.color));
                                ui.painter().rect_stroke(r, 3, Stroke::new(1.0, LINE()), StrokeKind::Inside);
                                let [r, g, b] = self.color.to_srgb();
                                ui.label(
                                    RichText::new(format!("#{r:02X}{g:02X}{b:02X}"))
                                        .font(font(13.0, Weight::Medium))
                                        .color(FG()),
                                );
                            });
                            if ui
                                .add_sized([width, CONTROL_H], egui::Button::new("Swap colors"))
                                .clicked()
                            {
                                std::mem::swap(&mut self.color, &mut self.color2);
                            }
                            a.fill_color |= ui
                                .add_sized([width, CONTROL_H], egui::Button::new("Fill Color"))
                                .on_hover_text("Apply this color to the active SubTool. Masks and hidden geometry hold.")
                                .clicked();
                            let modes_enabled =
                                !m.brush.kind.is_mask() && m.brush.kind != BrushKind::ClipLine;
                            ui.add_enabled_ui(modes_enabled, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 4.0;
                                    let w = (width - 4.0) * 0.5;
                                    if ui
                                        .add_sized([w, CONTROL_H], egui::Button::new("RGB").selected(m.brush.paint))
                                        .clicked()
                                    {
                                        m.brush.paint = !m.brush.paint;
                                    }
                                    if ui
                                        .add_sized([w, CONTROL_H], egui::Button::new("Sculpt").selected(m.brush.sculpt))
                                        .clicked()
                                    {
                                        m.brush.sculpt = !m.brush.sculpt;
                                        if m.brush.sculpt && m.brush.kind == BrushKind::Paint {
                                            m.brush.kind = BrushKind::Draw;
                                        }
                                    }
                                });
                            });
                        });
                        ui.separator();
                        ui.vertical(|ui| {
                            ui.set_width(320.0);
                            draw_size_slider(ui, "Draw Size", &mut m.brush.radius, true);
                            zslider(
                                ui,
                                "Z Intensity",
                                &mut m.brush.strength,
                                0.0..=1.0,
                                false,
                                true,
                                2,
                            );
                            zslider(
                                ui,
                                "Focal Shift",
                                &mut m.brush.focal_shift,
                                -100.0..=100.0,
                                false,
                                true,
                                0,
                            );
                            zslider(
                                ui,
                                "RGB Intensity",
                                &mut m.brush.rgb_intensity,
                                0.0..=1.0,
                                false,
                                true,
                                2,
                            );
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Brushes").size(11.5).color(FG2()));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui.small_button("All Brushes · B").clicked() {
                                        self.open_brush_catalog(pos);
                                    }
                                });
                            });
                            let mut list = self.brush_ui.recent.clone();
                            list.retain(|k| *k != m.brush.kind);
                            list.insert(0, m.brush.kind);
                            list.truncate(5);
                            ui.horizontal(|ui| {
                                for k in list {
                                    let tex = self.texture(ui.ctx(), Some(k), self.subtract);
                                    if brush_tile(ui, tex, k.name(), 0, ("", None), m.brush.kind == k, 60.0)
                                        .clicked()
                                    {
                                        self.choose_brush(m, k);
                                    }
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.scope(|ui| {
                                    ui.set_width(100.0);
                                    if let Some(i) =
                                        seg(ui, &["Zadd", "Zsub"], self.subtract as usize, false)
                                    {
                                        self.subtract = i == 1;
                                    }
                                });
                                let modes = [Mode::Draw, Mode::Move, Mode::Scale, Mode::Rotate];
                                let selected =
                                    modes.iter().position(|x| *x == self.mode).unwrap_or(0);
                                if let Some(i) =
                                    seg(ui, &["Draw", "Move", "Scale", "Rotate"], selected, false)
                                {
                                    self.mode = modes[i];
                                }
                            });
                        });
                    });
                });
            });
        if !held
            && ctx.input(|i| {
                i.pointer.any_pressed()
                    && i.pointer
                        .latest_pos()
                        .is_some_and(|p| !area.response.rect.contains(p))
            })
        {
            self.quick_menu = None;
        }
    }

    pub(super) fn import_path_ui(&mut self, ui: &mut Ui) {
        let Some(texture) = self.brush_ui.path_dialog else {
            return;
        };
        let mut open = true;
        egui::Window::new(if texture {
            "Import Texture"
        } else {
            "Import Alpha"
        })
        .collapsible(false)
        .resizable(false)
        .open(&mut open)
        .show(ui.ctx(), |ui| {
            ui.label("Image path");
            ui.text_edit_singleline(&mut self.brush_ui.path);
            if ui.button("Import").clicked() {
                match BrushImage::load(std::path::Path::new(&self.brush_ui.path)) {
                    Ok(i) => {
                        let p = self.brush_ui.library.import(Pattern::Image(i), texture);
                        if texture {
                            self.assets.texture = p
                        } else {
                            self.assets.alpha = p
                        }
                        self.brush_ui.path_dialog = None;
                    }
                    Err(e) => self.flash(ui.ctx(), e),
                }
            }
        });
        if !open {
            self.brush_ui.path_dialog = None;
        }
    }
}

/// Brush palette cell: the preview sphere over the brush name.
fn compact_brush_tile(
    ui: &mut Ui,
    tex: TextureId,
    kind: BrushKind,
    on: bool,
    width: f32,
) -> egui::Response {
    let size = (width - 16.0).clamp(36.0, 52.0);
    let (r, resp) = ui.allocate_exact_size(vec2(width, size + 30.0), Sense::click());
    let p = ui.painter();
    p.rect_filled(r, 4, if on { ACC_DIM() } else if resp.hovered() { BG4() } else { TILE() });
    p.rect_stroke(r, 4, Stroke::new(1.0, if on { ACC() } else { LINE() }), StrokeKind::Inside);
    let image_rect = Rect::from_min_size(pos2(r.center().x - size * 0.5, r.top() + 5.0), vec2(size, size));
    p.image(tex, image_rect, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
    let color = if on { FG() } else { FG2() };
    let mut job = egui::text::LayoutJob::simple(
        kind.name().to_owned(),
        font(12.0, if on { Weight::SemiBold } else { Weight::Regular }),
        color,
        width - 6.0,
    );
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = p.layout_job(job);
    let at = pos2(r.center().x - galley.size().x * 0.5, r.bottom() - 7.0 - galley.size().y);
    p.with_clip_rect(r.intersect(p.clip_rect())).galley(at, galley, color);
    resp.on_hover_text(format!("{}\n{}", kind.name(), kind.description()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_ctrl_and_shift_show_the_brush_they_stroke_with() {
        use winit::keyboard::ModifiersState;
        let mut app = app("held");
        app.workspace.select_brush(&mut app.session.brush, BrushKind::Clay);
        app.workspace.mask_brush = BrushKind::MaskLasso;
        let count = |app: &mut crate::App, m: ModifiersState, text: &str| {
            app.modifiers = m;
            let output = frame(app, Vec::new());
            output.shapes.iter().filter(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.job.text == text)).count()
        };
        let plain = count(&mut app, ModifiersState::empty(), "Mask Lasso");
        let ctrl = count(&mut app, ModifiersState::CONTROL, "Mask Lasso");
        assert!(ctrl > plain, "Ctrl shows the mask brush: {ctrl} vs {plain}");
        assert_eq!(app.session.brush.kind, BrushKind::Clay, "only shown, the brush stays");
        assert!(app.session.brush.sculpt && !app.workspace.brush_ui.palette_masks);
        // Shift shows Smooth; Ctrl + Shift (selection) and Alt show the brush itself.
        let plain = count(&mut app, ModifiersState::empty(), "Smooth");
        assert!(count(&mut app, ModifiersState::SHIFT, "Smooth") > plain);
        app.modifiers = ModifiersState::CONTROL | ModifiersState::SHIFT;
        assert_eq!(app.held_brush(), None);
        app.modifiers = ModifiersState::ALT;
        assert_eq!(app.held_brush(), None);
        // A mask brush picked while Ctrl is held becomes the Ctrl mask brush.
        app.modifiers = ModifiersState::CONTROL;
        app.workspace.held_brush = app.held_brush();
        let held = app.workspace.begin_held_brush(&mut app.session.brush);
        assert_eq!(app.session.brush.kind, BrushKind::MaskLasso);
        app.workspace.select_brush(&mut app.session.brush, BrushKind::MaskCircle);
        app.workspace.end_held_brush(&mut app.session.brush, held);
        assert_eq!((app.session.brush.kind, app.workspace.mask_brush), (BrushKind::Clay, BrushKind::MaskCircle));
        // Any other brush picked meanwhile becomes the brush.
        let held = app.workspace.begin_held_brush(&mut app.session.brush);
        app.workspace.select_brush(&mut app.session.brush, BrushKind::Pinch);
        app.workspace.end_held_brush(&mut app.session.brush, held);
        assert_eq!(app.session.brush.kind, BrushKind::Pinch);
        // A shape tool or mask keeps its own brush under Shift (Shift snaps or smooths the mask).
        app.workspace.select_brush(&mut app.session.brush, BrushKind::ClipLine);
        app.modifiers = ModifiersState::SHIFT;
        assert_eq!(app.held_brush(), None);
        app.modifiers = ModifiersState::CONTROL;
        assert_eq!(app.held_brush(), Some(BrushKind::MaskCircle));
    }
    #[test]
    fn draw_settings_follow_the_brush_and_draw_size_is_shared() {
        let mut app = app("per-brush");
        let ws = &mut app.workspace;
        ws.select_brush(&mut app.session.brush, BrushKind::Draw);
        (app.session.brush.strength, app.session.brush.focal_shift, app.session.brush.rgb_intensity, ws.subtract) = (0.3, 40.0, 0.6, true);
        app.session.brush.radius = 0.7;
        ws.select_brush(&mut app.session.brush, BrushKind::ClayBuildup);
        let fresh = DrawSettings::default_for(BrushKind::ClayBuildup);
        assert_eq!(ws.settings_of(&app.session.brush, BrushKind::ClayBuildup), fresh);
        assert_eq!(app.session.brush.radius, 0.7, "Draw Size is shared");
        app.session.brush.strength = 0.2;
        ws.select_brush(&mut app.session.brush, BrushKind::Draw);
        assert_eq!((app.session.brush.strength, app.session.brush.focal_shift, app.session.brush.rgb_intensity, ws.subtract), (0.3, 40.0, 0.6, true));
        assert_eq!(ws.settings_of(&app.session.brush, BrushKind::ClayBuildup).strength, 0.2);
        // ZBrush starts Smooth and the mask brushes at full intensity.
        ws.select_brush(&mut app.session.brush, BrushKind::Smooth);
        assert_eq!((app.session.brush.strength, ws.subtract), (1.0, false));
        ws.select_brush(&mut app.session.brush, BrushKind::MaskLasso);
        assert_eq!(app.session.brush.strength, 1.0);
        assert_eq!(fresh.strength, Brush::default().strength);
    }

    #[test]
    fn holding_shift_shows_and_sets_smooths_own_z_intensity() {
        use winit::keyboard::ModifiersState;
        let mut app = app("held-intensity");
        app.workspace.select_brush(&mut app.session.brush, BrushKind::Clay);
        app.session.brush.strength = 0.25;
        app.modifiers = ModifiersState::SHIFT;
        app.workspace.held_brush = app.held_brush();
        // While Shift is held the panels edit Smooth (the slider writes the live value).
        let held = app.workspace.begin_held_brush(&mut app.session.brush);
        assert_eq!((app.session.brush.kind, app.session.brush.strength), (BrushKind::Smooth, 1.0));
        app.session.brush.strength = 0.4;
        app.workspace.end_held_brush(&mut app.session.brush, held);
        assert_eq!((app.session.brush.kind, app.session.brush.strength), (BrushKind::Clay, 0.25));
        assert_eq!(app.effective_brush().strength, 0.4, "Shift strokes with Smooth's own");
        // A whole UI frame with Shift held leaves the brush as it was.
        frame(&mut app, Vec::new());
        app.modifiers = ModifiersState::empty();
        assert_eq!((app.session.brush.kind, app.session.brush.strength), (BrushKind::Clay, 0.25));
        app.workspace.select_brush(&mut app.session.brush, BrushKind::Smooth);
        assert_eq!(app.session.brush.strength, 0.4);
    }

    #[test]
    fn the_pointer_hides_while_the_brush_is_on_the_model() {
        let mut app = app("pointer");
        let over_canvas = vec![egui::Event::PointerMoved(pos2(800.0, 500.0))];
        frame(&mut app, over_canvas.clone());
        app.canvas_rect = app.workspace.canvas;
        app.cursor = glam::Vec2::new(800.0, 500.0);
        // Brush ring on the model: no system pointer (ZBrush).
        app.hover = Some(glam::Vec3::Z);
        let out = frame(&mut app, over_canvas.clone());
        assert_eq!(out.platform_output.cursor_icon, egui::CursorIcon::None);
        // Off the model, or in Move mode, the pointer shows.
        app.hover = None;
        let out = frame(&mut app, over_canvas.clone());
        assert_ne!(out.platform_output.cursor_icon, egui::CursorIcon::None);
        app.hover = Some(glam::Vec3::Z);
        app.workspace.mode = Mode::Move;
        let out = frame(&mut app, over_canvas);
        assert_ne!(out.platform_output.cursor_icon, egui::CursorIcon::None);
    }

    fn app(name: &str) -> crate::App {
        let mut app = crate::App::new(8, false, 200_000);
        let root = std::env::temp_dir().join(format!("klay-020-ui-{}-{name}", std::process::id()));
        app.workspace.layout = DockLayout::default();
        app.workspace.saved = app.workspace.layout.encode();
        app.workspace.persistence_path = root.join("layout");
        app.workspace.brush_ui = BrushUi::new(root.join("assets"));
        app.workspace.assets = StampSettings::default();
        theme(&app.egui_ctx);
        app
    }
    fn frame(app: &mut crate::App, events: Vec<egui::Event>) -> egui::FullOutput {
        let ctx = app.egui_ctx.clone();
        let mut out=ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 1000.0))),
                events,
                focused: true,
                ..Default::default()
            },
            |ui| app.ui(ui),
        );
        out.textures_delta.clear();
        out
    }
    fn text(out: &egui::FullOutput, label: &str, predicate: impl Fn(Pos2) -> bool) -> Pos2 {
        out.shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if super::super::tests::same_text(&t.galley.job.text, label) && predicate(t.pos) => {
                    Some(t.pos)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing {label}"))
    }
    fn click(app: &mut crate::App, p: Pos2) -> egui::FullOutput {
        frame(app, vec![egui::Event::PointerMoved(p)]);
        frame(
            app,
            vec![egui::Event::PointerButton {
                pos: p,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        frame(
            app,
            vec![egui::Event::PointerButton {
                pos: p,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        )
    }
    fn key(k: egui::Key) -> egui::Event {
        egui::Event::Key { key: k, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }
    }
    #[test]
    fn brush_codes_are_unique_two_letters_and_find_their_brush() {
        let mut seen = std::collections::HashSet::new();
        for k in BrushKind::ALL {
            let c: Vec<char> = k.code().chars().collect();
            assert!(c.len() == 2 && c.iter().all(|c| c.is_ascii_uppercase()), "{}", k.name());
            assert!(seen.insert(k.code()), "{} repeats {}", k.name(), k.code());
            assert_eq!(BrushKind::from_code(c[0].to_ascii_lowercase(), c[1]), Some(k));
        }
        // ZBrush's own codes.
        for (code, k) in [("DS", BrushKind::DamStandard), ("CB", BrushKind::ClayBuildup), ("ST", BrushKind::Draw), ("MV", BrushKind::Grab), ("HP", BrushKind::HPolish), ("TD", BrushKind::TrimDynamic), ("MT", BrushKind::MoveTopological), ("ZM", BrushKind::ZModeler)] {
            assert_eq!(k.code(), code);
        }
    }
    #[test]
    fn pen_drag_scrolls_the_brush_catalog_without_picking() {
        let mut a = app("catalog-drag");
        a.workspace.open_brush_catalog(pos2(320.0, 140.0));
        frame(&mut a, vec![]);
        let out = frame(&mut a, vec![]);
        // A brush tile well down the catalog's grid (right of the left tray).
        let name = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.pos.x > 330.0 && t.pos.y > 450.0 && t.pos.y < 700.0 && BrushKind::ALL.iter().any(|k| k.name() == t.galley.job.text) => {
                    Some((t.pos.y, t.galley.job.text.clone()))
                }
                _ => None,
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, n)| n)
            .expect("a brush tile in the grid");
        let at = text(&out, &name, |p| p.x > 330.0 && p.y > 450.0);
        let before = a.session.brush.kind;
        let press = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(&mut a, vec![egui::Event::PointerMoved(at)]);
        frame(&mut a, vec![press(true)]);
        let mut p = at;
        for _ in 0..12 {
            p.y -= 15.0;
            frame(&mut a, vec![egui::Event::PointerMoved(p)]);
        }
        frame(&mut a, vec![egui::Event::PointerButton {
            pos: p,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        let out = frame(&mut a, vec![]);
        let after = text(&out, &name, |p| p.x > 330.0 && p.y > 100.0);
        assert!(after.y < at.y - 100.0, "{at:?} -> {after:?}");
        assert_eq!(a.session.brush.kind, before);
        assert!(a.workspace.brush_catalog_open());
    }
    #[test]
    fn b_then_two_letters_picks_the_brush_like_zbrush() {
        use winit::keyboard::KeyCode;
        let mut a = app("brush-codes");
        frame(&mut a, vec![]);
        // B D S: Dam Standard. The B that opens the catalog is not taken as a letter.
        a.on_key(KeyCode::KeyB);
        frame(&mut a, vec![key(egui::Key::B)]);
        assert!(a.workspace.brush_catalog_open());
        let out = frame(&mut a, vec![key(egui::Key::D)]);
        assert!(a.workspace.brush_catalog_open());
        assert_eq!(a.workspace.brush_ui.code, Some('D'));
        // Only brushes whose code starts with D are left, so Draw (ST) is not shown.
        assert!(out.shapes.iter().all(|s| !matches!(&s.shape, egui::Shape::Text(t) if t.galley.job.text == "ST")));
        frame(&mut a, vec![key(egui::Key::S)]);
        assert!(!a.workspace.brush_catalog_open());
        assert_eq!(a.session.brush.kind, BrushKind::DamStandard);
        // Backspace takes the first letter back; a letter no code starts with is ignored.
        a.on_key(KeyCode::KeyB);
        frame(&mut a, vec![]);
        frame(&mut a, vec![key(egui::Key::C), key(egui::Key::Backspace), key(egui::Key::X)]);
        assert_eq!(a.workspace.brush_ui.code, None);
        frame(&mut a, vec![key(egui::Key::M), key(egui::Key::P)]);
        assert_eq!(a.session.brush.kind, BrushKind::MaskPen);
        assert!(!a.workspace.brush_catalog_open());
    }
    #[test]
    fn fill_color_button_respects_the_mask_and_undoes() {
        let mut a = app("fill-color");
        let color = [36, 112, 206];
        a.workspace.color = PickerColor::from_srgb(color);
        let mut mask = vec![0; a.session.doc.mesh().vertex_count()];
        mask[0] = 255;
        crate::mask::replace(a.session.doc.mesh_mut(), mask);
        a.workspace.open_quick_menu(pos2(900.0, 300.0), true);
        frame(&mut a, vec![]);
        let out = frame(&mut a, vec![]);
        let fill = text(&out, "Fill Color", |_| true);
        click(&mut a, fill + vec2(8.0, 5.0));
        assert_eq!(a.session.doc.mesh().colors[0], [0; 4]);
        assert!(a.session.doc.mesh().colors[1..].iter().all(|&c| c == [36, 112, 206, 255]));
        a.history_jump(-1);
        assert!(a.session.doc.mesh().colors.iter().all(|&c| c == [0; 4]));
    }

    #[test]
    fn double_click_renames_a_parked_subtool_and_the_name_is_saved() {
        let mut a = app("rename-subtool");
        a.append_primitive();
        let name = a.session.subtools[0].name.clone();
        a.workspace.open_menu("Mesh");
        frame(&mut a, vec![]);
        let out = frame(&mut a, vec![]);
        let row = text(&out, &name, |_| true) + vec2(8.0, 4.0);
        click(&mut a, row);
        click(&mut a, row);
        assert!(a.workspace.rename_subtool.is_some());
        frame(&mut a, vec![egui::Event::Text("Body Base".to_owned()), key(egui::Key::Enter)]);
        assert_eq!(a.session.subtools[0].name, "Body Base");
        let bytes = a.project_bytes();
        let saved = crate::project::read_from(bytes.as_slice(), bytes.len() as u64).unwrap();
        assert_eq!(saved.tools[0].name, "Body Base");
    }

    #[test]
    fn space_menu_has_requested_order_live_controls_and_left_color_picker() {
        let mut a = app("space");
        a.workspace.open_quick_menu(pos2(900.0, 300.0), true);
        frame(&mut a, vec![]);
        let out = frame(&mut a, vec![]);
        let at = |label| text(&out, label, |p| p.x > 800.0 && p.y > 250.0);
        let (size, z, focal, rgb, brushes) = (
            at("Draw Size"),
            at("Z Intensity"),
            at("Focal Shift"),
            at("RGB Intensity"),
            at("Brushes"),
        );
        assert!(size.y < z.y && z.y < focal.y && focal.y < rgb.y && rgb.y < brushes.y);
        let hex = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.job.text.starts_with('#') && t.pos.y > 250.0 => {
                    Some(t.pos)
                }
                _ => None,
            })
            .unwrap();
        assert!(hex.x < size.x);
        click(&mut a, focal + vec2(235.0, 7.0));
        assert!(a.session.brush.focal_shift > 20.0);
        click(&mut a, rgb + vec2(80.0, 7.0));
        assert!(a.session.brush.rgb_intensity > 0.1 && a.session.brush.rgb_intensity < 0.6);
        let sv = out.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Rect(rect)
                if rect.rect.size() == Vec2::splat(172.0) && rect.brush.is_some() =>
            {
                Some(rect.rect)
            }
            _ => None,
        }).expect("textured saturation/value square");
        click(&mut a, sv.left_bottom() + vec2(sv.width() / 3.0, 15.0));
        click(&mut a, sv.center());
        assert_eq!(a.session.brush.color, [64, 128, 64]);
        let out = frame(&mut a, vec![]);
        text(&out, "#408040", |p| p.x < size.x && p.y > 250.0);
    }
    #[test]
    fn catalog_selects_real_brushes_and_blocks_canvas_shortcuts() {
        use winit::keyboard::KeyCode;
        let mut a = app("catalog");
        a.on_key(KeyCode::KeyB);
        assert!(a.workspace.brush_catalog_open());
        let before = a.session.doc.mesh().positions.clone();
        a.on_key(KeyCode::KeyD);
        a.left_press(false, false);
        assert!(a.pending_level.is_none());
        assert!(a.session.stroke.is_none());
        assert!(a.nav.is_none());
        assert_eq!(a.session.doc.mesh().positions, before);
        frame(&mut a, vec![]);
        let out = frame(&mut a, vec![]);
        // The catalog's tile (the catalog's grid is clipped to its wide scroll area, the
        // tray's to the tray).
        let at = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.job.text == "Dam Standard" && s.clip_rect.width() > 400.0 => Some(t.pos),
                _ => None,
            })
            .expect("Dam Standard in the catalog");
        click(&mut a, at + vec2(5.0, 4.0));
        assert_eq!(a.session.brush.kind, BrushKind::DamStandard);
        assert!(!a.workspace.brush_catalog_open());
        a.workspace.select_brush(&mut a.session.brush, BrushKind::Paint);
        assert!(a.session.brush.paint && !a.session.brush.sculpt);
        a.on_key(KeyCode::Digit7);
        assert_eq!(a.session.brush.kind, BrushKind::Pinch);
        assert!(a.session.brush.sculpt && !a.session.brush.paint);
    }

    #[test]
    fn catalog_last_row_is_readable_at_minimum_window_size() {
        let mut a = app("catalog-minimum");
        a.workspace.open_brush_catalog(pos2(500.0, 300.0));
        a.workspace.brush_ui.search = "Trim".into();
        let ctx = a.egui_ctx.clone();
        let mut output = egui::FullOutput::default();
        for _ in 0..4 {
            output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(960.0, 640.0))),
                    focused: true,
                    ..Default::default()
                },
                |ui| a.ui(ui),
            );
            output.textures_delta.clear();
        }
        assert!(
            output.shapes.iter().any(|s| match &s.shape {
                egui::Shape::Text(t)
                    if t.galley.job.text == "Trim Dynamic" && t.pos.x > 90.0 && t.pos.y > 100.0 =>
                {
                    s.clip_rect
                        .contains_rect(Rect::from_min_size(t.pos, t.galley.size()))
                        && t.pos.y + t.galley.size().y < 640.0
                }
                _ => false,
            }),
            "catalog's last brush label must not be clipped"
        );
    }
    #[test]
    fn alpha_and_texture_tiles_select_engine_assets() {
        let mut a = app("assets");
        frame(&mut a, vec![]);
        let out = frame(&mut a, vec![]);
        let p = text(&out, "Alpha", |p| p.y < 30.0);
        click(&mut a, p + vec2(4.0, 4.0));
        let out = frame(&mut a, vec![]);
        let p = text(&out, "Dots", |p| p.y > 30.0);
        click(&mut a, p + vec2(4.0, 4.0));
        assert_eq!(a.workspace.assets.alpha, Pattern::Dots);
        a.workspace.dropdown = None;
        let out = frame(&mut a, vec![]);
        let p = text(&out, "Texture", |p| p.y < 30.0);
        click(&mut a, p + vec2(4.0, 4.0));
        let out = frame(&mut a, vec![]);
        let p = text(&out, "Grain", |p| p.y > 30.0);
        click(&mut a, p + vec2(4.0, 4.0));
        assert_eq!(a.workspace.assets.texture, Pattern::Grain);
    }

    #[test]
    fn compact_palette_fits_working_set_and_selects_advanced_brushes() {
        let mut a = app("compact-palette");
        frame(&mut a, vec![]);
        let out = frame(&mut a, vec![]);
        let top = text(&out, "Brushes", |p| p.x < 200.0);
        let modifiers = text(&out, "Modifiers", |p| p.x < 200.0);
        assert!(
            modifiers.y - top.y < 550.0,
            "palette must keep modifiers within reach"
        );
        let snake = text(&out, "Snake Hook", |p| p.x < 200.0);
        click(&mut a, snake + vec2(6.0, 3.0));
        assert_eq!(a.session.brush.kind, BrushKind::SnakeHook);
        let out = frame(&mut a, vec![]);
        let button = text(
            &out,
            &format!("All ({})", BrushKind::ALL.len()),
            |p| p.x < 300.0,
        );
        click(&mut a, button + vec2(5.0, 3.0));
        assert!(a.workspace.brush_catalog_open());
    }

    #[test]
    fn mask_tab_selects_real_tools_and_catalog_search_finds_layer() {
        let mut a = app("mask-library");
        frame(&mut a, vec![]);
        let out = frame(&mut a, vec![]);
        let tab = text(&out, "Mask", |p| p.x < 200.0 && p.y > 140.0);
        click(&mut a, tab + vec2(4.0, 3.0));
        let out = frame(&mut a, vec![]);
        let rect = text(&out, "Mask Rect", |p| p.x < 200.0);
        click(&mut a, rect + vec2(4.0, 3.0));
        assert_eq!(a.session.brush.kind, BrushKind::MaskRect);
        assert_eq!(a.workspace.mask_brush, BrushKind::MaskRect);
        assert!(!a.session.brush.paint);
        a.workspace.select_brush(&mut a.session.brush, BrushKind::Draw);
        assert_eq!(a.workspace.mask_brush, BrushKind::MaskRect);
        assert!(a.session.brush.sculpt);
        a.workspace.open_brush_catalog(pos2(500.0, 100.0));
        a.workspace.brush_ui.search = "Layer".into();
        frame(&mut a, vec![]);
        let out = frame(&mut a, vec![]);
        let layer = text(&out, "Layer", |p| p.x > 300.0 && p.y > 200.0);
        click(&mut a, layer + vec2(4.0, 3.0));
        assert_eq!(a.session.brush.kind, BrushKind::Layer);
    }
}

/// Alpha › Wrap (ZBrush: Wrap Mode) as 0–100: how far the alpha and texture follow the
/// surface round a curve instead of lying flat (flat streaks where the form turns away).
fn wrap_slider(ui: &mut Ui, wrap: &mut f32) {
    let mut percent = *wrap * 100.0;
    if zslider(ui, "Wrap", &mut percent, 0.0..=100.0, false, false, 0) {
        *wrap = (percent / 100.0).clamp(0.0, 1.0);
    }
}
