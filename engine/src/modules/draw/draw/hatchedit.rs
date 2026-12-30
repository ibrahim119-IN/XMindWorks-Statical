// HATCHEDIT — edit an existing hatch entity's pattern, scale, or angle.
//
// Workflow:
//   1. Pick or pre-select a Hatch entity.
//   2. Enter options:
//        P <name>     — change pattern (ANSI31, SOLID, etc.)
//        S <value>    — change scale
//        A <degrees>  — change angle
//      Press Enter to apply changes.

use codec::Handle;
use glam::DVec3;
use crate::t;

use crate::command::{CadCommand, CmdResult, HatchEditOperation};
use super::hatch::{
    gradient_prompt_code, read_gradient_code, read_hatch_angle, read_hatch_pattern, read_hatch_scale,
    read_yes_no,
};
use crate::scene::model::hatch_model::GradientKind;

/// A gradient hatch being edited: its name, angle (radians) and centring. Its colours
/// are kept.
#[derive(Clone, Copy)]
struct GradientEdit {
    kind: GradientKind,
    invert: bool,
    angle: f64,
    centred: bool,
}

enum HatcheditStep {
    PickHatch,
    EditOptions {
        handle: Handle,
        name: String,
        scale: f32,
        angle: f32,
    },
}

/// A typed entry the open prompt does not take: the prompt stays up and the
/// valid entries are named.
fn refused(message: &'static str) -> Option<CmdResult> {
    Some(CmdResult::ReportError(t!(message).into_owned()))
}

pub struct HatcheditCommand {
    step: HatcheditStep,
    origin: Option<(f64, f64)>,
    disassociate: bool,
    store_origin: bool,
    current_origin: [f64; 2],
    origin_plane: kernel::space::Plane,
    origin_bounds: Option<([f64;2],[f64;2])>,
    origin_bounds_unavailable: bool,
    style: Option<codec::entities::HatchStyleType>,
    annotative: Option<bool>,
    annotative_current: bool,
    style_current: codec::entities::HatchStyleType,
    input: Option<&'static str>,
    source_appearance: Option<(codec::types::Color,String,codec::types::Transparency)>,
    current_color: codec::types::Color,
    current_transparency: codec::types::Transparency,
    /// The drawing's current layer, which `.` at the layer prompt means.
    current_layer: String,
    boundary_region: bool,
    association_sources: Option<(crate::command::WorkingPlane,rustc_hash::FxHashMap<Handle,crate::scene::BoundarySource>)>,
    association_paths: Vec<codec::entities::BoundaryPath>,
    association_missed: bool,
    /// The hatch is a gradient: P asks the gradient prompts, not the pattern's.
    gradient: Option<GradientEdit>,
    /// The view's pick aperture, for Remove loop's pick.
    pick_context: Option<crate::command::PointPickContext>,
}

impl HatcheditCommand {
    pub fn new() -> Self {
        Self {
            step: HatcheditStep::PickHatch,
            origin: None,
            disassociate: false,
            store_origin: false,
            origin_bounds: None,
            origin_bounds_unavailable: false,
            current_origin: [0.0, 0.0],
            origin_plane: kernel::space::Plane::from_axes([0.0;3],[1.0,0.0,0.0],[0.0,1.0,0.0]),
            style: None,
            annotative: None,
            annotative_current: false,
            style_current: codec::entities::HatchStyleType::Normal,
            input: None,
            source_appearance: None,
            current_color: codec::types::Color::ByLayer,
            current_transparency: codec::types::Transparency::ByLayer,
            current_layer: "0".into(),
            boundary_region: false,
            association_sources: None,
            association_paths: Vec::new(),
            association_missed: false,
            gradient: None,
            pick_context: None,
        }
    }

    pub fn with_handle(
        handle: Handle,
        name: String,
        scale: f32,
        angle: f32,
        annotative: bool,
    ) -> Self {
        Self {
            step: HatcheditStep::EditOptions {
                handle,
                name,
                scale,
                angle,
            },
            origin: None,
            disassociate: false,
            store_origin: false,
            origin_bounds: None,
            origin_bounds_unavailable: false,
            current_origin: [0.0, 0.0],
            origin_plane: kernel::space::Plane::from_axes([0.0;3],[1.0,0.0,0.0],[0.0,1.0,0.0]),
            style: None,
            annotative: None,
            annotative_current: annotative,
            style_current: codec::entities::HatchStyleType::Normal,
            input: None,
            source_appearance: None,
            current_color: codec::types::Color::ByLayer,
            current_transparency: codec::types::Transparency::ByLayer,
            current_layer: "0".into(),
            boundary_region: false,
            association_sources: None,
            association_paths: Vec::new(),
            association_missed: false,
            gradient: None,
            pick_context: None,
        }
    }

    fn apply_result(&self, operation: HatchEditOperation) -> Option<CmdResult> {
        let HatcheditStep::EditOptions {
            handle,
            name,
            scale,
            angle,
        } = &self.step
        else {
            return None;
        };
        Some(CmdResult::HatcheditApply {
            handle: *handle,
            name: name.clone(),
            scale: *scale,
            angle: *angle,
            operation,
        })
    }

    pub fn for_association(handle:Handle,name:String,scale:f32,angle:f32,plane:crate::command::WorkingPlane,sources:rustc_hash::FxHashMap<Handle,crate::scene::BoundarySource>)->Self {
        let mut command=Self::with_handle(handle,name,scale,angle,false);
        command.input=Some("associate-point");command.association_sources=Some((plane,sources));command
    }
    /// HATCHEDIT's Pick points: the internal points the command takes make their loops, on the
    /// hatch's plane, from the drawing's boundary objects. Enter adds the loops to the hatch.
    pub fn for_add_loops(handle:Handle,name:String,scale:f32,angle:f32,plane:crate::command::WorkingPlane,sources:rustc_hash::FxHashMap<Handle,crate::scene::BoundarySource>)->Self {
        let mut command=Self::for_association(handle,name,scale,angle,plane,sources);
        command.input=Some("add-point");command
    }
    fn add_association_rings(&mut self,rings:Vec<Vec<[f64;2]>>,sources:&rustc_hash::FxHashMap<Handle,crate::scene::BoundarySource>) {
        let depths=kernel::geom2d::ring_nesting_depths(&rings);
        let paths=crate::scene::exact_hatch_paths(&rings,&depths,sources,1e-6);
        self.association_missed=paths.is_empty()||paths.len()!=rings.len()||paths.iter().any(|path|path.boundary_handles.is_empty());
        if !self.association_missed {
            for path in paths {if !self.association_paths.contains(&path){self.association_paths.push(path);}}
        }
    }
    pub fn with_appearance(mut self,entity:Option<&codec::EntityType>,current_color:codec::types::Color,current_transparency:codec::types::Transparency)->Self {
        if let Some(codec::EntityType::Hatch(hatch)) = entity {
            if hatch.gradient_color.enabled {
                let (kind, invert) = GradientKind::from_name(&hatch.gradient_color.name);
                self.gradient = Some(GradientEdit {
                    kind,
                    invert,
                    angle: hatch.gradient_color.angle,
                    centred: hatch.gradient_color.shift < 0.5,
                });
            }
        }
        if let Some(codec::EntityType::Hatch(hatch)) = entity {
            self.style_current = hatch.style;
            self.origin_plane = crate::entities::curve::ocs_plane(hatch.normal, hatch.elevation);
            self.origin_bounds = hatch.paths.iter().flat_map(|path| &path.edges)
                .map(crate::entities::hatch::edge_curve).collect::<Option<Vec<_>>>()
                .and_then(|curves| {
                    // Full ellipses use the four axis endpoints as origin anchors,
                    // not their geometric extrema. Keep the general bounds contract
                    // unchanged and aggregate these command-specific anchor segments.
                    let mut anchors = Vec::new();
                    for curve in curves {
                        match curve {
                            kernel::geom2d::Curve::Ellipse(arc) => {
                                if (arc.end_parameter - arc.start_parameter).abs() < std::f64::consts::TAU { return None; }
                                for angle in [0.0, std::f64::consts::FRAC_PI_2] {
                                    anchors.push(kernel::geom2d::Curve::Line(kernel::geom2d::Line {
                                        start: arc.ellipse.point_at(angle),
                                        end: arc.ellipse.point_at(angle + std::f64::consts::PI),
                                    }));
                                }
                            }
                            kernel::geom2d::Curve::Nurbs(_) => return None,
                            other => anchors.push(other),
                        }
                    }
                    kernel::geom2d::analytic_curve_bounds(&anchors)
                });
        }
        self.source_appearance=entity.map(|e|{let c=e.common();(c.color,c.layer.clone(),c.transparency)});
        self.current_color=current_color;self.current_transparency=current_transparency;self
    }

