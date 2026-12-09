//! ZBrush-style workspace shell.
//!
//! Every palette lives in the menu bar and opens there as a dropdown; any palette
//! can also be docked into one of four trays (left, right, top, bottom), where
//! it collapses, scrolls by pen drag, and can be dragged between trays by its ◉
//! button. Fixed shelves hold the live sculpt controls: the top shelf (mode,
//! add/subtract, intensity, size), the left shelf (brush / material thumbnails
//! and the colour picker) and the right shelf (navigation toggles).
//!
//! Palette placement is data. Adding a palette means one `PaletteId` variant, its
//! defaults, and a `palette_body` arm built from `sec` sections and the widget
//! helpers; the shell supplies docking, collapsing, scrolling and persistence.

use crate::sculpt::{Brush, BrushKind};
use crate::subtool::Deform;
use crate::curve_tube::Tube;
use egui::ecolor::{hsv_from_rgb, rgb_from_hsv};
use egui::{
    Align, Align2, Color32, ColorImage, Context, CornerRadius, FontId, Frame, Id, Layout, Margin,
    Pos2, Rect, RichText, ScrollArea, Sense, Stroke, StrokeKind, TextureHandle, TextureId,
    TextureOptions, Ui, UiBuilder, Vec2, pos2, vec2,
};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
#[path = "brush_ui.rs"]
mod brush_ui;
#[path = "custom_shelf.rs"]
mod custom_shelf;
#[path = "lightbox.rs"]
pub(crate) mod lightbox;
use custom_shelf::ShelfSource;
#[path = "shelves.rs"]
pub(crate) mod shelves;
pub use shelves::ShelfSide;

// ---------------------------------------------------------------- theme tokens
pub const BACKGROUND: Color32 = Color32::from_rgb(14, 15, 16); // canvas
/// Text on the dark chips over the canvas and on brush-code chips: always light, whatever
/// the interface theme (the canvas is not themed).
const CANVAS_TEXT: Color32 = Color32::from_rgb(230, 232, 234);
const CANVAS_TEXT2: Color32 = Color32::from_rgb(180, 186, 193);
/// Inset of the document frame drawn inside the canvas, in points. Like ZBrush, the margin
/// between the frame and the canvas edge always navigates, even over the model.
pub const FRAME_INSET: f32 = 40.0;
/// Document › Back › Border width range (points).
pub const FRAME_INSETS: std::ops::RangeInclusive<f32> = 8.0..=120.0;
/// The interface colours of the current theme (Preferences › Theme). Each token below is
/// a function so the whole interface follows a theme change on the next frame.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Palette {
    pub bg0: Color32,
    pub bg1: Color32,
    pub bg2: Color32,
    pub bg3: Color32,
    pub bg4: Color32,
    pub head: Color32,
    pub tile: Color32,
    pub shelf: Color32,
    pub line: Color32,
    pub line2: Color32,
    pub fg: Color32,
    pub fg2: Color32,
    pub fg3: Color32,
    pub acc: Color32,
    pub acc_fg: Color32,
    pub acc_text: Color32,
    pub acc_dim: Color32,
    pub acc_fill: Color32,
}

/// Klay's own dark theme, exactly as the readability pass set it.
pub const KLAY_DARK: Palette = Palette {
    bg0: Color32::from_rgb(20, 23, 26),     // value fields, text fields
    bg1: Color32::from_rgb(26, 29, 32),     // trays, palette bodies
    bg2: Color32::from_rgb(29, 32, 35),     // menubar, status bar
    bg3: Color32::from_rgb(42, 47, 52),     // buttons, slider bars
    bg4: Color32::from_rgb(54, 60, 66),     // hover
    head: Color32::from_rgb(38, 42, 46),    // palette title bars
    tile: Color32::from_rgb(34, 38, 42),    // thumbnails, brush tiles, subtool rows
    shelf: Color32::from_rgb(22, 25, 27),   // left and right shelves
    line: Color32::from_rgb(11, 12, 13),
    line2: Color32::from_rgb(47, 53, 58),   // dividers inside trays
    fg: Color32::from_rgb(230, 232, 234),
    fg2: Color32::from_rgb(180, 186, 193),
    fg3: Color32::from_rgb(138, 145, 153),
    acc: Color32::from_rgb(232, 134, 90),
    acc_fg: Color32::from_rgb(26, 16, 10),
    acc_text: Color32::from_rgb(240, 162, 125), // accent as text on the panels
    acc_dim: Color32::from_rgb(58, 42, 34),     // selected tiles, rows, toggles
    acc_fill: Color32::from_rgb(74, 58, 49),    // slider fill
};

static THEME: std::sync::RwLock<Option<Palette>> = std::sync::RwLock::new(None);

/// The palette in use.
pub fn palette() -> Palette {
    THEME.read().ok().and_then(|g| *g).unwrap_or(KLAY_DARK)
}

fn set_palette(p: Palette) {
    if let Ok(mut g) = THEME.write() {
        *g = Some(p);
    }
}

#[allow(non_snake_case)] fn BG0() -> Color32 { palette().bg0 }
#[allow(non_snake_case)] fn BG1() -> Color32 { palette().bg1 }
#[allow(non_snake_case)] fn BG2() -> Color32 { palette().bg2 }
#[allow(non_snake_case)] fn BG3() -> Color32 { palette().bg3 }
#[allow(non_snake_case)] fn BG4() -> Color32 { palette().bg4 }
#[allow(non_snake_case)] fn HEAD() -> Color32 { palette().head }
#[allow(non_snake_case)] fn TILE() -> Color32 { palette().tile }
#[allow(non_snake_case)] fn SHELF() -> Color32 { palette().shelf }
#[allow(non_snake_case)] fn LINE() -> Color32 { palette().line }
#[allow(non_snake_case)] fn LINE2() -> Color32 { palette().line2 }
#[allow(non_snake_case)] fn FG() -> Color32 { palette().fg }
#[allow(non_snake_case)] fn FG2() -> Color32 { palette().fg2 }
#[allow(non_snake_case)] fn FG3() -> Color32 { palette().fg3 }
#[allow(non_snake_case)] fn ACC() -> Color32 { palette().acc }
#[allow(non_snake_case)] fn ACC_FG() -> Color32 { palette().acc_fg }
#[allow(non_snake_case)] fn ACC_TEXT() -> Color32 { palette().acc_text }
#[allow(non_snake_case)] fn ACC_DIM() -> Color32 { palette().acc_dim }
#[allow(non_snake_case)] fn ACC_FILL() -> Color32 { palette().acc_fill }
#[allow(non_snake_case)] fn ACC_LINE() -> Color32 { palette().acc }

/// A theme as the user sees it: a name and three colours (panels, text, accent); every
/// other interface colour is derived from them (`ThemeSpec::palette`).
#[derive(Clone, Debug, PartialEq)]
pub struct ThemeSpec {
    pub name: String,
    pub panel: [u8; 3],
    pub text: [u8; 3],
    pub accent: [u8; 3],
}

impl ThemeSpec {
    fn new(name: &str, panel: [u8; 3], text: [u8; 3], accent: [u8; 3]) -> Self {
        Self { name: name.to_string(), panel, text, accent }
    }

    /// The built-in themes; the first is Klay's own.
    pub fn presets() -> Vec<ThemeSpec> {
        vec![
            Self::new("Klay Dark", [26, 29, 32], [230, 232, 234], [232, 134, 90]),
            Self::new("ZBrush Classic", [46, 46, 46], [214, 214, 214], [236, 152, 44]),
            Self::new("Graphite Blue", [27, 31, 38], [226, 231, 238], [92, 154, 236]),
            Self::new("Moss", [27, 31, 28], [226, 232, 226], [128, 192, 112]),
            Self::new("Plum", [32, 27, 34], [234, 228, 236], [204, 120, 214]),
            Self::new("Studio Light", [226, 228, 231], [28, 30, 34], [210, 98, 52]),
            Self::new("High Contrast", [8, 8, 8], [255, 255, 255], [255, 204, 0]),
        ]
    }

    /// Every interface colour from the three: surfaces step lighter (on a dark theme) or
    /// darker (on a light one) from the panel colour, text fades toward it for the quieter
    /// levels, and the accent tints selections.
    pub fn palette(&self) -> Palette {
        let preset = &Self::presets()[0];
        if self.panel == preset.panel && self.text == preset.text && self.accent == preset.accent {
            return KLAY_DARK;
        }
        let c = |v: [u8; 3]| Color32::from_rgb(v[0], v[1], v[2]);
        let (panel, text, accent) = (c(self.panel), c(self.text), c(self.accent));
        let luma = |c: Color32| (0.2126 * c.r() as f32 + 0.7152 * c.g() as f32 + 0.0722 * c.b() as f32) / 255.0;
        let light = luma(panel) > 0.5;
        let mix = |a: Color32, b: Color32, t: f32| {
            let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round().clamp(0.0, 255.0) as u8;
            Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
        };
        // k > 0 steps away from the panel toward contrast, k < 0 the other way.
        let step = |k: f32| {
            let (up, down) = if light { (Color32::BLACK, Color32::WHITE) } else { (Color32::WHITE, Color32::BLACK) };
            if k >= 0.0 { mix(panel, up, k * 0.45) } else { mix(panel, down, -k) }
        };
        let line = mix(panel, Color32::BLACK, if light { 0.35 } else { 0.6 });
        let bg3 = step(0.15);
        let acc_fg = if luma(accent) > 0.45 { mix(accent, Color32::BLACK, 0.9) } else { Color32::WHITE };
        Palette {
            bg0: step(-0.25),
            bg1: panel,
            bg2: step(0.04),
            bg3,
            bg4: step(0.25),
            head: step(0.12),
            tile: step(0.07),
            shelf: step(-0.15),
            line,
            line2: step(0.17),
            fg: text,
            fg2: mix(text, panel, 0.25),
            fg3: mix(text, panel, 0.45),
            acc: accent,
            acc_fg,
            acc_text: if light { mix(accent, text, 0.25) } else { mix(accent, text, 0.25) },
            acc_dim: mix(panel, accent, 0.18),
            acc_fill: mix(bg3, accent, 0.22),
        }
    }

    fn encode(&self) -> String {
        let rgb = |c: [u8; 3]| format!("{},{},{}", c[0], c[1], c[2]);
        format!("customtheme|{}|{}|{}|{}\n", self.name.replace('|', "/"), rgb(self.panel), rgb(self.text), rgb(self.accent))
    }

    fn decode(parts: &[&str]) -> Option<Self> {
        let rgb = |s: &str| -> Option<[u8; 3]> {
            let v: Vec<u8> = s.split(',').map(|x| x.parse().ok()).collect::<Option<_>>()?;
            v.try_into().ok()
        };
        match parts {
            [name, panel, text, accent] if !name.is_empty() => {
                Some(Self { name: name.to_string(), panel: rgb(panel)?, text: rgb(text)?, accent: rgb(accent)? })
            }
            _ => None,
        }
    }
}

const MENUBAR_H: f32 = 30.0;
const SHELF_H: f32 = 70.0;
const STATUS_H: f32 = 26.0;
const LEFT_SHELF_W: f32 = 100.0;
const RIGHT_SHELF_W: f32 = 64.0;
const DIVIDER_W: f32 = 7.0;
const HEADER_H: f32 = 34.0;
const SECTION_H: f32 = 30.0;
const SECTION_W: f32 = 250.0; // section width in horizontal trays
/// Preferences › Interface › UI scale steps.
pub const UI_SCALES: [f32; 8] = [0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0];
/// Height of sliders, segmented buttons and plain buttons.
const CONTROL_H: f32 = 26.0;
const DROPDOWN_W: f32 = 360.0;
const NC: &str = "Not connected";

/// Inter at a weight: the interface font (bundled, OFL).
fn font(size: f32, weight: Weight) -> FontId {
    match weight {
        Weight::Regular => FontId::proportional(size),
        Weight::Medium => FontId::new(size, egui::FontFamily::Name("medium".into())),
        Weight::SemiBold => FontId::new(size, egui::FontFamily::Name("semibold".into())),
    }
}

#[derive(Clone, Copy)]
enum Weight {
    Regular,
    Medium,
    SemiBold,
}

/// Small capitals for section titles and captions: upper case with a little tracking.
fn caps(text: &str, size: f32, color: Color32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        &text.to_uppercase(),
        0.0,
        egui::TextFormat {
            font_id: font(size, Weight::SemiBold),
            color,
            extra_letter_spacing: size * 0.06,
            ..Default::default()
        },
    );
    job
}

// ---------------------------------------------------------------- layout model
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    Top,
    Left,
    Right,
    Bottom,
}

impl Side {
    pub const ALL: [Self; 4] = [Self::Top, Self::Left, Self::Right, Self::Bottom];
    pub fn name(self) -> &'static str {
        match self {
            Self::Top => "Top",
            Self::Left => "Left",
            Self::Right => "Right",
            Self::Bottom => "Bottom",
        }
    }
    fn horizontal(self) -> bool {
        matches!(self, Self::Top | Self::Bottom)
    }
    fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|v| v.name() == s)
    }
}

/// Where a palette lives: only in the menu bar, or docked in a tray.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Place {
    Menu,
    Tray(Side),
}

impl Place {
    fn name(self) -> &'static str {
        match self {
            Self::Menu => "Menu",
            Self::Tray(side) => side.name(),
        }
    }
    fn parse(s: &str) -> Option<Self> {
        if s == "Menu" {
            Some(Self::Menu)
        } else {
            Side::parse(s).map(Self::Tray)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PaletteId {
    /// 3D Print (ZBrush: 3D Print Hub): real-world size, STL export, slicer, checks.
    Print,
    Alpha,
    Brush,
    Document,
    Edit,
    Light,
    Masking,
    Material,
    Mesh,
    Performance,
    Preferences,
    Stroke,
    Symmetry,
    Texture,
    Transform,
    View,
    Workspace,
}

impl PaletteId {
    /// Alphabetical, which is also the menu bar order.
    pub const ALL: [Self; 17] = [
        Self::Print,
        Self::Alpha,
        Self::Brush,
        Self::Document,
        Self::Edit,
        Self::Light,
        Self::Masking,
        Self::Material,
        Self::Mesh,
        Self::Performance,
        Self::Preferences,
        Self::Stroke,
        Self::Symmetry,
        Self::Texture,
        Self::Transform,
        Self::View,
        Self::Workspace,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::Print => "3D Print",
            Self::Alpha => "Alpha",
            Self::Brush => "Brush",
            Self::Document => "Document",
            Self::Edit => "Edit",
            Self::Light => "Light",
            Self::Masking => "Masking",
            Self::Material => "Material",
            Self::Mesh => "Mesh",
            Self::Performance => "Performance",
            Self::Preferences => "Preferences",
            Self::Stroke => "Stroke",
            Self::Symmetry => "Symmetry",
            Self::Texture => "Texture",
            Self::Transform => "Transform",
            Self::View => "View",
            Self::Workspace => "Workspace",
        }
    }
    fn defaults(self) -> (Place, bool) {
        match self {
            Self::Brush | Self::Symmetry => (Place::Tray(Side::Left), true),
            Self::Edit | Self::Material | Self::Mesh => (Place::Tray(Side::Right), true),
            Self::Performance => (Place::Tray(Side::Bottom), false),
            _ => (Place::Menu, true),
        }
    }
    fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.name() == s)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PaletteState {
    pub id: PaletteId,
    pub place: Place,
    pub open: bool,
}

/// Document › Back and Border (ZBrush): the canvas background colour with a vertical
/// gradient, and the colour of the border around the document frame. Colours are sRGB.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct DocumentLook {
    pub back: [u8; 3],
    /// Gradient strength: 0 is flat, 1 the strongest light-to-dark ramp.
    pub range: f32,
    /// Height (0 top, 1 bottom) where the gradient crosses the back colour.
    pub center: f32,
    /// Softness of the gradient: 0 is a hard edge, 1 a ramp over the whole height.
    pub rate: f32,
    pub border: [u8; 3],
    /// Width of the border between the document frame and the canvas edge (points): the
    /// margin that always navigates, even over the model.
    pub inset: f32,
}

impl Default for DocumentLook {
    fn default() -> Self {
        Self { back: [24, 25, 28], range: 0.2, center: 0.5, rate: 1.0, border: [12, 13, 14], inset: FRAME_INSET }
    }
}

impl DocumentLook {
    /// The background at `v` (0 top to 1 bottom of the document), 0..1 sRGB; the shader
    /// (`fs_background`) does the same.
    pub fn back_at(&self, v: f32) -> [f32; 3] {
        let half = (self.rate * 0.5).max(1e-3);
        let t = ((v - (self.center - half)) / (2.0 * half)).clamp(0.0, 1.0);
        let light = 1.0 - t * t * (3.0 - 2.0 * t);
        self.back.map(|c| (c as f32 / 255.0 + (light - 0.5) * self.range * 0.5).clamp(0.0, 1.0))
    }

    fn encode(&self) -> String {
        let rgb = |c: [u8; 3]| format!("{},{},{}", c[0], c[1], c[2]);
        format!("document|{}|{:.3}|{:.3}|{:.3}|{}|{:.0}\n", rgb(self.back), self.range, self.center, self.rate, rgb(self.border), self.inset)
    }

    fn decode(parts: &[&str]) -> Option<Self> {
        let rgb = |s: &str| -> Option<[u8; 3]> {
            let v: Vec<u8> = s.split(',').map(|x| x.parse().ok()).collect::<Option<_>>()?;
            v.try_into().ok()
        };
        let unit = |s: &str| s.parse::<f32>().ok().map(|x| x.clamp(0.0, 1.0));
        match parts {
            // Workspaces from before the border width had five fields.
            [back, range, center, rate, border, rest @ ..] if rest.len() <= 1 => Some(Self {
                back: rgb(back)?,
                range: unit(range)?,
                center: unit(center)?,
                rate: unit(rate)?,
                border: rgb(border)?,
                inset: rest
                    .first()
                    .and_then(|s| s.parse::<f32>().ok())
                    .map_or(FRAME_INSET, |v| v.clamp(*FRAME_INSETS.start(), *FRAME_INSETS.end())),
            }),
            _ => None,
        }
    }
}

/// Document dialogs (see `Workspace::doc_dialog`).
#[derive(Clone, Debug, PartialEq)]
pub enum DocDialog {
    Revert,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DockLayout {
    /// Order within a tray is the order in this list.
    pub palettes: Vec<PaletteState>,
    /// Sections whose state differs from their default, keyed "palette/section".
    pub sections: BTreeMap<String, bool>,
    pub left_tray: bool,
    pub right_tray: bool,
    pub tray_width: f32,
    /// Preferences › Interface › UI scale: the whole interface's size (1 = 100 %).
    pub ui_scale: f32,
    /// Preferences › Theme: the theme in use (a preset's or a custom theme's name) and the
    /// user's own themes.
    pub theme: String,
    pub custom_themes: Vec<ThemeSpec>,
    pub lightbox_rows: u8,
    /// The items of the top, left, right and bottom shelves, in order (`shelves.rs`).
    pub shelves: [Vec<String>; 4],
    /// Preferences › Config: start from the stored config (and its startup document)
    /// instead of the last session.
    pub start_from_stored: bool,
    /// Preferences › Updates: look for a newer release, and a release the user skipped.
    pub check_updates: bool,
    pub skip_version: String,
    /// Document › Back / Border, saved with the workspace (ZBrush: Save As Startup Doc).
    pub document: DocumentLook,
    /// Performance › Drawing: dense parts of the model drawn as points.
    pub dense_points: bool,
    /// 3D Print: unit, print scale, Z up and the slicer.
    pub print: crate::print::Settings,
}

impl Default for DockLayout {
    fn default() -> Self {
        Self {
            palettes: PaletteId::ALL
                .into_iter()
                .map(|id| {
                    let (place, open) = id.defaults();
                    PaletteState { id, place, open }
                })
                .collect(),
            sections: BTreeMap::new(),
            left_tray: true,
            right_tray: true,
            tray_width: 284.0,
            ui_scale: 1.0,
            theme: "Klay Dark".to_string(),
            custom_themes: Vec::new(),
            lightbox_rows: 2,
            shelves: ShelfSide::ALL.map(shelves::default_items),
            start_from_stored: false,
            check_updates: true,
            skip_version: String::new(),
            document: DocumentLook::default(),
            dense_points: true,
            print: crate::print::Settings::default(),
        }
    }
}

impl DockLayout {
    /// The theme in use: a preset or a custom theme by name, Klay Dark when neither.
    pub fn current_theme(&self) -> ThemeSpec {
        self.custom_themes
            .iter()
            .find(|t| t.name == self.theme)
            .cloned()
            .or_else(|| ThemeSpec::presets().into_iter().find(|t| t.name == self.theme))
            .unwrap_or_else(|| ThemeSpec::presets().remove(0))
    }

    pub fn palette(&self, id: PaletteId) -> &PaletteState {
        self.palettes.iter().find(|p| p.id == id).unwrap()
    }
    fn palette_mut(&mut self, id: PaletteId) -> &mut PaletteState {
        self.palettes.iter_mut().find(|p| p.id == id).unwrap()
    }
    pub fn in_tray(&self, side: Side) -> Vec<PaletteState> {
        self.palettes
            .iter()
            .filter(|p| p.place == Place::Tray(side))
            .cloned()
            .collect()
    }
    pub fn tray_open(&self, side: Side) -> bool {
        match side {
            Side::Left => self.left_tray,
            Side::Right => self.right_tray,
            _ => true,
        }
    }
    fn set_tray_open(&mut self, side: Side, open: bool) {
        match side {
            Side::Left => self.left_tray = open,
            Side::Right => self.right_tray = open,
            _ => {}
        }
    }

    /// Move a palette to `place`, before `before` when that palette is already there,
    /// else to the end. Docking into a closed tray opens it.
    pub fn move_palette(&mut self, id: PaletteId, place: Place, before: Option<PaletteId>) {
        if before == Some(id) {
            return;
        }
        let Some(index) = self.palettes.iter().position(|p| p.id == id) else {
            return;
        };
        let mut palette = self.palettes.remove(index);
        palette.place = place;
        let index = before
            .and_then(|target| {
                self.palettes
                    .iter()
                    .position(|p| p.id == target && p.place == place)
            })
            .unwrap_or(self.palettes.len());
        self.palettes.insert(index, palette);
        if let Place::Tray(side) = place {
            self.set_tray_open(side, true);
        }
    }

    fn encode(&self) -> String {
        let mut text = String::from("# Klay workspace v2\n");
        text.push_str(&format!(
            "trays|{}|{}|{:.0}\n",
            self.left_tray, self.right_tray, self.tray_width
        ));
        for p in &self.palettes {
            text.push_str(&format!(
                "palette|{}|{}|{}\n",
                p.id.name(),
                p.place.name(),
                p.open
            ));
        }
        for (key, open) in &self.sections {
            text.push_str(&format!("section|{key}|{open}\n"));
        }
        if self.theme != "Klay Dark" {
            text.push_str(&format!("theme|{}\n", self.theme.replace('|', "/")));
        }
        for t in &self.custom_themes {
            text.push_str(&t.encode());
        }
        for side in ShelfSide::ALL {
            let items = &self.shelves[side as usize];
            if *items != shelves::default_items(side) {
                text.push_str(&format!("shelf|{}|{}\n", side.name(), items.join(";")));
            }
        }
        if self.start_from_stored {
            text.push_str("startup|stored\n");
        }
        if !self.check_updates {
            text.push_str("updates|off\n");
        }
        if !self.dense_points {
            text.push_str("points|off\n");
        }
        if self.lightbox_rows != 2 {
            text.push_str(&format!("lightboxrows|{}\n", self.lightbox_rows));
        }
        if !self.skip_version.is_empty() {
            text.push_str(&format!("skipversion|{}\n", self.skip_version));
        }
        if (self.ui_scale - 1.0).abs() > 1e-3 {
            text.push_str(&format!("scale|{:.2}\n", self.ui_scale));
        }
        if self.document != DocumentLook::default() {
            text.push_str(&self.document.encode());
        }
        if self.print != crate::print::Settings::default() {
            text.push_str(&self.print.encode());
        }
        text
    }

    fn decode(text: &str) -> Self {
        let defaults = Self::default();
        let mut result = Self {
            palettes: Vec::new(),
            sections: BTreeMap::new(),
            ..defaults.clone()
        };
        let (mut shelf_lines, mut old_top, mut old_right, mut old_mine) = (false, None, None, None);
        for line in text.lines() {
            let parts: Vec<_> = line.split('|').collect();
            match parts.as_slice() {
                ["trays", left, right, width] => {
                    if let (Ok(l), Ok(r)) = (left.parse(), right.parse()) {
                        result.left_tray = l;
                        result.right_tray = r;
                    }
                    if let Ok(w) = width.parse::<f32>() {
                        // 262 was the default before the readability pass widened trays.
                        result.tray_width = if (w - 262.0).abs() < 0.01 { 284.0 } else { w.clamp(200.0, 420.0) };
                    }
                }
                ["palette", id, place, open] => {
                    let (Some(id), Some(place), Ok(open)) =
                        (PaletteId::parse(id), Place::parse(place), open.parse())
                    else {
                        continue;
                    };
                    if !result.palettes.iter().any(|p| p.id == id) {
                        result.palettes.push(PaletteState { id, place, open });
                    }
                }
                ["section", key, open] => {
                    if let Ok(open) = open.parse() {
                        result.sections.insert((*key).to_string(), open);
                    }
                }
                ["theme", name] => result.theme = (*name).to_string(),
                ["customtheme", rest @ ..] => {
                    if let Some(t) = ThemeSpec::decode(rest) {
                        result.custom_themes.retain(|c| c.name != t.name);
                        result.custom_themes.push(t);
                    }
                }
                ["shelf", side, list] => {
                    if let Some(side) = ShelfSide::parse(side) {
                        let mut items: Vec<String> = Vec::new();
                        for id in list.split(';').map(shelves::current_id).filter(|id| shelves::known(id)) {
                            if id == "sep" || id == "space" || !items.iter().any(|x| x == id) {
                                items.push(id.to_string());
                            }
                        }
                        result.shelves[side as usize] = items;
                        shelf_lines = true;
                    }
                }
                // Before 0.25 the top and right shelves were groups and My shelf a list.
                ["topshelf", list] => old_top = Some(list.to_string()),
                ["rightshelf", list] => old_right = Some(list.to_string()),
                ["myshelf", list] => old_mine = Some(list.to_string()),
                ["startup", "stored"] => result.start_from_stored = true,
                ["updates", "off"] => result.check_updates = false,
                ["points", "off"] => result.dense_points = false,
                ["lightboxrows", value] => {
                    if let Ok(rows) = value.parse::<u8>() {
                        result.lightbox_rows = rows.clamp(1, 4);
                    }
                }
                ["skipversion", v] => result.skip_version = (*v).to_string(),
                ["scale", value] => {
                    if let Ok(v) = value.parse::<f32>() {
                        result.ui_scale = v.clamp(UI_SCALES[0], UI_SCALES[UI_SCALES.len() - 1]);
                    }
                }
                ["document", rest @ ..] => {
                    if let Some(d) = DocumentLook::decode(rest) {
                        result.document = d;
                    }
                }
                ["print", rest @ ..] => {
                    if let Some(p) = crate::print::Settings::decode(rest) {
                        result.print = p;
                    }
                }
                _ => {}
            }
        }
        if !shelf_lines && (old_top.is_some() || old_right.is_some() || old_mine.is_some()) {
            result.shelves = shelves::migrate(old_top.as_deref(), old_right.as_deref(), old_mine.as_deref());
        }
        // New palettes appear automatically when an older workspace is loaded.
        for palette in defaults.palettes {
            if !result.palettes.iter().any(|p| p.id == palette.id) {
                result.palettes.push(palette);
            }
        }
        result
    }
}

/// A long operation under way, for the progress line over the canvas.
#[derive(Clone, Debug, PartialEq)]
pub struct JobNotice {
    pub name: String,
    pub secs: f32,
    /// The button stops the operation keeping what it has (Dynamics) instead of cancelling.
    pub stop: bool,
}

// ---------------------------------------------------------------- app interface
pub struct Model<'a> {
    pub brush: &'a mut Brush,
    /// Primitive and resolution used by New, Append and Rebuild.
    pub primitive: &'a mut crate::primitive::Settings,
    pub status: &'a str,
    pub can_undo: bool,
    pub can_redo: bool,
    pub history_bytes: usize,
    pub vertices: usize,
    pub triangles: usize,
    pub chunks: usize,
    /// Active subdivision level.
    pub level: usize,
    /// Vertex count of every level, lowest first.
    pub levels: &'a [usize],
    /// Vertices the next Divide would produce.
    pub next_level_vertices: usize,
    /// Divide is refused above this many vertices.
    pub vertex_budget: &'a mut usize,
    /// Memory held by all levels.
    pub levels_bytes: usize,
    /// GPU memory held by the levels that are shown or cached.
    pub gpu_level_bytes: u64,
    pub fps: f32,
    pub frame_ms: f32,
    pub stroke_ms: f32,
    pub upload_ms: f32,
    pub render_ms: f32,
    pub adapter: &'a str,
    /// What GPU culling drew in a recent frame (`None`: not culled), and whether this GPU
    /// can draw points (64-bit atomics).
    pub drawn: Option<crate::render::CullCounts>,
    pub points_supported: bool,
    /// World X, Y, Z axes in view space as (right, up, towards-camera) components, for
    /// the axis gizmo.
    pub axes: [[f32; 3]; 3],
    /// Every subtool, in list order.
    pub subtools: &'a [SubToolRow],
    pub selection_sets: &'a [crate::selection_set::Set],
    /// RAM held by parked subtools (packed stacks and their undo lists).
    pub parked_bytes: usize,
    /// GPU memory held by the stand-ins of parked subtools.
    pub stand_in_bytes: u64,
    /// The project's file, used by Save and Revert (Open, Save As and the subtool and OBJ
    /// files are picked in the desktop's file dialog).
    pub project_path: &'a mut String,
    /// Mesh › Morph Target: the level (0-based) of the active subtool's stored target.
    pub morph_level: Option<usize>,
    /// Mesh › Layers of the active subtool: name, visible, recording, intensity.
    pub layers: Vec<(String, bool, bool, f32)>,
    /// Edit › History: steps that can be undone (oldest first) and redone (next first).
    pub undo_names: &'a [String],
    pub redo_names: Vec<String>,
    /// Polygroups and hidden triangles at the shown level of the active subtool.
    pub groups: usize,
    pub hidden: usize,
    /// Creased edges at the shown level of the active subtool.
    pub creases: usize,
    /// Subdivision levels frozen on the active subtool (0 for none).
    pub frozen_levels: usize,
    /// The GPU can show polygroup colours.
    pub polyframe_supported: bool,
    /// Wedge settings, whether Wedge is on for the active subtool, why it cannot run (if
    /// it cannot), and about how many vertices it would make.
    pub wedge: &'a mut crate::wedge::Settings,
    pub wedge_on: bool,
    pub wedge_refusal: Option<&'a str>,
    pub wedge_estimate: usize,
    /// 3D Print: the box around the visible subtools (Klay units), the last check, and
    /// whether the model changed since.
    pub print_extent: Option<glam::Vec3>,
    pub print_report: Option<&'a crate::print::Report>,
    pub print_stale: bool,
    /// The pen in use or found, or why pen pressure is unavailable.
    pub tablet: &'a str,
    /// Whether pen pressure is being read.
    pub tablet_on: bool,
    /// Pressure of the pen moving the pointer; `None` for a mouse.
    pub pressure: Option<f32>,
}

/// One line of the SubTool list.
pub struct SubToolRow {
    pub id: u64,
    pub name: String,
    pub folder: String,
    pub transpose_selected: bool,
    pub visible: bool,
    pub active: bool,
    /// Vertices at the level it is shown at.
    pub vertices: usize,
    pub level: usize,
    pub top: usize,
    /// RAM it holds: the full stack when active, the packed form when parked.
    pub bytes: usize,
    /// False for a parked subtool whose stand-in did not fit on the GPU.
    pub drawn: bool,
    /// How it joins the subtools above it.
    pub boolean: crate::boolean::BoolOp,
}

struct RenameSubTool {
    id: u64,
    name: String,
    focus: bool,
}

#[derive(Default)]
pub struct Actions {
    pub lightbox: Option<lightbox::Action>,
    pub rebuild: bool,
    pub export: bool,
    pub undo: bool,
    pub redo: bool,
    /// Add a subdivision level (ZBrush: Divide).
    pub divide: bool,
    /// Show this subdivision level (ZBrush: SDiv).
    pub level: Option<usize>,
    pub frame: bool,
    /// F11 / Preferences: switch the window to fullscreen and back.
    pub fullscreen: bool,
    /// Preferences › Config › Store Config: also save the model as the startup document
    /// (to this path).
    pub store_startup_doc: Option<PathBuf>,
    /// Preferences › Config › Delete stored config: the startup document goes too.
    pub delete_startup_doc: Option<PathBuf>,
    pub zoom: f32,
    pub view: Option<(f32, f32)>,
    /// SubTool list: make this one active.
    pub select_subtool: Option<usize>,
    pub rename_subtool: Option<(u64, String)>,
    pub subtool_folder: Option<(usize, String)>,
    pub transpose_select: Option<usize>,
    pub transpose_folder: Option<String>,
    pub transpose_clear: bool,
    pub save_selection_set: Option<String>,
    pub restore_selection_set: Option<(usize, crate::selection_set::Channel)>,
    pub delete_selection_set: Option<usize>,
    /// SubTool list: flip the visibility of this one.
    pub toggle_subtool: Option<usize>,
    pub append: bool,
    pub duplicate: bool,
    /// SubTool › Merge Down, Split Hidden, Groups Split, Extract.
    pub merge_down: bool,
    pub split_hidden: bool,
    pub groups_split: bool,
    pub extract: bool,
    /// SubTool › Project › ProjectAll.
    pub project_all: bool,
    pub retopo: Option<crate::retopo::Action>,
    /// SubTool › Transpose Master › TPoseMesh and TPose → SubT.
    pub tpose_mesh: bool,
    pub tpose_subt: bool,
    pub delete: bool,
    /// Move the active subtool up (-1) or down (+1) in the list.
    pub move_subtool: i32,
    /// A Deformation slider was released at this value.
    pub deform: Option<(Deform, f32)>,
    /// A Masking palette button (ZBrush: Masking > Invert, Clear, Mask All, Blur, Sharpen).
    pub mask: Option<crate::mask::MaskOp>,
    pub new_project: bool,
    pub open: bool,
    pub save: bool,
    /// Document › Save As (to a file picked in a dialog, which becomes the project's),
    /// Revert, Snapshot.
    pub save_as: bool,
    pub revert: bool,
    pub snapshot: bool,
    /// SubTool: save the active subtool alone, add the subtools of a file, export the
    /// active subtool as OBJ.
    pub save_subtool: bool,
    pub load_subtools: bool,
    pub export_subtool: bool,
    /// SubTool › Export glTF: the active subtool alone as a `.glb`.
    pub export_subtool_gltf: bool,
    /// Document › Export glTF: the visible subtools as one `.glb` with the baked maps.
    pub export_gltf: bool,
    /// Document › Import Models.
    pub import_mesh: bool,
    pub update_obj: bool,
    /// Export STL (Document, 3D Print); 3D Print › Send to the slicer, Check.
    pub export_stl: bool,
    pub send_slicer: bool,
    pub send_strata:bool,
    pub update_strata:bool,
    /// Document › Inca: Send to Inca (new objects), Update in Inca (the linked ones).
    pub send_inca: bool,
    pub update_inca: bool,
    pub print_check: bool,
    /// Mesh › Morph Target: StoreMT, DelMT, Switch.
    pub morph: Option<crate::MorphOp>,
    /// Edit › History: undo (negative) or redo (positive) this many steps.
    pub history_jump: Option<i64>,
    /// Preferences › QuickSave › QuickSave now.
    pub quicksave: bool,
    /// Mesh › Layers.
    pub layer: Option<crate::LayerOp>,
    /// Polygroups: one new group of the visible polygons (Ctrl + W).
    pub group_visible: bool,
    /// Visibility: show everything / swap hidden and visible.
    pub show_all: bool,
    pub invert_visibility: bool,
    /// Visibility › Grow (true) / Shrink (false).
    pub grow_visibility: Option<bool>,
    /// Polygroups › Auto Groups / Group By Normals (max angle, degrees).
    pub auto_groups: bool,
    pub group_by_normals: Option<u8>,
    /// Wedge: turn on (remeshing) or off / remesh now.
    pub wedge_toggle: bool,
    pub wedge_now: bool,
    /// Geometry: Del Higher / Del Lower.
    pub del_higher: bool,
    pub del_lower: bool,
    /// Geometry › Del Hidden, Close Holes; Deformation › Mirror And Weld.
    pub del_hidden: bool,
    pub close_holes: bool,
    /// Geometry › Repair Mesh.
    pub repair_mesh: bool,
    pub mirror_copy: bool,
    pub mirror_weld: bool,
    pub fill_color: bool,
    /// Deformation › Smart ReSym.
    pub smart_resym: bool,
    /// Geometry › Dynamic Subdiv › Apply.
    pub dynamic_apply: bool,
    /// Geometry › Panel Loops.
    pub panel_loops: bool,
    /// Spotlight › Load Image.
    pub spotlight_load: bool,
    /// Material › Load MatCap; Remove MatCap (the loaded MatCap's index among the loaded ones).
    pub matcap_load: bool,
    pub matcap_remove: Option<usize>,
    /// Document › Reference › Load Images (`Some(None)`: the views from the file names) or
    /// Front / Side / Back (`Some(Some(view))`: one picture into that view); a plane's
    /// Front / Side / Back / Top / Free places plane `k` again.
    pub reference_load: Option<Option<crate::reference::View>>,
    pub reference_view: Option<(usize, crate::reference::View)>,
    /// Geometry › FiberMesh › Accept.
    pub fiber_accept: bool,
    /// Geometry › Dynamics › Run Simulation.
    pub simulate: bool,
    /// Cancel on the progress line: drop the geometry job (or stop the simulation).
    pub cancel_job: bool,
    /// Right shelf › BPR: render the view now and show it on the canvas.
    pub bpr: bool,
    /// Document › Render › Render, Turntable.
    pub render: bool,
    pub turntable: bool,
    /// Tool › ZSphere › New ZSphere, Make Adaptive Skin.
    pub new_zsphere: bool,
    pub adaptive_skin: bool,
    /// Gizmo 3D: to the unmasked centre, or back to the subtool centre and world axes.
    pub gizmo_center: bool,
    pub gizmo_reset: bool,
    /// SubTool › Boolean: the active subtool's operation; Make Boolean Mesh.
    pub boolean_op: Option<crate::boolean::BoolOp>,
    pub make_boolean: bool,
    /// Geometry › ZRemesher, and whether Alt was held (the alternate layout).
    pub zremesh: bool,
    pub zremesh_alt: bool,
    /// Geometry › ZRemesher › Delete guides.
    pub delete_guides: bool,
    /// Geometry › Decimation › Decimate.
    pub decimate: bool,
    /// Geometry › Reconstruct Subdiv; Freeze SubDivision Levels (or Unfreeze).
    pub reconstruct: bool,
    pub freeze: bool,
    /// Geometry › Crease › Crease PG, Crease, UnCrease.
    pub crease: Option<crate::crease::CreaseOp>,
    /// Geometry › UV Map › Unwrap, Delete UVs.
    pub uv_unwrap: bool,
    pub uv_delete: bool,
    pub uv_pick: Option<glam::Vec2>,
    pub uv_edit: Option<crate::uv::Edit>,
    /// Geometry › Texture Maps › Bake Normal Map, Bake Displacement Map.
    pub bake: Option<crate::bake::Kind>,
    pub batch_maps: bool,
    pub cancel_batch_maps: bool,
}

/// The name of material `i`: from [`MATERIALS`], or a loaded MatCap's file name.
pub fn material_name(i: usize) -> String {
    crate::matcap::material_name(i)
}

/// The swatch colour of material `i`: its unpainted colour (white for a loaded MatCap,
/// whose picture carries the colour).
pub fn material_swatch(i: usize) -> Color32 {
    MATERIALS.get(i).map_or(Color32::WHITE, |m| m.0)
}

/// Brush › Tablet Pressure: what pen pressure scales and through which curves.
#[derive(Clone, Debug, PartialEq)]
pub struct TabletPressure {
    pub size: bool,
    pub intensity: bool,
    pub size_curve: crate::pressure::PressureCurve,
    pub intensity_curve: crate::pressure::PressureCurve,
}

/// Materials as egui colours, from [`crate::matcap::MATERIALS`]: Klay's procedural clays, then the MatCaps from `matcap::FIRST` on (in
/// `matcap::Look::ALL` order; the colour is each one's unpainted colour, sRGB). Loaded
/// MatCaps (Material › Load MatCap) come after the table: see [`material_name`].
pub const MATERIALS: [(Color32, &str); 16] = {
    let src = crate::matcap::MATERIALS;
    let mut out = [(Color32::WHITE, ""); 16];
    let mut i = 0;
    while i < src.len() {
        let ([r, g, b], name) = src[i];
        out[i] = (Color32::from_rgb(r, g, b), name);
        i += 1;
    }
    out
};

/// Top-shelf edit mode (ZBrush: Q / W / E / R). Draw sculpts; Move, Scale and Rotate drive the
/// Transpose action line (see `transform.rs`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Draw,
    Move,
    Scale,
    Rotate,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Draw => "Draw",
            Self::Move => "Move",
            Self::Scale => "Scale",
            Self::Rotate => "Rotate",
        }
    }
}

/// Slider popup opened at the cursor by a hotkey (ZBrush: S / U / I / O).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum QuickPopup {
    Size,
    Intensity,
    Rgb,
    Focal,
}

impl QuickPopup {
    fn label(self) -> &'static str {
        match self {
            Self::Size => "Draw Size",
            Self::Intensity => "Z Intensity",
            Self::Rgb => "RGB Intensity",
            Self::Focal => "Focal Shift",
        }
    }
}

/// A curve stroke on the canvas (see `crate::curve`): its pieces in logical pixels,
/// whether it is still being drawn, and whether the cursor is on it (it can be bent).
#[derive(Clone, Debug, Default)]
pub struct CurvePreview {
    pub pieces: Vec<Vec<Pos2>>,
    pub drawing: bool,
    pub hot: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RemeshSymmetry {
    #[default]
    Brush,
    Off,
    Force(crate::symmetry::Axis),
}

impl RemeshSymmetry {
    const ALL: [Self; 5] = [
        Self::Brush,
        Self::Off,
        Self::Force(crate::symmetry::Axis::X),
        Self::Force(crate::symmetry::Axis::Y),
        Self::Force(crate::symmetry::Axis::Z),
    ];

    fn label(self) -> &'static str {
        use crate::symmetry::Axis;
        match self {
            Self::Brush => "Brush symmetry",
            Self::Off => "Off",
            Self::Force(Axis::X) => "Force X",
            Self::Force(Axis::Y) => "Force Y",
            Self::Force(Axis::Z) => "Force Z",
        }
    }
}

pub struct Workspace {
    pub layout: DockLayout,
    pub canvas: Rect,
    pub focus: bool,
    lightbox: lightbox::Browser,
    /// A true modal: the app also uses this to suspend canvas input and shortcuts.
    pub about_open: bool,
    /// Document › Save As or Revert waiting for an answer.
    pub doc_dialog: Option<DocDialog>,
    logo: Option<TextureHandle>,
    pub subtract: bool,
    pub material: usize,
    /// Surface detail shading (the shader's reserved toggle).
    pub wireframe: bool,
    pub grid: bool,
    /// Perspective (true) or orthographic projection: `P`.
    pub perspective: bool,
    /// Mirror strokes across X: `X`.
    pub symmetry: bool,
    /// Symmetry › Y and Z mirrors, and Radial (axis, count).
    pub symmetry_y: bool,
    /// Deformation › Smart ReSym copies the negative side onto the positive one.
    pub resym_from_negative: bool,
    pub symmetry_z: bool,
    pub radial: bool,
    pub radial_axis: crate::symmetry::Axis,
    pub radial_count: f32,
    /// Brushes in Curve mode (ZBrush: Stroke › Curve), how much a curve is smoothed
    /// (times the brush's screen radius) and the dab step along it (times Draw Size).
    pub curve_kinds: Vec<BrushKind>,
    /// Brushes set to DragRect (true) or DragDot (false) (ZBrush: Stroke › DragRect,
    /// DragDot).
    pub drag_kinds: Vec<(BrushKind, bool)>,
    pub curve_smooth: f32,
    pub curve_step: f32,
    pub subdiv_smt: bool,
    pub subdiv_suv: bool,
    /// Stroke › Spacing (share of Draw Size between dabs), LazyMouse and LazyRadius
    /// (pixels the brush trails the cursor by).
    pub spacing: f32,
    /// View › Camera: perspective angle of view, degrees (vertical).
    pub fov: f32,
    /// Document › Import: centre and scale the import to a new primitive's size.
    pub import_fit: bool,
    /// 3D Print › Slicer: the slicers found on this computer (looked for when the palette
    /// is first drawn, and again on Rescan).
    pub slicers: Option<Vec<crate::print::Slicer>>,
    pub strata_visible:bool,
    pub strata_can_update:bool,
    pub strata_pending:bool,
    /// Document › Inca: every visible subtool (else the active one), the shown level (else
    /// the base), whether they are all linked, a send under way, and the section's note.
    pub inca_visible: bool,
    pub inca_shown: bool,
    pub inca_can_update: bool,
    pub inca_pending: bool,
    pub inca_note: String,
    /// SubTool › Extract thickness, % of the subtool's size.
    pub extract_thick: f32,
    /// SubTool › Project settings.
    pub project: crate::project_all::Settings,
    pub retopo_target: Option<u64>,
    pub retopo_ready: bool,
    pub retopo_attached: bool,
    pub retopo_placing: bool,
    pub retopo_snap: bool,
    pub retopo_size: f32,
    /// Geometry › Decimation settings.
    pub decimation: crate::decimate::Settings,
    /// Geometry › UV Map settings.
    pub uv: crate::uv::Settings,
    pub uv_seam_mode: bool,
    pub uv_checker: bool,
    pub uv_island_selected: bool,
    /// The active subtool's UV layout as a picture (a key that changes with the UVs, and
    /// RGBA pixels), set by the app; `None` without UVs.
    pub uv_layout: Option<(u64, usize, Vec<[u8; 4]>)>,
    /// What the UV Map section shows about it: triangles mapped, and the stats of the
    /// unwrap that made it when known.
    pub uv_info: Option<(usize, Option<crate::uv::Stats>)>,
    uv_texture: Option<(u64, egui::TextureHandle)>,
    /// The active subtool's Dynamic Subdivision settings while it is on; the app copies
    /// them in before the interface and back out after.
    pub dynamic_subdiv: Option<crate::dynamic::Settings>,
    /// Geometry › Panel Loops settings.
    pub panel: crate::panel::Settings,
    /// Geometry › Dynamics settings, and whether a simulation runs (set by the app).
    pub dynamics: crate::dynamics::Settings,
    pub simulating: bool,
    /// Geometry › FiberMesh settings, and whether the fibres are previewed.
    pub fiber: crate::fiber::Settings,
    pub fiber_preview: bool,
    /// Right shelf: Local (turn about the last edited point), Transp and Ghost (the other
    /// subtools see-through, and glass-like).
    pub local: bool,
    pub transp: bool,
    pub ghost: bool,
    /// BPR: the last render shown over the canvas until the view moves (a key, size and
    /// RGBA), set by the app; and its texture.
    pub bpr_view: Option<(u64, [usize; 2], std::sync::Arc<Vec<u8>>)>,
    bpr_texture: Option<(u64, egui::TextureHandle)>,
    /// Spotlight: the picture over the canvas, and its texture once uploaded.
    pub spotlight: Option<crate::spotlight::Spotlight>,
    spotlight_texture: Option<(u64, egui::TextureHandle)>,
    /// Document › Reference: the pictures on planes in the scene, in the order of their
    /// views (the renderer draws them).
    pub references: Vec<crate::reference::Reference>,
    /// The config root (`$XDG_CONFIG_HOME`): loaded MatCaps are copied under `klay/` in it.
    pub config_root: PathBuf,
    /// Document › Render settings, turntable frames, and the last render as a picture (a
    /// key, a caption, size and RGBA pixels), set by the app.
    pub bpr: crate::bpr::Settings,
    pub turntable_frames: u32,
    pub render_preview: Option<(u64, String, [usize; 2], Vec<[u8; 4]>)>,
    render_texture: Option<(u64, egui::TextureHandle)>,
    /// Set by the app while a render or a turntable runs.
    pub rendering: bool,
    /// Tool › ZSphere: skin detail (voxels across the smallest sphere's radius), whether
    /// the skin is previewed (A), and the roundness of the sphere last touched (`None`
    /// when the active subtool is not a ZSphere); the app copies the last two in and out.
    pub zsphere_detail: f32,
    pub zsphere_preview: bool,
    pub zsphere_round: Option<f32>,
    /// Geometry › Texture Maps settings.
    pub bake: crate::bake::Settings,
    /// The last baked map as a picture (a key that changes with each bake, what it was, and
    /// RGBA pixels), set by the app.
    pub bake_preview: Option<(u64, String, usize, Vec<[u8; 4]>)>,
    bake_texture: Option<(u64, egui::TextureHandle)>,
    /// Set by the app while a bake runs.
    pub baking: bool,
    pub baking_batch: bool,
    pub batch_kinds: [bool; 4],
    /// The geometry job or simulation running, shown over the canvas with Cancel; set by
    /// the app each frame.
    pub job: Option<JobNotice>,
    /// Gizmo 3D instead of the action line in Move / Scale / Rotate (Y).
    pub gizmo: bool,
    /// Light palette: where the key light is, as a point on the front of a sphere seen from
    /// the camera (x right, y up), its intensity and the ambient light.
    pub light: glam::Vec2,
    pub light_intensity: f32,
    pub ambient: f32,
    /// Mesh › Layers: the selected layer, and the Intensity slider's value while dragged
    /// with the value it started from.
    pub layer_selected: usize,
    folder_name: String,
    rename_subtool: Option<RenameSubTool>,
    new_folder_open: bool,
    selection_set_name: String,
    selection_set_index: usize,
    layer_drag: Option<(f32, f32)>,
    /// Preferences › QuickSave: on, and every how many minutes.
    pub quicksave: bool,
    pub quicksave_minutes: f32,
    /// Masking › Mask By Cavity: Intensity (-100..=100, negative masks ridges), Depth
    /// (1..=100, how wide a recess may be) and Blur (0..=100); and Mask By Polygroups
    /// border width (rings).
    pub cavity_intensity: f32,
    pub cavity_depth: f32,
    pub cavity_blur: f32,
    pub group_border_width: f32,
    /// Document › Export glTF: a mesh primitive per polygroup (else one per subtool).
    pub gltf_per_group: bool,
    /// Masking › Mask By Smoothness: Range (1..=100 rings) and Falloff (0..=100).
    pub smooth_range: f32,
    pub smooth_falloff: f32,
    /// Masking › Mask Ambient Occlusion: Occlusion Intensity (0..=100), AO ScanDist
    /// (1..=100 percent of the subtool's longest side) and AO Aperture (1..=180 degrees).
    pub ao_intensity: f32,
    pub ao_scan_dist: f32,
    pub ao_aperture: f32,
    /// Polygroups › Group By Normals: Max Angle Tolerance, degrees.
    pub normals_angle: f32,
    pub lazy_mouse: bool,
    pub lazy_radius: f32,
    /// LazyMouse string while stroking: brush point to cursor, logical pixels.
    pub lazy_line: Option<(Pos2, Pos2)>,
    /// CurveTube shape (Stroke › Curve): taper toward the end, vertices around each ring.
    pub tube_taper: f32,
    pub tube_sides: u32,
    /// The curve being drawn or the one that can be bent, in logical pixels, per piece.
    pub curve_preview: Option<CurvePreview>,
    /// ZRemesher guide curves of the active subtool, in logical pixels, per visible run, and
    /// whether Alt + click would delete that one (shown while ZRemesherGuide is the brush).
    pub guides_preview: Vec<(Vec<Pos2>, bool)>,
    /// Creased edges on screen (shown with PolyF), as lines in canvas points.
    pub crease_preview: Vec<Vec<Pos2>>,
    /// How many guide curves the active subtool has.
    pub guide_count: usize,
    /// Pen pressure scales Draw Size and Z Intensity (ZBrush: Brush > Tablet Pressure).
    pub pressure_size: bool,
    pub pressure_intensity: bool,
    /// Brush › Tablet Pressure curves for Draw Size and for Z / RGB Intensity.
    pub size_curve: crate::pressure::PressureCurve,
    pub intensity_curve: crate::pressure::PressureCurve,
    /// The curve point being dragged: (which curve, point index).
    curve_drag: Option<(bool, usize)>,
    /// Brushes with Tablet Pressure of their own (ZBrush: per brush); the others use the
    /// settings above.
    pub brush_pressure: HashMap<BrushKind, TabletPressure>,
    /// The mesh IMM Primitives inserts.
    pub insert_shape: crate::primitive::Primitive,
    /// Sculptris Pro (ZBrush): strokes retessellate the mesh under the brush; Detail sets
    /// how small its triangles are for the brush size (see `sculptris::target_edge`).
    pub sculptris: bool,
    pub sculptris_detail: f32,
    /// Live Boolean (ZBrush): the viewport shows the subtools' boolean result; Make
    /// Boolean Mesh builds it at this resolution (Remesh voxels across two units).
    pub live_boolean: bool,
    pub boolean_resolution: f32,
    /// Geometry › ZRemesher settings.
    pub zremesh: crate::zremesh::Settings,
    pub zremesh_symmetry: RemeshSymmetry,
    /// Brush › ZModeler: the polygon action and target, the edge action and whether it
    /// takes the whole edge loop.
    pub zm_poly: crate::zmodeler::PolyAction,
    pub zm_target: crate::zmodeler::PolyTarget,
    pub zm_edge: crate::zmodeler::EdgeAction,
    pub zm_edge_loop: bool,
    pub zm_point: crate::zmodeler::PointAction,
    /// The ZModeler menu (Space over a target): where, and what it was over.
    pub zm_menu: Option<(Pos2, crate::zmodeler::Hover)>,
    /// Shade the mask: Ctrl + H (ZBrush: View Mask).
    pub show_mask: bool,
    /// Draw only the active subtool (ZBrush: Solo).
    pub solo: bool,
    /// Polygroup colours on the active subtool (ZBrush: PolyF, Shift + F).
    pub polyframe: bool,
    /// Ctrl + Shift selection rectangle being dragged (logical pixels), and whether it
    /// hides (Alt, red) rather than keeps (green) what it covers.
    pub select_rect: Option<(Rect, bool)>,
    pub gesture_preview: Option<crate::surface_tools::Gesture>,
    pub mask_brush: BrushKind,
    /// The Ctrl + Shift tool (ZBrush): the last Select, Clip, Trim, Slice or Knife brush
    /// picked; Select Rect until one is.
    pub gesture_tool: BrushKind,
    /// The UI scale last handed to egui (egui's own Ctrl + plus / minus zoom changes it).
    pub applied_scale: f32,
    /// Preferences › Interface › Customize shelves: shelf items can be dragged and hidden.
    pub customize: bool,
    /// Preferences › Config: Store Config saves the model too; Factory settings waits for a
    /// second click (the time of the first).
    store_doc: bool,
    factory_armed: Option<f64>,
    /// Update checks: allowed in this run (not in tests and scripted runs), the check in
    /// flight, what it found, a short status, when to check next, and "Later" for now.
    pub updates_allowed: bool,
    /// Save the layout and brush settings as they change. Off in automated runs (self-tests,
    /// demos, snapshots), which change brushes and textures and must not leave those
    /// changes in the user's configuration.
    pub persist: bool,
    update_rx: Option<std::sync::mpsc::Receiver<crate::update::Outcome>>,
    update_found: Option<crate::update::Release>,
    update_status: String,
    update_next: f64,
    update_later: bool,
    /// Tests: draw every section open.
    #[cfg(test)]
    open_all: bool,
    /// The palette last applied (the theme changes when the layout's theme does).
    applied_palette: Option<Palette>,
    /// The brush a held modifier strokes with, shown in the panels this frame instead of
    /// the brush (ZBrush: holding Ctrl shows the mask brush, Shift shows Smooth).
    pub held_brush: Option<BrushKind>,
    /// Each brush's own Draw settings (ZBrush: everything in the Draw palette but Draw
    /// Size follows the brush), for every brush but the one in use, whose values are live
    /// in `Brush` and `subtract`. See `select_brush`.
    pub(super) draw_settings: HashMap<BrushKind, brush_ui::DrawSettings>,
    /// Deformation slider being dragged, and its value.
    deform_drag: Option<(Deform, f32)>,
    /// Deformation › Size's X, Y and Z toggles: the axes it scales along (ZBrush).
    pub size_axes: [bool; 3],
    pub mirror_axis: usize,
    pub mode: Mode,
    /// Open hotkey popup and the logical position it was opened at.
    pub popup: Option<(QuickPopup, Pos2)>,
    /// ZBrush quick menu (Space held, or a right-click tap): where it opened and whether
    /// it closes when Space is released rather than on a click elsewhere.
    pub quick_menu: Option<(Pos2, bool)>,
    color: PickerColor,
    color2: PickerColor,
    pub assets: crate::sculpt::StampSettings,
    brush_ui: brush_ui::BrushUi,
    dynamic: bool,
    dropdown: Option<PaletteId>,
    dropdown_anchor: Rect,
    menubar_rect: Rect,
    pending_move: Option<(PaletteId, Place, Option<PaletteId>)>,
    scroll_to: Option<PaletteId>,
    textures: HashMap<(usize, usize, bool), TextureHandle>,
    /// Brush previews drawn ahead on another thread (see [`Self::prerender_previews`]),
    /// by the key of `textures`, and the material they were drawn for.
    preview_cache: std::sync::Arc<std::sync::Mutex<HashMap<(usize, usize, bool), egui::ColorImage>>>,
    prerendered: Option<usize>,
    message: Option<(String, f64)>,
    /// Text queued by the app for the status bar; shown on the next frame.
    pub(crate) pending_notice: Option<String>,
    saved: String,
    persistence_path: PathBuf,
    pub persistence_error: Option<String>,
}

impl Workspace {
    /// Tablet Pressure for strokes with `kind`: its own, else the global settings.
    pub fn tablet(&self, kind: BrushKind) -> TabletPressure {
        self.brush_pressure.get(&kind).cloned().unwrap_or_else(|| TabletPressure {
            size: self.pressure_size,
            intensity: self.pressure_intensity,
            size_curve: self.size_curve.clone(),
            intensity_curve: self.intensity_curve.clone(),
        })
    }

    /// Store `t` where [`tablet`](Self::tablet) reads it for `kind`.
    fn set_tablet(&mut self, kind: BrushKind, t: TabletPressure) {
        if let Some(own) = self.brush_pressure.get_mut(&kind) {
            *own = t;
        } else {
            self.pressure_size = t.size;
            self.pressure_intensity = t.intensity;
            self.size_curve = t.size_curve;
            self.intensity_curve = t.intensity_curve;
        }
    }

    pub fn new() -> Self {
        // Windows: %APPDATA% (there is no XDG or HOME there).
        let root = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| if cfg!(windows) { std::env::var_os("APPDATA").map(PathBuf::from) } else { None })
            .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".config")))
            .unwrap_or_else(std::env::temp_dir);
        // Tests never read or write the user's own workspace, stored config or assets.
        #[cfg(test)]
        let root = std::env::temp_dir().join(format!("klay-test-config-{}", std::process::id()));
        let persistence_path = root.join("klay/workspace.layout");
        let mut layout = std::fs::read_to_string(&persistence_path)
            .map(|s| DockLayout::decode(&s))
            .unwrap_or_default();
        // Preferences › Config: start from the stored config instead of the last session.
        if layout.start_from_stored {
            if let Ok(text) = std::fs::read_to_string(root.join("klay/stored.layout")) {
                layout = DockLayout::decode(&text);
                layout.start_from_stored = true;
            }
        }
        let saved = layout.encode();
        // The MatCaps loaded in earlier sessions (Material › Load MatCap).
        #[cfg(not(test))]
        for e in crate::matcap::restore(&root) {
            log::warn!("MatCap not loaded: {e}");
        }
        let brush_ui=brush_ui::BrushUi::new(root.join("klay/brush-assets.v1"));
        let assets=brush_ui.settings();
        Self {
            layout,
            canvas: Rect::NOTHING,
            focus: false,
            lightbox: lightbox::Browser::new(&root),
            about_open: false,
            doc_dialog: None,
            logo: None,
            subtract: false,
            material: 0,
            wireframe: false,
            grid: true,
            perspective: true,
            symmetry: false,
            symmetry_y: false,
            resym_from_negative: false,
            symmetry_z: false,
            radial: false,
            radial_axis: crate::symmetry::Axis::Y,
            radial_count: 8.0,
            curve_kinds: crate::curve::CURVE_BY_DEFAULT.to_vec(),
            drag_kinds: Vec::new(),
            curve_smooth: 0.5,
            curve_step: 0.16,
            subdiv_smt: true,
            subdiv_suv: false,
            spacing: crate::sculpt::SPACING,
            fov: 45.0,
            import_fit: true,
            slicers: None,
            strata_visible:false,strata_can_update:false,strata_pending:false,
            inca_visible: false,
            inca_shown: false,
            inca_can_update: false,
            inca_pending: false,
            inca_note: String::new(),
            extract_thick: 2.0,
            project: crate::project_all::Settings::default(),
            retopo_target: None,
            retopo_ready: false,
            retopo_attached: false,
            retopo_placing: false,
            retopo_snap: true,
            retopo_size: 4.0,
            decimation: crate::decimate::Settings::default(),
            uv: crate::uv::Settings::default(),
            uv_seam_mode: false,
            uv_checker: false,
            uv_island_selected: false,
            uv_layout: None,
            uv_info: None,
            uv_texture: None,
            bake: crate::bake::Settings::default(),
            dynamic_subdiv: None,
            panel: crate::panel::Settings::default(),
            dynamics: crate::dynamics::Settings::default(),
            simulating: false,
            fiber: crate::fiber::Settings::default(),
            fiber_preview: false,
            local: false,
            transp: false,
            ghost: false,
            bpr_view: None,
            bpr_texture: None,
            spotlight: None,
            spotlight_texture: None,
            references: Vec::new(),
            config_root: root.clone(),
            bpr: crate::bpr::Settings::default(),
            turntable_frames: 120,
            render_preview: None,
            render_texture: None,
            rendering: false,
            zsphere_detail: 5.0,
            zsphere_preview: false,
            zsphere_round: None,
            bake_preview: None,
            bake_texture: None,
            baking: false,
            baking_batch: false,
            batch_kinds: [true, true, false, true],
            job: None,
            quicksave: true,
            quicksave_minutes: 10.0,
            gizmo: false,
            light: LIGHT_DEFAULT,
            light_intensity: 1.0,
            ambient: 1.0,
            layer_selected: 0,
            folder_name: String::new(),
            rename_subtool: None,
            new_folder_open: false,
            selection_set_name: String::new(),
            selection_set_index: 0,
            layer_drag: None,
            cavity_intensity: 50.0,
            cavity_depth: 1.0,
            cavity_blur: 0.0,
            gltf_per_group: true,
            smooth_range: 10.0,
            smooth_falloff: 50.0,
            ao_intensity: 100.0,
            ao_scan_dist: 50.0,
            ao_aperture: 180.0,
            normals_angle: 20.0,
            group_border_width: 2.0,
            lazy_mouse: false,
            lazy_radius: 40.0,
            lazy_line: None,
            tube_taper: 0.0,
            tube_sides: 12,
            curve_preview: None,
            guides_preview: Vec::new(),
            crease_preview: Vec::new(),
            guide_count: 0,
            pressure_size: true,
            pressure_intensity: true,
            size_curve: crate::pressure::PressureCurve::linear(),
            intensity_curve: crate::pressure::PressureCurve::linear(),
            curve_drag: None,
            brush_pressure: HashMap::new(),
            insert_shape: crate::primitive::Primitive::Sphere,
            sculptris: false,
            sculptris_detail: 50.0,
            live_boolean: false,
            boolean_resolution: 400.0,
            zremesh: crate::zremesh::Settings::default(),
            zremesh_symmetry: RemeshSymmetry::default(),
            zm_poly: Default::default(),
            zm_target: Default::default(),
            zm_edge: Default::default(),
            zm_edge_loop: true,
            zm_point: Default::default(),
            zm_menu: None,
            show_mask: true,
            solo: false,
            polyframe: false,
            select_rect: None,
            gesture_preview: None,
            mask_brush: BrushKind::MaskPen,
            gesture_tool: BrushKind::SelectRect,
            applied_scale: 1.0,
            customize: false,
            store_doc: true,
            factory_armed: None,
            updates_allowed: false,
            persist: true,
            update_rx: None,
            update_found: None,
            update_status: String::new(),
            update_next: 0.0,
            update_later: false,
            #[cfg(test)]
            open_all: false,
            applied_palette: None,
            held_brush: None,
            draw_settings: HashMap::new(),
            deform_drag: None,
            size_axes: [true; 3],
            mirror_axis: 0,
            mode: Mode::Draw,
            popup: None,
            quick_menu: None,
            color: PickerColor::from_srgb([0xF1, 0xC7, 0xA9]),
            color2: PickerColor::from_srgb([255; 3]),
            assets,
            brush_ui,
            dynamic: true,
            dropdown: None,
            dropdown_anchor: Rect::NOTHING,
            menubar_rect: Rect::NOTHING,
            pending_move: None,
            scroll_to: None,
            textures: HashMap::new(),
            preview_cache: Default::default(),
            prerendered: None,
            message: None,
            pending_notice: None,
            saved,
            persistence_path,
            persistence_error: None,
        }
    }

    pub fn show(&mut self, ui: &mut Ui, m: &mut Model<'_>) -> Actions {
        // Preferences › Theme: the palette for this frame, and egui's own widgets with it.
        let palette = self.layout.current_theme().palette();
        if self.applied_palette != Some(palette) {
            set_palette(palette);
            apply_style(ui.ctx());
            self.applied_palette = Some(palette);
        }
        custom_shelf::set_customizing(ui.ctx(), self.customize);
        let held = if self.modal_open() { None } else { self.begin_held_brush(m.brush) };
        let a = self.show_panels(ui, m);
        self.end_held_brush(m.brush, held);
        a
    }

    fn show_panels(&mut self, ui: &mut Ui, m: &mut Model<'_>) -> Actions {
        let mut a = Actions::default();
        self.brush_assets_frame(ui.ctx());
        if let Some(text) = self.pending_notice.take() {
            self.flash(ui.ctx(), text);
        }
        if !self.modal_open() && !self.brush_catalog_open()
            && !ui.ctx().egui_wants_keyboard_input()
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Tab))
        {
            self.set_focus(!self.focus);
        }
        if self.dropdown.is_some() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.dropdown = None;
        }
        let title = {
            let file = std::path::Path::new(m.project_path.as_str())
                .file_stem()
                .map_or_else(|| "Untitled".to_string(), |n| n.to_string_lossy().to_string());
            let active = m.subtools.iter().find(|r| r.active).map_or("", |r| r.name.as_str());
            format!("{file} · {active}")
        };
        self.menubar(ui, &title);
        self.status_bar(ui, m);
        if !self.focus {
            self.shelves_before_trays(ui, m, &mut a);
            self.tray(ui, Side::Left, m, &mut a);
            self.divider(ui, Side::Left);
            self.tray(ui, Side::Right, m, &mut a);
            self.divider(ui, Side::Right);
            self.tray(ui, Side::Top, m, &mut a);
            self.tray(ui, Side::Bottom, m, &mut a);
            self.shelves_after_trays(ui, m, &mut a);
        }
        self.canvas = ui.available_rect_before_wrap();
        self.shelf_drop_outside(ui.ctx());
        self.poll_updates(ui.ctx());
        self.update_card(ui.ctx());
        self.canvas_overlays(ui, m, &mut a);
        self.quick_popup(ui, m);
        self.draw_quick_menu(ui, m, &mut a);
        self.zm_menu_ui(ui);
        self.dropdown(ui, m, &mut a);
        self.brush_catalog_ui(ui,m);
        self.import_path_ui(ui);
        self.drop_targets(ui);
        if self.lightbox.open {
            let mut browser = std::mem::take(&mut self.lightbox);
            browser.show(ui.ctx(), self, m, &mut a);
            self.lightbox = browser;
        }
        if let Some((id, place, before)) = self.pending_move.take() {
            self.layout.move_palette(id, place, before);
            self.scroll_to = Some(id);
            self.dropdown = None;
            self.flash(
                ui.ctx(),
                match place {
                    Place::Menu => format!("{} undocked", id.name()),
                    Place::Tray(side) => format!("{} → {} tray", id.name(), side.name()),
                },
            );
        }
        let encoded = self.layout.encode();
        if encoded != self.saved && self.persist {
            let result = self
                .persistence_path
                .parent()
                .map(std::fs::create_dir_all)
                .transpose()
                .and_then(|_| std::fs::write(&self.persistence_path, &encoded));
            self.persistence_error = result
                .err()
                .map(|e| format!("Workspace could not be saved: {e}"));
            self.saved = encoded;
        }
        self.about_dialog(ui.ctx());
        self.doc_dialog(ui.ctx(), m, &mut a);
        self.save_brush_dialog(ui.ctx(), *m.brush);
        self.rename_subtool_dialog(ui.ctx(), &mut a);
        m.brush.color=self.color.to_srgb();
        if self.persist {
            self.save_brush_assets();
        }
        a
    }

    /// Show `text` in the status bar for a moment (from outside a frame).
    /// Start an update check when one is due, and read the answer when it comes.
    fn poll_updates(&mut self, ctx: &Context) {
        let now = ctx.input(|i| i.time);
        if let Some(rx) = &self.update_rx {
            if let Ok(outcome) = rx.try_recv() {
                self.update_rx = None;
                self.update_status = match outcome {
                    Ok(Some(r)) => {
                        let s = format!("Klay {} is available (you have {})", r.version, crate::branding::VERSION);
                        if self.update_found.as_ref().map(|f| &f.version) != Some(&r.version) {
                            self.update_later = false;
                        }
                        self.update_found = Some(r);
                        s
                    }
                    Ok(None) => {
                        self.update_found = None;
                        format!("Klay {} is up to date", crate::branding::VERSION)
                    }
                    Err(e) => format!("Could not check: {e}"),
                };
                log::info!("update check: {}", self.update_status);
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
            return;
        }
        if self.updates_allowed && self.layout.check_updates && now >= self.update_next {
            self.start_update_check(now);
        }
    }

    fn start_update_check(&mut self, now: f64) {
        self.update_rx = Some(crate::update::check_in_background(crate::branding::REPOSITORY, crate::branding::VERSION));
        self.update_status = "Checking…".to_string();
        // Again in six hours while Klay runs.
        self.update_next = now + 6.0 * 3600.0;
    }

    /// A newer release: a small card at the canvas's bottom right until it is answered.
    fn update_card(&mut self, ctx: &Context) {
        let Some(r) = self.update_found.clone() else { return };
        if self.update_later || self.layout.skip_version == r.version || self.focus || !self.layout.check_updates {
            return;
        }
        egui::Area::new(Id::unique("update-card"))
            .order(egui::Order::Foreground)
            .fixed_pos(self.canvas.right_bottom() - vec2(16.0, 52.0))
            .pivot(Align2::RIGHT_BOTTOM)
            .show(ctx, |ui| {
                popup_frame().inner_margin(14).show(ui, |ui| {
                    ui.set_max_width(320.0);
                    ui.spacing_mut().item_spacing.y = 6.0;
                    ui.label(RichText::new(format!("Klay {} is out", r.version)).font(font(15.0, Weight::SemiBold)).color(FG()));
                    ui.label(RichText::new(format!("You have {}", crate::branding::VERSION)).font(font(12.5, Weight::Regular)).color(FG2()));
                    if !r.notes.trim().is_empty() {
                        ui.add(egui::Label::new(RichText::new(r.notes.trim()).font(font(12.0, Weight::Regular)).color(FG3())).wrap());
                    }
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let download = r.asset.as_ref().map(|a| a.1.clone()).unwrap_or_else(|| r.page.clone());
                        if ui
                            .add(egui::Button::new(RichText::new("Download").color(ACC_FG()).font(font(13.0, Weight::SemiBold))).fill(ACC()).min_size(vec2(96.0, CONTROL_H)))
                            .on_hover_text(r.asset.as_ref().map_or_else(|| r.page.clone(), |a| a.0.clone()))
                            .clicked()
                        {
                            ctx.open_url(egui::OpenUrl::new_tab(download));
                            self.update_later = true;
                        }
                        if ui.add(egui::Button::new("Later").min_size(vec2(64.0, CONTROL_H))).on_hover_text("Ask again next time Klay starts").clicked() {
                            self.update_later = true;
                        }
                        if ui.add(egui::Button::new("Skip this version").min_size(vec2(0.0, CONTROL_H))).clicked() {
                            self.layout.skip_version = r.version.clone();
                        }
                    });
                    if !r.page.is_empty() {
                        ui.hyperlink_to("Release notes", &r.page);
                    }
                });
            });
    }

    /// Preferences › Updates.
    fn updates_section(&mut self, ui: &mut Ui) {
        ui.checkbox(&mut self.layout.check_updates, "Check for updates")
            .on_hover_text("When Klay starts and every six hours, ask GitHub for a newer release");
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let w = (ui.available_width() - 4.0) * 0.5;
            let busy = self.update_rx.is_some();
            if ui.add_enabled_ui(!busy, |ui| ui.add_sized([w, CONTROL_H], egui::Button::new("Check now").truncate())).inner.clicked() {
                let now = ui.input(|i| i.time);
                self.start_update_check(now);
            }
            let found = self.update_found.clone();
            if ui
                .add_enabled_ui(found.is_some(), |ui| ui.add_sized([w, CONTROL_H], egui::Button::new("Download").truncate()))
                .inner
                .clicked()
            {
                if let Some(r) = found {
                    let url = r.asset.map(|a| a.1).unwrap_or(r.page);
                    ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                }
            }
        });
        let status = if self.update_status.is_empty() { format!("Klay {} · not checked yet", crate::branding::VERSION) } else { self.update_status.clone() };
        note(ui, &status);
        if !self.layout.skip_version.is_empty() {
            ui.horizontal(|ui| {
                note(ui, &format!("Skipping {}", self.layout.skip_version));
                if ui.small_button("Undo").clicked() {
                    self.layout.skip_version.clear();
                    self.update_later = false;
                }
            });
        }
    }

    /// Show the update prompt for a release (`--fake-update`, tests).
    pub fn pretend_update(&mut self, release: crate::update::Release) {
        self.update_status = format!("Klay {} is available (you have {})", release.version, crate::branding::VERSION);
        self.update_found = Some(release);
        self.update_later = false;
    }

    /// Preferences › Config: where the stored config and the startup document live.
    pub fn stored_config_path(&self) -> PathBuf {
        self.persistence_path.with_file_name("stored.layout")
    }

    pub fn startup_doc_path(&self) -> PathBuf {
        self.persistence_path.with_file_name("startup.klay")
    }

    /// Store Config: the whole interface to the stored config, which Klay now starts from.
    pub fn store_config(&mut self) -> std::io::Result<()> {
        self.layout.start_from_stored = true;
        let stored = self.stored_config_path();
        if let Some(dir) = stored.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(stored, self.layout.encode())
    }

    /// Load Config: the stored interface, now. `false` when nothing is stored.
    pub fn load_config(&mut self) -> bool {
        let Ok(text) = std::fs::read_to_string(self.stored_config_path()) else { return false };
        let keep = self.layout.start_from_stored;
        self.layout = DockLayout::decode(&text);
        self.layout.start_from_stored = keep;
        true
    }

    /// Preferences › Config: the Config section.
    fn config_section(&mut self, ui: &mut Ui, a: &mut Actions) {
        let stored = self.stored_config_path();
        let doc = self.startup_doc_path();
        let has_config = stored.exists();
        let has_doc = doc.exists();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let w = (ui.available_width() - 4.0) * 0.5;
            if ui
                .add_sized([w, CONTROL_H], egui::Button::new("Store Config").truncate())
                .on_hover_text("Keep the whole interface as it is now (palettes, trays, shelves, theme, scale, document look), and the model as the startup document when ticked below")
                .clicked()
            {
                match self.store_config() {
                    Ok(()) => {
                        if self.store_doc {
                            a.store_startup_doc = Some(doc.clone());
                        }
                        self.notify("Config stored · Klay starts from it");
                    }
                    Err(e) => self.notify(format!("Could not store the config: {e}")),
                }
            }
            if ui
                .add_enabled_ui(has_config, |ui| ui.add_sized([w, CONTROL_H], egui::Button::new("Load Config").truncate()))
                .inner
                .on_hover_text("Bring the stored interface back now (the model stays)")
                .clicked()
            {
                if self.load_config() {
                    self.notify("Stored config loaded");
                }
            }
        });
        ui.checkbox(&mut self.store_doc, "Store the model as the startup document")
            .on_hover_text("Store Config also saves every subtool; Klay opens them at start");
        ui.add_enabled_ui(has_config, |ui| {
            ui.checkbox(&mut self.layout.start_from_stored, "Start with the stored config")
                .on_hover_text("Off: Klay starts as you left it last time");
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let w = (ui.available_width() - 4.0) * 0.5;
            let now = ui.input(|i| i.time);
            let armed = self.factory_armed.is_some_and(|t| now - t < 4.0);
            if ui
                .add_sized([w, CONTROL_H], egui::Button::new(if armed { "Click to reset" } else { "Factory settings" }).selected(armed).truncate())
                .on_hover_text("Klay's own interface: palettes, trays, shelves, theme and scale (the stored config is kept)")
                .clicked()
            {
                if armed {
                    let keep = (self.layout.start_from_stored, self.layout.custom_themes.clone());
                    self.layout = DockLayout::default();
                    self.layout.start_from_stored = keep.0;
                    self.layout.custom_themes = keep.1;
                    self.factory_armed = None;
                    self.notify("Factory settings");
                } else {
                    self.factory_armed = Some(now);
                }
            }
            if ui
                .add_enabled_ui(has_config || has_doc, |ui| ui.add_sized([w, CONTROL_H], egui::Button::new("Delete stored").truncate()))
                .inner
                .on_hover_text("Remove the stored config and startup document")
                .clicked()
            {
                let _ = std::fs::remove_file(&stored);
                a.delete_startup_doc = Some(doc.clone());
                self.layout.start_from_stored = false;
                self.notify("Stored config deleted");
            }
        });
        note(
            ui,
            &match (has_config, has_doc) {
                (false, _) => "Nothing stored yet: the interface is kept as you leave it.".to_string(),
                (true, true) => "A config and a startup document are stored.".to_string(),
                (true, false) => "A config is stored (no startup document).".to_string(),
            },
        );
    }

    /// Open a palette's menu-bar dropdown by name (`--menu`, for snapshots).
    pub fn open_menu(&mut self, name: &str) -> bool {
        let Some(id) = PaletteId::parse(name) else { return false };
        self.dropdown = Some(id);
        // Under its menu-bar entry once the bar is drawn; near the left until then.
        self.dropdown_anchor = Rect::from_min_size(pos2(400.0, 0.0), vec2(80.0, MENUBAR_H));
        true
    }

    pub fn notify(&mut self, text: impl Into<String>) {
        self.pending_notice = Some(text.into());
    }

    /// Open the quick menu at `pos`. `held` = it belongs to a held Space key.
    pub fn open_quick_menu(&mut self, pos: Pos2, held: bool) {
        self.popup = None;
        self.quick_menu = Some((pos, held));
    }

    /// Open the ZModeler menu at `pos` for what the cursor is over (ZBrush: Space).
    pub fn open_zm_menu(&mut self, pos: Pos2, hover: crate::zmodeler::Hover) {
        self.popup = None;
        self.quick_menu = None;
        self.zm_menu = Some((pos, hover));
    }

    /// The ZModeler menu: the actions for a polygon (and its target), an edge or a point;
    /// a choice, Escape or a press outside closes it.
    fn zm_menu_ui(&mut self, ui: &mut Ui) {
        use crate::zmodeler::{EdgeAction, Hover, PointAction, PolyAction, PolyTarget};
        let Some((pos, hover)) = self.zm_menu else { return };
        let ctx = ui.ctx().clone();
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.zm_menu = None;
            return;
        }
        let width = 150.0;
        let mut chosen = false;
        let area = egui::Area::new(Id::unique("zmodeler-menu"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos - vec2(width * 0.5 + 4.0, 14.0))
            .show(&ctx, |ui| {
                popup_frame().show(ui, |ui| {
                    ui.set_width(width);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let (what, hint) = match hover {
                        Hover::Poly(_) => ("Polygon Actions", self.zm_poly.hint()),
                        Hover::Edge(..) => ("Edge Actions", self.zm_edge.hint()),
                        Hover::Point(_) => ("Point Actions", self.zm_point.hint()),
                    };
                    ui.label(RichText::new(what).size(12.0).color(FG2()));
                    let row = |ui: &mut Ui, name: &str, hint: &str, on: bool| -> bool {
                        ui.add_sized([width, CONTROL_H], egui::Button::new(name).selected(on)).on_hover_text(hint).clicked()
                    };
                    match hover {
                        Hover::Poly(_) => {
                            for a in PolyAction::ALL {
                                if row(ui, a.name(), a.hint(), self.zm_poly == a) {
                                    self.zm_poly = a;
                                    chosen = true;
                                }
                            }
                            ui.add_space(4.0);
                            ui.label(RichText::new("Target").size(12.0).color(FG2()));
                            for t in PolyTarget::ALL {
                                if row(ui, t.name(), "What the action takes", self.zm_target == t) {
                                    self.zm_target = t;
                                    chosen = true;
                                }
                            }
                        }
                        Hover::Edge(..) => {
                            for a in EdgeAction::ALL {
                                if row(ui, a.name(), a.hint(), self.zm_edge == a) {
                                    self.zm_edge = a;
                                    chosen = true;
                                }
                            }
                            if self.zm_edge.takes_loop() {
                                ui.checkbox(&mut self.zm_edge_loop, "EdgeLoop").on_hover_text("The whole loop, not just the edge");
                            }
                        }
                        Hover::Point(_) => {
                            for a in PointAction::ALL {
                                if row(ui, a.name(), a.hint(), self.zm_point == a) {
                                    self.zm_point = a;
                                    chosen = true;
                                }
                            }
                        }
                    }
                    ui.add_space(2.0);
                    ui.label(RichText::new(hint).size(11.0).color(FG2()));
                });
            });
        let outside = ctx.input(|i| i.pointer.any_pressed() && i.pointer.latest_pos().is_none_or(|p| !area.response.rect.contains(p)));
        if chosen || outside {
            self.zm_menu = None;
        }
    }

    /// Open a hotkey popup at `pos`; the same key again closes it.
    pub fn toggle_popup(&mut self, kind: QuickPopup, pos: Pos2) {
        self.popup = match self.popup {
            Some((open, _)) if open == kind => None,
            _ => Some((kind, pos)),
        };
    }

    fn quick_popup(&mut self, ui: &mut Ui, m: &mut Model<'_>) {
        let Some((kind, pos)) = self.popup else { return };
        let ctx = ui.ctx().clone();
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.popup = None;
            return;
        }
        let width = 200.0;
        // Centre the 20 px slider on the cursor; the frame adds a 4 px margin.
        let area = egui::Area::new(Id::unique("quick-popup"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos - vec2(width * 0.5 + 4.0, 14.0))
            .show(&ctx, |ui| {
                popup_frame().show(ui, |ui| {
                    ui.set_width(width);
                    match kind {
                        QuickPopup::Size => {
                            draw_size_slider(ui, kind.label(), &mut m.brush.radius, true);
                        }
                        QuickPopup::Intensity => {
                            zslider(ui, kind.label(), &mut m.brush.strength, 0.0..=1.0, false, true, 2);
                        }
                        QuickPopup::Rgb => {zslider(ui,kind.label(),&mut m.brush.rgb_intensity,0.0..=1.0,false,true,2);}
                        QuickPopup::Focal => {zslider(ui,kind.label(),&mut m.brush.focal_shift,-100.0..=100.0,false,true,0);}
                    }
                });
            });
        // A press anywhere outside closes it (the canvas swallows that press).
        let outside = ctx.input(|i| {
            i.pointer.any_pressed()
                && i.pointer.latest_pos().is_none_or(|p| !area.response.rect.contains(p))
        });
        if outside {
            self.popup = None;
        }
    }

    fn set_focus(&mut self, on: bool) {
        self.focus = on;
        self.dropdown = None;
    }

    fn flash(&mut self, ctx: &Context, text: String) {
        self.message = Some((text, ctx.input(|i| i.time)));
        ctx.request_repaint_after(std::time::Duration::from_secs(2));
    }

    // ------------------------------------------------------------ menu bar
    fn menubar(&mut self, ui: &mut Ui, title: &str) {
        let response = egui::Panel::top("menubar")
            .exact_size(MENUBAR_H)
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::NONE.fill(BG2()).inner_margin(Margin::symmetric(6, 0)))
            .show(ui, |ui| {
                ui.painter().hline(
                    ui.max_rect().x_range(),
                    ui.max_rect().bottom() - 0.5,
                    (1.0, LINE()),
                );
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let logo = self.logo_texture(ui.ctx());
                    let brand = ui
                        .scope(|ui| {
                            ui.spacing_mut().button_padding = vec2(3.0, 1.0);
                            ui.spacing_mut().item_spacing.x = 5.0;
                            ui.add(
                                egui::Button::new((
                                    egui::Image::new((logo, vec2(22.0, 22.0))),
                                    RichText::new("Klay").font(font(14.0, Weight::SemiBold)),
                                ))
                                .frame_when_inactive(false)
                                .corner_radius(5),
                            )
                            .on_hover_text("About Klay")
                        })
                        .inner;
                    if brand.clicked() {
                        self.about_open = true;
                        self.dropdown = None;
                        self.popup = None;
                        self.quick_menu = None;
                    }
                    ui.add_space(8.0);
                    if ui.add(egui::Button::new("LightBox").selected(self.lightbox.open))
                        .on_hover_text("Show or hide LightBox · ,").clicked()
                        && !self.modal_open() && !self.brush_catalog_open()
                    {
                        self.toggle_lightbox();
                    }
                    ui.add_space(4.0);
                    for id in PaletteId::ALL {
                        let docked = self.layout.palette(id).place != Place::Menu;
                        let on = self.dropdown == Some(id);
                        let galley = ui.painter().layout_no_wrap(
                            id.name().to_string(),
                            font(13.0, if on { Weight::SemiBold } else { Weight::Regular }),
                            FG(),
                        );
                        let padding=if ui.max_rect().width()<1200.0 {8.0}else{16.0};
                        let width = galley.size().x + padding + if docked { 9.0 } else { 0.0 };
                        let (r, resp) = ui.allocate_exact_size(vec2(width, 24.0), Sense::click());
                        if on {
                            ui.painter().rect_filled(r, 3, ACC());
                        } else if resp.hovered() {
                            ui.painter().rect_filled(r, 3, BG3());
                        }
                        // Docked palettes keep a dot: they are in a tray.
                        let color = if on {
                            ACC_FG()
                        } else {
                            FG()
                        };
                        ui.painter().galley_with_override_text_color(
                            r.left_center() + vec2(padding*0.5, -galley.size().y * 0.5),
                            galley,
                            color,
                        );
                        if docked {
                            ui.painter().circle_filled(
                                r.right_center() - vec2(8.0, 0.0),
                                2.0,
                                if on { ACC_FG() } else { ACC() },
                            );
                        }
                        if resp.clicked() {
                            if on {
                                self.dropdown = None;
                            } else {
                                self.dropdown = Some(id);
                                self.dropdown_anchor = r;
                            }
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        // Previous / next theme: small, at the far right.
                        ui.spacing_mut().item_spacing.x = 2.0;
                        let all: Vec<ThemeSpec> = ThemeSpec::presets().into_iter().chain(self.layout.custom_themes.iter().cloned()).collect();
                        let at = all.iter().position(|t| t.name == self.layout.theme).unwrap_or(0);
                        let n = all.len();
                        let (prev, next) = (&all[(at + n - 1) % n], &all[(at + 1) % n]);
                        if theme_arrow(ui, false).on_hover_text(format!("Next theme: {}", next.name)).clicked() {
                            self.layout.theme = next.name.clone();
                        }
                        let pal = all[at].palette();
                        let (r, resp) = ui.allocate_exact_size(vec2(14.0, 22.0), Sense::hover());
                        ui.painter().circle_filled(r.center(), 5.0, pal.acc);
                        ui.painter().circle_stroke(r.center(), 5.5, Stroke::new(1.0, LINE2()));
                        resp.on_hover_text(format!("Theme: {} · Preferences › Theme", all[at].name));
                        if theme_arrow(ui, true).on_hover_text(format!("Previous theme: {}", prev.name)).clicked() {
                            self.layout.theme = prev.name.clone();
                        }
                        ui.add_space(10.0);
                        ui.add(egui::Label::new(RichText::new(title).font(font(12.5, Weight::Medium)).color(FG2())).truncate());
                    });
                });
            })
            .response;
        self.menubar_rect = response.rect;
    }

    fn logo_texture(&mut self, ctx: &Context) -> TextureId {
        self.logo
            .get_or_insert_with(|| crate::branding::texture(ctx))
            .id()
    }

    /// The symmetry every brush strokes with (Symmetry palette, X key).
    pub fn sym(&self) -> crate::symmetry::Symmetry {
        crate::symmetry::Symmetry {
            x: self.symmetry,
            y: self.symmetry_y,
            z: self.symmetry_z,
            center: glam::Vec3::ZERO,
            radial: self.radial.then(|| (self.radial_axis, self.radial_count.round().clamp(2.0, 64.0) as u8)),
        }
    }

    fn zremesh_axis(&self) -> Option<crate::symmetry::Axis> {
        use crate::symmetry::Axis;
        match self.zremesh_symmetry {
            RemeshSymmetry::Off => None,
            RemeshSymmetry::Force(axis) => Some(axis),
            RemeshSymmetry::Brush => Axis::ALL.into_iter()
                .zip([self.symmetry, self.symmetry_y, self.symmetry_z])
                .find_map(|(axis, on)| on.then_some(axis)),
        }
    }

    pub fn zremesh_plane(&self, bounds: crate::mesh::Aabb) -> Option<crate::symmetry::MirrorPlane> {
        let axis = self.zremesh_axis()?;
        let at = bounds.center()[axis as usize];
        Some(crate::symmetry::MirrorPlane { axis, at })
    }

    /// A dialog is up: canvas input waits (About, Save As, Revert).
    pub fn modal_open(&self) -> bool {
        self.about_open || self.doc_dialog.is_some() || self.lightbox.open || self.save_brush_open() || self.rename_subtool.is_some()
    }

    pub fn lightbox_open(&self) -> bool {
        self.lightbox.open
    }

    pub fn toggle_lightbox(&mut self) {
        self.lightbox.toggle();
        if self.lightbox.open {
            self.dropdown = None;
            self.popup = None;
            self.quick_menu = None;
            self.zm_menu = None;
        }
    }

    pub fn open_lightbox_category(&mut self, name: &str) {
        if !self.lightbox.open {
            self.toggle_lightbox();
        }
        self.lightbox.open_category(name);
    }

    pub fn lightbox_folder(&self) -> &std::path::Path {
        &self.lightbox.folder
    }

    pub fn refresh_lightbox_quicksaves(&mut self) {
        self.lightbox.refresh_quicksaves();
    }

    pub fn set_lightbox_folder(&mut self, path: PathBuf) {
        if let Err(error) = self.lightbox.set_folder(path) {
            self.notify(format!("LightBox: {error}"));
        }
    }

    fn rename_subtool_dialog(&mut self, ctx: &Context, actions: &mut Actions) {
        let Some(mut dialog) = self.rename_subtool.take() else {
            return;
        };
        let response = egui::Modal::new(Id::unique("rename-subtool"))
            .frame(popup_frame().inner_margin(14))
            .show(ctx, |ui| {
                ui.set_width(300.0);
                ui.label(RichText::new("Rename SubTool").strong());
                let mut input = egui::TextEdit::singleline(&mut dialog.name)
                    .desired_width(ui.available_width())
                    .char_limit(160)
                    .show(ui);
                if std::mem::take(&mut dialog.focus) {
                    use egui::text::{CCursor, CCursorRange};
                    input.response.request_focus();
                    input.state.cursor.set_char_range(Some(CCursorRange::two(
                        CCursor::new(0), CCursor::new(dialog.name.chars().count()),
                    )));
                    input.state.store(ctx, input.response.id);
                }
                let valid = !dialog.name.trim().is_empty();
                let enter = input.response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.horizontal(|ui| {
                    let cancel = ui.button("Cancel").clicked();
                    let rename = ui.add_enabled(valid, egui::Button::new("Rename")).clicked();
                    (cancel, valid && (enter || rename))
                }).inner
            });
        let (cancel, rename) = response.inner;
        if cancel || response.should_close() {
            return;
        }
        if rename {
            actions.rename_subtool = Some((dialog.id, dialog.name.trim().to_owned()));
        } else {
            self.rename_subtool = Some(dialog);
        }
    }

    /// Document › Save As (a path, prefilled) and Revert (asks first: unsaved work is lost).
    fn doc_dialog(&mut self, ctx: &Context, m: &mut Model<'_>, a: &mut Actions) {
        let Some(dialog) = self.doc_dialog.as_mut() else {
            return;
        };
        let mut close = false;
        let response = egui::Modal::new(Id::unique("document-dialog"))
            .backdrop_color(Color32::from_black_alpha(120))
            .frame(Frame::NONE.fill(BG1()).stroke(Stroke::new(1.0, BG4())).inner_margin(16))
            .show(ctx, |ui| {
                ui.set_width(360.0);
                ui.spacing_mut().item_spacing.y = 8.0;
                match dialog {
                    DocDialog::Revert => {
                        ui.label(RichText::new("Revert").size(14.0).strong());
                        ui.label(format!("Open {} again as it was last saved? Changes since then are lost.", m.project_path));
                        ui.horizontal(|ui| {
                            if ui.button("Revert").clicked() {
                                a.revert = true;
                                close = true;
                            }
                            close |= ui.button("Cancel").clicked();
                        });
                    }
                }
            });
        if close || response.should_close() {
            self.doc_dialog = None;
        }
    }

    fn about_dialog(&mut self, ctx: &Context) {
        if !self.about_open {
            return;
        }
        let logo = self.logo_texture(ctx);
        let response = egui::Modal::new(Id::unique("about-klay"))
            .backdrop_color(Color32::from_black_alpha(150))
            .frame(
                Frame::NONE
                    .fill(BG1())
                    .stroke(Stroke::new(1.0, BG4()))
                    .corner_radius(16)
                    .inner_margin(28),
            )
            .show(ctx, |ui| {
                ui.set_width(320.0);
                ui.spacing_mut().item_spacing.y = 10.0;
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("About Klay").size(18.0).strong());
                    ui.add_space(6.0);
                    ui.add(egui::Image::new((logo, vec2(160.0, 160.0))));
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!("Version {}", crate::branding::VERSION)).size(14.0),
                    );
                    ui.label(
                        RichText::new(format!("Built with {}", crate::branding::LANGUAGE)).color(FG2()),
                    );
                    ui.label(
                        RichText::new("Made with love by Ozzy ♥")
                            .font(font(13.5, Weight::Medium))
                            .color(ACC_TEXT()),
                    );
                    ui.hyperlink_to("GitHub repository", crate::branding::REPOSITORY)
                        .on_hover_text(crate::branding::REPOSITORY);
                    // One centred line: the question, then the address to write to.
                    ui.allocate_ui_with_layout(
                        vec2(ui.available_width(), 20.0),
                        Layout::left_to_right(Align::Center).with_main_align(Align::Center),
                        |ui| {
                            ui.spacing_mut().item_spacing.x = 5.0;
                            ui.label(RichText::new("Found a bug? Have a request?").color(FG2()));
                            ui.hyperlink_to(crate::branding::CONTACT, format!("mailto:{}", crate::branding::CONTACT));
                        },
                    );
                    ui.add_space(10.0);
                    ui.add_sized(
                        vec2(104.0, 32.0),
                        egui::Button::new("Close").corner_radius(8),
                    )
                    .clicked()
                })
                .inner
            });
        if response.inner || response.should_close() {
            self.about_open = false;
        }
    }

    fn dropdown(&mut self, ui: &mut Ui, m: &mut Model<'_>, a: &mut Actions) {
        let Some(id) = self.dropdown else {
            return;
        };
        let ctx = ui.ctx().clone();
        let screen = ctx.content_rect();
        let x = self
            .dropdown_anchor
            .left()
            .min(screen.right() - DROPDOWN_W - 6.0)
            .max(screen.left());
        let pos = pos2(x, self.menubar_rect.bottom() + 2.0);
        let max_height = (screen.bottom() - pos.y - 30.0).max(120.0);
        let state = self.layout.palette(id).clone();
        let area = egui::Area::new(Id::unique("palette-dropdown"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .show(&ctx, |ui| {
                Frame::NONE
                    .fill(BG1())
                    .stroke(Stroke::new(1.0, LINE()))
                    .corner_radius(3)
                    .shadow(egui::Shadow {
                        offset: [0, 12],
                        blur: 36,
                        spread: 0,
                        color: Color32::from_black_alpha(150),
                    })
                    .show(ui, |ui| {
                        ui.set_width(DROPDOWN_W);
                        ScrollArea::vertical()
                            .id_salt("dropdown-scroll")
                            .scroll_source(egui::scroll_area::ScrollSource::ALL)
                            .max_height(max_height)
                            // Grow to the palette's full height (down to the status bar)
                            // before scrolling; egui would otherwise keep the first frame's.
                            .min_scrolled_height(max_height)
                            .auto_shrink([false, true])
                            .show(ui, |ui| self.palette(ui, &state, true, m, a));
                    });
            });
        // Click anywhere else (except the menu bar, which toggles) closes it.
        if ui.input(|i| i.pointer.any_pressed()) && !egui::Popup::is_any_open(&ctx) {
            if let Some(p) = ui.input(|i| i.pointer.interact_pos()) {
                if !area.response.rect.contains(p) && !self.menubar_rect.contains(p) {
                    self.dropdown = None;
                }
            }
        }
    }

    // ------------------------------------------------------------ status bar
    fn status_bar(&mut self, ui: &mut Ui, m: &Model<'_>) {
        let now = ui.input(|i| i.time);
        let message = match &self.message {
            Some((text, at)) if now - at < 1.8 => text.clone(),
            _ => {
                self.message = None;
                "Ready".to_string()
            }
        };
        egui::Panel::bottom("status")
            .exact_size(STATUS_H)
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::NONE.fill(BG2()).inner_margin(Margin::symmetric(10, 0)))
            .show(ui, |ui| {
                ui.painter()
                    .hline(ui.max_rect().x_range(), ui.max_rect().top() + 0.5, (1.0, LINE()));
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 16.0;
                    let (r, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                    ui.painter()
                        .circle_filled(r.center(), 4.0, Color32::from_rgb(127, 211, 106));
                    ui.label(RichText::new(message).font(font(12.5, Weight::Medium)).color(FG()));
                    for text in [
                        format!("{} vertices", crate::fmt_count(m.vertices)),
                        format!("{} triangles", crate::fmt_count(m.triangles)),
                        format!("{} chunks", m.chunks),
                    ] {
                        ui.label(RichText::new(text).font(font(12.5, Weight::Regular)).color(FG2()));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        // A fixed box, the text right-aligned in it, so the digits' changing
                        // widths move nothing else along the bar.
                        let (r, _) = ui.allocate_exact_size(vec2(118.0, ui.available_height()), Sense::hover());
                        ui.painter().text(
                            r.right_center(),
                            egui::Align2::RIGHT_CENTER,
                            format!("{:.1} ms · {:.0} fps", m.frame_ms, m.fps),
                            font(12.5, Weight::Regular),
                            FG2(),
                        );
                        ui.add(
                            egui::Label::new(
                                RichText::new("Drag tray space to scroll · Tab hides the interface")
                                    .font(font(12.5, Weight::Regular))
                                    .color(FG3()),
                            )
                            .truncate(),
                        );
                    });
                });
            });
    }

    // ------------------------------------------------------------ shelves
    // ------------------------------------------------------------ trays
    fn divider(&mut self, ui: &mut Ui, side: Side) {
        let panel = match side {
            Side::Left => egui::Panel::left("divider-left"),
            _ => egui::Panel::right("divider-right"),
        };
        let open = self.layout.tray_open(side);
        panel
            .exact_size(DIVIDER_W)
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::NONE.fill(BG2()))
            .show(ui, |ui| {
                let rect = ui.max_rect();
                let resp = ui.interact(rect, Id::unique(("divider", side)), Sense::click());
                let p = ui.painter();
                if resp.hovered() {
                    p.rect_filled(rect, 0, BG3());
                }
                p.vline(rect.left() + 0.5, rect.y_range(), (1.0, LINE()));
                p.vline(rect.right() - 0.5, rect.y_range(), (1.0, LINE()));
                // caret points towards where the tray would go / come from
                let points_left = (side == Side::Left) == open;
                let c = rect.center();
                let tri = if points_left {
                    vec![c + vec2(2.5, -4.5), c + vec2(-2.5, 0.0), c + vec2(2.5, 4.5)]
                } else {
                    vec![
                        c + vec2(-2.5, -4.5),
                        c + vec2(2.5, 0.0),
                        c + vec2(-2.5, 4.5),
                    ]
                };
                p.add(egui::Shape::convex_polygon(
                    tri,
                    if resp.hovered() { ACC() } else { FG3() },
                    Stroke::NONE,
                ));
                if resp
                    .on_hover_text(format!("Toggle {} tray", side.name().to_lowercase()))
                    .clicked()
                {
                    self.layout.set_tray_open(side, !open);
                }
            });
    }

    fn tray(&mut self, ui: &mut Ui, side: Side, m: &mut Model<'_>, a: &mut Actions) {
        let palettes = self.layout.in_tray(side);
        let horizontal = side.horizontal();
        if horizontal && palettes.is_empty() {
            return;
        }
        if !horizontal && !self.layout.tray_open(side) {
            return;
        }
        let screen = ui.ctx().content_rect();
        let panel = match side {
            Side::Top => egui::Panel::top("tray-top"),
            Side::Bottom => egui::Panel::bottom("tray-bottom"),
            Side::Left => egui::Panel::left("tray-left"),
            Side::Right => egui::Panel::right("tray-right"),
        };
        let panel = if horizontal {
            let all_closed = palettes.iter().all(|p| !p.open);
            let size = if all_closed {
                HEADER_H + 1.0
            } else {
                (ui.available_height() * 0.42)
                    .min(280.0)
                    .max(HEADER_H + 1.0)
            };
            panel.exact_size(size)
        } else {
            let width = self
                .layout
                .tray_width
                .min(((screen.width() - 440.0) * 0.5).max(160.0));
            panel.exact_size(width)
        };
        let response = panel
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::NONE.fill(BG1()))
            .show(ui, |ui| {
                let rect = ui.max_rect();
                let p = ui.painter();
                match side {
                    Side::Left => p.vline(rect.right() - 0.5, rect.y_range(), (1.0, LINE())),
                    Side::Right => p.vline(rect.left() + 0.5, rect.y_range(), (1.0, LINE())),
                    Side::Top => p.hline(rect.x_range(), rect.bottom() - 0.5, (1.0, LINE())),
                    Side::Bottom => p.hline(rect.x_range(), rect.top() + 0.5, (1.0, LINE())),
                };
                if palettes.is_empty() {
                    ui.centered_and_justified(|ui| {
                        ui.label(
                            RichText::new("Drop a palette here,\nor dock one from its dock button")
                                .size(12.0)
                                .color(FG3()),
                        );
                    });
                    return;
                }
                if horizontal {
                    let height = ui.available_height();
                    ScrollArea::horizontal()
                        .id_salt(("tray-scroll", side))
                        .scroll_source(egui::scroll_area::ScrollSource::ALL)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.horizontal_top(|ui| {
                                ui.spacing_mut().item_spacing.x = 0.0;
                                for state in &palettes {
                                    ui.scope_builder(
                                        UiBuilder::new()
                                            .max_rect(Rect::from_min_size(
                                                ui.cursor().min,
                                                vec2(f32::INFINITY, height),
                                            ))
                                            .layout(Layout::top_down(Align::Min)),
                                        |ui| {
                                            self.palette(ui, state, false, m, a);
                                        },
                                    );
                                    let x = ui.cursor().min.x;
                                    ui.painter().vline(x - 0.5, rect.y_range(), (1.0, LINE()));
                                }
                            });
                        });
                } else {
                    ScrollArea::vertical()
                        .id_salt(("tray-scroll", side))
                        .scroll_source(egui::scroll_area::ScrollSource::ALL)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            for state in &palettes {
                                self.palette(ui, state, false, m, a);
                            }
                            ui.add_space(24.0);
                        });
                }
            })
            .response;
        // Empty space in a tray accepts a drop at the end.
        if response.contains_pointer()
            && ui.input(|i| i.pointer.any_released())
            && self.pending_move.is_none()
        {
            if let Some(id) = egui::DragAndDrop::take_payload::<PaletteId>(ui.ctx()) {
                self.pending_move = Some((*id, Place::Tray(side), None));
            }
        }
    }

    // ------------------------------------------------------------ palette shell
    fn palette(
        &mut self,
        ui: &mut Ui,
        state: &PaletteState,
        floating: bool,
        m: &mut Model<'_>,
        a: &mut Actions,
    ) {
        let id = state.id;
        let horizontal = matches!(state.place, Place::Tray(s) if s.horizontal()) && !floating;
        let open = state.open || floating;
        ui.push_id(("palette", id), |ui| {
            let response = Frame::NONE
                .fill(BG1())
                .show(ui, |ui| {
                    if horizontal {
                        ui.set_min_width(if open { SECTION_W } else { 150.0 });
                    } else {
                        ui.set_width(ui.available_width());
                    }
                    // header
                    let width = ui.available_width();
                    let (hr, _) = ui.allocate_exact_size(vec2(width, HEADER_H), Sense::hover());
                    let hovered = ui.rect_contains_pointer(hr);
                    let p = ui.painter();
                    p.rect_filled(hr, 0, if hovered { BG4() } else { HEAD() });
                    p.hline(hr.x_range(), hr.top() + 0.5, (1.0, LINE()));
                    p.hline(hr.x_range(), hr.bottom() - 0.5, (1.0, LINE()));
                    // dock button: click = menu, drag = move
                    let dock_rect = Rect::from_center_size(
                        hr.left_center() + vec2(12.0, 0.0),
                        vec2(18.0, 18.0),
                    );
                    let dock =
                        ui.interact(dock_rect, Id::unique(("dock", id)), Sense::click_and_drag());
                    dock.dnd_set_drag_payload(id);
                    let dock_color = if dock.hovered() || dock.dragged() {
                        ACC()
                    } else {
                        FG3()
                    };
                    if dock.hovered() {
                        ui.painter().circle_filled(dock_rect.center(), 9.0, BG4());
                    }
                    ui.painter().circle_stroke(
                        dock_rect.center(),
                        4.6,
                        Stroke::new(1.2, dock_color),
                    );
                    ui.painter()
                        .circle_filled(dock_rect.center(), 1.8, dock_color);
                    self.dock_menu(&dock, id);
                    // Accent tick, then the palette name in the heaviest weight of the tray.
                    let x = hr.left() + 26.0;
                    ui.painter().rect_filled(
                        Rect::from_center_size(pos2(x, hr.center().y), vec2(3.0, 16.0)),
                        1,
                        ACC(),
                    );
                    if !floating {
                        chevron(ui.painter(), hr.right_center() - vec2(14.0, 0.0), open, FG2());
                    }
                    ui.painter().text(
                        pos2(x + 8.0, hr.center().y),
                        Align2::LEFT_CENTER,
                        id.name(),
                        font(14.0, Weight::SemiBold),
                        FG(),
                    );
                    if floating {
                        if let Place::Tray(side) = state.place {
                            tag(
                                ui.painter(),
                                hr.right_center() - vec2(10.0, 0.0),
                                &format!("{} tray", side.name().to_lowercase()),
                            );
                        }
                    } else {
                        let title_rect =
                            Rect::from_min_max(pos2(hr.left() + 22.0, hr.top()), hr.max);
                        if ui
                            .interact(title_rect, Id::unique(("title", id)), Sense::click())
                            .clicked()
                        {
                            self.layout.palette_mut(id).open = !state.open;
                        }
                    }
                    // body
                    if open {
                        if horizontal {
                            let max_h = (ui.available_height() - 2.0).max(40.0);
                            ScrollArea::vertical()
                                .id_salt("palette-body")
                                .scroll_source(egui::scroll_area::ScrollSource::ALL)
                                .max_height(max_h)
                                .auto_shrink([true, true])
                                .show(ui, |ui| {
                                    ui.horizontal_top(|ui| {
                                        ui.spacing_mut().item_spacing.x = 0.0;
                                        self.palette_body(ui, id, true, m, a);
                                    });
                                });
                        } else {
                            self.palette_body(ui, id, false, m, a);
                        }
                    }
                })
                .response;
            if !floating {
                if self.scroll_to == Some(id) {
                    ui.scroll_to_rect(response.rect, Some(Align::Min));
                    self.scroll_to = None;
                }
                // drop before this palette
                if let Some(payload) = response.dnd_hover_payload::<PaletteId>() {
                    if *payload != id {
                        let r = response.rect;
                        if horizontal {
                            ui.painter()
                                .vline(r.left(), r.y_range(), Stroke::new(2.0, ACC()));
                        } else {
                            ui.painter()
                                .hline(r.x_range(), r.top(), Stroke::new(2.0, ACC()));
                        }
                        if ui.input(|i| i.pointer.any_released()) {
                            egui::DragAndDrop::take_payload::<PaletteId>(ui.ctx());
                            self.pending_move = Some((*payload, state.place, Some(id)));
                        }
                    }
                }
            }
        });
    }

    fn dock_menu(&mut self, anchor: &egui::Response, id: PaletteId) {
        let current = self.layout.palette(id).place;
        let open = self.layout.palette(id).open;
        egui::Popup::menu(anchor)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
            .frame(popup_frame())
            .show(|ui| {
                ui.set_min_width(150.0);
                ui.label(
                    RichText::new(id.name().to_uppercase())
                        .size(11.0)
                        .color(FG3()),
                );
                for side in Side::ALL {
                    let label = format!("{} tray", side.name());
                    if menu_item(ui, &label, current == Place::Tray(side)).clicked() {
                        self.pending_move = Some((id, Place::Tray(side), None));
                    }
                }
                ui.separator();
                if menu_item(ui, "Menu only (undock)", current == Place::Menu).clicked() {
                    self.pending_move = Some((id, Place::Menu, None));
                }
                if current != Place::Menu
                    && menu_item(ui, if open { "Collapse" } else { "Expand" }, false).clicked()
                {
                    self.layout.palette_mut(id).open = !open;
                }
            });
    }

    /// Collapsible sub-palette. Returns whether its body should be drawn.
    fn section(
        &mut self,
        ui: &mut Ui,
        pal: PaletteId,
        sid: &str,
        title: &str,
        tag_text: Option<&str>,
        default_open: bool,
    ) -> bool {
        let key = format!("{}/{}", pal.name(), sid);
        let open = *self.layout.sections.get(&key).unwrap_or(&default_open);
        #[cfg(test)]
        let open = open || self.open_all;
        let (r, resp) =
            ui.allocate_exact_size(vec2(ui.available_width(), SECTION_H), Sense::click());
        // Section titles: small capitals on the tray, a divider above, the chevron and any
        // state on the right. Palette titles stay the bolder level above them.
        let p = ui.painter();
        if resp.hovered() {
            p.rect_filled(r, 0, BG3());
        }
        p.hline(r.x_range(), r.top() + 0.5, (1.0, LINE2()));
        let color = if resp.hovered() || open { FG2() } else { FG3() };
        let title_job = caps(title, 11.5, FG2());
        let galley = p.layout_job(title_job);
        p.galley(pos2(r.left() + 12.0, r.center().y - galley.size().y * 0.5), galley, FG2());
        chevron(p, r.right_center() - vec2(14.0, 0.0), open, color);
        if let Some(t) = tag_text {
            tag(p, r.right_center() - vec2(28.0, 0.0), t);
        }
        if resp.clicked() {
            if open == default_open {
                self.layout.sections.insert(key, !open);
            } else {
                self.layout.sections.remove(&key);
            }
            return !open;
        }
        open
    }

    /// Section header plus body, laid out side by side in horizontal trays.
    #[allow(clippy::too_many_arguments)]
    fn sec(
        &mut self,
        ui: &mut Ui,
        horizontal: bool,
        pal: PaletteId,
        sid: &str,
        title: &str,
        tag_text: Option<&str>,
        default_open: bool,
        enabled: bool,
        body: &mut dyn FnMut(&mut Self, &mut Ui),
    ) {
        let mut draw = |ws: &mut Self, ui: &mut Ui| {
            if ws.section(ui, pal, sid, title, tag_text, default_open) {
                Frame::NONE
                    .inner_margin(Margin {
                        left: 12,
                        right: 12,
                        top: 4,
                        bottom: 12,
                    })
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 6.0;
                        ui.set_width(ui.available_width());
                        ui.add_enabled_ui(enabled, |ui| body(ws, ui));
                    });
            }
        };
        if horizontal {
            ui.scope_builder(
                UiBuilder::new()
                    .max_rect(Rect::from_min_size(
                        ui.cursor().min,
                        vec2(SECTION_W, f32::INFINITY),
                    ))
                    .layout(Layout::top_down(Align::Min)),
                |ui| {
                    ui.set_width(SECTION_W);
                    draw(self, ui);
                },
            );
        } else {
            draw(self, ui);
        }
    }

    // ------------------------------------------------------------ palette contents
    /// The chosen slicer's name and command line: the custom command, the stored slicer,
    /// else the first one found.
    pub fn chosen_slicer(&mut self) -> Option<(String, String)> {
        let settings = self.layout.print.clone();
        if settings.slicer == crate::print::CUSTOM {
            let cmd = settings.command.trim();
            return (!cmd.is_empty()).then(|| ("the custom command".to_string(), cmd.to_string()));
        }
        let found = self.slicers.get_or_insert_with(crate::print::detect);
        found.iter().find(|s| s.id == settings.slicer).or(found.first()).map(|s| (s.name.clone(), s.exec.clone()))
    }

    /// 3D Print (ZBrush: 3D Print Hub).
    fn print_palette(&mut self, ui: &mut Ui, h: bool, m: &mut Model<'_>, a: &mut Actions) {
        use crate::print::{CUSTOM, Unit};
        let id = PaletteId::Print;
        // Strata first: the top choice for printing (only in builds with the bridge).
        if cfg!(feature = "strata") {
            self.sec(ui,h,id,"strata","Strata",None,true,true,&mut |ws,ui|{
                ui.add_enabled_ui(!ws.strata_pending,|ui|{
                    a.send_strata|=ui.add_sized([ui.available_width(),CONTROL_H],egui::Button::new("Send to Strata").truncate()).on_hover_text("Open Strata and transfer CPU geometry at the print size set under Size. Existing source links keep their original scale.").clicked();
                    a.update_strata|=ui.add_enabled(ws.strata_can_update,egui::Button::new("Update in Strata").min_size(vec2(ui.available_width(),CONTROL_H))).on_hover_text("Replace linked source geometry, keeping Strata placement and print settings.").on_disabled_hover_text("Send these subtools to Strata first.").clicked();
                });
                ui.checkbox(&mut ws.strata_visible,"Visible subtools").on_hover_text("Off: active subtool. On: every visible subtool. Exact shown subdivision levels; all faces.");
                if ws.strata_pending{note(ui,"Sending to Strata");}
            });
        }
        self.sec(ui, h, id, "size", "Size", None, true, true, &mut |ws, ui| {
            let ps = &mut ws.layout.print;
            let at = Unit::ALL.iter().position(|u| *u == ps.unit).unwrap_or(0);
            let names: Vec<&str> = Unit::ALL.iter().map(|u| u.name()).collect();
            if let Some(i) = seg(ui, &names, at, false) {
                ps.unit = Unit::ALL[i];
            }
            let unit = ps.unit;
            match m.print_extent.filter(|e| e.max_element() > 0.0) {
                Some(extent) => {
                    let size = ps.printed_size(extent) / unit.mm();
                    // Typing any one size scales the whole print evenly.
                    for (k, label) in ["Width", "Depth", "Height"].into_iter().enumerate() {
                        let mut v = size[k];
                        if print_size_row(ui, label, &mut v, unit) && v > 0.0 {
                            let model = ps.printed_size(extent)[k] / ps.scale;
                            if model > 0.0 {
                                ps.scale = (v * unit.mm() / model).clamp(1e-4, 1e6);
                            }
                        }
                    }
                }
                None => note(ui, "Nothing visible to print."),
            }
            let mut per = ps.scale / unit.mm();
            if print_size_row(ui, "1 unit", &mut per, unit) && per > 0.0 {
                ps.scale = (per * unit.mm()).clamp(1e-4, 1e6);
            }
            ui.checkbox(&mut ps.z_up, "Z Up")
                .on_hover_text("Stand the model on the bed as it stands on screen (Klay is Y up, printers Z up)");
            note(ui, "Typing a size scales the print evenly; the model is not changed. Files are written in mm. Kept with the workspace.");
        });
        self.sec(ui, h, id, "export", "Export", None, true, true, &mut |ws, ui| {
            a.export_stl |= ui
                .add_sized([ui.available_width(), CONTROL_H], egui::Button::new("Export STL").truncate())
                .on_hover_text("Every visible subtool at its shown level as one binary STL, at the size above")
                .shelf(ui, "cmd:export-stl")
                .clicked();
            let target = ws.chosen_slicer().map(|(name, _)| name);
            let label = match &target {
                Some(_) if ws.layout.print.slicer == CUSTOM => "Send to Custom".to_string(),
                Some(name) => format!("Send to {name}"),
                None => "Send to Slicer".to_string(),
            };
            ui.add_enabled_ui(target.is_some(), |ui| {
                a.send_slicer |= ui
                    .add_sized([ui.available_width(), CONTROL_H], egui::Button::new(label).truncate())
                    .on_hover_text("Write the STL to a temporary file and open it in the slicer")
                    .on_disabled_hover_text("No slicer found: pick Custom below and type its command")
                    .shelf(ui, "cmd:send-slicer")
                    .clicked();
            });
            if !m.status.is_empty() && (m.status.starts_with("Export") || m.status.starts_with("Sent") || m.status.starts_with("Send")) {
                note(ui, m.status);
            }
        });
        self.sec(ui, h, id, "slicer", "Slicer", None, true, true, &mut |ws, ui| {
            let found = ws.slicers.get_or_insert_with(crate::print::detect).clone();
            let ps = &mut ws.layout.print;
            let chosen = if ps.slicer == CUSTOM {
                None
            } else {
                found.iter().position(|s| s.id == ps.slicer).or((!found.is_empty()).then_some(0))
            };
            for (i, s) in found.iter().enumerate() {
                if ui
                    .add_sized([ui.available_width(), CONTROL_H], egui::Button::new(&s.name).selected(chosen == Some(i)).truncate())
                    .on_hover_text(&s.exec)
                    .clicked()
                {
                    ps.slicer = s.id.clone();
                }
            }
            if found.is_empty() {
                note(ui, "No slicer found (PrusaSlicer, OrcaSlicer, Bambu Studio, Cura, Creality Print…).");
            }
            let custom = ps.slicer == CUSTOM;
            ui.horizontal(|ui| {
                let w = (ui.available_width() - 4.0) * 0.5;
                if ui
                    .add_sized([w, CONTROL_H], egui::Button::new("Custom").selected(custom).truncate())
                    .on_hover_text("Open the STL with a command of your own")
                    .clicked()
                {
                    ps.slicer = if custom { String::new() } else { CUSTOM.to_string() };
                }
                if ui
                    .add_sized([w, CONTROL_H], egui::Button::new("Rescan").truncate())
                    .on_hover_text("Look for installed slicers again")
                    .clicked()
                {
                    ws.slicers = None;
                }
            });
            let ps = &mut ws.layout.print;
            if ps.slicer == CUSTOM {
                ui.add(egui::TextEdit::singleline(&mut ps.command).hint_text("my-slicer {file}").desired_width(f32::INFINITY))
                    .on_hover_text("{file} is the STL; without it the file goes at the end. Quotes keep words with spaces together.");
            }
            note(ui, "Send writes the STL to Klay's cache folder and opens it there. The choice is kept with the workspace.");
        });
        self.sec(ui, h, id, "check", "Check", None, true, true, &mut |_, ui| {
            a.print_check |= ui
                .add_sized([ui.available_width(), CONTROL_H], egui::Button::new("Check Mesh").truncate())
                .on_hover_text("Look for holes, non-manifold and flipped edges in every visible subtool at its shown level")
                .shelf(ui, "cmd:print-check")
                .clicked();
            let Some(r) = m.print_report else {
                note(ui, "Slicers want one closed, manifold surface: no holes, no edges shared by three or more triangles.");
                return;
            };
            let c = &r.total;
            let (verdict, color) = if c.watertight() { ("Watertight", ACC_TEXT()) } else { ("Not watertight", Color32::from_rgb(230, 120, 90)) };
            ui.label(RichText::new(verdict).font(font(13.0, Weight::SemiBold)).color(color));
            kv(ui, "Triangles", &crate::fmt_count(c.triangles));
            kv(ui, "Shells", &c.shells.to_string());
            kv(ui, "Holes", &format!("{} ({} open edges)", c.holes, crate::fmt_count(c.open_edges)));
            kv(ui, "Non-manifold edges", &crate::fmt_count(c.non_manifold));
            kv(ui, "Flipped edges", &crate::fmt_count(c.flipped));
            if r.rows.len() > 1 {
                for (name, sc) in &r.rows {
                    let count = |n: usize, one: &str, many: &str| format!("{} {}", crate::fmt_count(n), if n == 1 { one } else { many });
                    let mut parts = Vec::new();
                    if sc.holes > 0 || sc.open_edges > 0 {
                        parts.push(count(sc.holes, "hole", "holes"));
                    }
                    if sc.non_manifold > 0 {
                        parts.push(count(sc.non_manifold, "non-manifold", "non-manifold"));
                    }
                    if sc.flipped > 0 {
                        parts.push(count(sc.flipped, "flipped", "flipped"));
                    }
                    let what = if parts.is_empty() { "closed".to_string() } else { parts.join(" · ") };
                    kv(ui, name, &what);
                }
            }
            if m.print_stale {
                note(ui, "The model changed since this check.");
            }
            let top = m.levels.len().saturating_sub(1);
            if !c.watertight() {
                ui.add_enabled_ui(top == 0, |ui| {
                    a.repair_mesh |= ui
                        .add_sized([ui.available_width(), CONTROL_H], egui::Button::new("Repair Mesh").truncate())
                        .on_hover_text("Weld open seams, split non-manifold edges, turn flipped polygons and cap the holes of the active subtool (Mesh › Geometry › Repair Mesh)")
                        .on_disabled_hover_text("Needs a subtool without subdivision levels (Mesh › Del Higher)")
                        .clicked();
                });
                ui.add_enabled_ui(m.wedge_refusal.is_none(), |ui| {
                    let r = ui
                        .add_sized([ui.available_width(), CONTROL_H], egui::Button::new("Remesh").truncate())
                        .on_hover_text("Rebuild the active subtool as one even, closed surface (Mesh › Remesh)");
                    let r = match m.wedge_refusal {
                        Some(why) => r.on_disabled_hover_text(why),
                        None => r,
                    };
                    if r.clicked() {
                        if m.wedge_on {
                            a.wedge_now = true;
                        } else {
                            a.wedge_toggle = true;
                        }
                    }
                });
                note(ui, "Repair Mesh keeps the polygons and fixes them; Remesh rebuilds an even, closed surface and also gets rid of self-intersections. Both act on the active subtool.");
            }
            if c.shells > 1 {
                note(ui, "Several shells: most slicers join overlapping shells; Remesh or SubTool › Merge Down + Remesh makes one.");
            }
            if r.booleans > 0 {
                note(ui, "Subtract / Intersect subtools are written as they are: SubTool › Make Boolean Mesh carves them first.");
            }
        });
    }

    fn palette_body(
        &mut self,
        ui: &mut Ui,
        id: PaletteId,
        h: bool,
        m: &mut Model<'_>,
        a: &mut Actions,
    ) {
        match id {
            PaletteId::Alpha => {
                self.sec(ui,h,id,"alpha","Alphas",None,true,true,&mut |ws,ui|{ws.asset_controls(ui,false);ws.asset_grid(ui,false)});
            }
            PaletteId::Texture => {
                self.sec(ui,h,id,"textures","Textures",None,true,true,&mut |ws,ui|{ws.asset_controls(ui,true);ws.asset_grid(ui,true)});
            }
            PaletteId::Brush => {
                self.sec(
                    ui,
                    h,
                    id,
                    "brushes",
                    "Brushes",
                    None,
                    true,
                    true,
                    &mut |ws, ui| {
                        ui.horizontal_wrapped(|ui| {
                            if ui.button("Save Brush…").clicked() {
                                ws.open_save_brush(m.brush.kind);
                            }
                            if ui.button("User Brushes").clicked() {
                                ws.open_lightbox_category("User Brushes");
                            }
                        });
                        ws.brush_palette(ui,m);
                    },
                );
                self.sec(
                    ui,
                    h,
                    id,
                    "mods",
                    "Modifiers",
                    None,
                    true,
                    true,
                    &mut |ws, ui| {
                        draw_size_slider(ui, "Radius", &mut m.brush.radius, false);
                        zslider(
                            ui,
                            "Strength",
                            &mut m.brush.strength,
                            0.0..=1.0,
                            false,
                            false,
                            2,
                        );
                        if let Some(i) = seg(ui, &["Add", "Subtract"], ws.subtract as usize, false)
                        {
                            ws.subtract = i == 1;
                        }
                        zslider(ui,"Focal Shift",&mut m.brush.focal_shift,-100.0..=100.0,false,false,0);
                    },
                );
                self.sec(ui, h, id, "sculptris", "Sculptris Pro", None, true, true, &mut |ws, ui| {
                    ui.checkbox(&mut ws.sculptris, "Sculptris Pro")
                        .on_hover_text("Strokes add and remove triangles under the brush as you sculpt (subtools without subdivision levels)");
                    ui.add_enabled_ui(ws.sculptris, |ui| {
                        zslider(ui, "Detail", &mut ws.sculptris_detail, 0.0..=100.0, false, false, 0);
                    });
                    note(ui, "Triangles follow Draw Size: a smaller brush makes smaller ones · Smooth (Shift) coarsens to its own size · masked surface stays as it is");
                });
                if m.brush.kind.is_zmodeler() {
                    self.sec(ui, h, id, "zmodeler", "ZModeler", None, true, true, &mut |ws, ui| {
                        use crate::zmodeler::{EdgeAction, PointAction, PolyAction, PolyTarget};
                        // Rows of up to five actions; the chosen one lit in its row.
                        let rows = |ui: &mut Ui, names: &[&str], at: usize| -> Option<usize> {
                            let mut picked = None;
                            for (row, chunk) in names.chunks(5).enumerate() {
                                let lit = if at / 5 == row { at % 5 } else { usize::MAX };
                                if let Some(i) = seg(ui, chunk, lit, false) {
                                    picked = Some(row * 5 + i);
                                }
                            }
                            picked
                        };
                        ui.label(RichText::new("Polygon").size(12.0).color(FG2()));
                        let names: Vec<&str> = PolyAction::ALL.iter().map(|x| x.name()).collect();
                        let at = PolyAction::ALL.iter().position(|x| *x == ws.zm_poly).unwrap_or(0);
                        if let Some(i) = rows(ui, &names, at) {
                            ws.zm_poly = PolyAction::ALL[i];
                        }
                        let targets: Vec<&str> = PolyTarget::ALL.iter().map(|x| x.name()).collect();
                        let at = PolyTarget::ALL.iter().position(|x| *x == ws.zm_target).unwrap_or(0);
                        if let Some(i) = seg(ui, &targets, at, false) {
                            ws.zm_target = PolyTarget::ALL[i];
                        }
                        ui.label(RichText::new("Edge").size(12.0).color(FG2()));
                        let names: Vec<&str> = EdgeAction::ALL.iter().map(|x| x.name()).collect();
                        let at = EdgeAction::ALL.iter().position(|x| *x == ws.zm_edge).unwrap_or(0);
                        if let Some(i) = rows(ui, &names, at) {
                            ws.zm_edge = EdgeAction::ALL[i];
                        }
                        if ws.zm_edge.takes_loop() {
                            ui.checkbox(&mut ws.zm_edge_loop, "EdgeLoop").on_hover_text("The whole loop, not just the edge");
                        }
                        ui.label(RichText::new("Point").size(12.0).color(FG2()));
                        let names: Vec<&str> = PointAction::ALL.iter().map(|x| x.name()).collect();
                        let at = PointAction::ALL.iter().position(|x| *x == ws.zm_point).unwrap_or(0);
                        if let Some(i) = rows(ui, &names, at) {
                            ws.zm_point = PointAction::ALL[i];
                        }
                        note(ui, "Hover a polygon, edge or point and press Space for its actions · the hint under the menu says whether to click or drag · Bridge and Stitch: click one, then the other · Transpose: click to put the gizmo there, then drag its handles · EdgeLoop widens Delete, Bevel, Crease, Slide, Move, Mask, Unweld and Transpose to the loop · Crease and Mask click again to undo");
                    });
                }
                if m.brush.kind.is_imm() {
                    self.sec(ui, h, id, "imm", "Insert Mesh", None, true, true, &mut |ws, ui| {
                        let shapes = crate::insert_mesh::SHAPES;
                        let names: Vec<&str> = shapes.iter().map(|p| p.short()).collect();
                        let at = shapes.iter().position(|p| *p == ws.insert_shape).unwrap_or(0);
                        if let Some(i) = seg(ui, &names, at, false) {
                            ws.insert_shape = shapes[i];
                        }
                        note(ui, "Drag on the model: the mesh stands on the surface, the drag sets its size · new polygroup, the rest masked · Shift smooths");
                    });
                }
                self.sec(
                    ui,
                    h,
                    id,
                    "tablet",
                    "Tablet pressure",
                    None,
                    true,
                    true,
                    &mut |ws, ui| {
                        // ZBrush keeps Tablet Pressure per brush; Global is shared by every
                        // brush without its own.
                        let kind = ws.held_brush.unwrap_or(m.brush.kind);
                        let own = ws.brush_pressure.contains_key(&kind);
                        if let Some(i) = seg(ui, &["Global", kind.name()], own as usize, false) {
                            if i == 1 && !own {
                                let t = ws.tablet(kind);
                                ws.brush_pressure.insert(kind, t);
                            } else if i == 0 {
                                ws.brush_pressure.remove(&kind);
                            }
                        }
                        let mut t = ws.tablet(kind);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 16.0;
                            ui.checkbox(&mut t.size, "Size")
                                .on_hover_text("Pen pressure scales Draw Size");
                            ui.checkbox(&mut t.intensity, "Z Intensity")
                                .on_hover_text("Pen pressure scales Z Intensity (strength)");
                        });
                        let reading = match (m.tablet_on, m.pressure) {
                            (false, _) => "off".to_string(),
                            (true, Some(p)) => format!("{:.0} %", p * 100.0),
                            (true, None) => "mouse".to_string(),
                        };
                        kv(ui, "Pressure", &reading);
                        // Device names and reasons are long: a wrapping line, not a value.
                        if !m.tablet.is_empty() {
                            note(ui, &format!("Pen: {}", m.tablet));
                        }
                        let live = m.pressure.filter(|_| m.tablet_on);
                        for size in [true, false] {
                            ui.label(RichText::new(if size { "Size curve" } else { "Intensity curve" }).size(12.0).color(FG2()));
                            let mut drag = ws.curve_drag.filter(|d| d.0 == size).map(|d| d.1);
                            let curve = if size { &mut t.size_curve } else { &mut t.intensity_curve };
                            pressure_curve_editor(ui, curve, &mut drag, live);
                            let presets = crate::pressure::PressureCurve::PRESETS;
                            let at = presets
                                .iter()
                                .position(|name| *curve == crate::pressure::PressureCurve::preset(name))
                                .unwrap_or(usize::MAX);
                            if let Some(i) = seg(ui, &presets, at, false) {
                                *curve = crate::pressure::PressureCurve::preset(presets[i]);
                            }
                            if drag.is_some() {
                                ws.curve_drag = drag.map(|i| (size, i));
                            } else if ws.curve_drag.is_some_and(|d| d.0 == size) {
                                ws.curve_drag = None;
                            }
                        }
                        ws.set_tablet(kind, t);
                        note(ui, "Drag a point · click to add one · double-click to remove it · Grab keeps its size");
                    },
                );
                self.sec(
                    ui,
                    h,
                    id,
                    "auto",
                    "Auto Masking",
                    None,
                    false,
                    true,
                    &mut |ws, ui| {
                        let auto = &mut ws.assets.auto;
                        ui.checkbox(&mut auto.backface, "BackfaceMask")
                            .on_hover_text("Leave surface turned away from you alone: the far side of thin parts");
                        ui.checkbox(&mut auto.topological, "Topological")
                            .on_hover_text("Only the surface joined to the point under the brush, inside the brush: the next finger or the other lip stays");
                        note(ui, "Every sculpt and paint brush, with symmetry too.");
                    },
                );
            }
            PaletteId::Print => self.print_palette(ui, h, m, a),
            PaletteId::Document => {
                self.sec(
                    ui,
                    h,
                    id,
                    "doc",
                    "Document",
                    None,
                    true,
                    true,
                    &mut |ws, ui| {
                        let name = std::path::Path::new(m.project_path.as_str())
                            .file_name()
                            .map_or_else(String::new, |n| n.to_string_lossy().to_string());
                        kv(ui, "Name", &name);
                        kv(ui, "Subtools", &m.subtools.len().to_string());
                        let saved = std::path::Path::new(m.project_path.as_str()).is_file();
                        let folder = std::path::Path::new(m.project_path.as_str())
                            .parent()
                            .filter(|_| saved)
                            .map_or_else(|| "Not saved yet".to_string(), |p| p.display().to_string());
                        ui.add(egui::Label::new(RichText::new(&folder).monospace().size(11.0).color(FG2())).truncate())
                            .on_hover_text(if saved { m.project_path.as_str() } else { "Save picks a file for it" });
                        let mut clicked = [false; 6];
                        for (row, cells) in [
                            [
                                ("New", true, "Start over with one subtool from Mesh › Initialize"),
                                ("Open", true, "Pick a project file to open · Ctrl + O"),
                                ("Save", true, "Save every subtool to the project's file (the first time, pick one) · Ctrl + S"),
                            ],
                            [
                                ("Save As", true, "Pick a new file, save every subtool there and keep working in it"),
                                ("Revert", saved, "Open this project again as it was last saved"),
                                ("Snapshot", true, "Save the canvas inside the document frame as a PNG next to the project"),
                            ],
                        ]
                        .into_iter()
                        .enumerate()
                        {
                            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
                            let w = (r.width() - 6.0) / 3.0;
                            for (col, (label, on, hint)) in cells.into_iter().enumerate() {
                                let cell = Rect::from_min_size(r.min + vec2(col as f32 * (w + 3.0), 0.0), vec2(w, 20.0));
                                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(cell));
                                child.spacing_mut().button_padding = vec2(2.0, 1.0);
                                if !on {
                                    child.disable();
                                }
                                clicked[row * 3 + col] = child
                                    .put(cell, egui::Button::new(RichText::new(label).size(12.0)).truncate())
                                    .on_hover_text(hint)
                                    .clicked();
                            }
                        }
                        a.new_project |= clicked[0];
                        a.open |= clicked[1];
                        a.save |= clicked[2];
                        a.save_as |= clicked[3];
                        if clicked[4] {
                            ws.doc_dialog = Some(DocDialog::Revert);
                        }
                        a.snapshot |= clicked[5];
                        note(ui, "Saves every subtool with its levels and sculpting; undo history is not saved.");
                    },
                );
                self.sec(ui, h, id, "spotlight", "Spotlight", None, false, true, &mut |ws, ui| {
                    let r = ui
                        .add_sized([ui.available_width(), 20.0], egui::Button::new("Load Image"))
                        .on_hover_text("Lay a picture over the canvas to work from, and to paint and sculpt through (ZBrush: Spotlight)");
                    if r.shelf(ui, "cmd:spotlight").clicked() {
                        a.spotlight_load = true;
                    }
                    let mut remove = false;
                    if let Some(sp) = ws.spotlight.as_mut() {
                        ui.add(egui::Label::new(RichText::new(&sp.name).size(12.0).color(FG2())).truncate());
                        ui.horizontal_wrapped(|ui| {
                            ui.checkbox(&mut sp.shown, "Show").on_hover_text("Show the picture (Shift + Z)");
                            ui.checkbox(&mut sp.edit, "Edit").on_hover_text("Drag on the canvas moves the picture instead of sculpting (Z)");
                            ui.checkbox(&mut sp.paint_through, "Paint through").on_hover_text("Polypaint takes the picture's colours and brushes its brightness as strength, where the model lies under it");
                        });
                        zslider(ui, "Opacity", &mut sp.place.opacity, 0.05..=1.0, false, false, 2);
                        zslider(ui, "Scale", &mut sp.place.scale, 0.05..=4.0, true, false, 2);
                        let mut deg = sp.place.angle.to_degrees();
                        if zslider(ui, "Rotate", &mut deg, -180.0..=180.0, false, false, 0) {
                            sp.place.angle = deg.to_radians();
                        }
                        remove = ui
                            .add_sized([ui.available_width(), CONTROL_H], egui::Button::new(RichText::new("Remove").size(12.0)))
                            .on_hover_text("Take the picture away")
                            .clicked();
                    } else {
                        note(ui, "No picture · PNG, JPEG or BMP");
                    }
                    if remove {
                        ws.spotlight = None;
                    }
                });
                self.sec(ui, h, id, "reference", "Reference", None, false, true, &mut |ws, ui| {
                    let r = ui
                        .add_sized([ui.available_width(), 20.0], egui::Button::new("Load Images"))
                        .on_hover_text("Put pictures on planes in the scene, behind the model, to model against; the view turns round them (ZBrush: Image Plane). Pick several at once: a name with front, side (left, right), back or top in it goes to that view, the rest fill Front, Side and Back in turn");
                    if r.shelf(ui, "cmd:reference").clicked() {
                        a.reference_load = Some(None);
                    }
                    ui.horizontal(|ui| {
                        use crate::reference::View;
                        let slots = [View::Front, View::Side, View::Back];
                        let w = (ui.available_width() - 2.0 * ui.spacing().item_spacing.x) / 3.0;
                        for v in slots {
                            let has = ws.references.iter().any(|r| r.view == v);
                            let text = RichText::new(v.label()).size(12.0).color(if has { FG() } else { FG2() });
                            if ui
                                .add_sized([w, CONTROL_H], egui::Button::new(text).truncate())
                                .on_hover_text(format!("Load one picture as the {} reference, in place of the one there", v.label().to_lowercase()))
                                .clicked()
                            {
                                a.reference_load = Some(Some(v));
                            }
                        }
                    });
                    let mut remove = None;
                    let views = crate::reference::View::ALL;
                    let labels: Vec<&str> = views.iter().map(|v| v.label()).collect();
                    for (k, re) in ws.references.iter_mut().enumerate() {
                        ui.push_id(("reference", k), |ui| {
                            ui.separator();
                            ui.horizontal(|ui| {
                                ui.checkbox(&mut re.shown, "").on_hover_text("Draw the plane");
                                let x = ui.add(egui::Button::new(RichText::new("×").size(13.0)).frame(false)).on_hover_text("Take the picture away");
                                if x.clicked() {
                                    remove = Some(k);
                                }
                                ui.add(egui::Label::new(RichText::new(&re.name).size(12.0).color(FG2())).truncate()).on_hover_text(&re.name);
                            });
                            ui.add_enabled_ui(!re.locked, |ui| {
                                if let Some(i) = seg(ui, &labels, views.iter().position(|&v| v == re.view).unwrap_or(0), false) {
                                    a.reference_view = Some((k, views[i]));
                                }
                            });
                            zslider(ui, "Opacity", &mut re.opacity, 0.05..=1.0, false, false, 2);
                            ui.add_enabled_ui(!re.locked, |ui| {
                                zslider(ui, "Size", &mut re.size, 0.1..=100.0, true, false, 2);
                            });
                            ui.checkbox(&mut re.locked, "Lock").on_hover_text("Keep the plane where it is: the view and Size stay as they are, and a new picture for its view takes its place");
                        });
                    }
                    if ws.references.is_empty() {
                        note(ui, "No pictures · PNG, JPEG or BMP · saved with the project");
                    } else {
                        note(ui, "Each plane shows from the side it faces: Front, Side, Back and Top sit behind the model that way; Free sits behind it as you see it now, and stays there");
                    }
                    if let Some(k) = remove {
                        ws.references.remove(k);
                    }
                });
                self.sec(ui, h, id, "render", "Render", None, false, true, &mut |ws, ui| {
                    ui.add_enabled_ui(!ws.rendering, |ui| {
                        ui.horizontal(|ui| {
                            let w = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;
                            let r = ui
                                .add_sized([w, 20.0], egui::Button::new("Render").truncate())
                                .on_hover_text("Draw the view again with shadows and ambient occlusion, antialiased, and save it as PNG (ZBrush: BPR) · runs in the background");
                            if r.shelf(ui, "cmd:render").clicked() {
                                a.render = true;
                            }
                            let r = ui
                                .add_sized([w, 20.0], egui::Button::new("Turntable").truncate())
                                .on_hover_text("Turn the view once round the model and save it as a video (MP4 with ffmpeg; PNG frames without) (ZBrush: Movie › Turntable)");
                            if r.shelf(ui, "cmd:turntable").clicked() {
                                a.turntable = true;
                            }
                        });
                    });
                    if let Some(i) = seg(ui, &["1×", "2×"], (ws.bpr.scale.clamp(1, 2) - 1) as usize, false) {
                        ws.bpr.scale = i as u32 + 1;
                    }
                    let mut v = ws.bpr.samples as f32;
                    if zslider(ui, "Samples", &mut v, 1.0..=4.0, false, false, 0) {
                        ws.bpr.samples = v.round() as u32;
                    }
                    zslider(ui, "Shadow", &mut ws.bpr.shadow, 0.0..=1.0, false, false, 2);
                    zslider(ui, "AO", &mut ws.bpr.ao_strength, 0.0..=1.0, false, false, 2);
                    let mut v = ws.bpr.ao_rays as f32;
                    if zslider(ui, "AO rays", &mut v, 0.0..=32.0, false, false, 0) {
                        ws.bpr.ao_rays = v.round() as u32;
                    }
                    ui.checkbox(&mut ws.bpr.transparent, "Transparent").on_hover_text("No background: the PNG keeps only the model");
                    let mut v = ws.turntable_frames as f32;
                    if zslider(ui, "Turntable frames", &mut v, 24.0..=720.0, true, false, 0) {
                        ws.turntable_frames = v.round() as u32;
                    }
                    match &ws.render_preview {
                        Some((key, what, [w, h], px)) => {
                            if ws.render_texture.as_ref().is_none_or(|t| t.0 != *key) {
                                let image = egui::ColorImage::from_rgba_unmultiplied([*w, *h], bytemuck::cast_slice(px));
                                ws.render_texture = Some((*key, ui.ctx().load_texture("render-preview", image, TextureOptions::LINEAR)));
                            }
                            let side = ui.available_width().min(260.0);
                            if let Some((_, tex)) = &ws.render_texture {
                                ui.add(egui::Image::new((tex.id(), vec2(side, side * *h as f32 / (*w).max(1) as f32))));
                            }
                            note(ui, what);
                        }
                        None => ws.render_texture = None,
                    }
                    note(ui, if ws.rendering { "Rendering… · Esc stops a turntable" } else { "Render: the view with shadows and occlusion · Turntable: 30 frames a second, Esc stops it" });
                });
                self.sec(
                    ui,
                    h,
                    id,
                    "back",
                    "Back",
                    None,
                    true,
                    true,
                    &mut |ws, ui| {
                        let d = &mut ws.layout.document;
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            egui::widgets::color_picker::color_edit_button_srgb(ui, &mut d.back)
                                .on_hover_text("Canvas background colour");
                            ui.label("Back");
                            ui.add_space(12.0);
                            egui::widgets::color_picker::color_edit_button_srgb(ui, &mut d.border)
                                .on_hover_text("Colour of the border around the document frame");
                            ui.label("Border");
                        });
                        zslider(ui, "Border width", &mut d.inset, FRAME_INSETS, false, false, 0);
                        zslider(ui, "Range", &mut d.range, 0.0..=1.0, false, false, 2);
                        zslider(ui, "Center", &mut d.center, 0.0..=1.0, false, false, 2);
                        zslider(ui, "Rate", &mut d.rate, 0.0..=1.0, false, false, 2);
                        if ui
                            .add_sized([ui.available_width(), 20.0], egui::Button::new("Reset"))
                            .on_hover_text("Klay's default background and border")
                            .clicked()
                        {
                            *d = DocumentLook::default();
                        }
                        note(ui, "Range: gradient strength · Center: where it crosses the Back colour · Rate: its softness. Kept with the workspace.");
                    },
                );
                self.sec(
                    ui,
                    h,
                    id,
                    "export",
                    "Export",
                    None,
                    true,
                    true,
                    &mut |ws, ui| {
                        ui.horizontal(|ui| {
                            let w = (ui.available_width() - 8.0) / 3.0;
                            a.export |= ui
                                .add_sized([w, 20.0], egui::Button::new("Export OBJ").truncate())
                                .on_hover_text("Every visible subtool at its shown level, one OBJ object each")
                                .clicked();
                            a.export_stl |= ui
                                .add_sized([w, 20.0], egui::Button::new("Export STL").truncate())
                                .on_hover_text("Every visible subtool at its shown level as one binary STL, sized and turned by 3D Print")
                                .clicked();
                            a.export_gltf |= ui
                                .add_sized([w, 20.0], egui::Button::new("Export glTF").truncate())
                                .on_hover_text("Every visible subtool at its shown level as one glTF binary (.glb) with its polypaint and the maps baked this session, in metres by the 3D Print scale")
                                .shelf(ui, "cmd:export-gltf")
                                .clicked();
                        });
                        ui.checkbox(&mut ws.gltf_per_group, "glTF: Polygroups")
                            .on_hover_text("A mesh primitive per polygroup (sub-meshes, material slots), else one per subtool");
                        if m.status.is_empty() {
                            note(
                                ui,
                                "Every visible subtool at its shown level, as one object each.",
                            );
                        } else {
                            note(ui, m.status);
                        }
                    },
                );
                self.sec(
                    ui,
                    h,
                    id,
                    "import",
                    "Import",
                    None,
                    false,
                    true,
                    &mut |ws, ui| {
                        if ui
                            .add_sized([ui.available_width(), 20.0], egui::Button::new("Import Models…"))
                            .on_hover_text("Import OBJ, STL, GLB, glTF, FBX or GoZ as editable SubTools")
                            .clicked()
                        {
                            a.import_mesh = true;
                        }
                        a.update_obj |= ui
                            .add_sized([ui.available_width(), 20.0], egui::Button::new("Update from OBJ…").truncate())
                            .on_hover_text("Update the active subtool from an OBJ in Klay coordinates and carry its sculpted detail")
                            .clicked();
                        ui.checkbox(&mut ws.import_fit, "Fit")
                            .on_hover_text("Center and scale each file as a whole so its parts stay aligned");
                        note(ui, "OBJ · STL · GLB · glTF · FBX · GoZ");
                    },
                );
                // Inca (GoZ style): send subtools to the Inca 3D studio and back.
                self.sec(ui, h, id, "inca", "Inca", None, true, true, &mut |ws, ui| {
                    ui.add_enabled_ui(!ws.inca_pending, |ui| {
                        ui.horizontal(|ui| {
                            let w = (ui.available_width() - 3.0) * 0.5;
                            a.send_inca |= ui
                                .add_sized([w, CONTROL_H], egui::Button::new("Send to Inca").truncate())
                                .on_hover_text("Send to Inca as new objects, placed where they are here; they stay linked for Update in Inca")
                                .clicked();
                            a.update_inca |= ui
                                .add_enabled(ws.inca_can_update, egui::Button::new("Update in Inca").truncate().min_size(vec2(w, CONTROL_H)))
                                .on_hover_text("Replace the linked Inca objects' meshes: the same polygons move their vertices and keep their UVs, materials and modifiers")
                                .on_disabled_hover_text("Get these subtools from Inca, or Send them to Inca, first")
                                .clicked();
                        });
                    });
                    if let Some(i) = seg(ui, &["Base level", "Shown level"], ws.inca_shown as usize, false) {
                        ws.inca_shown = i == 1;
                    }
                    ui.checkbox(&mut ws.inca_visible, "Visible subtools")
                        .on_hover_text("Off: the active subtool. On: every visible subtool. Base level: the lowest level, polygons as Inca made them. Shown level: the level shown, as quads.");
                    if ws.inca_pending {
                        note(ui, "Sending to Inca");
                    } else {
                        note(ui, &ws.inca_note);
                    }
                });
            }
            PaletteId::Edit => {
                self.sec(ui, h, id, "undo", "Undo", None, true, true, &mut |_, ui| {
                    ui.horizontal(|ui| {
                        let w = (ui.available_width() - 3.0) * 0.5;
                        a.undo |= ui
                            .add_enabled_ui(m.can_undo, |ui| ui.add_sized([w, CONTROL_H], egui::Button::new("Undo").truncate())).inner
                            .shelf(ui, "cmd:undo")
                            .clicked();
                        a.redo |= ui
                            .add_enabled_ui(m.can_redo, |ui| ui.add_sized([w, CONTROL_H], egui::Button::new("Redo").truncate())).inner
                            .shelf(ui, "cmd:redo")
                            .clicked();
                    });
                    kv(
                        ui,
                        "Snapshots",
                        &format!("{:.1} MB", m.history_bytes as f32 / 1e6),
                    );
                });
                self.sec(
                    ui,
                    h,
                    id,
                    "history",
                    "History",
                    None,
                    true,
                    true,
                    &mut |_, ui| {
                        // ZBrush: Edit › Undo History. Click a step to go back (or forward)
                        // to just after it; the first row is the subtool before any step.
                        let done = m.undo_names.len();
                        if done == 0 && m.redo_names.is_empty() {
                            note(ui, "No steps yet.");
                            return;
                        }
                        egui::ScrollArea::vertical().max_height(240.0).stick_to_bottom(true).scroll_source(egui::scroll_area::ScrollSource::ALL).show(ui, |ui| {
                            let rows = std::iter::once("Start".to_string())
                                .chain(m.undo_names.iter().cloned())
                                .chain(m.redo_names.iter().cloned());
                            for (k, name) in rows.enumerate() {
                                let here = k == done;
                                let future = k > done;
                                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::click());
                                let p = ui.painter();
                                if here {
                                    p.rect_filled(r, 2, ACC_DIM());
                                } else if resp.hovered() {
                                    p.rect_filled(r, 2, BG4());
                                }
                                let label = if k == 0 { name } else { format!("{k}. {name}") };
                                p.text(r.left_center() + vec2(6.0, 0.0), Align2::LEFT_CENTER, label, FontId::proportional(12.5), if future { FG3() } else { FG() });
                                if resp.on_hover_text(if future { "Redo to here" } else { "Undo to here" }).clicked() && !here {
                                    a.history_jump = Some(k as i64 - done as i64);
                                }
                            }
                        });
                    },
                );
            }
            PaletteId::Light => {
                self.sec(
                    ui,
                    h,
                    id,
                    "light",
                    "Light",
                    None,
                    true,
                    true,
                    &mut |ws, ui| {
                        light_placer(ui, &mut ws.light);
                        zslider(ui, "Intensity", &mut ws.light_intensity, 0.0..=2.0, false, false, 2);
                        zslider(ui, "Ambient", &mut ws.ambient, 0.0..=2.0, false, false, 2);
                        if ui.add_sized([ui.available_width(), 20.0], egui::Button::new("Reset")).clicked() {
                            ws.light = LIGHT_DEFAULT;
                            ws.light_intensity = 1.0;
                            ws.ambient = 1.0;
                        }
                        note(ui, "Drag on the sphere to place the light; it turns with the view · lights the clays, MatCaps carry their own light");
                    },
                );
            }
            PaletteId::Masking => {
                self.sec(
                    ui,
                    h,
                    id,
                    "mask",
                    "Mask",
                    None,
                    true,
                    true,
                    &mut |ws, ui| {
                        use crate::mask::MaskOp;
                        let ops = [
                            ("Invert", MaskOp::Invert, "Ctrl + I · Ctrl + click the background"),
                            ("Clear", MaskOp::Clear, "Ctrl + Shift + A · Ctrl + drag the background"),
                            ("Mask all", MaskOp::All, "Ctrl + A"),
                            ("Blur", MaskOp::Blur, "Ctrl + click the model"),
                            ("Sharpen", MaskOp::Sharpen, "Ctrl + Alt + click the model"),
                            ("Grow", MaskOp::Grow, "Spread the mask one ring of polygons"),
                            ("Shrink", MaskOp::Shrink, "Pull the mask back one ring of polygons"),
                        ];
                        let items: Vec<(&str, &str)> = ops.iter().map(|(l, _, h)| (*l, *h)).collect();
                        let ids = ["cmd:mask-invert", "cmd:mask-clear", "cmd:mask-all", "cmd:mask-blur", "cmd:mask-sharpen", "cmd:mask-grow", "cmd:mask-shrink"];
                        if let Some(i) = button_cells(ui, &items, 3, Some(&ids)) {
                            a.mask = Some(ops[i].1);
                        }
                        let full = |ui: &mut Ui, label: &str, hint: &str| {
                            ui.add_sized([ui.available_width(), 20.0], egui::Button::new(label)).on_hover_text(hint).clicked()
                        };
                        if full(ui, "Mask By Cavity", "Mask the recessed surface, more where it is deeper (grime, wear) · Intensity below 0 masks the raised surface instead") {
                            a.mask = Some(MaskOp::Cavity(crate::mask::Cavity {
                                intensity: ws.cavity_intensity.round() as i8,
                                depth: ws.cavity_depth.round() as u8,
                                blur: ws.cavity_blur.round() as u8,
                            }));
                        }
                        zslider(ui, "Intensity", &mut ws.cavity_intensity, -100.0..=100.0, false, false, 0);
                        zslider(ui, "Depth", &mut ws.cavity_depth, 1.0..=100.0, false, false, 0);
                        zslider(ui, "Blur", &mut ws.cavity_blur, 0.0..=100.0, false, false, 0);
                        note(ui, "Intensity: high masks shallow recesses too, negative masks ridges · Depth: 1 creases only, more finds wide grooves · Blur softens");
                        if full(ui, "Mask By Smoothness", "Mask the smooth surface and leave creases, edges and the rim of a form free, as the Transpose Smart mask does · Range: how many rings of polygons round a curvature change stay free · Falloff: how soft that edge is") {
                            a.mask = Some(MaskOp::Smoothness(crate::mask::Smoothness {
                                range: ws.smooth_range.round() as u8,
                                falloff: ws.smooth_falloff.round() as u8,
                            }));
                        }
                        zslider(ui, "Range", &mut ws.smooth_range, 1.0..=100.0, false, false, 0);
                        zslider(ui, "Falloff", &mut ws.smooth_falloff, 0.0..=100.0, false, false, 0);
                        if full(ui, "Mask Ambient Occlusion", &format!("Mask the surface other surface shuts in, more where more of the sky above it is covered ({} rays from every vertex) · Occlusion Intensity: the mask where every ray is blocked · AO ScanDist: how far a ray looks, as a percentage of the subtool's longest side · AO Aperture: the cone of rays about the normal, 180 the whole hemisphere", crate::mask::AO_RAYS)) {
                            a.mask = Some(MaskOp::Occlusion(crate::mask::Occlusion {
                                intensity: ws.ao_intensity.round() as u8,
                                scan_dist: ws.ao_scan_dist.round() as u8,
                                aperture: ws.ao_aperture.round() as u8,
                            }));
                        }
                        zslider(ui, "Occlusion Intensity", &mut ws.ao_intensity, 0.0..=100.0, false, false, 0);
                        zslider(ui, "AO ScanDist", &mut ws.ao_scan_dist, 1.0..=100.0, false, false, 0);
                        zslider(ui, "AO Aperture", &mut ws.ao_aperture, 1.0..=180.0, false, false, 0);
                        if full(ui, "Mask By Polygroups", "Mask the borders between polygroups · Invert to mask their insides") {
                            a.mask = Some(MaskOp::GroupBorders(ws.group_border_width.round() as u8));
                        }
                        zslider(ui, "Border width", &mut ws.group_border_width, 1.0..=12.0, false, false, 0);
                        ui.checkbox(&mut ws.show_mask, "View mask").on_hover_text("Ctrl + H");
                        note(ui, "Ctrl + drag paints · Ctrl + Alt + drag erases");
                    },
                );
                self.sec(
                    ui,
                    h,
                    id,
                    "masktype",
                    "Mask type",
                    None,
                    true,
                    true,
                    &mut |ws, ui| {
                        ws.mask_picker(ui,m);
                    },
                );
            }
            PaletteId::Material => {
                self.sec(
                    ui,
                    h,
                    id,
                    "mats",
                    "Materials",
                    None,
                    true,
                    true,
                    &mut |ws, ui| {
                        ws.material_swatches(ui);
                        note(ui, &material_name(ws.material));
                        ui.horizontal(|ui| {
                            let w = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;
                            let r = ui
                                .add_sized([w, 20.0], egui::Button::new("Load MatCap").truncate())
                                .on_hover_text("Add a picture of a lit sphere (PNG, JPEG, BMP) as a MatCap; it is kept for the next start and listed by its file name (ZBrush: Material › Load)");
                            if r.shelf(ui, "cmd:load-matcap").clicked() {
                                a.matcap_load = true;
                            }
                            let loaded = ws.material.checked_sub(MATERIALS.len());
                            ui.add_enabled_ui(loaded.is_some(), |ui| {
                                if ui
                                    .add_sized([w, 20.0], egui::Button::new("Remove MatCap").truncate())
                                    .on_hover_text("Take the selected loaded MatCap away (the built-in ones stay)")
                                    .clicked()
                                {
                                    a.matcap_remove = loaded;
                                }
                            });
                        });
                    },
                );
                self.sec(
                    ui,
                    h,
                    id,
                    "shade",
                    "Shading",
                    None,
                    true,
                    true,
                    &mut |ws, ui| {
                        ui.checkbox(&mut ws.wireframe, "Surface detail shading");
                        ui.checkbox(&mut ws.grid, "Floor grid");
                    },
                );
            }
            PaletteId::Mesh => {
                self.sec(
                    ui,
                    h,
                    id,
                    "subtool",
                    "SubTool",
                    None,
                    true,
                    true,
                    &mut |ws, ui| {
                        let active = m.subtools.iter().position(|r| r.active).unwrap_or(0);
                        let folders: std::collections::BTreeSet<_> = m.subtools.iter()
                            .map(|r| r.folder.as_str()).filter(|s| !s.is_empty()).collect();
                        let mut draw_row = |ui: &mut Ui, i: usize, row: &SubToolRow| {
                            let (pick, rename, eye) = subtool_row(ui, row);
                            if rename {
                                ws.rename_subtool = Some(RenameSubTool { id: row.id, name: row.name.clone(), focus: true });
                            } else if pick {
                                if ui.input(|i| i.modifiers.command || i.modifiers.ctrl) {
                                    a.transpose_select = Some(i);
                                } else {
                                    a.select_subtool = Some(i);
                                }
                            }
                            if eye {
                                a.toggle_subtool = Some(i);
                            }
                        };
                        for (i, row) in m.subtools.iter().enumerate().filter(|(_, r)| r.folder.is_empty()) {
                            draw_row(ui, i, row);
                        }
                        let mut selected_folder = None;
                        for folder in &folders {
                            egui::CollapsingHeader::new(*folder).id_salt(("subtool-folder", folder)).default_open(true)
                                .show(ui, |ui| {
                                    if ui.button("Transpose Set").clicked() {
                                        selected_folder = Some(folder.to_string());
                                    }
                                    for (i, row) in m.subtools.iter().enumerate().filter(|(_, r)| r.folder == *folder) {
                                        draw_row(ui, i, row);
                                    }
                                });
                        }
                        a.transpose_folder = selected_folder;
                        if let Some(row) = m.subtools.get(active) {
                            ui.horizontal_wrapped(|ui| {
                                egui::ComboBox::from_id_salt("assign-subtool-folder").width(103.0)
                                    .selected_text(if row.folder.is_empty() { "No folder" } else { &row.folder })
                                    .show_ui(ui, |ui| {
                                        for folder in std::iter::once("").chain(folders.iter().copied()) {
                                            if ui.selectable_label(folder == row.folder, if folder.is_empty() { "No folder" } else { folder }).clicked() {
                                                a.subtool_folder = Some((active, folder.to_string()));
                                            }
                                        }
                                    });
                                if ui.button("New Folder").clicked() {
                                    ws.folder_name.clear();
                                    ws.new_folder_open ^= true;
                                }
                            });
                            if ws.new_folder_open {
                                ui.horizontal_wrapped(|ui| {
                                    ui.add(egui::TextEdit::singleline(&mut ws.folder_name).desired_width(104.0).hint_text("Folder name"));
                                    if ui.add_enabled(!ws.folder_name.trim().is_empty(), egui::Button::new("Create")).clicked() {
                                        a.subtool_folder = Some((active, ws.folder_name.clone()));
                                        ws.new_folder_open = false;
                                    }
                                });
                            }
                            if m.subtools.iter().any(|r| r.transpose_selected) {
                                a.transpose_clear = ui.button("Clear Transpose Selection").clicked();
                            }
                        }
                        ui.add_space(2.0);
                        let count = m.subtools.len();
                        // Three fixed cells per row: a label wider than its cell is clipped
                        // instead of widening the tray.
                        let mut clicked = [false; 6];
                        let labels = [
                            ("Append", true, "Add the Initialize primitive next to the model and select it"),
                            ("Duplicate", true, "Copy the active subtool below it"),
                            ("Delete", count > 1, "Delete the active subtool · not undoable"),
                            ("Up", active > 0, "Move the active subtool up the list"),
                            ("Down", active + 1 < count, "Move the active subtool down the list"),
                            ("Solo", true, "Show only the active subtool"),
                        ];
                        for row in 0..2 {
                            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
                            let w = (r.width() - 6.0) / 3.0;
                            for col in 0..3 {
                                let k = row * 3 + col;
                                let (label, on, hint) = labels[k];
                                let cell = Rect::from_min_size(r.min + vec2(col as f32 * (w + 3.0), 0.0), vec2(w, 20.0));
                                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(cell));
                                child.spacing_mut().button_padding = vec2(2.0, 1.0);
                                if !on {
                                    child.disable();
                                }
                                let selected = k == 5 && ws.solo;
                                clicked[k] = child
                                    .put(
                                        cell,
                                        egui::Button::new(RichText::new(label).size(12.0))
                                            .truncate()
                                            .selected(selected),
                                    )
                                    .on_hover_text(hint)
                                    .shelf(&child, ["cmd:append", "cmd:duplicate", "cmd:delete-subtool", "cmd:subtool-up", "cmd:subtool-down", "toggle:solo"][k]).clicked();
                            }
                        }
                        a.append |= clicked[0];
                        a.duplicate |= clicked[1];
                        a.delete |= clicked[2];
                        if clicked[3] {
                            a.move_subtool = -1;
                        }
                        if clicked[4] {
                            a.move_subtool = 1;
                        }
                        if clicked[5] {
                            ws.solo = !ws.solo;
                        }
                        // Split, merge and extract (ZBrush: SubTool › Split, Merge, Extract).
                        let mut clicked = [false; 3];
                        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
                        let w = (r.width() - 6.0) / 3.0;
                        for (col, (label, on, hint)) in [
                            ("Merge Down", active + 1 < count, "Join the subtool below into this one · not undoable"),
                            ("Split Hidden", m.hidden > 0, "The hidden polygons become their own subtool · not undoable"),
                            ("Groups Split", m.groups > 1, "Each polygroup becomes its own subtool · not undoable"),
                        ]
                        .into_iter()
                        .enumerate()
                        {
                            let cell = Rect::from_min_size(r.min + vec2(col as f32 * (w + 3.0), 0.0), vec2(w, 20.0));
                            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(cell));
                            child.spacing_mut().button_padding = vec2(2.0, 1.0);
                            if !on {
                                child.disable();
                            }
                            clicked[col] = child.put(cell, egui::Button::new(RichText::new(label).size(12.0)).truncate()).on_hover_text(hint).shelf(&child, ["cmd:merge-down", "cmd:split-hidden", "cmd:groups-split"][col]).clicked();
                        }
                        a.merge_down |= clicked[0];
                        a.split_hidden |= clicked[1];
                        a.groups_split |= clicked[2];
                        ui.horizontal(|ui| {
                            let w = (ui.available_width() - 4.0) * 0.38;
                            if ui
                                .add_sized([w, 20.0], egui::Button::new("Extract"))
                                .on_hover_text("The masked surface becomes a new subtool, a shell Thick thick")
                                .clicked()
                            {
                                a.extract = true;
                            }
                            zslider(ui, "Thick %", &mut ws.extract_thick, 0.2..=20.0, true, false, 1);
                        });
                        // Single subtools to and from files (ZBrush: Tool › Export, Append),
                        // picked in the desktop's file dialog.
                        ui.add_space(2.0);
                        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 43.0), Sense::hover());
                        let w = (r.width() - 3.0) * 0.5;
                        for (k, (label, hint)) in [
                            ("Save", "Save the active subtool alone, with its levels, to a file you pick"),
                            ("Load", "Pick saved subtool or project files and add their subtools to the list"),
                            ("Export OBJ", "The active subtool at its shown level, as an OBJ file you pick"),
                            ("Export glTF", "The active subtool at its shown level, as a glTF binary (.glb) you pick, with its baked maps as the material"),
                        ]
                        .into_iter()
                        .enumerate()
                        {
                            let (col, row) = (k % 2, k / 2);
                            let cell = Rect::from_min_size(r.min + vec2(col as f32 * (w + 3.0), row as f32 * 23.0), vec2(w, 20.0));
                            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(cell));
                            child.spacing_mut().button_padding = vec2(2.0, 1.0);
                            if child
                                .put(cell, egui::Button::new(RichText::new(label).size(12.0)).truncate())
                                .on_hover_text(hint)
                                .clicked()
                            {
                                match k {
                                    0 => a.save_subtool = true,
                                    1 => a.load_subtools = true,
                                    2 => a.export_subtool = true,
                                    _ => a.export_subtool_gltf = true,
                                }
                            }
                        }
                        kv(
                            ui,
                            "Active in RAM",
                            &format!("{} MB", m.subtools.iter().find(|r| r.active).map_or(0, |r| r.bytes) / 1_000_000),
                        );
                        if m.subtools.len() > 1 {
                            kv(ui, "Parked in RAM", &format!("{} MB", m.parked_bytes / 1_000_000));
                            kv(ui, "Parked on GPU", &format!("{} MB", m.stand_in_bytes / 1_000_000));
                        }
                        note(ui, "Alt + click a subtool to select it");
                    },
                );
                self.sec(ui, h, id, "selectionsets", "Selection Sets", None, false, true, &mut |ws, ui| {
                    use crate::selection_set::Channel;
                    let sets = m.selection_sets;
                    ui.horizontal_wrapped(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut ws.selection_set_name).desired_width(105.0).hint_text("Set name"));
                        let name = ws.selection_set_name.trim();
                        let exists = sets.iter().any(|s| s.name == name);
                        if ui.add_enabled(!name.is_empty(), egui::Button::new(if exists { "Replace Set" } else { "Store Set" })).clicked() {
                            ws.selection_set_index = sets.iter().position(|s| s.name == name).unwrap_or(sets.len());
                            a.save_selection_set = Some(name.to_string());
                        }
                    });
                    let i = ws.selection_set_index.min(sets.len().saturating_sub(1));
                    if let Some(set) = sets.get(i) {
                        egui::ComboBox::from_id_salt("selection-set").width(105.0).selected_text(&set.name).show_ui(ui, |ui| {
                            for (k, set) in sets.iter().enumerate() {
                                if ui.selectable_label(k == i, &set.name).clicked() { ws.selection_set_index = k; }
                            }
                        });
                        ui.horizontal_wrapped(|ui| {
                            for (label, channel) in [("Mask", Channel::Mask), ("Groups", Channel::Groups), ("UVs", Channel::Uvs), ("Morph", Channel::Morph)] {
                                if ui.button(label).clicked() { a.restore_selection_set = Some((i, channel)); }
                            }
                            if ui.button("Delete Set").clicked() { a.delete_selection_set = Some(i); }
                        });
                    }
                });
                self.sec(ui, h, id, "tpose", "Transpose Master", None, false, true, &mut |_, ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
                    let w = (r.width() - 4.0) * 0.5;
                    for (k, (label, hint, cmd)) in [
                        ("TPoseMesh", "Merge the lowest levels of the visible subtools into one TPoseMesh to pose; the subtools hide meanwhile", "cmd:tpose-mesh"),
                        ("TPose → SubT", "Hand the TPoseMesh's pose back to every subtool, keeping their detail, and take it away · each subtool gets an undo step", "cmd:tpose-subt"),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        let cell = Rect::from_min_size(r.min + vec2(k as f32 * (w + 4.0), 0.0), vec2(w, 20.0));
                        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(cell));
                        child.spacing_mut().button_padding = vec2(2.0, 1.0);
                        if child.put(cell, egui::Button::new(RichText::new(label).size(12.0)).truncate()).on_hover_text(hint).shelf(&child, cmd).clicked() {
                            if k == 0 {
                                a.tpose_mesh = true;
                            } else {
                                a.tpose_subt = true;
                            }
                        }
                    }
                    note(ui, "Pose the TPoseMesh with Transpose, the Gizmo, masks and the Move brushes · do not change its polygons");
                });
                self.sec(ui, h, id, "project", "Project", None, false, true, &mut |ws, ui| {
                    let r = ui
                        .add_sized([ui.available_width(), 20.0], egui::Button::new("ProjectAll"))
                        .on_hover_text("Move this subtool onto the other visible subtools at its shown level, taking their paint · one undo step");
                    if r.shelf(ui, "cmd:project-all").clicked() {
                        a.project_all = true;
                    }
                    zslider(ui, "Dist %", &mut ws.project.dist, 0.1..=20.0, true, false, 1);
                    zslider(ui, "PA Blur", &mut ws.project.blur, 0.0..=10.0, false, false, 0);
                    ui.horizontal_wrapped(|ui| {
                        ui.checkbox(&mut ws.project.outer, "Outer").on_hover_text("Look outward along the normal");
                        ui.checkbox(&mut ws.project.inner, "Inner").on_hover_text("Look inward along the normal");
                        ui.checkbox(&mut ws.project.paint, "Paint").on_hover_text("Take the polypaint too");
                    });
                    note(ui, "Duplicate a sculpt, ZRemesh the copy, then Divide and ProjectAll at each level, with the sculpt visible");
                });
                self.sec(ui, h, id, "retopology", "Retopology", None, false, true, &mut |ws, ui| {
                    use crate::retopo::Action;
                    let target = m.subtools.iter().find(|row| Some(row.id) == ws.retopo_target);
                    ui.label("Reference");
                    egui::ComboBox::from_id_salt("retopo-reference")
                        .width((ui.available_width() - 10.0).max(96.0))
                        .truncate()
                        .selected_text(target.map_or("Choose SubTool", |row| row.name.as_str()))
                        .show_ui(ui, |ui| {
                            if ui.selectable_label(ws.retopo_target.is_none(), "None").clicked() {
                                a.retopo = Some(Action::Clear);
                            }
                            for row in m.subtools.iter().filter(|row| row.visible) {
                                if ui.selectable_label(Some(row.id) == ws.retopo_target, &row.name).clicked() {
                                    a.retopo = Some(Action::Reference(row.id));
                                }
                            }
                        });
                    ui.add_enabled(ws.retopo_ready && ws.retopo_attached, egui::Checkbox::new(&mut ws.retopo_snap, "Snap to Surface"))
                        .on_hover_text("Snap ZModeler Edge Extrude and Move to the reference while dragging");
                    zslider(ui, "Quad Size %", &mut ws.retopo_size, 0.5..=20.0, false, false, 1);
                    ui.add_enabled_ui(ws.retopo_ready, |ui| {
                        if ui.add_sized([ui.available_width(), CONTROL_H], egui::Button::new(
                            if ws.retopo_placing { "Cancel Placement" } else { "Place Retopo Quad" }
                        )).on_hover_text("Click the reference surface to add a single-quad SubTool").clicked() {
                            a.retopo = Some(Action::Place);
                        }
                    });
                    let can_snap = ws.retopo_ready && target.is_some_and(|row| !row.active) && m.levels.len() == 1;
                    ui.add_enabled_ui(can_snap, |ui| {
                        if ui.add_sized([ui.available_width(), CONTROL_H], egui::Button::new("Snap Active Mesh"))
                            .on_hover_text("Project the visible vertices of the active low-poly SubTool onto the reference")
                            .clicked()
                        {
                            a.retopo = Some(Action::Snap);
                        }
                    });
                    if ws.retopo_placing {
                        note(ui, "Click the reference to place a quad · Esc to cancel");
                    }
                });
                self.sec(ui, h, id, "boolean", "Boolean", None, false, true, &mut |ws, ui| {
                    ui.checkbox(&mut ws.live_boolean, "Live Boolean")
                        .on_hover_text("The viewport shows the result of every visible subtool, top to bottom");
                    let active = m.subtools.iter().find(|r| r.active).map_or(Default::default(), |r| r.boolean);
                    let ops = crate::boolean::BoolOp::ALL;
                    let names: Vec<&str> = ops.iter().map(|o| o.name()).collect();
                    let at = ops.iter().position(|o| *o == active).unwrap_or(0);
                    if let Some(i) = seg(ui, &names, at, false) {
                        a.boolean_op = Some(ops[i]);
                    }
                    zslider(ui, "Resolution", &mut ws.boolean_resolution, 64.0..=1024.0, false, false, 0);
                    if ui
                        .add_sized([ui.available_width(), 20.0], egui::Button::new("Make Boolean Mesh"))
                        .on_hover_text("Build the result as a new closed subtool; the visible ones are hidden")
                        .clicked()
                    {
                        a.make_boolean = true;
                    }
                    note(ui, "Add joins, Subtract carves, Intersect keeps the overlap · each subtool acts on the visible ones above it · Resolution: Remesh voxels across two units");
                });
                self.sec(
                    ui,
                    h,
                    id,
                    "deformation",
                    "Deformation",
                    None,
                    false,
                    true,
                    &mut |ws, ui| {
                        for kind in Deform::ALL {
                            let released = if kind == Deform::Size {
                                // ZBrush's x y z toggles: Size scales along the lit axes only.
                                ui.horizontal(|ui| {
                                    // Fixed cells: the row never asks for more than the tray has.
                                    ui.spacing_mut().item_spacing.x = 3.0;
                                    ui.spacing_mut().button_padding = vec2(2.0, 2.0);
                                    let cell = 24.0;
                                    let w = (ui.available_width() - 3.0 * (cell + 3.0)).max(40.0);
                                    let v = ui.allocate_ui(vec2(w, CONTROL_H), |ui| spring_slider(ui, kind, &mut ws.deform_drag)).inner;
                                    for (i, name) in ["X", "Y", "Z"].into_iter().enumerate() {
                                        let on = ws.size_axes[i];
                                        if ui
                                            .add_sized([cell, CONTROL_H], egui::Button::new(RichText::new(name).size(12.0)).selected(on).truncate())
                                            .on_hover_text(format!("Size scales along {name}"))
                                            .clicked()
                                        {
                                            ws.size_axes[i] = !on;
                                        }
                                    }
                                    v
                                })
                                .inner
                            } else {
                                spring_slider(ui, kind, &mut ws.deform_drag)
                            };
                            if let Some(v) = released {
                                a.deform = Some((kind, v));
                            }
                        }
                        ui.horizontal(|ui| {
                            let axis = if ws.symmetry || !(ws.symmetry_y || ws.symmetry_z) { "X" } else if ws.symmetry_y { "Y" } else { "Z" };
                            let from = if ws.resym_from_negative { format!("−{axis} → +{axis}") } else { format!("+{axis} → −{axis}") };
                            let w = (ui.available_width() - ui.spacing().item_spacing.x) * 0.5;
                            if ui
                                .add_sized([w, CONTROL_H], egui::Button::new("Smart ReSym").truncate())
                                .on_hover_text("Make the shown level symmetric across the symmetry axis: each vertex on one side goes to the mirror of the other side's surface; any topology, levels kept, masks hold · one undo step")
                                .shelf(ui, "cmd:smart-resym")
                                .clicked()
                            {
                                a.smart_resym = true;
                            }
                            if ui
                                .add_sized([w, CONTROL_H], egui::Button::new(RichText::new(from).size(12.0)).truncate())
                                .on_hover_text("Which side Smart ReSym keeps")
                                .clicked()
                            {
                                ws.resym_from_negative = !ws.resym_from_negative;
                            }
                        });
                        ui.label("Mirror Axis");
                        if let Some(axis) = seg(ui, &["X", "Y", "Z"], ws.mirror_axis, false) {
                            ws.mirror_axis = axis;
                        }
                        a.mirror_copy |= ui
                            .add_sized([ui.available_width(), CONTROL_H], egui::Button::new("Mirror Copy"))
                            .on_hover_text("Reflect across the world axis into a new SubTool below this one")
                            .shelf(ui, "cmd:mirror-copy").clicked();
                        if ui
                            .add_sized([ui.available_width(), CONTROL_H], egui::Button::new("Mirror And Weld"))
                            .on_hover_text("Keep the positive half of this SubTool, mirror it across its center, and weld the seam (no subdivision levels)")
                            .shelf(ui, "cmd:mirror-weld").clicked()
                        {
                            a.mirror_weld = true;
                        }
                        note(ui, "Drag and release · Offset and Size move every level; the others reshape the shown level (masks hold, one undo step) · Size's X Y Z pick its axes: one axis flattens or stretches · Twist and Taper about Y");
                    },
                );
                self.sec(
                    ui,
                    h,
                    id,
                    "morph",
                    "Morph Target",
                    None,
                    false,
                    true,
                    &mut |_, ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
                        let w = (r.width() - 6.0) / 3.0;
                        for (col, (label, on, hint, op)) in [
                            ("StoreMT", true, "Keep the shown level's shape as the Morph Target", crate::MorphOp::Store),
                            ("Switch", m.morph_level.is_some(), "Swap the shape and the Morph Target", crate::MorphOp::Switch),
                            ("DelMT", m.morph_level.is_some(), "Forget the Morph Target", crate::MorphOp::Delete),
                        ]
                        .into_iter()
                        .enumerate()
                        {
                            let cell = Rect::from_min_size(r.min + vec2(col as f32 * (w + 3.0), 0.0), vec2(w, 20.0));
                            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(cell));
                            child.spacing_mut().button_padding = vec2(2.0, 1.0);
                            if !on {
                                child.disable();
                            }
                            if child.put(cell, egui::Button::new(RichText::new(label).size(12.0)).truncate()).on_hover_text(hint).clicked() {
                                a.morph = Some(op);
                            }
                        }
                        match m.morph_level {
                            Some(l) => kv(ui, "Stored at level", &(l + 1).to_string()),
                            None => note(ui, "Store a target, sculpt, then brush back to it with the Morph brush or Switch."),
                        }
                    },
                );
                self.sec(
                    ui,
                    h,
                    id,
                    "layers",
                    "Layers",
                    None,
                    false,
                    true,
                    &mut |ws, ui| {
                        use crate::LayerOp;
                        ui.horizontal(|ui| {
                            let w = (ui.available_width() - 4.0) * 0.5;
                            if ui.add_sized([w, CONTROL_H], egui::Button::new("New").truncate()).on_hover_text("A new layer, recording").clicked() {
                                a.layer = Some(LayerOp::New);
                            }
                            if ui
                                .add_enabled_ui(!m.layers.is_empty(), |ui| ui.add_sized([w, CONTROL_H], egui::Button::new("Bake All").truncate())).inner
                                .on_hover_text("Keep every layer's effect in the sculpt and remove the layers")
                                .clicked()
                            {
                                a.layer = Some(LayerOp::BakeAll);
                            }
                        });
                        // Newest on top, as in ZBrush.
                        for (i, (name, visible, rec, _)) in m.layers.iter().enumerate().rev() {
                            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::click());
                            let p = ui.painter();
                            p.rect_filled(r, 2, if ws.layer_selected == i { ACC_DIM() } else if resp.hovered() { BG4() } else { BG2() });
                            let eye = Rect::from_min_size(r.min + vec2(4.0, 3.0), vec2(16.0, 16.0));
                            let recr = Rect::from_min_size(r.min + vec2(24.0, 3.0), vec2(30.0, 16.0));
                            p.circle(eye.center(), 4.5, if *visible { FG() } else { Color32::TRANSPARENT }, Stroke::new(1.2, FG2()));
                            p.rect_filled(recr, 2, if *rec { Color32::from_rgb(200, 50, 45) } else { BG3() });
                            p.text(recr.center(), Align2::CENTER_CENTER, "REC", FontId::proportional(10.5), if *rec { Color32::WHITE } else { FG3() });
                            p.text(r.left_center() + vec2(60.0, 0.0), Align2::LEFT_CENTER, name, FontId::proportional(12.5), FG());
                            if resp.clicked() {
                                let at = resp.interact_pointer_pos().unwrap_or(r.center());
                                if eye.expand(2.0).contains(at) {
                                    a.layer = Some(LayerOp::Eye(i));
                                } else if recr.expand(2.0).contains(at) {
                                    a.layer = Some(LayerOp::Rec(i));
                                } else {
                                    ws.layer_selected = i;
                                }
                            }
                        }
                        if let Some(&(_, _, _, intensity)) = m.layers.get(ws.layer_selected) {
                            let i = ws.layer_selected;
                            let mut value = ws.layer_drag.map_or(intensity, |d| d.0);
                            if zslider(ui, "Intensity", &mut value, -1.0..=2.0, false, false, 2) {
                                let start = ws.layer_drag.map_or(intensity, |d| d.1);
                                ws.layer_drag = Some((value, start));
                                a.layer = Some(LayerOp::Intensity(i, value));
                            } else if let Some((_, start)) = ws.layer_drag.filter(|_| !ui.input(|inp| inp.pointer.any_down())) {
                                ws.layer_drag = None;
                                a.layer = Some(LayerOp::IntensityDone(i, start));
                            }
                            ui.horizontal(|ui| {
                                let w = (ui.available_width() - 4.0) * 0.5;
                                if ui.add_sized([w, CONTROL_H], egui::Button::new("Delete").truncate()).on_hover_text("Remove the layer and its effect").clicked() {
                                    a.layer = Some(LayerOp::Delete(i));
                                }
                                if ui.add_sized([w, CONTROL_H], egui::Button::new("Bake").truncate()).on_hover_text("Keep its effect in the sculpt and remove the layer").clicked() {
                                    a.layer = Some(LayerOp::Bake(i));
                                }
                            });
                        }
                        note(ui, "REC records shape, polypaint and masking on the highest level");
                    },
                );
                self.sec(ui, h, id, "info", "Mesh", None, true, true, &mut |_, ui| {
                    kv(
                        ui,
                        "Object",
                        m.subtools.iter().find(|r| r.active).map_or("", |r| r.name.as_str()),
                    );
                    kv(ui, "Vertices", &crate::fmt_count(m.vertices));
                    kv(ui, "Triangles", &crate::fmt_count(m.triangles));
                    kv(ui, "Chunks", &crate::fmt_count(m.chunks));
                });
                self.sec(
                    ui,
                    h,
                    id,
                    "geometry",
                    "Geometry",
                    None,
                    true,
                    true,
                    &mut |ws, ui| {
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut ws.subdiv_smt, "Smt").on_hover_text("Smooth geometry when dividing");
                            ui.checkbox(&mut ws.subdiv_suv, "Suv").on_hover_text("Smooth UVs when dividing");
                        });
                        let top = m.levels.len().saturating_sub(1);
                        let fits = m.next_level_vertices <= *m.vertex_budget;
                        if ui
                            .add_enabled_ui(fits, |ui| full_button(ui, "Divide"))
                            .inner
                            .on_hover_text(format!(
                                "Ctrl + D · next level ≈ {} vertices",
                                crate::fmt_count(m.next_level_vertices)
                            ))
                            .on_disabled_hover_text(format!(
                                "Next level ({} vertices) is over the budget",
                                crate::fmt_count(m.next_level_vertices)
                            ))
                            .shelf(ui, "cmd:divide").clicked()
                        {
                            a.divide = true;
                        }
                        let mut level = m.level as f32;
                        ui.add_enabled_ui(top > 0, |ui| {
                            if zslider(ui, "SDiv", &mut level, 0.0..=top.max(1) as f32, false, false, 0) {
                                let l = level.round() as usize;
                                if l != m.level {
                                    a.level = Some(l);
                                }
                            }
                        });
                        kv(ui, "Level", &format!("{} of {}", m.level, top));
                        kv(
                            ui,
                            "Vertices at level",
                            &crate::fmt_count(m.levels.get(m.level).copied().unwrap_or(0)),
                        );
                        kv(ui, "Next level", &crate::fmt_count(m.next_level_vertices));
                        let mut budget = *m.vertex_budget as f32 / 1e6;
                        if zslider(ui, "Vertex budget (M)", &mut budget, 1.0..=120.0, true, false, 0) {
                            *m.vertex_budget = (budget.round() * 1e6) as usize;
                        }
                        if top > 0 {
                            kv(ui, "Levels in memory", &format!("{} MB", m.levels_bytes / 1_000_000));
                        }
                        ui.horizontal(|ui| {
                            let w = (ui.available_width() - 4.0) * 0.5;
                            ui.add_enabled_ui(m.level > 0, |ui| {
                                if ui
                                    .add_sized([w, CONTROL_H], egui::Button::new("Del Lower").truncate())
                                    .on_hover_text("Make this level the base, deleting the ones below · clears undo")
                                    .shelf(ui, "cmd:del-lower").clicked()
                                {
                                    a.del_lower = true;
                                }
                            });
                            ui.add_enabled_ui(m.level < top, |ui| {
                                if ui
                                    .add_sized([w, CONTROL_H], egui::Button::new("Del Higher").truncate())
                                    .on_hover_text("Delete the levels above this one · clears undo")
                                    .shelf(ui, "cmd:del-higher").clicked()
                                {
                                    a.del_higher = true;
                                }
                            });
                        });
                        note(ui, "D / Shift + D: higher / lower level");
                        ui.horizontal(|ui| {
                            let w = (ui.available_width() - 4.0) * 0.5;
                            if ui
                                .add_sized([w, CONTROL_H], egui::Button::new("Reconstruct Subdiv").truncate())
                                .on_hover_text("Add a lower level under the lowest one, found from how it was divided (a mesh divided here or elsewhere and imported)")
                                .shelf(ui, "cmd:reconstruct").clicked()
                            {
                                a.reconstruct = true;
                            }
                            let frozen = m.frozen_levels > 0;
                            ui.add_enabled_ui(frozen || top > 0, |ui| {
                                let (label, tip) = if frozen {
                                    ("Unfreeze", "Divide back and bring the frozen detail back: exactly if the topology is unchanged, else projected")
                                } else {
                                    ("Freeze SubDiv", "Keep the levels aside and go to the lowest one, to edit it freely (even its topology) and Unfreeze later")
                                };
                                if ui.add_sized([w, CONTROL_H], egui::Button::new(label).selected(frozen).truncate()).on_hover_text(tip).shelf(ui, "cmd:freeze").clicked() {
                                    a.freeze = true;
                                }
                            });
                        });
                        if m.frozen_levels > 0 {
                            note(ui, &format!("{} levels frozen · edit the lowest level freely, then Unfreeze", m.frozen_levels));
                        }
                        // ZBrush: Geometry › Modify Topology.
                        ui.add_enabled_ui(top == 0, |ui| {
                            ui.horizontal(|ui| {
                                let w = (ui.available_width() - 4.0) * 0.5;
                                if ui
                                    .add_enabled_ui(m.hidden > 0, |ui| ui.add_sized([w, CONTROL_H], egui::Button::new("Del Hidden").truncate())).inner
                                    .on_hover_text("Delete the hidden polygons")
                                    .shelf(ui, "cmd:del-hidden").clicked()
                                {
                                    a.del_hidden = true;
                                }
                                if ui
                                    .add_sized([w, CONTROL_H], egui::Button::new("Close Holes").truncate())
                                    .on_hover_text("Cap every open border, each cap a new polygroup")
                                    .shelf(ui, "cmd:close-holes").clicked()
                                {
                                    a.close_holes = true;
                                }
                            });
                            a.repair_mesh |= ui
                                .add_sized([ui.available_width(), CONTROL_H], egui::Button::new("Repair Mesh").truncate())
                                .on_hover_text("Make the subtool one closed, manifold surface: weld open seams, split edges of three or more polygons, turn flipped polygons and cap the holes")
                                .shelf(ui, "cmd:repair-mesh")
                                .clicked();
                        })
                        .response
                        .on_disabled_hover_text("Needs a subtool without subdivision levels");
                    },
                );
                self.sec(ui, h, id, "crease", "Crease", None, false, true, &mut |_, ui| {
                    let top = m.levels.len().saturating_sub(1);
                    let r = ui.add_enabled_ui(m.level == top, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 3.0;
                            let w = (ui.available_width() - 6.0) / 3.0;
                            use crate::crease::CreaseOp;
                            for (op, tip, can) in [
                                (CreaseOp::Groups, "Crease every polygroup border", m.groups > 1),
                                (CreaseOp::Visible, "Crease the border of the visible part (hide the rest first)", m.hidden > 0),
                                (CreaseOp::Uncrease, "Take the creases off the visible part", m.creases > 0),
                            ] {
                                let id = match op {
                                    CreaseOp::Groups => "cmd:crease-pg",
                                    CreaseOp::Visible => "cmd:crease",
                                    CreaseOp::Uncrease => "cmd:uncrease",
                                };
                                if ui
                                    .add_enabled_ui(can, |ui| ui.add_sized([w, CONTROL_H], egui::Button::new(RichText::new(op.name()).size(12.0)).truncate())).inner
                                    .on_hover_text(tip)
                                    .shelf(ui, id).clicked()
                                {
                                    a.crease = Some(op);
                                }
                            }
                        });
                    });
                    r.response.on_disabled_hover_text("Crease on the highest subdivision level");
                    kv(ui, "Creased edges", &crate::fmt_count(m.creases));
                    note(ui, "Divide keeps creased edges sharp · ZRemesher KeepCreases runs loops along them · PolyF (Shift + F) shows them");
                });
                self.sec(
                    ui,
                    h,
                    id,
                    "wedge",
                    "Remesh",
                    None,
                    true,
                    true,
                    &mut |_, ui| {
                        ui.horizontal(|ui| {
                            let w = (ui.available_width() - 4.0) * 0.5;
                            let can = m.wedge_refusal.is_none() || m.wedge_on;
                            ui.add_enabled_ui(can, |ui| {
                                let r = ui
                                    .add_sized([w, CONTROL_H], egui::Button::new("Remesh").selected(m.wedge_on).truncate())
                                    .on_hover_text("Remesh into an even, closed surface and keep Remesh on, so Ctrl + drag on the background remeshes again (ZBrush: DynaMesh)");
                                let r = match m.wedge_refusal {
                                    Some(why) => r.on_disabled_hover_text(why),
                                    None => r,
                                };
                                if r.clicked() {
                                    a.wedge_toggle = true;
                                }
                            });
                            ui.add_enabled_ui(m.wedge_on && m.wedge_refusal.is_none(), |ui| {
                                if ui
                                    .add_sized([w, CONTROL_H], egui::Button::new("Update").truncate())
                                    .on_hover_text("Remesh again now · Ctrl + drag on the background")
                                    .shelf(ui, "cmd:remesh").clicked()
                                {
                                    a.wedge_now = true;
                                }
                            });
                        });
                        let mut r = m.wedge.resolution as f32;
                        if zslider(ui, "Resolution", &mut r, 8.0..=crate::wedge::MAX_RESOLUTION as f32, true, false, 0) {
                            m.wedge.resolution = r.round() as u32;
                        }
                        let mut b = m.wedge.blur as f32;
                        ui.add_enabled_ui(m.wedge.project, |ui| {
                            if zslider(ui, "Blur", &mut b, 0.0..=20.0, false, false, 0) {
                                m.wedge.blur = b.round() as u32;
                            }
                        });
                        ui.checkbox(&mut m.wedge.project, "Project")
                            .on_hover_text("Put the new surface on the old one: keeps detail down to the voxel size");
                        kv(ui, "About", &format!("{} vertices", crate::fmt_count(m.wedge_estimate)));
                        if let Some(why) = m.wedge_refusal {
                            note(ui, why);
                        } else {
                            note(ui, "Overlapping parts merge. While Remesh is on, Ctrl + drag on the background remeshes again.");
                        }
                    },
                );
                self.sec(ui, h, id, "zremesher", "ZRemesher", None, false, true, &mut |ws, ui| {
                    let can = m.wedge_refusal.is_none() || m.wedge_on;
                    ui.add_enabled_ui(can, |ui| {
                        let r = ui
                            .add_sized([ui.available_width(), 20.0], egui::Button::new("ZRemesher"))
                            .on_hover_text("Rebuild the subtool as clean quads whose edge loops follow its form · one undo step\nAlt + click: a different layout of the loops (ZBrush: its other algorithm)");
                        let r = match m.wedge_refusal {
                            Some(why) => r.on_disabled_hover_text(why),
                            None => r,
                        };
                        if r.shelf(ui, "cmd:zremesh").clicked() {
                            a.zremesh = true;
                            a.zremesh_alt = ui.input(|i| i.modifiers.alt);
                        }
                    });
                    zslider(ui, "Target Polygons Count", &mut ws.zremesh.target_k, 0.1..=100.0, true, false, 1);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 3.0;
                        let w = (ui.available_width() - 6.0) / 3.0;
                        // ZBrush: half, the same or double the subtool's polygons now.
                        let now = m.triangles as f32 / 2000.0;
                        for (label, k) in [("Half", 0.5), ("Same", 1.0), ("Double", 2.0)] {
                            if ui.add_sized([w, CONTROL_H], egui::Button::new(RichText::new(label).size(12.0)).truncate()).on_hover_text(format!("Target {label}: of the quads the subtool has now")).clicked() {
                                ws.zremesh.target_k = (now * k).clamp(0.1, 100.0);
                            }
                        }
                    });
                    zslider(ui, "AdaptiveSize", &mut ws.zremesh.adaptive, 0.0..=100.0, false, false, 0);
                    // Edge loops follow the way the surface bends: round limbs, along ridges, round hollows.
                    zslider(ui, "Follow Shape", &mut ws.zremesh.follow_shape, 0.0..=100.0, false, false, 0);
                    ui.horizontal_wrapped(|ui| {
                        ui.checkbox(&mut ws.zremesh.keep_groups, "KeepGroups")
                            .on_hover_text("Edge loops run along polygroup borders");
                        ui.checkbox(&mut ws.zremesh.keep_creases, "KeepCreases")
                            .on_hover_text("Edge loops run exactly along creased edges, which stay creased");
                        ui.checkbox(&mut ws.zremesh.detect_edges, "Detect Edges")
                            .on_hover_text(format!("Edge loops run exactly along sharp edges (turning more than {:.0}°)", crate::zremesh::EDGE_ANGLE));
                        ui.checkbox(&mut ws.zremesh.freeze_border, "FreezeBorder")
                            .on_hover_text("Open borders keep every vertex where it is, so the result welds back to what it was cut from");
                        ui.checkbox(&mut ws.zremesh.layout, "Plan Layout")
                            .on_hover_text("Experimental: plan the whole quad layout first (long loops, few poles). Closed ZRemesherGuide loops become edge loops with their inside as a cap. Slower; falls back to the usual remesh when it cannot plan");
                    });
                    zslider(ui, "Curves Strength", &mut ws.zremesh.curves_strength, 0.0..=100.0, false, false, 0);
                    ui.checkbox(&mut ws.zremesh.use_polypaint, "Use Polypaint")
                        .on_hover_text("Paint red where you want more quads, blue where you want fewer");
                    ui.add_enabled_ui(ws.zremesh.use_polypaint, |ui| {
                        zslider(ui, "ColorDensity", &mut ws.zremesh.color_density, 1.0..=4.0, false, false, 1);
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Symmetry");
                        egui::ComboBox::from_id_salt("zremesher-symmetry")
                            .width(116.0)
                            .selected_text(ws.zremesh_symmetry.label())
                            .show_ui(ui, |ui| {
                                for mode in RemeshSymmetry::ALL {
                                    ui.selectable_value(&mut ws.zremesh_symmetry, mode, mode.label());
                                }
                            }).response.on_hover_text("Mirror the positive half across the active SubTool center. Brush symmetry follows the first enabled mirror axis in X, Y, Z order.");
                    });
                    let label = match ws.guide_count {
                        0 => "No guides · draw them with ZRemesherGuide (B Z G)".to_string(),
                        1 => "1 guide · Alt + click to delete".to_string(),
                        n => format!("{n} guides · Alt + click to delete"),
                    };
                    note(ui, &label);
                    if ws.guide_count > 0
                        && ui
                            .add_sized([ui.available_width(), CONTROL_H], egui::Button::new(RichText::new("Delete guides").size(12.0)))
                            .on_hover_text("Clear every guide on this SubTool · Ctrl + Z restores them")
                            .clicked()
                    {
                        a.delete_guides = true;
                    }
                    note(ui, "Target in thousands of quads · all quads, loops following the form · needs a subtool without subdivision levels");
                });
                self.sec(ui, h, id, "decimation", "Decimation", None, false, true, &mut |ws, ui| {
                    let r = ui
                        .add_sized([ui.available_width(), 20.0], egui::Button::new("Decimate"))
                        .on_hover_text("Far fewer triangles with the shape kept, for export and printing · runs in the background · one undo step");
                    if r.shelf(ui, "cmd:decimate").clicked() {
                        a.decimate = true;
                    }
                    zslider(ui, "% kept", &mut ws.decimation.keep_percent, 0.5..=100.0, true, false, 1);
                    let after = (m.triangles as f32 * ws.decimation.keep_percent / 100.0).round() as usize;
                    kv(ui, "Triangles after", &crate::fmt_count(after));
                    ui.horizontal_wrapped(|ui| {
                        ui.checkbox(&mut ws.decimation.keep_borders, "Keep Borders").on_hover_text("Open borders stay where they are");
                        ui.checkbox(&mut ws.decimation.keep_groups, "Keep Groups").on_hover_text("Polygroup borders stay where they are");
                        ui.checkbox(&mut ws.decimation.keep_paint, "Keep Polypaint").on_hover_text("Colours are carried over");
                    });
                    note(ui, "Decimates the shown level; subdivision levels are replaced by the result (undo brings them back)");
                });
                self.sec(ui, h, id, "uvmap", "UV Map", None, false, true, &mut |ws, ui| {
                    let r = ui
                        .add_sized([ui.available_width(), 20.0], egui::Button::new("Unwrap"))
                        .on_hover_text("Lay the lowest level out flat in UV space, in islands with little stretch (ZBrush: UV Master) · one undo step");
                    if r.shelf(ui, "cmd:uv-unwrap").clicked() {
                        a.uv_unwrap = true;
                    }
                    ui.checkbox(&mut ws.uv.groups, "Polygroups").on_hover_text("Islands follow the polygroups");
                    ui.add_enabled_ui(!ws.uv.groups, |ui| {
                        zslider(ui, "Max angle", &mut ws.uv.max_angle, 20.0..=90.0, false, false, 0);
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.toggle_value(&mut ws.uv_seam_mode, "Mark Seams").on_hover_text("Click an edge of the lowest level to mark or unmark it");
                        ui.checkbox(&mut ws.uv_checker, "Checker");
                    });
                    // The layout, uploaded again only when the UVs change.
                    match &ws.uv_layout {
                        Some((key, size, px)) => {
                            if ws.uv_texture.as_ref().is_none_or(|t| t.0 != *key) {
                                let image = egui::ColorImage::from_rgba_unmultiplied([*size, *size], bytemuck::cast_slice(px));
                                ws.uv_texture = Some((*key, ui.ctx().load_texture("uv-layout", image, TextureOptions::LINEAR)));
                            }
                            let side = ui.available_width().min(260.0);
                            if let Some((_, tex)) = &ws.uv_texture {
                                let r = ui.add(egui::Image::new((tex.id(), vec2(side, side))).sense(Sense::click()));
                                if r.clicked() && let Some(p) = r.interact_pointer_pos() {
                                    a.uv_pick = Some(glam::Vec2::new((p.x - r.rect.left()) / side, (r.rect.bottom() - p.y) / side));
                                }
                            }
                        }
                        None => ws.uv_texture = None,
                    }
                    match &ws.uv_info {
                        Some((tris, stats)) => {
                            use crate::uv::Edit;
                            ui.horizontal_wrapped(|ui| {
                                if ui.button("Pack Islands").clicked() { a.uv_edit = Some(Edit::Pack); }
                                ui.add_enabled_ui(ws.uv_island_selected, |ui| {
                                    for (label, edit) in [
                                        ("←", Edit::Move(glam::Vec2::new(-0.02, 0.0))),
                                        ("→", Edit::Move(glam::Vec2::new(0.02, 0.0))),
                                        ("↑", Edit::Move(glam::Vec2::new(0.0, 0.02))),
                                        ("↓", Edit::Move(glam::Vec2::new(0.0, -0.02))),
                                        ("Rotate", Edit::Rotate), ("−", Edit::Scale(0.9)), ("+", Edit::Scale(1.1)),
                                    ] {
                                        if ui.button(label).clicked() { a.uv_edit = Some(edit); }
                                    }
                                });
                            });
                            kv(ui, "Mapped triangles", &crate::fmt_count(*tris));
                            if let Some(s) = stats {
                                kv(ui, "Islands", &s.charts.to_string());
                                kv(ui, "Distortion", &format!("{:.1} %", s.distortion * 100.0));
                                kv(ui, "Coverage", &format!("{:.0} %", s.coverage * 100.0));
                            }
                            if ui
                                .add_sized([ui.available_width(), CONTROL_H], egui::Button::new(RichText::new("Delete UVs").size(12.0)))
                                .on_hover_text("Remove this subtool's UVs · one undo step")
                                .clicked()
                            {
                                a.uv_delete = true;
                            }
                            note(ui, "UVs live on the lowest level and go out with Export OBJ while it is shown");
                        }
                        None => note(ui, "No UVs yet · Unwrap lays out the lowest level"),
                    }
                });
                self.sec(ui, h, id, "zsphere", "ZSphere", None, false, true, &mut |ws, ui| {
                    let r = ui
                        .add_sized([ui.available_width(), 20.0], egui::Button::new("New ZSphere"))
                        .on_hover_text("A new subtool with one ZSphere to build an armature from (ZBrush: the ZSphere tool)");
                    if r.shelf(ui, "cmd:new-zsphere").clicked() {
                        a.new_zsphere = true;
                    }
                    if ws.zsphere_round.is_some() {
                        let r = ui
                            .add_sized([ui.available_width(), 20.0], egui::Button::new("Make Adaptive Skin"))
                            .on_hover_text("One closed mesh around the ZSpheres, as a new subtool to sculpt");
                        if r.shelf(ui, "cmd:adaptive-skin").clicked() {
                            a.adaptive_skin = true;
                        }
                        ui.checkbox(&mut ws.zsphere_preview, "Preview skin (A)");
                        if let Some(round) = ws.zsphere_round.as_mut() {
                            zslider(ui, "Roundness", round, 0.0..=1.0, false, false, 2);
                        }
                        zslider(ui, "Skin detail", &mut ws.zsphere_detail, 2.0..=12.0, false, false, 1);
                        note(ui, "Draw: drag on a sphere adds one · Move, Scale: drag a sphere · Alt + click deletes · Shift + click turns a sphere into a cube and back · Roundness: the sphere last touched, 1 round, 0 square; links blend between their ends");
                    } else {
                        note(ui, "The active subtool is not a ZSphere");
                    }
                });
                self.sec(ui, h, id, "dynamicsubdiv", "Dynamic Subdiv", None, false, true, &mut |ws, ui| {
                    let levels = m.levels.len() > 1;
                    ui.add_enabled_ui(!levels, |ui| {
                        let on = ws.dynamic_subdiv.is_some();
                        let r = ui
                            .add_sized([ui.available_width(), 20.0], egui::Button::new("Dynamic").selected(on))
                            .on_hover_text("Show the model smoothly divided while you keep editing the low polygon model (D on, Shift + D off) · PolyF shows the model itself");
                        if r.shelf(ui, "cmd:dynamic-subdiv").clicked() {
                            ws.dynamic_subdiv = if on { None } else { Some(crate::dynamic::Settings::default()) };
                        }
                    });
                    if let Some(d) = ws.dynamic_subdiv.as_mut() {
                        let mut v = d.smooth as f32;
                        if zslider(ui, "SmoothSubdiv", &mut v, 0.0..=4.0, false, false, 0) {
                            d.smooth = v.round() as u8;
                        }
                        let mut v = d.qgrid as f32;
                        if zslider(ui, "QGrid", &mut v, 0.0..=3.0, false, false, 0) {
                            d.qgrid = v.round() as u8;
                        }
                        let mut v = d.flat as f32;
                        if zslider(ui, "Flat Subdiv", &mut v, 0.0..=3.0, false, false, 0) {
                            d.flat = v.round() as u8;
                        }
                        let mut v = d.thickness * 100.0;
                        if zslider(ui, "Thickness %", &mut v, 0.0..=20.0, false, false, 1) {
                            d.thickness = v / 100.0;
                        }
                        let after = (m.triangles as u64) << (2 * d.steps().min(15));
                        kv(ui, "Triangles shown", &crate::fmt_count(after.min(crate::dynamic::MAX_TRIANGLES as u64) as usize));
                        if ui
                            .add_sized([ui.available_width(), CONTROL_H], egui::Button::new(RichText::new("Apply").size(12.0)))
                            .on_hover_text("Make the preview the model: real subdivision levels with SmoothSubdiv alone, otherwise new topology · undo brings the model back")
                            .clicked()
                        {
                            a.dynamic_apply = true;
                        }
                    }
                    if levels {
                        note(ui, "Needs a model without subdivision levels");
                    } else {
                        note(ui, "QGrid keeps polygroup borders, creases and sharp edges crisp; SmoothSubdiv then bevels them · Thickness gives an open surface a shell");
                    }
                });
                self.sec(ui, h, id, "panelloops", "Panel Loops", None, false, true, &mut |ws, ui| {
                    let r = ui
                        .add_sized([ui.available_width(), 20.0], egui::Button::new("Panel Loops"))
                        .on_hover_text("Make every visible polygroup a panel of its own: a slab with a rounded rim, grooves between panels (ZBrush: Geometry › EdgeLoop › Panel Loops) · one undo step");
                    if r.shelf(ui, "cmd:panel-loops").clicked() {
                        a.panel_loops = true;
                    }
                    let mut v = ws.panel.thickness * 100.0;
                    if zslider(ui, "Thickness %", &mut v, 0.1..=10.0, true, false, 1) {
                        ws.panel.thickness = v / 100.0;
                    }
                    let mut v = ws.panel.loops as f32;
                    if zslider(ui, "Loops", &mut v, 1.0..=8.0, false, false, 0) {
                        ws.panel.loops = v.round() as u32;
                    }
                    zslider(ui, "Bevel", &mut ws.panel.bevel, 0.0..=1.0, false, false, 2);
                    zslider(ui, "Elevation", &mut ws.panel.elevation, -100.0..=100.0, false, false, 0);
                    note(ui, "Elevation 100 grows the panels outward, −100 inward, 0 centres them · needs polygroups or open borders · no subdivision levels");
                });
                self.sec(ui, h, id, "dynamics", "Dynamics", None, false, true, &mut |ws, ui| {
                    let label = if ws.simulating { "Stop" } else { "Run Simulation" };
                    let r = ui
                        .add_sized([ui.available_width(), 20.0], egui::Button::new(label))
                        .on_hover_text("Simulate the shown level as cloth: it drapes under gravity over the other visible subtools and the floor; masked parts stay pinned (ZBrush: Dynamics) · one undo step · Esc stops");
                    if r.shelf(ui, "cmd:simulate").clicked() {
                        a.simulate = true;
                    }
                    let d = &mut ws.dynamics;
                    let mut v = d.steps as f32;
                    if zslider(ui, "Steps", &mut v, 10.0..=1000.0, true, false, 0) {
                        d.steps = v.round() as u32;
                    }
                    zslider(ui, "Gravity", &mut d.gravity, 0.0..=3.0, false, false, 2);
                    zslider(ui, "Inflate", &mut d.inflate, -1.0..=1.0, false, false, 2);
                    zslider(ui, "Stiffness", &mut d.stiffness, 0.05..=1.0, false, false, 2);
                    zslider(ui, "Bend", &mut d.bend, 0.0..=1.0, false, false, 2);
                    zslider(ui, "Friction", &mut d.friction, 0.0..=1.0, false, false, 2);
                    let mut v = d.thickness * 100.0;
                    if zslider(ui, "Thickness %", &mut v, 0.0..=5.0, false, false, 2) {
                        d.thickness = v / 100.0;
                    }
                    ui.checkbox(&mut d.floor, "Floor").on_hover_text("Collide with the floor grid (or below the lowest visible subtool)");
                    note(ui, "Mask what should stay pinned · the other visible subtools are colliders · Inflate with no gravity puffs a model up");
                });
                self.sec(ui, h, id, "fibermesh", "FiberMesh", None, false, true, &mut |ws, ui| {
                    ui.horizontal(|ui| {
                        let w = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;
                        if ui
                            .add_sized([w, 20.0], egui::Button::new("Preview").selected(ws.fiber_preview).truncate())
                            .on_hover_text("Show the fibres on the model as the settings change (mask where they should grow)")
                            .clicked()
                        {
                            ws.fiber_preview = !ws.fiber_preview;
                        }
                        let r = ui
                            .add_sized([w, 20.0], egui::Button::new("Accept").truncate())
                            .on_hover_text("Make the fibres a subtool of their own, to groom with brushes (ZBrush: FiberMesh › Accept)");
                        if r.shelf(ui, "cmd:fibermesh").clicked() {
                            a.fiber_accept = true;
                        }
                    });
                    let f = &mut ws.fiber;
                    let mut v = f.count as f32;
                    if zslider(ui, "Fibers", &mut v, 10.0..=crate::fiber::MAX_FIBERS as f32, true, false, 0) {
                        f.count = v.round() as u32;
                    }
                    let mut v = f.length * 100.0;
                    if zslider(ui, "Length %", &mut v, 1.0..=60.0, true, false, 1) {
                        f.length = v / 100.0;
                    }
                    zslider(ui, "Length variation", &mut f.length_variation, 0.0..=1.0, false, false, 2);
                    let mut v = f.segments as f32;
                    if zslider(ui, "Segments", &mut v, 1.0..=16.0, false, false, 0) {
                        f.segments = v.round() as u32;
                    }
                    zslider(ui, "Gravity", &mut f.gravity, -1.0..=1.0, false, false, 2);
                    zslider(ui, "Curl", &mut f.curl, -2.0..=2.0, false, false, 2);
                    zslider(ui, "Spread", &mut f.spread, 0.0..=1.0, false, false, 2);
                    zslider(ui, "Base width", &mut f.base_width, 0.0..=0.3, false, false, 3);
                    zslider(ui, "Tip width", &mut f.tip_width, 0.0..=0.3, false, false, 3);
                    let mut v = f.sides as f32;
                    if zslider(ui, "Sides", &mut v, 1.0..=8.0, false, false, 0) {
                        let n = v.round() as u32;
                        f.sides = if n == 2 { 3 } else { n };
                    }
                    note(ui, "Grows on the masked part (all of it with no mask) · Sides 1: flat ribbons · widths are shares of the length");
                });
                self.sec(ui, h, id, "texturemaps", "Texture Maps", None, false, true, &mut |ws, ui| {
                    use crate::bake::{Kind, Space};
                    let ready = ws.uv_info.is_some() && !ws.baking;
                    ui.add_enabled_ui(ready && m.levels.len() > 1, |ui| {
                        let r = ui
                            .add_sized([ui.available_width(), 20.0], egui::Button::new("Normal Map"))
                            .on_hover_text("Bake the highest level's detail into a normal map over the lowest level's UVs, and save it as PNG (ZBrush: Tool › Normal Map)");
                        if r.shelf(ui, "cmd:bake-normal").clicked() {
                            a.bake = Some(Kind::Normal);
                        }
                        let r = ui
                            .add_sized([ui.available_width(), 20.0], egui::Button::new("Displacement Map"))
                            .on_hover_text("Bake how far the highest level stands out from the smoothly divided lowest level, and save it as EXR or PNG (ZBrush: Tool › Displacement Map)");
                        if r.shelf(ui, "cmd:bake-displacement").clicked() {
                            a.bake = Some(Kind::Displacement);
                        }
                        if ui.add_sized([ui.available_width(), CONTROL_H], egui::Button::new("Vector Displacement").truncate())
                            .on_hover_text("Save signed RGB offsets as a 32-bit EXR in object or tangent space").clicked()
                        {
                            a.bake = Some(Kind::VectorDisplacement);
                        }
                    });
                    ui.add_enabled_ui(ready, |ui| {
                        let r = ui
                            .add_sized([ui.available_width(), 20.0], egui::Button::new("Color Map"))
                            .on_hover_text("Bake the polypaint into a colour texture over the lowest level's UVs, white where nothing is painted, and save it as PNG (ZBrush: Texture Map › New From Polypaint)");
                        if r.shelf(ui, "cmd:bake-color").clicked() {
                            a.bake = Some(Kind::Color);
                        }
                    });
                    const SIZES: [usize; 4] = [1024, 2048, 4096, 8192];
                    let at = SIZES.iter().position(|&x| x == ws.bake.size).unwrap_or(1);
                    if let Some(i) = seg(ui, &["1K", "2K", "4K", "8K"], at, false) {
                        ws.bake.size = SIZES[i];
                    }
                    let mut ss = ws.bake.samples as f32;
                    if zslider(ui, "Samples", &mut ss, 1.0..=4.0, false, false, 0) {
                        ws.bake.samples = ss.round() as u32;
                    }
                    let mut pad = ws.bake.padding as f32;
                    if zslider(ui, "Padding", &mut pad, 0.0..=32.0, false, false, 0) {
                        ws.bake.padding = pad.round() as usize;
                    }
                    ui.horizontal_wrapped(|ui| {
                        let mut object = ws.bake.space == Space::Object;
                        if ui.checkbox(&mut object, "Object Space").on_hover_text("Normals as object-space directions instead of relative to the surface (tangent space)").changed() {
                            ws.bake.space = if object { Space::Object } else { Space::Tangent };
                        }
                        ui.add_enabled_ui(ws.bake.space == Space::Tangent, |ui| {
                            ui.checkbox(&mut ws.bake.flip_g, "Flip G").on_hover_text("Green points down, for DirectX and Unreal; off for Blender, Unity and Godot");
                        });
                        ui.checkbox(&mut ws.bake.exr, "Float EXR").on_hover_text("Displacement as 32-bit float OpenEXR in model units (midlevel 0); off: 16-bit PNG with mid grey for none");
                    });
                    match &ws.bake_preview {
                        Some((key, what, size, px)) => {
                            if ws.bake_texture.as_ref().is_none_or(|t| t.0 != *key) {
                                let image = egui::ColorImage::from_rgba_unmultiplied([*size, *size], bytemuck::cast_slice(px));
                                ws.bake_texture = Some((*key, ui.ctx().load_texture("bake-preview", image, TextureOptions::LINEAR)));
                            }
                            let side = ui.available_width().min(260.0);
                            if let Some((_, tex)) = &ws.bake_texture {
                                ui.add(egui::Image::new((tex.id(), vec2(side, side))));
                            }
                            note(ui, what);
                        }
                        None => ws.bake_texture = None,
                    }
                    if ws.baking {
                        note(ui, "Baking…");
                    } else if ws.uv_info.is_none() {
                        note(ui, "Needs UVs · Unwrap in UV Map first");
                    } else if m.levels.len() < 2 {
                        note(ui, "Normal and Displacement need subdivision levels · Divide and sculpt the detail first · Color Map bakes this level");
                    } else {
                        note(ui, "From the highest level onto the lowest level's UVs · runs in the background");
                    }
                });
                self.sec(ui, h, id, "multimap", "Multi Map Exporter", None, false, true, &mut |ws, ui| {
                    ui.horizontal_wrapped(|ui| {
                        for (label, enabled) in ["Normal", "Displacement", "Vector", "Color"].into_iter().zip(&mut ws.batch_kinds) {
                            ui.checkbox(enabled, label);
                        }
                    });
                    if ws.baking_batch {
                        a.cancel_batch_maps = ui.button("Cancel after current map").clicked();
                    } else {
                        a.batch_maps = ui.add_enabled(!ws.baking && ws.batch_kinds.contains(&true), egui::Button::new("Export Visible Maps…"))
                            .on_hover_text("Bake selected maps for every visible SubTool with UVs, using Texture Maps settings").clicked();
                    }
                });
                self.sec(
                    ui,
                    h,
                    id,
                    "visibility",
                    "Visibility",
                    None,
                    true,
                    true,
                    &mut |_, ui| {
                        kv(
                            ui,
                            "Hidden",
                            &format!("{} of {} triangles", crate::fmt_count(m.hidden), crate::fmt_count(m.triangles)),
                        );
                        ui.add_enabled_ui(m.hidden > 0, |ui| {
                            ui.horizontal(|ui| {
                                let w = (ui.available_width() - 4.0) * 0.5;
                                if ui
                                    .add_sized([w, CONTROL_H], egui::Button::new("Show all").truncate())
                                    .on_hover_text("Ctrl + Shift + click on the background")
                                    .shelf(ui, "cmd:show-all").clicked()
                                {
                                    a.show_all = true;
                                }
                                if ui
                                    .add_sized([w, CONTROL_H], egui::Button::new("Invert").truncate())
                                    .on_hover_text("Swap hidden and visible · Ctrl + Shift + drag on the background")
                                    .shelf(ui, "cmd:invert-visibility").clicked()
                                {
                                    a.invert_visibility = true;
                                }
                            });
                            ui.horizontal(|ui| {
                                let w = (ui.available_width() - 4.0) * 0.5;
                                if ui
                                    .add_sized([w, CONTROL_H], egui::Button::new("Grow").truncate())
                                    .on_hover_text("Show one more ring of polygons around the visible ones")
                                    .clicked()
                                {
                                    a.grow_visibility = Some(true);
                                }
                                if ui
                                    .add_sized([w, CONTROL_H], egui::Button::new("Shrink").truncate())
                                    .on_hover_text("Hide the outer ring of the visible polygons")
                                    .clicked()
                                {
                                    a.grow_visibility = Some(false);
                                }
                            });
                        });
                        note(ui, "Ctrl + Shift + drag: keep the rectangle (Alt: hide it) · click a group to isolate it (Alt: hide it)");
                    },
                );
                self.sec(
                    ui,
                    h,
                    id,
                    "polygroups",
                    "Polygroups",
                    None,
                    true,
                    true,
                    &mut |ws, ui| {
                        kv(ui, "Polygroups", &crate::fmt_count(m.groups));
                        ui.horizontal(|ui| {
                            let width = ui.available_width() - ui.spacing().item_spacing.x;
                            let group_width = width * 0.6;
                            if ui
                                .add_sized(
                                    [group_width, 22.0],
                                    egui::Button::new("Group Visible").truncate(),
                                )
                                .on_hover_text("One new polygroup of the visible polygons · Ctrl + W")
                                .shelf(ui, "cmd:group-visible").clicked()
                            {
                                a.group_visible = true;
                            }
                            ui.add_enabled_ui(m.polyframe_supported, |ui| {
                                if ui
                                    .add_sized(
                                        [width - group_width, 22.0],
                                        egui::Button::new("PolyF").selected(ws.polyframe).truncate(),
                                    )
                                    .on_hover_text("Polygroup colours · Shift + F")
                                    .on_disabled_hover_text("Needs a GPU with primitive-index support")
                                    .clicked()
                                {
                                    ws.polyframe = !ws.polyframe;
                                }
                            });
                        });
                        if ui
                            .add_sized([ui.available_width(), 20.0], egui::Button::new("Auto Groups"))
                            .on_hover_text("One polygroup per connected piece of the visible polygons")
                            .clicked()
                        {
                            a.auto_groups = true;
                        }
                        if ui
                            .add_sized([ui.available_width(), 20.0], egui::Button::new("Group By Normals"))
                            .on_hover_text("New polygroups where the surface turns by more than Max Angle")
                            .clicked()
                        {
                            a.group_by_normals = Some(ws.normals_angle.round() as u8);
                        }
                        zslider(ui, "Max Angle", &mut ws.normals_angle, 1.0..=90.0, false, false, 0);
                    },
                );
                self.sec(
                    ui,
                    h,
                    id,
                    "initialize",
                    "Initialize",
                    None,
                    true,
                    true,
                    &mut |_, ui| {
                        use crate::primitive::Primitive;
                        // Three fixed cells per row, like the SubTool buttons.
                        for row in Primitive::ALL.chunks(3) {
                            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
                            let w = (r.width() - 6.0) / 3.0;
                            for (col, &kind) in row.iter().enumerate() {
                                let cell = Rect::from_min_size(r.min + vec2(col as f32 * (w + 3.0), 0.0), vec2(w, 20.0));
                                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(cell));
                                child.spacing_mut().button_padding = vec2(2.0, 1.0);
                                let hint = format!(
                                    "{} vertices at {} segments",
                                    crate::fmt_count(kind.vertex_count(m.primitive.segments[kind.index()])),
                                    m.primitive.segments[kind.index()]
                                );
                                if child
                                    .put(
                                        cell,
                                        egui::Button::new(RichText::new(kind.name()).size(11.0))
                                            .truncate()
                                            .selected(m.primitive.kind == kind),
                                    )
                                    .on_hover_text(hint)
                                    .clicked()
                                {
                                    m.primitive.kind = kind;
                                }
                            }
                        }
                        let kind = m.primitive.kind;
                        let (lo, hi) = kind.segment_range();
                        let mut s = m.primitive.current() as f32;
                        if zslider(ui, "Segments", &mut s, lo as f32..=hi as f32, true, false, 0) {
                            m.primitive.set_current(s.round() as u32);
                        }
                        ui.horizontal(|ui| {
                            let w = (ui.available_width() - 4.0) * 0.5;
                            for (label, segments, hint) in [
                                ("Low", kind.default_segments(), "About 4 000 vertices, ZBrush's starting resolution"),
                                (
                                    "Dense",
                                    kind.dense_segments(),
                                    "About a million vertices (Sphere3D: the 960k sphere, --segments 400)",
                                ),
                            ] {
                                let on = m.primitive.current() == segments;
                                if ui
                                    .add_sized([w, CONTROL_H], egui::Button::new(label).selected(on).truncate())
                                    .on_hover_text(hint)
                                    .clicked()
                                {
                                    m.primitive.set_current(segments);
                                }
                            }
                        });
                        kv(ui, "Vertices", &crate::fmt_count(m.primitive.vertex_count()));
                        if !kind.closed() {
                            note(ui, "Open surface: its border stays put when divided; seen from the front only.");
                        }
                        if ui
                            .add_sized([ui.available_width(), 20.0], egui::Button::new("Rebuild"))
                            .on_hover_text("Replace the active subtool with this primitive, in place · clears its levels and undo history")
                            .clicked()
                        {
                            a.rebuild = true;
                        }
                        note(ui, "New (Document) and Append (SubTool) also start from this primitive.");
                    },
                );
                self.sec(
                    ui,
                    h,
                    id,
                    "chunks",
                    "Chunks",
                    None,
                    false,
                    true,
                    &mut |_, ui| {
                        kv(ui, "Chunks", &crate::fmt_count(m.chunks));
                        kv(ui, "Target size", "4 096 v");
                    },
                );
            }
            PaletteId::Performance => {
                self.sec(
                    ui,
                    h,
                    id,
                    "frame",
                    "Frame",
                    None,
                    true,
                    true,
                    &mut |_, ui| {
                        kv(
                            ui,
                            "Frame",
                            &format!("{:.1} ms · {:.0} fps", m.frame_ms, m.fps),
                        );
                        kv(ui, "Stroke", &format!("{:.2} ms", m.stroke_ms));
                        kv(
                            ui,
                            "Upload / submit",
                            &format!("{:.2} / {:.2} ms", m.upload_ms, m.render_ms),
                        );
                    },
                );
                self.sec(ui, h, id, "drawing", "Drawing", None, true, true, &mut |ws, ui| {
                    ui.add_enabled_ui(m.points_supported, |ui| {
                        ui.checkbox(&mut ws.layout.dense_points, "Points for dense meshes")
                            .on_hover_text("Where the model has more vertices than pixels, draw them as points instead of triangles: much faster, looks the same");
                    });
                    match m.drawn {
                        Some(c) => {
                            kv(ui, "Chunks", &format!("{} of {}", crate::fmt_count((c.chunks + c.point_chunks) as usize), crate::fmt_count(c.chunk_total as usize)));
                            kv(ui, "Triangles", &format!("{} of {}", crate::fmt_count(c.triangles as usize), crate::fmt_count(c.triangle_total as usize)));
                            kv(ui, "Points", &crate::fmt_count(c.points as usize));
                        }
                        None => kv(ui, "Chunks", "all drawn (not culled)"),
                    }
                    note(ui, "Off screen and back-facing chunks are skipped on the GPU");
                });
                self.sec(ui, h, id, "gpu", "GPU", None, true, true, &mut |_, ui| {
                    kv(ui, "Device", m.adapter);
                    kv(ui, "Chunks", &crate::fmt_count(m.chunks));
                    kv(ui, "Levels on GPU", &format!("{} MB", m.gpu_level_bytes / 1_000_000));
                });
            }
            PaletteId::Preferences => {
                self.sec(
                    ui,
                    h,
                    id,
                    "ui",
                    "Interface",
                    None,
                    true,
                    true,
                    &mut |ws, ui| {
                        zslider(
                            ui,
                            "Tray width",
                            &mut ws.layout.tray_width,
                            200.0..=420.0,
                            false,
                            false,
                            0,
                        );
                        // Steps instead of a slider: the slider would move under the pen as
                        // the interface grows.
                        ui.label(RichText::new("UI scale").font(font(13.0, Weight::Medium)).color(FG2()));
                        let names: Vec<String> = UI_SCALES.iter().map(|s| format!("{:.0}%", s * 100.0)).collect();
                        let at = UI_SCALES.iter().position(|s| (s - ws.layout.ui_scale).abs() < 0.01).unwrap_or(usize::MAX);
                        for (row, range) in [(0, 0..4), (1, 4..UI_SCALES.len())] {
                            let labels: Vec<&str> = names[range.clone()].iter().map(String::as_str).collect();
                            let local = if range.contains(&at) { at - range.start } else { usize::MAX };
                            if let Some(i) = ui.push_id(("ui-scale", row), |ui| seg(ui, &labels, local, false)).inner {
                                ws.layout.ui_scale = UI_SCALES[range.start + i];
                            }
                        }
                        note(ui, "Ctrl + plus / minus also zooms the interface");
                        if ui
                            .add_sized([ui.available_width(), CONTROL_H], egui::Button::new("Fullscreen · F11"))
                            .clicked()
                        {
                            a.fullscreen = true;
                        }
                        // ZBrush: Preferences › Config › Enable Customize.
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            let w = (ui.available_width() - 4.0) * 0.5;
                            if ui
                                .add_sized([w, CONTROL_H], egui::Button::new(if ws.customize { "Done" } else { "Customize" }).selected(ws.customize).truncate())
                                .on_hover_text("Drag any shelf item to another place or shelf, or onto the canvas to take it off")
                                .clicked()
                            {
                                ws.customize = !ws.customize;
                            }
                            if ui.add_sized([w, CONTROL_H], egui::Button::new("Reset shelves").truncate()).clicked() {
                                ws.layout.shelves = ShelfSide::ALL.map(shelves::default_items);
                            }
                        });
                        if ws.customize {
                            ws.shelf_catalog(ui);
                        }
                        note(ui, "Palettes dock anywhere: drag the ring left of a palette's name to a tray, or click it for the tray menu");
                    },
                );
                let current_name = self.layout.theme.clone();
                self.sec(ui, h, id, "theme", "Theme", Some(&current_name), true, true, &mut |ws, ui| {
                    ws.theme_section(ui);
                });
                self.sec(ui, h, id, "config", "Config", None, true, true, &mut |ws, ui| {
                    ws.config_section(ui, a);
                });
                self.sec(ui, h, id, "updates", "Updates", None, true, true, &mut |ws, ui| {
                    ws.updates_section(ui);
                });
                self.sec(
                    ui,
                    h,
                    id,
                    "quicksave",
                    "QuickSave",
                    None,
                    true,
                    true,
                    &mut |ws, ui| {
                        ui.checkbox(&mut ws.quicksave, "QuickSave")
                            .on_hover_text("Save every subtool now and then to a rotating set of five files");
                        ui.add_enabled_ui(ws.quicksave, |ui| {
                            zslider(ui, "Every (min)", &mut ws.quicksave_minutes, 1.0..=60.0, false, false, 0);
                        });
                        if ui.add_sized([ui.available_width(), 20.0], egui::Button::new("QuickSave now")).clicked() {
                            a.quicksave = true;
                        }
                        note(ui, "When something changed and you pause for a few seconds · ~/.local/share/klay/quicksave, QuickSave_1–5.klay · open one with Document › Open");
                    },
                );
                self.sec(
                    ui,
                    h,
                    id,
                    "keys",
                    "Shortcuts",
                    None,
                    true,
                    true,
                    &mut |_, ui| {
                        for (key, what) in [
                            ("Drag model", "sculpt · Alt: alternate · Shift: smooth"),
                            ("Drag canvas or border", "rotate · Shift: snap to axis"),
                            ("Alt + drag canvas", "move"),
                            ("Alt + click, release Alt", "zoom"),
                            ("Shift + click, release Shift", "roll"),
                            ("RMB / MMB", "rotate · Alt: move · Ctrl: zoom"),
                            ("Scroll", "zoom to cursor · Ctrl: radius"),
                            ("Space (hold)", "quick menu · also: right-click tap"),
                            ("Alt + click subtool", "select subtool"),
                            ("Ctrl + drag model", "mask · Alt: unmask"),
                            ("Ctrl + click model", "blur mask · Alt: sharpen"),
                            ("Ctrl + click / drag bg", "invert / clear mask"),
                            ("Ctrl + I / A / Shift+A", "invert / mask all / clear"),
                            ("Ctrl + H", "view mask"),
                            ("Ctrl + Shift + drag", "the Ctrl + Shift tool: Select Rect, or the last Select / Clip / Trim / Slice / Knife brush picked · Alt: the other side"),
                            ("B, two letters", "pick a brush by its code (B D S: Dam Standard)"),
                            ("F11", "fullscreen"),
                            ("Ctrl + plus / minus", "interface size"),
                            ("Ctrl + Shift + click group", "isolate the polygroup · Alt: hide it"),
                            ("Ctrl + Shift + click bg", "show all"),
                            ("Ctrl + Shift + drag bg", "invert visibility (a rectangle around nothing)"),
                            ("Ctrl + W", "group masked, else visible: a new polygroup"),
                            ("Shift + F", "polygroup colours (PolyF)"),
                            ("Ctrl + drag bg, Remesh on", "remesh again"),
                            ("Ctrl + S / Ctrl + O", "save / open project"),
                            ("S / U", "draw size / Z intensity popup"),
                            ("I / O", "RGB intensity / focal shift"),
                            ("[ ]", "brush radius"),
                            ("1 – 5", "brushes"),
                            ("Q W E R", "draw / move / scale / rotate"),
                            ("Y", "Gizmo 3D / action line"),
                            ("W E R + drag model", "action line · Shift: 45°"),
                            ("Drag circle", "middle: move, Scale squashes · end: scale / rotate"),
                            ("Drag ring / line", "move the action line"),
                            ("X", "symmetry"),
                            ("L", "LazyMouse"),
                            ("Ctrl + D", "divide (add a subdivision level)"),
                            ("D / Shift + D", "higher / lower subdivision level"),
                            ("F / Home", "frame mesh / reset view"),
                            ("P / Shift + P", "perspective / floor grid"),
                            ("Tab", "hide interface"),
                        ] {
                            kv(ui, key, what);
                        }
                    },
                );
            }
            PaletteId::Stroke => {
                self.sec(
                    ui,
                    h,
                    id,
                    "curve",
                    "Curve",
                    None,
                    true,
                    true,
                    &mut |ws, ui| {
                        let kind = m.brush.kind;
                        let modes = Self::stroke_modes(kind);
                        if modes.len() > 1 {
                            let at = modes.iter().position(|x| *x == ws.stroke_mode(kind)).unwrap_or(0);
                            if let Some(i) = seg(ui, &modes, at, false) {
                                ws.set_stroke_mode(kind, modes[i]);
                            }
                        } else {
                            note(ui, &format!("{} strokes {} only", kind.name(), modes[0]));
                        }
                        match ws.stroke_mode(kind) {
                            "DragRect" => note(ui, "Press where the stamp goes, drag to size and turn it"),
                            "DragDot" => note(ui, "Press and drag to slide one stamp; it sets on release"),
                            _ => {}
                        }
                        zslider(ui, "Curve smooth", &mut ws.curve_smooth, 0.0..=2.0, false, false, 2);
                        zslider(ui, "Curve step", &mut ws.curve_step, 0.16..=1.0, false, false, 2);
                        if kind.is_insert() {
                            zslider(ui, "Tube taper", &mut ws.tube_taper, 0.0..=1.0, false, false, 2);
                            let mut sides = ws.tube_sides as f32;
                            zslider(ui, "Tube sides", &mut sides, Tube::MIN_SIDES as f32..=Tube::MAX_SIDES as f32, false, false, 0);
                            ws.tube_sides = sides.round() as u32;
                            note(ui, "Release adds the tube · drag the curve to bend it · Draw Size, taper and sides update it · Esc lets it go");
                        } else {
                            note(ui, "Release applies along the curve · drag the curve to bend it · Esc lets it go");
                        }
                    },
                );
                self.sec(
                    ui,
                    h,
                    id,
                    "mods",
                    "Modifiers",
                    None,
                    true,
                    true,
                    &mut |ws, ui| {
                        zslider(ui, "Spacing", &mut ws.spacing, 0.03..=1.0, false, false, 2);
                        // Alpha rotation sits above the alphas (Alpha palette and shelf popup).
                        ui.checkbox(&mut ws.lazy_mouse, "LazyMouse")
                            .on_hover_text("The brush trails the cursor on a string, for steady lines · L");
                        ui.add_enabled_ui(ws.lazy_mouse, |ui| {
                            zslider(ui, "LazyRadius", &mut ws.lazy_radius, 5.0..=300.0, true, false, 0);
                        });
                        note(ui, "Spacing: dabs per Draw Size along the stroke (ZBrush: LazyStep) · LazyRadius in pixels · pen pressure: Brush › Tablet pressure");
                    },
                );
            }
            PaletteId::Symmetry => {
                self.sec(
                    ui,
                    h,
                    id,
                    "axes",
                    "Axes",
                    None,
                    true,
                    true,
                    &mut |ws, ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 16.0;
                            ui.checkbox(&mut ws.symmetry, "X").on_hover_text("Mirror across X · X");
                            ui.checkbox(&mut ws.symmetry_y, "Y").on_hover_text("Mirror across Y");
                            ui.checkbox(&mut ws.symmetry_z, "Z").on_hover_text("Mirror across Z");
                        });
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut ws.radial, "Radial").on_hover_text("Copies turned evenly about an axis");
                            ui.add_enabled_ui(ws.radial, |ui| {
                                let axes = crate::symmetry::Axis::ALL;
                                let names: Vec<&str> = axes.iter().map(|a| a.name()).collect();
                                let at = axes.iter().position(|a| *a == ws.radial_axis).unwrap_or(1);
                                if let Some(i) = seg(ui, &names, at, false) {
                                    ws.radial_axis = axes[i];
                                }
                            });
                        });
                        ui.add_enabled_ui(ws.radial, |ui| {
                            zslider(ui, "RadialCount", &mut ws.radial_count, 2.0..=64.0, false, false, 0);
                        });
                        let sym = ws.sym();
                        kv(ui, "Copies", &sym.images().len().to_string());
                        note(ui, "Brushes, masks and curves follow every copy · Clip Line mirrors across X only");
                    },
                );
            }
            PaletteId::Transform => {
                self.sec(
                    ui,
                    h,
                    id,
                    "xf",
                    "Transform",
                    None,
                    true,
                    true,
                    &mut |ws, ui| {
                        let modes = [Mode::Draw, Mode::Move, Mode::Scale, Mode::Rotate];
                        let at = modes.iter().position(|m| *m == ws.mode).unwrap_or(0);
                        if let Some(i) = seg(ui, &["Draw", "Move", "Scale", "Rotate"], at, false) {
                            ws.mode = modes[i];
                        }
                        ui.checkbox(&mut ws.gizmo, "Gizmo 3D")
                            .on_hover_text("Toggle the Gizmo and Transpose action line · Y. Shift locks free Gizmo movement or snaps the action line to an axis.");
                        if ws.gizmo {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 3.0;
                                let w = (ui.available_width() - 3.0) / 2.0;
                                if ui.add_sized([w, 20.0], egui::Button::new("Unmasked Center")).on_hover_text("Put the gizmo at the centre of what is unmasked and shown").clicked() {
                                    a.gizmo_center = true;
                                }
                                if ui.add_sized([w, 20.0], egui::Button::new("Reset")).on_hover_text("Gizmo back to the subtool centre, turned to the world axes").clicked() {
                                    a.gizmo_reset = true;
                                }
                            });
                        }
                        note(ui, if ws.gizmo {
                            "Arrows move along X / Y / Z, boxes squash or stretch along them, rings turn about them, the outer ring turns in the view, the circle moves freely, the square scales · Alt + click the model: gizmo there, on the surface · Alt + drag a handle: move or turn the gizmo alone"
                        } else {
                            "Drag on the model to draw the action line · Y for Gizmo 3D"
                        });
                    },
                );
            }
            PaletteId::View => {
                self.sec(
                    ui,
                    h,
                    id,
                    "cam",
                    "Camera",
                    None,
                    true,
                    true,
                    &mut |ws, ui| {
                        ui.checkbox(&mut ws.perspective, "Perspective");
                        ui.add_enabled_ui(ws.perspective, |ui| {
                            zslider(ui, "Angle of view", &mut ws.fov, 10.0..=120.0, false, false, 0);
                        });
                        if ui
                            .add_sized(
                                [ui.available_width(), 20.0],
                                egui::Button::new("Frame mesh"),
                            )
                            .clicked()
                        {
                            a.frame = true;
                        }
                    },
                );
                self.sec(
                    ui,
                    h,
                    id,
                    "disp",
                    "Display",
                    None,
                    true,
                    true,
                    &mut |ws, ui| {
                        ui.checkbox(&mut ws.grid, "Floor grid");
                        ui.checkbox(&mut ws.wireframe, "Surface detail shading");
                    },
                );
                self.sec(
                    ui,
                    h,
                    id,
                    "views",
                    "Views",
                    None,
                    true,
                    true,
                    &mut |_, ui| {
                        ui.horizontal(|ui| {
                            let w = (ui.available_width() - 9.0) * 0.25;
                            for (label, view) in [
                                ("Front", (0.0, 0.0)),
                                ("Side", (std::f32::consts::FRAC_PI_2, 0.0)),
                                ("Top", (0.0, 1.55)),
                                ("Iso", (0.6, 0.35)),
                            ] {
                                if ui
                                    .add_sized([w, CONTROL_H], egui::Button::new(label).truncate())
                                    .clicked()
                                {
                                    a.view = Some(view);
                                }
                            }
                        });
                    },
                );
            }
            PaletteId::Workspace => {
                self.sec(
                    ui,
                    h,
                    id,
                    "layout",
                    "Layout",
                    None,
                    true,
                    true,
                    &mut |ws, ui| {
                        ui.horizontal(|ui| {
                            let w = (ui.available_width() - 6.0) / 3.0;
                            if ui
                                .add_sized([w, CONTROL_H], egui::Button::new("Reset").truncate())
                                .clicked()
                            {
                                // The document colours are not layout: they stay.
                                let document = ws.layout.document;
                                ws.layout = DockLayout::default();
                                ws.layout.document = document;
                                ws.flash(ui.ctx(), "Layout reset".to_string());
                            }
                            if ui
                                .add_sized([w, CONTROL_H], egui::Button::new("Collapse all").truncate())
                                .clicked()
                            {
                                for p in &mut ws.layout.palettes {
                                    p.open = false;
                                }
                            }
                            if ui
                                .add_sized([w, CONTROL_H], egui::Button::new("Expand all").truncate())
                                .clicked()
                            {
                                for p in &mut ws.layout.palettes {
                                    p.open = true;
                                }
                                ws.layout.sections.clear();
                            }
                        });
                        if ui
                            .add_sized(
                                [ui.available_width(), 20.0],
                                egui::Button::new("Hide interface (Tab)"),
                            )
                            .clicked()
                        {
                            ws.set_focus(true);
                        }
                    },
                );
                self.sec(
                    ui,
                    h,
                    id,
                    "trays",
                    "Trays",
                    None,
                    true,
                    true,
                    &mut |ws, ui| {
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut ws.layout.left_tray, "Left tray");
                            ui.checkbox(&mut ws.layout.right_tray, "Right tray");
                        });
                    },
                );
                self.sec(
                    ui,
                    h,
                    id,
                    "docked",
                    "Palettes",
                    None,
                    true,
                    true,
                    &mut |ws, ui| {
                        for pid in PaletteId::ALL {
                            let place = ws.layout.palette(pid).place;
                            let (r, resp) = ui.allocate_exact_size(
                                vec2(ui.available_width(), 22.0),
                                Sense::click(),
                            );
                            let p = ui.painter();
                            if resp.hovered() {
                                p.rect_filled(r, 2, BG2());
                            }
                            p.hline(r.x_range(), r.bottom() - 0.5, (1.0, LINE2()));
                            p.circle_stroke(
                                r.left_center() + vec2(8.0, 0.0),
                                4.0,
                                Stroke::new(1.1, FG3()),
                            );
                            p.text(
                                r.left_center() + vec2(20.0, 0.0),
                                Align2::LEFT_CENTER,
                                pid.name(),
                                FontId::proportional(13.0),
                                FG(),
                            );
                            tag_colored(
                                p,
                                r.right_center() - vec2(2.0, 0.0),
                                place.name(),
                                place != Place::Menu,
                            );
                            ws.dock_menu(&resp, pid);
                        }
                        note(ui, "Click a palette to choose its tray.");
                    },
                );
            }
        }
    }

    /// Preferences › Theme: pick a theme, or make one. Editing a built-in theme's colours
    /// makes a copy of it first, so the presets never change.
    fn theme_section(&mut self, ui: &mut Ui) {
        let mut all = ThemeSpec::presets();
        all.extend(self.layout.custom_themes.iter().cloned());
        let gap = 6.0;
        let width = ((ui.available_width() - gap) / 2.0).floor();
        for (row, pair) in all.chunks(2).enumerate() {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for (k, t) in pair.iter().enumerate() {
                    let on = t.name == self.layout.theme;
                    if ui.push_id(("theme", row, k), |ui| theme_tile(ui, t, on, width)).inner.clicked() {
                        self.layout.theme = t.name.clone();
                    }
                }
            });
        }
        let current = self.layout.current_theme();
        let custom = self.layout.custom_themes.iter().position(|t| t.name == current.name);
        let mut edited = current.clone();
        for (label, which) in [("Panels", 0), ("Text", 1), ("Accent", 2)] {
            ui.horizontal(|ui| {
                ui.set_height(CONTROL_H);
                ui.label(RichText::new(label).font(font(13.0, Weight::Regular)).color(FG2()));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let rgb = match which {
                        0 => &mut edited.panel,
                        1 => &mut edited.text,
                        _ => &mut edited.accent,
                    };
                    egui::widgets::color_picker::color_edit_button_srgb(ui, rgb)
                        .on_hover_text(format!("{label} colour of {}", current.name));
                    let [r, g, b] = *rgb;
                    ui.label(RichText::new(format!("#{r:02X}{g:02X}{b:02X}")).font(font(12.5, Weight::Medium)).color(FG2()));
                });
            });
        }
        if edited != current {
            match custom {
                Some(i) => self.layout.custom_themes[i] = edited,
                None => {
                    // A built-in theme stays as it is: the edit goes to a copy.
                    edited.name = self.unused_theme_name(&format!("{} copy", current.name));
                    self.layout.theme = edited.name.clone();
                    self.layout.custom_themes.push(edited);
                }
            }
        }
        if let Some(i) = custom {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Name").font(font(13.0, Weight::Regular)).color(FG2()));
                let mut name = self.layout.custom_themes[i].name.clone();
                let resp = ui.add(egui::TextEdit::singleline(&mut name).desired_width(f32::INFINITY));
                let taken = name.trim().is_empty()
                    || ThemeSpec::presets().iter().any(|t| t.name == name.trim())
                    || self.layout.custom_themes.iter().enumerate().any(|(k, t)| k != i && t.name == name.trim());
                if resp.changed() && !taken {
                    let name = name.trim().to_string();
                    self.layout.custom_themes[i].name = name.clone();
                    self.layout.theme = name;
                }
            });
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let w = (ui.available_width() - 4.0) * 0.5;
            if ui.add_sized([w, CONTROL_H], egui::Button::new("New theme").truncate()).on_hover_text("A copy of this theme to change").clicked() {
                let mut copy = current.clone();
                copy.name = self.unused_theme_name("My theme");
                self.layout.theme = copy.name.clone();
                self.layout.custom_themes.push(copy);
            }
            let delete = ui
                .add_enabled_ui(custom.is_some(), |ui| ui.add_sized([w, CONTROL_H], egui::Button::new("Delete theme").truncate()))
                .inner;
            if delete.clicked() {
                if let Some(i) = custom {
                    self.layout.custom_themes.remove(i);
                    self.layout.theme = ThemeSpec::presets()[0].name.clone();
                }
            }
        });
        note(ui, "Changing a built-in theme's colours makes a copy of it · themes are saved with the workspace");
    }

    /// `base`, or `base 2`, `base 3`… whichever no theme has.
    fn unused_theme_name(&self, base: &str) -> String {
        let taken = |n: &str| ThemeSpec::presets().iter().any(|t| t.name == n) || self.layout.custom_themes.iter().any(|t| t.name == n);
        if !taken(base) {
            return base.to_string();
        }
        (2..).map(|k| format!("{base} {k}")).find(|n| !taken(n)).unwrap()
    }

    fn material_swatches(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(5.0, 5.0);
            for i in 0..crate::matcap::material_count() {
                let name = material_name(i);
                let tex = self.material_texture(ui.ctx(), i);
                let (r, resp) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::click());
                let p = ui.painter();
                let on = self.material == i;
                p.rect_filled(
                    r,
                    3,
                    if on {
                        ACC_DIM()
                    } else if resp.hovered() {
                        BG4()
                    } else {
                        BG2()
                    },
                );
                p.rect_stroke(
                    r,
                    3,
                    Stroke::new(1.0, if on { ACC_LINE() } else { LINE() }),
                    StrokeKind::Inside,
                );
                p.image(
                    tex,
                    r.shrink(3.0),
                    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
                if resp.on_hover_text(name).clicked() {
                    self.material = i;
                    self.prerender_previews();
                }
            }
        });
    }

    /// Turn Curve mode on or off for one brush (Stroke › Curve).
    pub fn set_curve_mode(&mut self, kind: BrushKind, on: bool) {
        self.curve_kinds.retain(|&k| k != kind);
        self.drag_kinds.retain(|&(k, _)| k != kind);
        if on {
            self.curve_kinds.push(kind);
        }
    }

    /// The stroke `kind` uses: "Freehand", "Curve", "DragRect" or "DragDot".
    pub fn stroke_mode(&self, kind: BrushKind) -> &'static str {
        if crate::curve::always(kind) || (crate::curve::capable(kind) && self.curve_kinds.contains(&kind)) {
            return "Curve";
        }
        match self.drag_kinds.iter().find(|(k, _)| *k == kind) {
            Some((_, true)) if kind.stamps() => "DragRect",
            Some((_, false)) if kind.stamps() => "DragDot",
            _ => "Freehand",
        }
    }

    /// The strokes `kind` can use, in the order the stroke thumbnail cycles them.
    pub fn stroke_modes(kind: BrushKind) -> Vec<&'static str> {
        if crate::curve::always(kind) {
            return vec!["Curve"];
        }
        let mut modes = vec!["Freehand"];
        if crate::curve::capable(kind) {
            modes.push("Curve");
        }
        if kind.stamps() {
            modes.extend(["DragRect", "DragDot"]);
        }
        modes
    }

    /// Set the stroke `kind` uses (one of [`Workspace::stroke_modes`]).
    pub fn set_stroke_mode(&mut self, kind: BrushKind, mode: &str) {
        self.set_curve_mode(kind, mode == "Curve");
        match mode {
            "DragRect" => self.drag_kinds.push((kind, true)),
            "DragDot" => self.drag_kinds.push((kind, false)),
            _ => {}
        }
    }

    // ------------------------------------------------------------ canvas
    fn canvas_overlays(&mut self, ui: &mut Ui, m: &Model<'_>, a: &mut Actions) {
        if let Some((key, [w, h], px)) = &self.bpr_view {
            // BPR: the render over the canvas, until the view moves.
            if self.bpr_texture.as_ref().is_none_or(|t| t.0 != *key) {
                let image = egui::ColorImage::from_rgba_unmultiplied([*w, *h], px);
                self.bpr_texture = Some((*key, ui.ctx().load_texture("bpr", image, TextureOptions::LINEAR)));
            }
            if let Some((_, tex)) = &self.bpr_texture {
                let p = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Middle, Id::unique("bpr"))).with_clip_rect(self.canvas);
                p.image(tex.id(), self.canvas, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            }
        } else {
            self.bpr_texture = None;
        }
        if let Some(sp) = self.spotlight.as_ref().filter(|s| s.shown) {
            // Spotlight: the picture over the canvas, under the other overlays.
            let pic = &sp.picture;
            if self.spotlight_texture.as_ref().is_none_or(|t| t.0 != pic.key) {
                let image = egui::ColorImage::from_rgba_unmultiplied([pic.width as usize, pic.height as usize], bytemuck::cast_slice(&pic.rgba));
                self.spotlight_texture = Some((pic.key, ui.ctx().load_texture("spotlight", image, TextureOptions::LINEAR)));
            }
            let canvas = self.canvas;
            let size = glam::Vec2::new(canvas.width(), canvas.height());
            let corners = sp.place.corners(glam::Vec2::new(canvas.min.x, canvas.min.y), size, pic.height as f32 / pic.width.max(1) as f32);
            let pts: Vec<Pos2> = corners.iter().map(|c| pos2(c.x, c.y)).collect();
            let p = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Middle, Id::unique("spotlight"))).with_clip_rect(canvas);
            if let Some((_, tex)) = &self.spotlight_texture {
                let tint = Color32::from_white_alpha((sp.place.opacity.clamp(0.0, 1.0) * 255.0) as u8);
                let mut mesh = egui::Mesh::with_texture(tex.id());
                for (k, uv) in [pos2(0.0, 0.0), pos2(1.0, 0.0), pos2(1.0, 1.0), pos2(0.0, 1.0)].into_iter().enumerate() {
                    mesh.vertices.push(egui::epaint::Vertex { pos: pts[k], uv, color: tint });
                }
                mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
                p.add(egui::Shape::mesh(mesh));
            }
            if sp.edit {
                let mut ring = pts.clone();
                ring.push(pts[0]);
                p.add(egui::Shape::dashed_line(&ring, Stroke::new(1.5, Color32::from_rgb(242, 160, 64)), 6.0, 4.0));
            }
        }
        if !self.crease_preview.is_empty() {
            // Creased edges, with PolyF on: dashed, as ZBrush draws them.
            let p = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Middle, Id::unique("creases"))).with_clip_rect(self.canvas);
            for run in &self.crease_preview {
                p.extend(egui::Shape::dashed_line(run, Stroke::new(1.6, Color32::from_rgb(120, 220, 235)), 5.0, 3.0));
            }
        }
        if !self.guides_preview.is_empty() {
            // ZRemesher guides: solid lines, the one Alt + click would delete in red. They
            // stay on screen, so they go under menus and popups.
            let p = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Middle, Id::unique("guides"))).with_clip_rect(self.canvas);
            for (run, hot) in &self.guides_preview {
                let color = if *hot { Color32::from_rgb(235, 95, 75) } else { Color32::from_rgb(242, 160, 64) };
                p.add(egui::Shape::line(run.clone(), Stroke::new(if *hot { 2.5 } else { 1.8 }, color)));
            }
        }
        if let Some(c) = &self.curve_preview {
            // ZBrush draws a curve as a dotted line on the surface; it lights up under the
            // cursor, where a drag bends it.
            let p = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique("curve"))).with_clip_rect(self.canvas);
            let (color, width) = if c.hot || c.drawing { (ACC(), 2.0) } else { (Color32::from_rgb(236, 226, 205), 1.5) };
            for piece in &c.pieces {
                if piece.len() < 2 {
                    continue;
                }
                p.extend(egui::Shape::dashed_line(piece, Stroke::new(width, color), 6.0, 4.0));
                if !c.drawing {
                    for end in [piece[0], *piece.last().unwrap()] {
                        p.circle_filled(end, 3.0, color);
                    }
                }
            }
        }
        if let Some(g)=&self.gesture_preview {
            let p=ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground,Id::unique("brush-gesture"))).with_clip_rect(self.canvas);
            let start=pos2(g.start.x,g.start.y);let end=pos2(g.end.x,g.end.y);
            let color=if g.alternate {Color32::from_rgb(235,95,75)}else{ACC()};
            let rect=Rect::from_two_pos(start,end);
            // Select keeps what it covers (green) or hides it (Alt, red), like Ctrl + Shift.
            let color=if g.kind.base_type()=="Select" && !g.alternate {Color32::from_rgb(110,200,95)} else {color};
            let stroke=Stroke::new(1.5,color);
            match g.kind.shape() {
                Some(crate::sculpt::Shape::Rect)=>{p.rect_filled(rect,0,color.gamma_multiply(0.12));p.rect_stroke(rect,0,stroke,StrokeKind::Inside);},
                Some(crate::sculpt::Shape::Circle)=>{
                    let points:Vec<_>=(0..64).map(|i|{let angle=i as f32/64.0*std::f32::consts::TAU;rect.center()+vec2(angle.cos(),angle.sin())*rect.size()*0.5}).collect();
                    p.add(egui::Shape::convex_polygon(points,color.gamma_multiply(0.12),stroke));
                },
                Some(crate::sculpt::Shape::Lasso)=>{p.add(egui::Shape::closed_line(g.points.iter().map(|p|pos2(p.x,p.y)).collect(),stroke));},
                _=>{
                    p.line_segment([start,end],stroke);let d=(end-start).normalized();
                    // The arrow points to the side the tool clips, cuts away or regroups.
                    let normal=vec2(d.y,-d.x)*if g.kind.is_gesture()&&g.alternate{-1.0}else{1.0};
                    if start.distance(end)>4.0 {p.arrow(start.lerp(end,0.5),normal*22.0,stroke);}
                },
            }
            p.text(end+vec2(8.0,8.0),Align2::LEFT_TOP,g.kind.name(),FontId::proportional(12.0),color);
        }
        if let Some((brush, cursor)) = self.lazy_line {
            let p = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique("lazy-line")));
            let color = Color32::from_rgb(235, 80, 55);
            p.line_segment([brush, cursor], Stroke::new(1.0, color));
            p.circle_stroke(brush, 3.0, Stroke::new(1.2, color));
        }
        if let Some((r, hide)) = self.select_rect {
            // ZBrush SelectRect: green keeps what it covers, red (Alt) hides it.
            let p = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique("select-rect")));
            let (fill, line) = if hide {
                (Color32::from_rgba_unmultiplied(220, 60, 50, 40), Color32::from_rgb(235, 80, 65))
            } else {
                (Color32::from_rgba_unmultiplied(70, 200, 90, 40), Color32::from_rgb(90, 220, 110))
            };
            p.rect_filled(r, 0, fill);
            p.rect_stroke(r, 0, Stroke::new(1.0, line), StrokeKind::Inside);
        }
        let canvas = self.canvas;
        let ctx = ui.ctx().clone();
        let painter = ui.painter().with_clip_rect(canvas);
        // document frame
        painter.rect_stroke(
            canvas.shrink(self.layout.document.inset),
            0,
            Stroke::new(1.0, Color32::from_white_alpha(28)),
            StrokeKind::Inside,
        );
        egui::Area::new(Id::unique("canvas-view"))
            .fixed_pos(canvas.min + vec2(8.0, 8.0))
            .show(&ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let projection = if self.perspective {
                        "Perspective"
                    } else {
                        "Orthographic"
                    };
                    let resp = ui.add(
                        egui::Button::new(RichText::new(projection).font(font(12.5, Weight::Medium)).color(CANVAS_TEXT))
                            .fill(Color32::from_rgba_unmultiplied(20, 22, 24, 220))
                            .min_size(vec2(0.0, 24.0)),
                    );
                    egui::Popup::menu(&resp).frame(popup_frame()).show(|ui| {
                        for (label, yaw, pitch) in [
                            ("Default view", 0.6, 0.35),
                            ("Front", 0.0, 0.0),
                            ("Side", std::f32::consts::FRAC_PI_2, 0.0),
                            ("Top", 0.0, std::f32::consts::FRAC_PI_2),
                        ] {
                            if menu_item(ui, label, false).clicked() {
                                a.view = Some((yaw, pitch));
                            }
                        }
                    });
                    let active = m.subtools.iter().find(|r| r.active).map_or("", |r| r.name.as_str());
                    Frame::NONE
                        .fill(Color32::from_rgba_unmultiplied(20, 22, 24, 200))
                        .corner_radius(4)
                        .inner_margin(Margin::symmetric(8, 4))
                        .show(ui, |ui| {
                            ui.label(RichText::new(active).font(font(12.5, Weight::Regular)).color(CANVAS_TEXT2));
                        });
                });
            });
        if let Some(job) = self.job.clone() {
            // A long operation says so where you look, with the way out; the model waits
            // for it (the view still turns).
            let y = if self.customize && !self.focus { 48.0 } else { 8.0 };
            egui::Area::new(Id::unique("job-banner"))
                .order(egui::Order::Foreground)
                .fixed_pos(pos2(canvas.center().x, canvas.top() + y))
                .pivot(Align2::CENTER_TOP)
                .show(&ctx, |ui| {
                    popup_frame().inner_margin(Margin::symmetric(12, 6)).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 12.0;
                            ui.add(egui::Spinner::new().size(14.0).color(ACC()));
                            ui.label(RichText::new(format!("{}…", job.name)).font(font(13.0, Weight::SemiBold)).color(ACC_TEXT()));
                            let what = if job.stop { "the model shows each step" } else { "the model waits for it · the view still turns" };
                            ui.label(RichText::new(format!("{:.0} s · {what}", job.secs)).font(font(12.5, Weight::Regular)).color(FG2()));
                            let (label, hint) = if job.stop {
                                ("Stop", "End the simulation here, keeping what it has reached as one undo step (Esc)")
                            } else {
                                ("Cancel", "Drop the operation: the model stays as it is (Esc)")
                            };
                            if ui.add(egui::Button::new(label).min_size(vec2(64.0, CONTROL_H))).on_hover_text(hint).clicked() {
                                a.cancel_job = true;
                            }
                        });
                    });
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
                });
        }
        if self.customize && !self.focus {
            // Customize mode says so where you look, with the way out.
            egui::Area::new(Id::unique("customize-banner"))
                .order(egui::Order::Foreground)
                .fixed_pos(pos2(canvas.center().x, canvas.top() + 8.0))
                .pivot(Align2::CENTER_TOP)
                .show(&ctx, |ui| {
                    popup_frame().inner_margin(Margin::symmetric(12, 6)).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 12.0;
                            ui.label(RichText::new("Customizing").font(font(13.0, Weight::SemiBold)).color(ACC_TEXT()));
                            ui.label(
                                RichText::new("Drag shelf items between shelves, onto the canvas to take them off · drag outlined buttons and brushes onto a shelf")
                                    .font(font(12.5, Weight::Regular))
                                    .color(FG2()),
                            );
                            if ui
                                .add(egui::Button::new(RichText::new("Done").color(ACC_FG()).font(font(13.0, Weight::SemiBold))).fill(ACC()).min_size(vec2(64.0, CONTROL_H)))
                                .clicked()
                            {
                                self.customize = false;
                            }
                        });
                    });
                });
        }
        if !self.focus {
            egui::Area::new(Id::unique("view-gizmo"))
                .fixed_pos(pos2(canvas.right() - 76.0, canvas.top() + 10.0))
                .show(&ctx, |ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(60.0, 60.0), Sense::hover());
                    let center = r.center();
                    // Project the world axes with the live camera; draw back-facing ones
                    // first and dimmer.
                    let mut axes = [
                        ("X", Color32::from_rgb(240, 127, 110), m.axes[0], (std::f32::consts::FRAC_PI_2, 0.0)),
                        ("Y", Color32::from_rgb(127, 211, 106), m.axes[1], (0.0, std::f32::consts::FRAC_PI_2)),
                        ("Z", Color32::from_rgb(120, 168, 240), m.axes[2], (0.0, 0.0)),
                    ];
                    axes.sort_by(|a, b| a.2[2].total_cmp(&b.2[2]));
                    for (label, color, [x, y, depth], view) in axes {
                        let offset = vec2(x, -y) * 24.0;
                        let end = center + offset;
                        let dim = if depth < 0.0 { 0.45 } else { 1.0 };
                        ui.painter()
                            .line_segment([center, end], Stroke::new(1.2, CANVAS_TEXT2.gamma_multiply(dim)));
                        let label_pos = if offset.length() > 1.0 {
                            end + offset.normalized() * 7.0
                        } else {
                            end
                        };
                        ui.painter().text(
                            label_pos,
                            Align2::CENTER_CENTER,
                            label,
                            font(11.5, Weight::SemiBold),
                            color.gamma_multiply(dim),
                        );
                        if ui
                            .interact(
                                Rect::from_center_size(label_pos, vec2(22.0, 22.0)),
                                Id::unique(("axis", label)),
                                Sense::click(),
                            )
                            .clicked()
                        {
                            a.view = Some(view);
                        }
                    }
                });
        }
        {
            let text = format!(
                "{} · Size {:.2} · Z {:.0} · {}",
                m.brush.kind.name(),
                m.brush.radius,
                m.brush.strength * 100.0,
                if self.subtract { "Zsub" } else { "Zadd" }
            );
            let galley = painter.layout_no_wrap(text, font(12.5, Weight::Regular), CANVAS_TEXT2);
            let chip = Rect::from_min_size(
                pos2(canvas.left() + 8.0, canvas.bottom() - 8.0 - galley.size().y - 10.0),
                galley.size() + vec2(20.0, 10.0),
            );
            painter.rect_filled(chip, 4, Color32::from_rgba_unmultiplied(20, 22, 24, 220));
            painter.rect_stroke(chip, 4, Stroke::new(1.0, LINE2()), StrokeKind::Inside);
            painter.galley(chip.min + vec2(10.0, 5.0), galley, CANVAS_TEXT2);
        }
        if self.focus {
            painter.text(
                pos2(canvas.right() - 10.0, canvas.top() + 14.0),
                Align2::RIGHT_CENTER,
                "Tab or Esc restores the interface",
                FontId::proportional(12.0),
                FG3(),
            );
        }
        if let Some(error) = &self.persistence_error {
            painter.text(
                canvas.center_top() + vec2(0.0, 40.0),
                Align2::CENTER_TOP,
                error,
                FontId::proportional(12.0),
                ACC(),
            );
        }
    }

    fn drop_targets(&mut self, ui: &mut Ui) {
        let Some(id) = egui::DragAndDrop::payload::<PaletteId>(ui.ctx()) else {
            return;
        };
        let c = self.canvas;
        let pointer = ui.input(|i| i.pointer.interact_pos());
        let painter = ui.ctx().layer_painter(egui::LayerId::new(
            egui::Order::Tooltip,
            Id::unique("dock-targets"),
        ));
        for side in Side::ALL {
            let zone = match side {
                Side::Top => Rect::from_min_max(c.min, pos2(c.right(), c.top() + 56.0)),
                Side::Bottom => Rect::from_min_max(pos2(c.left(), c.bottom() - 56.0), c.max),
                Side::Left => Rect::from_min_max(
                    pos2(c.left(), c.top() + 56.0),
                    pos2(c.left() + 56.0, c.bottom() - 56.0),
                ),
                Side::Right => Rect::from_min_max(
                    pos2(c.right() - 56.0, c.top() + 56.0),
                    pos2(c.right(), c.bottom() - 56.0),
                ),
            };
            let hovered = pointer.is_some_and(|p| zone.contains(p));
            painter.rect_filled(
                zone,
                0,
                if hovered {
                    Color32::from_rgba_unmultiplied(227, 131, 79, 90)
                } else {
                    Color32::from_rgba_unmultiplied(227, 131, 79, 30)
                },
            );
            painter.rect_stroke(zone, 0, Stroke::new(1.0, ACC_LINE()), StrokeKind::Inside);
            painter.text(
                zone.center(),
                Align2::CENTER_CENTER,
                format!("DOCK {}", side.name().to_uppercase()),
                FontId::proportional(11.5),
                ACC(),
            );
            if hovered && ui.input(|i| i.pointer.any_released()) {
                egui::DragAndDrop::take_payload::<PaletteId>(ui.ctx());
                self.pending_move = Some((*id, Place::Tray(side), None));
            }
        }
        if let Some(pos) = pointer {
            let galley =
                painter.layout_no_wrap(id.name().to_string(), FontId::proportional(13.0), FG());
            let rect =
                Rect::from_min_size(pos + vec2(10.0, -12.0), galley.size() + vec2(16.0, 8.0));
            painter.rect_filled(rect, 2, BG3());
            painter.rect_stroke(rect, 2, Stroke::new(1.0, ACC_LINE()), StrokeKind::Inside);
            painter.galley(rect.min + vec2(8.0, 4.0), galley, FG());
        }
    }

    // ------------------------------------------------------------ previews
    /// Whether `kind`'s preview differs when subtracting (the stroke goes in).
    fn preview_flips(kind: Option<BrushKind>) -> bool {
        matches!(kind, Some(BrushKind::Draw | BrushKind::Inflate | BrushKind::DamStandard | BrushKind::Pinch | BrushKind::Crease | BrushKind::Clay | BrushKind::ClayBuildup | BrushKind::Blob | BrushKind::Layer | BrushKind::Nudge | BrushKind::Sharpen | BrushKind::FormSoft | BrushKind::FormHard | BrushKind::Zipper | BrushKind::Stitch | BrushKind::Rake | BrushKind::ClayTubes | BrushKind::InflateBalloon | BrushKind::Magnify | BrushKind::OrbCracks | BrushKind::MalletFast))
    }

    /// Draw every brush's preview in the current material on another thread, so the brush
    /// catalog opens at once the first time (all of them take about a second on one core).
    /// Once per material; nothing in tests.
    pub fn prerender_previews(&mut self) {
        if self.prerendered == Some(self.material) || cfg!(test) {
            return;
        }
        self.prerendered = Some(self.material);
        let material = self.material;
        let cache = self.preview_cache.clone();
        let mut keys: Vec<(usize, Option<BrushKind>, bool)> = vec![(usize::MAX, None, false)];
        for (i, &k) in BrushKind::ALL.iter().enumerate() {
            keys.push((i, Some(k), false));
            if Self::preview_flips(Some(k)) {
                keys.push((i, Some(k), true));
            }
        }
        std::thread::spawn(move || {
            use rayon::prelude::*;
            let images: Vec<((usize, usize, bool), egui::ColorImage)> =
                keys.into_par_iter().map(|(i, kind, sub)| ((i, material, sub), sphere_image(kind, material, sub))).collect();
            if let Ok(mut c) = cache.lock() {
                c.extend(images);
            }
        });
    }

    fn texture(&mut self, ctx: &Context, kind: Option<BrushKind>, sub: bool) -> TextureId {
        let kind_index = kind
            .map(|k| BrushKind::ALL.iter().position(|x| *x == k).unwrap())
            .unwrap_or(usize::MAX);
        let flips = Self::preview_flips(kind);
        let key = (kind_index, self.material, sub && flips);
        let material = self.material;
        if !self.textures.contains_key(&key) {
            self.prerender_previews();
            let image = self.preview_cache.lock().ok().and_then(|mut c| c.remove(&key)).unwrap_or_else(|| sphere_image(kind, material, sub && flips));
            let handle = ctx.load_texture(format!("preview-{kind_index}-{material}-{}", sub && flips), image, TextureOptions::LINEAR);
            self.textures.insert(key, handle);
        }
        self.textures[&key].id()
    }

    /// Drop the previews of material `from` and every material after it (a loaded MatCap
    /// was removed, so those indices now mean other materials).
    pub fn forget_materials_from(&mut self, from: usize) {
        self.textures.retain(|k, _| k.1 < from);
        if let Ok(mut c) = self.preview_cache.lock() {
            c.retain(|k, _| k.1 < from);
        }
        self.prerendered = None;
    }

    fn material_texture(&mut self, ctx: &Context, material: usize) -> TextureId {
        let key = (usize::MAX, material, false);
        self.textures
            .entry(key)
            .or_insert_with(|| {
                ctx.load_texture(
                    format!("material-{material}"),
                    sphere_image(None, material, false),
                    TextureOptions::LINEAR,
                )
            })
            .id()
    }
}

/// A sphere in `material` with one stroke of `kind` on it (none = plain sphere).
/// Matches the renderer's clay look closely enough to read as "what this brush does".
pub fn sphere_image(kind: Option<BrushKind>, material: usize, sub: bool) -> ColorImage {
    crate::brush_preview::image(kind, material, sub)
}

// ---------------------------------------------------------------- widgets
/// Where the key light starts (Light › Reset): upper left, in front.
pub const LIGHT_DEFAULT: glam::Vec2 = glam::Vec2::new(0.44, 0.59);

/// Light placement (ZBrush: the Light palette's sphere): a lit sphere; drag on it to put the
/// light there.
fn light_placer(ui: &mut Ui, light: &mut glam::Vec2) {
    let size = 96.0;
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), size + 6.0), Sense::click_and_drag());
    let c = r.center();
    let radius = size * 0.5;
    if let Some(p) = resp.interact_pointer_pos().filter(|_| resp.dragged() || resp.clicked()) {
        let mut v = glam::Vec2::new((p.x - c.x) / radius, (c.y - p.y) / radius);
        if v.length() > 0.98 {
            v = v.normalize() * 0.98;
        }
        *light = v;
    }
    let p = ui.painter();
    // A few rings shaded by how much each faces the light.
    let l = glam::Vec3::new(light.x, light.y, (1.0 - light.length_squared()).max(0.0).sqrt());
    for k in (1..=24).rev() {
        let f = k as f32 / 24.0;
        let rr = radius * f;
        // Shade the disc toward the light: an offset gradient approximates a lit sphere.
        let centre = c + vec2(light.x, -light.y) * radius * (1.0 - f) * 0.55;
        let lit = (0.25 + 0.75 * (1.0 - f).powf(0.7) * l.z.max(0.2)).clamp(0.0, 1.0);
        let g = (40.0 + lit * 190.0) as u8;
        p.circle_filled(centre, rr, Color32::from_rgb(g, g, g));
    }
    p.circle_stroke(c, radius, Stroke::new(1.0, LINE()));
    let at = c + vec2(light.x, -light.y) * radius;
    p.circle_filled(at, 4.0, Color32::from_rgb(255, 214, 120));
    p.circle_stroke(at, 6.0, Stroke::new(1.0, Color32::from_rgb(255, 214, 120)));
}

/// A Tablet Pressure curve: pressure across, output up. Drag a point, click empty space to
/// add one, double-click a point to remove it. `live` marks the pen's pressure now.
fn pressure_curve_editor(ui: &mut Ui, curve: &mut crate::pressure::PressureCurve, drag: &mut Option<usize>, live: Option<f32>) {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 90.0), Sense::click_and_drag());
    let to_screen = |p: glam::Vec2| pos2(r.left() + p.x * r.width(), r.bottom() - p.y * r.height());
    let to_curve = |q: Pos2| glam::Vec2::new((q.x - r.left()) / r.width(), (r.bottom() - q.y) / r.height());
    let near = |q: Pos2| curve.points.iter().position(|&p| to_screen(p).distance(q) < 7.0);
    if let Some(q) = resp.interact_pointer_pos() {
        if resp.double_clicked() {
            if let Some(i) = near(q) {
                curve.remove(i);
            }
            *drag = None;
        } else if resp.drag_started() || (resp.clicked() && drag.is_none()) {
            *drag = near(q).or_else(|| curve.insert(to_curve(q)));
        }
        if resp.dragged() {
            if let Some(i) = *drag {
                curve.drag(i, to_curve(q));
            }
        }
    }
    if resp.drag_stopped() || resp.clicked() {
        *drag = None;
    }
    let p = ui.painter();
    p.rect_filled(r, 2, BG2());
    p.rect_stroke(r, 2, Stroke::new(1.0, LINE()), StrokeKind::Inside);
    for k in 1..4 {
        let f = k as f32 / 4.0;
        p.vline(r.left() + f * r.width(), r.y_range(), (1.0, LINE2()));
        p.hline(r.x_range(), r.bottom() - f * r.height(), (1.0, LINE2()));
    }
    let line: Vec<Pos2> = (0..=48).map(|k| {
        let x = k as f32 / 48.0;
        to_screen(glam::Vec2::new(x, curve.eval(x)))
    }).collect();
    p.add(egui::Shape::line(line, Stroke::new(1.5, ACC())));
    for (i, &q) in curve.points.iter().enumerate() {
        p.circle_filled(to_screen(q), if *drag == Some(i) { 4.5 } else { 3.5 }, FG());
    }
    if let Some(x) = live {
        let at = to_screen(glam::Vec2::new(x, curve.eval(x)));
        p.vline(at.x, r.y_range(), (1.0, ACC_LINE()));
        p.circle_stroke(at, 4.0, Stroke::new(1.2, ACC_LINE()));
    }
}

/// ZBrush-style slider: label inside the bar, value on a neutral field at the
/// right. `line` draws the shelf variant with a thin value line underneath.
/// How a slider's position maps to its value.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum SliderScale {
    Linear,
    Logarithmic,
    /// value = min + (max - min) · position^k: fine steps at the low end, rising steadily
    /// instead of shooting up at the top like a logarithmic scale.
    Power(f32),
}

impl SliderScale {
    /// The value at slider position `f` (0..=1).
    pub fn value(self, f: f32, min: f32, max: f32) -> f32 {
        match self {
            Self::Linear => min + f * (max - min),
            Self::Logarithmic => min * (max / min).powf(f),
            Self::Power(k) => min + f.powf(k) * (max - min),
        }
    }

    /// The slider position (0..=1) of `v`.
    pub fn position(self, v: f32, min: f32, max: f32) -> f32 {
        let f = match self {
            Self::Linear => (v - min) / (max - min),
            Self::Logarithmic => (v / min).ln() / (max / min).ln(),
            Self::Power(k) => ((v - min) / (max - min)).max(0.0).powf(1.0 / k),
        };
        f.clamp(0.0, 1.0)
    }
}

/// Draw Size: the range of every Draw Size slider, and its scale.
pub const DRAW_SIZE: std::ops::RangeInclusive<f32> = 0.01..=2.0;
pub const DRAW_SIZE_SCALE: SliderScale = SliderScale::Power(2.0);

/// A Draw Size slider (top shelf, Brush palette, quick menu).
pub fn draw_size_slider(ui: &mut Ui, label: &str, value: &mut f32, line: bool) -> bool {
    zslider_scaled(ui, label, value, DRAW_SIZE, DRAW_SIZE_SCALE, line, 2)
}

pub fn zslider(
    ui: &mut Ui,
    label: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    logarithmic: bool,
    line: bool,
    decimals: usize,
) -> bool {
    let scale = if logarithmic { SliderScale::Logarithmic } else { SliderScale::Linear };
    zslider_scaled(ui, label, value, range, scale, line, decimals)
}

pub fn zslider_scaled(
    ui: &mut Ui,
    label: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    scale: SliderScale,
    line: bool,
    decimals: usize,
) -> bool {
    let _ = line;
    let (min, max) = (*range.start(), *range.end());
    let (r, resp) =
        ui.allocate_exact_size(vec2(ui.available_width(), CONTROL_H), Sense::click_and_drag());
    // ZBrush keeps the name on the bar; the value gets a field of its own on the right so
    // it never sits on the moving fill.
    let value_text = format!("{:.*}", decimals, *value);
    let value_galley = ui.painter().layout_no_wrap(value_text, font(13.0, Weight::SemiBold), FG());
    let value_w = (value_galley.size().x + 16.0).max(48.0).min(r.width() * 0.4);
    // Too narrow for a name and a value field (a side shelf): the value on the bar, the name
    // on hover.
    let narrow = r.width() < 90.0;
    let field = if narrow { Rect::from_min_max(r.right_top(), r.max) } else { Rect::from_min_max(pos2(r.right() - value_w, r.top()), r.max) };
    let bar = if narrow { r } else { Rect::from_min_max(r.min, pos2(field.left() - 4.0, r.bottom())) };
    let mut changed = false;
    if resp.dragged() || resp.clicked() {
        if let Some(p) = resp.interact_pointer_pos() {
            let f = ((p.x - bar.left()) / bar.width()).clamp(0.0, 1.0);
            let v = scale.value(f, min, max);
            if v != *value {
                *value = v;
                changed = true;
            }
        }
    }
    let frac = scale.position(*value, min, max);
    let p = ui.painter();
    // Disabled UIs already apply the theme opacity to their painter.
    p.rect_filled(bar, 4, if resp.hovered() { BG4() } else { BG3() });
    // Clay fill up to the value with an accent rule along its bottom edge: the position
    // reads at a glance without a marker crossing the name.
    let x = bar.left() + 1.0 + frac * (bar.width() - 2.0);
    if frac > 0.0 {
        let fill = Rect::from_min_max(bar.min + vec2(1.0, 1.0), pos2(x, bar.bottom() - 1.0));
        p.rect_filled(fill, CornerRadius { nw: 3, sw: 3, ne: 0, se: 0 }, ACC_FILL());
        p.rect_filled(
            Rect::from_min_max(pos2(fill.left(), fill.bottom() - 2.0), fill.max),
            CornerRadius { nw: 0, sw: 3, ne: 0, se: 0 },
            ACC(),
        );
    }
    p.rect_stroke(bar, 4, Stroke::new(1.0, LINE()), StrokeKind::Inside);
    if narrow {
        p.galley(
            pos2(bar.center().x - value_galley.size().x * 0.5, bar.center().y - value_galley.size().y * 0.5),
            value_galley,
            FG(),
        );
        resp.on_hover_text(label);
        return changed;
    }
    p.with_clip_rect(bar.shrink(1.0).intersect(p.clip_rect())).text(
        pos2(bar.left() + 9.0, bar.center().y),
        Align2::LEFT_CENTER,
        label,
        font(13.0, Weight::Medium),
        FG(),
    );
    p.rect_filled(field, 4, BG0());
    p.rect_stroke(field, 4, Stroke::new(1.0, LINE()), StrokeKind::Inside);
    p.galley(
        pos2(field.right() - 8.0 - value_galley.size().x, field.center().y - value_galley.size().y * 0.5),
        value_galley,
        FG(),
    );
    changed
}

/// A small chevron button in the menu bar (previous / next theme).
fn theme_arrow(ui: &mut Ui, left: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
    let p = ui.painter();
    if resp.hovered() {
        p.rect_filled(r, 4, BG3());
    }
    let c = r.center();
    let color = if resp.hovered() { FG() } else { FG3() };
    let (a, b) = if left { (3.0, -2.0) } else { (-2.0, 3.0) };
    p.line_segment([c + vec2(a, -4.5), c + vec2(b, 0.0)], Stroke::new(1.6, color));
    p.line_segment([c + vec2(b, 0.0), c + vec2(a, 4.5)], Stroke::new(1.6, color));
    resp
}

/// Buttons in a grid of `cols` equal cells across the available width; a label wider
/// than its cell is cut short, so the grid never widens a tray. Returns the one clicked.
fn button_cells(ui: &mut Ui, items: &[(&str, &str)], cols: usize, shelf_ids: Option<&[&str]>) -> Option<usize> {
    let gap = 4.0;
    let w = ((ui.available_width() - gap * (cols - 1) as f32) / cols as f32).floor();
    let mut clicked = None;
    for (row, chunk) in items.chunks(cols).enumerate() {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (k, (label, hint)) in chunk.iter().enumerate() {
                let mut resp = ui.add_sized([w, CONTROL_H], egui::Button::new(*label).truncate()).on_hover_text(*hint);
                if let Some(ids) = shelf_ids {
                    resp = resp.shelf(ui, ids[row * cols + k]);
                }
                if resp.clicked() {
                    clicked = Some(row * cols + k);
                }
            }
        });
    }
    clicked
}

/// A theme in the Theme section: its panel colour with its accent and text on it, and
/// its name.
fn theme_tile(ui: &mut Ui, t: &ThemeSpec, on: bool, width: f32) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(width, 34.0), Sense::click());
    let pal = t.palette();
    let p = ui.painter();
    p.rect_filled(r, 4, if resp.hovered() { BG4() } else { TILE() });
    p.rect_stroke(r, 4, Stroke::new(1.0, if on { ACC() } else { LINE() }), StrokeKind::Inside);
    let sw = Rect::from_min_size(r.min + vec2(5.0, 5.0), vec2(24.0, 24.0));
    p.rect_filled(sw, 3, pal.bg1);
    p.rect_stroke(sw, 3, Stroke::new(1.0, pal.line), StrokeKind::Inside);
    p.rect_filled(Rect::from_min_size(sw.left_bottom() - vec2(0.0, 6.0), vec2(24.0, 6.0)), CornerRadius { nw: 0, ne: 0, sw: 3, se: 3 }, pal.acc);
    p.text(sw.center() - vec2(0.0, 3.0), Align2::CENTER_CENTER, "Aa", font(10.5, Weight::SemiBold), pal.fg);
    let mut job = egui::text::LayoutJob::simple(t.name.clone(), font(12.5, if on { Weight::SemiBold } else { Weight::Regular }), if on { FG() } else { FG2() }, width - 40.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let g = p.layout_job(job);
    p.galley(pos2(sw.right() + 7.0, r.center().y - g.size().y * 0.5), g, FG());
    resp.on_hover_text(&t.name)
}

/// Segmented buttons. Returns the index clicked this frame.
fn seg(ui: &mut Ui, labels: &[&str], selected: usize, tall: bool) -> Option<usize> {
    let h = if tall { 32.0 } else { CONTROL_H };
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    let enabled = ui.is_enabled();
    let w = r.width() / labels.len() as f32;
    let mut clicked = None;
    ui.painter().rect_filled(r, 4, BG3());
    for (i, label) in labels.iter().enumerate() {
        let cell = Rect::from_min_size(r.min + vec2(w * i as f32, 0.0), vec2(w, h));
        let resp = ui.interact(cell, ui.scope_id().with(("seg", label, i)), Sense::click());
        let on = i == selected;
        let p = ui.painter();
        let corner = |left: bool, right: bool| CornerRadius {
            nw: if left { 4 } else { 0 },
            sw: if left { 4 } else { 0 },
            ne: if right { 4 } else { 0 },
            se: if right { 4 } else { 0 },
        };
        let round = corner(i == 0, i + 1 == labels.len());
        if on {
            p.rect_filled(cell, round, if enabled { ACC() } else { BG4() });
        } else if resp.hovered() {
            p.rect_filled(cell, round, BG4());
        }
        // A label wider than its cell gets a smaller font, and never spills into the next.
        let weight = if on { Weight::SemiBold } else { Weight::Medium };
        let color = if on && enabled { ACC_FG() } else if on { FG() } else { FG2() };
        let wide = p.layout_no_wrap(label.to_string(), font(13.0, weight), color).size().x;
        let size = if wide > w - 6.0 { (13.0 * (w - 6.0) / wide).max(9.0) } else { 13.0 };
        p.with_clip_rect(cell.shrink(1.0)).text(cell.center(), Align2::CENTER_CENTER, *label, font(size, weight), color);
        if resp.clicked() {
            clicked = Some(i);
        }
    }
    let p = ui.painter();
    p.rect_stroke(r, 4, Stroke::new(1.0, LINE()), StrokeKind::Inside);
    for i in 1..labels.len() {
        p.vline(r.left() + w * i as f32, r.y_range(), (1.0, LINE()));
    }
    clicked
}

fn small_toggle(ui: &mut Ui, label: &str, on: bool, size: Vec2) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    let p = ui.painter();
    p.rect_filled(r, 4, if on { ACC() } else if resp.hovered() { BG4() } else { BG3() });
    p.rect_stroke(r, 4, Stroke::new(1.0, if on { ACC() } else { LINE() }), StrokeKind::Inside);
    p.text(
        r.center(),
        Align2::CENTER_CENTER,
        label,
        font(12.5, if on { Weight::SemiBold } else { Weight::Medium }),
        if on { ACC_FG() } else { FG() },
    );
    resp
}

/// Square icon-over-label button (shelf modes and navigation).
fn big_button(
    ui: &mut Ui,
    icon: &str,
    label: &str,
    size: Vec2,
    on: bool,
    enabled: bool,
) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(
        size,
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    // Shelf modes (tall) fill with the accent when on; view toggles get a clay tint and an
    // accent border so several can be on at once without shouting.
    let mode = size.y > 52.0;
    let alpha = if enabled { 1.0 } else { 0.55 };
    let p = ui.painter();
    let fill = if on && mode {
        ACC()
    } else if on {
        ACC_DIM()
    } else if resp.hovered() && enabled {
        BG4()
    } else if mode {
        BG3()
    } else {
        TILE()
    };
    p.rect_filled(r, 4, fill.gamma_multiply(alpha));
    let border = if on { ACC() } else { LINE() };
    p.rect_stroke(r, 4, Stroke::new(1.0, border.gamma_multiply(alpha)), StrokeKind::Inside);
    let color = if !enabled {
        FG3()
    } else if on && mode {
        ACC_FG()
    } else if on {
        ACC_TEXT()
    } else if resp.hovered() {
        FG()
    } else {
        FG2()
    };
    glyph(p, r.center() - vec2(0.0, if mode { 8.0 } else { 7.0 }), icon, color);
    p.text(
        r.center_bottom() - vec2(0.0, if mode { 11.0 } else { 9.5 }),
        Align2::CENTER_CENTER,
        label,
        font(if mode { 12.0 } else { 11.5 }, Weight::Medium),
        color,
    );
    resp
}

enum Thumb {
    Texture(TextureId),
    Glyph(&'static str),
}

/// Left-shelf thumbnail: a caption (what it is), the image, and its current name.
fn thumb(ui: &mut Ui, caption: &str, content: Thumb, label: &str, on: bool, dim: bool) -> egui::Response {
    // Full size on a side shelf; a compact square (no caption) on a top or bottom shelf or
    // a narrow side shelf.
    let w = ui.available_width().clamp(44.0, 86.0);
    let compact = ui.available_height() < 100.0 || w < 70.0;
    let h = if compact { ui.available_height().clamp(44.0, 62.0).min(w + 18.0) } else { 106.0 };
    let (r, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click());
    let p = ui.painter();
    p.rect_filled(r, 4, if resp.hovered() { BG3() } else { TILE() });
    p.rect_stroke(r, 4, Stroke::new(1.0, if on { ACC() } else { LINE() }), StrokeKind::Inside);
    let side = if compact { h - 22.0 } else { 60.0 };
    let im = if compact {
        Rect::from_center_size(pos2(r.center().x, r.top() + 3.0 + side * 0.5), vec2(side, side))
    } else {
        let cap = p.layout_job(caps(caption, 10.5, FG3()));
        p.galley(pos2(r.center().x - cap.size().x * 0.5, r.top() + 6.0), cap, FG3());
        Rect::from_center_size(pos2(r.center().x, r.top() + 52.0), vec2(side, side))
    };
    match content {
        Thumb::Texture(tex) => {
            p.image(tex, im, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        }
        Thumb::Glyph(name) => glyph_large(p, im.center(), name, if dim { FG3() } else { FG2() }),
    }
    let color = if dim { FG3() } else { FG() };
    let mut job = egui::text::LayoutJob::simple(label.to_owned(), font(if compact { 11.0 } else { 12.0 }, Weight::Medium), color, w - 6.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = p.layout_job(job);
    let y = if compact { r.bottom() - 9.0 } else { r.bottom() - 10.0 };
    p.galley(pos2(r.center().x - galley.size().x * 0.5, y - galley.size().y * 0.5), galley, color);
    resp.on_hover_text(format!("{caption}: {label}"))
}

fn brush_tile(
    ui: &mut Ui, tex: TextureId, name: &str, key: usize, code: (&str, Option<char>), on: bool, width: f32,
) -> egui::Response {
    let color = if on { FG() } else { FG2() };
    let label = ui.painter().layout(
        name.to_owned(),
        font(12.0, if on { Weight::SemiBold } else { Weight::Regular }),
        color,
        width - 6.0,
    );
    let height = width + label.size().y.max(15.0) + 4.0;
    let (r, resp) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    let p = ui.painter();
    p.rect_filled(r, 4, if on { ACC_DIM() } else if resp.hovered() { BG4() } else { TILE() });
    p.rect_stroke(r, 4, Stroke::new(1.0, if on { ACC() } else { LINE() }), StrokeKind::Inside);
    let im = Rect::from_min_size(r.min + vec2(4.0, 4.0), vec2(width - 8.0, width - 8.0));
    p.image(tex, im, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
    if (1..=9).contains(&key) {
        p.text(im.right_top() + vec2(-3.0, 2.0), Align2::RIGHT_TOP, key.to_string(), font(11.0, Weight::SemiBold), FG());
    }
    if !code.0.is_empty() {
        let lit = code.1.is_some_and(|c| code.0.starts_with(c));
        let galley = p.layout_no_wrap(code.0.to_owned(), font(11.5, Weight::SemiBold), if lit { ACC_FG() } else { CANVAS_TEXT });
        let chip = Rect::from_min_size(r.min + vec2(4.0, 4.0), galley.size() + vec2(8.0, 2.0));
        p.rect_filled(chip, 3, if lit { ACC() } else { Color32::from_rgba_unmultiplied(14, 16, 18, 210) });
        p.galley(chip.min + vec2(4.0, 1.0), galley, FG());
    }
    p.galley(pos2(r.center().x - label.size().x * 0.5, r.top() + width - 2.0), label, color);
    let keys = match (code.0.is_empty(), (1..=9).contains(&key)) {
        (false, true) => format!("{name} · B {} · {key}", spaced(code.0)),
        (false, false) => format!("{name} · B {}", spaced(code.0)),
        (true, true) => format!("{name} · {key}"),
        (true, false) => name.to_owned(),
    };
    resp.on_hover_text(keys)
}

/// "DS" → "D S" for shortcut hints.
fn spaced(code: &str) -> String {
    code.chars().map(String::from).collect::<Vec<_>>().join(" ")
}

/// HSV coordinates in sRGB space, as shown by the picker and hex readout.
#[derive(Clone, Copy)]
struct PickerColor {
    h: f32,
    s: f32,
    v: f32,
}

impl PickerColor {
    fn from_srgb(rgb: [u8; 3]) -> Self {
        let (h, s, v) = hsv_from_rgb(rgb.map(|channel| f32::from(channel) / 255.0));
        Self { h, s, v }
    }

    fn to_srgb(self) -> [u8; 3] {
        rgb_from_hsv((self.h, self.s, self.v)).map(|channel| (channel * 255.0).round() as u8)
    }
}

impl From<PickerColor> for Color32 {
    fn from(color: PickerColor) -> Self {
        let [r, g, b] = color.to_srgb();
        Self::from_rgb(r, g, b)
    }
}

/// The shelf picker at any size: the square with the hue strip on its right.
fn color_picker_sized(ui: &mut Ui, color: &mut PickerColor, size: Vec2) {
    let (r, _) = ui.allocate_exact_size(size, Sense::hover());
    let sv = Rect::from_min_max(r.min, pos2(r.right() - 15.0, r.bottom()));
    let hue = Rect::from_min_max(pos2(r.right() - 12.0, r.top()), r.max);
    hsv_picker(ui, color, sv, hue, false);
}

/// A large square picker with the hue bar underneath it (Space menu).
fn color_picker_stacked(ui: &mut Ui, color: &mut PickerColor, width: f32) {
    let (r, _) = ui.allocate_exact_size(vec2(width, width + 22.0), Sense::hover());
    let sv = Rect::from_min_size(r.min, vec2(width, width));
    let hue = Rect::from_min_max(pos2(r.left(), r.bottom() - 14.0), r.max);
    hsv_picker(ui, color, sv, hue, true);
}

fn hsv_picker(ui: &mut Ui, color: &mut PickerColor, sv: Rect, hue: Rect, hue_across: bool) {
    let sv_resp = ui.interact(sv, ui.scope_id().with("picker-sv"), Sense::click_and_drag());
    if let Some(p) = sv_resp.interact_pointer_pos() {
        color.s = ((p.x - sv.left()) / sv.width()).clamp(0.0, 1.0);
        color.v = ((sv.bottom() - p.y) / sv.height()).clamp(0.0, 1.0);
    }
    let hue_resp = ui.interact(hue, ui.scope_id().with("picker-hue"), Sense::click_and_drag());
    if let Some(p) = hue_resp.interact_pointer_pos() {
        let t = if hue_across {
            (p.x - hue.left()) / hue.width()
        } else {
            (p.y - hue.top()) / hue.height()
        };
        color.h = t.clamp(0.0, 1.0);
    }
    let p = ui.painter();
    let big = sv.width() > 100.0;
    let radius = if big { 6 } else { 3 };
    let pure = Color32::from(PickerColor { s: 1.0, v: 1.0, ..*color });
    // Bilinear texture filtering mixes white to the hue across, then fades to black down.
    let texture = ui.ctx().load_texture_cached(
        "saturation/value gradient",
        sv_resp.id.with("gradient"),
        ColorImage::new([2, 2], vec![Color32::WHITE, pure, Color32::BLACK, Color32::BLACK]),
        TextureOptions::LINEAR,
    );
    // Map the rectangle to the four texel centers.
    let uv = Rect::from_min_max(pos2(0.25, 0.25), pos2(0.75, 0.75));
    p.add(egui::epaint::RectShape::filled(sv, radius, Color32::WHITE).with_texture(texture.id(), uv));
    p.rect_stroke(sv, radius, Stroke::new(1.0, LINE()), StrokeKind::Inside);
    let marker = pos2(sv.left() + color.s * sv.width(), sv.bottom() - color.v * sv.height());
    p.circle_stroke(marker, if big { 6.5 } else { 4.5 }, Stroke::new(1.0, Color32::BLACK));
    p.circle_stroke(marker, if big { 5.5 } else { 3.5 }, Stroke::new(1.5, Color32::WHITE));
    // hue strip
    let mut strip = egui::Mesh::default();
    let steps = 6;
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let c = Color32::from(PickerColor { h: t, s: 1.0, v: 1.0 });
        if hue_across {
            let x = hue.left() + t * hue.width();
            strip.colored_vertex(pos2(x, hue.top()), c);
            strip.colored_vertex(pos2(x, hue.bottom()), c);
        } else {
            let y = hue.top() + t * hue.height();
            strip.colored_vertex(pos2(hue.left(), y), c);
            strip.colored_vertex(pos2(hue.right(), y), c);
        }
        if i > 0 {
            let b = (i * 2) as u32;
            strip.add_triangle(b - 2, b - 1, b);
            strip.add_triangle(b - 1, b + 1, b);
        }
    }
    p.add(egui::Shape::mesh(strip));
    p.rect_stroke(hue, 0, Stroke::new(1.0, LINE()), StrokeKind::Inside);
    let hm = if hue_across {
        let hx = hue.left() + color.h * hue.width();
        Rect::from_min_max(pos2(hx - 2.0, hue.top() - 2.0), pos2(hx + 2.0, hue.bottom() + 2.0))
    } else {
        let hy = hue.top() + color.h * hue.height();
        Rect::from_min_max(pos2(hue.left() - 2.0, hy - 2.0), pos2(hue.right() + 2.0, hy + 2.0))
    };
    p.rect_stroke(hm.expand(1.0), 0, Stroke::new(1.0, Color32::BLACK), StrokeKind::Outside);
    p.rect_stroke(hm, 0, Stroke::new(1.0, Color32::WHITE), StrokeKind::Inside);
}

fn menu_item(ui: &mut Ui, label: &str, marked: bool) -> egui::Response {
    let (r, resp) =
        ui.allocate_exact_size(vec2(ui.available_width().max(150.0), 26.0), Sense::click());
    let p = ui.painter();
    if resp.hovered() {
        p.rect_filled(r, 3, ACC());
    }
    let color = if resp.hovered() { ACC_FG() } else { FG() };
    if marked {
        p.circle_filled(r.left_center() + vec2(10.0, 0.0), 2.5, color);
    }
    p.text(
        r.left_center() + vec2(22.0, 0.0),
        Align2::LEFT_CENTER,
        label,
        font(13.0, Weight::Regular),
        color,
    );
    resp
}

fn popup_frame() -> Frame {
    Frame::NONE
        .fill(BG2())
        .stroke(Stroke::new(1.0, LINE()))
        .corner_radius(3)
        .inner_margin(4)
        .shadow(egui::Shadow {
            offset: [0, 10],
            blur: 30,
            spread: 0,
            color: Color32::from_black_alpha(150),
        })
}

fn tag(p: &egui::Painter, right_center: Pos2, text: &str) {
    tag_colored(p, right_center, text, false);
}

fn tag_colored(p: &egui::Painter, right_center: Pos2, text: &str, accent: bool) {
    p.text(
        right_center,
        Align2::RIGHT_CENTER,
        text,
        font(12.0, Weight::Medium),
        if accent { ACC_TEXT() } else { FG3() },
    );
}

/// 3D Print › Size: a name and a number to drag or type, in `unit`. True when changed.
fn print_size_row(ui: &mut Ui, label: &str, value: &mut f32, unit: crate::print::Unit) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.set_height(CONTROL_H);
        ui.label(RichText::new(label).font(font(13.0, Weight::Regular)).color(FG2()));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let decimals = if unit == crate::print::Unit::Mm { 1 } else { 2 };
            let speed = (value.abs() * 0.005).max(0.01) as f64;
            changed = ui
                .add_sized(
                    [110.0, CONTROL_H - 2.0],
                    egui::DragValue::new(value).speed(speed).range(0.0..=1e6).fixed_decimals(decimals).suffix(format!(" {}", unit.name())),
                )
                .on_hover_text("Drag, or click and type")
                .changed();
        });
    });
    changed
}

fn note(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).font(font(12.0, Weight::Regular)).color(FG3())).wrap());
}

fn kv(ui: &mut Ui, key: &str, value: &str) {
    let key_font = font(13.0, Weight::Regular);
    let value_font = font(13.0, Weight::Medium);
    let key_width = ui
        .painter()
        .layout_no_wrap(key.to_owned(), key_font.clone(), FG2())
        .size()
        .x;
    let value_width = ui
        .painter()
        .layout_no_wrap(value.to_owned(), value_font.clone(), FG())
        .size()
        .x;
    let key_text = RichText::new(key).font(key_font).color(FG2());
    let value_text = RichText::new(value).font(value_font).color(FG());
    if key_width + value_width + ui.spacing().item_spacing.x > ui.available_width() {
        // Long counts and units wrap within the saved tray width.
        ui.label(key_text);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add(egui::Label::new(value_text).wrap());
        });
    } else {
        ui.horizontal(|ui| {
            ui.set_height(22.0);
            ui.label(key_text);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(value_text);
            });
        });
    }
}

/// A SubTool list line: name and size, highlighted when active, with an eye toggle on the
/// right. Returns (select, rename, toggle visibility).
fn subtool_row(ui: &mut Ui, row: &SubToolRow) -> (bool, bool, bool) {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click());
    let eye_rect = Rect::from_center_size(pos2(r.right() - 16.0, r.center().y), vec2(24.0, 24.0));
    let eye = ui.interact(eye_rect, Id::unique(("subtool-eye", row.id)), Sense::click());
    let p = ui.painter();
    p.rect_filled(
        r,
        4,
        if row.active {
            ACC_DIM()
        } else if resp.hovered() {
            BG4()
        } else {
            TILE()
        },
    );
    p.rect_stroke(
        r,
        4,
        Stroke::new(1.0, if row.active || row.transpose_selected { ACC() } else { LINE() }),
        StrokeKind::Inside,
    );
    let text = if row.visible || row.active { FG() } else { FG3() };
    let name_right = eye_rect.left() - if row.boolean == crate::boolean::BoolOp::Add { 3.0 } else { 20.0 };
    p.with_clip_rect(Rect::from_min_max(r.min, pos2(name_right, r.bottom()))).text(
        pos2(r.left() + 10.0, r.top() + 13.0),
        Align2::LEFT_CENTER,
        &row.name,
        font(13.0, if row.active { Weight::SemiBold } else { Weight::Medium }),
        text,
    );
    if row.boolean != crate::boolean::BoolOp::Add {
        p.text(
            pos2(eye_rect.left() - 6.0, r.top() + 13.0),
            Align2::RIGHT_CENTER,
            row.boolean.glyph(),
            FontId::proportional(14.0),
            ACC(),
        );
    }
    let detail = if !row.drawn {
        "stand-in did not fit on the GPU".to_string()
    } else if row.top > 0 {
        format!(
            "{} vertices · SDiv {} of {} · {} MB",
            crate::fmt_count(row.vertices),
            row.level,
            row.top,
            row.bytes / 1_000_000
        )
    } else {
        format!("{} vertices · {} MB", crate::fmt_count(row.vertices), row.bytes / 1_000_000)
    };
    p.text(
        pos2(r.left() + 10.0, r.bottom() - 12.0),
        Align2::LEFT_CENTER,
        detail,
        font(12.0, Weight::Regular),
        FG2(),
    );
    // Eye: an outline with a pupil, crossed out when hidden.
    let c = eye_rect.center();
    let color = if row.active {
        FG3()
    } else if eye.hovered() {
        FG()
    } else {
        FG2()
    };
    let pts: Vec<Pos2> = (0..=16)
        .map(|k| {
            let t = k as f32 / 16.0 * std::f32::consts::TAU;
            c + vec2(7.0 * t.cos(), 4.0 * t.sin())
        })
        .collect();
    p.add(egui::Shape::line(pts, Stroke::new(1.2, color)));
    p.circle_filled(c, 1.8, color);
    if !row.visible && !row.active {
        p.line_segment([c + vec2(-7.0, 6.0), c + vec2(7.0, -6.0)], Stroke::new(1.4, color));
    }
    let eye_clicked = eye.clicked() && !row.active;
    let eye = eye.on_hover_text(if row.active {
        "The active subtool is always shown"
    } else if row.visible {
        "Hide"
    } else {
        "Show"
    });
    let clicked = resp.clicked() && !eye.hovered();
    let rename = resp.double_clicked() && !eye.hovered()
        && !ui.input(|i| i.modifiers.command || i.modifiers.ctrl);
    (clicked && !rename, rename, eye_clicked)
}

/// ZBrush-style deformation slider: drag sets a value in -100..100 from the centre, release
/// returns it and the slider springs back to 0.
fn spring_slider(ui: &mut Ui, kind: Deform, drag: &mut Option<(Deform, f32)>) -> Option<f32> {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), CONTROL_H), Sense::drag());
    let value_at = |p: Pos2| ((p.x - r.center().x) / (r.width() * 0.5) * 100.0).clamp(-100.0, 100.0);
    let mut released = None;
    if resp.drag_started() || resp.dragged() {
        if let Some(p) = resp.interact_pointer_pos() {
            *drag = Some((kind, value_at(p).round()));
        }
    }
    if resp.drag_stopped() {
        if let Some((k, v)) = drag.take() {
            if k == kind {
                released = Some(v);
            }
        }
    }
    let value = match drag {
        Some((k, v)) if *k == kind => *v,
        _ => 0.0,
    };
    let p = ui.painter();
    p.rect_filled(r, 4, if resp.hovered() || value != 0.0 { BG4() } else { BG3() });
    p.rect_stroke(r, 4, Stroke::new(1.0, LINE()), StrokeKind::Inside);
    let cx = r.center().x;
    let x = cx + value / 100.0 * r.width() * 0.5;
    if value != 0.0 {
        p.rect_filled(
            Rect::from_x_y_ranges(cx.min(x)..=cx.max(x), r.y_range()),
            2,
            ACC_FILL(),
        );
    }
    p.vline(cx, r.y_range().shrink(4.0), Stroke::new(1.0, FG3()));
    p.text(
        pos2(r.left() + 6.0, r.center().y),
        Align2::LEFT_CENTER,
        kind.label(),
        font(13.0, Weight::Medium),
        FG(),
    );
    p.text(
        pos2(r.right() - 6.0, r.center().y),
        Align2::RIGHT_CENTER,
        format!("{value:+.0}"),
        font(13.0, Weight::SemiBold),
        if value != 0.0 { ACC_TEXT() } else { FG3() },
    );
    released
}

fn full_button(ui: &mut Ui, label: &str) -> egui::Response {
    ui.add_sized([ui.available_width(), CONTROL_H], egui::Button::new(label))
}

fn chevron(p: &egui::Painter, center: Pos2, open: bool, color: Color32) {
    let pts = if open {
        vec![
            center + vec2(-3.5, -2.0),
            center + vec2(0.0, 2.5),
            center + vec2(3.5, -2.0),
        ]
    } else {
        vec![
            center + vec2(-2.0, -3.5),
            center + vec2(2.5, 0.0),
            center + vec2(-2.0, 3.5),
        ]
    };
    p.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
}

/// 18px line icons, drawn with the painter so they tint with the button state.
fn glyph(p: &egui::Painter, c: Pos2, name: &str, color: Color32) {
    let s = Stroke::new(1.5, color);
    let line = |pts: &[Vec2]| p.add(egui::Shape::line(pts.iter().map(|v| c + *v).collect(), s));
    match name {
        "sculpt" => {
            line(&[
                vec2(-7.0, 5.0),
                vec2(-4.0, 3.0),
                vec2(-1.5, -4.0),
                vec2(0.0, -6.0),
                vec2(1.5, -4.0),
                vec2(4.0, 3.0),
                vec2(7.0, 5.0),
            ]);
        }
        "move" => {
            line(&[vec2(0.0, -7.0), vec2(0.0, 7.0)]);
            line(&[vec2(-7.0, 0.0), vec2(7.0, 0.0)]);
            line(&[vec2(-2.5, -4.5), vec2(0.0, -7.0), vec2(2.5, -4.5)]);
            line(&[vec2(-2.5, 4.5), vec2(0.0, 7.0), vec2(2.5, 4.5)]);
            line(&[vec2(-4.5, -2.5), vec2(-7.0, 0.0), vec2(-4.5, 2.5)]);
            line(&[vec2(4.5, -2.5), vec2(7.0, 0.0), vec2(4.5, 2.5)]);
        }
        "scale" => {
            p.rect_stroke(
                Rect::from_min_size(c + vec2(-7.0, -2.0), vec2(9.0, 9.0)),
                0,
                s,
                StrokeKind::Middle,
            );
            line(&[vec2(-1.0, -7.0), vec2(7.0, -7.0), vec2(7.0, 1.0)]);
            line(&[vec2(7.0, -7.0), vec2(1.0, -1.0)]);
        }
        "rotate" => {
            let pts: Vec<Vec2> = (0..20)
                .map(|i| {
                    let a = -2.2 + i as f32 / 19.0 * 5.2;
                    vec2(a.cos() * 6.0, a.sin() * 6.0)
                })
                .collect();
            line(&pts);
            line(&[vec2(1.0, -8.0), vec2(4.5, -4.5), vec2(0.5, -3.0)]);
        }
        "frame" => {
            for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                line(&[
                    vec2(sx * 7.0, sy * 3.0),
                    vec2(sx * 7.0, sy * 7.0),
                    vec2(sx * 3.0, sy * 7.0),
                ]);
            }
            p.circle_stroke(c, 2.5, s);
        }
        "persp" => {
            line(&[
                vec2(-7.0, 6.0),
                vec2(-4.0, -6.0),
                vec2(4.0, -6.0),
                vec2(7.0, 6.0),
                vec2(-7.0, 6.0),
            ]);
            line(&[vec2(-2.5, -6.0), vec2(-4.0, 6.0)]);
            line(&[vec2(2.5, -6.0), vec2(4.0, 6.0)]);
        }
        "floor" => {
            line(&[
                vec2(-7.0, 5.0),
                vec2(-3.0, -4.0),
                vec2(3.0, -4.0),
                vec2(7.0, 5.0),
                vec2(-7.0, 5.0),
            ]);
            line(&[vec2(-5.0, 0.5), vec2(5.0, 0.5)]);
            line(&[vec2(0.0, -4.0), vec2(0.0, 5.0)]);
        }
        "sym" => {
            for y in [-7.0, -3.0, 1.0, 5.0] {
                line(&[vec2(0.0, y), vec2(0.0, y + 2.0)]);
            }
            line(&[vec2(-2.0, -4.0), vec2(-6.0, 0.0), vec2(-2.0, 4.0)]);
            line(&[vec2(2.0, -4.0), vec2(6.0, 0.0), vec2(2.0, 4.0)]);
        }
        "local" => {
            p.circle_stroke(c, 6.0, s);
            p.circle_filled(c, 1.5, color);
        }
        "transp" => {
            p.rect_stroke(
                Rect::from_min_size(c + vec2(-7.0, -7.0), vec2(9.0, 9.0)),
                0,
                s,
                StrokeKind::Middle,
            );
            p.rect_stroke(
                Rect::from_min_size(c + vec2(-2.0, -2.0), vec2(9.0, 9.0)),
                0,
                Stroke::new(1.5, color.gamma_multiply(0.5)),
                StrokeKind::Middle,
            );
        }
        "ghost" => {
            let pts: Vec<Vec2> = (0..13)
                .map(|i| {
                    let a = std::f32::consts::PI + i as f32 / 12.0 * std::f32::consts::PI;
                    vec2(a.cos() * 5.0, a.sin() * 5.0 - 1.0)
                })
                .collect();
            line(&pts);
            line(&[
                vec2(-5.0, -1.0),
                vec2(-5.0, 7.0),
                vec2(-2.5, 5.0),
                vec2(0.0, 7.0),
                vec2(2.5, 5.0),
                vec2(5.0, 7.0),
                vec2(5.0, -1.0),
            ]);
        }
        "solo" => {
            p.circle_stroke(c, 4.0, s);
            p.circle_stroke(
                c + vec2(-5.5, -5.0),
                1.2,
                Stroke::new(1.0, color.gamma_multiply(0.4)),
            );
            p.circle_stroke(
                c + vec2(5.5, 5.0),
                1.2,
                Stroke::new(1.0, color.gamma_multiply(0.4)),
            );
        }
        "polyf" => {
            // A quad grid: the polyframe.
            p.rect_stroke(Rect::from_center_size(c, vec2(14.0, 12.0)), 0, s, StrokeKind::Middle);
            line(&[vec2(0.0, -6.0), vec2(0.0, 6.0)]);
            line(&[vec2(-7.0, 0.0), vec2(7.0, 0.0)]);
        }
        "detail" => {
            let wave = |dy: f32, amp: f32, col: Color32| {
                let pts: Vec<Pos2> = (0..15)
                    .map(|i| {
                        let x = i as f32 - 7.0;
                        c + vec2(x, (x / 2.2).sin() * amp + dy)
                    })
                    .collect();
                p.add(egui::Shape::line(pts, Stroke::new(1.5, col)));
            };
            wave(3.0, 2.5, color);
            wave(-3.0, 1.5, color.gamma_multiply(0.5));
        }
        "bpr" => {
            // A camera: body, lens and the viewfinder bump.
            line(&[vec2(-7.0, -3.0), vec2(7.0, -3.0), vec2(7.0, 6.0), vec2(-7.0, 6.0), vec2(-7.0, -3.0)]);
            line(&[vec2(-3.0, -3.0), vec2(-2.0, -6.0), vec2(2.0, -6.0), vec2(3.0, -3.0)]);
            p.circle_stroke(c + vec2(0.0, 1.5), 3.0, s);
        }
        "hide" => {
            let pts: Vec<Vec2> = (0..13)
                .map(|i| {
                    let t = i as f32 / 12.0;
                    let x = -7.0 + 14.0 * t;
                    vec2(x, -((1.0 - (x / 7.0).powi(2)).max(0.0)).sqrt() * 4.0)
                })
                .collect();
            line(&pts);
            let pts: Vec<Vec2> = pts.iter().map(|v| vec2(v.x, -v.y)).collect();
            line(&pts);
            line(&[vec2(-6.0, 6.0), vec2(6.0, -6.0)]);
        }
        "swap" => {
            let s = Stroke::new(1.2, color);
            p.line_segment([c + vec2(-4.0, -2.0), c + vec2(2.0, -2.0)], s);
            p.add(egui::Shape::line(
                vec![c + vec2(0.0, -4.0), c + vec2(2.0, -2.0), c + vec2(0.0, 0.0)],
                s,
            ));
            p.line_segment([c + vec2(4.0, 2.0), c + vec2(-2.0, 2.0)], s);
            p.add(egui::Shape::line(
                vec![c + vec2(0.0, 0.0), c + vec2(-2.0, 2.0), c + vec2(0.0, 4.0)],
                s,
            ));
        }
        _ => {}
    }
}

/// 34px icons for the left-shelf thumbnails that have no image yet.
fn glyph_large(p: &egui::Painter, c: Pos2, name: &str, color: Color32) {
    let s = Stroke::new(2.0, color);
    match name {
        "stroke" => {
            let pts: Vec<Pos2> = (0..40)
                .map(|i| {
                    let t = i as f32 / 39.0;
                    let x = -14.0 + 28.0 * t;
                    c + vec2(x, (t * 9.0).sin() * 6.0 * (1.0 - t * 0.5) + (t - 0.5) * 6.0)
                })
                .collect();
            p.add(egui::Shape::line(pts, s));
        }
        "alpha" => {
            let r = Rect::from_center_size(c, vec2(24.0, 24.0));
            p.rect_stroke(r, 2, Stroke::new(1.4, color), StrokeKind::Middle);
            for i in 0..6 {
                let t = i as f32 / 5.0;
                p.circle_filled(r.left_bottom() + vec2(24.0 * t, -24.0 * t), 1.0, color);
            }
        }
        "texture" => {
            let r = Rect::from_center_size(c, vec2(24.0, 24.0));
            p.rect_stroke(r, 2, Stroke::new(1.4, color), StrokeKind::Middle);
            let faint = Stroke::new(1.0, color.gamma_multiply(0.6));
            p.hline(r.x_range(), c.y - 4.0, faint);
            p.hline(r.x_range(), c.y + 4.0, faint);
            p.vline(c.x - 4.0, r.y_range(), faint);
            p.vline(c.x + 4.0, r.y_range(), faint);
        }
        _ => {}
    }
}

// ---------------------------------------------------------------- theme
pub fn theme(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    for (name, bytes) in [
        ("inter", &include_bytes!("../assets/fonts/Inter-Regular.ttf")[..]),
        ("inter-medium", &include_bytes!("../assets/fonts/Inter-Medium.ttf")[..]),
        ("inter-semibold", &include_bytes!("../assets/fonts/Inter-SemiBold.ttf")[..]),
    ] {
        fonts.font_data.insert(name.into(), std::sync::Arc::new(egui::FontData::from_static(bytes)));
    }
    let fallback = fonts.families.get(&egui::FontFamily::Proportional).cloned().unwrap_or_default();
    for (family, first) in [
        (egui::FontFamily::Proportional, "inter"),
        (egui::FontFamily::Name("medium".into()), "inter-medium"),
        (egui::FontFamily::Name("semibold".into()), "inter-semibold"),
    ] {
        let mut list = vec![first.to_string()];
        list.extend(fallback.iter().cloned());
        fonts.families.insert(family, list);
    }
    ctx.set_fonts(fonts);
    apply_style(ctx);
}

/// egui's own widgets in the current palette (again whenever the theme changes).
fn apply_style(ctx: &egui::Context) {
    let mut style = (*ctx.style_of(egui::Theme::Dark)).clone();
    style.visuals = egui::Visuals::dark();
    style.visuals.panel_fill = BG1();
    style.visuals.window_fill = BG2();
    style.visuals.extreme_bg_color = BG0();
    style.visuals.faint_bg_color = BG2();
    style.visuals.override_text_color = Some(FG());
    style.visuals.weak_text_color = Some(FG2());
    style.visuals.disabled_alpha = 0.6;
    style.visuals.selection.bg_fill = ACC_DIM();
    style.visuals.selection.stroke = Stroke::new(1.0, ACC());
    style.visuals.window_stroke = Stroke::new(1.0, LINE());
    style.visuals.window_corner_radius = CornerRadius::same(3);
    style.visuals.menu_corner_radius = CornerRadius::same(3);
    style.visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE2());
    style.visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, FG());
    for widget in [
        &mut style.visuals.widgets.inactive,
        &mut style.visuals.widgets.hovered,
        &mut style.visuals.widgets.active,
        &mut style.visuals.widgets.open,
    ] {
        widget.corner_radius = CornerRadius::same(4);
        widget.bg_stroke = Stroke::new(1.0, LINE());
        widget.fg_stroke = Stroke::new(1.0, FG());
        widget.expansion = 0.0;
    }
    style.visuals.widgets.inactive.bg_fill = BG3();
    style.visuals.widgets.inactive.weak_bg_fill = BG3();
    style.visuals.widgets.hovered.bg_fill = BG4();
    style.visuals.widgets.hovered.weak_bg_fill = BG4();
    style.visuals.widgets.active.bg_fill = ACC_DIM();
    style.visuals.widgets.active.weak_bg_fill = ACC_DIM();
    style.visuals.widgets.open.bg_fill = BG4();
    style.visuals.widgets.open.weak_bg_fill = BG4();
    style.spacing.item_spacing = vec2(3.0, 3.0);
    style.spacing.button_padding = vec2(10.0, 4.0);
    style.spacing.interact_size = vec2(24.0, 24.0);
    style.spacing.icon_width = 16.0;
    style.spacing.icon_width_inner = 10.0;
    style.spacing.icon_spacing = 7.0;
    style.spacing.menu_margin = Margin::same(3);
    style.spacing.scroll = egui::style::ScrollStyle::thin();
    style
        .text_styles
        .insert(egui::TextStyle::Body, FontId::proportional(13.0));
    style
        .text_styles
        .insert(egui::TextStyle::Button, font(13.0, Weight::Medium));
    style
        .text_styles
        .insert(egui::TextStyle::Small, FontId::proportional(12.0));
    style
        .text_styles
        .insert(egui::TextStyle::Monospace, FontId::monospace(12.0));
    ctx.set_theme(egui::Theme::Dark);
    ctx.set_style_of(egui::Theme::Dark, style);
}

// ---------------------------------------------------------------- tests
#[cfg(test)]
mod tests {
    use super::*;

    fn test_workspace(name: &str) -> (Workspace, egui::Context) {
        let mut workspace = Workspace::new();
        workspace.layout = DockLayout::default();
        workspace.saved = workspace.layout.encode();
        workspace.persistence_path =
            std::env::temp_dir().join(format!("klay-test-{}-{name}.layout", std::process::id()));
        // The same layout on every computer, whatever slicers it has.
        workspace.slicers = Some(Vec::new());
        let ctx = egui::Context::default();
        theme(&ctx);
        (workspace, ctx)
    }

    fn row(name: &str, active: bool) -> SubToolRow {
        SubToolRow {
            id: u64::from(!active),
            boolean: Default::default(),
            name: name.to_string(),
            folder: String::new(),
            transpose_selected: false,
            visible: true,
            active,
            vertices: 240002,
            level: 0,
            top: 0,
            bytes: 23_000_000,
            drawn: true,
        }
    }

    fn frame(
        workspace: &mut Workspace,
        ctx: &egui::Context,
        size: Vec2,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        frame_with(workspace, ctx, size, events, &[row("Sphere 1", true)])
    }

    fn frame_with(
        workspace: &mut Workspace,
        ctx: &egui::Context,
        size: Vec2,
        events: Vec<egui::Event>,
        subtools: &[SubToolRow],
    ) -> egui::FullOutput {
        let mut primitive = crate::primitive::Settings::default();
        frame_full(workspace, ctx, size, events, subtools, &mut primitive).0
    }

    fn frame_full(
        workspace: &mut Workspace,
        ctx: &egui::Context,
        size: Vec2,
        events: Vec<egui::Event>,
        subtools: &[SubToolRow],
        primitive: &mut crate::primitive::Settings,
    ) -> (egui::FullOutput, Actions) {
        let mut brush = Brush::default();
        let mut actions = Actions::default();
        let mut budget = 20_000_000usize;
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                events,
                focused: true,
                ..Default::default()
            },
            |ui| {
                actions = workspace.show(
                    ui,
                    &mut Model {
                        brush: &mut brush,
                        primitive,
                        status: "",
                        can_undo: false,
                        can_redo: false,
                        history_bytes: 0,
                        vertices: 240002,
                        triangles: 480000,
                        chunks: 128,
                        level: 0,
                        levels: &[240002],
                        next_level_vertices: 960002,
                        vertex_budget: &mut budget,
                        levels_bytes: 0,
                        gpu_level_bytes: 0,
                        fps: 60.0,
                        frame_ms: 16.7,
                        stroke_ms: 0.0,
                        upload_ms: 0.0,
                        render_ms: 0.0,
                        adapter: "Test adapter",
                        drawn: None,
                        points_supported: true,
                        axes: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                        subtools,
                        selection_sets: &[],
                        parked_bytes: 0,
                        stand_in_bytes: 0,
                        project_path: &mut String::from("untitled.klay"),
                        morph_level: None,
                        layers: Vec::new(),
                        undo_names: &[],
                        redo_names: Vec::new(),
                        groups: 1,
                        hidden: 0,
                        creases: 0,
                        frozen_levels: 0,
                        polyframe_supported: true,
                        wedge: &mut crate::wedge::Settings::default(),
                        wedge_on: false,
                        wedge_refusal: None,
                        wedge_estimate: 75_000,
                        print_extent: Some(glam::Vec3::splat(2.0)),
                        print_report: None,
                        print_stale: false,
                        tablet: "UGTABLET 15.6 inch PenDisplay Pen (0)",
                        tablet_on: true,
                        pressure: Some(0.42),
                    },
                );
            },
        );
        out.textures_delta.clear(); // Headless tests inspect shapes, without a GPU compositor.
        (out, actions)
    }

    fn pointer(pos: Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn text_position(output: &egui::FullOutput, text: &str) -> Pos2 {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(shape) if same_text(&shape.galley.job.text, text) => Some(shape.pos),
                _ => None,
            })
            .unwrap_or_else(|| panic!("text {text:?} was not rendered"))
    }

    /// Section titles render in capitals; tests name them as written.
    pub(crate) fn same_text(shown: &str, text: &str) -> bool {
        shown == text || shown == text.to_uppercase()
    }

    fn text_count(output: &egui::FullOutput, text: &str) -> usize {
        output
            .shapes
            .iter()
            .filter(|shape| matches!(&shape.shape, egui::Shape::Text(s) if same_text(&s.galley.job.text, text)))
            .count()
    }

    fn click(workspace: &mut Workspace, ctx: &Context, size: Vec2, pos: Pos2) -> egui::FullOutput {
        frame(workspace, ctx, size, vec![egui::Event::PointerMoved(pos)]);
        frame(workspace, ctx, size, vec![pointer(pos, true)]);
        frame(workspace, ctx, size, vec![pointer(pos, false)])
    }

    #[test]
    fn document_export_buttons_raise_their_actions() {
        let (mut workspace, ctx) = test_workspace("document-export");
        // Tall enough for the whole Document dropdown, Export near its foot included.
        let size = vec2(1600.0, 1800.0);
        let subtools = [row("Sphere 1", true)];
        let mut primitive = crate::primitive::Settings::default();
        let mut run = |ws: &mut Workspace, events: Vec<egui::Event>| frame_full(ws, &ctx, size, events, &subtools, &mut primitive);
        // Click `label` in the Document dropdown (`docked` false), or in the SubTool section
        // of the docked right panel, which shows the same labels further right.
        let mut press = |ws: &mut Workspace, docked: bool, label: &str| -> Actions {
            ws.open_menu("Document");
            run(ws, vec![]);
            let (out, _) = run(ws, vec![]);
            let xs: Vec<Pos2> = out
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(t) if same_text(&t.galley.job.text, label) => Some(t.pos),
                    _ => None,
                })
                .collect();
            let pos = if docked { xs.iter().copied().max_by(|a, b| a.x.total_cmp(&b.x)) } else { xs.iter().copied().min_by(|a, b| a.x.total_cmp(&b.x)) };
            let pos = pos.unwrap_or_else(|| panic!("text {label:?} was not rendered"));
            run(ws, vec![egui::Event::PointerMoved(pos)]);
            run(ws, vec![pointer(pos, true)]);
            run(ws, vec![pointer(pos, false)]).1
        };
        assert!(press(&mut workspace, false, "Export glTF").export_gltf);
        assert!(press(&mut workspace, false, "Export STL").export_stl);
        assert!(press(&mut workspace, false, "Export OBJ").export);
        assert!(workspace.gltf_per_group);
        press(&mut workspace, false, "glTF: Polygroups");
        assert!(!workspace.gltf_per_group);
        let a = press(&mut workspace, true, "Export glTF");
        assert!(a.export_subtool_gltf && !a.export_gltf);
        assert!(press(&mut workspace, true, "Export OBJ").export_subtool);
        // Document › Inca: Send to Inca, Update in Inca only once linked, the level choice.
        assert!(press(&mut workspace, false, "Send to Inca").send_inca);
        assert!(!press(&mut workspace, false, "Update in Inca").update_inca, "nothing linked yet");
        workspace.inca_can_update = true;
        assert!(press(&mut workspace, false, "Update in Inca").update_inca);
        assert!(!workspace.inca_shown);
        press(&mut workspace, false, "Shown level");
        assert!(workspace.inca_shown);
        press(&mut workspace, false, "Visible subtools");
        assert!(workspace.inca_visible);
    }

    #[test]
    fn print_palette_buttons_raise_their_actions_and_sizes_follow_the_scale() {
        let (mut workspace, ctx) = test_workspace("print");
        workspace.slicers = Some(vec![crate::print::Slicer { id: "test.desktop".into(), name: "TestSlicer".into(), exec: "true %F".into() }]);
        let size = vec2(1600.0, 1000.0);
        let subtools = [row("Sphere 1", true)];
        let mut primitive = crate::primitive::Settings::default();
        let mut run = |ws: &mut Workspace, events: Vec<egui::Event>| frame_full(ws, &ctx, size, events, &subtools, &mut primitive);
        // Click the text `label` in the 3D Print dropdown (which closes on a click): the
        // dropdown as it was, and the actions of the click.
        let mut press = |ws: &mut Workspace, label: &str| -> (egui::FullOutput, Actions) {
            ws.open_menu("3D Print");
            run(ws, vec![]);
            let (out, _) = run(ws, vec![]);
            let pos = text_position(&out, label);
            run(ws, vec![egui::Event::PointerMoved(pos)]);
            run(ws, vec![pointer(pos, true)]);
            (out, run(ws, vec![pointer(pos, false)]).1)
        };
        let (out, a) = press(&mut workspace, "Export STL");
        assert!(a.export_stl);
        // The test model is 2 units across at 25 mm a unit.
        // (The number and the unit are drawn apart.)
        assert_eq!(text_count(&out, "50.0"), 3, "width, depth and height");
        assert_eq!(text_count(&out, "25.0"), 1, "1 unit");
        // With the bridge built in, Send to Strata is the top choice: above every other
        // section and button. Without it, there is no Strata section at all.
        if cfg!(feature = "strata") {
            let strata = text_position(&out, "Send to Strata");
            for other in ["Update in Strata", "Visible subtools", "Width", "Export STL", "Send to TestSlicer", "Check Mesh"] {
                assert!(text_position(&out, other).y > strata.y, "Send to Strata against {other}");
            }
        } else {
            for absent in ["Send to Strata", "Update in Strata", "Visible subtools", "STRATA"] {
                assert_eq!(text_count(&out, absent), 0, "{absent} without the strata feature");
            }
        }
        assert!(press(&mut workspace, "Send to TestSlicer").1.send_slicer);
        if cfg!(feature = "strata") {
            assert!(press(&mut workspace,"Send to Strata").1.send_strata);
            workspace.strata_can_update=true;
            assert!(press(&mut workspace,"Update in Strata").1.update_strata);
        }
        assert!(press(&mut workspace, "Check Mesh").1.print_check);
        press(&mut workspace, "cm");
        assert_eq!(workspace.layout.print.unit, crate::print::Unit::Cm);
        let (out, _) = press(&mut workspace, "Check Mesh");
        assert_eq!(text_count(&out, "5.00"), 3);
        press(&mut workspace, "Custom");
        assert_eq!(workspace.layout.print.slicer, crate::print::CUSTOM);
        // Kept with the workspace.
        workspace.layout.print.command = "my-slicer --open {file}".into();
        let back = DockLayout::decode(&workspace.layout.encode());
        assert_eq!(back.print, workspace.layout.print);
        assert_eq!(workspace.chosen_slicer().unwrap().1, "my-slicer --open {file}");
        let _ = std::fs::remove_file(&workspace.persistence_path);
    }

    #[test]
    fn both_logo_and_wordmark_open_the_same_about_modal() {
        for (tag, wordmark) in [("about-logo", false), ("about-wordmark", true)] {
            let (mut workspace, ctx) = test_workspace(tag);
            let size = vec2(1600.0, 1000.0);
            let output = frame(&mut workspace, &ctx, size, vec![]);
            let pos = if wordmark {
                text_position(&output, "Klay") + vec2(3.0, 3.0)
            } else {
                pos2(18.0, MENUBAR_H * 0.5)
            };
            click(&mut workspace, &ctx, size, pos);
            assert!(workspace.about_open);
            frame(&mut workspace, &ctx, size, vec![]);
            let output = frame(&mut workspace, &ctx, size, vec![]);
            assert_eq!(text_count(&output, "About Klay"), 1);
            assert_eq!(text_count(&output, &format!("Version {}", crate::branding::VERSION)), 1);
            assert_eq!(text_count(&output, "Built with Rust"), 1);
            assert_eq!(text_count(&output, "GitHub repository"), 1);
            assert_eq!(text_count(&output, "Made with love by Ozzy ♥"), 1);
            assert_eq!(text_count(&output, "Found a bug? Have a request?"), 1);
            assert_eq!(text_count(&output, crate::branding::CONTACT), 1);
            assert_eq!(text_count(&output, "Close"), 1);
        }
    }

    #[test]
    fn about_closes_with_button_escape_or_backdrop_without_activating_a_palette() {
        let size = vec2(960.0, 640.0);
        for method in ["close", "escape", "backdrop"] {
            let (mut workspace, ctx) = test_workspace(method);
            workspace.about_open = true;
            frame(&mut workspace, &ctx, size, vec![]);
            frame(&mut workspace, &ctx, size, vec![]);
            let output = frame(&mut workspace, &ctx, size, vec![]);
            match method {
                "close" => {
                    let pos = text_position(&output, "Close") + vec2(3.0, 3.0);
                    click(&mut workspace, &ctx, size, pos);
                }
                "escape" => {
                    frame(&mut workspace, &ctx, size, vec![egui::Event::Key {
                        key: egui::Key::Escape,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    }]);
                }
                _ => {
                    let pos = text_position(&output, "Alpha") + vec2(3.0, 3.0);
                    click(&mut workspace, &ctx, size, pos);
                    assert_eq!(workspace.dropdown, None);
                }
            }
            assert!(!workspace.about_open, "{method} did not close the modal");
        }
    }

    #[test]
    fn about_repository_link_opens_the_package_repository() {
        let (mut workspace, ctx) = test_workspace("about-repository");
        let size = vec2(1600.0, 1000.0);
        workspace.about_open = true;
        frame(&mut workspace, &ctx, size, vec![]);
        frame(&mut workspace, &ctx, size, vec![]);
        let output = frame(&mut workspace, &ctx, size, vec![]);
        let pos = text_position(&output, "GitHub repository") + vec2(3.0, 3.0);
        let output = click(&mut workspace, &ctx, size, pos);
        assert!(output.platform_output.commands.iter().any(|command| {
            matches!(command, egui::OutputCommand::OpenUrl(url) if url.url == "https://github.com/ozzy-apps/klay")
        }));
        assert!(workspace.about_open);
    }

    #[test]
    fn shelf_and_stroke_palette_switch_a_brush_between_freehand_and_curve() {
        let (mut workspace, ctx) = test_workspace("curve-mode");
        let size = vec2(1600.0, 1000.0);
        // Zipper, Stitch and Rake start in Curve mode; the test model's brush is Draw.
        assert!(workspace.curve_kinds.contains(&BrushKind::Zipper));
        let output = frame(&mut workspace, &ctx, size, vec![]);
        // The left shelf names the current brush's stroke; a click switches it.
        let shelf = text_position(&output, "Freehand");
        click(&mut workspace, &ctx, size, shelf + vec2(6.0, 4.0));
        assert!(workspace.curve_kinds.contains(&BrushKind::Draw));
        // Stroke › Curve switches it back.
        let output = frame(&mut workspace, &ctx, size, vec![]);
        click(&mut workspace, &ctx, size, text_position(&output, "Stroke") + vec2(6.0, 4.0));
        frame(&mut workspace, &ctx, size, vec![]);
        let output = frame(&mut workspace, &ctx, size, vec![]);
        assert!(text_count(&output, "Curve smooth") == 1, "the Curve section is open");
        click(&mut workspace, &ctx, size, text_position(&output, "Freehand") + vec2(6.0, 4.0));
        assert!(!workspace.curve_kinds.contains(&BrushKind::Draw));
        assert!(workspace.curve_kinds.contains(&BrushKind::Zipper));
    }

    #[test]
    fn the_job_banner_names_the_operation_and_its_button_raises_cancel() {
        let (mut workspace, ctx) = test_workspace("job-banner");
        let size = vec2(1600.0, 1000.0);
        let subtools = [row("Sphere 1", true)];
        let mut primitive = crate::primitive::Settings::default();
        let mut run = |ws: &mut Workspace, events: Vec<egui::Event>| frame_full(ws, &ctx, size, events, &subtools, &mut primitive);
        let (output, _) = run(&mut workspace, vec![]);
        let cancels = text_count(&output, "Cancel");
        assert_eq!(text_count(&output, "ZRemesher…"), 0);
        workspace.job = Some(JobNotice { name: "ZRemesher".into(), secs: 2.4, stop: false });
        // A new egui area spends its first frame in an invisible sizing pass.
        run(&mut workspace, vec![]);
        let (output, _) = run(&mut workspace, vec![]);
        assert_eq!(text_count(&output, "ZRemesher…"), 1);
        assert_eq!(text_count(&output, "Cancel"), cancels + 1);
        let pos = text_position(&output, "Cancel");
        assert!(workspace.canvas.contains(pos) && pos.y < workspace.canvas.top() + 60.0, "over the top of the canvas at {pos:?}");
        run(&mut workspace, vec![egui::Event::PointerMoved(pos)]);
        run(&mut workspace, vec![pointer(pos, true)]);
        let (_, actions) = run(&mut workspace, vec![pointer(pos, false)]);
        assert!(actions.cancel_job, "the button raises Cancel");
        // A simulation shows Stop instead, and the line goes with the job.
        workspace.job = Some(JobNotice { name: "Simulation".into(), secs: 0.5, stop: true });
        run(&mut workspace, vec![]);
        let (output, _) = run(&mut workspace, vec![]);
        assert_eq!(text_count(&output, "Simulation…"), 1);
        assert_eq!(text_count(&output, "Cancel"), cancels);
        assert!(text_count(&output, "Stop") >= 1);
        workspace.job = None;
        let (output, _) = run(&mut workspace, vec![]);
        assert_eq!(text_count(&output, "Simulation…"), 0);
    }

    #[test]
    fn quick_menu_shows_while_open_and_closes_on_a_press_elsewhere() {
        let (mut workspace, ctx) = test_workspace("quick-menu");
        let size = vec2(1600.0, 1000.0);
        let output = frame(&mut workspace, &ctx, size, vec![]);
        // Before: the shelf's (and the Tablet pressure section's Z Intensity toggle).
        let (size_before, z_before) = (text_count(&output, "Draw Size"), text_count(&output, "Z Intensity"));
        workspace.open_quick_menu(pos2(800.0, 500.0), false);
        // A new egui area spends its first frame in an invisible sizing pass.
        frame(&mut workspace, &ctx, size, vec![]);
        let output = frame(&mut workspace, &ctx, size, vec![]);
        assert_eq!(text_count(&output, "Draw Size"), size_before + 1);
        assert_eq!(text_count(&output, "Z Intensity"), z_before + 1);
        // A press far from the menu closes it; a held (Space) menu ignores that.
        frame(&mut workspace, &ctx, size, vec![pointer(pos2(400.0, 900.0), true)]);
        frame(&mut workspace, &ctx, size, vec![pointer(pos2(400.0, 900.0), false)]);
        assert!(workspace.quick_menu.is_none());
        workspace.open_quick_menu(pos2(800.0, 500.0), true);
        frame(&mut workspace, &ctx, size, vec![pointer(pos2(400.0, 900.0), true)]);
        assert!(workspace.quick_menu.is_some());
    }

    #[test]
    fn zmodeler_menu_lists_the_actions_of_what_is_hovered_and_picks_one() {
        use crate::zmodeler::{EdgeAction, Hover, PointAction, PolyAction};
        let (mut workspace, ctx) = test_workspace("zm-menu");
        let size = vec2(1600.0, 1000.0);
        workspace.open_zm_menu(pos2(800.0, 500.0), Hover::Poly(0));
        frame(&mut workspace, &ctx, size, vec![]);
        let output = frame(&mut workspace, &ctx, size, vec![]);
        assert_eq!(text_count(&output, "Polygon Actions"), 1);
        assert_eq!(text_count(&output, "Polyloop"), 1, "the targets too");
        // A click on Bevel picks it and closes the menu.
        let at = text_position(&output, "Bevel");
        click(&mut workspace, &ctx, size, at);
        assert_eq!(workspace.zm_poly, PolyAction::Bevel);
        assert!(workspace.zm_menu.is_none());
        // Edges and points list their own; a press elsewhere closes the menu.
        workspace.open_zm_menu(pos2(800.0, 500.0), Hover::Edge(0, 1));
        frame(&mut workspace, &ctx, size, vec![]);
        let output = frame(&mut workspace, &ctx, size, vec![]);
        assert_eq!(text_count(&output, "Edge Actions"), 1);
        let at = text_position(&output, "Bridge");
        click(&mut workspace, &ctx, size, at);
        assert_eq!(workspace.zm_edge, EdgeAction::Bridge);
        workspace.open_zm_menu(pos2(800.0, 500.0), Hover::Point(0));
        frame(&mut workspace, &ctx, size, vec![]);
        let output = frame(&mut workspace, &ctx, size, vec![]);
        assert_eq!(text_count(&output, "Point Actions"), 1);
        let at = text_position(&output, "Bevel");
        click(&mut workspace, &ctx, size, at);
        assert_eq!(workspace.zm_point, PointAction::Bevel);
        workspace.open_zm_menu(pos2(800.0, 500.0), Hover::Point(0));
        frame(&mut workspace, &ctx, size, vec![]);
        frame(&mut workspace, &ctx, size, vec![]);
        click(&mut workspace, &ctx, size, pos2(400.0, 900.0));
        assert!(workspace.zm_menu.is_none());
    }

    /// Centre of the ◉ dock button of the first palette in the left tray.
    const FIRST_DOCK_BUTTON: Pos2 = pos2(12.0, MENUBAR_H + SHELF_H + HEADER_H * 0.5);

    #[test]
    fn pen_style_drag_scrolls_a_tray_without_starting_docking() {
        let (mut workspace, ctx) = test_workspace("scroll");
        let size = vec2(1600.0, 1000.0);
        // Dock everything on the left so the tray overflows.
        for id in PaletteId::ALL {
            workspace
                .layout
                .move_palette(id, Place::Tray(Side::Left), None);
            workspace.layout.palette_mut(id).open = true;
        }
        let output = frame(&mut workspace, &ctx, size, vec![]);
        let before = text_position(&output, "Shortcuts").y;
        let start = pos2(259.0, 700.0);
        frame(
            &mut workspace,
            &ctx,
            size,
            vec![egui::Event::PointerMoved(start)],
        );
        frame(&mut workspace, &ctx, size, vec![pointer(start, true)]);
        for dy in [30.0, 70.0, 120.0, 180.0, 240.0] {
            frame(
                &mut workspace,
                &ctx,
                size,
                vec![egui::Event::PointerMoved(start - vec2(0.0, dy))],
            );
        }
        let end = start - vec2(0.0, 240.0);
        let output = frame(&mut workspace, &ctx, size, vec![pointer(end, false)]);
        assert!(text_position(&output, "Shortcuts").y < before - 100.0);
        assert!(!egui::DragAndDrop::has_any_payload(&ctx));
        let _ = std::fs::remove_file(&workspace.persistence_path);
    }

    #[test]
    fn rendered_workspace_preserves_canvas_at_supported_window_sizes() {
        let (mut workspace, ctx) = test_workspace("sizes");
        for size in [
            vec2(1600.0, 1000.0),
            vec2(1280.0, 800.0),
            vec2(960.0, 640.0),
        ] {
            frame(&mut workspace, &ctx, size, vec![]);
            assert!(
                workspace.canvas.width() >= 250.0,
                "canvas too narrow at {size:?}: {:?}",
                workspace.canvas
            );
            assert!(
                workspace.canvas.height() >= 300.0,
                "canvas too short at {size:?}: {:?}",
                workspace.canvas
            );
            for p in &mut workspace.layout.palettes {
                p.open = true;
            }
            frame(&mut workspace, &ctx, size, vec![]);
            assert!(workspace.canvas.height() >= 180.0);
            workspace.focus = true;
            frame(&mut workspace, &ctx, size, vec![]);
            assert!(workspace.canvas.width() >= size.x - 2.0);
            workspace.focus = false;
            workspace.layout = DockLayout::default();
        }
        let _ = std::fs::remove_file(&workspace.persistence_path);
    }

    #[test]
    fn pointer_click_on_a_palette_title_collapses_it() {
        let (mut workspace, ctx) = test_workspace("collapse");
        let size = vec2(1600.0, 1000.0);
        let pos = pos2(80.0, FIRST_DOCK_BUTTON.y);
        frame(&mut workspace, &ctx, size, vec![]);
        assert!(workspace.layout.palette(PaletteId::Brush).open);
        frame(
            &mut workspace,
            &ctx,
            size,
            vec![egui::Event::PointerMoved(pos)],
        );
        frame(&mut workspace, &ctx, size, vec![pointer(pos, true)]);
        frame(&mut workspace, &ctx, size, vec![pointer(pos, false)]);
        frame(&mut workspace, &ctx, size, vec![]);
        assert!(!workspace.layout.palette(PaletteId::Brush).open);
        let _ = std::fs::remove_file(&workspace.persistence_path);
    }

    #[test]
    fn pointer_drag_of_the_dock_button_docks_to_all_four_canvas_edges() {
        for side in Side::ALL {
            let (mut workspace, ctx) = test_workspace(side.name());
            let size = vec2(1600.0, 1000.0);
            let start = FIRST_DOCK_BUTTON;
            frame(&mut workspace, &ctx, size, vec![]);
            frame(
                &mut workspace,
                &ctx,
                size,
                vec![egui::Event::PointerMoved(start)],
            );
            frame(&mut workspace, &ctx, size, vec![pointer(start, true)]);
            frame(
                &mut workspace,
                &ctx,
                size,
                vec![egui::Event::PointerMoved(start + vec2(40.0, 20.0))],
            );
            assert!(
                egui::DragAndDrop::has_payload_of_type::<PaletteId>(&ctx),
                "no payload for {side:?}"
            );
            let c = workspace.canvas;
            let target = match side {
                Side::Top => c.center_top() + vec2(0.0, 20.0),
                Side::Bottom => c.center_bottom() - vec2(0.0, 20.0),
                Side::Left => c.left_center() + vec2(20.0, 0.0),
                Side::Right => c.right_center() - vec2(20.0, 0.0),
            };
            frame(
                &mut workspace,
                &ctx,
                size,
                vec![egui::Event::PointerMoved(target)],
            );
            frame(&mut workspace, &ctx, size, vec![pointer(target, false)]);
            assert_eq!(
                workspace.layout.palette(PaletteId::Brush).place,
                Place::Tray(side),
                "drop on {side:?}"
            );
            assert!(!egui::DragAndDrop::has_any_payload(&ctx));
            let _ = std::fs::remove_file(&workspace.persistence_path);
        }
    }

    #[test]
    fn palettes_move_to_every_place_and_reorder_without_duplicates() {
        let mut layout = DockLayout::default();
        layout.left_tray = false;
        for side in Side::ALL {
            layout.move_palette(PaletteId::Brush, Place::Tray(side), None);
            assert_eq!(
                layout
                    .palettes
                    .iter()
                    .filter(|p| p.id == PaletteId::Brush)
                    .count(),
                1
            );
            assert_eq!(layout.palette(PaletteId::Brush).place, Place::Tray(side));
        }
        assert!(layout.left_tray, "docking into a closed tray opens it");
        layout.move_palette(
            PaletteId::Brush,
            Place::Tray(Side::Right),
            Some(PaletteId::Mesh),
        );
        let brush = layout
            .palettes
            .iter()
            .position(|p| p.id == PaletteId::Brush)
            .unwrap();
        assert_eq!(layout.palettes[brush + 1].id, PaletteId::Mesh);
        layout.move_palette(PaletteId::Brush, Place::Menu, None);
        assert_eq!(layout.palette(PaletteId::Brush).place, Place::Menu);
        assert!(
            layout
                .in_tray(Side::Right)
                .iter()
                .all(|p| p.id != PaletteId::Brush)
        );
        assert_eq!(layout.palettes.len(), PaletteId::ALL.len());
    }

    #[test]
    fn layout_roundtrip_preserves_order_collapse_sections_and_trays() {
        let mut layout = DockLayout::default();
        layout.move_palette(
            PaletteId::View,
            Place::Tray(Side::Bottom),
            Some(PaletteId::Performance),
        );
        layout.palettes[0].open = false;
        layout.sections.insert("Brush/mods".to_string(), false);
        layout.right_tray = false;
        layout.tray_width = 300.0;
        assert_eq!(DockLayout::decode(&layout.encode()), layout);
        // The canvas border width comes back; a workspace from before it had none gets
        // the default.
        layout.document.inset = 64.0;
        assert_eq!(DockLayout::decode(&layout.encode()).document.inset, 64.0);
        let old = DockLayout::decode("document|24,25,28|0.200|0.500|1.000|12,13,14\n");
        assert_eq!(old.document.inset, FRAME_INSET);
        assert_eq!(old.document.border, [12, 13, 14]);
        // Interface scale, theme, custom themes and shelf order come back too.
        layout.ui_scale = 1.25;
        layout.theme = "Mine".into();
        layout.custom_themes.push(ThemeSpec::new("Mine", [10, 20, 30], [200, 210, 220], [90, 160, 240]));
        layout.shelves[ShelfSide::Right as usize].swap(0, 2);
        layout.shelves[ShelfSide::Right as usize].remove(5);
        layout.shelves[ShelfSide::Bottom as usize] = vec!["brush:Clay".into(), "sep".into(), "cmd:divide".into(), "slider:z".into()];
        let back = DockLayout::decode(&layout.encode());
        assert_eq!(back, layout);
        assert_eq!(back.current_theme().accent, [90, 160, 240]);
        // Workspaces from 0.23–0.24 kept groups, hidden items and My shelf: they open as
        // item lists, hidden ones left off.
        let old = DockLayout::decode("topshelf|toggles,-modes,rgb,zadd,size,custom\nrightshelf|persp,frame,-local,floor\nmyshelf|brush:Clay;cmd:frame\n");
        let top = &old.shelves[ShelfSide::Top as usize];
        assert_eq!(&top[..3], &["toggle:sculptris", "toggle:live-boolean", "sep"]);
        assert!(!top.iter().any(|s| s.starts_with("mode:")));
        assert!(top.contains(&"brush:Clay".to_string()) && top.ends_with(&["space".to_string(), "cmd:undo".to_string(), "cmd:redo".to_string()]));
        assert_eq!(old.shelves[ShelfSide::Right as usize], vec!["toggle:persp", "cmd:frame", "toggle:floor"]);
        assert_eq!(old.shelves[ShelfSide::Left as usize], shelves::default_items(ShelfSide::Left));
    }

    #[test]
    fn themes_derive_readable_palettes_and_klay_dark_is_exact() {
        let luma = |c: Color32| 0.2126 * c.r() as f32 + 0.7152 * c.g() as f32 + 0.0722 * c.b() as f32;
        assert_eq!(ThemeSpec::presets()[0].palette(), KLAY_DARK);
        for t in ThemeSpec::presets() {
            let p = t.palette();
            // Body text and secondary text stand well clear of the panels; accent text
            // on an accent fill is readable.
            assert!((luma(p.fg) - luma(p.bg1)).abs() > 120.0, "{}", t.name);
            assert!((luma(p.fg2) - luma(p.bg1)).abs() > 80.0, "{}", t.name);
            assert!((luma(p.acc_fg) - luma(p.acc)).abs() > 70.0, "{}", t.name);
            // Buttons and hover differ from the panel, in the same direction.
            assert!((luma(p.bg3) - luma(p.bg1)).abs() > 8.0 && (luma(p.bg4) - luma(p.bg1)).abs() > (luma(p.bg3) - luma(p.bg1)).abs(), "{}", t.name);
        }
        let names: Vec<String> = ThemeSpec::presets().into_iter().map(|t| t.name).collect();
        let mut unique = names.clone();
        unique.dedup();
        assert_eq!(names.len(), unique.len());
    }

    #[test]
    fn customize_mode_moves_shelf_items_and_the_canvas_takes_them_off() {
        let (mut workspace, ctx) = test_workspace("customize");
        let size = vec2(1600.0, 1000.0);
        workspace.customize = true;
        frame(&mut workspace, &ctx, size, vec![]);
        let output = frame(&mut workspace, &ctx, size, vec![]);
        let from = text_position(&output, "Frame") + vec2(10.0, -12.0);
        let to = text_position(&output, "Floor") + vec2(10.0, -12.0);
        let perspective = workspace.perspective;
        drag(&mut workspace, &ctx, size, from, to);
        let right = &workspace.layout.shelves[ShelfSide::Right as usize];
        assert_eq!(&right[..3], &["toggle:persp", "cmd:frame", "toggle:floor"], "{right:?}");
        // Persp dropped on the canvas comes off the shelf; customizing pressed nothing.
        let output = frame(&mut workspace, &ctx, size, vec![]);
        drag(&mut workspace, &ctx, size, text_position(&output, "Persp") + vec2(10.0, -12.0), pos2(800.0, 500.0));
        assert!(!workspace.layout.shelves[ShelfSide::Right as usize].contains(&"toggle:persp".to_string()));
        assert_eq!(workspace.perspective, perspective);
        // It waits in Preferences' catalog of shelf items until it is dragged back.
        workspace.customize = false;
        let output = frame(&mut workspace, &ctx, size, vec![]);
        assert_eq!(text_count(&output, "Persp"), 0);
        let _ = std::fs::remove_file(&workspace.persistence_path);
    }

    #[test]
    fn old_or_damaged_layouts_recover_and_include_new_palettes() {
        let layout = DockLayout::decode(
            "# Klay workspace v1\nBrushes|Bottom|false|true\npalette|Brush|Bottom|false\npalette|Brush|Top|true\npalette|Unknown|Left|true\npalette|Mesh|invalid|true\nsection|Mesh/info|nope\ntrays|x|y|z\n",
        );
        assert_eq!(layout.palettes.len(), PaletteId::ALL.len());
        assert_eq!(layout.palettes[0].id, PaletteId::Brush);
        assert_eq!(layout.palettes[0].place, Place::Tray(Side::Bottom));
        assert!(!layout.palettes[0].open);
        assert!(layout.sections.is_empty());
        assert!(layout.left_tray && layout.right_tray);
        for id in PaletteId::ALL {
            assert_eq!(layout.palettes.iter().filter(|p| p.id == id).count(), 1);
        }
    }

    #[test]
    fn brush_previews_are_opaque_spheres_with_transparent_corners() {
        for kind in BrushKind::ALL.into_iter().map(Some).chain([None]) {
            let image = sphere_image(kind, 0, false);
            assert_eq!(image.size, [160, 160]);
            assert_eq!(image[(0, 0)].a(), 0, "corner should be transparent");
            assert_eq!(image[(80, 80)].a(), 255, "centre should be opaque");
        }
        let add = sphere_image(Some(BrushKind::Draw), 0, false);
        let sub = sphere_image(Some(BrushKind::Draw), 0, true);
        assert_ne!(add.pixels, sub.pixels, "subtract must flip the stroke");
    }

    #[test]
    fn subtool_section_never_widens_a_narrow_tray() {
        let size = vec2(1600.0, 1000.0);
        let three = [row("Sphere 1", false), row("Sphere 2", false), row("Sphere 3", true)];
        // (Edit palette text, right shelf text) for a tray width and a SubTool list.
        let place = |rows: &[SubToolRow], width: f32| {
            let (mut workspace, ctx) = test_workspace("subtool-rows");
            workspace.layout.tray_width = width;
            frame_with(&mut workspace, &ctx, size, vec![], rows);
            let out = frame_with(&mut workspace, &ctx, size, vec![], rows);
            (text_position(&out, "Snapshots").x, text_position(&out, "Persp").x)
        };
        for width in [262.0, 200.0] {
            assert_eq!(place(&[row("Sphere 1", true)], width), place(&three, width));
        }
        // Narrowing the tray by 62 px moves the tray text and the shelf by exactly 62 px:
        // nothing in the tray asks for more room than the tray has.
        let (wide, narrow) = (place(&three, 262.0), place(&three, 200.0));
        assert!((narrow.0 - wide.0 - 62.0).abs() < 0.5, "{wide:?} {narrow:?}");
        assert!((narrow.1 - wide.1 - 62.0).abs() < 0.5, "{wide:?} {narrow:?}");
    }

    /// Press at `from`, move to `to` in steps, release.
    fn drag(workspace: &mut Workspace, ctx: &Context, size: Vec2, from: Pos2, to: Pos2) {
        frame(workspace, ctx, size, vec![egui::Event::PointerMoved(from)]);
        frame(workspace, ctx, size, vec![pointer(from, true)]);
        for k in 1..=12 {
            frame(workspace, ctx, size, vec![egui::Event::PointerMoved(from.lerp(to, k as f32 / 12.0))]);
        }
        frame(workspace, ctx, size, vec![pointer(to, false)]);
        frame(workspace, ctx, size, vec![]);
    }

    #[test]
    fn buttons_and_brushes_dragged_onto_a_shelf_run_from_there() {
        let (mut workspace, ctx) = test_workspace("my-shelf");
        let size = vec2(1600.0, 1000.0);
        frame(&mut workspace, &ctx, size, vec![]);
        let out = frame(&mut workspace, &ctx, size, vec![]);
        assert_eq!(text_count(&out, "Bottom shelf · drag buttons here"), 0, "an empty bottom shelf is not shown");
        workspace.customize = true;
        frame(&mut workspace, &ctx, size, vec![]);
        let out = frame(&mut workspace, &ctx, size, vec![]);
        let bottom = text_position(&out, "Bottom shelf · drag buttons here");
        // The right shelf's Frame button, then a brush from the Brush palette.
        drag(&mut workspace, &ctx, size, text_position(&out, "Frame") + vec2(10.0, -12.0), bottom);
        assert_eq!(workspace.layout.shelves[ShelfSide::Bottom as usize], vec!["cmd:frame".to_string()]);
        assert!(!workspace.layout.shelves[ShelfSide::Right as usize].contains(&"cmd:frame".to_string()));
        let out = frame(&mut workspace, &ctx, size, vec![]);
        let clay = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.job.text == "Clay" && t.pos.x < 280.0 => Some(t.pos),
                _ => None,
            })
            .unwrap();
        let low = |out: &egui::FullOutput, text: &str| {
            out.shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.job.text == text && t.pos.y > size.y - STATUS_H - SHELF_H - 2.0 => Some(t.pos),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{text} on the bottom shelf"))
        };
        // Dropped on the bottom shelf's Frame button, the brush goes before it.
        drag(&mut workspace, &ctx, size, clay + vec2(6.0, -20.0), low(&out, "Frame") + vec2(4.0, 4.0));
        assert_eq!(workspace.layout.shelves[ShelfSide::Bottom as usize], vec!["brush:Clay".to_string(), "cmd:frame".to_string()]);
        // Saved with the workspace.
        let back = DockLayout::decode(&workspace.layout.encode());
        assert_eq!(back.shelves, workspace.layout.shelves);
        // Out of Customize mode the bottom shelf's Frame button frames the model.
        workspace.customize = false;
        frame(&mut workspace, &ctx, size, vec![]);
        let out = frame(&mut workspace, &ctx, size, vec![]);
        let at = low(&out, "Frame") + vec2(4.0, 4.0);
        let mut primitive = crate::primitive::Settings::default();
        frame(&mut workspace, &ctx, size, vec![egui::Event::PointerMoved(at)]);
        frame_full(&mut workspace, &ctx, size, vec![pointer(at, true)], &[row("Sphere 1", true)], &mut primitive);
        let (_, actions) = frame_full(&mut workspace, &ctx, size, vec![pointer(at, false)], &[row("Sphere 1", true)], &mut primitive);
        assert!(actions.frame);
        let _ = std::fs::remove_file(&workspace.persistence_path);
    }

    #[test]
    fn a_newer_release_shows_a_card_that_can_skip_it() {
        let (mut workspace, ctx) = test_workspace("update-card");
        let size = vec2(1600.0, 1000.0);
        workspace.pretend_update(crate::update::Release {
            version: "9.9.9".into(),
            page: "https://github.com/ozzy-apps/klay/releases/tag/v9.9.9".into(),
            asset: None,
            notes: "Faster everything".into(),
        });
        frame(&mut workspace, &ctx, size, vec![]);
        let out = frame(&mut workspace, &ctx, size, vec![]);
        assert_eq!(text_count(&out, "Klay 9.9.9 is out"), 1);
        assert_eq!(text_count(&out, "Faster everything"), 1);
        click(&mut workspace, &ctx, size, text_position(&out, "Skip this version") + vec2(4.0, 4.0));
        assert_eq!(workspace.layout.skip_version, "9.9.9");
        let out = frame(&mut workspace, &ctx, size, vec![]);
        assert_eq!(text_count(&out, "Klay 9.9.9 is out"), 0, "a skipped release asks no more");
        assert!(DockLayout::decode(&workspace.layout.encode()).skip_version == "9.9.9");
        let _ = std::fs::remove_file(&workspace.persistence_path);
    }

    #[test]
    fn stored_config_comes_back_and_klay_starts_from_it() {
        let (mut workspace, _ctx) = test_workspace("stored-config");
        let _ = std::fs::remove_file(workspace.stored_config_path());
        assert!(!workspace.load_config(), "nothing stored yet");
        workspace.layout.theme = "Moss".into();
        workspace.layout.ui_scale = 1.25;
        workspace.layout.shelves[ShelfSide::Bottom as usize] = vec!["cmd:divide".into()];
        workspace.store_config().unwrap();
        assert!(workspace.layout.start_from_stored);
        // The session moves on…
        workspace.layout.theme = "Plum".into();
        workspace.layout.shelves[ShelfSide::Bottom as usize].clear();
        // …Load Config brings the stored interface back.
        assert!(workspace.load_config());
        assert_eq!(workspace.layout.theme, "Moss");
        assert_eq!(workspace.layout.ui_scale, 1.25);
        assert_eq!(workspace.layout.shelves[ShelfSide::Bottom as usize], vec!["cmd:divide".to_string()]);
        // A later session saved as something else still starts from the stored config.
        let stored = std::fs::read_to_string(workspace.stored_config_path()).unwrap();
        let mut last = DockLayout::decode(&stored);
        last.theme = "Plum".into();
        let decoded = DockLayout::decode(&last.encode());
        assert!(decoded.start_from_stored);
        let _ = std::fs::remove_file(workspace.stored_config_path());
        let _ = std::fs::remove_file(&workspace.persistence_path);
    }

    #[test]
    fn theme_arrows_step_through_the_themes_and_menus_reach_down_the_screen() {
        let (mut workspace, ctx) = test_workspace("theme-arrows");
        let size = vec2(1600.0, 1000.0);
        frame(&mut workspace, &ctx, size, vec![]);
        // The two chevrons sit at the menu bar's right end: next, then previous.
        click(&mut workspace, &ctx, size, pos2(size.x - 6.0 - 11.0, MENUBAR_H * 0.5));
        assert_eq!(workspace.layout.theme, ThemeSpec::presets()[1].name);
        click(&mut workspace, &ctx, size, pos2(size.x - 6.0 - 22.0 - 2.0 - 14.0 - 2.0 - 11.0, MENUBAR_H * 0.5));
        assert_eq!(workspace.layout.theme, ThemeSpec::presets()[0].name);
        // Preferences opens as a dropdown tall enough to show every theme and the editor.
        assert!(workspace.open_menu("Preferences"));
        frame(&mut workspace, &ctx, size, vec![]);
        let out = frame(&mut workspace, &ctx, size, vec![]);
        assert_eq!(text_count(&out, "High Contrast"), 1);
        assert_eq!(text_count(&out, "New theme"), 1);
        let _ = std::fs::remove_file(&workspace.persistence_path);
    }

    #[test]
    fn no_palette_section_widens_a_narrow_tray() {
        // Every palette in the right tray with every section open: nothing may ask for more
        // width than the tray has, or the tray's content slides sideways and is cut off
        // (it did with Deformation's Size row). The right shelf must sit exactly where it
        // does with every palette closed.
        let size = vec2(1600.0, 1400.0);
        let persp = |width: f32, open: bool| {
            let (mut workspace, ctx) = test_workspace(&format!("narrow-{width}-{open}"));
            workspace.layout.tray_width = width;
            for p in &mut workspace.layout.palettes {
                p.place = Place::Tray(Side::Right);
                p.open = open;
            }
            workspace.open_all = open;
            frame(&mut workspace, &ctx, size, vec![]);
            let out = frame(&mut workspace, &ctx, size, vec![]);
            let _ = std::fs::remove_file(&workspace.persistence_path);
            text_position(&out, "Persp").x
        };
        for width in [200.0, 284.0] {
            let (closed, open) = (persp(width, false), persp(width, true));
            assert!((closed - open).abs() < 0.5, "tray {width}: shelf at {closed} closed, {open} with everything open");
        }
    }

    #[test]
    fn initialize_picks_the_primitive_its_resolution_and_rebuilds() {
        use crate::primitive::{Primitive, Settings};
        let (mut workspace, ctx) = test_workspace("initialize");
        // Tall enough for every Document section above Initialize (Reference since 0.38.0).
        let size = vec2(1600.0, 3600.0);
        let mut settings = Settings::default();
        let rows = [row("Sphere 1", true)];
        let (out, _) = frame_full(&mut workspace, &ctx, size, vec![], &rows, &mut settings);
        assert_eq!(text_count(&out, "4 058"), 1, "the sphere's vertex count is shown");
        let click = |workspace: &mut Workspace, settings: &mut Settings, at: Pos2| {
            frame_full(workspace, &ctx, size, vec![egui::Event::PointerMoved(at)], &rows, settings);
            frame_full(workspace, &ctx, size, vec![pointer(at, true)], &rows, settings);
            frame_full(workspace, &ctx, size, vec![pointer(at, false)], &rows, settings).1
        };
        let (out, _) = frame_full(&mut workspace, &ctx, size, vec![], &rows, &mut settings);
        click(&mut workspace, &mut settings, text_position(&out, "Ring3D") + vec2(4.0, 4.0));
        assert_eq!(settings.kind, Primitive::Ring);
        let (out, _) = frame_full(&mut workspace, &ctx, size, vec![], &rows, &mut settings);
        assert_eq!(text_count(&out, "4 107"), 1, "the ring's vertex count follows");
        click(&mut workspace, &mut settings, text_position(&out, "Dense") + vec2(4.0, 4.0));
        assert_eq!(settings.current(), Primitive::Ring.dense_segments());
        assert_eq!(settings.segments[Primitive::Sphere.index()], 26, "each primitive keeps its own resolution");
        let (out, _) = frame_full(&mut workspace, &ctx, size, vec![], &rows, &mut settings);
        let a = click(&mut workspace, &mut settings, text_position(&out, "Rebuild") + vec2(4.0, 4.0));
        assert!(a.rebuild);
        let _ = std::fs::remove_file(&workspace.persistence_path);
    }

    #[test]
    fn the_document_look_saves_with_the_layout_and_ramps_light_to_dark() {
        let mut layout = DockLayout::default();
        // Klay's default look adds nothing to the file.
        assert!(!layout.encode().contains("document|"));
        layout.document = DocumentLook { back: [90, 60, 40], range: 0.8, center: 0.3, rate: 0.5, border: [1, 2, 3], inset: 52.0 };
        let back = DockLayout::decode(&layout.encode());
        assert_eq!(back.document, layout.document);
        // A broken line keeps the default.
        assert_eq!(DockLayout::decode("document|1,2|x\n").document, DocumentLook::default());
        // Light at the top, dark at the bottom, the Back colour at Center; flat without Range.
        let d = layout.document;
        let (top, mid, bottom) = (d.back_at(0.0), d.back_at(d.center), d.back_at(1.0));
        assert!(top[0] > mid[0] && mid[0] > bottom[0]);
        assert!((mid[0] - 90.0 / 255.0).abs() < 1e-3);
        let flat = DocumentLook { range: 0.0, ..d };
        assert_eq!(flat.back_at(0.0), flat.back_at(1.0));
    }

    #[test]
    fn draw_size_rises_steadily_across_its_slider() {
        let (min, max) = (*DRAW_SIZE.start(), *DRAW_SIZE.end());
        let size = |f: f32| DRAW_SIZE_SCALE.value(f, min, max);
        for f in [0.0, 0.1, 0.37, 0.5, 0.9, 1.0] {
            assert!((DRAW_SIZE_SCALE.position(size(f), min, max) - f).abs() < 1e-5);
        }
        assert_eq!((size(0.0), size(1.0)), (min, max), "the full range is kept");
        // The last tenth of the slider used to cover 40 % of the range (logarithmic); now
        // under a fifth, and the middle of the slider is a mid-sized brush.
        let log = |f: f32| SliderScale::Logarithmic.value(f, min, max);
        assert!((log(1.0) - log(0.9)) / (max - min) > 0.4);
        assert!((size(1.0) - size(0.9)) / (max - min) < 0.2);
        assert!(size(0.5) > 0.4 && size(0.5) < 0.6);
        // Small brushes keep fine steps at the low end.
        assert!(size(0.1) < 0.04);
    }

    #[test]
    fn remesh_section_turns_remesh_on_and_shows_the_estimate() {
        let (mut workspace, ctx) = test_workspace("wedge");
        let size = vec2(1600.0, 3000.0);
        let rows = [row("Sphere 1", true)];
        let mut settings = crate::primitive::Settings::default();
        let (out, _) = frame_full(&mut workspace, &ctx, size, vec![], &rows, &mut settings);
        assert_eq!(text_count(&out, "75 000 vertices"), 1, "the estimate is shown");
        // The section title reads "Remesh" too; the button is the one just above the slider.
        let slider = text_position(&out, "Resolution").y;
        let at = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.job.text == "Remesh" => Some(t.pos),
                _ => None,
            })
            .min_by(|a, b| (a.y - slider).abs().total_cmp(&(b.y - slider).abs()))
            .unwrap()
            + vec2(4.0, 4.0);
        frame_full(&mut workspace, &ctx, size, vec![egui::Event::PointerMoved(at)], &rows, &mut settings);
        frame_full(&mut workspace, &ctx, size, vec![pointer(at, true)], &rows, &mut settings);
        let (_, a) = frame_full(&mut workspace, &ctx, size, vec![pointer(at, false)], &rows, &mut settings);
        assert!(a.wedge_toggle);
        let _ = std::fs::remove_file(&workspace.persistence_path);
    }
}
