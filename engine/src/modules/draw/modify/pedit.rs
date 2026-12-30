// PEDIT edits polylines and polygon meshes.

use codec::entities::LwVertex;
use codec::types::{Vector2, Vector3};
use codec::{EntityType, Handle};
use glam::DVec3;
use rustc_hash::FxHashMap as HashMap;

use crate::command::{CadCommand, CmdResult};
use crate::entities::common::{parse_typed_angle, parse_typed_length};
use crate::scene::model::wire_model::WireModel;
use crate::t;

const TAU: f64 = std::f64::consts::TAU;
pub use kernel::space::endpoint_join::JoinType;
static JOIN_TYPE: std::sync::Mutex<JoinType> = std::sync::Mutex::new(JoinType::Extend);
static JOIN_FUZZ: std::sync::Mutex<f64> = std::sync::Mutex::new(0.0);

#[cfg(test)]
thread_local! {
    static START_ENTITY_CLONES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn take_start_entity_clones() -> usize {
    START_ENTITY_CLONES.with(|count| count.replace(0))
}

/// What PEDIT knows about a pickable entity, captured at dispatch.
#[derive(Clone, Copy)]
pub struct PeditTarget {
    /// LwPolyline / Polyline2D — a valid edit target.
    pub is_poly: bool,
    /// Line / Arc — offered for conversion on pick.
    pub convertible: bool,
    /// M/N size for a legacy polygon mesh; absent for ordinary polylines.
    pub mesh_size: Option<(usize, usize)>,
    /// Current M/N closure state for a polygon mesh. The option list exposes
    /// only the operation applicable to each direction.
    pub mesh_closed: Option<(bool, bool)>,
}

enum Mode {
    PickTarget,
    MultipleGather,
    MultipleConvert,
    MultipleJoin,
    JoinType,
    Options,
    /// Picked a Line/Arc: asking "Turn it into one? [Yes/No]".
    ConvertPrompt(Handle),
    AwaitWidth,
    AwaitLinetype,
    PolyVertex(usize),
    PolyTangent(usize),
    PolyRange { start: usize, end: usize, split: bool },
    PolyMove(usize),
    PolyInsert(usize),
    PolyWidthStart(usize, f64),
    PolyWidthEnd(usize, f64),
    /// Join: gathering additional segments; Enter merges.
    JoinGather(Vec<Handle>),
    /// Polygon-mesh vertex navigation uses the mesh's row-major control net.
    MeshVertex(usize),
    /// Waiting for the replacement location of the selected mesh vertex.
    MeshVertexMove(usize),
}

pub struct PeditCommand {
    target: Option<Handle>,
    entities: HashMap<u64, EntityType>,
    multiple: Vec<Handle>,
    multiple_history: Vec<Vec<Handle>>,
    pending_multiple: Option<Vec<Handle>>,
    join_fuzz: f64,
    join_type: JoinType,
    info: HashMap<u64, PeditTarget>,
    mode: Mode,
    undo_count: usize,
    vertex_tangents: HashMap<usize, f64>,
    pending_tangents: Option<HashMap<usize, f64>>,
    tangent_history: Vec<HashMap<usize, f64>>,
    mesh_smooth_type: codec::entities::polygon_mesh::SurfaceSmoothType,
    mesh_smooth_density: (i16, i16),
    mesh_vertex_default: isize,
    pending_mesh_closed: Option<(bool, bool)>,
    mesh_closed_history: Vec<Option<(bool, bool)>>,
    /// SPLINETYPE and SPLINESEGS of the drawing, read by PEDIT Spline.
    spline_type: i16,
    spline_segments: i16,
}

impl PeditCommand {
    pub fn new(
        info: HashMap<u64, PeditTarget>,
        surface_type: i16,
        surface_u_density: i16,
        surface_v_density: i16,
    ) -> Self {
        use codec::entities::polygon_mesh::SurfaceSmoothType;

        let mesh_smooth_type = match surface_type {
            5 => SurfaceSmoothType::Quadratic,
            8 => SurfaceSmoothType::Bezier,
            _ => SurfaceSmoothType::Cubic,
        };
        Self {
            target: None,
            entities: HashMap::default(),
            multiple: Vec::new(),
            multiple_history: Vec::new(),
            pending_multiple: None,
            join_fuzz: *JOIN_FUZZ.lock().unwrap_or_else(|error| error.into_inner()),
            join_type: *JOIN_TYPE.lock().unwrap_or_else(|error| error.into_inner()),
            info,
            mode: Mode::PickTarget,
            undo_count: 0,
            vertex_tangents: HashMap::default(),
            pending_tangents: None,
            tangent_history: Vec::new(),
            mesh_smooth_type,
            mesh_smooth_density: (
                surface_u_density.clamp(2, 200),
                surface_v_density.clamp(2, 200),
            ),
            mesh_vertex_default: 1,
            pending_mesh_closed: None,
            mesh_closed_history: Vec::new(),
            spline_type: 6,
            spline_segments: 8,
        }
    }

    /// The drawing's SPLINETYPE and SPLINESEGS, which PEDIT Spline uses for
    /// the curve it generates (defaults 6 and 8 as AutoCAD).
    pub fn with_spline_settings(mut self, spline_type: i16, spline_segments: i16) -> Self {
        self.spline_type = spline_type;
        self.spline_segments = spline_segments;
        self
    }

    /// Adopt a pre-selected entity (pickfirst): a selected polyline skips the
    /// pick step, a selected line/arc goes straight to the convert prompt.
    pub fn with_preselection(mut self, handles: &[Handle]) -> Self {
        let multiple: Vec<_> = handles.iter().copied().filter(|handle| {
            self.info.get(&handle.value()).is_some_and(|info| info.mesh_size.is_none())
        }).collect();
        if multiple.len() > 1 {
            self.target = multiple.first().copied();
            self.mode = if multiple.iter().any(|handle| self.info.get(&handle.value()).is_some_and(|info| info.convertible)) {
                Mode::MultipleConvert
            } else { Mode::Options };
            self.multiple = multiple;
            return self;
        }
        for &h in handles {
            let Some(info) = self.info.get(&h.value()).copied() else {
                continue;
            };
            if info.is_poly {
                self.target = Some(h);
                self.mode = Mode::Options;
                break;
            }
            if info.convertible {
                self.mode = Mode::ConvertPrompt(h);
                break;
            }
        }
        self
    }

    pub fn with_entities(mut self, entities: impl IntoIterator<Item = EntityType>) -> Self {
        self.entities = entities.into_iter().map(|entity| {
            #[cfg(test)]
            START_ENTITY_CLONES.with(|count| count.set(count.get() + 1));
            (entity.common().handle.value(), entity)
        }).collect();
        self
    }

    fn target_3d(&self) -> bool {
        self.target.and_then(|handle| self.entities.get(&handle.value()))
            .is_some_and(|entity| matches!(entity, EntityType::Polyline3D(_)))
    }

    fn multiple_result(&self, result: Option<CmdResult>) -> Option<CmdResult> {
        match result {
            Some(CmdResult::PeditOp { handle, op }) if !self.multiple.is_empty() =>
                Some(CmdResult::PeditOp { handle, op: PeditOp::Multiple(self.multiple.clone(), Box::new(op)) }),
            other => other,
        }
    }

    fn mapped_tangents(&self, op: &PeditOp) -> Option<HashMap<usize, f64>> {
        let count = self.vertex_count();
        match op {
            PeditOp::Reverse => Some(self.vertex_tangents.iter().filter_map(|(&index, &angle)|
                (index < count).then_some((count.saturating_sub(index + 1), (angle + std::f64::consts::PI).rem_euclid(TAU)))).collect()),
            PeditOp::EditVertex { index, insert: true, .. } => Some(self.vertex_tangents.iter().map(|(&old, &angle)|
                (if old > *index { old + 1 } else { old }, angle)).collect()),
            PeditOp::VertexRange { first, last, split } => Some(self.vertex_tangents.iter().filter_map(|(&index, &angle)| {
                if *split {
                    if *first > 0 { (index <= *first).then_some((index, angle)) }
                    else { (index >= *last).then_some((index.saturating_sub(*last), angle)) }
                } else if index > *first && index < *last { None }
                else { Some((if index >= *last { index.saturating_sub(last.saturating_sub(*first + 1)) } else { index }, angle)) }
            }).collect()),
            PeditOp::Fit | PeditOp::FitWithTangents(_) | PeditOp::Decurve | PeditOp::Spline { .. } => Some(HashMap::default()),
            _ => None,
        }
    }

    fn vertex_width(&self, index: usize) -> f64 {
        let entity = self.target.and_then(|handle| self.entities.get(&handle.value()));
        match entity {
            Some(EntityType::LwPolyline(p)) => p.vertices.get(index)
                .map_or(0.0, |v| crate::entities::lwpolyline::vertex_segment_widths(v, p.constant_width).0),
            Some(EntityType::Polyline2D(p)) => p.vertices.get(index)
                .map_or(p.start_width, |v| crate::entities::polyline::polyline2d_vertex_segment_widths(v, p.start_width, p.end_width).0),
            _ => 0.0,
        }
    }

    /// WCS location of a vertex of the polyline being edited.
    fn vertex_world(&self, index: usize) -> Option<DVec3> {
        let entity = self.target.and_then(|handle| self.entities.get(&handle.value()))?;
        let (ocs, n) = match entity {
            EntityType::LwPolyline(p) => {
                let v = p.vertices.get(index)?;
                ((v.location.x, v.location.y, p.elevation), &p.normal)
            }
            EntityType::Polyline2D(p) => {
                let v = p.vertices.get(index)?;
                ((v.location.x, v.location.y, p.elevation), &p.normal)
            }
            EntityType::Polyline3D(p) => {
                let controls = crate::entities::polyline::polyline3d_controls(p);
                let point = controls.get(index)?.position;
                return Some(DVec3::new(point.x, point.y, point.z));
            }
            _ => return None,
        };
        let (x, y, z) = crate::scene::view::transform::ocs_point_to_wcs(ocs, (n.x, n.y, n.z));
        Some(DVec3::new(x, y, z))
    }

    fn vertex_count(&self) -> usize {
        self.target.and_then(|handle| self.entities.get(&handle.value())).map_or(0, |entity| match entity {
            EntityType::LwPolyline(polyline) => polyline.vertices.len(),
            EntityType::Polyline2D(polyline) => polyline.vertices.len(),
            EntityType::Polyline3D(polyline) => crate::entities::polyline::polyline3d_control_vertex_count(polyline),
            _ => 0,
        })
    }
    fn mesh_size(&self) -> Option<(usize, usize)> {
        let handle = self.target?;
        self.info.get(&handle.value())?.mesh_size
    }

    fn mesh_closed(&self) -> Option<(bool, bool)> {
        let handle = self.target?;
        self.info.get(&handle.value())?.mesh_closed
    }

    fn set_mesh_closed(&mut self, m_direction: bool, closed: bool) {
        let Some(handle) = self.target else {
            return;
        };
        let Some(target) = self.info.get_mut(&handle.value()) else {
            return;
        };
        let Some((closed_m, closed_n)) = target.mesh_closed.as_mut() else {
            return;
        };
        if m_direction {
            *closed_m = closed;
        } else {
            *closed_n = closed;
        }
    }

    fn replace_mesh_closed(&mut self, closed: (bool, bool)) {
        let Some(handle) = self.target else {
            return;
        };
        if let Some(target) = self.info.get_mut(&handle.value()) {
            target.mesh_closed = Some(closed);
        }
    }
}

impl PeditCommand {
    /// Whether the target polyline is closed (its option list then offers Open).
    fn target_closed(&self) -> bool {
        self.target
            .and_then(|handle| self.entities.get(&handle.value()))
            .is_some_and(|entity| match entity {
                EntityType::LwPolyline(p) => p.is_closed,
                EntityType::Polyline2D(p) => p.flags.is_closed(),
                EntityType::Polyline3D(p) => p.is_closed(),
                _ => false,
            })
    }

    /// Whether the target polyline generates linetypes along its vertices.
    fn target_linetype_on(&self) -> bool {
        self.target
            .and_then(|handle| self.entities.get(&handle.value()))
            .is_some_and(|entity| match entity {
                EntityType::LwPolyline(p) => p.plinegen,
                EntityType::Polyline2D(p) => p.flags.bits() & 128 != 0,
                _ => false,
            })
    }

    /// The option prompt AutoCAD shows: Close for an open polyline, Open for a
    /// closed one, and both when several are picked (with no Edit vertex).
    fn options_prompt(&self) -> String {
        if self.target_3d() {
            if self.target_closed() {
                "Enter an option [Open/Edit vertex/Spline curve/Decurve/Undo]:".to_string()
            } else {
                "Enter an option [Close/Edit vertex/Spline curve/Decurve/Undo]:".to_string()
            }
        } else if !self.multiple.is_empty() {
            t!("Enter an option [Close/Open/Join/Width/Fit/Spline/Decurve/Ltype gen/Reverse/Undo]:").into_owned()
        } else if self.target_closed() {
            t!("Enter an option [Open/Join/Width/Edit vertex/Fit/Spline/Decurve/Ltype gen/Reverse/Undo]:").into_owned()
        } else {
            t!("Enter an option [Close/Join/Width/Edit vertex/Fit/Spline/Decurve/Ltype gen/Reverse/Undo]:").into_owned()
        }
    }

    /// The result of an undo: when it leaves nothing of this command, AutoCAD
    /// says so.
    fn undone_result(&self) -> CmdResult {
        if self.undo_count == 0 {
            CmdResult::Noted {
                result: Box::new(CmdResult::UndoDocument),
                note: t!("Command has been completely undone.").into_owned(),
            }
        } else {
            CmdResult::UndoDocument
        }
    }
}

impl CadCommand for PeditCommand {
    fn name(&self) -> &'static str {
        "PEDIT"
    }

    /// Edit-vertex steps mark the current vertex with a screen-sized X (#1628).
    fn on_mouse_move(&mut self, _pt: DVec3) -> Option<WireModel> {
        let index = match self.mode {
            Mode::PolyVertex(i)
            | Mode::PolyTangent(i)
            | Mode::PolyMove(i)
            | Mode::PolyInsert(i)
            | Mode::PolyWidthStart(i, _)
            | Mode::PolyWidthEnd(i, _) => i,
            Mode::PolyRange { end, .. } => end,
            _ => return None,
        };
        let origin = self.vertex_world(index)?;
        let at = |dx: f64, dy: f64| {
            let p = origin + DVec3::new(dx, dy, 0.0);
            [p.x, p.y, p.z]
        };
        let h = 0.5;
        let mut wire = WireModel::solid_f64(
            "pedit_vertex_marker".into(),
            vec![at(-h, -h), at(h, h), [f64::NAN; 3], at(-h, h), at(h, -h)],
            WireModel::PREVIEW,
            false,
        );
        wire.point_marker = Some(crate::scene::model::wire_model::PointMarker {
            origin,
            normal: DVec3::Z,
            axis_x: DVec3::X,
            axis_y: DVec3::Y,
            viewport_percent: 3.0,
        });
        Some(wire)
    }

    fn prompt(&self) -> String {
        match &self.mode {
            Mode::PickTarget => t!("Select polyline or [Multiple]:").into_owned(),
            Mode::MultipleGather => t!("Select objects:").into_owned(),
            Mode::MultipleJoin => format!("PEDIT  Join type: {:?}. Enter fuzz distance or [Jointype] <{}>:", self.join_type, self.join_fuzz),
            Mode::JoinType => format!("PEDIT  Enter join type [Extend/Add/Both] <{:?}>:", self.join_type),
            Mode::MultipleConvert => t!("Convert Lines, Arcs and Splines to polylines [Yes/No]? <Y>").into_owned(),
            Mode::ConvertPrompt(_) => t!("Do you want to turn it into one? <Y>").into_owned(),
            Mode::AwaitWidth => t!("Specify new width for all segments:").into_owned(),
            Mode::AwaitLinetype => crate::tf!(
                "Enter polyline linetype generation option [ON/OFF] <{}>:",
                if self.target_linetype_on() { "On" } else { "Off" }
            )
            .into_owned(),
            Mode::JoinGather(_) => t!("Select objects:").into_owned(),
            Mode::MeshVertex(index) => t!(
                "PEDIT  Edit mesh vertex %{vertex}  Enter option:",
                vertex = index + 1
            )
            .into_owned(),
            Mode::MeshVertexMove(index) => t!(
                "PEDIT  Specify new location for mesh vertex %{vertex}:",
                vertex = index + 1
            )
            .into_owned(),
            Mode::PolyVertex(_) if self.target_3d() => "Enter a vertex editing option [Next/Previous/Break/Insert/Move/Regen/Straighten/eXit] <N>:".to_string(),
            Mode::PolyVertex(_) => t!("Enter a vertex editing option [Next/Previous/Break/Insert/Move/Regen/Straighten/Tangent/Width/eXit] <N>:").into_owned(),
            Mode::PolyRange { .. } => t!("Enter an option [Next/Previous/Go/eXit] <N>:").into_owned(),
            Mode::PolyTangent(_) => t!("Specify direction of vertex tangent:").into_owned(),
            Mode::PolyMove(_) => t!("Specify new location for marked vertex:").into_owned(),
            Mode::PolyWidthStart(_, width) => crate::tf!("Specify starting width for next segment <{}>:", width).into_owned(),
            Mode::PolyWidthEnd(_, width) => crate::tf!("Specify ending width for next segment <{}>:", width).into_owned(),
            Mode::PolyInsert(_) => t!("Specify location for new vertex:").into_owned(),
            Mode::Options if self.mesh_size().is_some() => t!("PEDIT  Enter option:").into_owned(),
            Mode::Options => self.options_prompt(),
        }
    }

    fn options(&self) -> Vec<crate::command::CmdOption> {
        use crate::command::CmdOption;
        match &self.mode {
            Mode::PickTarget => vec![CmdOption::new("Multiple", "M")],
            Mode::MultipleConvert => vec![CmdOption::new("Yes", "Y"), CmdOption::new("No", "N")],
            Mode::Options if self.target_3d() => vec![
                if self.target_closed() { CmdOption::new("Open", "O") } else { CmdOption::new("Close", "C") },
                CmdOption::new("Edit vertex", "E"), CmdOption::new("Spline curve", "S"),
                CmdOption::new("Decurve", "D"), CmdOption::new("Undo", "U"),
            ],
            Mode::Options if self.mesh_size().is_some() => {
                let (closed_m, closed_n) = self.mesh_closed().unwrap_or((false, false));
                vec![
                    CmdOption::new(t!("Edit vertex").as_ref(), "E"),
                    CmdOption::new(t!("Smooth surface").as_ref(), "S"),
                    CmdOption::new(t!("Desmooth").as_ref(), "D"),
                    if closed_m {
                        CmdOption::new(t!("M open").as_ref(), "MO")
                    } else {
                        CmdOption::new(t!("M close").as_ref(), "MC")
                    },
                    if closed_n {
                        CmdOption::new(t!("N open").as_ref(), "NO")
                    } else {
                        CmdOption::new(t!("N close").as_ref(), "NC")
                    },
                    CmdOption::new(t!("Undo").as_ref(), "U"),
                    CmdOption::new(t!("eXit").as_ref(), "X"),
                ]
            }
            Mode::Options => {
                let closed = self.target_closed();
                let several = !self.multiple.is_empty();
                let mut chips = Vec::new();
                if !closed || several {
                    chips.push(CmdOption::new(t!("Close").as_ref(), "C"));
                }
                if closed || several {
                    chips.push(CmdOption::new(t!("Open").as_ref(), "O"));
                }
                chips.push(CmdOption::new(t!("Join").as_ref(), "J"));
                chips.push(CmdOption::new(t!("Width").as_ref(), "W"));
                if !several {
                    chips.push(CmdOption::new(t!("Edit vertex").as_ref(), "E"));
                }
                chips.push(CmdOption::new(t!("Fit").as_ref(), "F"));
                chips.push(CmdOption::new(t!("Spline").as_ref(), "S"));
                chips.push(CmdOption::new(t!("Decurve").as_ref(), "D"));
                chips.push(CmdOption::new(t!("Ltype gen").as_ref(), "L"));
                chips.push(CmdOption::new(t!("Reverse").as_ref(), "R"));
                chips.push(CmdOption::new(t!("Undo").as_ref(), "U"));
                chips
            }
            Mode::MeshVertex(_) => vec![
                CmdOption::new(t!("Next").as_ref(), "N"),
                CmdOption::new(t!("Previous").as_ref(), "P"),
                CmdOption::new(t!("Left").as_ref(), "L"),
                CmdOption::new(t!("Right").as_ref(), "R"),
                CmdOption::new(t!("Up").as_ref(), "U"),
                CmdOption::new(t!("Down").as_ref(), "D"),
                CmdOption::new(t!("Move").as_ref(), "M"),
                CmdOption::new(t!("Regen").as_ref(), "G"),
                CmdOption::new(t!("eXit").as_ref(), "X"),
            ],
            Mode::ConvertPrompt(_) => {
                vec![CmdOption::new(t!("Yes").as_ref(), "Y"), CmdOption::new(t!("No").as_ref(), "N")]
            }
            Mode::JoinGather(_) => vec![CmdOption::enter(t!("Join").as_ref())],
            Mode::MultipleJoin => vec![CmdOption::new("Jointype", "J")],
            Mode::JoinType => vec![CmdOption::new("Extend", "E"), CmdOption::new("Add", "A"), CmdOption::new("Both", "B")],
            Mode::PolyVertex(_) if self.target_3d() => vec![CmdOption::new("Next", "N"), CmdOption::new("Previous", "P"), CmdOption::new("Break", "B"), CmdOption::new("Insert", "I"), CmdOption::new("Move", "M"), CmdOption::new("Regen", "R"), CmdOption::new("Straighten", "S"), CmdOption::new("eXit", "X")],
            Mode::PolyVertex(_) => vec![CmdOption::new("Next", "N"), CmdOption::new("Previous", "P"), CmdOption::new("Break", "B"), CmdOption::new("Insert", "I"), CmdOption::new("Move", "M"), CmdOption::new("Regen", "R"), CmdOption::new("Straighten", "S"), CmdOption::new("Tangent", "T"), CmdOption::new("Width", "W"), CmdOption::new("eXit", "X")],
            Mode::PolyRange { .. } => vec![CmdOption::new("Next", "N"), CmdOption::new("Previous", "P"), CmdOption::new("Go", "G"), CmdOption::new("eXit", "X")],
            Mode::AwaitLinetype => vec![CmdOption::new("On", "ON"), CmdOption::new("Off", "OFF")],
            Mode::MeshVertexMove(_) => vec![],
            _ => vec![],
        }
    }

    fn needs_entity_pick(&self) -> bool {
        matches!(self.mode, Mode::PickTarget)
    }

    fn is_selection_gathering(&self) -> bool {
        // Join uses the normal selection system, so single picks AND
        // window/crossing boxes both gather objects.
        matches!(self.mode, Mode::JoinGather(_) | Mode::MultipleGather)
    }

    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CmdResult {
        if matches!(self.mode, Mode::MultipleGather) {
            self.multiple = handles.into_iter().filter(|handle| self.info.get(&handle.value()).is_some_and(|info| info.mesh_size.is_none())).collect();
            return CmdResult::NeedPoint;
        }
        if let (Some(target), Mode::JoinGather(list)) = (self.target, &mut self.mode) {
            list.clear();
            list.push(target);
            for h in handles {
                if h != target && self.info.contains_key(&h.value()) && !list.contains(&h) {
                    list.push(h);
                }
            }
        }
        CmdResult::NeedPoint
    }

    fn on_entity_pick(&mut self, handle: Handle, _pt: DVec3) -> CmdResult {
        if handle.is_null() {
            return CmdResult::NeedPoint;
        }
        match &mut self.mode {
            Mode::PickTarget => {
                let Some(info) = self.info.get(&handle.value()).copied() else {
                    return CmdResult::NeedPoint;
                };
                if info.is_poly {
                    self.target = Some(handle);
                    self.mode = Mode::Options;
                } else if info.convertible {
                    self.mode = Mode::ConvertPrompt(handle);
                    return CmdResult::Noted {
                        result: Box::new(CmdResult::NeedPoint),
                        note: crate::t!("Object selected is not a polyline").into_owned(),
                    };
                }
                CmdResult::NeedPoint
            }
            _ => CmdResult::NeedPoint,
        }
    }

    fn on_entity_replaced(&mut self, old: Handle, new_handles: &[Handle]) {
        // A Yes-conversion (or Break) replaced the entity — adopt the first
        // piece as the live target and carry its bookkeeping over.
        if let Some(&nh) = new_handles.first() {
            if self.multiple.is_empty() { self.info.remove(&old.value()); }
            for handle in &mut self.multiple { if *handle == old { *handle = nh; } }
            self.info.insert(
                nh.value(),
                PeditTarget {
                    is_poly: true,
                    convertible: false,
                    mesh_size: None,
                    mesh_closed: None,
                },
            );
            let mut seen = std::collections::HashSet::new();
            self.multiple.retain(|handle| seen.insert(*handle));
            self.target = Some(nh);
            self.mode = Mode::Options;
        }
    }

    fn inject_picked_entity(&mut self, entity: EntityType) {
        self.entities.insert(entity.common().handle.value(), entity);
        let count = self.vertex_count();
        if let Mode::PolyVertex(index) = &mut self.mode { *index = (*index).min(count.saturating_sub(1)); }
    }

    fn inject_before_entity_pick(&self) -> bool { true }

    fn inject_selection_entities(&mut self, entities: Vec<crate::command::SelectionEntity>) {
        for selected in entities {
            if self.info.contains_key(&selected.handle.value()) {
                self.entities.insert(selected.handle.value(), selected.entity);
            }
        }
    }

    fn on_document_undone(&mut self, document: &codec::CadDocument) {
        self.entities.retain(|handle, entity| {
            if let Some(restored) = document.get_entity(Handle::new(*handle)) {
                *entity = restored.clone();
                true
            } else { false }
        });
    }

    fn on_pedit_applied(&mut self) {
        self.tangent_history.push(self.vertex_tangents.clone());
        if let Some(mapped) = self.pending_tangents.take() { self.vertex_tangents = mapped; }
        self.undo_count = self.undo_count.saturating_add(1);
        self.multiple_history.push(self.pending_multiple.take().unwrap_or_else(|| self.multiple.clone()));
        if let Some((m_direction, closed)) = self.pending_mesh_closed.take() {
            let previous = self.mesh_closed();
            self.mesh_closed_history.push(previous);
            self.set_mesh_closed(m_direction, closed);
        } else {
            self.mesh_closed_history.push(None);
        }
    }

    fn wants_text_input(&self) -> bool {
        !matches!(self.mode, Mode::PickTarget | Mode::MeshVertexMove(_) | Mode::PolyMove(_) | Mode::PolyInsert(_))
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        self.pending_mesh_closed = None;
        self.pending_tangents = None;
        let up = text.trim().to_uppercase();
        if self.target_3d() && (
            matches!(self.mode, Mode::Options) && (matches!(up.as_str(), "W" | "WIDTH" | "F" | "FIT" | "L" | "LTYPE" | "LTYPEGEN" | "J" | "JOIN" | "R" | "REVERSE") || up.starts_with("W "))
            || matches!(self.mode, Mode::PolyVertex(_)) && matches!(up.as_str(), "W" | "WIDTH" | "T" | "TANGENT")
        ) {
            return Some(CmdResult::ReportError(crate::t!("Invalid option keyword.").into_owned()));
        }
        let mesh_size = self.mesh_size();
        let vertex_count = self.vertex_count();
        let current_width = if let Mode::PolyVertex(index) = self.mode { self.vertex_width(index) } else { 0.0 };
        let result = match &mut self.mode {
            Mode::PickTarget => {
                if matches!(up.as_str(), "M" | "MULTIPLE") { self.mode = Mode::MultipleGather; Some(CmdResult::NeedPoint) } else { None }
            }
            Mode::MultipleGather => None,
            Mode::JoinType => {
                self.join_type = match up.as_str() {
                    "E" | "EXTEND" => JoinType::Extend,
                    "A" | "ADD" => JoinType::Add,
                    "B" | "BOTH" => JoinType::Both,
                    _ => {
                        return Some(CmdResult::ReportError(
                            crate::t!("PEDIT: enter E (Extend), A (Add) or B (Both).").into_owned(),
                        ))
                    }
                };
                *JOIN_TYPE.lock().unwrap_or_else(|error| error.into_inner()) = self.join_type;
                self.mode = Mode::MultipleJoin;
                Some(CmdResult::NeedPoint)
            }
            Mode::MultipleJoin => {
                if matches!(up.as_str(), "J" | "JOINTYPE") { self.mode = Mode::JoinType; return Some(CmdResult::NeedPoint); }
                let Some(fuzz) = parse_typed_length(text).filter(|fuzz| *fuzz >= 0.0) else {
                    return Some(CmdResult::ReportError(
                        "PEDIT: fuzz distance must be nonnegative and finite.".to_string(),
                    ));
                };
                self.join_fuzz = fuzz;
                *JOIN_FUZZ.lock().unwrap_or_else(|error| error.into_inner()) = fuzz;
                self.pending_multiple = Some(self.multiple.clone());
                self.mode = Mode::Options;
                return Some(CmdResult::PeditOp { handle: self.target?, op: PeditOp::JoinSelection(self.multiple.clone(), fuzz, self.join_type) });
            },
            Mode::MultipleConvert => {
                match up.as_str() {
                    "Y" | "YES" | "" => {
                        self.pending_multiple = Some(self.multiple.clone());
                        self.mode = Mode::Options;
                        Some(CmdResult::PeditOp { handle: *self.multiple.first()?, op: PeditOp::ConvertToPolyline })
                    }
                    "N" | "NO" => {
                        self.multiple.retain(|handle| self.info.get(&handle.value()).is_some_and(|info| info.is_poly));
                        self.target = self.multiple.first().copied();
                        self.mode = if self.target.is_some() { Mode::Options } else { Mode::PickTarget };
                        Some(CmdResult::NeedPoint)
                    }
                    _ => Some(CmdResult::ReportError(
                        crate::t!("PEDIT: enter Y (convert) or N (keep).").into_owned(),
                    )),
                }
            }
            Mode::ConvertPrompt(handle) => {
                let handle = *handle;
                match up.as_str() {
                    "Y" | "YES" | "" => Some(CmdResult::PeditOp {
                        handle,
                        op: PeditOp::ConvertToPolyline,
                    }),
                    "N" | "NO" => {
                        self.mode = Mode::PickTarget;
                        Some(CmdResult::NeedPoint)
                    }
                    _ => Some(CmdResult::ReportError(
                        crate::t!("PEDIT: enter Y (convert) or N (keep).").into_owned(),
                    )),
                }
            }
            Mode::AwaitWidth => {
                let handle = self.target?;
                let Some(w) = parse_typed_length(text).filter(|w| *w >= 0.0) else {
                    return Some(CmdResult::ReportError(
                        "PEDIT: width must be nonnegative and finite.".to_string(),
                    ));
                };
                self.mode = Mode::Options;
                Some(CmdResult::PeditOp {
                    handle,
                    op: PeditOp::SetWidth(w),
                })
            }
            Mode::AwaitLinetype => {
                let enabled = match up.as_str() {
                    "ON" => true,
                    "OFF" => false,
                    _ => {
                        return Some(CmdResult::ReportError(
                            crate::t!("PEDIT: enter ON or OFF.").into_owned(),
                        ))
                    }
                };
                self.mode = Mode::Options;
                Some(CmdResult::PeditOp { handle: self.target?, op: PeditOp::SetLinetypeGeneration(enabled) })
            }
            Mode::PolyWidthStart(index, _) => {
                let Some(width) = parse_typed_length(text).filter(|w| *w >= 0.0) else {
                    return Some(CmdResult::ReportError(
                        "PEDIT: width must be nonnegative and finite.".to_string(),
                    ));
                };
                self.mode = Mode::PolyWidthEnd(*index, width);
                Some(CmdResult::NeedPoint)
            }
            Mode::PolyWidthEnd(index, start) => {
                let Some(end) = parse_typed_length(text).filter(|w| *w >= 0.0) else {
                    return Some(CmdResult::ReportError(
                        "PEDIT: width must be nonnegative and finite.".to_string(),
                    ));
                };
                let (index, start) = (*index, *start);
                self.mode = Mode::PolyVertex(index);
                Some(CmdResult::PeditOp { handle: self.target?, op: PeditOp::SetVertexWidth { index, start, end } })
            }
            Mode::JoinGather(_) => None,
            Mode::PolyMove(_) | Mode::PolyInsert(_) => None,
            Mode::PolyTangent(index) => {
                let Some(angle) = parse_typed_angle(text) else {
                    return Some(CmdResult::ReportError(
                        "PEDIT: tangent direction must be an angle, such as 45 or 45d30'."
                            .to_string(),
                    ));
                };
                self.vertex_tangents.insert(*index, angle.rem_euclid(TAU));
                self.mode = Mode::PolyVertex(*index);
                Some(CmdResult::NeedPoint)
            }
            Mode::PolyRange { start, end, split } => {
                match up.as_str() {
                    "N" | "NEXT" => { if *end + 1 < vertex_count { *end += 1; } }
                    "P" | "PREVIOUS" => { *end = end.saturating_sub(1); }
                    "X" | "EXIT" => self.mode = Mode::PolyVertex(*start),
                    "G" | "GO" => {
                        let (first, last, split) = ((*start).min(*end), (*start).max(*end), *split);
                        self.mode = Mode::PolyVertex(first);
                        let op = PeditOp::VertexRange { first, last, split };
                        self.pending_tangents = self.mapped_tangents(&op);
                        return Some(CmdResult::PeditOp { handle: self.target?, op });
                    }
                    _ => {
                        return Some(CmdResult::ReportError(
                            crate::t!("Invalid option keyword.").into_owned(),
                        ))
                    }
                }
                Some(CmdResult::NeedPoint)
            }
            Mode::PolyVertex(index) => {
                match up.as_str() {
                    "N" | "NEXT" => { if *index + 1 < vertex_count { *index += 1; } }
                    "P" | "PREVIOUS" => { *index = index.saturating_sub(1); }
                    "T" | "TANGENT" => self.mode = Mode::PolyTangent(*index),
                    "B" | "BREAK" => self.mode = Mode::PolyRange { start: *index, end: *index, split: true },
                    "S" | "STRAIGHTEN" => self.mode = Mode::PolyRange { start: *index, end: *index, split: false },
                    "I" | "INSERT" => self.mode = Mode::PolyInsert(*index),
                    "M" | "MOVE" => self.mode = Mode::PolyMove(*index),
                    "W" | "WIDTH" => self.mode = Mode::PolyWidthStart(*index, current_width),
                    "R" | "REGEN" => {}
                    "X" | "EXIT" => self.mode = Mode::Options,
                    _ => {
                        return Some(CmdResult::ReportError(crate::t!(
                            "Invalid option keyword."
                        ).into_owned()))
                    }
                }
                Some(CmdResult::NeedPoint)
            }
            Mode::MeshVertexMove(_) => None,
            Mode::MeshVertex(index) => {
                let (m, n) = mesh_size?;
                let count = m.saturating_mul(n);
                if count == 0 {
                    self.mode = Mode::Options;
                    return Some(CmdResult::NeedPoint);
                }
                let row = *index / n;
                let column = *index % n;
                match up.as_str() {
                    "N" | "NEXT" => {
                        self.mesh_vertex_default = 1;
                        if *index + 1 < count {
                            *index += 1;
                        }
                    }
                    "P" | "PREVIOUS" => {
                        self.mesh_vertex_default = -1;
                        *index = index.saturating_sub(1);
                    }
                    "L" | "LEFT" if column > 0 => *index -= 1,
                    "R" | "RIGHT" if column + 1 < n => *index += 1,
                    "U" | "UP" if row + 1 < m => *index += n,
                    "D" | "DOWN" if row > 0 => *index -= n,
                    "L" | "LEFT" | "R" | "RIGHT" | "U" | "UP" | "D" | "DOWN" => {}
                    "M" | "MOVE" => self.mode = Mode::MeshVertexMove(*index),
                    "G" | "REGEN" => {
                        // Mesh display is regenerated after every edit; keep the
                        // command active without creating a false undo record.
                        return Some(CmdResult::NeedPoint);
                    }
                    "X" | "EXIT" => self.mode = Mode::Options,
                    _ => return None,
                }
                Some(CmdResult::NeedPoint)
            }
            Mode::Options => {
                let handle = self.target?;
                if mesh_size.is_some() {
                    return match up.as_str() {
                        "E" | "EDIT" | "EDIT VERTEX" => {
                            self.mode = Mode::MeshVertex(0);
                            Some(CmdResult::NeedPoint)
                        }
                        "S" | "SMOOTH" | "SMOOTH SURFACE" => Some(CmdResult::PeditOp {
                            handle,
                            op: PeditOp::SetMeshSmooth {
                                smooth: self.mesh_smooth_type,
                                m_density: self.mesh_smooth_density.0,
                                n_density: self.mesh_smooth_density.1,
                            },
                        }),
                        "D" | "DESMOOTH" => Some(CmdResult::PeditOp {
                            handle,
                            op: PeditOp::SetMeshSmooth {
                                smooth:
                                    codec::entities::polygon_mesh::SurfaceSmoothType::NoSmooth,
                                m_density: self.mesh_smooth_density.0,
                                n_density: self.mesh_smooth_density.1,
                            },
                        }),
                        "MC" | "MCLOSE" | "M CLOSE" => {
                            self.pending_mesh_closed = Some((true, true));
                            Some(CmdResult::PeditOp {
                                handle,
                                op: PeditOp::SetMeshClosedM(true),
                            })
                        }
                        "MO" | "MOPEN" | "M OPEN" => {
                            self.pending_mesh_closed = Some((true, false));
                            Some(CmdResult::PeditOp {
                                handle,
                                op: PeditOp::SetMeshClosedM(false),
                            })
                        }
                        "NC" | "NCLOSE" | "N CLOSE" => {
                            self.pending_mesh_closed = Some((false, true));
                            Some(CmdResult::PeditOp {
                                handle,
                                op: PeditOp::SetMeshClosedN(true),
                            })
                        }
                        "NO" | "NOPEN" | "N OPEN" => {
                            self.pending_mesh_closed = Some((false, false));
                            Some(CmdResult::PeditOp {
                                handle,
                                op: PeditOp::SetMeshClosedN(false),
                            })
                        }
                        "U" | "UNDO" if self.undo_count > 0 => {
                            self.undo_count -= 1;
                            if let Some(Some(closed)) = self.mesh_closed_history.pop() {
                                self.replace_mesh_closed(closed);
                            }
                            Some(CmdResult::UndoDocument)
                        }
                        "U" | "UNDO" => Some(CmdResult::NeedPoint),
                        "X" | "EXIT" => Some(CmdResult::Cancel),
                        _ => None,
                    };
                }
                match up.as_str() {
                    "E" | "EDIT" if self.multiple.is_empty() => { self.mode = Mode::PolyVertex(0); Some(CmdResult::NeedPoint) }
                    "R" | "REVERSE" => Some(CmdResult::PeditOp { handle, op: PeditOp::Reverse }),
                    "L" | "LTYPE" | "LTYPEGEN" => { self.mode = Mode::AwaitLinetype; Some(CmdResult::NeedPoint) }
                    "U" | "UNDO" if self.undo_count > 0 => {
                        self.undo_count -= 1;
                        self.mesh_closed_history.pop();
                        if let Some(tangents) = self.tangent_history.pop() { self.vertex_tangents = tangents; }
                        if let Some(previous) = self.multiple_history.pop() {
                            self.multiple = previous;
                            if !self.multiple.is_empty() { self.target = self.multiple.first().copied(); }
                        }
                        Some(self.undone_result())
                    }
                    "U" | "UNDO" => Some(CmdResult::NeedPoint),
                    "X" | "EXIT" => Some(CmdResult::Finish),
                    "C" | "CLOSE" => Some(CmdResult::PeditOp {
                        handle,
                        op: PeditOp::SetClosed(true),
                    }),
                    "O" | "OPEN" => Some(CmdResult::PeditOp {
                        handle,
                        op: PeditOp::SetClosed(false),
                    }),
                    "W" | "WIDTH" => {
                        self.mode = Mode::AwaitWidth;
                        Some(CmdResult::NeedPoint)
                    }
                    "J" | "JOIN" if self.multiple.is_empty() && self.target_closed() => {
                        Some(CmdResult::ReportError(crate::t!("Can't join to a closed polyline").into_owned()))
                    }
                    "J" | "JOIN" => {
                        self.mode = if self.multiple.is_empty() { Mode::JoinGather(vec![handle]) } else { Mode::MultipleJoin };
                        Some(CmdResult::NeedPoint)
                    }
                    "F" | "FIT" => Some(CmdResult::PeditOp {
                        handle,
                        op: PeditOp::FitWithTangents(self.vertex_tangents.iter().map(|(index, angle)| (*index, *angle)).collect()),
                    }),
                    "S" | "SPLINE" if !matches!(self.spline_type, 5 | 6) || self.spline_segments < 1 => {
                        Some(CmdResult::ReportError(
                            "PEDIT Spline: SPLINETYPE must be 5 or 6 and SPLINESEGS at least 1.".to_string(),
                        ))
                    }
                    "S" | "SPLINE" => Some(CmdResult::PeditOp {
                        handle,
                        op: PeditOp::Spline {
                            spline_type: self.spline_type,
                            segments: self.spline_segments,
                        },
                    }),
                    "D" | "DECURVE" => Some(CmdResult::PeditOp {
                        handle,
                        op: PeditOp::Decurve,
                    }),
                    _ => {
                        // Inline shorthand `W <value>`.
                        if let Some(rest) = up.strip_prefix("W ") {
                            let Some(w) = parse_typed_length(rest).filter(|w| *w >= 0.0) else {
                                return Some(CmdResult::ReportError(
                                    "PEDIT: width must be nonnegative and finite.".to_string(),
                                ));
                            };
                            return self.multiple_result(Some(CmdResult::PeditOp {
                                handle,
                                op: PeditOp::SetWidth(w),
                            }));
                        }
                        Some(CmdResult::ReportError(crate::t!("Invalid option keyword.").into_owned()))
                    }
                }
            }
        };
        if let Some(CmdResult::PeditOp { op, .. }) = &result { self.pending_tangents = self.mapped_tangents(op); }
        self.multiple_result(result)
    }

    fn on_point(&mut self, point: DVec3) -> CmdResult {
        self.pending_tangents = None;
        if let Mode::PolyTangent(index) = self.mode {
            let Some(entity) = self.target.and_then(|handle| self.entities.get(&handle.value())) else { return CmdResult::NeedPoint; };
            let (normal, elevation, location) = match entity {
                EntityType::LwPolyline(p) => { let Some(v) = p.vertices.get(index) else { return CmdResult::NeedPoint; }; (p.normal, p.elevation, [v.location.x, v.location.y]) }
                EntityType::Polyline2D(p) => { let Some(v) = p.vertices.get(index) else { return CmdResult::NeedPoint; }; (p.normal, p.elevation, [v.location.x, v.location.y]) }
                _ => return CmdResult::NeedPoint,
            };
            let Some(local) = crate::entities::curve::ocs_plane(normal, elevation).project([point.x, point.y, point.z]) else { return CmdResult::NeedPoint; };
            let delta = kernel::geom2d::Vec2::new(local[0] - location[0], local[1] - location[1]);
            if !delta.length_squared().is_finite() || delta.length_squared() <= 1e-24 { return CmdResult::NeedPoint; }
            self.vertex_tangents.insert(index, delta.angle().rem_euclid(TAU));
            self.mode = Mode::PolyVertex(index);
            return CmdResult::NeedPoint;
        }
        if let Mode::PolyMove(index) | Mode::PolyInsert(index) = self.mode {
            if !point.is_finite() { return CmdResult::NeedPoint; }
            let Some(handle) = self.target else { return CmdResult::Cancel; };
            let insert = matches!(self.mode, Mode::PolyInsert(_));
            self.mode = Mode::PolyVertex(index);
            let op = PeditOp::EditVertex { index, point, insert };
            self.pending_tangents = self.mapped_tangents(&op);
            return CmdResult::PeditOp { handle, op };
        }
        if let Mode::MeshVertexMove(index) = self.mode {
            let Some(handle) = self.target else {
                return CmdResult::Cancel;
            };
            self.mode = Mode::MeshVertex(index);
            return CmdResult::PeditOp {
                handle,
                op: PeditOp::MoveMeshVertex { index, point },
            };
        }
        CmdResult::NeedPoint
    }

    fn on_enter(&mut self) -> CmdResult {
        let mesh_size = self.mesh_size();
        let vertex_default = self.mesh_vertex_default;
        match &mut self.mode {
            Mode::MultipleGather => {
                self.target = self.multiple.first().copied();
                if self.target.is_none() { return CmdResult::Finish; }
                self.mode = if self.multiple.iter().any(|handle| self.info.get(&handle.value()).is_some_and(|info| info.convertible)) {
                    Mode::MultipleConvert
                } else { Mode::Options };
                CmdResult::NeedPoint
            }
            Mode::MultipleConvert => self.on_text_input("Y").unwrap_or(CmdResult::NeedPoint),
            Mode::MultipleJoin => self.on_text_input(&self.join_fuzz.to_string()).unwrap_or(CmdResult::NeedPoint),
            Mode::JoinType => { self.mode = Mode::MultipleJoin; CmdResult::NeedPoint },
            Mode::PolyWidthStart(_, width) | Mode::PolyWidthEnd(_, width) => { let value = width.to_string(); self.on_text_input(&value).unwrap_or(CmdResult::NeedPoint) }
            Mode::PolyVertex(_) | Mode::PolyRange { .. } => self.on_text_input("N").unwrap_or(CmdResult::NeedPoint),
            Mode::PolyMove(_) | Mode::PolyInsert(_) => { self.mode = Mode::Options; CmdResult::NeedPoint }
            Mode::AwaitLinetype => { self.mode = Mode::Options; CmdResult::NeedPoint }
            Mode::JoinGather(list) if list.len() >= 2 => CmdResult::JoinEntities(list.clone()),
            Mode::JoinGather(_) => {
                self.mode = Mode::Options;
                CmdResult::NeedPoint
            }
            Mode::ConvertPrompt(h) => CmdResult::PeditOp {
                handle: *h,
                op: PeditOp::ConvertToPolyline,
            },
            Mode::MeshVertex(index) => {
                let Some((m, n)) = mesh_size else {
                    return CmdResult::NeedPoint;
                };
                let count = m.saturating_mul(n);
                if vertex_default >= 0 {
                    if *index + 1 < count {
                        *index += 1;
                    }
                } else {
                    *index = index.saturating_sub(1);
                }
                CmdResult::NeedPoint
            }
            _ => CmdResult::Finish,
        }
    }
}