    pub fn with_origin(mut self, origin: [f64; 2]) -> Self { self.current_origin = origin; self }

    /// The drawing's current layer, taken by `.` at the layer prompt.
    pub fn with_current_layer(mut self, layer: String) -> Self { self.current_layer = layer; self }

    /// The first prompt P opens: the gradient's for a gradient hatch, else the pattern's.
    fn properties_input(&self) -> &'static str {
        if self.gradient.is_some() { "gradient-pattern" } else { "pattern" }
    }

    /// The gradient name prompt's answer on HATCHEDIT: `?` lists the names and a GR_ code
    /// picks the kind. Colours are changed with HATCH.
    fn read_gradient_name_answer(&mut self, keyword: &str) -> Option<CmdResult> {
        if keyword == "?" {
            let names: Vec<String> = GradientKind::CHOICES
                .iter()
                .map(|(kind, invert)| format!("{} ({})", kind.choice_label(*invert), gradient_prompt_code(*kind, *invert)))
                .collect();
            return Some(CmdResult::Noted {
                result: Box::new(CmdResult::NeedPoint),
                note: crate::tf!("Gradient names: {}", names.join(", ")).into_owned(),
            });
        }
        if matches!(keyword, "S" | "SINGLE COLOR" | "T" | "TWO COLOR") {
            return refused("HATCHEDIT: a gradient's colours are changed with HATCH.");
        }
        match read_gradient_code(keyword) {
            Some((kind, invert)) => {
                if let Some(gradient) = &mut self.gradient {
                    gradient.kind = kind;
                    gradient.invert = invert;
                }
                self.input = Some("gradient-angle");
                Some(CmdResult::NeedPoint)
            }
            None => Some(CmdResult::ReportError(t!("Unknown gradient name.").into_owned())),
        }
    }

    /// What the Gradient operation applies once the gradient prompts are answered.
    fn apply_gradient(&self) -> Option<CmdResult> {
        let gradient = self.gradient?;
        self.apply_result(HatchEditOperation::Gradient {
            kind: gradient.kind,
            invert: gradient.invert,
            angle: gradient.angle,
            centred: gradient.centred,
        })
    }

    fn update_operation(&self) -> HatchEditOperation {
        HatchEditOperation::Update {
            origin: self.origin,
            store_origin: self.store_origin,
            disassociate: self.disassociate,
            style: self.style,
            annotative: self.annotative,
        }
    }
}

