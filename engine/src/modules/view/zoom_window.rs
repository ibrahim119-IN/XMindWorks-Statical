// ZOOM WINDOW command — pick two corners to define the zoom area.

use glam::DVec3;
use crate::t;

use crate::command::{CadCommand, CmdOption, CmdResult};
use crate::modules::{IconKind, ModuleEvent, ToolDef};
use crate::scene::model::wire_model::WireModel;

pub const ICON: IconKind =
    IconKind::Svg(include_bytes!("../../../assets/icons/zoom_window.svg"));

/// Ribbon button: zoom into a rectangle picked by two corners.
pub fn tool() -> ToolDef {
    ToolDef {
        id: "ZOOM_WINDOW",
        label: "Zoom Window",
        icon: ICON,
        event: ModuleEvent::Command("ZOOM WINDOW".to_string()),
    }
}

/// What ZOOM sets the view height to, once its centre is known.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ZoomHeight {
    /// Enter: the height (and so the magnification) stays as it is.
    Keep,
    /// A plain number: the visible height in drawing units.
    Height(f64),
    /// `nX`: a magnification of the current view; 2X halves the height.
    Magnification(f64),
}

/// Reads the height or magnification ZOOM asks for: a plain number is a height
/// in drawing units, `nX` a magnification of the current view. `nXP` is a
/// paper-space scale, which a model view does not take.
pub fn parse_zoom_height(text: &str) -> Result<ZoomHeight, String> {
    let typed = text.trim();
    let upper = typed.to_ascii_uppercase();
    let refusal = || {
        crate::tf!(
            "ZOOM: \"{}\" is not a height or a magnification greater than zero.",
            typed
        )
        .into_owned()
    };
    if upper.ends_with("XP") {
        return Err(
            crate::t!("ZOOM: nXP is a paper-space scale; enter a height or nX here.").into_owned(),
        );
    }
    if let Some(number) = upper.strip_suffix('X') {
        return match crate::app::expr_eval::eval_number(number.trim()) {
            Some(factor) if factor.is_finite() && factor > 0.0 => {
                Ok(ZoomHeight::Magnification(factor))
            }
            _ => Err(refusal()),
        };
    }
    match crate::entities::common::parse_typed_length(typed) {
        Some(height) if height.is_finite() && height > 0.0 => Ok(ZoomHeight::Height(height)),
        _ => Err(refusal()),
    }
}

/// ZOOM Center: a centre point, then a magnification or height, in AutoCAD's order.
pub struct ZoomCenterCommand {
    /// The view height now, shown as the default at the height prompt.
    current_height: f64,
    center: Option<DVec3>,
}

impl ZoomCenterCommand {
    pub fn new(current_height: f64) -> Self {
        Self {
            current_height,
            center: None,
        }
    }
}

impl CadCommand for ZoomCenterCommand {
    fn name(&self) -> &'static str {
        "ZOOM CENTER"
    }

    fn prompt(&self) -> String {
        match self.center {
            None => t!("ZOOM  Specify center point:").into_owned(),
            Some(_) => crate::tf!(
                "ZOOM  Enter magnification or height <{}>:",
                format!("{:.4}", self.current_height)
            )
            .into_owned(),
        }
    }

    fn wants_text_input(&self) -> bool {
        self.center.is_some()
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        if self.center.is_none() {
            self.center = Some(pt);
        }
        CmdResult::NeedPoint
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let center = self.center?;
        Some(match parse_zoom_height(text) {
            Ok(height) => CmdResult::ZoomCentered { center, height },
            Err(message) => CmdResult::ReportError(message),
        })
    }

    fn on_enter(&mut self) -> CmdResult {
        match self.center {
            // Enter at the height prompt keeps the current height.
            Some(center) => CmdResult::ZoomCentered {
                center,
                height: ZoomHeight::Keep,
            },
            None => CmdResult::Cancel,
        }
    }

    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
}

#[cfg(test)]
mod pk1_009_tests {
    use super::*;

    /// PK1-009: the window's corners reach the zoom at full f64 precision. At
    /// UTM scale an f32 round-trip moves them by a quarter metre.
    #[test]
    fn zoom_window_corners_keep_their_f64_coordinates() {
        let mut command = ZoomWindowCommand::new();
        let first = DVec3::new(3_400_000.3, 500_000.7, 0.0);
        let second = DVec3::new(3_400_010.3, 500_010.7, 0.0);
        assert!(matches!(command.on_point(first), CmdResult::NeedPoint));
        match command.on_point(second) {
            CmdResult::ZoomToWindow { p1, p2 } => {
                assert_eq!(p1, first);
                assert_eq!(p2, second);
            }
            _ => panic!("the second corner completes the window"),
        }
    }
}

pub struct ZoomWindowCommand {
    first: Option<DVec3>,
    scale_prompt: bool,
    /// The Window option was chosen: the next pick is the window's first corner.
    window_chosen: bool,
}

impl ZoomWindowCommand {
    pub fn new() -> Self {
        Self {
            first: None,
            scale_prompt: false,
            window_chosen: false,
        }
    }

    /// The first prompt, before any option or corner: AutoCAD's ZOOM listing.
    fn at_first_prompt(&self) -> bool {
        self.first.is_none() && !self.window_chosen && !self.scale_prompt
    }
}