// ── Op enum (used in CmdResult) ────────────────────────────────────────────

#[derive(Clone)]
pub enum PeditOp {
    Multiple(Vec<Handle>, Box<PeditOp>),
    JoinSelection(Vec<Handle>, f64, JoinType),
    SetClosed(bool),
    SetWidth(f64),
    SetVertexWidth { index: usize, start: f64, end: f64 },
    VertexRange { first: usize, last: usize, split: bool },
    SetLinetypeGeneration(bool),
    EditVertex { index: usize, point: DVec3, insert: bool },
    Reverse,
    /// Replace the picked Line/Arc with an equivalent LwPolyline (#263).
    ConvertToPolyline,
    Fit,
    FitWithTangents(Vec<(usize, f64)>),
    /// Spline-fit the polyline with the drawing's SPLINETYPE and SPLINESEGS.
    Spline { spline_type: i16, segments: i16 },
    Decurve,
    SetMeshClosedM(bool),
    SetMeshClosedN(bool),
    SetMeshSmooth {
        smooth: codec::entities::polygon_mesh::SurfaceSmoothType,
        m_density: i16,
        n_density: i16,
    },
    MoveMeshVertex { index: usize, point: DVec3 },
}

fn refit_polyline3d(polyline: &mut codec::entities::Polyline3D) -> bool {
    use crate::entities::traits::PropertyEditable;
    use codec::entities::polyline3d::SmoothSurfaceType;
    let smooth = match polyline.smooth_type {
        SmoothSurfaceType::None => "None",
        SmoothSurfaceType::QuadraticBSpline => "Quadratic",
        SmoothSurfaceType::CubicBSpline | SmoothSurfaceType::Bezier => "Cubic",
    };
    polyline.vertices = crate::entities::polyline::polyline3d_controls(polyline);
    polyline.apply_geom_prop("pl3_smooth", smooth);
    // A refused refit must not leave a fitted flag with only a control polygon.
    smooth == "None" || polyline.vertices.iter().any(|vertex| vertex.flags & 8 != 0)
}

