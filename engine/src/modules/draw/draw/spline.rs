// Spline tool — ribbon definition + interactive command.
//
// Command:  SPLINE (SPL)
//   Click to add fit points. Enter (≥2 pts) → commits EntityType::Spline.

use crate::t;
use codec::types::Vector3;
use codec::{CadDocument, EntityType, Handle, Spline};
use std::collections::HashMap;

use crate::command::{CadCommand, CmdResult};
use crate::modules::{IconKind, ModuleEvent, ToolDef};
use crate::scene::model::wire_model::WireModel;
use glam::DVec3;

#[allow(dead_code)]
pub fn tool() -> ToolDef {
    ToolDef {
        id: "SPLINE",
        label: "Spline",
        icon: IconKind::Svg(include_bytes!("../../../../assets/icons/spline.svg")),
        event: ModuleEvent::Command("SPLINE".to_string()),
    }
}

pub struct SplineCommand {
    pts: Vec<DVec3>,
    control_vertices: bool,
    choosing_method: bool,
    choosing_knots: bool,
    choosing_tangent: bool,
    knot_parameterization: i32,
    begin_tangent: Vector3,
    end_tangent: Vector3,
    choosing_objects: bool,
    convertible: HashMap<Handle, Spline>,
    selected_objects: Vec<Handle>,
    choosing_degree: bool,
    degree: usize,
    /// The toLerance setting: the fit tolerance, stored with the fit points as
    /// DXF group 44. Zero interpolates the fit points exactly.
    fit_tolerance: f64,
    choosing_tolerance: bool,
}

impl SplineCommand {
    pub fn new() -> Self {
        Self {
            pts: Vec::new(),
            control_vertices: false,
            choosing_method: false,
            choosing_knots: false,
            choosing_tangent: false,
            knot_parameterization: 0,
            begin_tangent: Vector3::ZERO,
            end_tangent: Vector3::ZERO,
            choosing_objects: false,
            convertible: HashMap::new(),
            selected_objects: Vec::new(),
            choosing_degree: false,
            degree: 3,
            fit_tolerance: 0.0,
            choosing_tolerance: false,
        }
    }

    pub fn control_vertices() -> Self {
        Self {
            control_vertices: true,
            ..Self::new()
        }
    }

    pub fn with_document(mut self, document: &CadDocument) -> Self {
        self.convertible = document.entities().filter_map(|entity| {
            spline_from_polyline(entity).map(|spline| (entity.common().handle, spline))
        }).collect();
        self
    }

    /// The line AutoCAD shows when SPLINE starts, with the Method and Knots that
    /// will apply.
    pub fn settings_line(&self) -> String {
        let method = if self.control_vertices { "CV" } else { "Fit" };
        format!("Current settings: Method={method}   Knots={}", self.knots_name())
    }

    fn knots_name(&self) -> &'static str {
        match self.knot_parameterization {
            1 => "Square root",
            2 => "Uniform",
            _ => "Chord",
        }
    }

    fn build(&self, closed: bool) -> Option<EntityType> {
        if self.pts.len() < 2 {
            return None;
        }
        let mut spline = if self.control_vertices {
            let points: Vec<_> = self.pts.iter().map(|point| point.to_array()).collect();
            control_spline(&points, self.degree.min(points.len() - 1), closed)?
        } else if !closed && self.fit_tolerance > 0.0 && self.pts.len() >= 4 {
            match approximate_fit_spline(&self.pts, self.fit_tolerance, self.knot_parameterization) {
                Some(spline) => spline,
                // The fit points themselves lie within any tolerance, so the
                // interpolation is an honest fallback.
                None => {
                    let mut fit = make_spline(&self.pts, closed);
                    fit.fit_tolerance = self.fit_tolerance;
                    fit
                }
            }
        } else {
            let mut fit = make_spline(&self.pts, closed);
            fit.fit_tolerance = self.fit_tolerance;
            fit
        };
        spline.knot_parameterization = self.knot_parameterization;
        // The tolerance fit is a least-squares curve with no constrained ends, so
        // it cannot honour tangents: it stores none, and `commit` says so.
        if self.fit_tolerance <= 0.0 {
            spline.begin_tangent = self.begin_tangent;
            spline.end_tangent = self.end_tangent;
        }
        Some(EntityType::Spline(spline))
    }

    /// Ends the command with `entity`. When a fit tolerance dropped tangents the
    /// user set, the command line says so once, here at the commit.
    fn commit(&self, entity: EntityType) -> CmdResult {
        let result = CmdResult::CommitAndExit(entity);
        if self.fit_tolerance > 0.0
            && (self.begin_tangent != Vector3::ZERO || self.end_tangent != Vector3::ZERO)
        {
            return CmdResult::Noted {
                result: Box::new(result),
                note: "SPLINE: a fit tolerance cannot use tangents, so the spline is fitted without them.".to_string(),
            };
        }
        result
    }
}