impl CadCommand for ZoomWindowCommand {
    fn name(&self) -> &'static str {
        "ZOOM WINDOW"
    }

    fn prompt(&self) -> String {
        if self.scale_prompt {
            t!("ZOOM  scale factor (e.g. 2 or 0.5):").into_owned()
        } else if self.window_chosen && self.first.is_none() {
            t!("ZOOM WINDOW  Specify first corner:").into_owned()
        } else if self.first.is_none() {
            t!("ZOOM  Specify corner of window, enter a scale factor (nX or nXP), or [All/Center/Dynamic/Extents/Previous/Scale/Window/Object] <real time>:")
                .into_owned()
        } else {
            t!("ZOOM WINDOW  Specify opposite corner:").into_owned()
        }
    }

    fn options(&self) -> Vec<CmdOption> {
        if !self.at_first_prompt() {
            return Vec::new();
        }
        // AutoCAD's listing in its order. The keywords after it were offered
        // before and still work.
        vec![
            CmdOption::new("All", "A"),
            CmdOption::new("Center", "C"),
            CmdOption::new("Dynamic", "D"),
            CmdOption::new("Extents", "E"),
            CmdOption::new("Previous", "P"),
            CmdOption::new("Scale", "S"),
            CmdOption::new("Window", "W"),
            CmdOption::new("Object", "O"),
            CmdOption::new("Extents All", "EA"),
            CmdOption::new("In", "I"),
            CmdOption::new("Out", "OUT"),
        ]
    }

    fn wants_text_input(&self) -> bool {
        true
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        if self.scale_prompt {
            return Some(CmdResult::Dispatch(format!("ZOOM SCALE {text}")));
        }
        let command = match text.to_uppercase().as_str() {
            "W" | "WINDOW" => {
                self.first = None;
                self.window_chosen = true;
                return Some(CmdResult::NeedPoint);
            }
            "C" | "CENTER" => "ZOOM CENTER",
            "E" | "EXTENTS" => "ZOOM EXTENTS",
            "P" | "PREVIOUS" => "ZOOM PREVIOUS",
            "O" | "OBJECT" => "ZOOM OBJECT",
            "A" | "ALL" => "ZOOM ALL",
            "D" | "DYNAMIC" => "ZOOM DYNAMIC",
            "EA" | "EXTENTS ALL" => "ZOOM EXTENTS ALL",
            "I" | "IN" => "ZOOM IN",
            "OUT" => "ZOOM OUT",
            "S" | "SCALE" => {
                self.first = None;
                self.scale_prompt = true;
                return Some(CmdResult::NeedPoint);
            }
            // A scale factor straight at the first prompt: n, nX or nXP.
            upper if upper.ends_with('X')
                || upper.ends_with("XP")
                || crate::app::expr_eval::eval_number(&upper).is_some() =>
            {
                return Some(CmdResult::Dispatch(format!("ZOOM SCALE {text}")));
            }
            _ => return None,
        };
        Some(CmdResult::Dispatch(command.to_string()))
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        if self.scale_prompt {
            return CmdResult::NeedPoint;
        }
        // The corners stay f64 to the camera: a UTM-scale window must not round (PK1-009).
        if let Some(p1) = self.first {
            CmdResult::ZoomToWindow { p1, p2: pt }
        } else {
            self.first = Some(pt);
            CmdResult::NeedPoint
        }
    }

    fn on_enter(&mut self) -> CmdResult {
        // AutoCAD's default here is real-time zoom (drag). This build's real-time
        // zoom is the wheel, so Enter ends ZOOM quietly, as it did before.
        CmdResult::Cancel
    }

    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }

    fn window_corner_pick(&self) -> bool {
        // Both zoom-window corners are free points; Ortho/Polar must not pin
        // the opposite corner to an axis or the window collapses to a line
        // (#363, same class as #291).
        true
    }

    fn on_mouse_move(&mut self, pt: DVec3) -> Option<WireModel> { let pt = pt.as_vec3();
        let p1 = self.first?.as_vec3();
        let min = p1.min(pt);
        let max = p1.max(pt);
        // Draw a rectangle preview
        Some(WireModel {
            bg_adapt: None,
            point_marker: None,
            taper_widths: Vec::new(),
            pattern_stations: Vec::new(),
            world_width: 0.0,
            depth_override: None,
            display_visible: true,
            snap_only: false,
            plot_visible: true,
            fill_is_3d: false,
            fill_is_2d_solid: false,
            render_instance: None,
            pick_tris: Vec::new(),
            pick_tris_low: Vec::new(),
            dash_from_start: false,
            dash_align_end: None,
            text_verts: Vec::new(),
            name: "zoom_window_preview".into(),
            points: vec![
                [min.x, min.y, 0.0],
                [max.x, min.y, 0.0],
                [max.x, max.y, 0.0],
                [min.x, max.y, 0.0],
                [min.x, min.y, 0.0],
            ],
            points_low: Vec::new(),
            color: WireModel::PREVIEW,
            selected: false,
            pattern_length: 0.0,
            pattern: [0.0; 8],
            line_weight_px: 1.0,
            snap_pts: vec![],
            tangent_geoms: vec![],
            aci: 0,
            key_vertices: vec![],
            aabb: WireModel::UNBOUNDED_AABB,
            plinegen: true,
            fill_tris: vec![],
            fill_tris_low: Vec::new(),
        
            ..Default::default()
})
    }
}