// ── Apply logic (pure entity edits; driver handles convert/break/marker) ──

/// Edit complete vertex records; no curve interpolation or geometric splitting
/// is needed because both range boundaries are existing vertices.
pub fn edit_vertex_range(entity: &EntityType, first: usize, last: usize, split: bool) -> Option<Vec<EntityType>> {
    if let EntityType::Polyline3D(polyline) = entity {
        use crate::entities::traits::PropertyEditable;
        let mut edited = polyline.clone();
        edited.vertices = crate::entities::polyline::polyline3d_controls(polyline);
        if first > last || last >= edited.vertices.len() { return None; }
        if !split {
            if first == last { return None; }
            edited.vertices.drain(first + 1..last);
            if !refit_polyline3d(&mut edited) { return None; }
            return Some(vec![EntityType::Polyline3D(edited)]);
        }
        if first == last && (first == 0 || last + 1 == edited.vertices.len()) { return None; }
        let mut vertices = edited.vertices.clone();
        if polyline.is_closed() { vertices.push(vertices.first()?.clone()); }
        let mut results = Vec::new();
        for part in [&vertices[..=first], &vertices[last..]] {
            if part.len() < 2 { continue; }
            let mut piece = edited.clone();
            piece.vertices = part.to_vec();
            piece.open();
            piece.apply_geom_prop("pl3_smooth", "None");
            results.push(EntityType::Polyline3D(piece));
        }
        return (!results.is_empty()).then_some(results);
    }
    macro_rules! edit {
        ($polyline:expr, $closed:expr, $variant:ident, $set_open:expr) => {{
            let polyline = $polyline;
            if first > last || last >= polyline.vertices.len() { return None; }
            if split && first == last && (first == 0 || last + 1 == polyline.vertices.len()) { return None; }
            if !split {
                if first == last { return None; }
                let mut result = polyline.clone();
                result.vertices.drain(first + 1..last);
                result.vertices[first].bulge = 0.0;
                Some(vec![EntityType::$variant(result)])
            } else {
                let mut vertices = polyline.vertices.clone();
                if $closed { vertices.push(vertices.first()?.clone()); }
                let mut results = Vec::new();
                for (piece, part) in [&vertices[..=first], &vertices[last..]].into_iter().enumerate() {
                    if part.len() < 2 { continue; }
                    let mut result = polyline.clone();
                    result.vertices = part.to_vec();
                    // A piece ends at a cut where the removed segment left its
                    // last vertex: that vertex's outgoing data is stale. The second
                    // piece's end on an open polyline is the original end, unchanged.
                    if piece == 0 || $closed {
                        if let Some(end_vertex) = result.vertices.last_mut() {
                            end_vertex.bulge = 0.0;
                            end_vertex.start_width = 0.0;
                            end_vertex.end_width = 0.0;
                        }
                    }
                    ($set_open)(&mut result);
                    results.push(EntityType::$variant(result));
                }
                (!results.is_empty()).then_some(results)
            }
        }};
    }
    match entity {
        EntityType::LwPolyline(polyline) => edit!(polyline, polyline.is_closed, LwPolyline,
            |value: &mut codec::entities::LwPolyline| { value.is_closed = false; }),
        EntityType::Polyline2D(polyline) => edit!(polyline, polyline.flags.is_closed(), Polyline2D,
            |value: &mut codec::entities::Polyline2D| { value.flags.set_closed(false); }),
        _ => None,
    }
}

pub fn apply_pedit(entity: &mut EntityType, op: &PeditOp) -> bool {
    if let EntityType::Polyline3D(polyline) = entity {
        use crate::entities::traits::{Grippable, PropertyEditable};
        use crate::scene::model::object::{GripApply, GripMenuAction};
        let mut edited = polyline.clone();
        match op {
            PeditOp::SetClosed(closed) => edited.apply_geom_prop("pl3_closed", if *closed { "true" } else { "false" }),
            PeditOp::Spline { spline_type, .. } => {
                let smooth = match spline_type { 5 => "Quadratic", 6 => "Cubic", _ => return false };
                edited.apply_geom_prop("pl3_smooth", smooth);
            }
            PeditOp::Decurve => edited.apply_geom_prop("pl3_smooth", "None"),
            PeditOp::EditVertex { index, point, insert } => {
                if !point.is_finite() || *index >= crate::entities::polyline::polyline3d_control_vertex_count(polyline) { return false; }
                let target = if *insert {
                    edited.apply_grip_menu(*index, GripMenuAction::AddVertex);
                    *index + 1
                } else { *index };
                edited.apply_grip(target, GripApply::Absolute(*point));
            }
            _ => return false,
        }
        if !refit_polyline3d(&mut edited) || edited == *polyline || edited.vertices.iter().any(|vertex| {
            ![vertex.position.x, vertex.position.y, vertex.position.z].iter().all(|value| value.is_finite())
        }) { return false; }
        *polyline = edited;
        return true;
    }
    match op {
        PeditOp::Multiple(_, _) | PeditOp::JoinSelection(_, _, _) | PeditOp::VertexRange { .. } => false,
        PeditOp::SetVertexWidth { index, start, end } => {
            if !start.is_finite() || !end.is_finite() || *start < 0.0 || *end < 0.0 { return false; }
            match entity {
                EntityType::LwPolyline(p) => {
                    if *index >= p.vertices.len() { return false; }
                    crate::entities::lwpolyline::materialize_constant_width(p);
                    p.vertices[*index].start_width = *start; p.vertices[*index].end_width = *end; true
                }
                EntityType::Polyline2D(p) => {
                    if *index >= p.vertices.len() { return false; }
                    crate::entities::polyline::materialize_polyline2d_widths(p);
                    p.vertices[*index].start_width = *start; p.vertices[*index].end_width = *end; true
                }
                _ => false,
            }
        }
        PeditOp::EditVertex { index, point, insert } => {
            if !point.is_finite() { return false; }
            match entity {
                EntityType::LwPolyline(polyline) => {
                    let plane = crate::entities::curve::ocs_plane(polyline.normal, polyline.elevation);
                    let Some(local) = plane.project([point.x, point.y, point.z]) else { return false; };
                    if *index >= polyline.vertices.len() { return false; }
                    if *insert {
                        crate::entities::lwpolyline::insert_lw_vertex_after(polyline, *index, [local[0], local[1]]).is_ok()
                    } else {
                        polyline.vertices[*index].location = Vector2::new(local[0], local[1]);
                        true
                    }
                }
                EntityType::Polyline2D(polyline) => {
                    let plane = crate::entities::curve::ocs_plane(polyline.normal, polyline.elevation);
                    let Some(local) = plane.project([point.x, point.y, point.z]) else { return false; };
                    if *index >= polyline.vertices.len() { return false; }
                    // The fitted curve of a spline-fit polyline comes from its frame, so
                    // it is regenerated with the segment count it was made with; the
                    // polyline changes only when the whole edit succeeds.
                    let segments = if polyline.flags.is_spline_fit() {
                        let Some(segments) = spline_fit_segments(polyline) else { return false; };
                        // Only frame vertices are edited: a fitted point is regenerated
                        // from the frame, so moving it would change nothing.
                        if !crate::entities::polyline::frame_indices(polyline).contains(index) {
                            return false;
                        }
                        Some(segments)
                    } else {
                        None
                    };
                    // A curve-fit polyline's fitted points also come from its frame, so
                    // the same frame-only rule applies and the fit is run again below.
                    let curve_fit = polyline.flags.bits()
                        & codec::entities::polyline::PolylineFlags::CURVE_FIT.bits()
                        != 0;
                    if curve_fit && !crate::entities::polyline::frame_indices(polyline).contains(index) {
                        return false;
                    }
                    let mut edited = polyline.clone();
                    let edited_ok = if *insert {
                        crate::entities::polyline::insert_polyline2d_vertex_after(
                            &mut edited,
                            *index,
                            [local[0], local[1]],
                        )
                        .is_ok()
                    } else {
                        edited.vertices[*index].location =
                            Vector3::new(local[0], local[1], edited.elevation);
                        true
                    };
                    if curve_fit {
                        // The polyline changes only when the fit of the edited frame,
                        // with the tangents it keeps, succeeds.
                        if !edited_ok {
                            return false;
                        }
                        let tangents = curve_fit_tangents(&edited);
                        let Ok(EntityType::Polyline2D(refit)) =
                            fit_entity(&EntityType::Polyline2D(edited), &tangents)
                        else {
                            return false;
                        };
                        *polyline = refit;
                        return true;
                    }
                    let regenerated = match segments {
                        Some(segments) => regenerate_spline_fit_with(&mut edited, segments),
                        None => true,
                    };
                    if !(edited_ok && regenerated) {
                        return false;
                    }
                    *polyline = edited;
                    true
                }
                _ => false,
            }
        }
        PeditOp::Reverse => {
            let Some(reversed) = super::reverse::ReverseCommand::reversed(entity) else { return false; };
            *entity = reversed;
            true
        }
        PeditOp::SetLinetypeGeneration(enabled) => match entity {
            EntityType::LwPolyline(polyline) => {
                if polyline.plinegen == *enabled { return false; }
                polyline.plinegen = *enabled;
                true
            }
            EntityType::Polyline2D(polyline) => {
                let flag = codec::entities::polyline::PolylineFlags::LINETYPE_CONTINUOUS;
                let bits = polyline.flags.bits();
                if (bits & flag.bits() != 0) == *enabled { return false; }
                polyline.flags = codec::entities::polyline::PolylineFlags::from_bits(
                    if *enabled { bits | flag.bits() } else { bits & !flag.bits() }
                );
                true
            }
            _ => false,
        },
        PeditOp::SetClosed(closed) => match entity {
            EntityType::LwPolyline(p) => {
                crate::entities::lwpolyline::close_lwpolyline(p, *closed);
                true
            }
            EntityType::Polyline2D(p) => {
                crate::entities::polyline::close_polyline2d(p, *closed);
                true
            }
            _ => false,
        },
        PeditOp::SetWidth(w) if w.is_finite() && *w >= 0.0 => match entity {
            EntityType::LwPolyline(p) => {
                p.constant_width = *w;
                for v in &mut p.vertices {
                    v.start_width = *w;
                    v.end_width = *w;
                }
                true
            }
            EntityType::Polyline2D(p) => {
                p.start_width = *w;
                p.end_width = *w;
                for vertex in &mut p.vertices {
                    vertex.start_width = *w;
                    vertex.end_width = *w;
                }
                true
            }
            _ => false,
        },
        PeditOp::SetWidth(_) => false,
        PeditOp::Fit | PeditOp::FitWithTangents(_) => {
            let overrides = match op { PeditOp::FitWithTangents(values) => values.as_slice(), _ => &[] };
            match fit_entity(entity, overrides) {
                Ok(fitted) => {
                    *entity = fitted;
                    true
                }
                Err(_) => false,
            }
        }
        PeditOp::Spline { spline_type, segments } => match entity {
            EntityType::LwPolyline(_) | EntityType::Polyline2D(_) => {
                match spline_fit_entity(entity, *spline_type, *segments) {
                    Some(fitted) => {
                        *entity = fitted;
                        true
                    }
                    None => false,
                }
            }
            _ => false,
        },
        PeditOp::Decurve => {
            let Some(straight) = decurve_entity(entity) else { return false; };
            *entity = straight; true
        }
        PeditOp::SetMeshClosedM(closed) => match entity {
            EntityType::PolygonMesh(mesh) => {
                if mesh.is_closed_m() == *closed {
                    return false;
                }
                mesh.flags.set(
                    codec::entities::polygon_mesh::PolygonMeshFlags::CLOSED_M,
                    *closed,
                );
                true
            }
            _ => false,
        },
        PeditOp::SetMeshClosedN(closed) => match entity {
            EntityType::PolygonMesh(mesh) => {
                if mesh.is_closed_n() == *closed {
                    return false;
                }
                mesh.flags.set(
                    codec::entities::polygon_mesh::PolygonMeshFlags::CLOSED_N,
                    *closed,
                );
                true
            }
            _ => false,
        },
        PeditOp::SetMeshSmooth {
            smooth,
            m_density,
            n_density,
        } => match entity {
            EntityType::PolygonMesh(mesh) => {
                let mut changed = mesh.smooth_type != *smooth;
                mesh.smooth_type = *smooth;
                if mesh.smooth_type
                    != codec::entities::polygon_mesh::SurfaceSmoothType::NoSmooth
                {
                    let m_density = (*m_density).clamp(2, 200);
                    let n_density = (*n_density).clamp(2, 200);
                    if mesh.m_smooth_density != m_density {
                        mesh.m_smooth_density = m_density;
                        changed = true;
                    }
                    if mesh.n_smooth_density != n_density {
                        mesh.n_smooth_density = n_density;
                        changed = true;
                    }
                }
                changed
            }
            _ => false,
        },
        PeditOp::MoveMeshVertex { index, point } => match entity {
            EntityType::PolygonMesh(mesh) => {
                if !point.is_finite() {
                    return false;
                }
                let Some(vertex) = mesh.vertices.get_mut(*index) else {
                    return false;
                };
                if vertex.location.x == point.x
                    && vertex.location.y == point.y
                    && vertex.location.z == point.z
                {
                    return false;
                }
                vertex.location = codec::types::Vector3::new(point.x, point.y, point.z);
                true
            }
            _ => false,
        },
        // Handled by the driver (it replaces the entity, not edits in place).
        PeditOp::ConvertToPolyline => false,
    }
}