impl CadCommand for HatcheditCommand {
    fn name(&self) -> &'static str {
        "HATCHEDIT"
    }

    /// Select hatch takes a hatch by a click inside its area, as an idle click
    /// selects it, not only by its outline or its pattern lines.
    fn entity_pick_includes_fills(&self) -> bool {
        true
    }

    fn prompt(&self) -> String {
        if let Some(input)=self.input {
            if input == "style" {
                let current = match self.style_current {
                    codec::entities::HatchStyleType::Normal => "Normal",
                    codec::entities::HatchStyleType::Outer => "Outer",
                    codec::entities::HatchStyleType::Ignore => "Ignore",
                };
                return format!("Enter hatching style [Ignore/Outer/Normal] <{current}>:");
            }
            if let Some((color,layer,transparency))=&self.source_appearance {
                match input {
                    "color"=>return format!("New color [Truecolor/. (for use current)] <{color:?}>:"),
                    "layer"=>return format!("Specify layer or [. (for use current)] <{layer}>:"),
                    "transparency"=>return format!("Specify transparency (0-90) or ByLayer/ByBlock <{}>:",match transparency {
                        codec::types::Transparency::ByLayer=>"ByLayer".into(),
                        codec::types::Transparency::ByBlock=>"ByBlock".into(),
                        value=>format!("{:.0}",value.as_percent()*100.0),
                    }),
                    _=>{},
                }
            }
            if let Some(gradient) = self.gradient {
                match input {
                    "gradient-pattern" => {
                        return t!("Enter a pattern name or [?/Solid/User defined/Gradient] <Gradient>:").into_owned();
                    }
                    "gradient-name" => {
                        return t!(
                            "Enter a gradient name or [?/Single color/Two color] <%{current}>:",
                            current = gradient_prompt_code(gradient.kind, gradient.invert)
                        )
                        .into_owned();
                    }
                    "gradient-angle" => {
                        return t!(
                            "Specify an angle for the gradient <%{current}>:",
                            current = crate::entities::common::format_angle(gradient.angle)
                        )
                        .into_owned();
                    }
                    "gradient-centre" => {
                        return t!(
                            "Center the gradient [Yes/No] <%{current}>:",
                            current = if gradient.centred { "Yes" } else { "No" }
                        )
                        .into_owned();
                    }
                    _ => {}
                }
            }
            if let HatcheditStep::EditOptions{name,scale,angle,..}=&self.step {
                match input {
                    "pattern"=>return format!("Enter a pattern name or [Solid] <{name}>:"),
                    "scale"=>return format!("Specify a scale for the pattern <{scale:.4}>:"),
                    "angle"=>return format!("Specify an angle for the pattern <{angle:.4}>:"),
                    _=>{},
                }
            }
            return match input {
                "annotative"=>if self.annotative_current {"Make hatch annotative [Yes/No] <Y>:"} else {"Make hatch annotative [Yes/No] <N>:"},
                "origin" if self.origin_bounds_unavailable=>"Boundary extents unavailable for this geometry. [Use current origin/Set new origin/Default to boundary extents] <Use current origin>:",
                "origin"=>"[Use current origin/Set new origin/Default to boundary extents] <Use current origin>:",
                "origin-extents"=>"[bottom Left/bottom Right/top rIght/top lEft/Center] <bottom Left>:",
                "origin-point"=>"Select point:",
                "origin-store"=>"Store as default origin? [Yes/No] <N>:",
                "pattern"=>"Enter a pattern name or [Solid]:",
                "scale"=>"Specify a scale for the pattern:",
                "angle"=>"Specify an angle for the pattern:",
                "color"=>"New color [Truecolor] <ByLayer>:",
                "truecolor"=>"Specify RGB color (red,green,blue):",
                "layer"=>"Specify layer or [. (for use current)]:",
                "transparency"=>"Specify transparency value (0-90) or ByLayer/ByBlock:",
                "draworder"=>"Enter draw order [do Not change/send to Back/bring to Front/send beHind boundary/bring in front of bounDary] <do Not change>:",
                "boundary-type"=>"Enter type of boundary object [Region/Polyline] <Polyline>:",
                "boundary-associate"=>"Reassociate hatch with new boundary? [Yes/No] <No>:",
                "associate-select"=>"Select boundary objects:",
                "add-select"=>"Select boundary objects to add:",
                "remove-select"=>"Select boundary objects to remove:",
                "associate-point" if self.association_missed=>"No closed boundary found. Specify internal point or [Select objects]:",
                "associate-point"=>"Specify internal point or [Select objects]:",
                "add-point" if self.association_missed=>"No closed boundary found. Specify internal point to add, or press Enter to finish:",
                "add-point"=>"Specify internal point to add a loop, or press Enter to finish:",
                "remove-point"=>"Select a loop to remove, or press Enter to finish:",
                _=>"Specify value:",
            }.into();
        }
        match &self.step {
            HatcheditStep::PickHatch => t!("HATCHEDIT  Select hatch:").into_owned(),
            HatcheditStep::EditOptions {
                name, scale, angle, ..
            } => {
                let scale = format!("{scale:.4}");
                let angle = format!("{angle:.1}");
                t!(
                    "HATCHEDIT  Pattern:%{name}  Scale:%{scale}  Angle:%{angle}  [Style/Origin/Properties/COlor/LAyer/Transparency/DRaw order/ASsociate/DIsassociate/ANnotative/recreate Boundary/separate Hatches] <Properties>:",
                    name = name,
                    scale = scale,
                    angle = angle
                )
                .into_owned()
            }
        }
    }

    fn needs_entity_pick(&self) -> bool {
        matches!(self.step, HatcheditStep::PickHatch)
    }
    fn is_selection_gathering(&self)->bool {matches!(self.input,Some("associate-select"|"add-select"|"remove-select"))}
    fn on_selection_complete(&mut self,handles:Vec<Handle>)->CmdResult {
        match self.input {
            // Picked objects are the boundaries to add or remove; an empty pick
            // leaves the menu unchanged.
            Some("add-select") | Some("remove-select") if handles.is_empty() => {
                self.input=None;
                return CmdResult::NeedPoint;
            }
            Some("add-select") => return self.apply_result(HatchEditOperation::AddBoundaries(handles)).unwrap_or(CmdResult::Cancel),
            Some("remove-select") => return self.apply_result(HatchEditOperation::RemoveBoundaries(handles)).unwrap_or(CmdResult::Cancel),
            _ => {}
        }
        if let Some((_,sources))=&self.association_sources {
            let sources=sources.iter().filter(|(handle,_)|handles.contains(handle)).map(|(handle,source)|(*handle,source.clone())).collect();
            let rings=crate::scene::boundary_faces(&sources,1e-6);
            self.add_association_rings(rings,&sources);
        }
        self.input=Some("associate-point");CmdResult::NeedPoint
    }

    fn on_entity_pick(&mut self, handle: Handle, _pt: DVec3) -> CmdResult {
        if handle.is_null() {
            return CmdResult::NeedPoint;
        }
        // Actual hatch model retrieval happens in commands.rs dispatch.
        // Store handle; name/scale/angle filled in by dispatch.
        self.step = HatcheditStep::EditOptions {
            handle,
            name: String::new(),
            scale: 1.0,
            angle: 0.0,
        };
        CmdResult::NeedPoint
    }

    fn wants_text_input(&self) -> bool {
        matches!(self.step, HatcheditStep::EditOptions { .. })&&!self.is_selection_gathering()
    }

    fn options(&self) -> Vec<crate::command::CmdOption> {
        if self.input==Some("associate-point") {return vec![crate::command::CmdOption::new("Select objects","S")];}
        if let Some(input) = self.input {
            use crate::command::CmdOption;
            return match input {
                "origin" => vec![CmdOption::new("Use current origin", "U"), CmdOption::new("Set new origin", "S"), CmdOption::new("Default to boundary extents", "D")],
                "origin-extents" => vec![CmdOption::new("Bottom left", "L"), CmdOption::new("Bottom right", "R"), CmdOption::new("Top right", "I"), CmdOption::new("Top left", "E"), CmdOption::new("Center", "C")],
                "origin-store" => vec![CmdOption::new("Yes", "Y"), CmdOption::new("No", "N")],
                "style" => vec![CmdOption::new("Ignore", "I"), CmdOption::new("Outer", "O"), CmdOption::new("Normal", "N")],
                "draworder" => vec![CmdOption::new("Do not change", "N"), CmdOption::new("Send to back", "B"), CmdOption::new("Bring to front", "F"), CmdOption::new("Behind boundary", "H"), CmdOption::new("In front of boundary", "D")],
                "annotative" | "boundary-associate" => vec![CmdOption::new("Yes", "Y"), CmdOption::new("No", "N")],
                "boundary-type" => vec![CmdOption::new("Region", "R"), CmdOption::new("Polyline", "P")],
                "color" => vec![
                    CmdOption::new("Truecolor", "T"),
                    CmdOption::new("Current", "."),
                    CmdOption::new("ByLayer", "BYLAYER"),
                    CmdOption::new("ByBlock", "BYBLOCK"),
                    CmdOption::new("Red", "RED"),
                    CmdOption::new("Yellow", "YELLOW"),
                    CmdOption::new("Green", "GREEN"),
                    CmdOption::new("Cyan", "CYAN"),
                    CmdOption::new("Blue", "BLUE"),
                    CmdOption::new("Magenta", "MAGENTA"),
                    CmdOption::new("White", "WHITE"),
                ],
                "layer" => vec![CmdOption::new("Current", ".")],
                "transparency" => vec![
                    CmdOption::new("Current", "."),
                    CmdOption::new("ByLayer", "BYLAYER"),
                    CmdOption::new("ByBlock", "BYBLOCK"),
                ],
                "pattern" => vec![CmdOption::new("Solid", "SOLID")],
                "gradient-name" => vec![CmdOption::new("?", "?")],
                "gradient-centre" => vec![CmdOption::new("Yes", "Y"), CmdOption::new("No", "N")],
                _ => Vec::new(),
            };
        }
        if !matches!(self.step, HatcheditStep::EditOptions { .. }) {
            return Vec::new();
        }
        vec![
            crate::command::CmdOption::new("Style", "S"),
            crate::command::CmdOption::new("Origin", "O"),
            crate::command::CmdOption::new("Properties", "P"),
            crate::command::CmdOption::new("Color", "CO"),
            crate::command::CmdOption::new("Layer", "LA"),
            crate::command::CmdOption::new("Transparency", "T"),
            crate::command::CmdOption::new("Draw order", "DR"),
            crate::command::CmdOption::new("Associate", "AS"),
            crate::command::CmdOption::new("Disassociate", "DI"),
            crate::command::CmdOption::new("Annotative", "AN"),
            crate::command::CmdOption::new("Recreate boundary", "B"),
            crate::command::CmdOption::new("Separate hatches", "H"),
            crate::command::CmdOption::new("Angle", "A"),
            crate::command::CmdOption::new("Add boundary", "+"),
            crate::command::CmdOption::new("Remove boundary", "-"),
            crate::command::CmdOption::new("Pick points", "PT"),
            crate::command::CmdOption::new("Remove loop", "RL"),
            crate::command::CmdOption::enter("Properties"),
        ]
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let keyword=text.trim().to_ascii_uppercase();
        if let Some(input)=self.input {
            use codec::types::{Color,Transparency};
            let appearance=|color,layer,transparency|HatchEditOperation::Appearance{color,layer,transparency};
            match input {
                "origin" => match keyword.as_str() {
                    "U" | "USE" => { self.origin = Some((self.current_origin[0], self.current_origin[1])); return self.apply_result(self.update_operation()); }
                    "S" | "SET" => { self.input = Some("origin-point"); }
                    "D" | "DEFAULT" => {
                        self.origin_bounds_unavailable = self.origin_bounds.is_none();
                        if !self.origin_bounds_unavailable { self.input = Some("origin-extents"); }
                    }
                    _ => return refused("HATCHEDIT: enter U (use current origin), S (set new origin) or D (default to boundary extents)."),
                },
                "origin-extents" => {
                    let Some((min,max)) = self.origin_bounds else {
                        return refused("HATCHEDIT: the boundary extents are unavailable for this hatch.");
                    };
                    let origin = match keyword.as_str() {
                        "L" | "LEFT" => min,
                        "R" | "RIGHT" => [max[0],min[1]],
                        "I" | "TOP RIGHT" => max,
                        "E" | "TOP LEFT" => [min[0],max[1]],
                        "C" | "CENTER" => [min[0]*0.5+max[0]*0.5,min[1]*0.5+max[1]*0.5],
                        _ => return refused("HATCHEDIT: enter L (bottom left), R (bottom right), I (top right), E (top left) or C (center)."),
                    };
                    self.origin = Some((origin[0],origin[1]));
                    self.input = Some("origin-store");
                }
                "origin-point" => {
                    let values: Option<Vec<f64>> = text.split(',').map(|s| s.trim().parse().ok()).collect();
                    if let Some(values) = values.filter(|v| (2..=3).contains(&v.len()) && v.iter().all(|n| n.is_finite())) {
                        return Some(self.on_point(DVec3::new(values[0], values[1], values.get(2).copied().unwrap_or(0.0))));
                    }
                    // Any other entry is a point for the app to resolve (or refuse).
                    return None;
                }
                "origin-store" => {
                    self.store_origin = match keyword.as_str() { "Y" | "YES" => true, "N" | "NO" => false, _ => return refused("HATCHEDIT: enter Y or N to store the origin as the default.") };
                    return self.apply_result(self.update_operation());
                }
                "style" => {
                    self.style = match keyword.as_str() {
                        "I" | "IGNORE" => Some(codec::entities::HatchStyleType::Ignore),
                        "O" | "OUTER" => Some(codec::entities::HatchStyleType::Outer),
                        "N" | "NORMAL" => Some(codec::entities::HatchStyleType::Normal),
                        _ => return refused("HATCHEDIT: enter I (Ignore), O (Outer) or N (Normal)."),
                    };
                    return self.apply_result(self.update_operation());
                }
                "annotative" => {
                    let value = match keyword.as_str() { "Y" | "YES" => true, "N" | "NO" => false, _ => return refused("HATCHEDIT: enter Y or N.") };
                    self.annotative = Some(value);
                    return self.apply_result(self.update_operation());
                }
                "associate-point"=>{
                    if matches!(keyword.as_str(),"S"|"SELECT"|"SELECT OBJECTS") {self.input=Some("associate-select");return Some(CmdResult::NeedPoint);}
                    // Any other entry is an internal point for the app to resolve (or refuse).
                    return None;
                },
                "add-point"=>{
                    if matches!(keyword.as_str(),"S"|"SELECT"|"SELECT OBJECTS") {return refused("HATCHEDIT: pick internal points, or press Enter to finish.");}
                    // Any other entry is an internal point for the app to resolve (or refuse).
                    return None;
                },
                "remove-point"=>{
                    // Any other entry is a point on the loop for the app to resolve (or refuse).
                    return None;
                },
                "color"=>{
                    if matches!(keyword.as_str(),"T"|"TRUECOLOR") {self.input=Some("truecolor");return Some(CmdResult::NeedPoint);}
                    let color=match keyword.as_str(){"."=>Some(self.current_color),"BYLAYER"=>Some(Color::ByLayer),"BYBLOCK"=>Some(Color::ByBlock),
                        "RED"=>Some(Color::Index(1)),"YELLOW"=>Some(Color::Index(2)),"GREEN"=>Some(Color::Index(3)),
                        "CYAN"=>Some(Color::Index(4)),"BLUE"=>Some(Color::Index(5)),"MAGENTA"=>Some(Color::Index(6)),"WHITE"=>Some(Color::Index(7)),
                        n=>n.parse::<i16>().ok().filter(|v|(0..=256).contains(v)).map(Color::from_index)};
                    let Some(color) = color else {
                        return refused("HATCHEDIT: enter T (Truecolor), a color name or number 0-256, . (current), ByLayer or ByBlock.");
                    };
                    return Some(self.apply_result(appearance(Some(color),None,None)).unwrap_or(CmdResult::NeedPoint));
                }
                "truecolor"=>{
                    let rgb:Option<Vec<u8>>=keyword.split(',').map(|s|s.trim().parse().ok()).collect();
                    if let Some(rgb)=rgb.filter(|rgb|rgb.len()==3) {return self.apply_result(appearance(Some(Color::from_rgb(rgb[0],rgb[1],rgb[2])),None,None));}
                    return refused("HATCHEDIT: enter red,green,blue as three whole numbers from 0 to 255.");
                }
                "layer"=>{
                    // `.` is the drawing's current layer.
                    let layer=if text.trim()=="." {self.current_layer.clone()} else {text.trim().to_owned()};
                    if !layer.is_empty(){return self.apply_result(appearance(None,Some(layer),None));}
                },
                "add-select"|"remove-select"=>return refused("HATCHEDIT: pick the boundary objects, or press Enter to finish."),
                "transparency"=>{
                    let value=match keyword.as_str(){"."=>Some(self.current_transparency),"BYLAYER"=>Some(Transparency::BY_LAYER),"BYBLOCK"=>Some(Transparency::BY_BLOCK),
                        n=>n.parse::<u8>().ok().filter(|v|*v<=90).map(|v|Transparency::from_percent(v as f64 / 100.0))};
                    if let Some(value)=value{return self.apply_result(appearance(None,None,Some(value)));}
                    return refused("HATCHEDIT: enter a transparency from 0 to 90, ByLayer or ByBlock.");
                }
                "draworder"=>return match keyword.as_str(){"F"|"FRONT"=>self.apply_result(HatchEditOperation::DrawOrderFront),
                    "H"|"BEHIND"=>self.apply_result(HatchEditOperation::DrawOrderBoundary{above:false}),
                    "D"=>self.apply_result(HatchEditOperation::DrawOrderBoundary{above:true}),
                    "B"|"BACK"=>self.apply_result(HatchEditOperation::DrawOrderBack),"N"|"NOT"=>Some(CmdResult::Cancel),_=>refused("HATCHEDIT: enter N (do not change), B (send to back), F (bring to front), H (behind boundary) or D (in front of boundary).")},
                "boundary-type"=>match keyword.as_str(){
                    "P"|"POLYLINE"=>{self.boundary_region=false;self.input=Some("boundary-associate");},
                    "R"|"REGION"=>{self.boundary_region=true;self.input=Some("boundary-associate");},
                    _=>return refused("HATCHEDIT: enter R (Region) or P (Polyline)."),
                },
                "boundary-associate"=>return match keyword.as_str(){
                    "Y"|"YES"=>self.apply_result(HatchEditOperation::RecreateBoundary{associate:true,region:self.boundary_region}),
                    "N"|"NO"=>self.apply_result(HatchEditOperation::RecreateBoundary{associate:false,region:self.boundary_region}),
                    _=>refused("HATCHEDIT: enter Y or N."),
                },
                "pattern"=>{
                    let entry=match read_hatch_pattern(&keyword){Ok(entry)=>entry,Err(message)=>return Some(CmdResult::ReportError(message))};
                    if let HatcheditStep::EditOptions{name,..}=&mut self.step{*name=entry.name.clone();}
                    if keyword=="SOLID" {return self.apply_result(self.update_operation());}
                    self.input=Some("scale");
                }
                // The angle prompt reads an angle in the drawing's AUNITS (stored in degrees).
                "gradient-pattern" => {
                    if keyword == "G" || keyword == "GRADIENT" {
                        self.input = Some("gradient-name");
                    } else {
                        self.input = Some("pattern");
                        return self.on_text_input(text);
                    }
                }
                "gradient-name" => return self.read_gradient_name_answer(&keyword),
                "gradient-angle" => {
                    let radians = match read_hatch_angle(&keyword) {Ok(radians)=>radians,Err(message)=>return Some(CmdResult::ReportError(message))};
                    if let Some(gradient) = &mut self.gradient {gradient.angle = radians;}
                    self.input = Some("gradient-centre");
                }
                "gradient-centre" => {
                    let centred = match read_yes_no(&keyword) {Ok(centred)=>centred,Err(message)=>return Some(CmdResult::ReportError(message))};
                    if let Some(gradient) = &mut self.gradient {gradient.centred = centred;}
                    return self.apply_gradient();
                }
                "scale"|"angle"=>{
                    if input=="angle" {
                        let radians=match read_hatch_angle(&keyword){Ok(radians)=>radians,Err(message)=>return Some(CmdResult::ReportError(message))};
                        if let HatcheditStep::EditOptions{angle,..}=&mut self.step{*angle=radians.to_degrees() as f32;}
                        return self.apply_result(self.update_operation());
                    }
                    let value=match read_hatch_scale(&keyword){Ok(value)=>value,Err(message)=>return Some(CmdResult::ReportError(message))};
                    if let HatcheditStep::EditOptions{scale,..}=&mut self.step{*scale=value;}
                    self.input=Some("angle");
                },
                _=>{},
            }
            return Some(CmdResult::NeedPoint);
        }
        // Y is the island style and N the annotative choice: typed shorthands for the
        // Style and Annotative chips, opening the same prompts.
        let next=match keyword.as_str(){"O"|"ORIGIN"=>Some("origin"),"S"|"STYLE"|"Y"=>Some("style"),"P"|"PROPERTIES"=>Some(self.properties_input()),"CO"|"COLOR"=>Some("color"),"LA"|"LAYER"=>Some("layer"),
            "AN"|"ANNOTATIVE"|"N"=>Some("annotative"),"T"|"TRANSPARENCY"=>Some("transparency"),"DR"|"DRAW"|"DRAW ORDER"=>Some("draworder"),
            "B"|"BOUNDARY"|"R"|"RECREATE"=>Some("boundary-type"),_=>None};
        if let Some(input)=next {self.input=Some(input);return Some(CmdResult::NeedPoint);}
        if matches!(keyword.as_str(),"H"|"HATCHES"|"SEPARATE") {return self.apply_result(HatchEditOperation::Separate);}
        if matches!(keyword.as_str(),"AS"|"ASSOCIATE"){return self.apply_result(HatchEditOperation::BeginAssociate);}
        // PT, not PI: the command line reads PI as the number pi before the command sees it.
        if matches!(keyword.as_str(),"PT"|"PICK POINTS"){return self.apply_result(HatchEditOperation::BeginAddLoops);}
        if matches!(keyword.as_str(),"RL"|"REMOVE LOOP"){self.input=Some("remove-point");return Some(CmdResult::NeedPoint);}
        if matches!(keyword.as_str(),"DI"|"DISASSOCIATE"){
            self.disassociate=true;return self.apply_result(self.update_operation());
        }
        let (_handle, name, scale, angle) = match &mut self.step {
            HatcheditStep::EditOptions {
                handle,
                name,
                scale,
                angle,
            } => (*handle, name, scale, angle),
            _ => return None,
        };

        let text = text.trim().to_uppercase();

        if text.is_empty() {
            return self.apply_result(self.update_operation());
        }

        // `A` alone opens the angle prompt, which shows the angle in use.
        if text == "A" {
            self.input = Some("angle");
            return Some(CmdResult::NeedPoint);
        }
        // Parse option: P/S/A followed by value
        if let Some(rest) = text.strip_prefix('P') {
            match read_hatch_pattern(rest) {
                Ok(entry) => *name = entry.name.clone(),
                Err(message) => return Some(CmdResult::ReportError(message)),
            }
            return Some(CmdResult::NeedPoint);
        }
        if let Some(rest) = text.strip_prefix('S') {
            match read_hatch_scale(rest) {
                Ok(value) => *scale = value,
                Err(message) => return Some(CmdResult::ReportError(message)),
            }
            return Some(CmdResult::NeedPoint);
        }
        if let Some(rest) = text.strip_prefix('A') {
            // The angle is read in the drawing's AUNITS and stored in degrees.
            match read_hatch_angle(rest) {
                Ok(radians) => *angle = radians.to_degrees() as f32,
                Err(message) => return Some(CmdResult::ReportError(message)),
            }
            return Some(CmdResult::NeedPoint);
        }

        if let Some(rest) = text.strip_prefix('O') {
            let values: Vec<_> = rest
                .trim()
                .split([',', ';', ' '])
                .filter(|part| !part.is_empty())
                .filter_map(|part| part.replace(',', ".").parse::<f64>().ok())
                .collect();
            if values.len() < 2 {
                return refused("HATCHEDIT: the origin needs two coordinates, x,y.");
            }
            self.origin = Some((values[0], values[1]));
            return Some(CmdResult::NeedPoint);
        }
        // Y followed by a style sets it (bare Y opens the style prompt, routed above).
        if let Some(rest) = text.strip_prefix('Y') {
            self.style = match rest.trim() {
                "NORMAL" | "N" => Some(codec::entities::HatchStyleType::Normal),
                "OUTER" | "O" => Some(codec::entities::HatchStyleType::Outer),
                "IGNORE" | "I" => Some(codec::entities::HatchStyleType::Ignore),
                _ => return refused("HATCHEDIT: enter I (Ignore), O (Outer) or N (Normal)."),
            };
            return Some(CmdResult::NeedPoint);
        }
        // + and - take the boundary objects by picking them, not by typed handles.
        if text == "+" {
            self.input = Some("add-select");
            return Some(CmdResult::NeedPoint);
        }
        if text == "-" {
            self.input = Some("remove-select");
            return Some(CmdResult::NeedPoint);
        }

        // Unrecognized: the edit prompt takes only the options it lists.
        refused("HATCHEDIT: enter one of the options listed in the prompt.")
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        if self.input == Some("origin-point") {
            if let Some(point) = self.origin_plane.project(pt.to_array()) {
                if point.iter().all(|value| value.is_finite()) {
                    self.origin = Some((point[0], point[1]));
                    self.input = Some("origin-store");
                }
            }
            return CmdResult::NeedPoint;
        }
        if matches!(self.input, Some("associate-point" | "add-point")) {
            if let Some((plane,sources))=&self.association_sources {
                let point=plane.to_local(pt);
                let sources=sources.clone();
                if let Some(rings)=crate::scene::model::presspull_model::selected_rings(&sources,[point.x,point.y]) {
                    self.add_association_rings(rings,&sources);
                }else{self.association_missed=true;}
            }
            // Pick points adds each loop as it is picked; the command keeps asking until Enter.
            if self.input==Some("add-point") && !self.association_paths.is_empty() {
                let paths=std::mem::take(&mut self.association_paths);
                return self.apply_result(HatchEditOperation::AddLoops(paths)).unwrap_or(CmdResult::Cancel);
            }
        }
        if self.input==Some("remove-point") {
            // Remove loop removes each loop as it is picked; the command keeps asking until Enter.
            return self.apply_result(HatchEditOperation::RemoveLoopAt{point:pt,pick:self.pick_context}).unwrap_or(CmdResult::Cancel);
        }
        CmdResult::NeedPoint
    }
    fn on_enter(&mut self) -> CmdResult {
        match self.input {
            None if matches!(self.step,HatcheditStep::EditOptions{..})=>{
                self.input=Some(self.properties_input());CmdResult::NeedPoint
            }
            Some("gradient-pattern")=>{self.input=Some("gradient-name");CmdResult::NeedPoint}
            Some("gradient-name")=>{self.input=Some("gradient-angle");CmdResult::NeedPoint}
            Some("gradient-angle")=>{self.input=Some("gradient-centre");CmdResult::NeedPoint}
            Some("gradient-centre")=>self.apply_gradient().unwrap_or(CmdResult::Cancel),
            Some("origin")=>{self.origin=Some((self.current_origin[0],self.current_origin[1]));self.apply_result(self.update_operation()).unwrap_or(CmdResult::Cancel)},
            Some("origin-extents")=>{
                if let Some((min,_)) = self.origin_bounds { self.origin=Some((min[0],min[1])); self.input=Some("origin-store"); }
                CmdResult::NeedPoint
            },
            Some("origin-point")=>CmdResult::NeedPoint,
            Some("origin-store")=>self.apply_result(self.update_operation()).unwrap_or(CmdResult::Cancel),
            Some("style")=>{self.style=Some(self.style_current);self.apply_result(self.update_operation()).unwrap_or(CmdResult::Cancel)},
            Some("annotative")=>{self.annotative=Some(self.annotative_current);self.apply_result(self.update_operation()).unwrap_or(CmdResult::Cancel)},
            Some("pattern")=>{
                if matches!(&self.step,HatcheditStep::EditOptions{name,..} if name.eq_ignore_ascii_case("SOLID")) {
                    self.apply_result(self.update_operation()).unwrap_or(CmdResult::Cancel)
                }else{self.input=Some("scale");CmdResult::NeedPoint}
            }
            Some("scale")=>{self.input=Some("angle");CmdResult::NeedPoint}
            Some("angle")=>self.apply_result(self.update_operation()).unwrap_or(CmdResult::Cancel),
            Some("boundary-type")=>{self.boundary_region=false;self.input=Some("boundary-associate");CmdResult::NeedPoint},
            Some("boundary-associate")=>self.apply_result(HatchEditOperation::RecreateBoundary{associate:false,region:self.boundary_region}).unwrap_or(CmdResult::Cancel),
            Some("associate-select")=>{self.input=Some("associate-point");CmdResult::NeedPoint},
            // Enter with nothing picked returns to the edit menu.
            Some("add-select")|Some("remove-select")=>{self.input=None;CmdResult::NeedPoint},
            Some("associate-point")=>if self.association_paths.is_empty(){CmdResult::Cancel}else{
                self.apply_result(HatchEditOperation::AssociatePaths(self.association_paths.clone())).unwrap_or(CmdResult::Cancel)
            },
            // Enter ends the run: each loop was applied as it was picked.
            Some("add-point")|Some("remove-point")=>CmdResult::Finish,
            _=>CmdResult::Cancel,
        }
    }
    fn on_escape(&mut self) -> CmdResult {
        // Escape ends a loop run as Enter does; the loops already picked stay.
        if matches!(self.input, Some("add-point" | "remove-point")) {
            CmdResult::Finish
        } else {
            CmdResult::Cancel
        }
    }

    fn wants_point_pick_context(&self) -> bool {
        self.input == Some("remove-point")
    }

    fn set_point_pick_context(&mut self, context: Option<crate::command::PointPickContext>) {
        self.pick_context = context;
    }

    fn hatchedit_input(&self) -> Option<Option<&'static str>> {
        match self.step {
            HatcheditStep::PickHatch => Some(Some("hatch")),
            HatcheditStep::EditOptions { .. } => Some(self.input),
        }
    }

    fn hatchedit_staged(&self) -> Option<(Handle, String, f32, f32)> {
        match (&self.step, self.input) {
            (HatcheditStep::EditOptions { handle, name, scale, angle }, Some("scale" | "angle")) => {
                Some((*handle, name.clone(), *scale, *angle))
            }
            _ => None,
        }
    }
}

