// PDFCLIP / DWFCLIP / DGNCLIP / IMAGECLIP — clip an underlay or a raster
// image to a boundary (CLIP continues here for either).
//
//   Select PDF to clip:                      (DWF / DGN; Select image to clip:)
//   Enter PDF clipping option [ON/OFF/Delete/New boundary] <New boundary>:
//   (Enter image clipping option [ON/OFF/Delete/New boundary] <New>:)
//   Delete old boundary? [Yes/No] <Yes>:     (when one exists; [No/Yes] for
//                                             an image)
//   Outside mode - Objects outside boundary will be hidden.
//   Specify clipping boundary or select invert option:
//   [Select polyline/Polygonal/Rectangular/Invert clip] <Rectangular>:
//
// The boundary is stored in underlay units (image: raster pixels, a
// rectangle as its two corners); the clip-inside bit follows the Invert
// choice.

use codec::entities::{
    ClipBoundary, ClipMode, ImageDisplayFlags, RasterImage, Underlay, UnderlayDisplayFlags,
    UnderlayType,
};
use codec::types::{Handle, Vector2};
use codec::EntityType;
use glam::DVec3;

use crate::command::{CadCommand, CmdOption, CmdResult, InputKind};
use crate::entities::common::BulgeArc;
use crate::scene::model::wire_model::WireModel;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Select,
    Option,
    DeleteOld,
    Mode,
    RectFirst,
    RectSecond,
    PolyPoints,
    Polyline,
}

/// Largest sagitta of a flattened clip arc, as a share of its radius. A clip
/// boundary is stored as vertices, so an arc is kept as chords this close to it.
const CLIP_ARC_SAGITTA: f64 = 1e-4;

/// The outline of a polyline's vertices `(x, y, bulge)`, as the boundary the
/// clip uses: each bulge segment is its exact arc (`BulgeArc`) flattened within
/// `CLIP_ARC_SAGITTA` of the radius. An open polyline is closed by its chord.
fn flatten_outline(vertices: &[(f64, f64, f64)], closed: bool) -> Vec<[f64; 2]> {
    let n = vertices.len();
    if n < 2 {
        return vertices.iter().map(|v| [v.0, v.1]).collect();
    }
    let step = 2.0 * (1.0 - CLIP_ARC_SAGITTA).acos();
    let segments = if closed { n } else { n - 1 };
    let mut out = Vec::new();
    for i in 0..segments {
        let (ax, ay, bulge) = vertices[i];
        let (bx, by, _) = vertices[(i + 1) % n];
        out.push([ax, ay]);
        let Some(arc) = BulgeArc::from_bulge([ax, ay], [bx, by], bulge) else {
            continue;
        };
        let parts = (arc.sweep.abs() / step).ceil().max(1.0) as usize;
        for k in 1..parts {
            let angle = arc.start_angle + arc.sweep * k as f64 / parts as f64;
            out.push([
                arc.center[0] + arc.radius * angle.cos(),
                arc.center[1] + arc.radius * angle.sin(),
            ]);
        }
    }
    if !closed {
        let (x, y, _) = vertices[n - 1];
        out.push([x, y]);
    }
    out
}

pub struct PdfClipCommand {
    /// The underlay kind PDFCLIP / DWFCLIP / DGNCLIP clips.
    kind: UnderlayType,
    step: Step,
    handle: Handle,
    underlay: Option<Underlay>,
    /// IMAGECLIP: the image being clipped (`underlay` stays empty).
    image: Option<RasterImage>,
    image_mode: bool,
    picked: Option<EntityType>,
    inverted: bool,
    points: Vec<DVec3>,
}

const OUTSIDE: &str = "Outside mode - Objects outside boundary will be hidden.";
const INSIDE: &str = "Inside mode - Objects inside boundary will be hidden.";
const BOUNDARY: &str = "Specify clipping boundary or select invert option:";

impl PdfClipCommand {
    pub fn new() -> Self {
        Self::for_kind(UnderlayType::Pdf)
    }

    /// DWFCLIP / DGNCLIP (or PDFCLIP): asks for an underlay of the kind.
    pub fn for_kind(kind: UnderlayType) -> Self {
        Self {
            kind,
            step: Step::Select,
            handle: Handle::NULL,
            underlay: None,
            image: None,
            image_mode: false,
            picked: None,
            inverted: false,
            points: Vec::new(),
        }
    }

