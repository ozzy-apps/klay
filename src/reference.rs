//! Reference images (ZBrush: Image Plane): pictures on planes in the scene, to model
//! against. Each plane sits behind the model as seen from the front, the side, the back or
//! the top ([`View`]), or free: behind the model as seen from the camera when Free is
//! chosen, and fixed in the world from then on, so the camera turns round it. Several load
//! at once, one per view ([`View::guess`] reads the view from the file name). The renderer
//! draws each one blended at its opacity, only from the side it faces (`render.rs`,
//! `vs_reference`); the project saves them with their pictures
//! ([`crate::project::SavedReference`]).

use crate::camera::Camera;
use crate::mesh::Aabb;
use crate::spotlight::Picture;
use glam::Vec3;
use std::sync::Arc;

/// Which way the plane faces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    /// Behind the model, facing +Z (the front view).
    Front,
    /// To the model's left, facing +X (seen from the right side).
    Side,
    /// In front of the model, facing -Z (seen from behind).
    Back,
    /// Under the model, facing +Y (seen from above; the picture's top points away).
    Top,
    /// Behind the model as the camera saw it when Free was chosen.
    Free,
}

impl View {
    pub const ALL: [View; 5] = [View::Front, View::Side, View::Back, View::Top, View::Free];
    /// The views a picture without a view in its name fills, in order.
    pub const SLOTS: [View; 4] = [View::Front, View::Side, View::Back, View::Top];

    pub fn label(self) -> &'static str {
        match self {
            View::Front => "Front",
            View::Side => "Side",
            View::Back => "Back",
            View::Top => "Top",
            View::Free => "Free",
        }
    }

    /// Its code in a project file (Back came last, so the older codes stay).
    pub fn code(self) -> u8 {
        match self {
            View::Front => 0,
            View::Side => 1,
            View::Top => 2,
            View::Free => 3,
            View::Back => 4,
        }
    }

    pub fn from_code(code: u8) -> Self {
        match code {
            1 => View::Side,
            2 => View::Top,
            3 => View::Free,
            4 => View::Back,
            _ => View::Front,
        }
    }

    /// The view a file name asks for, as a word in it: `head_front.png`, `Back View.jpg`,
    /// `ref-side.png` (also left, right, profile; rear; top, plan).
    pub fn guess(name: &str) -> Option<Self> {
        let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
        // Words split at anything but letters, and at a lower-to-upper change (`HeadFront`).
        let mut words: Vec<String> = Vec::new();
        let mut word = String::new();
        let mut last_lower = false;
        for ch in stem.chars() {
            if (!ch.is_alphabetic() || (ch.is_uppercase() && last_lower)) && !word.is_empty() {
                words.push(std::mem::take(&mut word));
            }
            if ch.is_alphabetic() {
                word.extend(ch.to_lowercase());
            }
            last_lower = ch.is_lowercase();
        }
        if !word.is_empty() {
            words.push(word);
        }
        words.iter().rev().find_map(|w| match w.as_str() {
            "front" | "frontal" => Some(View::Front),
            "side" | "left" | "right" | "profile" | "lateral" => Some(View::Side),
            "back" | "rear" => Some(View::Back),
            "top" | "plan" => Some(View::Top),
            _ => None,
        })
    }
}

/// Where the plane is: its centre and the picture's right and up in the world (unit and
/// perpendicular); the picture faces `right × up`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub center: Vec3,
    pub right: Vec3,
    pub up: Vec3,
}

impl Pose {
    /// The way the picture faces.
    pub fn normal(&self) -> Vec3 {
        self.right.cross(self.up)
    }

    /// The plane for `view`, just behind the model's `bounds` (for Free: behind it as
    /// `camera` sees it).
    pub fn place(view: View, bounds: &Aabb, camera: &Camera) -> Self {
        let (c, ext) = if bounds.min.cmple(bounds.max).all() && bounds.min.is_finite() && bounds.max.is_finite() {
            ((bounds.min + bounds.max) * 0.5, bounds.max - bounds.min)
        } else {
            (Vec3::ZERO, Vec3::splat(2.0))
        };
        let margin = 0.05 * ext.max_element().max(0.1);
        let (right, up) = match view {
            View::Front => (Vec3::X, Vec3::Y),
            View::Side => (-Vec3::Z, Vec3::Y),
            View::Back => (-Vec3::X, Vec3::Y),
            View::Top => (Vec3::X, -Vec3::Z),
            View::Free => {
                let r = camera.right();
                (r, (-camera.forward()).cross(r).normalize())
            }
        };
        let n = right.cross(up);
        // How far the model reaches behind its centre, the way the plane faces.
        let reach = (ext * 0.5).dot(n.abs());
        Self { center: c - n * (reach + margin), right, up }
    }