/// HATCHEDIT's pattern edit of a hatch, as the owner applies it and as the Hatch Editor previews
/// it: a different catalog name takes the hatch's origin, scale and angle; the same name is
/// rescaled and rotated about its origin. An empty name leaves the pattern as it is.
pub(crate) fn apply_pattern_edit(
    hatch: &mut codec::entities::Hatch,
    name: &str,
    scale: f32,
    angle: f32,
) {
    if !name.is_empty() && name != hatch.pattern.name {
        // A built-in pattern, else a custom .pat pattern on the search path.
        if let Ok(Some(entry)) = crate::scene::model::hatch_patterns::resolve(name) {
            let custom = !crate::scene::model::hatch_patterns::is_builtin(&entry.name);
            let mut pattern =
                crate::scene::model::hatch_patterns::build_dxf_pattern(
                    &entry,
                );
            crate::entities::hatch::scale_pattern_geometry(
                &mut pattern,
                scale.max(1.0e-6) as f64,
            );
            crate::entities::hatch::rotate_pattern_geometry(
                &mut pattern,
                (angle as f64).to_radians(),
            );
            let origin = hatch.pattern_origin();
            crate::entities::hatch::translate_pattern_geometry(
                &mut pattern,
                origin.x,
                origin.y,
            );
            hatch.pattern = pattern;
            hatch.is_solid = matches!(
                entry.gpu,
                crate::scene::model::hatch_model::HatchPattern::Solid
            );
            hatch.pattern_type = if custom {
                codec::entities::HatchPatternType::Custom
            } else {
                codec::entities::HatchPatternType::Predefined
            };
            hatch.gradient_color.enabled = false;
        }
    } else {
        let requested_scale = scale.max(1.0e-6) as f64;
        if hatch.pattern_scale > 1.0e-12 {
            let factor = requested_scale / hatch.pattern_scale;
            hatch.scale_pattern_about_origin(factor);
        }
        let requested_angle = (angle as f64).to_radians();
        let delta = requested_angle - hatch.pattern_angle;
        hatch.rotate_pattern_about_origin(delta);
    }
    hatch.pattern_scale = scale.max(1.0e-6) as f64;
    hatch.pattern_angle = (angle as f64).to_radians();
}