/// A Line or Arc as an equivalent 2-vertex LwPolyline (common carried over,
/// handle NULL for the replace flow). `None` for anything else.
pub fn convert_to_polyline(entity: &EntityType) -> Option<EntityType> {
    let mut pl = codec::LwPolyline::new();
    match entity {
        EntityType::Line(l) => {
            let normal = DVec3::new(l.normal.x, l.normal.y, l.normal.z).try_normalize()?;
            let normal = Vector3::new(normal.x, normal.y, normal.z);
            let start = [l.start.x, l.start.y, l.start.z];
            let end = [l.end.x, l.end.y, l.end.z];
            let elevation = DVec3::from_array(start).dot(DVec3::new(
                normal.x, normal.y, normal.z,
            ));
            let plane = crate::entities::curve::ocs_plane(normal.clone(), elevation);
            let tolerance = kernel::space::coplanarity_tolerance(&[start, end]);
            if !plane.contains(end, tolerance) {
                return None;
            }
            let start = plane.project(start)?;
            let end = plane.project(end)?;
            pl.common = l.common.clone();
            pl.thickness = l.thickness;
            pl.elevation = elevation;
            pl.normal = normal;
            pl.vertices = vec![
                LwVertex::new(Vector2::new(start[0], start[1])),
                LwVertex::new(Vector2::new(end[0], end[1])),
            ];
        }
        EntityType::Spline(spline) => {
            // The same approximation SPLINEDIT's "convert to polyline" makes at
            // its default precision; the curve itself is only approximated.
            let mut entity = crate::modules::draw::modify::splinedit::polyline_approximation(
                spline, SPLINE_TO_POLYLINE_PRECISION,
            )?;
            entity.common_mut().handle = Handle::NULL;
            return Some(entity);
        }
        EntityType::Arc(a) => {
            let normal = DVec3::new(a.normal.x, a.normal.y, a.normal.z).try_normalize()?;
            pl.common = a.common.clone();
            pl.thickness = a.thickness;
            pl.elevation = a.center.z;
            pl.normal = Vector3::new(normal.x, normal.y, normal.z);
            let (sa, ea) = (a.start_angle, a.end_angle);
            let sweep = {
                let s = (ea - sa).rem_euclid(TAU);
                if s.abs() < 1e-12 {
                    TAU
                } else {
                    s
                }
            };
            let p0 = (
                a.center.x + a.radius * sa.cos(),
                a.center.y + a.radius * sa.sin(),
            );
            let p1 = (
                a.center.x + a.radius * ea.cos(),
                a.center.y + a.radius * ea.sin(),
            );
            let mut v0 = LwVertex::new(Vector2::new(p0.0, p0.1));
            v0.bulge = (sweep / 4.0).tan();
            pl.vertices = vec![v0, LwVertex::new(Vector2::new(p1.0, p1.1))];
        }
        _ => return None,
    }
    pl.common.handle = Handle::NULL;
    Some(EntityType::LwPolyline(pl))
}

#[cfg(test)]
mod convert_tests {
    use super::*;

    // PEDIT convert rebuilds the entity as a polyline; thickness must move
    // onto the new entity instead of resetting to 0 (#916).
    #[test]
    fn convert_keeps_line_thickness() {
        let mut l = codec::entities::Line::new();
        l.start = codec::types::Vector3::new(2.0, 3.0, 4.0);
        l.end = codec::types::Vector3::new(2.0, 5.0, 6.0);
        l.normal = codec::types::Vector3::new(1.0, 0.0, 0.0);
        l.thickness = 3.5;
        let Some(EntityType::LwPolyline(pl)) = convert_to_polyline(&EntityType::Line(l)) else {
            panic!("line must convert");
        };
        assert!(
            (pl.thickness - 3.5).abs() < 1e-12,
            "converted polyline must keep source thickness, got {}",
            pl.thickness
        );
        assert_eq!(pl.normal, codec::types::Vector3::new(1.0, 0.0, 0.0));
        assert!((pl.elevation - 2.0).abs() < 1e-12);
    }

    #[test]
    fn convert_keeps_arc_thickness() {
        let mut a = codec::entities::Arc::new();
        a.center = codec::types::Vector3::new(0.0, 0.0, 4.0);
        a.normal = codec::types::Vector3::new(0.0, 1.0, 0.0);
        a.radius = 5.0;
        a.start_angle = 0.0;
        a.end_angle = std::f64::consts::FRAC_PI_2;
        a.thickness = -2.0;
        let Some(EntityType::LwPolyline(pl)) = convert_to_polyline(&EntityType::Arc(a)) else {
            panic!("arc must convert");
        };
        assert!(
            (pl.thickness - (-2.0)).abs() < 1e-12,
            "converted polyline must keep negative thickness, got {}",
            pl.thickness
        );
        assert_eq!(pl.normal, codec::types::Vector3::new(0.0, 1.0, 0.0));
        assert!((pl.elevation - 4.0).abs() < 1e-12);
    }
}

// ── Curve fitting ─────────────────────────────────────────────────────────

/// PEDIT Fit, as AutoCAD: the polyline becomes a curve-fit POLYLINE (flag 2)
/// through its frame. Frame vertices keep their place; each segment's fit
/// point (flag 1) carries the arc that starts there. `tangents` sets the
/// tangent at frame vertices (PEDIT Tangent), which then carries flag 2. Widths
/// carry over: frame vertices keep theirs, and fitted vertices taper between the
/// frame widths on either side of them.
fn fit_entity(entity: &EntityType, tangents: &[(usize, f64)]) -> Result<EntityType, &'static str> {
    use codec::entities::polyline::{PolylineFlags, SmoothSurfaceType, Vertex2D, VertexFlags};
    let mut polyline = match entity {
        EntityType::Polyline2D(p) => p.clone(),
        EntityType::LwPolyline(p) => heavy_from_lightweight(p),
        _ => return Err("PEDIT Fit: only a polyline can be fitted."),
    };
    let closed = polyline.flags.is_closed();
    let frame: Vec<Vertex2D> = frame_vertices(&polyline).into_iter().cloned().collect();
    let widths: Vec<(f64, f64)> = frame
        .iter()
        .map(|v| crate::entities::polyline::polyline2d_vertex_segment_widths(v, polyline.start_width, polyline.end_width))
        .collect();
    // Each frame vertex keeps its own widths. A fitted vertex sits on the
    // segment that leaves the frame vertex before it, so it tapers from that
    // vertex's end width to the start width of the next frame vertex.
    let width_at = |index: usize| widths.get(index).copied().unwrap_or((0.0, 0.0));
    let points: Vec<[f64; 2]> = frame.iter().map(|v| [v.location.x, v.location.y]).collect();
    let fitted = crate::entities::polyline::curve_fit_points(&points, closed, tangents)?;
    let elevation = polyline.elevation;
    let mut vertices = Vec::with_capacity(fitted.len());
    let mut frame_records = frame.into_iter();
    let mut frame_index = 0usize;
    for point in fitted {
        if point.fit {
            let before = if frame_index > 0 {
                frame_index - 1
            } else if closed {
                widths.len().saturating_sub(1)
            } else {
                0
            };
            let mut vertex = Vertex2D::new(Vector3::new(point.point[0], point.point[1], elevation));
            vertex.flags = VertexFlags::from_bits(VertexFlags::EXTRA_VERTEX.bits());
            vertex.start_width = width_at(before).1;
            vertex.end_width = width_at(frame_index).0;
            vertex.bulge = point.bulge;
            vertices.push(vertex);
            continue;
        }
        let Some(mut vertex) = frame_records.next() else {
            return Err("PEDIT Fit: the frame and the fitted vertices disagree.");
        };
        let tangent = tangents.iter().find(|(index, _)| *index == frame_index);
        vertex.flags = VertexFlags::from_bits(if tangent.is_some() { VertexFlags::CURVE_FIT_TANGENT.bits() } else { 0 });
        vertex.curve_tangent = tangent.map_or(0.0, |(_, angle)| angle.rem_euclid(std::f64::consts::TAU));
        (vertex.start_width, vertex.end_width) = width_at(frame_index);
        vertex.bulge = point.bulge;
        vertices.push(vertex);
        frame_index += 1;
    }
    let kept = polyline.flags.bits()
        & !(PolylineFlags::CLOSED.bits() | PolylineFlags::CURVE_FIT.bits() | PolylineFlags::SPLINE_FIT.bits());
    let closed_bit = if closed { PolylineFlags::CLOSED.bits() } else { 0 };
    polyline.flags = PolylineFlags::from_bits(kept | closed_bit | PolylineFlags::CURVE_FIT.bits());
    polyline.smooth_surface = SmoothSurfaceType::None;
    polyline.vertices = vertices;
    Ok(EntityType::Polyline2D(polyline))
}

/// The tangents a curve-fit polyline keeps at its frame vertices, in the form
/// `fit_entity` takes them: the frame index and the angle.
fn curve_fit_tangents(polyline: &codec::entities::Polyline2D) -> Vec<(usize, f64)> {
    use codec::entities::polyline::VertexFlags;
    frame_vertices(polyline)
        .into_iter()
        .enumerate()
        .filter(|(_, vertex)| vertex.flags.bits() & VertexFlags::CURVE_FIT_TANGENT.bits() != 0)
        .map(|(frame_index, vertex)| (frame_index, vertex.curve_tangent))
        .collect()
}

/// Why PEDIT Fit (with these tangents) cannot fit `entity`, or `None` when it can.
pub fn fit_refusal(entity: &EntityType, op: &PeditOp) -> Option<&'static str> {
    let tangents: &[(usize, f64)] = match op {
        PeditOp::Fit => &[],
        PeditOp::FitWithTangents(values) => values.as_slice(),
        _ => return None,
    };
    fit_entity(entity, tangents).err()
}

fn defining_vertices(polyline: &codec::entities::Polyline2D) -> Vec<codec::entities::Vertex2D> {
    // Fit knees (flag 1) and spline-generated points (flag 8) are not originals.
    polyline.vertices.iter().enumerate().filter(|(_, vertex)| vertex.flags.bits() & (1 | 8) == 0).map(|(index, vertex)| {
        let mut original = vertex.clone();
        if let Some(knee) = polyline.vertices[index + 1..].iter().take_while(|next| next.flags.bits() & (1 | 8) != 0).last() {
            original.end_width = knee.end_width;
        }
        original
    }).collect()
}

fn decurve_entity(entity: &EntityType) -> Option<EntityType> {
    let mut result = match entity {
        EntityType::LwPolyline(p) => p.clone(),
        EntityType::Polyline2D(p) => {
            let mut result = codec::LwPolyline::new();
            result.common = p.common.clone(); result.normal = p.normal;
            result.elevation = p.elevation; result.thickness = p.thickness;
            result.is_closed = p.flags.is_closed(); result.plinegen = p.flags.bits() & 128 != 0;
            result.vertices = defining_vertices(p).iter().map(|v| {
                let mut vertex = LwVertex::new(Vector2::new(v.location.x, v.location.y));
                vertex.vertex_id = v.id;
                let (start, end) = crate::entities::polyline::polyline2d_vertex_segment_widths(v, p.start_width, p.end_width);
                vertex.start_width = start;
                vertex.end_width = end;
                vertex
            }).collect();
            result
        }
        _ => return None,
    };
    for vertex in &mut result.vertices { vertex.bulge = 0.0; }
    if let Some(width) = result.vertices.first().map(|v| v.start_width) {
        if result.vertices.iter().all(|v| v.start_width == width && v.end_width == width) {
            result.constant_width = width;
        }
    }
    Some(EntityType::LwPolyline(result))
}

/// Precision of the polyline a native spline converts to (SPLINEDIT's default).
pub const SPLINE_TO_POLYLINE_PRECISION: u8 = 10;

/// The frame of a polyline: the vertices a curve or spline fit did not
/// generate (flags 1 and 8). A plain polyline's frame is all its vertices, and
/// a spline-fit polyline's frame is its spline frame control points (flag 16).
fn frame_vertices(polyline: &codec::entities::Polyline2D) -> Vec<&codec::entities::Vertex2D> {
    crate::entities::polyline::frame_indices(polyline)
        .into_iter()
        .map(|index| &polyline.vertices[index])
        .collect()
}

/// The SPLINESEGS a spline-fit polyline was made with, read back from its generated
/// vertices against its frame (the file does not store the count). `None` when the
/// generated vertices do not fit a spline of that frame.
fn spline_fit_segments(polyline: &codec::entities::Polyline2D) -> Option<i16> {
    use codec::entities::polyline::SmoothSurfaceType;
    let spline_type: i16 = match polyline.smooth_surface {
        SmoothSurfaceType::QuadraticBSpline => 5,
        SmoothSurfaceType::CubicBSpline => 6,
        _ => return None,
    };
    let frame_count = frame_vertices(polyline).len();
    let generated = polyline.vertices.len().checked_sub(frame_count)?;
    let closed = polyline.flags.is_closed();
    // The spans a frame of this size has, as the spline fit builds them.
    let spans = if closed {
        frame_count
    } else if spline_type == 6 && frame_count == 3 {
        1
    } else {
        frame_count.checked_sub(if spline_type == 5 { 2 } else { 3 })?
    };
    if spans == 0 {
        return None;
    }
    let segments = if closed {
        generated / spans
    } else {
        generated.checked_sub(1)? / spans
    };
    i16::try_from(segments).ok().filter(|segments| *segments > 0)
}

/// Regenerates a spline-fit polyline's generated vertices from its current frame
/// with `segments` per span. False when the spline cannot be built from the frame.
fn regenerate_spline_fit_with(polyline: &mut codec::entities::Polyline2D, segments: i16) -> bool {
    use codec::entities::polyline::SmoothSurfaceType;
    let spline_type: i16 = match polyline.smooth_surface {
        SmoothSurfaceType::QuadraticBSpline => 5,
        SmoothSurfaceType::CubicBSpline => 6,
        _ => return false,
    };
    let closed = polyline.flags.is_closed();
    let frame: Vec<codec::entities::Vertex2D> =
        frame_vertices(polyline).into_iter().cloned().collect();
    let points: Vec<[f64; 2]> = frame.iter().map(|v| [v.location.x, v.location.y]).collect();
    let Some(generated) =
        crate::entities::polyline::spline_fit_points(&points, closed, spline_type, segments)
    else {
        return false;
    };
    polyline.vertices =
        crate::entities::polyline::spline_fit_vertex_list(frame, &generated, polyline.elevation);
    true
}

/// Why PEDIT Spline cannot spline-fit `entity`, or `None` when it can.
pub fn spline_refusal(entity: &EntityType) -> Option<&'static str> {
    let (count, thickness, width_free) = match entity {
        EntityType::LwPolyline(p) => (
            p.vertices.len(),
            p.thickness,
            p.constant_width == 0.0
                && p.vertices.iter().all(|v| v.start_width == 0.0 && v.end_width == 0.0),
        ),
        EntityType::Polyline2D(p) => (
            frame_vertices(p).len(),
            p.thickness,
            p.start_width == 0.0
                && p.end_width == 0.0
                && p.vertices.iter().all(|v| v.start_width == 0.0 && v.end_width == 0.0),
        ),
        _ => return None,
    };
    if count < 3 {
        return Some("PEDIT Spline: a spline needs at least three vertices.");
    }
    if thickness != 0.0 {
        return Some("PEDIT Spline: a polyline with thickness cannot become a spline.");
    }
    if !width_free {
        return Some("PEDIT Spline: a polyline with width cannot become a spline; set its width to 0 first.");
    }
    None
}

/// A lightweight polyline as the heavy 2D POLYLINE AutoCAD keeps for it, with
/// each vertex at the polyline's elevation.
fn heavy_from_lightweight(p: &codec::LwPolyline) -> codec::entities::Polyline2D {
    use codec::entities::polyline::{PolylineFlags, Vertex2D};
    let mut result = codec::entities::Polyline2D::new();
    result.common = p.common.clone();
    result.normal = p.normal;
    result.elevation = p.elevation;
    result.thickness = p.thickness;
    result.flags = PolylineFlags::from_bits((p.is_closed as u16) | if p.plinegen { 128 } else { 0 });
    result.vertices = p
        .vertices
        .iter()
        .map(|v| {
            let mut vertex = Vertex2D::new(Vector3::new(v.location.x, v.location.y, p.elevation));
            let (start, end) = crate::entities::lwpolyline::vertex_segment_widths(v, p.constant_width);
            vertex.start_width = start;
            vertex.end_width = end;
            vertex.id = v.vertex_id;
            vertex
        })
        .collect();
    result
}

/// PEDIT Spline, as AutoCAD: the polyline stays (or becomes) a heavy POLYLINE
/// with the spline-fit flag (4) and the spline type in group 75. Its frame
/// vertices keep their order with flag 16 (spline frame control point), and
/// the generated points (flag 8) follow the first frame vertex, so the curve
/// is drawn through the generated vertices. The frame is the polyline's own
/// vertices, or its frame when it is already spline- or curve-fit.
fn spline_fit_entity(entity: &EntityType, spline_type: i16, segments: i16) -> Option<EntityType> {
    use codec::entities::polyline::{PolylineFlags, SmoothSurfaceType, Vertex2D};
    if spline_refusal(entity).is_some() {
        return None;
    }
    let mut polyline = match entity {
        EntityType::Polyline2D(p) => p.clone(),
        EntityType::LwPolyline(p) => heavy_from_lightweight(p),
        _ => return None,
    };
    let closed = polyline.flags.is_closed();
    let frame: Vec<Vertex2D> = frame_vertices(&polyline).into_iter().cloned().collect();
    let points: Vec<[f64; 2]> = frame.iter().map(|v| [v.location.x, v.location.y]).collect();
    let generated = crate::entities::polyline::spline_fit_points(&points, closed, spline_type, segments)?;
    polyline.vertices = crate::entities::polyline::spline_fit_vertex_list(
        frame,
        &generated,
        polyline.elevation,
    );
    let kept = polyline.flags.bits()
        & !(PolylineFlags::CLOSED.bits() | PolylineFlags::CURVE_FIT.bits() | PolylineFlags::SPLINE_FIT.bits());
    let closed_bit = if closed { PolylineFlags::CLOSED.bits() } else { 0 };
    polyline.flags = PolylineFlags::from_bits(kept | closed_bit | PolylineFlags::SPLINE_FIT.bits());
    polyline.smooth_surface = if spline_type == 5 {
        SmoothSurfaceType::QuadraticBSpline
    } else {
        SmoothSurfaceType::CubicBSpline
    };
    Some(EntityType::Polyline2D(polyline))
}

#[cfg(test)]
mod editing_tests {
    use super::*;
    use codec::entities::{Polyline2D, Vertex2D};

    /// Moving a frame vertex of a spline-fit polyline regenerates its fitted curve
    /// from the moved frame, as the grip route does: the drawn vertices are the
    /// spline of the new frame with the same type and segment count.
    #[test]
    fn pedit_vertex_move_regenerates_the_fitted_curve_of_a_spline_fit_polyline() {
        let frame = [[0.0, 0.0], [100.0, 0.0], [120.0, 80.0], [40.0, 120.0]];
        let mut pl = Polyline2D::new();
        pl.vertices = frame
            .iter()
            .map(|p| Vertex2D::new(Vector3::new(p[0], p[1], 0.0)))
            .collect();
        let mut entity = EntityType::Polyline2D(pl);
        assert!(apply_pedit(
            &mut entity,
            &PeditOp::Spline { spline_type: 6, segments: 8 },
        ));
        // Frame vertex 1 sits after the fitted points that follow frame vertex 0.
        let EntityType::Polyline2D(fitted) = &entity else {
            panic!("the polyline is still a heavy polyline");
        };
        let frame_index = crate::entities::polyline::frame_indices(fitted)[1];
        assert!(apply_pedit(
            &mut entity,
            &PeditOp::EditVertex {
                index: frame_index,
                point: glam::DVec3::new(100.0, 60.0, 0.0),
                insert: false,
            },
        ));
        let EntityType::Polyline2D(fitted) = &entity else {
            panic!("the polyline is still a heavy polyline");
        };
        let drawn: Vec<[f64; 2]> = crate::entities::polyline::drawn_vertices2d(fitted)
            .expect("the fit data stays")
            .iter()
            .map(|v| [v.location.x, v.location.y])
            .collect();
        let moved_frame = [[0.0, 0.0], [100.0, 60.0], [120.0, 80.0], [40.0, 120.0]];
        let expected =
            crate::entities::polyline::spline_fit_points(&moved_frame, false, 6, 8)
                .expect("the moved frame splines");
        assert_eq!(drawn.len(), expected.len(), "the curve has the same segments");
        for (got, want) in drawn.iter().zip(&expected) {
            assert!(
                (got[0] - want[0]).abs() <= 1e-9 && (got[1] - want[1]).abs() <= 1e-9,
                "fitted point {got:?} is not the moved curve's {want:?}"
            );
        }
    }