    /// IMAGECLIP: asks for an image.
    pub fn image() -> Self {
        Self { image_mode: true, ..Self::new() }
    }

    /// An image CLIP picked: straight to the clipping option.
    pub fn for_image(handle: Handle, image: RasterImage) -> Self {
        let mut command = Self::image();
        command.handle = handle;
        command.image = Some(image);
        command.step = Step::Option;
        command
    }

    fn finish_image(&self, image: RasterImage) -> CmdResult {
        CmdResult::UpdateEntityAndFinish {
            handle: self.handle,
            entity: EntityType::RasterImage(image),
        }
    }

    /// Image options: ON / OFF switch only the display flag (the boundary
    /// stays), Delete drops the boundary back to the whole image, New asks
    /// to replace a boundary that exists.
    fn image_option(&mut self, token: &str) -> CmdResult {
        let Some(mut image) = self.image.clone() else {
            return CmdResult::Cancel;
        };
        match token {
            "ON" => image.flags |= ImageDisplayFlags::USE_CLIPPING_BOUNDARY,
            "OFF" => image.flags -= ImageDisplayFlags::USE_CLIPPING_BOUNDARY,
            "D" | "DELETE" => {
                let mode = image.clip_boundary.clip_mode;
                image.clip_boundary = ClipBoundary::full_image(image.size.x, image.size.y);
                image.clip_boundary.clip_mode = mode;
                image.clipping_enabled = false;
            }
            "" | "N" | "NEW" | "NEW BOUNDARY" if image.clipping_enabled => {
                self.step = Step::DeleteOld;
                return CmdResult::NeedPoint;
            }
            "" | "N" | "NEW" | "NEW BOUNDARY" => return self.enter_mode(),
            _ => return CmdResult::ReportError("Invalid option keyword.".to_string()),
        }
        self.finish_image(image)
    }

    /// A rectangle keeps its two corners (lowest and highest raster
    /// coordinates); a polygon is closed by repeating its first vertex.
    fn apply_image_boundary(&self, world: &[DVec3], rectangle: bool) -> CmdResult {
        let Some(mut image) = self.image.clone() else {
            return CmdResult::Cancel;
        };
        let raster: Vec<Vector2> = world
            .iter()
            .map(|p| crate::entities::raster_image::image_world_to_clip(&image, p.to_array()))
            .collect();
        let (mut lo, mut hi) = (raster[0], raster[0]);
        for p in &raster {
            lo = Vector2::new(lo.x.min(p.x), lo.y.min(p.y));
            hi = Vector2::new(hi.x.max(p.x), hi.y.max(p.y));
        }
        // A picked rectangle is a rectangle in the image only when its corners
        // land on the image's axes. A rotated or skewed one keeps its four
        // mapped corners, not the box around them (PT1-008).
        let on_axes = raster.iter().all(|p| {
            let at = |v: f64, a: f64, b: f64| (v - a).abs() <= 1e-9 || (v - b).abs() <= 1e-9;
            at(p.x, lo.x, hi.x) && at(p.y, lo.y, hi.y)
        });
        let mut boundary = if rectangle && on_axes {
            ClipBoundary::rectangular(lo, hi)
        } else {
            let mut ring = raster;
            if ring.len() > 1 && ring.first() == ring.last() {
                ring.pop();
            }
            ring.push(ring[0]);
            ClipBoundary::polygonal(ring)
        };
        boundary.clip_mode = if self.inverted { ClipMode::Inside } else { ClipMode::Outside };
        image.clip_boundary = boundary;
        image.clipping_enabled = true;
        image.flags |= ImageDisplayFlags::USE_CLIPPING_BOUNDARY;
        self.finish_image(image)
    }

    /// A new boundary for an underlay already chosen (the underlay tab's
    /// Create Clipping Boundary): the New boundary branch at once. Returns the
    /// command and the result of its first step.
    pub fn new_boundary(handle: Handle, underlay: Underlay) -> (Self, CmdResult) {
        let mut command = Self::for_kind(underlay.underlay_type);
        command.handle = handle;
        command.underlay = Some(underlay);
        command.step = Step::Option;
        let first = command.option("N");
        (command, first)
    }