#[cfg(test)]
mod tests {
    use super::*;
    use codec::entities::hatch::{
        BoundaryEdge, BoundaryPath, EllipticArcEdge, LineEdge,
    };
    use codec::entities::{Hatch, HatchStyleType};
    use codec::types::{Color, Transparency, Vector2};
    use codec::EntityType;

    fn hatch_command() -> HatcheditCommand {
        let mut hatch = Hatch::new();
        hatch.common.handle = Handle::new(7);
        hatch.common.layer = "Boundary".into();
        hatch.common.color = Color::Index(3);
        hatch.common.transparency = Transparency::T_20;
        hatch.style = HatchStyleType::Outer;
        let mut path = BoundaryPath::new();
        for (start, end) in [
            ([1.0, 2.0], [5.0, 2.0]),
            ([5.0, 2.0], [5.0, 6.0]),
            ([5.0, 6.0], [1.0, 6.0]),
            ([1.0, 6.0], [1.0, 2.0]),
        ] {
            path.edges.push(BoundaryEdge::Line(LineEdge {
                start: Vector2::new(start[0], start[1]),
                end: Vector2::new(end[0], end[1]),
            }));
        }
        hatch.paths.push(path);
        let entity = EntityType::Hatch(hatch);
        HatcheditCommand::with_handle(Handle::new(7), "ANSI31".into(), 1.0, 0.0, false)
            .with_appearance(Some(&entity), Color::Index(6), Transparency::T_40)
            .with_origin([9.0, 8.0])
    }