    /// A fitted point of a spline-fit polyline is not a frame vertex: PEDIT refuses
    /// to move it, and the polyline is unchanged rather than silently regenerated.
    #[test]
    fn pedit_move_of_a_fitted_point_of_a_spline_fit_polyline_is_refused() {
        let mut pl = Polyline2D::new();
        pl.vertices = [[0.0, 0.0], [100.0, 0.0], [120.0, 80.0], [40.0, 120.0]]
            .iter()
            .map(|p| Vertex2D::new(Vector3::new(p[0], p[1], 0.0)))
            .collect();
        let mut entity = EntityType::Polyline2D(pl);
        assert!(apply_pedit(
            &mut entity,
            &PeditOp::Spline { spline_type: 6, segments: 8 },
        ));
        let before = entity.clone();
        let EntityType::Polyline2D(fitted) = &entity else {
            panic!("the polyline is still a heavy polyline");
        };
        let fitted_index = (0..fitted.vertices.len())
            .find(|index| !crate::entities::polyline::frame_indices(fitted).contains(index))
            .expect("a fitted point");
        let applied = apply_pedit(
            &mut entity,
            &PeditOp::EditVertex {
                index: fitted_index,
                point: glam::DVec3::new(5.0, 5.0, 0.0),
                insert: false,
            },
        );
        assert!(!applied, "a fitted point is refused");
        assert_eq!(entity, before, "the polyline is unchanged");
    }

    /// Moving a frame vertex of a curve-fit polyline refits the curve from the
    /// moved frame: the result is the fit a fresh PEDIT Fit of that frame gives,
    /// not the curve the frame had before the move.
    #[test]
    fn pedit_move_of_a_frame_vertex_of_a_curve_fit_polyline_refits_the_curve() {
        let frame = [[0.0, 0.0], [100.0, 0.0], [120.0, 80.0], [40.0, 120.0]];
        let moved = [[0.0, 0.0], [100.0, 60.0], [120.0, 80.0], [40.0, 120.0]];
        let polyline_of = |points: &[[f64; 2]]| {
            let mut pl = Polyline2D::new();
            pl.vertices = points
                .iter()
                .map(|p| Vertex2D::new(Vector3::new(p[0], p[1], 0.0)))
                .collect();
            EntityType::Polyline2D(pl)
        };
        let mut entity = fit_entity(&polyline_of(&frame), &[]).expect("the frame fits");
        let before = entity.clone();
        let EntityType::Polyline2D(fitted) = &entity else {
            panic!("the fit is a heavy polyline");
        };
        let frame_index = crate::entities::polyline::frame_indices(fitted)[1];
        assert!(apply_pedit(
            &mut entity,
            &PeditOp::EditVertex {
                index: frame_index,
                point: glam::DVec3::new(100.0, 60.0, 0.0),
                insert: false,
            },
        ));
        let fresh = fit_entity(&polyline_of(&moved), &[]).expect("the moved frame fits");
        let (EntityType::Polyline2D(got), EntityType::Polyline2D(want)) = (&entity, &fresh) else {
            panic!("both fits are heavy polylines");
        };
        assert_eq!(got.vertices.len(), want.vertices.len(), "the curve has the same fitted points");
        for (g, w) in got.vertices.iter().zip(&want.vertices) {
            assert!(
                (g.location.x - w.location.x).abs() <= 1e-9 && (g.location.y - w.location.y).abs() <= 1e-9,
                "fitted point {:?} is not the moved curve's {:?}",
                g.location,
                w.location
            );
        }
        assert_ne!(entity, before, "the curve moved with its frame");
    }

    fn lightweight(handle: u64, points: &[[f64; 2]]) -> EntityType {
        let mut polyline = codec::LwPolyline::new();
        polyline.common.handle = Handle::new(handle);
        polyline.vertices = points
            .iter()
            .map(|point| LwVertex::new(Vector2::new(point[0], point[1])))
            .collect();
        EntityType::LwPolyline(polyline)
    }

    fn command(entities: Vec<EntityType>, preselected: &[Handle]) -> PeditCommand {
        let info = entities
            .iter()
            .map(|entity| {
                (
                    entity.common().handle.value(),
                    PeditTarget {
                        is_poly: matches!(entity, EntityType::LwPolyline(_) | EntityType::Polyline2D(_)),
                        convertible: matches!(entity, EntityType::Line(_) | EntityType::Arc(_)),
                        mesh_size: None,
                        mesh_closed: None,
                    },
                )
            })
            .collect();
        PeditCommand::new(info, 0, 6, 6)
            .with_preselection(preselected)
            .with_entities(entities)
    }

    #[test]
    fn tangent_accepts_a_typed_angle_and_forwards_it_to_fit() {
        let handle = Handle::new(1);
        let mut command = command(
            vec![lightweight(1, &[[0.0, 0.0], [1.0, 1.0], [2.0, 0.0]])],
            &[handle],
        );
        assert!(matches!(command.on_text_input("E"), Some(CmdResult::NeedPoint)));
        assert!(matches!(command.on_text_input("T"), Some(CmdResult::NeedPoint)));
        assert!(command.input_kind().wants_text());
        assert!(matches!(command.on_text_input("90"), Some(CmdResult::NeedPoint)));
        assert!(matches!(command.on_text_input("X"), Some(CmdResult::NeedPoint)));

        let Some(CmdResult::PeditOp { op: PeditOp::FitWithTangents(values), .. }) =
            command.on_text_input("F")
        else {
            panic!("expected the tangent constraint to be forwarded to Fit");
        };
        assert_eq!(values.len(), 1);
        assert_eq!(values[0].0, 0);
        assert!((values[0].1 - std::f64::consts::FRAC_PI_2).abs() < 1e-12);
    }

    #[test]
    fn tangent_accepts_degrees_minutes_seconds() {
        let handle = Handle::new(1);
        let mut command = command(
            vec![lightweight(1, &[[0.0, 0.0], [1.0, 1.0], [2.0, 0.0]])],
            &[handle],
        );
        assert!(matches!(command.on_text_input("E"), Some(CmdResult::NeedPoint)));
        assert!(matches!(command.on_text_input("T"), Some(CmdResult::NeedPoint)));
        assert!(matches!(command.on_text_input("45d30'"), Some(CmdResult::NeedPoint)));
        assert!(matches!(command.on_text_input("X"), Some(CmdResult::NeedPoint)));
        let Some(CmdResult::PeditOp { op: PeditOp::FitWithTangents(values), .. }) =
            command.on_text_input("F")
        else {
            panic!("expected the tangent constraint to be forwarded to Fit");
        };
        assert!((values[0].1 - 45.5_f64.to_radians()).abs() < 1e-12, "{}", values[0].1);
    }

    #[test]
    fn width_accepts_a_fraction_and_refuses_text_with_its_own_message() {
        let handle = Handle::new(1);
        let mut command = command(
            vec![lightweight(1, &[[0.0, 0.0], [1.0, 1.0], [2.0, 0.0]])],
            &[handle],
        );
        command.mode = Mode::PolyWidthStart(1, 0.0);
        assert!(matches!(command.on_text_input("1/2"), Some(CmdResult::NeedPoint)));
        assert!(matches!(command.mode, Mode::PolyWidthEnd(1, width) if (width - 0.5).abs() < 1e-12));

        command.mode = Mode::PolyWidthStart(1, 0.0);
        let Some(CmdResult::ReportError(text)) = command.on_text_input("abc") else {
            panic!("a width that is not a number must be refused with a message");
        };
        assert!(text.contains("PEDIT") && text.contains("width"), "{text}");
        assert!(matches!(command.mode, Mode::PolyWidthStart(1, _)), "the width prompt stays open");
    }

    #[test]
    fn join_fuzz_that_is_not_a_length_is_refused_with_its_own_message() {
        let handle = Handle::new(1);
        let mut command = command(
            vec![lightweight(1, &[[0.0, 0.0], [1.0, 0.0]])],
            &[handle],
        );
        command.mode = Mode::MultipleJoin;
        let Some(CmdResult::ReportError(text)) = command.on_text_input("fuzzy") else {
            panic!("a fuzz distance that is not a number must be refused with a message");
        };
        assert!(text.contains("PEDIT") && text.contains("fuzz"), "{text}");
        assert!(matches!(command.mode, Mode::MultipleJoin), "the fuzz prompt stays open");
    }

    #[test]
    fn global_width_applies_to_both_polyline_representations() {
        let mut heavy = Polyline2D::new();
        heavy.start_width = 1.0;
        heavy.end_width = 2.0;
        heavy.vertices = vec![
            Vertex2D::new(Vector3::new(0.0, 0.0, 0.0)),
            Vertex2D::new(Vector3::new(1.0, 0.0, 0.0)),
        ];
        let mut entity = EntityType::Polyline2D(heavy);
        assert!(apply_pedit(&mut entity, &PeditOp::SetWidth(3.5)));
        let EntityType::Polyline2D(polyline) = &entity else { unreachable!() };
        assert_eq!((polyline.start_width, polyline.end_width), (3.5, 3.5));
        assert!(polyline
            .vertices
            .iter()
            .all(|vertex| vertex.start_width == 3.5 && vertex.end_width == 3.5));
        assert!(!apply_pedit(&mut entity, &PeditOp::SetWidth(f64::NAN)));
    }

    #[test]
    fn vertex_ranges_preserve_complete_endpoint_records() {
        let mut entity = lightweight(
            7,
            &[[0.0, 0.0], [1.0, 0.0], [2.0, 1.0], [3.0, 1.0], [4.0, 0.0]],
        );
        let EntityType::LwPolyline(polyline) = &mut entity else { unreachable!() };
        for (index, vertex) in polyline.vertices.iter_mut().enumerate() {
            vertex.bulge = index as f64 / 10.0;
            vertex.start_width = index as f64 + 0.25;
            vertex.end_width = index as f64 + 0.75;
        }

        let split = edit_vertex_range(&entity, 1, 3, true).unwrap();
        assert_eq!(split.len(), 2);
        let EntityType::LwPolyline(first) = &split[0] else { unreachable!() };
        let EntityType::LwPolyline(second) = &split[1] else { unreachable!() };
        assert_eq!(first.vertices.len(), 2);
        assert_eq!(second.vertices.len(), 2);
        // A split piece's new last vertex carries no stale outgoing segment data.
        assert_eq!(first.vertices[1].bulge, 0.0);
        assert_eq!(first.vertices[1].start_width, 0.0);
        assert_eq!(first.vertices[1].end_width, 0.0);
        assert_eq!(second.vertices[0].bulge, 0.3);
        assert_eq!(second.vertices[0].start_width, 3.25);
        // The second piece ends at the polyline's own open end, which keeps its data.
        assert_eq!(second.vertices.last().unwrap().bulge, 0.4);

        let straightened = edit_vertex_range(&entity, 1, 3, false).unwrap();
        let EntityType::LwPolyline(straightened) = &straightened[0] else { unreachable!() };
        assert_eq!(straightened.vertices.len(), 4);
        assert_eq!(straightened.vertices[1].bulge, 0.0);
        assert_eq!(straightened.vertices[1].start_width, 1.25);
        assert_eq!(straightened.vertices[1].end_width, 1.75);
        assert!(edit_vertex_range(&entity, 0, 0, true).is_none());
    }

    #[test]
    fn fit_and_decurve_preserve_plane_identity_and_uniform_width() {
        let mut entity = lightweight(9, &[[0.0, 0.0], [1.0, 1.0], [2.0, 0.0]]);
        let EntityType::LwPolyline(polyline) = &mut entity else { unreachable!() };
        polyline.constant_width = 2.0;
        polyline.elevation = 4.0;
        polyline.thickness = -1.5;
        polyline.normal = Vector3::new(0.0, 0.0, 1.0);

        assert!(apply_pedit(
            &mut entity,
            &PeditOp::FitWithTangents(vec![(0, 0.0)])
        ));
        let EntityType::Polyline2D(fitted) = &entity else { panic!("Fit must use the legacy fitted representation") };
        assert_eq!(fitted.common.handle, Handle::new(9));
        assert_eq!(fitted.elevation, 4.0);
        assert_eq!(fitted.thickness, -1.5);
        assert!(fitted.vertices.len() > 3);
        assert!(fitted.vertices[0].flags.bits() & 2 != 0);

        assert!(apply_pedit(&mut entity, &PeditOp::Decurve));
        let EntityType::LwPolyline(straight) = &entity else { panic!("Decurve must restore a lightweight polyline") };
        assert_eq!(straight.common.handle, Handle::new(9));
        assert_eq!(straight.constant_width, 2.0);
        assert_eq!(straight.vertices.len(), 3);
        assert!(straight.vertices.iter().all(|vertex| vertex.bulge == 0.0));
    }

    #[test]
    fn multiple_decline_and_fuzz_join_keep_the_command_active() {
        *JOIN_TYPE.lock().unwrap_or_else(|error| error.into_inner()) = JoinType::Extend;
        let mut line = codec::entities::Line::new();
        line.common.handle = Handle::new(11);
        let mut arc = codec::entities::Arc::new();
        arc.common.handle = Handle::new(12);
        let mut declined = command(
            vec![EntityType::Line(line), EntityType::Arc(arc)],
            &[Handle::new(11), Handle::new(12)],
        );
        assert!(matches!(declined.on_text_input("N"), Some(CmdResult::NeedPoint)));
        assert!(declined.needs_entity_pick());

        let handles = [Handle::new(21), Handle::new(22)];
        let mut joined = command(
            vec![
                lightweight(21, &[[0.0, 0.0], [1.0, 0.0]]),
                lightweight(22, &[[1.0, 0.0], [2.0, 0.0]]),
            ],
            &handles,
        );
        assert!(matches!(joined.on_text_input("J"), Some(CmdResult::NeedPoint)));
        let Some(CmdResult::PeditOp {
            op: PeditOp::JoinSelection(selected, fuzz, kind),
            ..
        }) = joined.on_text_input("0.25")
        else {
            panic!("expected a source-directed multiple join");
        };
        assert_eq!(selected, handles);
        assert_eq!(fuzz, 0.25);
        assert_eq!(kind, JoinType::Extend);

        let mut remembered = command(
            vec![
                lightweight(21, &[[0.0, 0.0], [1.0, 0.0]]),
                lightweight(22, &[[1.0, 0.0], [2.0, 0.0]]),
            ],
            &handles,
        );
        assert!(matches!(
            remembered.on_text_input("J"),
            Some(CmdResult::NeedPoint)
        ));
        assert!(remembered.prompt().contains("<0.25>"));
        *JOIN_FUZZ.lock().unwrap_or_else(|error| error.into_inner()) = 0.0;
    }

    #[test]
    fn join_fuzz_extends_only_supported_straight_terminals_within_the_limit() {
        let source = lightweight(31, &[[0.0, 0.0], [1.0, 0.0]]);
        let candidate = lightweight(32, &[[2.0, 2.0], [2.0, 1.0]]);
        let candidates = [(Handle::new(32), &candidate)];

        assert!(join_selection_extend(&source, &candidates, 0.99,
            JoinType::Extend, None).is_none());
        let (joined, consumed) = join_selection_extend(&source, &candidates, 1.0,
            JoinType::Extend, None).unwrap();
        assert_eq!(consumed, vec![Handle::new(32)]);
        let EntityType::LwPolyline(joined) = joined else {
            panic!("expected a lightweight polyline");
        };
        assert_eq!(joined.common.handle, Handle::new(31));
        let points: Vec<_> = joined
            .vertices
            .iter()
            .map(|vertex| [vertex.location.x, vertex.location.y])
            .collect();
        assert_eq!(points, vec![[0.0, 0.0], [2.0, 0.0], [2.0, 2.0]]);

        let mut curved = source.clone();
        let EntityType::LwPolyline(polyline) = &mut curved else {
            unreachable!()
        };
        polyline.vertices[0].bulge = 0.25;
        assert!(join_selection_extend(&curved, &candidates, 2.0,
            JoinType::Extend, None).is_none());

        let parallel = lightweight(33, &[[2.0, 1.0], [1.0, 1.0]]);
        assert!(join_selection_extend(
            &source,
            &[(Handle::new(33), &parallel)],
            2.0,
            JoinType::Extend,
            None,
        )
        .is_none());
    }

    #[test]
    fn add_join_inserts_a_connector_without_moving_endpoints() {
        let source = lightweight(41, &[[0.0, 0.0], [1.0, 0.0]]);
        let candidate = lightweight(42, &[[3.0, 0.0], [4.0, 0.0]]);
        let (joined, consumed) = join_selection_extend(
            &source,
            &[(Handle::new(42), &candidate)],
            0.1,
            JoinType::Add,
            Some(2.0),
        ).unwrap();
        assert_eq!(consumed, vec![Handle::new(42)]);
        let EntityType::LwPolyline(joined) = joined else { panic!("expected polyline") };
        let points: Vec<_> = joined.vertices.iter()
            .map(|vertex| [vertex.location.x, vertex.location.y]).collect();
        assert_eq!(points, vec![[0.0, 0.0], [1.0, 0.0], [3.0, 0.0], [4.0, 0.0]]);
    }

    #[test]
    fn connector_distance_accepts_a_shared_non_xy_plane() {
        let mut first = lightweight(51, &[[0.0, 0.0], [1.0, 0.0]]);
        let mut second = lightweight(52, &[[3.0, 0.0], [4.0, 0.0]]);
        for entity in [&mut first, &mut second] {
            let EntityType::LwPolyline(polyline) = entity else { unreachable!() };
            polyline.normal = Vector3::new(0.0, 1.0, 0.0);
            polyline.elevation = 5.0;
        }
        let distance = selection_connector_distance(
            &[(Handle::new(51), first), (Handle::new(52), second)],
            0.1,
        ).unwrap();
        assert!((distance - 0.4).abs() < 1e-12, "{distance}");
    }

    fn lw_polyline(handle: u64, vertices: Vec<LwVertex>, closed: bool) -> EntityType {
        let mut polyline = codec::LwPolyline::new();
        polyline.common.handle = Handle::new(handle);
        polyline.vertices = vertices;
        polyline.is_closed = closed;
        EntityType::LwPolyline(polyline)
    }

    /// Two lightweight paths agree vertex by vertex within 1e-9.
    fn assert_same_path(left: &EntityType, right: &EntityType) {
        let (EntityType::LwPolyline(a), EntityType::LwPolyline(b)) = (left, right) else {
            panic!("expected two lightweight polylines");
        };
        assert_eq!(a.vertices.len(), b.vertices.len(), "vertex count");
        assert_eq!(a.is_closed, b.is_closed);
        for (x, y) in a.vertices.iter().zip(&b.vertices) {
            assert!(
                (x.location.x - y.location.x).abs() < 1e-9
                    && (x.location.y - y.location.y).abs() < 1e-9
                    && (x.bulge - y.bulge).abs() < 1e-9
                    && (x.start_width - y.start_width).abs() < 1e-9
                    && (x.end_width - y.end_width).abs() < 1e-9,
                "{x:?} vs {y:?}"
            );
        }
    }

    #[test]
    fn pedit_insert_on_an_arc_segment_matches_grip_add_vertex_at_the_same_point() {
        use crate::entities::traits::Grippable;
        use crate::scene::model::object::{GripApply, GripMenuAction};
        use kernel::geom2d::BulgeArc;

        let mut first = LwVertex::with_bulge(Vector2::new(0.0, 0.0), 0.6);
        first.start_width = 1.0;
        first.end_width = 3.0;
        let original = lw_polyline(
            61,
            vec![
                first,
                LwVertex::new(Vector2::new(10.0, 0.0)),
                LwVertex::new(Vector2::new(10.0, 10.0)),
            ],
            false,
        );
        let point = BulgeArc::from_bulge([0.0, 0.0], [10.0, 0.0], 0.6)
            .unwrap()
            .sample(0.3);
        let world = DVec3::new(point[0], point[1], 0.0);

        // PEDIT: Edit vertex, Insert, then the point, through the command.
        let mut pedit = command(vec![original.clone()], &[Handle::new(61)]);
        assert!(matches!(
            pedit.on_text_input("E"),
            Some(CmdResult::NeedPoint)
        ));
        assert!(matches!(
            pedit.on_text_input("I"),
            Some(CmdResult::NeedPoint)
        ));
        let CmdResult::PeditOp { op, .. } = pedit.on_point(world) else {
            panic!("the insert point must produce a PEDIT operation");
        };
        let mut by_pedit = original.clone();
        assert!(apply_pedit(&mut by_pedit, &op));

        // Grip: Add Vertex on segment 0, then the placement drag to the same point.
        let mut by_grip = original.clone();
        let bulge = match &by_grip {
            EntityType::LwPolyline(p) => p.vertices[0].bulge,
            _ => unreachable!(),
        };
        let EntityType::LwPolyline(polyline) = &mut by_grip else {
            unreachable!()
        };
        polyline.apply_grip_menu(3, GripMenuAction::AddVertex);
        polyline.apply_grip(1, GripApply::Absolute(world));
        crate::entities::lwpolyline::refit_added_arc_vertex(&mut by_grip, 1, bulge);

        assert_same_path(&by_pedit, &by_grip);
        // Both halves stay on the original arc, and the width interpolates
        // linearly at the split parameter 0.3 along it (1 + (3 - 1) * 0.3).
        let EntityType::LwPolyline(split) = &by_pedit else {
            unreachable!()
        };
        let original_arc = BulgeArc::from_bulge([0.0, 0.0], [10.0, 0.0], 0.6).unwrap();
        let first_half = BulgeArc::from_bulge([0.0, 0.0], point, split.vertices[0].bulge).unwrap();
        let second_half =
            BulgeArc::from_bulge(point, [10.0, 0.0], split.vertices[1].bulge).unwrap();
        let pieces = [
            (first_half.sample(0.5), original_arc.sample(0.15)),
            (second_half.sample(0.5), original_arc.sample(0.65)),
        ];
        for (piece, reference) in pieces {
            let gap = (piece[0] - reference[0]).hypot(piece[1] - reference[1]);
            assert!(gap < 1e-9, "piece {piece:?} off the arc at {reference:?}");
        }
        assert!(
            (split.vertices[1].start_width - 1.6).abs() < 1e-9,
            "{}",
            split.vertices[1].start_width
        );
    }