    /// An underlay CLIP picked: straight to the clipping option.
    pub fn for_underlay(handle: Handle, underlay: Underlay) -> Self {
        let mut command = Self::for_kind(underlay.underlay_type);
        command.handle = handle;
        command.underlay = Some(underlay);
        command.step = Step::Option;
        command
    }

    fn finish(&self, underlay: Underlay) -> CmdResult {
        CmdResult::UpdateEntityAndFinish {
            handle: self.handle,
            entity: EntityType::Underlay(underlay),
        }
    }

    fn enter_mode(&mut self) -> CmdResult {
        self.step = Step::Mode;
        let mode = if self.inverted { INSIDE } else { OUTSIDE };
        CmdResult::ReportMeasurement(format!("{mode}\n{BOUNDARY}"))
    }

    fn to_local(u: &Underlay, p: DVec3) -> Vector2 {
        let (c, s) = (u.rotation.cos(), u.rotation.sin());
        let dx = p.x - u.insertion_point.x;
        let dy = p.y - u.insertion_point.y;
        let sx = if u.x_scale.abs() > 1e-12 { u.x_scale } else { 1.0 };
        let sy = if u.y_scale.abs() > 1e-12 { u.y_scale } else { 1.0 };
        Vector2::new((dx * c + dy * s) / sx, (-dx * s + dy * c) / sy)
    }

    fn apply_boundary(&self, world: &[DVec3], rectangle: bool) -> CmdResult {
        if self.image.is_some() {
            return self.apply_image_boundary(world, rectangle);
        }
        let Some(mut underlay) = self.underlay.clone() else {
            return CmdResult::Cancel;
        };
        underlay.clip_boundary_vertices = world.iter().map(|p| Self::to_local(&underlay, *p)).collect();
        underlay.flags |= UnderlayDisplayFlags::CLIPPING;
        underlay.clip_inverted = self.inverted;
        self.finish(underlay)
    }

    fn option(&mut self, text: &str) -> CmdResult {
        if self.image.is_some() {
            return self.image_option(&text.trim().to_ascii_uppercase());
        }
        let Some(mut underlay) = self.underlay.clone() else {
            return CmdResult::Cancel;
        };
        match text.trim().to_ascii_uppercase().as_str() {
            "ON" => {
                underlay.flags |= UnderlayDisplayFlags::CLIPPING;
                self.finish(underlay)
            }
            "OFF" => {
                underlay.flags -= UnderlayDisplayFlags::CLIPPING;
                self.finish(underlay)
            }
            "D" | "DELETE" => {
                underlay.clip_boundary_vertices.clear();
                underlay.flags -= UnderlayDisplayFlags::CLIPPING;
                self.finish(underlay)
            }
            "" | "N" | "NEW" | "NEW BOUNDARY" => {
                if underlay.clip_boundary_vertices.is_empty() {
                    self.enter_mode()
                } else {
                    self.step = Step::DeleteOld;
                    CmdResult::NeedPoint
                }
            }
            _ => CmdResult::ReportError("Invalid option keyword.".to_string()),
        }
    }

    fn mode(&mut self, text: &str) -> CmdResult {
        match text.trim().to_ascii_uppercase().as_str() {
            "" | "R" | "RECTANGULAR" => {
                self.step = Step::RectFirst;
                CmdResult::NeedPoint
            }
            "P" | "POLYGONAL" => {
                self.points.clear();
                self.step = Step::PolyPoints;
                CmdResult::NeedPoint
            }
            "S" | "SELECT" | "SELECT POLYLINE" => {
                self.step = Step::Polyline;
                CmdResult::NeedPoint
            }
            "I" | "INVERT" | "INVERT CLIP" => {
                self.inverted = !self.inverted;
                self.enter_mode()
            }
            _ => CmdResult::ReportError("Invalid option keyword.".to_string()),
        }
    }

    fn kind_name(&self) -> &'static str {
        match self.kind {
            UnderlayType::Pdf => "PDF",
            UnderlayType::Dwf => "DWF",
            UnderlayType::Dgn => "DGN",
        }
    }

    fn rectangle(a: DVec3, b: DVec3) -> Vec<DVec3> {
        vec![
            a,
            DVec3::new(b.x, a.y, a.z),
            b,
            DVec3::new(a.x, b.y, a.z),
        ]
    }
}