    #[test]
    fn properties_stages_validate_and_apply_pattern_values() {
        let mut command = hatch_command();
        assert!(matches!(command.on_enter(), CmdResult::NeedPoint));
        assert!(command.prompt().contains("ANSI31"));
        assert!(matches!(
            command.on_text_input("missing"),
            Some(CmdResult::ReportError(message)) if message.contains("MISSING")
        ));
        assert!(matches!(
            command.on_text_input("ANSI31"),
            Some(CmdResult::NeedPoint)
        ));
        assert!(matches!(
            command.on_text_input("0"),
            Some(CmdResult::ReportError(_))
        ));
        assert!(matches!(
            command.on_text_input("2.5"),
            Some(CmdResult::NeedPoint)
        ));
        let Some(CmdResult::HatcheditApply {
            name,
            scale,
            angle,
            operation: HatchEditOperation::Update { .. },
            ..
        }) = command.on_text_input("30")
        else {
            panic!("expected a validated hatch update");
        };
        assert_eq!(name, "ANSI31");
        assert_eq!(scale, 2.5);
        assert_eq!(angle, 30.0);
    }

    #[test]
    fn appearance_stages_keep_exact_color_layer_and_transparency_choices() {
        let mut color = hatch_command();
        assert!(matches!(
            color.on_text_input("CO"),
            Some(CmdResult::NeedPoint)
        ));
        assert!(matches!(
            color.on_text_input("red"),
            Some(CmdResult::HatcheditApply {
                operation: HatchEditOperation::Appearance {
                    color: Some(Color::Index(1)),
                    ..
                },
                ..
            })
        ));

        let mut layer = hatch_command();
        assert!(matches!(
            layer.on_text_input("LA"),
            Some(CmdResult::NeedPoint)
        ));
        assert!(matches!(
            layer.on_text_input("CaseSensitiveLayer"),
            Some(CmdResult::HatcheditApply {
                operation: HatchEditOperation::Appearance {
                    layer: Some(value),
                    ..
                },
                ..
            }) if value == "CaseSensitiveLayer"
        ));

        let mut transparency = hatch_command();
        assert!(matches!(
            transparency.on_text_input("T"),
            Some(CmdResult::NeedPoint)
        ));
        assert!(matches!(
            transparency.on_text_input("91"),
            Some(CmdResult::ReportError(message)) if message.contains("0 to 90")
        ));
        assert!(matches!(
            transparency.on_text_input("25"),
            Some(CmdResult::HatcheditApply {
                operation: HatchEditOperation::Appearance {
                    transparency: Some(Transparency::Explicit(64)),
                    ..
                },
                ..
            })
        ));
    }