    #[test]
    fn closing_by_properties_and_by_pedit_drop_the_same_coincident_end() {
        let corners = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 0.0]];
        let vertices: Vec<LwVertex> = corners
            .iter()
            .map(|corner| LwVertex::new(Vector2::new(corner[0], corner[1])))
            .collect();
        let open = lw_polyline(71, vertices, false);
        let EntityType::LwPolyline(open_path) = &open else { unreachable!() };
        let mut by_properties = open_path.clone();
        crate::entities::traits::PropertyEditable::apply_geom_prop(&mut by_properties, "closed", "true");
        let mut by_pedit = open.clone();
        assert!(apply_pedit(&mut by_pedit, &PeditOp::SetClosed(true)));

        assert_same_path(&EntityType::LwPolyline(by_properties.clone()), &by_pedit);
        assert_eq!(by_properties.vertices.len(), 3);
        assert!(by_properties.is_closed);
    }

    #[test]
    fn polyline2d_closing_by_properties_and_by_pedit_drop_the_same_coincident_end() {
        let mut heavy = Polyline2D::new();
        heavy.common.handle = Handle::new(72);
        heavy.vertices = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 0.0]]
            .iter()
            .map(|corner| Vertex2D::new(Vector3::new(corner[0], corner[1], 0.0)))
            .collect();
        let mut by_properties = heavy.clone();
        crate::entities::traits::PropertyEditable::apply_geom_prop(&mut by_properties, "pl2_closed", "true");
        let mut by_pedit = EntityType::Polyline2D(heavy);
        assert!(apply_pedit(&mut by_pedit, &PeditOp::SetClosed(true)));

        assert_eq!(EntityType::Polyline2D(by_properties.clone()), by_pedit);
        assert_eq!(by_properties.vertices.len(), 3);
    }

    #[test]
    fn pedit_close_of_a_coincident_end_reconciles_the_path_identity() {
        // The driver applies the operation, then reconciles durable path ids
        // against the source; dropping the duplicate end must still reconcile.
        let corners = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 0.0]];
        let vertices: Vec<LwVertex> = corners
            .iter()
            .map(|corner| LwVertex::new(Vector2::new(corner[0], corner[1])))
            .collect();
        let mut source = lw_polyline(91, vertices, false);
        codec::entities::ensure_path_identity(&mut source)
            .expect("fixture identity should initialize");
        let source_ids = codec::entities::read_path_identity(&source)
            .expect("fixture identity")
            .vertex_ids;

        let mut candidate = source.clone();
        assert!(apply_pedit(&mut candidate, &PeditOp::SetClosed(true)));
        codec::entities::reconcile_path_replacement(&source, &mut candidate)
            .expect("closing a coincident end must reconcile durable path ids");

        let EntityType::LwPolyline(closed) = &candidate else { unreachable!() };
        assert_eq!(closed.vertices.len(), 3);
        let kept = codec::entities::read_path_identity(&candidate)
            .expect("closed path keeps a valid identity")
            .vertex_ids;
        assert_eq!(kept, source_ids[..3].to_vec());
    }

    #[test]
    fn pedit_width_keeps_explicit_widths_of_other_vertices_under_a_constant_width() {
        // Vertex 0 tapers explicitly to a point; the others take the constant width.
        let mut first = LwVertex::new(Vector2::new(0.0, 0.0));
        first.start_width = 2.0;
        let mut entity = lw_polyline(
            81,
            vec![
                first,
                LwVertex::new(Vector2::new(10.0, 0.0)),
                LwVertex::new(Vector2::new(20.0, 0.0)),
            ],
            false,
        );
        let EntityType::LwPolyline(p) = &mut entity else { unreachable!() };
        p.constant_width = 5.0;

        assert!(apply_pedit(
            &mut entity,
            &PeditOp::SetVertexWidth { index: 1, start: 1.0, end: 1.0 },
        ));
        let EntityType::LwPolyline(p) = &entity else { unreachable!() };
        assert_eq!((p.vertices[0].start_width, p.vertices[0].end_width), (2.0, 0.0));
        assert_eq!((p.vertices[1].start_width, p.vertices[1].end_width), (1.0, 1.0));
        assert_eq!((p.vertices[2].start_width, p.vertices[2].end_width), (5.0, 5.0));
    }
}

// ── Autocomplete registry ─────────────────────────────────
inventory::submit!(crate::command::CommandRegistration { names: &["PEDIT"] });  // PeditCommand


/// Extend terminal spans on their source line or circle, then reuse the source
/// join. Add inserts a straight connector without changing either terminal.
pub fn join_selection_extend(source: &EntityType, candidates: &[(Handle, &EntityType)], fuzz: f64, kind: JoinType, connector_distance: Option<f64>) -> Option<(EntityType, Vec<Handle>)> {
    use kernel::geom2d::BulgeArc;
    use kernel::space::{Plane, Vec3};
    struct Terminal {
        start: bool,
        points: [[f64; 3]; 2],
        plane: Plane,
        arc: Option<BulgeArc>,
    }
    fn endpoint(entity: &EntityType, start: bool) -> Option<Terminal> {
        let (points, normal, elevation, bulge) = match entity {
            EntityType::LwPolyline(p) if !p.is_closed && p.vertices.len() >= 2 => {
                let n = p.vertices.len(); let segment = if start {0} else {n-2};
                let indices = if start {[1,0]} else {[n-2,n-1]};
                (indices.map(|i| [p.vertices[i].location.x,p.vertices[i].location.y]),p.normal,p.elevation,p.vertices[segment].bulge)
            }
            EntityType::Polyline2D(p) if !p.is_closed() && p.vertices.len() >= 2 => {
                let n = p.vertices.len(); let segment = if start {0} else {n-2};
                let indices = if start {[1,0]} else {[n-2,n-1]};
                (indices.map(|i| [p.vertices[i].location.x,p.vertices[i].location.y]),p.normal,p.elevation,p.vertices[segment].bulge)
            }
            _ => return None,
        };
        let arc = if bulge == 0.0 { None } else {
            Some(BulgeArc::from_bulge(if start { points[1] } else { points[0] }, if start { points[0] } else { points[1] }, bulge)?)
        };
        let plane = crate::entities::curve::ocs_plane(normal,elevation);
        let points = points.map(|point| plane.point_at(point));
        points.iter().flatten().all(|value| value.is_finite()).then_some(Terminal { start, points, plane, arc })
    }
    fn arc_joint(a: &Terminal, b: &Terminal, fuzz: f64) -> Option<[f64; 3]> {
        let plane = if a.arc.is_some() { a.plane } else { b.plane };
        let world = [a.points[0], a.points[1], b.points[0], b.points[1]];
        let tolerance = kernel::space::coplanarity_tolerance(&world);
        if !tolerance.is_finite() || world.iter().any(|point| !plane.contains(*point, tolerance)) { return None; }
        let normal = Vec3::from(plane.normal()?);
        for terminal in [a, b] {
            if terminal.arc.is_some() && normal.cross(Vec3::from(terminal.plane.normal()?)).length() > 1e-9 {
                return None;
            }
        }
        let circle = |end: &Terminal| -> Option<([f64; 2], f64)> {
            let arc = end.arc?;
            let world_center = end.plane.point_at(arc.center);
            if !plane.contains(world_center, tolerance) { return None; }
            let center = plane.project(world_center)?;
            Some((center, arc.radius))
        };
        let local = match (circle(a), circle(b)) {
            (Some((ca, ra)), Some((cb, rb))) => kernel::geom2d::intersect::circle_circle_points(ca, ra, cb, rb),
            (ca, cb) => {
                let (center, radius, line) = if let Some((center, radius)) = ca { (center, radius, b) }
                    else { let (center, radius) = cb?; (center, radius, a) };
                let fixed = plane.project(line.points[0])?;
                let end = plane.project(line.points[1])?;
                let direction = [end[0] - fixed[0], end[1] - fixed[1]];
                kernel::geom2d::intersect::line_circle(fixed, direction, center, radius).into_iter()
                    .filter(|parameter| parameter.is_finite() && *parameter > 0.0)
                    .map(|parameter| [fixed[0] + parameter * direction[0], fixed[1] + parameter * direction[1]])
                    .collect()
            }
        };
        local.into_iter().map(|point| plane.point_at(point))
            .filter(|point| point.iter().all(|value| value.is_finite()))
            .filter_map(|point| {
                let da = Vec3::from(point).distance(Vec3::from(a.points[1]));
                let db = Vec3::from(point).distance(Vec3::from(b.points[1]));
                let distance = da + db;
                (da <= fuzz && db <= fuzz && distance.is_finite()).then_some((point, distance))
            })
            .min_by(|left, right| left.1.total_cmp(&right.1)).map(|(point, _)| point)
    }
    fn closest_join(a: &[Terminal], b: &[Terminal], fuzz: f64, connector: f64, kind: JoinType) -> Option<(usize, usize, Option<[f64; 3]>)> {
        let phases: &[JoinType] = match kind {
            JoinType::Extend => &[JoinType::Extend], JoinType::Add => &[JoinType::Add],
            JoinType::Both => &[JoinType::Extend, JoinType::Add],
        };
        for &phase in phases {
            let mut best: Option<(usize, usize, Option<[f64; 3]>, f64)> = None;
            for (i, left) in a.iter().enumerate() {
                for (j, right) in b.iter().enumerate() {
                    let joint = if phase == JoinType::Extend && (left.arc.is_some() || right.arc.is_some()) {
                        arc_joint(left, right, fuzz).map(Some)
                    } else {
                        // Add uses only the terminal gap; the chord is not used to
                        // replace or approximate an arc's source geometry.
                        kernel::space::endpoint_join::join_line_ends(left.points, right.points, fuzz, connector, phase)
                    };
                    let Some(joint) = joint else { continue; };
                    let gap = Vec3::from(left.points[1]).distance(Vec3::from(right.points[1]));
                    if gap.is_finite() && best.as_ref().is_none_or(|old| gap < old.3) {
                        best = Some((i, j, joint, gap));
                    }
                }
            }
            if let Some((i, j, joint, _)) = best { return Some((i, j, joint)); }
        }
        None
    }
    fn move_endpoint(entity: &mut EntityType, start: bool, point: [f64;3]) -> Option<()> {
        let terminal = endpoint(entity, start)?;
        let local = terminal.plane.project(point)?;
        let bulge = if let Some(arc) = terminal.arc {
            if point == terminal.points[1] { None } else {
                let angle = (local[1] - arc.center[1]).atan2(local[0] - arc.center[0]);
                let old_angle = if start { arc.start_angle } else { arc.end_angle };
                let turn = (angle - old_angle + std::f64::consts::PI).rem_euclid(TAU)
                    - std::f64::consts::PI;
                let sweep = arc.sweep + if start { -turn } else { turn };
                // Trimming past the fixed end cannot wrap into a near-full circle.
                if !sweep.is_finite() || sweep * arc.sweep.signum() <= 0.0 || sweep.abs() >= TAU {
                    return None;
                }
                let bulge = (sweep / 4.0).tan();
                if !bulge.is_finite() || bulge == 0.0 { return None; }
                Some(bulge)
            }
        } else { None };
        match entity {
            EntityType::LwPolyline(p) => {
                let index = if start {0} else {p.vertices.len().checked_sub(1)?};
                p.vertices[index].location = Vector2::new(local[0],local[1]);
                if let Some(bulge) = bulge {
                    let segment = if start { 0 } else { p.vertices.len().checked_sub(2)? };
                    p.vertices[segment].bulge = bulge;
                }
            }
            EntityType::Polyline2D(p) => {
                let index = if start {0} else {p.vertices.len().checked_sub(1)?};
                p.vertices[index].location.x = local[0]; p.vertices[index].location.y = local[1];
                if let Some(bulge) = bulge {
                    let segment = if start { 0 } else { p.vertices.len().checked_sub(2)? };
                    p.vertices[segment].bulge = bulge;
                }
            }
            _ => return None,
        }
        Some(())
    }
    let mut result = source.clone(); let mut consumed = Vec::new();
    loop {
        let mut progress = false;
        for (handle,candidate) in candidates {
            if consumed.contains(handle) {continue;}
            let mut joined = super::join::join_to_source(&result,&[(*handle,*candidate)]).map(|(entity,_)|entity);
            if joined.is_none() && fuzz > 0.0 && fuzz.is_finite() && (kind == JoinType::Extend || connector_distance.is_some()) {
                let a_ends = [false,true].into_iter().filter_map(|start| endpoint(&result,start)).collect::<Vec<_>>();
                let b_ends = [true,false].into_iter().filter_map(|start| endpoint(candidate,start)).collect::<Vec<_>>();
                if let Some((a_index,b_index,joint)) = closest_join(&a_ends,&b_ends,fuzz,connector_distance.unwrap_or(0.0),kind) {
                    let a_start = a_ends[a_index].start; let a_points = a_ends[a_index].points;
                    let b_start = b_ends[b_index].start; let b_points = b_ends[b_index].points;
                    let mut a = result.clone(); let mut b = (*candidate).clone();
                    let joined_pair = if let Some(point) = joint {
                        if move_endpoint(&mut a,a_start,point).is_none() || move_endpoint(&mut b,b_start,point).is_none() {continue;}
                        super::join::join_to_source(&a,&[(*handle,&b)])
                    } else {
                        let mut line = codec::entities::Line::new();
                        line.start = Vector3::new(a_points[1][0],a_points[1][1],a_points[1][2]);
                        line.end = Vector3::new(b_points[1][0],b_points[1][1],b_points[1][2]);
                        match &a {
                            EntityType::LwPolyline(p) => {line.normal=p.normal.clone();line.thickness=p.thickness;},
                            EntityType::Polyline2D(p) => {line.normal=p.normal.clone();line.thickness=p.thickness;},
                            _ => continue,
                        }
                        let connector = EntityType::Line(line);
                        super::join::join_to_source(&a,&[(Handle::NULL,&connector),(*handle,&b)])
                            .filter(|(_,used)|used.contains(handle))
                    };
                    if let Some((entity,_)) = joined_pair { joined = Some(entity); }
                }
            }
            if let Some(mut entity) = joined {
                *entity.common_mut() = source.common().clone();
                result = entity; consumed.push(*handle); progress = true;
            }
        }
        if !progress {break;}
    }
    (!consumed.is_empty()).then_some((result,consumed))
}


/// Compute the connector search distance once from the complete selected set.
/// Unsupported or noncoplanar paths disable nonzero Add/Both joining.
pub fn selection_connector_distance(entities: &[(Handle, EntityType)], fuzz: f64) -> Option<f64> {
    let mut curves = Vec::new();
    for (_,entity) in entities {
        let (vertices,normal,z) = match entity {
            EntityType::LwPolyline(p) if !p.is_closed && p.vertices.len() >= 2 =>
                (p.vertices.iter().map(|v|[v.location.x,v.location.y]).collect::<Vec<_>>(),&p.normal,p.elevation),
            EntityType::Polyline2D(p) if !p.is_closed() && p.vertices.len() >= 2 =>
                (p.vertices.iter().map(|v|[v.location.x,v.location.y]).collect::<Vec<_>>(),&p.normal,p.elevation),
            _ => return None,
        };
        if !z.is_finite() { return None; }
        let plane = crate::entities::curve::ocs_plane(*normal, z);
        let normal = kernel::space::Vec3::from(plane.normal()?);
        let points = vertices.into_iter().map(|point| plane.point_at(point)).collect::<Vec<_>>();
        curves.push((normal, points));
    }
    let (normal, _) = curves.first()?;
    if curves.iter().any(|(candidate, _)| normal.cross(*candidate).length() > 1e-9) {
        return None;
    }
    let world = curves.iter().flat_map(|(_, points)| points.iter().copied()).collect::<Vec<_>>();
    let tolerance = kernel::space::coplanarity_tolerance(&world);
    let shared = crate::entities::curve::ocs_plane(Vector3::new(normal.x, normal.y, normal.z),
        kernel::space::Vec3::from(world[0]).dot(*normal));
    if world.iter().any(|point| !shared.contains(*point, tolerance)) { return None; }
    let points = world.into_iter().map(|point| shared.project(point)).collect::<Option<Vec<_>>>()?;
    kernel::space::endpoint_join::planar_connector_distance(&points, fuzz)
}

#[cfg(test)]
mod spline_tests {
    use super::*;
    use codec::entities::polyline::{SmoothSurfaceType, VertexFlags};
    use codec::entities::{LwVertex, Polyline2D};
    use codec::types::Vector2;

    const FRAME_OPEN: [[f64; 2]; 5] = [[0.0, 0.0], [100.0, 0.0], [120.0, 80.0], [40.0, 120.0], [-30.0, 60.0]];
    const FRAME_THREE: [[f64; 2]; 3] = [[0.0, 0.0], [100.0, 0.0], [40.0, 90.0]];

    // AutoCAD 2027 reference: PEDIT Spline on these frames, the generated
    // vertices (flag 8) in the order the saved DXF lists them. Open and closed
    // five-vertex frames at SPLINETYPE 6 / SPLINESEGS 8, the open three-vertex
    // frame (the cubic through P0, P1, P1, P2), and SPLINETYPE 5 / SPLINESEGS 4.
    const AUTOCAD_OPEN5_CUBIC: [[f64; 2]; 17] = [
    [0.0, 0.0],
    [33.408203125, 1.77734375],
    [59.140625, 6.71875],
    [77.958984375, 14.23828125],
    [90.625, 23.75],
    [97.900390625, 34.66796875],
    [100.546875, 46.40625],
    [99.326171875, 58.37890625],
    [95.0, 70.0],
    [88.193359375, 80.64453125],
    [78.984375, 89.53125],
    [67.314453125, 95.83984375],
    [53.125, 98.75],
    [36.357421875, 97.44140625],
    [16.953125, 91.09375],
    [-5.146484375, 78.88671875],
    [-30.0, 60.0],
    ];
    const AUTOCAD_CLOSED5_CUBIC: [[f64; 2]; 40] = [
    [86.66666666666667, 13.33333333333333],
    [93.53515625, 18.91927083333333],
    [99.11458333333333, 25.52083333333333],
    [103.3658854166666, 32.90364583333334],
    [106.25, 40.83333333333333],
    [107.7278645833333, 49.07552083333333],
    [107.7604166666666, 57.39583333333333],
    [106.30859375, 65.55989583333333],
    [103.3333333333333, 73.33333333333333],
    [98.837890625, 80.50130208333333],
    [92.99479166666667, 86.92708333333333],
    [86.01888020833333, 92.49348958333333],
    [78.125, 97.08333333333333],
    [69.52799479166667, 100.5794270833333],
    [60.44270833333333, 102.8645833333333],
    [51.083984375, 103.8216145833333],
    [41.66666666666666, 103.3333333333333],
    [32.39908854166666, 101.3346354166666],
    [23.46354166666667, 97.96875],
    [15.03580729166666, 93.43098958333333],
    [7.291666666666666, 87.91666666666667],
    [0.4069010416666667, 81.62109375],
    [-5.442708333333333, 74.73958333333333],
    [-10.08138020833333, 67.46744791666667],
    [-13.33333333333333, 60.0],
    [-15.06184895833333, 52.51953125],
    [-15.28645833333333, 45.15625],
    [-14.06575520833333, 38.02734375],
    [-11.45833333333333, 31.25],
    [-7.522786458333333, 24.94140625],
    [-2.317708333333333, 19.21875],
    [4.098307291666666, 14.19921875],
    [11.66666666666666, 10.0],
    [20.28971354166667, 6.725260416666666],
    [29.71354166666667, 4.427083333333333],
    [39.64518229166666, 3.14453125],
    [49.79166666666666, 2.916666666666666],
    [59.86002604166666, 3.782552083333333],
    [69.55729166666667, 5.78125],
    [78.59049479166667, 8.951822916666666],
    ];
    const AUTOCAD_OPEN3_CUBIC: [[f64; 2]; 9] = [
    [0.0, 0.0],
    [32.890625, 0.17578125],
    [56.875, 1.40625],
    [72.421875, 4.74609375],
    [80.0, 11.25],
    [80.078125, 21.97265625],
    [73.125, 37.96875],
    [59.609375, 60.29296875],
    [40.0, 90.0],
    ];
    const AUTOCAD_OPEN5_QUADRATIC: [[f64; 2]; 13] = [
    [0.0, 0.0],
    [44.375, 2.5],
    [77.5, 10.0],
    [99.375, 22.5],
    [110.0, 40.0],
    [111.875, 58.75],
    [107.5, 75.0],
    [96.875, 88.75],
    [80.0, 100.0],
    [58.125, 105.0],
    [32.5, 100.0],
    [3.125, 85.0],
    [-30.0, 60.0],
    ];
    const AUTOCAD_CLOSED5_QUADRATIC: [[f64; 2]; 20] = [
    [50.0, 0.0],
    [72.5, 2.5],
    [90.0, 10.0],
    [102.5, 22.5],
    [110.0, 40.0],
    [111.875, 58.75],
    [107.5, 75.0],
    [96.875, 88.75],
    [80.0, 100.0],
    [60.3125, 106.875],
    [41.25, 107.5],
    [22.8125, 101.875],
    [5.0, 90.0],
    [-9.375, 75.0],
    [-17.5, 60.0],
    [-19.375, 45.0],
    [-15.0, 30.0],
    [-5.3125, 16.875],
    [8.75, 7.5],
    [27.1875, 1.875],
    ];