    /// The plane's corners for a picture `size` wide and `aspect` (height / width) tall:
    /// top left, top right, bottom right, bottom left, as the picture reads from the front.
    pub fn corners(&self, size: f32, aspect: f32) -> [Vec3; 4] {
        let (hw, hh) = (self.right * (size * 0.5), self.up * (size * aspect * 0.5));
        [self.center - hw + hh, self.center + hw + hh, self.center + hw - hh, self.center - hw - hh]
    }
}

/// The reference image as the interface holds it.
pub struct Reference {
    pub picture: Arc<Picture>,
    pub name: String,
    pub view: View,
    pub opacity: f32,
    /// The plane's width, world units.
    pub size: f32,
    /// The plane stays where it is: the view, Size and placing again are disabled.
    pub locked: bool,
    pub shown: bool,
    pub pose: Pose,
}

impl Reference {
    /// `picture` on a Front plane behind the model's `bounds`, half transparent and one
    /// and a half times as wide as the model's longest side.
    pub fn new(picture: Arc<Picture>, name: String, bounds: &Aabb, camera: &Camera) -> Self {
        let ext = bounds.max - bounds.min;
        let size = if ext.is_finite() && ext.max_element() > 0.0 { 1.5 * ext.max_element() } else { 3.0 };
        Self { picture, name, view: View::Front, opacity: 0.5, size, locked: false, shown: true, pose: Pose::place(View::Front, bounds, camera) }
    }

    /// Place the plane again for `view` (nothing while locked).
    pub fn place(&mut self, view: View, bounds: &Aabb, camera: &Camera) {
        if self.locked {
            return;
        }
        self.view = view;
        self.pose = Pose::place(view, bounds, camera);
    }

    /// Height over width of the picture.
    pub fn aspect(&self) -> f32 {
        self.picture.height as f32 / self.picture.width.max(1) as f32
    }

    pub fn corners(&self) -> [Vec3; 4] {
        self.pose.corners(self.size, self.aspect())
    }

    /// Whether `camera` sees the picture's face (a plane is drawn only from the side it
    /// faces, so the Back picture does not cover the model seen from the front).
    pub fn faces(&self, camera: &Camera) -> bool {
        let n = self.pose.normal();
        if camera.ortho {
            n.dot(camera.forward()) < 0.0
        } else {
            n.dot(camera.eye() - self.pose.center) > 0.0
        }
    }
}