    #[test]
    fn origin_choices_use_drawing_default_or_analytic_boundary_extents() {
        let mut drawing_default = hatch_command();
        assert!(matches!(
            drawing_default.on_text_input("O"),
            Some(CmdResult::NeedPoint)
        ));
        assert!(matches!(
            drawing_default.on_text_input("U"),
            Some(CmdResult::HatcheditApply {
                operation: HatchEditOperation::Update {
                    origin: Some((9.0, 8.0)),
                    store_origin: false,
                    ..
                },
                ..
            })
        ));

        let mut extents = hatch_command();
        assert!(matches!(
            extents.on_text_input("O"),
            Some(CmdResult::NeedPoint)
        ));
        assert!(matches!(
            extents.on_text_input("D"),
            Some(CmdResult::NeedPoint)
        ));
        assert!(matches!(extents.on_enter(), CmdResult::NeedPoint));
        assert!(matches!(
            extents.on_text_input("Y"),
            Some(CmdResult::HatcheditApply {
                operation: HatchEditOperation::Update {
                    origin: Some((1.0, 2.0)),
                    store_origin: true,
                    ..
                },
                ..
            })
        ));
    }

    #[test]
    fn style_enter_keeps_the_selected_hatch_default() {
        let mut command = hatch_command();
        assert!(matches!(
            command.on_text_input("S"),
            Some(CmdResult::NeedPoint)
        ));
        assert!(matches!(
            command.on_enter(),
            CmdResult::HatcheditApply {
                operation: HatchEditOperation::Update {
                    style: Some(HatchStyleType::Outer),
                    ..
                },
                ..
            }
        ));
    }

    #[test]
    fn full_ellipse_origin_uses_axis_anchor_bounds() {
        let mut hatch = Hatch::new();
        let mut path = BoundaryPath::new();
        path.edges.push(BoundaryEdge::EllipticArc(EllipticArcEdge {
            center: Vector2::new(10.0, 20.0),
            major_axis_endpoint: Vector2::new(3.0, 4.0),
            minor_axis_ratio: 0.4,
            start_angle: 0.0,
            end_angle: std::f64::consts::TAU,
            counter_clockwise: true,
        }));
        hatch.paths.push(path);
        let entity = EntityType::Hatch(hatch);
        let mut command = HatcheditCommand::with_handle(
            Handle::new(7),
            "ANSI31".into(),
            1.0,
            0.0,
            false,
        )
        .with_appearance(Some(&entity), Color::ByLayer, Transparency::ByLayer);

        assert!(matches!(
            command.on_text_input("O"),
            Some(CmdResult::NeedPoint)
        ));
        assert!(matches!(
            command.on_text_input("D"),
            Some(CmdResult::NeedPoint)
        ));
        assert!(matches!(command.on_enter(), CmdResult::NeedPoint));
        assert!(matches!(
            command.on_enter(),
            CmdResult::HatcheditApply {
                operation: HatchEditOperation::Update {
                    origin: Some((7.0, 16.0)),
                    ..
                },
                ..
            }
        ));
    }

    // HATCHEDIT ANGLE reads the typed angle in the drawing's AUNITS: 100 grads
    // is 90 degrees.
    #[test]
    fn typed_pattern_angle_follows_aunits() {
        let mut context = crate::entities::common::unit_context();
        context.aunits = 2;
        crate::entities::common::set_unit_context(context);
        let mut command = hatch_command();
        assert!(matches!(command.on_enter(), CmdResult::NeedPoint));
        assert!(matches!(
            command.on_text_input("ANSI31"),
            Some(CmdResult::NeedPoint)
        ));
        assert!(matches!(
            command.on_text_input("0"),
            Some(CmdResult::ReportError(_))
        ));
        assert!(matches!(
            command.on_text_input("2.5"),
            Some(CmdResult::NeedPoint)
        ));
        let Some(CmdResult::HatcheditApply { angle, .. }) = command.on_text_input("100") else {
            panic!("expected the typed angle to apply");
        };
        assert!((angle - 90.0).abs() < 1e-4, "angle {angle} degrees");
    }

    // Typed values that are not a pattern, scale or angle are reported and the
    // hatch keeps the values it had.
    #[test]
    fn invalid_typed_values_are_reported_and_keep_the_hatch_values() {
        let mut command = hatch_command();
        for text in ["P NOSUCHPATTERN", "S ABC", "S 0", "S -2", "S INF", "A XYZ", "A INF"] {
            assert!(
                matches!(command.on_text_input(text), Some(CmdResult::ReportError(_))),
                "{text}"
            );
        }
        assert!(matches!(
            &command.step,
            HatcheditStep::EditOptions { name, scale, angle, .. }
                if name == "ANSI31" && *scale == 1.0 && *angle == 0.0
        ));
    }

    // The pattern, scale and angle prompts report a bad value and ask again on
    // the same prompt until it is valid.
    #[test]
    fn prompted_values_are_reported_and_asked_again() {
        let mut command = hatch_command();
        assert!(matches!(command.on_enter(), CmdResult::NeedPoint));
        assert_eq!(command.input, Some("pattern"));
        assert!(matches!(
            command.on_text_input("missing"),
            Some(CmdResult::ReportError(message)) if message.contains("MISSING")
        ));
        assert_eq!(command.input, Some("pattern"));
        assert!(matches!(
            command.on_text_input("ANSI31"),
            Some(CmdResult::NeedPoint)
        ));
        assert_eq!(command.input, Some("scale"));
        for text in ["0", "abc", "-1", "inf"] {
            assert!(
                matches!(command.on_text_input(text), Some(CmdResult::ReportError(_))),
                "{text}"
            );
            assert_eq!(command.input, Some("scale"));
        }
        assert!(matches!(
            command.on_text_input("2.5"),
            Some(CmdResult::NeedPoint)
        ));
        assert_eq!(command.input, Some("angle"));
        assert!(matches!(
            command.on_text_input("xyz"),
            Some(CmdResult::ReportError(_))
        ));
        assert_eq!(command.input, Some("angle"));
        let Some(CmdResult::HatcheditApply { scale, angle, .. }) = command.on_text_input("30")
        else {
            panic!("expected the valid angle to apply");
        };
        assert_eq!(scale, 2.5);
        assert_eq!(angle, 30.0);
    }

    /// `A` alone opens the angle prompt, which shows the angle in use. Enter
    /// keeps that angle; a typed angle applies.
    #[test]
    fn a_keyword_alone_opens_the_angle_prompt_which_keeps_or_sets_the_angle() {
        let mut command = hatch_command();
        assert!(matches!(command.on_text_input("A"), Some(CmdResult::NeedPoint)));
        assert_eq!(command.input, Some("angle"));
        assert!(command.prompt().contains("<0.0000>"), "{}", command.prompt());
        assert!(matches!(
            command.on_enter(),
            CmdResult::HatcheditApply { angle, .. } if angle == 0.0
        ));

        let mut typed = hatch_command();
        assert!(matches!(typed.on_text_input("A"), Some(CmdResult::NeedPoint)));
        let Some(CmdResult::HatcheditApply { angle, .. }) = typed.on_text_input("30") else {
            panic!("expected the typed angle to apply");
        };
        assert_eq!(angle, 30.0);
    }