    fn lightweight(points: &[[f64; 2]], closed: bool) -> EntityType {
        let mut polyline = codec::LwPolyline::new();
        polyline.is_closed = closed;
        polyline.vertices = points.iter().map(|p| LwVertex::new(Vector2::new(p[0], p[1]))).collect();
        EntityType::LwPolyline(polyline)
    }

    fn heavy(entity: &EntityType) -> &Polyline2D {
        let EntityType::Polyline2D(polyline) = entity else {
            panic!("PEDIT Spline keeps a heavy POLYLINE");
        };
        polyline
    }

    fn points_with_flag(polyline: &Polyline2D, flag: u8) -> Vec<[f64; 2]> {
        polyline
            .vertices
            .iter()
            .filter(|v| v.flags.bits() == flag)
            .map(|v| [v.location.x, v.location.y])
            .collect()
    }

    fn assert_points(actual: &[[f64; 2]], expected: &[[f64; 2]]) {
        assert_eq!(actual.len(), expected.len(), "generated vertex count");
        for (index, (got, want)) in actual.iter().zip(expected).enumerate() {
            assert!(
                (got[0] - want[0]).abs() <= 1e-9 && (got[1] - want[1]).abs() <= 1e-9,
                "generated vertex {index}: {got:?} is not AutoCAD's {want:?}"
            );
        }
    }

    /// AutoCAD's order: the first frame vertex (flag 16), the generated
    /// vertices (flag 8), then the rest of the frame (flag 16).
    fn assert_autocad_order(polyline: &Polyline2D, frame: &[[f64; 2]], generated: usize) {
        let control = VertexFlags::SPLINE_CONTROL.bits();
        let spline = VertexFlags::SPLINE_VERTEX.bits();
        let flags: Vec<u8> = polyline.vertices.iter().map(|v| v.flags.bits()).collect();
        assert_eq!(flags.len(), frame.len() + generated);
        assert_eq!(flags[0], control);
        assert!(flags[1..=generated].iter().all(|flag| *flag == spline));
        assert!(flags[generated + 1..].iter().all(|flag| *flag == control));
        assert_points(&points_with_flag(polyline, control), frame);
    }

    /// PEDIT Spline on an open five-vertex polyline gives AutoCAD's 17
    /// generated vertices in AutoCAD's order: a heavy POLYLINE with the
    /// spline-fit flag and the cubic type, the frame kept with flag 16.
    #[test]
    fn open_frame_generates_the_autocad_vertices_in_autocad_order() {
        let mut entity = lightweight(&FRAME_OPEN, false);
        assert!(apply_pedit(&mut entity, &PeditOp::Spline { spline_type: 6, segments: 8 }));
        let polyline = heavy(&entity);
        assert!(polyline.flags.is_spline_fit() && !polyline.flags.is_closed());
        assert_eq!(polyline.smooth_surface, SmoothSurfaceType::CubicBSpline);
        assert_autocad_order(polyline, &FRAME_OPEN, AUTOCAD_OPEN5_CUBIC.len());
        assert_points(&points_with_flag(polyline, VertexFlags::SPLINE_VERTEX.bits()), &AUTOCAD_OPEN5_CUBIC);
    }

    /// A closed frame is a periodic cubic: 40 generated vertices with no
    /// repeated start, and the polyline stays closed.
    #[test]
    fn closed_frame_generates_the_periodic_autocad_vertices() {
        let mut entity = lightweight(&FRAME_OPEN, true);
        assert!(apply_pedit(&mut entity, &PeditOp::Spline { spline_type: 6, segments: 8 }));
        let polyline = heavy(&entity);
        assert!(polyline.flags.is_spline_fit() && polyline.flags.is_closed());
        assert_autocad_order(polyline, &FRAME_OPEN, AUTOCAD_CLOSED5_CUBIC.len());
        assert_points(&points_with_flag(polyline, VertexFlags::SPLINE_VERTEX.bits()), &AUTOCAD_CLOSED5_CUBIC);
    }

    /// An open cubic over three vertices is the Bezier through P0, P1, P1, P2.
    #[test]
    fn three_vertex_open_frame_matches_autocad() {
        let mut entity = lightweight(&FRAME_THREE, false);
        assert!(apply_pedit(&mut entity, &PeditOp::Spline { spline_type: 6, segments: 8 }));
        let polyline = heavy(&entity);
        assert_autocad_order(polyline, &FRAME_THREE, AUTOCAD_OPEN3_CUBIC.len());
        assert_points(&points_with_flag(polyline, VertexFlags::SPLINE_VERTEX.bits()), &AUTOCAD_OPEN3_CUBIC);
    }

    /// SPLINETYPE 5 is the quadratic B-spline, with SPLINESEGS per span.
    #[test]
    fn quadratic_frames_match_autocad_open_and_closed() {
        let mut open = lightweight(&FRAME_OPEN, false);
        assert!(apply_pedit(&mut open, &PeditOp::Spline { spline_type: 5, segments: 4 }));
        let polyline = heavy(&open);
        assert_eq!(polyline.smooth_surface, SmoothSurfaceType::QuadraticBSpline);
        assert_autocad_order(polyline, &FRAME_OPEN, AUTOCAD_OPEN5_QUADRATIC.len());
        assert_points(&points_with_flag(polyline, VertexFlags::SPLINE_VERTEX.bits()), &AUTOCAD_OPEN5_QUADRATIC);

        let mut closed = lightweight(&FRAME_OPEN, true);
        assert!(apply_pedit(&mut closed, &PeditOp::Spline { spline_type: 5, segments: 4 }));
        assert_points(
            &points_with_flag(heavy(&closed), VertexFlags::SPLINE_VERTEX.bits()),
            &AUTOCAD_CLOSED5_QUADRATIC,
        );
    }

    /// The curve is drawn through the generated vertices only, so its length
    /// is the chain's: AutoCAD LIST reads 292.23095862 for the open frame.
    #[test]
    fn spline_fit_is_drawn_and_measured_through_the_generated_vertices() {
        let mut entity = lightweight(&FRAME_OPEN, false);
        assert!(apply_pedit(&mut entity, &PeditOp::Spline { spline_type: 6, segments: 8 }));
        let drawn = crate::entities::polyline::drawn_vertices2d(heavy(&entity))
            .expect("a spline-fit polyline draws through its generated vertices");
        assert_eq!(drawn.len(), AUTOCAD_OPEN5_CUBIC.len());
        assert!(drawn.iter().all(|v| v.flags.bits() == VertexFlags::SPLINE_VERTEX.bits()));
        let measured = crate::modules::draw::inquiry::area::AreaCommand::entity_measurement(&entity)
            .expect("an open spline-fit polyline has a length");
        let length = measured.perimeter.expect("an open polyline reports its length");
        assert!((length - 292.23095862).abs() <= 1e-7, "length {length}");
    }

    /// PEDIT Spline needs three frame vertices: two are refused with the
    /// reason, and the polyline stays as it was.
    #[test]
    fn two_vertex_frame_is_refused_and_changes_nothing() {
        let before = lightweight(&FRAME_OPEN[..2], false);
        let mut entity = before.clone();
        assert!(!apply_pedit(&mut entity, &PeditOp::Spline { spline_type: 6, segments: 8 }));
        assert_eq!(entity, before);
        assert!(spline_refusal(&entity).is_some());
    }

    /// An unknown SPLINETYPE or a SPLINESEGS below one generates nothing.
    #[test]
    fn unknown_spline_type_or_segment_count_generates_nothing() {
        assert!(crate::entities::polyline::spline_fit_points(&FRAME_OPEN, false, 7, 8).is_none());
        assert!(crate::entities::polyline::spline_fit_points(&FRAME_OPEN, false, 6, 0).is_none());
        let mut entity = lightweight(&FRAME_OPEN, false);
        let before = entity.clone();
        assert!(!apply_pedit(&mut entity, &PeditOp::Spline { spline_type: 7, segments: 8 }));
        assert_eq!(entity, before);
    }

    /// PEDIT Decurve after Spline restores the frame in its order as a
    /// lightweight polyline (AutoCAD), open or closed, with no bulges.
    #[test]
    fn decurve_restores_the_frame_in_order_as_a_lightweight_polyline() {
        for closed in [false, true] {
            let mut entity = lightweight(&FRAME_OPEN, closed);
            assert!(apply_pedit(&mut entity, &PeditOp::Spline { spline_type: 6, segments: 8 }));
            assert!(apply_pedit(&mut entity, &PeditOp::Decurve));
            let EntityType::LwPolyline(restored) = &entity else {
                panic!("PEDIT Decurve leaves a lightweight polyline");
            };
            assert_eq!(restored.is_closed, closed);
            let points: Vec<[f64; 2]> = restored.vertices.iter().map(|v| [v.location.x, v.location.y]).collect();
            assert_eq!(points, FRAME_OPEN.to_vec());
            assert!(restored.vertices.iter().all(|v| v.bulge == 0.0));
        }
    }

    /// The PEDIT option prompt offers each AutoCAD option, and Spline uses
    /// the drawing's SPLINETYPE and SPLINESEGS.
    #[test]
    fn pedit_options_offer_autocad_options_and_spline_uses_the_drawing_settings() {
        let mut cmd = PeditCommand::new(Default::default(), 0, 6, 6).with_spline_settings(5, 4);
        cmd.target = Some(Handle::new(7));
        cmd.mode = Mode::Options;
        let labels: Vec<String> = cmd.options().into_iter().map(|option| option.label).collect();
        assert!(!labels.iter().any(|label| label == "Open"), "an open polyline offers Close: {labels:?}");
        for wanted in ["Close", "Join", "Width", "Edit vertex", "Fit", "Spline", "Decurve", "Ltype gen", "Reverse", "Undo"] {
            assert!(labels.iter().any(|label| label == wanted), "missing {wanted} in {labels:?}");
        }
        let Some(CmdResult::PeditOp { handle, op }) = cmd.on_text_input("S") else {
            panic!("Spline is accepted at the option prompt");
        };
        assert_eq!(handle, Handle::new(7));
        assert!(matches!(op, PeditOp::Spline { spline_type: 5, segments: 4 }));
    }

    /// A drawing whose SPLINETYPE is not 5 or 6 is refused at the option
    /// prompt with the reason named, and the prompt stays up.
    #[test]
    fn spline_refuses_settings_autocad_does_not_accept_by_name() {
        let mut cmd = PeditCommand::new(Default::default(), 0, 6, 6).with_spline_settings(7, 8);
        cmd.target = Some(Handle::new(7));
        cmd.mode = Mode::Options;
        let Some(CmdResult::ReportError(message)) = cmd.on_text_input("S") else {
            panic!("an unusable SPLINETYPE is refused with a message");
        };
        assert!(message.contains("SPLINETYPE"), "{message}");
    }
}

#[cfg(test)]
mod fit_tests {
    use super::*;
    use codec::entities::polyline::PolylineFlags;
    use codec::entities::{LwVertex, Polyline2D};
    use codec::types::Vector2;

    const OPEN_FRAME: [[f64; 2]; 5] = [[0.0, 0.0], [100.0, 0.0], [120.0, 80.0], [40.0, 120.0], [-30.0, 60.0]];
    const CLOSED_FRAME: [[f64; 2]; 5] = [[3000.0, 0.0], [3100.0, 0.0], [3120.0, 80.0], [3040.0, 120.0], [2970.0, 60.0]];

    // AutoCAD 2027 PEDIT Fit results, as the saved DXFs list the fitted
    // POLYLINE's vertices: location, flag (1 = fit point, 0 = frame vertex) and
    // the bulge of the arc that starts there. The frame each was fitted from is
    // in the comment above it. Copied here as numbers; the tests read no file.
    // AUTOCAD_FIT_OPEN5: t3g-fit5 open frame [[0.0, 0.0], [100.0, 0.0], [120.0, 80.0], [40.0, 120.0], [-30.0, 60.0]]
    // AUTOCAD_FIT_CLOSED5: claude-fit-probe4 closed frame [[3000.0, 0.0], [3100.0, 0.0], [3120.0, 80.0], [3040.0, 120.0], [2970.0, 60.0]]
    // AUTOCAD_FIT_OPEN4: claude-fit-probe4 open frame [[2000.0, 0.0], [2100.0, 0.0], [2120.0, 80.0], [2040.0, 120.0]]
    // AUTOCAD_FIT_CLOSED_TRIANGLE: claude-fit-probe4 closed frame [[5000.0, 0.0], [5100.0, 0.0], [5120.0, 80.0]]
    // AUTOCAD_FIT_STRAIGHT_CORNERS: claude-fit-probe4 open frame [[0.0, 0.0], [100.0, 0.0], [200.0, 0.0], [300.0, 100.0], [400.0, 200.0]]
    // AUTOCAD_FIT_TWO_VERTICES: claude-fit-probe2 open frame [[3000.0, 0.0], [3100.0, 0.0]]
    const AUTOCAD_FIT_OPEN5: [([f64; 2], u8, f64); 9] = [
    ([0.0, 0.0], 0, 0.1865745337609424),
    ([50.34210528896807, -19.46260399318971], 1, 0.1889690276432081),
    ([100.0, 0.0], 0, 0.1457058917087949),
    ([123.5138107673289, 39.73398465836539], 1, 0.1675536261577442),
    ([120.0, 80.0], 0, 0.1737373814840028),
    ([90.51660279201754, 110.8279634208427], 1, 0.1429822931876999),
    ([40.0, 120.0], 0, 0.152208114878776),
    ([-4.035156026845072, 101.0424074195872], 1, 0.1501634379833824),
    ([-30.0, 60.0], 0, 0.0),
    ];

    const AUTOCAD_FIT_CLOSED5: [([f64; 2], u8, f64); 10] = [
    ([3000.0, 0.0], 0, 0.1703036214138332),
    ([3051.149183769755, -17.94216486806249], 1, 0.1778347016044422),
    ([3100.0, 0.0], 0, 0.1567242040593481),
    ([3123.65802748947, 38.08135361737914], 1, 0.1675536261577399),
    ([3120.0, 80.0], 0, 0.1737373814840022),
    ([3090.214989168579, 111.1433318868645], 1, 0.1455489872677699),
    ([3040.0, 120.0], 0, 0.1496364801701816),
    ([2988.846901199075, 97.67248435089847], 1, 0.2018232410181083),
    ([2970.0, 60.0], 0, 0.1330838064640414),
    ([2976.152110860208, 29.49953406141231], 1, 0.1085250158115504),
    ];

    const AUTOCAD_FIT_OPEN4: [([f64; 2], u8, f64); 7] = [
    ([2000.0, 0.0], 0, 0.1865745337609423),
    ([2050.342105288968, -19.4626039931897], 1, 0.1889690276432084),
    ([2100.0, 0.0], 0, 0.1457058917087942),
    ([2122.922944883378, 38.73553076246617], 1, 0.1591716510705988),
    ([2120.0, 80.0], 0, 0.1821599998888408),
    ([2087.836433480719, 114.7488880863242], 1, 0.1790334540318472),
    ([2040.0, 120.0], 0, 0.0),
    ];

    const AUTOCAD_FIT_CLOSED_TRIANGLE: [([f64; 2], u8, f64); 6] = [
    ([5000.0, 0.0], 0, 0.3305004056026833),
    ([5031.683723845752, -23.51109640561731], 1, 0.1672613249077675),
    ([5100.0, 0.0], 0, 0.1672613249077654),
    ([5131.64530296292, 48.67891747646172], 1, 0.3098537086438052),
    ([5120.0, 80.0], 0, 0.3098537086438242),
    ([5029.117184792716, 81.17625241798187], 1, 0.3305004056026873),
    ];

    const AUTOCAD_FIT_STRAIGHT_CORNERS: [([f64; 2], u8, f64); 5] = [
    ([0.0, 0.0], 0, 0.0),
    ([100.0, 0.0], 0, 0.0),
    ([200.0, 0.0], 0, 0.0),
    ([300.0, 100.0], 0, 0.0),
    ([400.0, 200.0], 0, 0.0),
    ];

    const AUTOCAD_FIT_TWO_VERTICES: [([f64; 2], u8, f64); 2] = [
    ([3000.0, 0.0], 0, 0.0),
    ([3100.0, 0.0], 0, 0.0),
    ];

    fn lightweight(points: &[[f64; 2]], closed: bool) -> EntityType {
        let mut polyline = codec::LwPolyline::new();
        polyline.is_closed = closed;
        polyline.vertices = points.iter().map(|p| LwVertex::new(Vector2::new(p[0], p[1]))).collect();
        EntityType::LwPolyline(polyline)
    }

    fn fitted(entity: &EntityType) -> &Polyline2D {
        let EntityType::Polyline2D(polyline) = entity else {
            panic!("PEDIT Fit makes a curve-fit POLYLINE");
        };
        polyline
    }

    /// Every vertex, in DXF order, against AutoCAD's: location, flag and bulge
    /// all to 1e-9.
    fn assert_autocad_vertices(polyline: &Polyline2D, expected: &[([f64; 2], u8, f64)]) {
        assert_eq!(polyline.vertices.len(), expected.len(), "vertex count");
        for (index, (vertex, (point, flag, bulge))) in polyline.vertices.iter().zip(expected).enumerate() {
            assert_eq!(vertex.flags.bits(), *flag, "vertex {index} flag");
            assert!(
                (vertex.location.x - point[0]).abs() <= 1e-9 && (vertex.location.y - point[1]).abs() <= 1e-9,
                "vertex {index} at {:?} is not AutoCAD's {point:?}",
                vertex.location
            );
            assert!(
                (vertex.bulge - bulge).abs() <= 1e-9,
                "vertex {index} bulge {} is not AutoCAD's {bulge}",
                vertex.bulge
            );
        }
    }

    /// PEDIT Fit on the open five-vertex frame: AutoCAD's nine vertices, the
    /// curve-fit flag, every bulge.
    #[test]
    fn open_frame_fit_matches_autocad_vertices_and_bulges() {
        let mut entity = lightweight(&OPEN_FRAME, false);
        assert!(apply_pedit(&mut entity, &PeditOp::Fit));
        let polyline = fitted(&entity);
        assert_eq!(polyline.flags.bits(), PolylineFlags::CURVE_FIT.bits());
        assert_autocad_vertices(polyline, &AUTOCAD_FIT_OPEN5);
    }

    /// A closed frame keeps its closure and fits every segment, the one that
    /// closes it included: AutoCAD's ten vertices.
    #[test]
    fn closed_frame_fit_matches_autocad_vertices_and_bulges() {
        let mut entity = lightweight(&CLOSED_FRAME, true);
        assert!(apply_pedit(&mut entity, &PeditOp::Fit));
        let polyline = fitted(&entity);
        assert_eq!(polyline.flags.bits(), PolylineFlags::CURVE_FIT.bits() | PolylineFlags::CLOSED.bits());
        assert_autocad_vertices(polyline, &AUTOCAD_FIT_CLOSED5);
    }