/// The cubic spline the toLerance setting asks for: a least-squares approximation
/// of `pts` whose control points keep every fit point within `tolerance` (see
/// the kernel's `approximate_open`). The control points, knots and fit points
/// are stored as AutoCAD stores them, so the curve is drawn from the control
/// points. `None` when the kernel finds no fit within the tolerance.
fn approximate_fit_spline(pts: &[DVec3], tolerance: f64, knot_parameterization: i32) -> Option<Spline> {
    let points: Vec<[f64; 3]> = pts.iter().map(|point| point.to_array()).collect();
    let parameterization = match knot_parameterization {
        1 => kernel::space::Parameterization::Centripetal,
        2 => kernel::space::Parameterization::Uniform,
        _ => kernel::space::Parameterization::Chord,
    };
    let (curve, _deviation) =
        kernel::space::NurbsCurve3::approximate_fit(&points, tolerance, parameterization)?;
    Some(Spline {
        degree: 3,
        fit_points: pts
            .iter()
            .map(|point| Vector3::new(point.x, point.y, point.z))
            .collect(),
        control_points: curve
            .control_points()
            .iter()
            .map(|p| Vector3::new(p[0], p[1], p[2]))
            .collect(),
        knots: curve.knots().to_vec(),
        fit_tolerance: tolerance,
        ..Default::default()
    })
}

fn control_spline(points: &[[f64; 3]], degree: usize, closed: bool) -> Option<Spline> {
    let curve = kernel::space::NurbsCurve3::from_control_polygon(degree, points, closed)?;
    let mut spline = Spline {
        degree: curve.degree() as i32,
        control_points: curve.control_points().iter().map(|p| Vector3::new(p[0], p[1], p[2])).collect(),
        knots: curve.knots().to_vec(),
        weights: curve.weights().to_vec(),
        ..Default::default()
    };
    spline.flags.closed = closed;
    spline.flags.periodic = closed;
    spline.flags.planar = crate::entities::curve::spline_is_planar(&spline);
    Some(spline)
}

fn spline_from_polyline(entity: &EntityType) -> Option<Spline> {
    let (degree, points, closed, normal) = match entity {
        EntityType::Polyline2D(poly) if poly.flags.is_spline_fit() => {
            let degree = match poly.smooth_surface as i16 { 5 => 2, 6 => 3, _ => return None };
            let plane = crate::entities::curve::ocs_plane(poly.normal, poly.elevation);
            let controls: Vec<_> = poly.vertices.iter().filter(|vertex| vertex.flags.bits() & 16 != 0)
                .map(|vertex| plane.point_at([vertex.location.x, vertex.location.y])).collect();
            (degree, controls, poly.is_closed(), poly.normal)
        }
        EntityType::Polyline3D(poly) if poly.flags.spline_fit => {
            let degree = match poly.smooth_type as i16 { 5 => 2, 6 => 3, _ => return None };
            let controls: Vec<_> = poly.vertices.iter().filter(|vertex| vertex.flags & 16 != 0)
                .map(|vertex| [vertex.position.x, vertex.position.y, vertex.position.z]).collect();
            (degree, controls, poly.is_closed(), poly.normal)
        }
        _ => return None,
    };
    let mut spline = control_spline(&points, degree, closed)?;
    spline.normal = normal;
    spline.common = entity.common().clone();
    spline.common.handle = Handle::NULL;
    Some(spline)
}

/// Store the chosen construction method directly in the persistent spline.
fn make_spline(pts: &[DVec3], closed: bool) -> Spline {
    let mut spline = Spline {
        degree: 3,
        fit_points: pts
            .iter()
            .map(|point| Vector3::new(point.x, point.y, point.z))
            .collect(),
        ..Default::default()
    };
    spline.flags.closed = closed;
    // Closed fit curves use the kernel's periodic interpolation rather than
    // appending a closing straight segment to an open interpolant.
    spline.flags.periodic = closed;
    spline
}