/// Where a picture called `name` goes among the planes there are (`taken`): the view its
/// name says, else the first of Front, Side, Back and Top nobody has, else the first not
/// `claimed` by the pictures loaded with it, else Free.
pub fn view_for(name: &str, taken: &[View], claimed: &[View]) -> View {
    View::guess(name)
        .or_else(|| View::SLOTS.into_iter().find(|v| !taken.contains(v) && !claimed.contains(v)))
        .or_else(|| View::SLOTS.into_iter().find(|v| !claimed.contains(v)))
        .unwrap_or(View::Free)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds() -> Aabb {
        Aabb { min: Vec3::new(-1.0, -2.0, -0.5), max: Vec3::new(1.0, 2.0, 0.5) }
    }

    #[test]
    fn front_side_and_top_planes_sit_just_behind_the_model_facing_the_viewer() {
        let cam = Camera::new();
        let b = bounds();
        let front = Pose::place(View::Front, &b, &cam);
        assert_eq!(front.normal(), Vec3::Z);
        assert!(front.center.z < b.min.z && front.center.z > b.min.z - 0.3, "{front:?}");
        assert_eq!(front.center.truncate(), glam::Vec2::ZERO);
        let side = Pose::place(View::Side, &b, &cam);
        assert_eq!(side.normal(), Vec3::X);
        assert!(side.center.x < b.min.x && side.up == Vec3::Y);
        let top = Pose::place(View::Top, &b, &cam);
        assert_eq!(top.normal(), Vec3::Y);
        assert!(top.center.y < b.min.y);
        // The picture's corners: top left to the viewer's left and up, the width `size`.
        let c = front.corners(4.0, 0.5);
        assert_eq!(c[0], Vec3::new(-2.0, 1.0, front.center.z));
        assert_eq!(c[2], Vec3::new(2.0, -1.0, front.center.z));
        assert!((c[1] - c[0]).length() - 4.0 < 1e-6 && (c[3] - c[0]).length() - 2.0 < 1e-6);
    }

    #[test]
    fn a_free_plane_faces_the_camera_from_behind_the_model() {
        let mut cam = Camera::new();
        cam.yaw = 2.1;
        cam.pitch = -0.4;
        let b = bounds();
        let free = Pose::place(View::Free, &b, &cam);
        let n = free.normal();
        assert!((n + cam.forward()).length() < 1e-5, "faces the camera: {n:?} vs {:?}", cam.forward());
        assert!(free.up.dot(cam.up()) > 0.999 && free.right.dot(cam.right()) > 0.999);
        // Behind every corner of the bounds.
        let c = (b.min + b.max) * 0.5;
        for corner in [b.min, b.max, Vec3::new(b.min.x, b.max.y, b.min.z), Vec3::new(b.max.x, b.min.y, b.max.z)] {
            assert!((corner - free.center).dot(n) > 0.0, "{corner:?} is behind the plane");
        }
        assert!((free.center - c).dot(cam.forward()) > 0.0, "behind the centre as seen");
        // Nothing to place from: the plane still has a sane pose.
        let empty = Pose::place(View::Front, &Aabb::empty(), &cam);
        assert!(empty.center.is_finite() && empty.center.z < 0.0);
    }

    #[test]
    fn a_reference_starts_in_front_view_and_lock_keeps_its_place() {
        let cam = Camera::new();
        let pic = Arc::new(Picture { width: 4, height: 2, rgba: vec![[0; 4]; 8], key: 1, encoded: Default::default() });
        let mut r = Reference::new(pic, "sheet.png".into(), &bounds(), &cam);
        assert_eq!((r.view, r.size, r.opacity), (View::Front, 6.0, 0.5));
        assert_eq!(r.aspect(), 0.5);
        let before = r.pose;
        r.place(View::Top, &bounds(), &cam);
        assert!(r.pose != before && r.view == View::Top);
        r.locked = true;
        r.place(View::Side, &bounds(), &cam);
        assert_eq!(r.view, View::Top);
        assert_eq!(View::from_code(View::Free.code()), View::Free);
        assert_eq!(View::from_code(200), View::Front);
        for v in View::ALL {
            assert_eq!(View::from_code(v.code()), v);
        }
        // The codes projects saved before Back keep their meaning.
        assert_eq!([View::Front, View::Side, View::Top, View::Free].map(View::code), [0, 1, 2, 3]);
    }

    #[test]
    fn the_back_plane_sits_in_front_of_the_model_and_shows_only_from_behind() {
        let mut cam = Camera::new();
        let b = bounds();
        let back = Pose::place(View::Back, &b, &cam);
        assert_eq!(back.normal(), -Vec3::Z);
        assert!(back.center.z > b.max.z, "{back:?}");
        let pic = Arc::new(Picture { width: 2, height: 2, rgba: vec![[0; 4]; 4], key: 2, encoded: Default::default() });
        let mut front = Reference::new(pic.clone(), "f.png".into(), &b, &cam);
        let mut rear = Reference::new(pic, "b.png".into(), &b, &cam);
        rear.place(View::Back, &b, &cam);
        cam.yaw = 0.0;
        cam.pitch = 0.0;
        let seen_from_front = true;
        assert_eq!(front.faces(&cam), seen_from_front);
        assert_eq!(rear.faces(&cam), !seen_from_front);
        cam.yaw = std::f32::consts::PI;
        assert_eq!(front.faces(&cam), !seen_from_front);
        assert_eq!(rear.faces(&cam), seen_from_front);
        cam.ortho = true;
        assert_eq!(rear.faces(&cam), seen_from_front);
        front.place(View::Side, &b, &cam);
        assert!(front.pose.center.x < b.min.x);
    }

    #[test]
    fn a_file_name_says_its_view_and_the_rest_fill_front_side_back() {
        assert_eq!(View::guess("head_front.png"), Some(View::Front));
        assert_eq!(View::guess("Back View.JPG"), Some(View::Back));
        assert_eq!(View::guess("ref-left.png"), Some(View::Side));
        assert_eq!(View::guess("CarSide.png"), Some(View::Side));
        assert_eq!(View::guess("top.bmp"), Some(View::Top));
        assert_eq!(View::guess("background.png"), None);
        assert_eq!(View::guess("laptop.png"), None);
        assert_eq!(View::guess("sheet.png"), None);
        assert_eq!(view_for("a.png", &[], &[]), View::Front);
        assert_eq!(view_for("b.png", &[], &[View::Front]), View::Side);
        assert_eq!(view_for("c.png", &[View::Side], &[View::Front]), View::Back);
        assert_eq!(view_for("d_back.png", &[], &[]), View::Back);
        // Every slot taken: the first one this load has not filled is replaced.
        assert_eq!(view_for("e.png", &View::SLOTS, &[View::Front]), View::Side);
        assert_eq!(view_for("f.png", &View::SLOTS, &View::SLOTS), View::Free);
    }
}