    /// A four-vertex open frame: AutoCAD's seven vertices.
    #[test]
    fn four_point_frame_fit_matches_autocad_vertices_and_bulges() {
        let mut entity = lightweight(&[[2000.0, 0.0], [2100.0, 0.0], [2120.0, 80.0], [2040.0, 120.0]], false);
        assert!(apply_pedit(&mut entity, &PeditOp::Fit));
        assert_autocad_vertices(fitted(&entity), &AUTOCAD_FIT_OPEN4);
    }

    /// The closed triangle (every vertex has a tangent, the closing segment too).
    #[test]
    fn closed_triangle_fit_matches_autocad_vertices_and_bulges() {
        let mut entity = lightweight(&[[5000.0, 0.0], [5100.0, 0.0], [5120.0, 80.0]], true);
        assert!(apply_pedit(&mut entity, &PeditOp::Fit));
        assert_autocad_vertices(fitted(&entity), &AUTOCAD_FIT_CLOSED_TRIANGLE);
    }

    /// A collinear run turning into a corner: the first segments are straight,
    /// the corner is arrived at and left along the chords, so AutoCAD writes no
    /// fit point at all.
    #[test]
    fn collinear_then_corner_frame_has_no_fit_points() {
        let mut entity = lightweight(&[[0.0, 0.0], [100.0, 0.0], [200.0, 0.0], [300.0, 100.0], [400.0, 200.0]], false);
        assert!(apply_pedit(&mut entity, &PeditOp::Fit));
        assert_autocad_vertices(fitted(&entity), &AUTOCAD_FIT_STRAIGHT_CORNERS);
    }

    /// A two-vertex frame has no segment to fit: its vertices stay, it becomes
    /// a curve-fit POLYLINE without fit points.
    #[test]
    fn two_vertex_frame_stays_as_it_is_with_the_curve_fit_flag() {
        let mut entity = lightweight(&[[3000.0, 0.0], [3100.0, 0.0]], false);
        assert!(apply_pedit(&mut entity, &PeditOp::Fit));
        assert_autocad_vertices(fitted(&entity), &AUTOCAD_FIT_TWO_VERTICES);
    }

    /// PEDIT Decurve after Fit restores the frame, in order, as a lightweight
    /// polyline with no bulges, open or closed.
    #[test]
    fn decurve_after_fit_restores_the_frame_open_and_closed() {
        for (frame, closed) in [(OPEN_FRAME.to_vec(), false), (CLOSED_FRAME.to_vec(), true)] {
            let mut entity = lightweight(&frame, closed);
            assert!(apply_pedit(&mut entity, &PeditOp::Fit));
            assert!(apply_pedit(&mut entity, &PeditOp::Decurve));
            let EntityType::LwPolyline(restored) = &entity else {
                panic!("PEDIT Decurve leaves a lightweight polyline");
            };
            assert_eq!(restored.is_closed, closed);
            let points: Vec<[f64; 2]> = restored.vertices.iter().map(|v| [v.location.x, v.location.y]).collect();
            assert_eq!(points, frame);
            assert!(restored.vertices.iter().all(|v| v.bulge == 0.0));
        }
    }

    const AUTOCAD_FIT_S_PROBE3_FIRST: [([f64; 2], u8, f64); 7] = [
        ([0.0, 0.0], 0, 0.1865745337609425),
        ([57.64209401825588, -22.28482982139741], 1, 0.2470046914140867),
        ([100.0, 0.0], 0, 0.1861112934141585),
        ([109.8344357078085, 41.22946680006032], 1, -0.1976574532602914),
        ([120.0, 80.0], 0, -0.0346858984341204),
        ([129.197866389459, 90.57091414676665], 1, -0.033894899768855),
        ([140.0, 100.0], 0, 0.0),
    ];

    const AUTOCAD_FIT_S_PROBE3_SECOND: [([f64; 2], u8, f64); 7] = [
        ([1000.0, 0.0], 0, 0.1865745337609432),
        ([1050.429490291235, -19.4963876358145], 1, 0.1895848976702153),
        ([1100.0, 0.0], 0, 0.338974039275177),
        ([1107.555705929561, 44.62791928416836], 1, -0.437136445509657),
        ([1120.0, 80.0], 0, -0.1024305898123011),
        ([1139.750969096616, 84.0891098738683], 1, -0.099961578660838),
        ([1160.0, 80.0], 0, 0.0),
    ];

    const AUTOCAD_FIT_S_PROBE3_FOURTH: [([f64; 2], u8, f64); 7] = [
        ([3000.0, 0.0], 0, 0.1865745337609408),
        ([3052.098627203209, -20.14168744085248], 1, 0.2016889500088332),
        ([3100.0, 0.0], 0, 0.3001263920607659),
        ([3108.474653978106, 43.69429559112737], 1, -0.3644400843146833),
        ([3120.0, 80.0], 0, -0.350882318702663),
        ([3191.122797925282, 72.11045011288343], 1, -0.344150731408916),
        ([3200.0, 0.0], 0, 0.0),
    ];

    const AUTOCAD_FIT_S_PROBE3_SEVENTH: [([f64; 2], u8, f64); 7] = [
        ([6000.0, 0.0], 0, 0.18657453376094),
        ([6061.571118242344, -23.80381759741795], 1, 0.2846227467834263),
        ([6100.0, 0.0], 0, 0.0947748439364563),
        ([6109.492540136212, 33.94878733859372], 1, -0.0704480019787588),
        ([6120.0, 80.0], 0, -0.0438849368947642),
        ([6145.442034914641, 132.3071646756943], 1, -0.0433385192726552),
        ([6180.0, 180.0], 0, 0.0),
    ];

    const AUTOCAD_FIT_S_PROBE3_EIGHTH: [([f64; 2], u8, f64); 7] = [
        ([7000.0, 0.0], 0, 0.1865745337609459),
        ([7050.429490291235, -19.49638763581424], 1, 0.1895848976702168),
        ([7100.0, 0.0], 0, 0.2964386189004321),
        ([7110.0, 40.0], 1, -0.2964386189004321),
        ([7120.0, 80.0], 0, -0.1895848976702147),
        ([7169.570509708766, 99.49638763581447], 1, -0.1865745337609439),
        ([7220.0, 80.0], 0, 0.0),
    ];

    const AUTOCAD_FIT_S_PROBE1_SECOND: [([f64; 2], u8, f64); 11] = [
        ([1000.0, 0.0], 0, 0.1865745337609416),
        ([1050.342105288968, -19.46260399318973], 1, 0.1889690276432089),
        ([1100.0, 0.0], 0, 0.1457058917087929),
        ([1123.513810767329, 39.73398465836522], 1, 0.1675536261577429),
        ([1120.0, 80.0], 0, 0.1737373814839994),
        ([1089.923184170819, 111.4484444128572], 1, 0.1480679724647629),
        ([1040.0, 120.0], 0, 0.3071981237003538),
        ([1004.755880035131, 89.06063956870565], 1, -0.3204111474187811),
        ([970.0, 60.0], 0, -0.1499551614793839),
        ([929.9375115759364, 69.01993092442291], 1, -0.1426380166953542),
        ([900.0, 100.0], 0, 0.0),
    ];

    /// AUTOCAD_FIT_S_PROBE3_FIRST (claude-fit-probe3.dxf polyline 0): the frame's S-curve segments fit to AutoCAD's vertices.
    #[test]
    fn s_segment_fit_matches_autocad_s_probe3_first() {
        let mut entity = lightweight(&[[0.0, 0.0], [100.0, 0.0], [120.0, 80.0], [140.0, 100.0]], false);
        assert!(apply_pedit(&mut entity, &PeditOp::Fit));
        assert_autocad_vertices(fitted(&entity), &AUTOCAD_FIT_S_PROBE3_FIRST);
    }

    /// AUTOCAD_FIT_S_PROBE3_SECOND (claude-fit-probe3.dxf polyline 1): the frame's S-curve segments fit to AutoCAD's vertices.
    #[test]
    fn s_segment_fit_matches_autocad_s_probe3_second() {
        let mut entity = lightweight(&[[1000.0, 0.0], [1100.0, 0.0], [1120.0, 80.0], [1160.0, 80.0]], false);
        assert!(apply_pedit(&mut entity, &PeditOp::Fit));
        assert_autocad_vertices(fitted(&entity), &AUTOCAD_FIT_S_PROBE3_SECOND);
    }

    /// AUTOCAD_FIT_S_PROBE3_FOURTH (claude-fit-probe3.dxf polyline 3): the frame's S-curve segments fit to AutoCAD's vertices.
    #[test]
    fn s_segment_fit_matches_autocad_s_probe3_fourth() {
        let mut entity = lightweight(&[[3000.0, 0.0], [3100.0, 0.0], [3120.0, 80.0], [3200.0, 0.0]], false);
        assert!(apply_pedit(&mut entity, &PeditOp::Fit));
        assert_autocad_vertices(fitted(&entity), &AUTOCAD_FIT_S_PROBE3_FOURTH);
    }

    /// AUTOCAD_FIT_S_PROBE3_SEVENTH (claude-fit-probe3.dxf polyline 6): the frame's S-curve segments fit to AutoCAD's vertices.
    #[test]
    fn s_segment_fit_matches_autocad_s_probe3_seventh() {
        let mut entity = lightweight(&[[6000.0, 0.0], [6100.0, 0.0], [6120.0, 80.0], [6180.0, 180.0]], false);
        assert!(apply_pedit(&mut entity, &PeditOp::Fit));
        assert_autocad_vertices(fitted(&entity), &AUTOCAD_FIT_S_PROBE3_SEVENTH);
    }

    /// AUTOCAD_FIT_S_PROBE3_EIGHTH (claude-fit-probe3.dxf polyline 7): the frame's S-curve segments fit to AutoCAD's vertices.
    #[test]
    fn s_segment_fit_matches_autocad_s_probe3_eighth() {
        let mut entity = lightweight(&[[7000.0, 0.0], [7100.0, 0.0], [7120.0, 80.0], [7220.0, 80.0]], false);
        assert!(apply_pedit(&mut entity, &PeditOp::Fit));
        assert_autocad_vertices(fitted(&entity), &AUTOCAD_FIT_S_PROBE3_EIGHTH);
    }

    /// AUTOCAD_FIT_S_PROBE1_SECOND (claude-fit-probe.dxf polyline 1): the frame's S-curve segments fit to AutoCAD's vertices.
    #[test]
    fn s_segment_fit_matches_autocad_s_probe1_second() {
        let mut entity = lightweight(&[[1000.0, 0.0], [1100.0, 0.0], [1120.0, 80.0], [1040.0, 120.0], [970.0, 60.0], [900.0, 100.0]], false);
        assert!(apply_pedit(&mut entity, &PeditOp::Fit));
        assert_autocad_vertices(fitted(&entity), &AUTOCAD_FIT_S_PROBE1_SECOND);
    }

    const AUTOCAD_FIT_TANGENT_ALONG_CHORD_OPEN: [([f64; 2], u8, f64); 8] = [
        ([0.0, 0.0], 2, 0.0),
        ([100.0, 0.0], 0, 0.1457058917087949),
        ([123.5138107673289, 39.73398465836539], 1, 0.1675536261577442),
        ([120.0, 80.0], 0, 0.1737373814840028),
        ([90.51660279201754, 110.8279634208427], 1, 0.1429822931876999),
        ([40.0, 120.0], 0, 0.152208114878776),
        ([-4.035156026845072, 101.0424074195872], 1, 0.1501634379833824),
        ([-30.0, 60.0], 0, 0.0),
    ];

    const AUTOCAD_FIT_TANGENT_S_OPEN: [([f64; 2], u8, f64); 9] = [
        ([0.0, 0.0], 2, -0.2698303024484306),
        ([55.23580001783201, -3.509960927012855], 1, 0.347458030277811),
        ([100.0, 0.0], 0, 0.1457058917087949),
        ([123.5138107673289, 39.73398465836539], 1, 0.1675536261577442),
        ([120.0, 80.0], 0, 0.1737373814840028),
        ([90.51660279201754, 110.8279634208427], 1, 0.1429822931876999),
        ([40.0, 120.0], 0, 0.152208114878776),
        ([-4.035156026845072, 101.0424074195872], 1, 0.1501634379833824),
        ([-30.0, 60.0], 0, 0.0),
    ];

    const AUTOCAD_FIT_TANGENT_ALONG_CLOSING_CLOSED: [([f64; 2], u8, f64); 9] = [
        ([0.0, 0.0], 2, 0.2840790438404123),
        ([37.27573629630395, -23.03767198679397], 1, 0.177834701604443),
        ([100.0, 0.0], 0, 0.1567242040593563),
        ([123.6580274894695, 38.08135361737982], 1, 0.1675536261577444),
        ([120.0, 80.0], 0, 0.1737373814840035),
        ([90.21498916857884, 111.1433318868645], 1, 0.1455489872677701),
        ([40.0, 120.0], 0, 0.149636480170182),
        ([-11.15309880092481, 97.67248435089847], 1, 0.2018232410181095),
        ([-30.0, 60.0], 0, 0.0),
    ];

    /// PEDIT Tangent 0 at the first vertex, along its chord (the next end tangent computed): AutoCAD leaves the first segment straight, no fit point. (t3g-onezero.dxf)
    #[test]
    fn user_tangent_along_the_first_chord_leaves_that_segment_straight_as_autocad() {
        let frame = [[0.0, 0.0], [100.0, 0.0], [120.0, 80.0], [40.0, 120.0], [-30.0, 60.0]];
        let mut entity = lightweight(&frame, false);
        assert!(apply_pedit(&mut entity, &PeditOp::FitWithTangents(vec![(0, 0.0)])));
        assert_autocad_vertices(fitted(&entity), &AUTOCAD_FIT_TANGENT_ALONG_CHORD_OPEN);
    }

    /// PEDIT Tangent 26.565 degrees (atan 0.5) at the first vertex: an S segment with a user tangent. (t3g-onezero3.dxf)
    #[test]
    fn user_tangent_at_the_first_vertex_fits_as_autocad() {
        let frame = [[0.0, 0.0], [100.0, 0.0], [120.0, 80.0], [40.0, 120.0], [-30.0, 60.0]];
        let mut entity = lightweight(&frame, false);
        assert!(apply_pedit(&mut entity, &PeditOp::FitWithTangents(vec![(0, 0.4636476090008061)])));
        assert_autocad_vertices(fitted(&entity), &AUTOCAD_FIT_TANGENT_S_OPEN);
    }

    /// Closed frame, PEDIT Tangent along the closing chord at the first vertex: AutoCAD leaves the closing segment straight. (t3g-onezero5.dxf)
    #[test]
    fn user_tangent_along_the_closing_chord_leaves_the_closing_segment_straight_as_autocad() {
        let frame = [[0.0, 0.0], [100.0, 0.0], [120.0, 80.0], [40.0, 120.0], [-30.0, 60.0]];
        let mut entity = lightweight(&frame, true);
        assert!(apply_pedit(&mut entity, &PeditOp::FitWithTangents(vec![(0, -1.1071487177940904)])));
        assert_autocad_vertices(fitted(&entity), &AUTOCAD_FIT_TANGENT_ALONG_CLOSING_CLOSED);
    }

    /// PEDIT Fit of a polyline whose width grows from 1 to 3 keeps each frame
    /// vertex's width on the fitted curve, and every fitted vertex is no wider
    /// than the widths it lies between.
    #[test]
    fn fit_keeps_varying_widths_on_the_frame_and_tapers_the_fitted_vertices() {
        let mut entity = lightweight(&OPEN_FRAME, false);
        let EntityType::LwPolyline(polyline) = &mut entity else { unreachable!() };
        let widths = [1.0, 1.5, 2.5, 3.0, 3.0];
        assert_eq!(polyline.vertices.len(), widths.len(), "one width per frame vertex");
        for (vertex, width) in polyline.vertices.iter_mut().zip(widths) {
            vertex.start_width = width;
            vertex.end_width = width;
        }
        assert!(fit_refusal(&entity, &PeditOp::Fit).is_none(), "varying widths fit");
        let fitted = fit_entity(&entity, &[]).expect("the polyline fits");
        let EntityType::Polyline2D(fitted) = &fitted else {
            panic!("the fit is a heavy polyline");
        };
        let frame: Vec<f64> = frame_vertices(fitted).iter().map(|v| v.start_width).collect();
        assert_eq!(frame, widths.to_vec(), "frame vertices keep their widths");
        let fitted_flag = codec::entities::polyline::VertexFlags::EXTRA_VERTEX.bits();
        for vertex in fitted.vertices.iter().filter(|v| v.flags.bits() & fitted_flag != 0) {
            assert!(
                vertex.start_width >= 1.0 - 1e-12 && vertex.end_width <= 3.0 + 1e-12,
                "a fitted vertex tapers within the widths, got {} to {}",
                vertex.start_width,
                vertex.end_width
            );
        }
    }
}

#[cfg(test)]
mod typed_entry_tests {
    use super::*;

    /// At the join type prompt only Extend, Add and Both are options; other
    /// text is refused with them named and the prompt stays up.
    #[test]
    fn unknown_join_type_names_the_options() {
        let mut cmd = PeditCommand::new(Default::default(), 0, 6, 6);
        cmd.mode = Mode::JoinType;
        let Some(CmdResult::ReportError(message)) = cmd.on_text_input("ZZ") else {
            panic!("an unknown join type is refused with a message");
        };
        assert!(message.contains("Extend") && message.contains("Add") && message.contains("Both"), "{message}");
        assert!(matches!(cmd.mode, Mode::JoinType));
    }

    /// At the linetype prompt an answer other than ON or OFF is refused.
    #[test]
    fn an_unknown_linetype_answer_is_refused_and_asked_again() {
        let mut cmd = PeditCommand::new(Default::default(), 0, 6, 6);
        cmd.mode = Mode::AwaitLinetype;
        let Some(CmdResult::ReportError(message)) = cmd.on_text_input("ZZ") else {
            panic!("an unknown linetype answer is refused with a message");
        };
        assert!(message.contains("ON") && message.contains("OFF"), "{message}");
        assert!(matches!(cmd.mode, Mode::AwaitLinetype));
    }

    /// At the convert prompt an answer other than Yes or No is refused.
    #[test]
    fn an_unknown_convert_answer_is_refused_and_asked_again() {
        let mut cmd = PeditCommand::new(Default::default(), 0, 6, 6);
        cmd.mode = Mode::ConvertPrompt(codec::Handle::new(1));
        assert!(matches!(cmd.on_text_input("ZZ"), Some(CmdResult::ReportError(_))));
        assert!(matches!(cmd.mode, Mode::ConvertPrompt(_)));
    }

    /// At the merge-convert prompt an answer other than Yes or No is refused.
    #[test]
    fn an_unknown_merge_convert_answer_is_refused_and_asked_again() {
        let mut cmd = PeditCommand::new(Default::default(), 0, 6, 6);
        cmd.mode = Mode::MultipleConvert;
        assert!(matches!(cmd.on_text_input("ZZ"), Some(CmdResult::ReportError(_))));
        assert!(matches!(cmd.mode, Mode::MultipleConvert));
    }

    /// At the vertex option prompt unknown text is refused with the options
    /// named, and the prompt stays up.
    #[test]
    fn unknown_vertex_option_names_the_options() {
        let mut cmd = PeditCommand::new(Default::default(), 0, 6, 6);
        cmd.mode = Mode::PolyVertex(0);
        let Some(CmdResult::ReportError(message)) = cmd.on_text_input("ZZ") else {
            panic!("an unknown vertex option is refused with a message");
        };
        assert_eq!(message, "Invalid option keyword.");
        assert!(matches!(cmd.mode, Mode::PolyVertex(0)));
    }

    /// At the vertex range prompt unknown text is refused with the options
    /// named, and the prompt stays up.
    #[test]
    fn unknown_range_option_names_the_options() {
        let mut cmd = PeditCommand::new(Default::default(), 0, 6, 6);
        cmd.mode = Mode::PolyRange { start: 0, end: 0, split: false };
        let Some(CmdResult::ReportError(message)) = cmd.on_text_input("ZZ") else {
            panic!("an unknown range option is refused with a message");
        };
        assert_eq!(message, "Invalid option keyword.");
        assert!(matches!(cmd.mode, Mode::PolyRange { .. }));
    }
}

#[cfg(test)]
mod typed_point_tests {
    use super::*;

    /// While moving a vertex a coordinate is left to the app's point resolver.
    #[test]
    fn a_coordinate_while_moving_a_vertex_is_left_to_the_point_resolver() {
        let mut cmd = PeditCommand::new(Default::default(), 0, 6, 6);
        cmd.mode = Mode::PolyMove(0);
        assert!(cmd.on_text_input("0,0").is_none());
    }
}