impl CadCommand for PdfClipCommand {
    fn name(&self) -> &'static str {
        match (self.image_mode, self.kind) {
            (true, _) => "IMAGECLIP",
            (false, UnderlayType::Pdf) => "PDFCLIP",
            (false, UnderlayType::Dwf) => "DWFCLIP",
            (false, UnderlayType::Dgn) => "DGNCLIP",
        }
    }

    fn prompt(&self) -> String {
        match self.step {
            Step::Select if self.image_mode => "Select image to clip:".to_string(),
            Step::Select => format!("Select {} to clip:", self.kind_name()),
            Step::Option if self.image_mode => {
                "Enter image clipping option [ON/OFF/Delete/New boundary] <New>:".to_string()
            }
            Step::Option => format!(
                "Enter {} clipping option [ON/OFF/Delete/New boundary] <New boundary>:",
                self.kind_name()
            ),
            Step::DeleteOld if self.image_mode => "Delete old boundary? [No/Yes] <Yes>:".to_string(),
            Step::DeleteOld => "Delete old boundary? [Yes/No] <Yes>:".to_string(),
            Step::Mode => {
                "[Select polyline/Polygonal/Rectangular/Invert clip] <Rectangular>:".to_string()
            }
            Step::RectFirst => "Specify first corner point:".to_string(),
            Step::RectSecond => "Specify opposite corner point:".to_string(),
            Step::PolyPoints => match self.points.len() {
                0 => "Specify first point:".to_string(),
                1 | 2 => "Specify next point or [Undo]:".to_string(),
                _ => "Specify next point or [Close/Undo]:".to_string(),
            },
            Step::Polyline => "Select polyline:".to_string(),
        }
    }

    fn options(&self) -> Vec<CmdOption> {
        match self.step {
            Step::Option => vec![
                CmdOption::new("ON", "ON"),
                CmdOption::new("OFF", "OFF"),
                CmdOption::new("Delete", "D"),
                CmdOption::new("New boundary", "N"),
            ],
            Step::DeleteOld if self.image_mode => {
                vec![CmdOption::new("No", "N"), CmdOption::new("Yes", "Y")]
            }
            Step::DeleteOld => vec![CmdOption::new("Yes", "Y"), CmdOption::new("No", "N")],
            Step::Mode => vec![
                CmdOption::new("Select polyline", "S"),
                CmdOption::new("Polygonal", "P"),
                CmdOption::new("Rectangular", "R"),
                CmdOption::new("Invert clip", "I"),
            ],
            Step::PolyPoints if self.points.len() >= 3 => {
                vec![CmdOption::new("Close", "C"), CmdOption::new("Undo", "U")]
            }
            Step::PolyPoints if !self.points.is_empty() => vec![CmdOption::new("Undo", "U")],
            _ => Vec::new(),
        }
    }

    fn input_kind(&self) -> InputKind {
        match self.step {
            Step::Option | Step::DeleteOld | Step::Mode => InputKind::SingleToken,
            _ => InputKind::Point,
        }
    }

    fn point_step_accepts_keywords(&self) -> bool {
        self.step == Step::PolyPoints
    }

    fn needs_entity_pick(&self) -> bool {
        matches!(self.step, Step::Select | Step::Polyline)
    }

    fn inject_before_entity_pick(&self) -> bool {
        true
    }

    fn inject_picked_entity(&mut self, entity: EntityType) {
        self.picked = Some(entity);
    }

    fn on_entity_pick(&mut self, handle: Handle, _pt: DVec3) -> CmdResult {
        let picked = self.picked.take();
        match self.step {
            Step::Select if self.image_mode => match picked {
                Some(EntityType::RasterImage(image)) => {
                    self.handle = handle;
                    self.image = Some(image);
                    self.step = Step::Option;
                    CmdResult::NeedPoint
                }
                // Anything else: the prompt again, as the reference does.
                _ => CmdResult::NeedPoint,
            },
            Step::Select => match picked {
                Some(EntityType::Underlay(u)) if u.underlay_type == self.kind => {
                    self.handle = handle;
                    self.underlay = Some(u);
                    self.step = Step::Option;
                    CmdResult::NeedPoint
                }
                _ => CmdResult::ReportError(format!(
                    "Object selected was not a {} underlay.",
                    self.kind_name()
                )),
            },
            Step::Polyline => {
                let outline = match picked {
                    Some(EntityType::LwPolyline(pl)) if pl.vertices.len() >= 3 => Some((
                        pl.vertices.iter().map(|v| (v.location.x, v.location.y, v.bulge)).collect::<Vec<_>>(),
                        pl.is_closed,
                        pl.elevation,
                    )),
                    Some(EntityType::Polyline2D(pl)) if pl.vertices.len() >= 3 => Some((
                        pl.vertices
                            .iter()
                            .map(|v| (v.location.x, v.location.y, v.bulge))
                            .collect::<Vec<_>>(),
                        pl.is_closed(),
                        pl.elevation,
                    )),
                    _ => None,
                };
                match outline {
                    Some((vertices, closed, z)) => {
                        let world: Vec<DVec3> = flatten_outline(&vertices, closed)
                            .into_iter()
                            .map(|p| DVec3::new(p[0], p[1], z))
                            .collect();
                        self.apply_boundary(&world, false)
                    }
                    None => CmdResult::ReportError("Invalid object selected.".to_string()),
                }
            }
            _ => CmdResult::NeedPoint,
        }
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        match self.step {
            Step::RectFirst => {
                self.points = vec![pt];
                self.step = Step::RectSecond;
                CmdResult::NeedPoint
            }
            Step::RectSecond => {
                let first = self.points[0];
                self.apply_boundary(&Self::rectangle(first, pt), true)
            }
            Step::PolyPoints => {
                self.points.push(pt);
                CmdResult::NeedPoint
            }
            _ => CmdResult::NeedPoint,
        }
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        Some(match self.step {
            Step::Option => self.option(text),
            Step::DeleteOld => match text.trim().to_ascii_uppercase().as_str() {
                "" | "Y" | "YES" => self.enter_mode(),
                "N" | "NO" => match (self.image.clone(), self.underlay.clone()) {
                    (Some(image), _) => self.finish_image(image),
                    (None, Some(underlay)) => self.finish(underlay),
                    _ => CmdResult::Cancel,
                },
                _ => CmdResult::ReportError("Invalid option keyword.".to_string()),
            },
            Step::Mode => self.mode(text),
            Step::PolyPoints => match text.trim().to_ascii_uppercase().as_str() {
                "U" | "UNDO" => {
                    self.points.pop();
                    CmdResult::NeedPoint
                }
                "C" | "CLOSE" if self.points.len() >= 3 => {
                    let points = self.points.clone();
                    self.apply_boundary(&points, false)
                }
                _ => return None,
            },
            _ => return None,
        })
    }

    fn on_enter(&mut self) -> CmdResult {
        match self.step {
            Step::Option => self.option(""),
            Step::DeleteOld => self.enter_mode(),
            Step::Mode => self.mode(""),
            Step::PolyPoints if self.points.len() >= 3 => {
                let points = self.points.clone();
                self.apply_boundary(&points, false)
            }
            Step::PolyPoints => CmdResult::NeedPoint,
            // A corner is asked again, as the reference does.
            Step::RectFirst | Step::RectSecond => CmdResult::NeedPoint,
            _ => CmdResult::Cancel,
        }
    }

    fn on_mouse_move(&mut self, pt: DVec3) -> Option<WireModel> {
        let ring: Vec<DVec3> = match self.step {
            Step::RectSecond => Self::rectangle(self.points[0], pt),
            Step::PolyPoints if !self.points.is_empty() => {
                let mut ring = self.points.clone();
                ring.push(pt);
                ring
            }
            _ => return None,
        };
        let mut points: Vec<[f64; 3]> = ring.iter().map(|p| p.to_array()).collect();
        points.push(points[0]);
        Some(WireModel::solid_f64("pdf_clip_boundary".into(), points, WireModel::PREVIEW, false))
    }
}