impl CadCommand for SplineCommand {
    fn name(&self) -> &'static str {
        if self.control_vertices {
            "SPLINECV"
        } else {
            "SPLINE"
        }
    }

    fn prompt(&self) -> String {
        if self.choosing_objects { return t!("Select spline-fit polylines:").to_string(); }
        if self.choosing_tolerance {
            return format!("SPLINE  Specify fit tolerance <{:.4}>:", self.fit_tolerance);
        }
        if self.choosing_degree {
            return format!("SPLINE  Enter degree of spline <{}>:", self.degree);
        }
        if self.choosing_method {
            return "SPLINE  Choose creation method [Fit/Control vertices]:".to_string();
        }
        if self.choosing_knots {
            return "SPLINE  Enter knot parameterization [Chord/Square root/Uniform]:".to_string();
        }
        if self.choosing_tangent {
            return if self.pts.len() <= 1 {
                "SPLINE  Specify start tangent:".to_string()
            } else {
                "SPLINE  Specify end tangent:".to_string()
            };
        }
        if self.control_vertices {
            if self.pts.is_empty() {
                return "SPLINE  Specify first control point:".to_string();
            }
            return format!("SPLINE  Specify next point  [{} pts]:", self.pts.len());
        }
        match self.pts.len() {
            0 => "SPLINE  Specify first point or [Method/Knots/Object]:".to_string(),
            1 => "SPLINE  Enter next point or [start Tangency/toLerance]:".to_string(),
            2 => "SPLINE  Enter next point or [end Tangency/toLerance/Undo]:".to_string(),
            _ => "SPLINE  Enter next point or [end Tangency/toLerance/Undo/Close]:".to_string(),
        }
    }

    fn options(&self) -> Vec<crate::command::CmdOption> {
        use crate::command::CmdOption;
        if self.choosing_objects { return Vec::new(); }
        if self.choosing_method {
            return vec![
                CmdOption::new("Fit", "FIT"),
                CmdOption::new("Control vertices", "CV"),
            ];
        }
        if self.choosing_degree || self.choosing_tolerance || self.choosing_tangent {
            return vec![];
        }
        if self.choosing_knots {
            return vec![CmdOption::new("Chord", "CH"), CmdOption::new("Square root", "S"), CmdOption::new("Uniform", "U")];
        }
        if self.pts.is_empty() {
            let mut options = vec![CmdOption::new(t!("Method").as_ref(), "M"), CmdOption::new("Object", "O")];
            if self.control_vertices {
                options.push(CmdOption::new("Degree", "D"));
            } else {
                options.push(CmdOption::new("Knots", "K"));
            }
            return options;
        }
        let mut opts = vec![];
        if !self.control_vertices {
            let tangency = if self.pts.len() == 1 { "start Tangency" } else { "end Tangency" };
            opts.push(CmdOption::new(tangency, "T"));
            opts.push(CmdOption::new("toLerance", "L"));
        }
        // Undo only makes sense once a point beyond the first exists.
        if self.pts.len() >= 2 {
            opts.push(CmdOption::new(t!("Undo").as_ref(), "U"));
        }
        if self.pts.len() >= 3 { opts.push(CmdOption::new(t!("Close").as_ref(), "C")); }
        opts.push(CmdOption::enter(t!("Done").as_ref()));
        opts
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        if self.choosing_objects || self.choosing_method || self.choosing_knots
            || self.choosing_degree || self.choosing_tolerance || !pt.is_finite() {
            return CmdResult::NeedPoint;
        }
        if self.choosing_tangent {
            let Some(anchor) = self.pts.last() else { return CmdResult::NeedPoint; };
            let Some(dir) = (pt - *anchor).try_normalize() else { return CmdResult::NeedPoint; };
            let tangent = Vector3::new(dir.x, dir.y, dir.z);
            if self.pts.len() == 1 { self.begin_tangent = tangent; }
            else { self.end_tangent = tangent; }
            self.choosing_tangent = false;
            if self.pts.len() > 1 {
                return self.build(false).map_or(CmdResult::NeedPoint, |entity| self.commit(entity));
            }
            return CmdResult::NeedPoint;
        }
        if self.pts.last().is_some_and(|last| last.distance_squared(pt) < 1e-20) {
            return CmdResult::NeedPoint;
        }
        self.pts.push(pt);
        CmdResult::NeedPoint
    }

    fn on_enter(&mut self) -> CmdResult {
        if self.choosing_objects {
            let replacements = self.selected_objects.iter().filter_map(|handle| {
                self.convertible.get(handle).map(|spline| (*handle, vec![EntityType::Spline(spline.clone())]))
            }).collect::<Vec<_>>();
            return if replacements.is_empty() { CmdResult::Cancel }
                else { CmdResult::ReplaceMany(replacements, Vec::new()) };
        }

        if self.choosing_method || self.choosing_knots || self.choosing_degree || self.choosing_tolerance {
            self.choosing_degree = false;
            self.choosing_method = false;
            self.choosing_knots = false;
            self.choosing_tolerance = false;
            return CmdResult::NeedPoint;
        }
        if self.choosing_tangent { return CmdResult::NeedPoint; }
        match self.build(false) {
            Some(e) => self.commit(e),
            None => CmdResult::Cancel,
        }
    }

    fn enter_accepts_default_start(&self) -> bool {
        self.pts.is_empty() && !self.choosing_method && !self.choosing_objects
            && !self.choosing_knots && !self.choosing_degree && !self.choosing_tangent
            && !self.choosing_tolerance
    }

    fn is_selection_gathering(&self) -> bool { self.choosing_objects }
    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CmdResult {
        self.selected_objects = handles.into_iter().filter(|handle| self.convertible.contains_key(handle)).collect();
        CmdResult::NeedPoint
    }

    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }

    fn on_undo_step(&mut self) -> Option<CmdResult> {
        if self.pts.is_empty() { return None; }
        self.pts.pop();
        self.end_tangent = Vector3::ZERO;
        self.choosing_tangent = false;
        if self.pts.is_empty() { self.begin_tangent = Vector3::ZERO; }
        Some(CmdResult::NeedPoint)
    }

    fn wants_text_input(&self) -> bool {
        true
    }

    fn point_step_accepts_keywords(&self) -> bool {
        true
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        if self.choosing_tangent { return None; }
        if self.choosing_tolerance {
            // An empty answer keeps the value shown in the prompt, as AutoCAD does.
            let answer = text.trim();
            if answer.is_empty() {
                self.choosing_tolerance = false;
                return Some(CmdResult::NeedPoint);
            }
            return Some(match crate::entities::common::parse_typed_length(answer) {
                Some(value) if value.is_finite() && value >= 0.0 => {
                    self.fit_tolerance = value;
                    self.choosing_tolerance = false;
                    CmdResult::NeedPoint
                }
                _ => CmdResult::ReportError("Fit tolerance must be a number zero or greater.".to_string()),
            });
        }
        if self.choosing_degree {
            self.degree = text.trim().parse::<usize>().ok().filter(|d| (1..=10).contains(d))?;
            self.choosing_degree = false;
            return Some(CmdResult::NeedPoint);
        }
        if self.choosing_knots {
            self.knot_parameterization = match text.trim().to_ascii_uppercase().as_str() {
                "CH" | "CHORD" => 0,
                "S" | "SQUARE" | "SQUAREROOT" => 1,
                "U" | "UNIFORM" => 2,
                _ => return None,
            };
            self.choosing_knots = false;
            return Some(CmdResult::NeedPoint);
        }
        match text.trim().to_uppercase().as_str() {
            "D" | "DEGREE" if self.pts.is_empty() && self.control_vertices => {
                self.choosing_degree = true;
                Some(CmdResult::NeedPoint)
            }
            "K" | "KNOTS" if self.pts.is_empty() && !self.control_vertices => {
                self.choosing_knots = true;
                Some(CmdResult::NeedPoint)
            }
            // Tangency: the start tangent before the second point, the end one after.
            "T" | "TANGENCY" if !self.pts.is_empty() && !self.control_vertices => {
                self.choosing_tangent = true;
                Some(CmdResult::NeedPoint)
            }
            "L" | "TOLERANCE" if !self.pts.is_empty() && !self.control_vertices => {
                self.choosing_tolerance = true;
                Some(CmdResult::NeedPoint)
            }
            "O" | "OBJECT" if self.pts.is_empty() => {
                self.choosing_objects = true;
                Some(CmdResult::NeedPoint)
            }
            "M" | "METHOD" if self.pts.is_empty() => {
                self.choosing_method = true;
                Some(CmdResult::NeedPoint)
            }
            "F" | "FIT" if self.pts.is_empty() => {
                self.control_vertices = false;
                self.choosing_method = false;
                Some(CmdResult::NeedPoint)
            }
            "CV" | "CONTROL" | "CONTROLVERTICES" if self.pts.is_empty() => {
                self.control_vertices = true;
                self.choosing_method = false;
                Some(CmdResult::NeedPoint)
            }
            "C" | "CLOSE" if self.pts.len() >= 3 => match self.build(true) {
                Some(e) => Some(self.commit(e)),
                None => Some(CmdResult::NeedPoint),
            },
            "U" | "UNDO" => {
                self.on_undo_step().or(Some(CmdResult::NeedPoint))
            }
            _ => None,
        }
    }

    fn on_mouse_move(&mut self, pt: DVec3) -> Option<WireModel> {
        if self.pts.is_empty() || self.choosing_objects || self.choosing_method
            || self.choosing_knots || self.choosing_degree || self.choosing_tangent
            || self.choosing_tolerance {
            return None;
        }
        // Preview the committed construction method.
        self.pts.push(pt);
        let entity = self.build(false);
        self.pts.pop();
        let Some(EntityType::Spline(spline)) = entity else { return None; };
        let points = crate::entities::curve::spline_curve(&spline)
            .map(|curve| crate::entities::curve::curve_points(&curve))
            .unwrap_or_else(|| crate::entities::spline::measurement_polyline(&spline));
        Some(WireModel::solid_f64(
            "rubber_band".into(),
            points,
            WireModel::PREVIEW,
            false,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survey_fit_and_control_previews_match_committed_splines() {
        // The existing cubic control polygon translated to the survey point;
        // .6875 = 11/16 and .125 = 1/8 preserve exact double-single endpoints.
        let base = DVec3::new(512345.6875, 3456789.125, 0.0);
        let picked = [
            base,
            base + DVec3::new(1.0, 2.0, 0.0),
            base + DVec3::new(2.0, 2.0, 0.0),
            base + DVec3::X * 3.0,
        ];
        for mut command in [SplineCommand::new(), SplineCommand::control_vertices()] {
            for point in &picked[..3] {
                assert!(matches!(command.on_point(*point), CmdResult::NeedPoint));
            }
            let preview = command.on_mouse_move(picked[3]).expect("pending spline");
            assert!(matches!(command.on_point(picked[3]), CmdResult::NeedPoint));
            let CmdResult::CommitAndExit(EntityType::Spline(spline)) = command.on_enter() else {
                panic!("spline must commit");
            };
            let defining = if command.control_vertices {
                &spline.control_points
            } else {
                &spline.fit_points
            };
            assert_eq!(defining.len(), picked.len());
            for (point, expected) in defining.iter().zip(picked) {
                assert!(DVec3::new(point.x, point.y, point.z).abs_diff_eq(expected, 1e-9));
            }
            let curve = crate::entities::curve::spline_curve(&spline).expect("committed curve");
            let source = crate::entities::curve::curve_points(&curve);
            assert_eq!(preview.points.len(), source.len());
            assert_eq!(preview.points_low.len(), source.len());
            let shown: Vec<DVec3> = preview
                .points
                .iter()
                .zip(&preview.points_low)
                .map(|(high, low)| {
                    DVec3::from_array(high.map(f64::from)) + DVec3::from_array(low.map(f64::from))
                })
                .collect();
            for (point, expected) in shown.iter().zip(source) {
                assert!(point.abs_diff_eq(DVec3::from_array(expected), 1e-6));
            }
            for (point, committed) in [shown[0], shown[shown.len() - 1]]
                .into_iter()
                .zip([defining[0], defining[defining.len() - 1]])
            {
                assert!(point.abs_diff_eq(DVec3::new(committed.x, committed.y, committed.z), 1e-9));
            }
        }
    }

    #[test]
    fn control_vertices_make_a_clamped_finite_spline() {
        let points = [
            DVec3::new(0.0, 0.0, 0.0),
            DVec3::new(1.0, 2.0, 0.0),
            DVec3::new(2.0, 2.0, 0.0),
            DVec3::new(3.0, 0.0, 0.0),
        ];
        let controls: Vec<_> = points.iter().map(|point| point.to_array()).collect();
        let spline = control_spline(&controls, 3, false).expect("valid control polygon");

        assert_eq!(spline.degree, 3);
        assert_eq!(spline.control_points.len(), 4);
        assert_eq!(spline.knots, vec![0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0]);
        assert_eq!(spline.weights, vec![1.0; 4]);
        assert!(crate::entities::curve::spline_curve(&spline).is_some());
    }

    #[test]
    fn fit_options_persist_parameterization_and_endpoint_tangents() {
        let mut command = SplineCommand::new();
        assert!(matches!(command.on_text_input("K"), Some(CmdResult::NeedPoint)));
        assert!(matches!(command.on_text_input("S"), Some(CmdResult::NeedPoint)));
        assert!(matches!(command.on_point(DVec3::ZERO), CmdResult::NeedPoint));
        assert!(matches!(command.on_text_input("T"), Some(CmdResult::NeedPoint)));
        assert!(matches!(command.on_point(DVec3::X), CmdResult::NeedPoint));
        assert!(matches!(command.on_point(DVec3::new(1.0, 1.0, 0.0)), CmdResult::NeedPoint));
        assert!(matches!(command.on_point(DVec3::new(2.0, 0.0, 0.0)), CmdResult::NeedPoint));
        assert!(matches!(command.on_text_input("T"), Some(CmdResult::NeedPoint)));

        let CmdResult::CommitAndExit(EntityType::Spline(spline)) =
            command.on_point(DVec3::new(2.0, 1.0, 0.0))
        else {
            panic!("end tangency must complete the fit spline");
        };
        assert_eq!(spline.knot_parameterization, 1);
        assert_eq!(spline.begin_tangent, Vector3::new(1.0, 0.0, 0.0));
        assert_eq!(spline.end_tangent, Vector3::new(0.0, 1.0, 0.0));
        assert!(crate::entities::curve::spline_curve(&spline).is_some());
    }

    #[test]
    fn a_fit_tolerance_stores_no_tangents_and_says_so_once_at_the_commit() {
        let mut command = SplineCommand::new();
        assert!(matches!(
            command.on_point(DVec3::ZERO),
            CmdResult::NeedPoint
        ));
        assert!(matches!(
            command.on_text_input("T"),
            Some(CmdResult::NeedPoint)
        ));
        assert!(matches!(command.on_point(DVec3::X), CmdResult::NeedPoint));
        for point in [
            DVec3::new(1.0, 2.0, 0.0),
            DVec3::new(3.0, 2.0, 0.0),
            DVec3::new(4.0, 0.0, 0.0),
        ] {
            assert!(matches!(command.on_point(point), CmdResult::NeedPoint));
        }
        assert!(matches!(
            command.on_text_input("L"),
            Some(CmdResult::NeedPoint)
        ));
        assert!(matches!(
            command.on_text_input("0.5"),
            Some(CmdResult::NeedPoint)
        ));

        let CmdResult::Noted { result, note } = command.on_enter() else {
            panic!("a fit tolerance with tangents must say the tangents are not used");
        };
        assert!(note.contains("tangents"), "{note}");
        let CmdResult::CommitAndExit(EntityType::Spline(spline)) = *result else {
            panic!("the fit spline must still be committed");
        };
        assert_eq!(spline.fit_tolerance, 0.5);
        assert_eq!(spline.begin_tangent, Vector3::ZERO);
        assert_eq!(spline.end_tangent, Vector3::ZERO);
        assert!(crate::entities::curve::spline_curve(&spline).is_some());
    }

    #[test]
    fn control_degree_is_clamped_to_the_available_points() {
        let mut command = SplineCommand::control_vertices();
        assert!(matches!(command.on_text_input("D"), Some(CmdResult::NeedPoint)));
        assert!(matches!(command.on_text_input("10"), Some(CmdResult::NeedPoint)));
        for point in [DVec3::ZERO, DVec3::X, DVec3::Y] {
            assert!(matches!(command.on_point(point), CmdResult::NeedPoint));
        }
        let CmdResult::CommitAndExit(EntityType::Spline(spline)) = command.on_enter() else {
            panic!("valid control polygon must commit");
        };
        assert_eq!(spline.degree, 2);
        assert!(!spline.flags.closed);
        assert!(!spline.flags.periodic);
    }

    #[test]
    fn object_conversion_waits_for_enter_and_preserves_the_replacement() {
        let handle = Handle::new(17);
        let converted = control_spline(
            &[[0.0, 0.0, 0.0], [1.0, 2.0, 0.0], [3.0, 0.0, 0.0]],
            2,
            false,
        )
        .expect("valid converted spline");
        let mut command = SplineCommand::new();
        command.convertible.insert(handle, converted.clone());
        assert!(matches!(command.on_text_input("O"), Some(CmdResult::NeedPoint)));
        assert!(command.is_selection_gathering());
        assert!(matches!(
            command.on_selection_complete(vec![handle]),
            CmdResult::NeedPoint
        ));
        assert!(matches!(
            command.on_enter(),
            CmdResult::ReplaceMany(replacements, erased)
                if erased.is_empty()
                    && replacements == vec![(handle, vec![EntityType::Spline(converted)])]
        ));
    }

    #[test]
    fn closed_fitted_polyline_conversion_preserves_a_periodic_spline() {
        use codec::entities::{
            Polyline2D, PolylineFlags, SmoothSurfaceType, Vertex2D, VertexFlags,
        };

        let mut polyline = Polyline2D::new();
        polyline.flags = PolylineFlags::SPLINE_FIT | PolylineFlags::CLOSED;
        polyline.smooth_surface = SmoothSurfaceType::CubicBSpline;
        polyline.common.layer = "DETAIL".into();
        polyline.vertices = [
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(2.0, 0.0, 0.0),
            Vector3::new(2.0, 2.0, 0.0),
            Vector3::new(0.0, 2.0, 0.0),
        ]
        .into_iter()
        .map(|point| {
            let mut vertex = Vertex2D::new(point);
            vertex.flags = VertexFlags::SPLINE_CONTROL;
            vertex
        })
        .collect();

        let spline = spline_from_polyline(&EntityType::Polyline2D(polyline))
            .expect("fitted polyline must convert");
        assert_eq!(spline.degree, 3);
        assert!(spline.flags.closed);
        assert!(spline.flags.periodic);
        assert!(spline.flags.planar);
        assert_eq!(spline.common.layer, "DETAIL");
        assert!(crate::entities::curve::spline_curve(&spline).is_some());
    }

    #[test]
    fn fit_tolerance_option_is_stored_with_the_fit_points_and_round_trips_through_dxf() {
        let mut command = SplineCommand::new();
        assert!(matches!(command.on_point(DVec3::ZERO), CmdResult::NeedPoint));
        assert!(matches!(command.on_point(DVec3::new(5.0, 5.0, 0.0)), CmdResult::NeedPoint));
        assert!(matches!(command.on_text_input("L"), Some(CmdResult::NeedPoint)));
        assert_eq!(command.prompt(), "SPLINE  Specify fit tolerance <0.0000>:");
        // A negative tolerance is refused and the prompt keeps waiting.
        assert!(matches!(command.on_text_input("-1"), Some(CmdResult::ReportError(_))));
        assert!(matches!(command.on_text_input("0.5"), Some(CmdResult::NeedPoint)));
        assert!(matches!(command.on_point(DVec3::new(10.0, 0.0, 0.0)), CmdResult::NeedPoint));
        assert!(matches!(command.on_point(DVec3::new(15.0, 4.0, 0.0)), CmdResult::NeedPoint));
        let CmdResult::CommitAndExit(EntityType::Spline(spline)) = command.on_enter() else {
            panic!("Enter must finish the fit spline");
        };
        assert_eq!(spline.fit_tolerance, 0.5);
        assert_eq!(spline.fit_points.len(), 4);

        let mut document = codec::CadDocument::new();
        document
            .add_entity(EntityType::Spline(spline.clone()))
            .expect("add the fit spline");
        let bytes = codec::DxfWriter::new(&document)
            .write_to_vec()
            .expect("write fit spline DXF");
        let reread = codec::DxfReader::from_reader(std::io::Cursor::new(bytes))
            .expect("open fit spline DXF")
            .read()
            .expect("read fit spline DXF");
        let back = reread
            .entities()
            .find_map(|entity| match entity {
                EntityType::Spline(spline) => Some(spline.clone()),
                _ => None,
            })
            .expect("the spline is written and read back");
        assert_eq!(back.fit_tolerance, 0.5);
        assert_eq!(back.fit_points, spline.fit_points);
    }

    /// The prompts as the AutoCAD 2027 GUI shows them, point by point.
    #[test]
    fn prompts_follow_the_gui_as_points_are_added() {
        let mut command = SplineCommand::new();
        assert_eq!(command.settings_line(), "Current settings: Method=Fit   Knots=Chord");
        assert_eq!(command.prompt(), "SPLINE  Specify first point or [Method/Knots/Object]:");
        assert!(matches!(command.on_point(DVec3::ZERO), CmdResult::NeedPoint));
        assert_eq!(command.prompt(), "SPLINE  Enter next point or [start Tangency/toLerance]:");
        assert!(matches!(command.on_point(DVec3::new(5.0, 15.0, 0.0)), CmdResult::NeedPoint));
        assert_eq!(command.prompt(), "SPLINE  Enter next point or [end Tangency/toLerance/Undo]:");
        assert!(matches!(command.on_point(DVec3::new(10.0, 10.0, 0.0)), CmdResult::NeedPoint));
        assert_eq!(
            command.prompt(),
            "SPLINE  Enter next point or [end Tangency/toLerance/Undo/Close]:"
        );
    }

    #[test]
    fn knots_and_method_show_in_the_settings_line() {
        let mut command = SplineCommand::new();
        assert!(matches!(command.on_text_input("K"), Some(CmdResult::NeedPoint)));
        assert!(matches!(command.on_text_input("S"), Some(CmdResult::NeedPoint)));
        assert_eq!(command.settings_line(), "Current settings: Method=Fit   Knots=Square root");
    }

    /// A wave of fit points with a deterministic wobble, added through the
    /// command. A tolerance above zero stores control points that keep every
    /// fit point within it, and the curve drawn is the one from those control
    /// points.
    #[test]
    fn tolerance_stores_control_points_within_it_and_draws_from_them() {
        let mut command = SplineCommand::new();
        let fit: Vec<DVec3> = (0..9)
            .map(|i| {
                let x = i as f64 * 2.0;
                let wobble = if i % 2 == 0 { 0.2 } else { -0.2 };
                DVec3::new(x, (x * 0.4).sin() * 3.0 + wobble, 0.0)
            })
            .collect();
        for point in &fit {
            assert!(matches!(command.on_point(*point), CmdResult::NeedPoint));
        }
        assert!(matches!(command.on_text_input("L"), Some(CmdResult::NeedPoint)));
        assert!(matches!(command.on_text_input("0.1"), Some(CmdResult::NeedPoint)));
        let CmdResult::CommitAndExit(EntityType::Spline(spline)) = command.on_enter() else {
            panic!("Enter must finish the fit spline");
        };
        assert_eq!(spline.fit_tolerance, 0.1);
        assert_eq!(spline.fit_points.len(), fit.len());
        assert!(
            !spline.control_points.is_empty() && spline.control_points.len() < fit.len(),
            "the approximation stores fewer control points than fit points"
        );
        assert!(!crate::entities::spline::uses_fit_method(&spline));
        assert!(crate::entities::curve::spline_curve(&spline).is_some(), "drawable");
        for point in &fit {
            let gap = gap_to_drawn_curve(&spline, point.x, point.y);
            assert!(gap <= 0.1 + 1e-6, "fit point {point:?} is {gap} from the drawn curve");
        }
    }

    /// The distance from (x, y) to the spline as it is drawn: its NURBS evaluated
    /// densely over the knot domain, not the display tessellation.
    fn gap_to_drawn_curve(spline: &Spline, x: f64, y: f64) -> f64 {
        let curve = crate::modules::draw::modify::spline_ops::spline_to_nurbs(spline)
            .expect("the spline is a curve");
        let (start, end) = curve.domain();
        const SAMPLES: usize = 20_000;
        (0..=SAMPLES)
            .map(|k| {
                let p = curve.point_at(start + (end - start) * k as f64 / SAMPLES as f64);
                ((p[0] - x).powi(2) + (p[1] - y).powi(2)).sqrt()
            })
            .fold(f64::INFINITY, f64::min)
    }

    /// AutoCAD 2027 writes a fit spline with fit points, tolerance 0.5 and its own
    /// control points (capture: plan/autocad/ref/t5b-spline-fit-tol.dxf). The
    /// curve drawn from those control points must keep each fit point within the
    /// tolerance, and must not be the interpolation of the fit points.
    #[test]
    fn autocad_fit_spline_draws_from_its_control_points_within_its_tolerance() {
        let spline = autocad_fit_spline();
        assert_eq!(spline.fit_tolerance, 0.5);
        assert_eq!(spline.fit_points.len(), 4);
        assert_eq!(spline.control_points.len(), 6);
        assert_eq!(spline.knots.len(), 10);
        assert!(!crate::entities::spline::uses_fit_method(&spline));
        assert!(crate::entities::curve::spline_curve(&spline).is_some(), "drawable");
        let mut nearest_to_middle = f64::INFINITY;
        for point in &spline.fit_points {
            let gap = gap_to_drawn_curve(&spline, point.x, point.y);
            assert!(gap <= 0.5 + 1e-6, "fit point {point:?} is {gap} from the AutoCAD curve");
            if point.x == 5.0 {
                nearest_to_middle = gap;
            }
        }
        assert!(
            nearest_to_middle > 1e-4,
            "the curve passes through the fit point (5,5): it is drawn from the fit points"
        );
    }

    /// The DXF written for an approximated spline reads back with the same fit
    /// points, control points, knots and tolerance.
    #[test]
    fn approximated_fit_spline_round_trips_through_dxf() {
        let autocad = autocad_fit_spline();
        let mut command = SplineCommand::new();
        for point in &autocad.fit_points {
            assert!(matches!(command.on_point(DVec3::new(point.x, point.y, point.z)), CmdResult::NeedPoint));
        }
        assert!(matches!(command.on_text_input("L"), Some(CmdResult::NeedPoint)));
        assert!(matches!(command.on_text_input("0.5"), Some(CmdResult::NeedPoint)));
        let CmdResult::CommitAndExit(EntityType::Spline(made)) = command.on_enter() else {
            panic!("Enter must finish the fit spline");
        };
        let mut document = codec::CadDocument::new();
        document
            .add_entity(EntityType::Spline(made.clone()))
            .expect("add the approximated spline");
        let bytes = codec::DxfWriter::new(&document)
            .write_to_vec()
            .expect("write the approximated spline");
        let reread = codec::DxfReader::from_reader(std::io::Cursor::new(bytes))
            .expect("open the DXF")
            .read()
            .expect("read the DXF");
        let back = reread
            .entities()
            .find_map(|entity| match entity {
                EntityType::Spline(spline) => Some(spline.clone()),
                _ => None,
            })
            .expect("the spline is read back");
        assert_eq!(back.fit_tolerance, 0.5);
        assert_eq!(back.fit_points, made.fit_points);
        assert_eq!(back.control_points, made.control_points);
        assert_eq!(back.knots, made.knots);
    }

    /// The spline AutoCAD wrote for `t5b-spline-fit-tol.dxf`, read from the
    /// captured drawing (plan/autocad is kept out of the repository).
    fn autocad_fit_spline() -> Spline {
        let path = r"L:\TYREX_CAD\TYREX-CAD\plan\autocad\ref\t5b-spline-fit-tol.dxf";
        let document = codec::DxfReader::from_file(path)
            .unwrap_or_else(|error| panic!("the AutoCAD capture {path} must be readable: {error}"))
            .read()
            .expect("the AutoCAD capture reads");
        let spline = document.entities().find_map(|entity| match entity {
            EntityType::Spline(spline) => Some(spline.clone()),
            _ => None,
        });
        spline.expect("the capture holds a spline")
    }

    #[test]
    fn duplicate_points_and_point_undo_keep_tangent_state_consistent() {
        let mut command = SplineCommand::new();
        assert!(matches!(command.on_point(DVec3::ZERO), CmdResult::NeedPoint));
        assert!(matches!(command.on_point(DVec3::ZERO), CmdResult::NeedPoint));
        assert_eq!(command.pts.len(), 1);
        assert!(matches!(command.on_text_input("T"), Some(CmdResult::NeedPoint)));
        assert!(matches!(command.on_point(DVec3::X), CmdResult::NeedPoint));
        assert_ne!(command.begin_tangent, Vector3::ZERO);
        assert!(command.on_undo_step().is_some());
        assert!(command.pts.is_empty());
        assert_eq!(command.begin_tangent, Vector3::ZERO);
    }
}

// ── Autocomplete registry ─────────────────────────────────
inventory::submit!(crate::command::CommandRegistration {
    names: &["SPLINE", "SPLINECV"]
}); // SplineCommand

#[cfg(test)]
mod tolerance_input_tests {
    use super::*;

    /// The fit tolerance reads a fraction as the prompt does.
    #[test]
    fn fit_tolerance_reads_a_fraction() {
        let mut command = SplineCommand::new();
        command.choosing_tolerance = true;
        assert!(matches!(command.on_text_input("1/8"), Some(CmdResult::NeedPoint)));
        assert_eq!(command.fit_tolerance, 0.125);
        assert!(!command.choosing_tolerance);
    }
}