    /// Text a keyword prompt does not take is refused with the valid entries
    /// named, and the prompt stays up.
    #[test]
    fn unknown_text_at_a_keyword_prompt_is_refused_and_the_prompt_stays() {
        for prompt in [
            "origin",
            "origin-extents",
            "origin-store",
            "style",
            "annotative",
            "draworder",
            "boundary-type",
            "boundary-associate",
            "color",
            "truecolor",
            "transparency",
        ] {
            let mut command = hatch_command();
            command.origin_bounds = Some(([0.0, 0.0], [10.0, 10.0]));
            command.input = Some(prompt);
            assert!(
                matches!(command.on_text_input("ZZ"), Some(CmdResult::ReportError(_))),
                "{prompt} did not refuse ZZ"
            );
            assert_eq!(command.input, Some(prompt), "{prompt} lost its prompt");
        }
    }

    /// An unknown option at the edit prompt is refused, and `O` with a
    /// coordinate that is not one says what it needs.
    #[test]
    fn unknown_option_and_bad_origin_coordinates_are_reported() {
        let mut command = hatch_command();
        assert!(matches!(command.on_text_input("ZZ"), Some(CmdResult::ReportError(_))));
        assert_eq!(command.input, None);
        assert!(matches!(
            command.on_text_input("O1"),
            Some(CmdResult::ReportError(message)) if message.contains("x,y")
        ));
    }

    /// A coordinate at the origin point or associate point prompt is left to
    /// the app's point resolver rather than swallowed.
    #[test]
    fn coordinates_at_point_prompts_are_left_to_the_point_resolver() {
        let mut command = hatch_command();
        command.input = Some("origin-point");
        assert!(command.on_text_input("x,y").is_none());
        command.input = Some("associate-point");
        assert!(command.on_text_input("0,0").is_none());
    }

    fn keywords(command: &HatcheditCommand) -> Vec<String> {
        use crate::command::CadCommand;
        command.options().into_iter().map(|option| option.keyword).collect()
    }

    /// Each key the edit menu takes is a chip, and Angle and the boundary
    /// add / remove choices are buttons too.
    #[test]
    fn the_edit_menu_offers_a_chip_for_each_key_it_takes() {
        let chips = keywords(&hatch_command());
        for key in ["S", "O", "P", "CO", "LA", "T", "DR", "AS", "DI", "AN", "B", "H", "A", "+", "-"] {
            assert!(chips.iter().any(|chip| chip == key), "{key} is a chip: {chips:?}");
        }
    }

    /// D duplicated Disassociate (and only set a flag), E duplicated Separate
    /// and F duplicated the draw order choices: the menu refuses them by name.
    #[test]
    fn duplicate_and_flag_only_keys_are_refused_at_the_edit_menu() {
        for key in ["D", "E", "F"] {
            let mut command = hatch_command();
            assert!(
                matches!(command.on_text_input(key), Some(CmdResult::ReportError(_))),
                "{key} is refused"
            );
            assert_eq!(command.input, None, "{key} keeps the menu");
        }
    }

    /// Bare Y opens its own style prompt, whose chips are the three styles,
    /// and a typed Y value that is not a style is refused.
    #[test]
    fn y_opens_the_island_style_prompt_with_the_style_chips() {
        let mut command = hatch_command();
        assert!(matches!(command.on_text_input("Y"), Some(CmdResult::NeedPoint)));
        assert_eq!(command.input, Some("style"));
        let chips = keywords(&command);
        for key in ["I", "O", "N"] {
            assert!(chips.iter().any(|chip| chip == key), "{key} is a style chip: {chips:?}");
        }
        assert!(matches!(
            command.on_text_input("O"),
            Some(CmdResult::HatcheditApply {
                operation: HatchEditOperation::Update {
                    style: Some(HatchStyleType::Outer),
                    ..
                },
                ..
            })
        ));

        let mut typed = hatch_command();
        assert!(matches!(typed.on_text_input("YZ"), Some(CmdResult::ReportError(_))));
    }

    /// N opens the Annotative prompt and R opens the Recreate boundary prompt,
    /// the same prompts their chips open.
    #[test]
    fn n_and_r_open_the_annotative_and_recreate_prompts() {
        let mut command = hatch_command();
        assert!(matches!(command.on_text_input("N"), Some(CmdResult::NeedPoint)));
        assert_eq!(command.input, Some("annotative"));

        let mut command = hatch_command();
        assert!(matches!(command.on_text_input("R"), Some(CmdResult::NeedPoint)));
        assert_eq!(command.input, Some("boundary-type"));
    }

    /// `+` takes the boundary objects by picking them; a typed handle is
    /// refused, and Enter at the pick leaves the menu unchanged.
    #[test]
    fn plus_adds_picked_boundary_objects_and_refuses_typed_handles() {
        let mut command = hatch_command();
        assert!(matches!(command.on_text_input("+30"), Some(CmdResult::ReportError(_))));
        assert_eq!(command.input, None);

        assert!(matches!(command.on_text_input("+"), Some(CmdResult::NeedPoint)));
        assert_eq!(command.input, Some("add-select"));
        assert!(command.is_selection_gathering());
        assert!(command.prompt().contains("Select boundary objects to add"), "{}", command.prompt());
        let picked = vec![Handle::new(0x30), Handle::new(0x31)];
        let CmdResult::HatcheditApply {
            operation: HatchEditOperation::AddBoundaries(handles),
            ..
        } = command.on_selection_complete(picked.clone())
        else {
            panic!("the picked objects are added");
        };
        assert_eq!(handles, picked);

        let mut command = hatch_command();
        command.on_text_input("+");
        assert!(matches!(command.on_enter(), CmdResult::NeedPoint));
        assert_eq!(command.input, None);
    }

    /// `-` removes the picked boundary objects the same way.
    #[test]
    fn minus_removes_picked_boundary_objects() {
        let mut command = hatch_command();
        assert!(matches!(command.on_text_input("-"), Some(CmdResult::NeedPoint)));
        assert_eq!(command.input, Some("remove-select"));
        let picked = vec![Handle::new(0x40)];
        let CmdResult::HatcheditApply {
            operation: HatchEditOperation::RemoveBoundaries(handles),
            ..
        } = command.on_selection_complete(picked.clone())
        else {
            panic!("the picked objects are removed");
        };
        assert_eq!(handles, picked);
    }

    /// The color, layer and transparency prompts take their keywords as chips.
    #[test]
    fn the_appearance_prompts_offer_their_keywords_as_chips() {
        let mut command = hatch_command();
        command.input = Some("color");
        let chips = keywords(&command);
        for key in ["T", ".", "BYLAYER", "BYBLOCK", "RED", "YELLOW", "GREEN", "CYAN", "BLUE", "MAGENTA", "WHITE"] {
            assert!(chips.iter().any(|chip| chip == key), "color {key}: {chips:?}");
        }

        command.input = Some("transparency");
        let chips = keywords(&command);
        for key in [".", "BYLAYER", "BYBLOCK"] {
            assert!(chips.iter().any(|chip| chip == key), "transparency {key}: {chips:?}");
        }
    }

    /// `.` at the layer prompt is the drawing's current layer, not a layer
    /// named ".".
    #[test]
    fn dot_at_the_layer_prompt_uses_the_current_layer() {
        let mut command = hatch_command().with_current_layer("Walls".into());
        command.input = Some("layer");
        assert!(keywords(&command).iter().any(|chip| chip == "."));
        let Some(CmdResult::HatcheditApply {
            operation: HatchEditOperation::Appearance { layer, .. },
            ..
        }) = command.on_text_input(".")
        else {
            panic!("the layer applies");
        };
        assert_eq!(layer.as_deref(), Some("Walls"));
    }
}


// ── Autocomplete registry ─────────────────────────────────
inventory::submit!(crate::command::CommandRegistration { names: &["HATCHEDIT"] });  // HatcheditCommand