inventory::submit!(crate::command::CommandRegistration {
    names: &["PDFCLIP", "DWFCLIP", "DGNCLIP", "IMAGECLIP"]
});

#[cfg(test)]
mod tests {
    use super::*;
    use codec::entities::{LwPolyline, LwVertex, Polyline2D, Vertex2D};
    use codec::types::Vector3;

    /// The clip boundary the command stores after picking `entity` as the
    /// boundary polyline (PDFCLIP "Select polyline").
    fn boundary_after_pick(entity: EntityType) -> Result<Vec<Vector2>, String> {
        let mut command = PdfClipCommand::for_underlay(Handle::NULL, Underlay::pdf_at(Vector3::ZERO));
        // New boundary, then the mode prompt's Select polyline (S).
        let _ = command.option("N");
        let first = command.mode("S");
        if !matches!(first, CmdResult::NeedPoint) {
            return Err("the S option did not ask for the polyline".to_string());
        }
        command.inject_picked_entity(entity);
        match command.on_entity_pick(Handle::NULL, DVec3::ZERO) {
            CmdResult::UpdateEntityAndFinish {
                entity: EntityType::Underlay(underlay),
                ..
            } => Ok(underlay.clip_boundary_vertices),
            CmdResult::ReportError(message) => Err(message),
            CmdResult::NeedPoint => Err("the pick asked for a point again".to_string()),
            CmdResult::Cancel => Err("the command was cancelled".to_string()),
            _ => Err("the pick gave another result".to_string()),
        }
    }

    /// PT1-009: a bulge segment of a clip polyline is the exact arc, not its
    /// chord, so the stored boundary passes through the arc's midpoint.
    #[test]
    fn a_bulge_segment_of_a_clip_polyline_keeps_its_arc() {
        // A half circle on the chord (0,0)-(10,0), centre (5,0), radius 5.
        let mut pl = LwPolyline::new();
        pl.vertices.push(LwVertex { bulge: 1.0, ..LwVertex::new(Vector2::new(0.0, 0.0)) });
        pl.vertices.push(LwVertex::new(Vector2::new(10.0, 0.0)));
        pl.vertices.push(LwVertex::new(Vector2::new(10.0, 10.0)));
        let boundary = boundary_after_pick(EntityType::LwPolyline(pl)).expect("accepted");
        let on_arc = boundary.iter().any(|p| {
            let (dx, dy) = (p.x - 5.0, p.y);
            (dx.hypot(dy) - 5.0).abs() < 1e-6 && dy.abs() > 4.9
        });
        assert!(on_arc, "the arc's midpoint is on the boundary, not only the chord");
    }

    /// PT1-009: a 2D heavy POLYLINE is accepted as a clip boundary too.
    #[test]
    fn a_2d_polyline_is_accepted_as_a_clip_boundary() {
        let mut pl = Polyline2D::new();
        for (x, y) in [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)] {
            pl.vertices.push(Vertex2D::new(Vector3::new(x, y, 0.0)));
        }
        let boundary = boundary_after_pick(EntityType::Polyline2D(pl)).expect("accepted");
        assert_eq!(boundary.len(), 4);
    }

    /// PT1-008: a rectangle picked on a rotated image clips to its four mapped
    /// corners, as a polygon, not to the box around them.
    #[test]
    fn a_rectangle_clip_on_a_rotated_image_keeps_its_four_corners() {
        let mut image = RasterImage::with_size(
            "rotated.png",
            Vector3::new(0.0, 0.0, 0.0),
            100.0,
            100.0,
            100.0,
            100.0,
        );
        let angle = 30f64.to_radians();
        image.u_vector = Vector3::new(angle.cos(), angle.sin(), 0.0);
        image.v_vector = Vector3::new(-angle.sin(), angle.cos(), 0.0);
        let command = PdfClipCommand::for_image(Handle::NULL, image);
        let corners = PdfClipCommand::rectangle(DVec3::new(0.0, 0.0, 0.0), DVec3::new(50.0, 50.0, 0.0));
        match command.apply_boundary(&corners, true) {
            CmdResult::UpdateEntityAndFinish {
                entity: EntityType::RasterImage(image),
                ..
            } => {
                let boundary = image.clip_boundary;
                assert_eq!(boundary.clip_type, codec::entities::ClipType::Polygonal, "a rotated rectangle is a polygon");
                assert_eq!(boundary.vertices.len(), 5, "its four corners, closed");
            }
            _ => panic!("the clip was not applied to the image"),
        }
    }
}
