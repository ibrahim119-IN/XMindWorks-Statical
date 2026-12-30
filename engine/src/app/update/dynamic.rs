//! `dynamic` arms and helpers, split out of the original `update.rs` (#mechanical decomposition).

#![allow(unused_imports)]
use super::util::*;
use super::{format_size, VIEWCUBE_HIT_SIZE};
use crate::app::helpers::{
    parse_coord, polar_constrain_near, ucs_to_wcs, ucs_z_axis,
    CheckedPoint, CoordKind, PointFrame, PointSource,
};
use crate::app::{Message, OpenCADStudio};
use crate::modules::ModuleEvent;
use crate::scene::pick::grip::{find_hit_grip, find_hit_grip_paper, find_hit_grip_rte, GripEdit};
use crate::scene::model::object::GripApply;
use crate::scene::{
    self, hover_id, CubeRegion, Scene, VIEWCUBE_DRAW_PX, VIEWCUBE_PAD, VIEWCUBE_PX,
};
use crate::ui::PropertiesPanel;
use codec::types::Color as AcadColor;
use codec::{EntityType as AcadEntityType, Handle};
use iced::time::Instant;
use iced::{mouse, Point, Task};

fn eval_dynamic_angle(text: &str) -> Option<f64> {
    crate::app::expr_eval::typed_angle_value(text)
}

/// Whether a typed Width/Height buffer carries its own sign (`-5`, `+5`).
pub(crate) fn dyn_buffer_has_explicit_sign(buffer: Option<&str>) -> bool {
    buffer.is_some_and(|raw| raw.trim_start().starts_with(['+', '-']))
}

/// Signed rectangle Width/Height along its axis (#269). A typed sign is kept
/// as written and a negative value is always kept; an unsigned magnitude takes
/// the side the live pointer is on. Every rectangle path (the Dynamic Input
/// rectangle, grip corner stretch, typed grip submit) uses this one rule.
pub(crate) fn rectangle_extent_signed(value: f64, explicit_sign: bool, live: f64) -> f64 {
    if value < 0.0 || explicit_sign {
        value
    } else {
        value.abs().copysign(live)
    }
}

impl OpenCADStudio {
    pub(in crate::app) fn active_distance_ray(
        &self,
        i: usize,
    ) -> Option<(glam::DVec3, glam::DVec3)> {
        // OTRACK already exposes its acquired world-space ray.
        if let Some((base, dir)) = self.otrack_active {
            return Some((base, dir));
        }

        // Extension measures along the ray its guide is drawn on. The snap
        // carries the acquired endpoint that guide starts from, so read the ray
        // off that rather than searching the tracking set again — a second
        // search can disagree with the guide the user is looking at, and the
        // acquisition it needs may already have aged out of the set.
        let snap = self.tabs[i].snap_result?;
        if snap.snap_type != crate::snap::SnapType::Extension {
            return None;
        }
        let origin = snap.extension_origin?;
        // The snap sits beyond its endpoint by construction, so the outward
        // direction is simply the way from one to the other.
        let dir = snap.world - origin;
        Some((origin, dir.try_normalize()?))
    }
    /// Rebuild the active tab's dynamic-input field set to match what the
    /// command is currently asking for. Called on cursor move and after
    /// command-state changes. The field set only changes shape when the
    /// command's `dyn_field()` or the presence of a base point changes;
    /// existing typed buffers survive an unchanged shape.
    pub(in crate::app) fn sync_dyn_fields(&mut self) {
        use crate::app::document::{DynComponent, DynFieldEntry};
        let i = self.active_tab;

        if !self.dyn_input {
            self.tabs[i].dyn_coord_relative_explicit = false;
            self.tabs[i].dyn_fields.clear();
            self.tabs[i].dyn_active = 0;
            self.tabs[i].dyn_anchor = None;
            self.tabs[i].dyn_ref = None;
            return;
        }

        // A normal 2D grip stretch behaves like a point-placement step:
        // distance and angle are measured from the grip's original position.
        // Lengthen uses the same overlay machinery, but it only needs the
        // distance field: the entity itself determines the endpoint direction
        // (or arc sweep), so an angle entry would be misleading.
        //
        // Grip editing is not an `active_cmd`, so handle it before the normal
        // command-only path below.
        let rectangle_frame = self.tabs[i]
            .active_grip
            .as_ref()
            .and_then(|grip| grip.rectangle_frame);
        let grip_input = self.tabs[i]
            .active_grip
            .as_ref()
            .map(|grip| match grip.mode {
                crate::scene::pick::grip::GripEditMode::Stretch => {
                    (grip.origin_world, None)
                }
                crate::scene::pick::grip::GripEditMode::Lengthen => {
                    (grip.origin_world, Some(crate::command::DynRole::Distance))
                }
                crate::scene::pick::grip::GripEditMode::Radius => {
                    (grip.origin_world, Some(crate::command::DynRole::Radius))
                }
                crate::scene::pick::grip::GripEditMode::ArcLength => {
                    (grip.origin_world, Some(crate::command::DynRole::Distance))
                }
                crate::scene::pick::grip::GripEditMode::RectangleWidth => {
                    (grip.origin_world, Some(crate::command::DynRole::Width))
                }
                crate::scene::pick::grip::GripEditMode::RectangleHeight => {
                    (grip.origin_world, Some(crate::command::DynRole::Height))
                }
                crate::scene::pick::grip::GripEditMode::MoveParallel => {
                    (grip.origin_world, Some(crate::command::DynRole::Distance))
                }
                crate::scene::pick::grip::GripEditMode::RectangleResize => {
                    (grip.origin_world, None)
                }
                crate::scene::pick::grip::GripEditMode::DynamicDistance => {
                    (grip.origin_world, Some(crate::command::DynRole::Distance))
                }
                crate::scene::pick::grip::GripEditMode::DynamicPoint => {
                    (grip.origin_world, None)
                }
                crate::scene::pick::grip::GripEditMode::DynamicTurn => {
                    (grip.origin_world, Some(crate::command::DynRole::Angle))
                }
            });

        if let Some((origin, scalar_role)) = grip_input {
            let wanted_roles: Vec<crate::command::DynRole> = if rectangle_frame.is_some() {
                vec![crate::command::DynRole::Width, crate::command::DynRole::Height]
            } else {
                scalar_role.map_or_else(
                    || vec![crate::command::DynRole::Distance, crate::command::DynRole::Angle],
                    |role| vec![role],
                )
            };
            let current: Vec<crate::command::DynRole> = self.tabs[i]
                .dyn_fields
                .iter()
                .map(|field| field.role)
                .collect();

            if current != wanted_roles {
                self.tabs[i].dyn_fields = wanted_roles
                    .iter()
                    .copied()
                    .map(DynFieldEntry::from_role)
                    .collect();
                self.tabs[i].dyn_active = 0;
            }

            self.tabs[i].dyn_guide = if rectangle_frame.is_some() {
                crate::command::DynGuide::RectSides
            } else if scalar_role.is_some_and(|role| role != crate::command::DynRole::Angle) {
                crate::command::DynGuide::Radius
            } else {
                crate::command::DynGuide::Polar
            };
            self.tabs[i].dyn_anchor = rectangle_frame.map(|frame| frame.0).or(Some(origin));
            self.tabs[i].dyn_ref = None;
            return;
        }

        if self.tabs[i].active_cmd.is_none() {
            self.tabs[i].dyn_fields.clear();
            self.tabs[i].dyn_active = 0;
            self.tabs[i].dyn_anchor = None;
            self.tabs[i].dyn_ref = None;
            return;
        }
        // A command may describe its step explicitly via `dyn_spec()` — that
        // takes full control of the boxes, guide and anchor. Otherwise fall
        // back to the legacy `dyn_field()` shaping below.
        if let Some(spec) = self.tabs[i].active_cmd.as_ref().and_then(|c| c.dyn_spec()) {
            // An absolute point step (COLUMN's centres) still reads one distance along
            // an OTRACK/extension ray while it is aligned to one, as every point step
            // does; a coordinate filter keeps its own boxes.
            let filter = self.tabs[i]
                .active_cmd
                .as_ref()
                .and_then(|c| c.point_helper())
                .and_then(|helper| helper.needed_axes)
                .is_some();
            let along_ray = spec.anchor == crate::command::DynAnchor::Absolute
                && !filter
                && self.active_distance_ray(i).is_some();
            if !along_ray {
                self.apply_dyn_spec(i, spec);
                return;
            }
        }
        let field = self.tabs[i]
            .active_cmd
            .as_ref()
            .map(|c| c.dyn_field())
            .unwrap_or(crate::command::DynField::Point);
        // A text-input step reads a single scalar. The overlay shows one box
        // the user types into (or, when the command supplies a live value,
        // sets by moving the cursor); on commit the host routes it to
        // `on_text_input` instead of `on_point`. A distance prompt keeps the
        // `Distance` box (so a perpendicular-distance live value reads
        // naturally); everything else uses the typed-only `Scalar` box.
        let wants_text = self.tabs[i]
            .active_cmd
            .as_ref()
            .map(|c| c.input_kind().wants_text())
            .unwrap_or(false);
        // A point step that also accepts keyword letters (PLINE A/L/C…) keeps
        // its polar boxes: only letters reach the command line, digits stay
        // coordinates. So such a step is NOT treated as a text-only prompt.
        let point_keywords = self.tabs[i]
            .active_cmd
            .as_ref()
            .map(|c| c.point_step_accepts_keywords())
            .unwrap_or(false);
        let wants_text = wants_text && !point_keywords;
        // A step that hit-tests for an object (entity / structure pick) has no
        // coordinate to enter — clicks select, they don't place a point. Show
        // no coordinate box so the cursor stays clean and typed option keywords
        // (e.g. FILLET's "R") reach the command line instead of an X/Y field.
        let picks_object = self.tabs[i]
            .active_cmd
            .as_ref()
            .map(|c| {
                c.needs_entity_pick() || c.needs_structure_point_pick() || c.selects_by_window()
            })
            .unwrap_or(false);
        let has_base = self.last_point.is_some();
        // While aligned to an OTRACK ray, the point step reads a single
        // distance along the ray (issue #69) — show one Distance box.
        let guided_dist = self.active_distance_ray(i).is_some()
            && !wants_text
            && matches!(field, crate::command::DynField::Point);
        let default: Vec<DynComponent> = match field {
            _ if guided_dist => vec![DynComponent::Distance],
            crate::command::DynField::Distance => vec![DynComponent::Distance],
            crate::command::DynField::Angle => vec![DynComponent::Angle],
            crate::command::DynField::Scalar => vec![DynComponent::Scalar],
            // A text prompt with the default `Point` field reads free text /
            // a name / a keyword (which may itself contain digits) from the
            // command line — show no scalar box, so digits reach the command
            // line instead of being captured into a dyn buffer.
            crate::command::DynField::Point if wants_text || picks_object => vec![],
            crate::command::DynField::Point if has_base => {
                vec![DynComponent::Distance, DynComponent::Angle]
            }
            crate::command::DynField::Point => vec![DynComponent::X, DynComponent::Y],
        };
        // Multiple shapes can satisfy the same command request — e.g. a
        // `Point` is happy with either `[Distance, Angle]` (polar) or
        // `[X, Y]` / `[X, Y, Z]` (cartesian). If the user already
        // reshaped via `,` (see #35) the existing set is still a valid
        // Point configuration and must not be reverted on every mouse
        // move.
        let current: Vec<DynComponent> = self.tabs[i]
            .dyn_fields
            .iter()
            .map(|f| f.component)
            .collect();
        // Only treat a cartesian / polar variant as "good enough to keep"
        // when the user explicitly reshaped via `,`. Otherwise we follow
        // the command's default so e.g. clicking the first point of LINE
        // flips a stale `[X, Y]` (from before there was a base) over to
        // the polar `[Distance, Angle]` the prompt actually wants.
        let current_is_acceptable = if self.dyn_user_reshaped && !wants_text && !picks_object {
            match field {
                crate::command::DynField::Distance => {
                    matches!(current.as_slice(), [DynComponent::Distance])
                }
                crate::command::DynField::Angle => {
                    matches!(current.as_slice(), [DynComponent::Angle])
                }
                crate::command::DynField::Scalar => {
                    matches!(current.as_slice(), [DynComponent::Scalar])
                }
                crate::command::DynField::Point => matches!(
                    current.as_slice(),
                    [DynComponent::Distance, DynComponent::Angle]
                        | [DynComponent::X, DynComponent::Y]
                        | [DynComponent::X, DynComponent::Y, DynComponent::Z]
                ),
            }
        } else {
            current == default
        };
        if !current_is_acceptable {
            self.tabs[i].dyn_fields = default.into_iter().map(DynFieldEntry::new).collect();
            self.tabs[i].dyn_active = 0;
        }
        // Derive the guide + anchor for the legacy field set so the overlay
        // draws the right construction without each command opting in.
        let comps: Vec<DynComponent> =
            self.tabs[i].dyn_fields.iter().map(|f| f.component).collect();
        self.tabs[i].dyn_guide = match comps.as_slice() {
            [DynComponent::Distance, DynComponent::Angle] | [DynComponent::Angle] => {
                crate::command::DynGuide::Polar
            }
            [DynComponent::Distance] => crate::command::DynGuide::Radius,
            _ => crate::command::DynGuide::None,
        };
        self.tabs[i].dyn_anchor = self.last_point;
        self.tabs[i].dyn_ref = None;
    }

    /// Apply an explicit per-step [`DynSpec`](crate::command::DynSpec): rebuild
    /// the boxes from its roles (preserving typed buffers when the role set is
    /// unchanged), and set the guide + anchor.

    pub(in crate::app) fn apply_dyn_spec(&mut self, i: usize, spec: crate::command::DynSpec) {
        use crate::app::document::DynFieldEntry;
        let new_roles: Vec<crate::command::DynRole> =
            spec.fields.iter().map(|f| f.role).collect();
        let cur_roles: Vec<crate::command::DynRole> =
            self.tabs[i].dyn_fields.iter().map(|f| f.role).collect();
        if cur_roles != new_roles {
            self.tabs[i].dyn_fields =
                spec.fields.iter().map(|f| DynFieldEntry::from_role(f.role)).collect();
            self.tabs[i].dyn_active = 0;
        }
        self.tabs[i].dyn_guide = spec.guide;
        self.tabs[i].dyn_anchor = match spec.anchor {
            crate::command::DynAnchor::LastPoint => self.last_point,
            crate::command::DynAnchor::Point(p) => Some(p),
            crate::command::DynAnchor::Absolute => None,
        };
        self.tabs[i].dyn_ref = spec.ref_point;
    }

    /// Track cursor dwell over a selected entity's grip. Sets
    /// `grip_hover` while the cursor sits within `GRIP_THRESHOLD_PX` of
    /// a grip and opens `grip_popup` once the dwell exceeds the
    /// threshold. Cursor drift clears both.
    /// After the active Model tile changes, mirror its stored visual style
    /// into the tab so the picker shows it and the tile renders with it
    /// (the active tile draws with the tab's live render mode).

    /// Resolve the world point implied by the current dynamic-input field
    /// values. Locked fields use their typed buffer; the rest fall back to
    /// the live cursor-derived value. Returns `None` when the field set
    /// isn't one we know how to turn into a point.
    /// Hand the active command the drawing's INSUNITS as they are now, so a length
    /// it converts (a structural size, say) uses the units in force when it is used.
    pub(in crate::app) fn push_insunits_to_cmd(&mut self, i: usize) {
        let insunits = self.tabs[i].scene.document.header.insertion_units;
        if let Some(c) = self.tabs[i].active_cmd.as_mut() {
            c.set_insunits(insunits);
        }
    }

    /// Hand the active command the current full-precision coordinate frame.
    pub(in crate::app) fn push_ucs_to_cmd(&mut self, i: usize) {
        self.push_insunits_to_cmd(i);
        let plane = if self.tabs[i].editing_model_space() {
            self.tabs[i].ucs_xform().working_plane()
        } else {
            crate::command::WorkingPlane::default()
        };
        if let Some(c) = self.tabs[i].active_cmd.as_mut() {
            c.set_working_plane(plane);
        }
    }

    /// Push the live Ctrl state into tab `i`'s active command before it builds a
    /// preview/commit (arc-direction flip on `ARC_CONT`, etc.).
    pub(in crate::app) fn push_ctrl_to_cmd(&mut self, i: usize) {
        let ctrl = self.ctrl_down;
        if let Some(c) = self.tabs[i].active_cmd.as_mut() {
            c.set_ctrl(ctrl);
        }
    }

    /// Cache the endpoint + exit tangent of a just-committed line/arc so a
    /// following `ARC_CONT` starts tangentially from where drawing ended. Set to
    /// `None` for any other entity kind. Uses `last_point` (the final pick) to
    /// pick the endpoint the pen actually finished on.
    pub(in crate::app) fn update_cont_anchor(&mut self, entity: &codec::EntityType) {
        let last = self.last_point;
        let anchor = crate::modules::draw::draw::arc::continue_anchor(entity, last);
        let i = self.active_tab;
        self.tabs[i].cont_anchor = anchor;
    }

    pub(in crate::app) fn validated_dyn_values(&self) -> Result<Vec<Option<f64>>, &'static str> {
        use crate::app::document::DynComponent;
        let i = self.active_tab;
        let context = self.point_context(i);
        crate::entities::common::set_unit_context(context.units);

        let components: Vec<_> = self.tabs[i]
            .dyn_fields
            .iter()
            .map(|field| field.component)
            .collect();
        let point_polar = matches!(
            components.as_slice(),
            [DynComponent::Distance, DynComponent::Angle]
        );
        let has_nonempty_value = self.tabs[i].dyn_fields.iter().any(|field| {
            field
                .buffer
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty())
        });
        let mut values = Vec::with_capacity(self.tabs[i].dyn_fields.len());
        for field in &self.tabs[i].dyn_fields {
            let Some(buffer) = field.buffer.as_deref() else {
                values.push(None);
                continue;
            };
            let raw = buffer.trim();
            if raw.is_empty() {
                if has_nonempty_value {
                    return Err("Enter a value in each locked dynamic field.");
                }
                values.push(None);
                continue;
            }
            // Each field reads its own kind from the typed text, unit forms
            // whole (`9-1/2`, `45d30'`), before any arithmetic.
            let typed = raw.replace(',', ".");
            let parsed = match field.component {
                DynComponent::Angle if point_polar => {
                    crate::app::expr_eval::typed_direction_value(&typed)
                }
                DynComponent::Angle => eval_dynamic_angle(&typed),
                // A scalar box reads its text the way the step does (typed_scalar_text,
                // then the length reader), so `6 1/2` and `9-1/2` mean what they mean
                // on the command line.
                _ => crate::app::expr_eval::typed_length_value(&typed),
            }
            .filter(|value| crate::entities::common::typed_value_in_range(*value))
            .ok_or("Enter a valid finite value within the supported range.")?;

            let scale = field.role.value_scale() as f64;
            if !scale.is_finite() || scale <= 0.0 {
                return Err("The dynamic field has an invalid scale.");
            }
            let value = parsed / scale;
            if !crate::entities::common::typed_value_in_range(value) {
                return Err("Enter a valid finite value within the supported range.");
            }
            if matches!(
                field.role,
                crate::command::DynRole::Radius | crate::command::DynRole::Diameter
            ) && value <= 0.0
            {
                return Err("Radius and diameter must be greater than zero.");
            }
            values.push(Some(value));
        }
        Ok(values)
    }

    /// Whether the active step's boxes are absolute UCS ordinates (a coordinate
    /// filter): no anchor and never relative unless the user types `@`.
    pub(in crate::app) fn dyn_absolute_step(&self, i: usize) -> bool {
        self.tabs[i]
            .active_cmd
            .as_ref()
            .and_then(|command| command.dyn_spec())
            .is_some_and(|spec| spec.anchor == crate::command::DynAnchor::Absolute)
    }

    pub(in crate::app) fn dyn_checked_point(
        &self,
    ) -> Result<Option<CheckedPoint>, &'static str> {
        use crate::app::document::DynComponent;
        let i = self.active_tab;
        let fields = &self.tabs[i].dyn_fields;
        if fields.is_empty() {
            return Ok(None);
        }
        let comps: Vec<DynComponent> = fields.iter().map(|field| field.component).collect();
        if !fields.iter().any(|field| {
            field
                .buffer
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty())
        }) {
            return Ok(None);
        }
        let values = self.validated_dyn_values()?;
        let w = self.tabs[i].last_cursor_world;
        // FROM's `<Offset>` prompt measures from its base and is always relative.
        let offset_base = self.offset_base(i);
        let absolute_step = self.dyn_absolute_step(i);
        let anchor = offset_base.or(self.tabs[i].dyn_anchor).or(self.last_point);
        if self.tabs[i].dyn_coord_relative_explicit && anchor.is_none() {
            return Err("Relative input needs a previous point.");
        }
        let text_value_step = self.dyn_typed_text_step(i);
        if anchor.is_none()
            && text_value_step
            && !matches!(
                comps.as_slice(),
                [DynComponent::X, DynComponent::Y]
                    | [DynComponent::X, DynComponent::Y, DynComponent::Z]
                    | [DynComponent::Distance, DynComponent::Angle]
            )
        {
            return Err("This prompt takes a typed value, not a point.");
        }
        let base = anchor.unwrap_or(glam::DVec3::ZERO);
        let mut context = self.point_context(i);
        context.base = anchor;
        let xf = context.ucs;
        // Width/Height display unsigned magnitudes and normally take their sign
        // from the pointer side. After comma reshaping they are Cartesian X/Y
        // coordinates and retain the typed sign (#269).
        let comma_cartesian = self.dyn_user_reshaped;
        let val = |idx: usize, live: f64| -> f64 {
            match values[idx] {
                Some(value)
                    if matches!(
                        fields[idx].role,
                        crate::command::DynRole::Width | crate::command::DynRole::Height
                    ) && !comma_cartesian =>
                {
                    value.abs().copysign(live)
                }
                Some(value) => value,
                None => live,
            }
        };
        let d_ucs = xf.vec_to_ucs(w - base);
        let w_ucs = xf.to_ucs(w);
        let dx = d_ucs.x;
        let dy = d_ucs.y;
        let dz = d_ucs.z;
        let live_d = (dx * dx + dy * dy).sqrt();
        let live_a = dy.atan2(dx);
        // Perpendicular values are resolved in the command's active working
        // plane. In world XY this reduces to the previous `(-axis.y, axis.x)`
        // result; tilted UCS planes retain their elevation and magnitude.
        if let (Some(ref_pt), [DynComponent::Distance]) =
            (self.tabs[i].dyn_ref, comps.as_slice())
        {
            let axis = (ref_pt - base).normalize_or_zero();
            if axis.length_squared() <= 1e-12 {
                return Err("The perpendicular reference line is degenerate.");
            }
            let normal = context.plane.z.normalize_or_zero();
            let perp = normal.cross(axis).normalize_or_zero();
            if perp.length_squared() <= 1e-12 {
                return Err("The perpendicular reference line has no direction in this plane.");
            }
            let signed = (w - base).dot(perp);
            let h = values[0].map_or(signed, |value| value.abs().copysign(signed));
            return context
                .check_world(base + perp * h, PointSource::Dynamic)
                .map(Some);
        }

        // A rectangle's Width and Height boxes are measured along its own axes,
        // not the UCS: the corner is anchor + u*W + v*H, u pointing from the anchor
        // to `dyn_ref` (the width axis) and v a quarter turn from u in the working
        // plane. A typed sign is kept; an unsigned value takes the sign of the
        // cursor's projection on its axis.
        let rectangle_axes = fields.len() == 2
            && fields[0].role == crate::command::DynRole::Width
            && fields[1].role == crate::command::DynRole::Height;
        if let (Some(ref_pt), true) = (self.tabs[i].dyn_ref, rectangle_axes) {
            let normal = context.plane.z.normalize_or_zero();
            let along = ref_pt - base;
            let u = (along - normal * along.dot(normal)).normalize_or_zero();
            if u.length_squared() <= 1e-12 {
                return Err("The rectangle's width axis is degenerate.");
            }
            let v = normal.cross(u);
            let cursor = w - base;
            let signed = |idx: usize, live: f64| match values[idx] {
                Some(value) => rectangle_extent_signed(
                    value,
                    dyn_buffer_has_explicit_sign(fields[idx].buffer.as_deref()),
                    live,
                ),
                None => live,
            };
            let width = signed(0, cursor.dot(u));
            let height = signed(1, cursor.dot(v));
            return context
                .check_world(base + u * width + v * height, PointSource::Dynamic)
                .map(Some);
        }

        // DYN-on defaults to RELATIVE coordinates when a base point is set
        // (see #26 / #35). The live cartesian fallback is cursor-relative;
        // typed values use that same UCS frame.
        // An absolute step (a coordinate filter) is relative only when the
        // user types `@`: the parent's last point is not its default anchor.
        let relative = offset_base.is_some()
            || (anchor.is_some() && !self.dyn_coord_absolute && !absolute_step)
            || self.tabs[i].dyn_coord_relative_explicit;
        let (value, frame) = match comps.as_slice() {
            [DynComponent::X, DynComponent::Y] if relative => (
                glam::DVec3::new(val(0, dx), val(1, dy), 0.0),
                PointFrame::RelativeUcs,
            ),
            [DynComponent::X, DynComponent::Y] => (
                glam::DVec3::new(val(0, w_ucs.x), val(1, w_ucs.y), 0.0),
                PointFrame::Ucs,
            ),
            [DynComponent::X, DynComponent::Y, DynComponent::Z] if relative => (
                glam::DVec3::new(val(0, dx), val(1, dy), val(2, dz)),
                PointFrame::RelativeUcs,
            ),
            [DynComponent::X, DynComponent::Y, DynComponent::Z] => (
                glam::DVec3::new(val(0, w_ucs.x), val(1, w_ucs.y), val(2, w_ucs.z)),
                PointFrame::Ucs,
            ),
            [DynComponent::Distance, DynComponent::Angle] => {
                let d = val(0, live_d);
                // A typed angle is an explicit direction (ANGBASE/ANGDIR were
                // applied when it was parsed), exactly as `@d<a` on the command
                // line. Only an untyped angle follows the cursor.
                let angle = values[1]
                    .or(self.tabs[i].point_angle_override)
                    .unwrap_or(live_a);
                (
                    glam::DVec3::new(d * angle.cos(), d * angle.sin(), 0.0),
                    PointFrame::RelativeUcs,
                )
            }
            [DynComponent::Distance] => {
                let dir = glam::DVec3::new(dx, dy, 0.0).normalize_or(glam::DVec3::X);
                (dir * val(0, live_d), PointFrame::RelativeUcs)
            }
            [DynComponent::Angle] => {
                // Standalone angle steps measure angular size in the UCS plane.
                let angle = values[0].unwrap_or(live_a);
                (
                    glam::DVec3::new(live_d * angle.cos(), live_d * angle.sin(), 0.0),
                    PointFrame::RelativeUcs,
                )
            }
            // Any ordinate set, such as a filter's (need YZ) boxes: each box
            // sets its own axis and the unshown axes are not read.
            _ if comps.iter().all(|c| {
                matches!(c, DynComponent::X | DynComponent::Y | DynComponent::Z)
            }) => {
                let live = if relative { d_ucs } else { w_ucs };
                let mut value = glam::DVec3::ZERO;
                for (idx, component) in comps.iter().enumerate() {
                    let axis = match component {
                        DynComponent::X => 0,
                        DynComponent::Y => 1,
                        _ => 2,
                    };
                    value[axis] = val(idx, live[axis]);
                }
                let frame = if relative {
                    PointFrame::RelativeUcs
                } else {
                    PointFrame::Ucs
                };
                (value, frame)
            }
            _ => {
                return Err("The dynamic input fields do not describe a point here.");
            }
        };
        context.resolve(value, frame, PointSource::Dynamic).map(Some)
    }

    /// Compatibility view for existing pointer/preview consumers. Invalid
    /// locked input is deliberately represented as `None`; callers must reject
    /// it rather than substituting the cursor point.
    pub(in crate::app) fn dyn_resolve_point(&self) -> Option<glam::DVec3> {
        self.dyn_checked_point()
            .ok()
            .flatten()
            .map(|point| point.world)
    }

    /// Handle `,` while a dynamic-input field set is showing. Locks the
    /// current field's buffer if it has one, then either advances within
    /// the existing field set or reshapes it: a polar `[Distance, Angle]`
    /// configuration becomes cartesian `[X(buf), Y]`, and a cartesian
    /// `[X, Y]` configuration extends to `[X, Y, Z]`. Default fallthrough
    /// is "advance to next field", matching `Tab`. See #35.

    pub(in crate::app) fn dyn_comma_advance(&mut self) {
        use crate::app::document::{DynComponent, DynFieldEntry};
        let i = self.active_tab;
        if self.tabs[i].dyn_fields.is_empty() {
            return;
        }
        // The user picked a shape — `sync_dyn_fields` preserves it until
        // the next commit / command-start clears the flag.
        self.dyn_user_reshaped = true;
        let active = self.tabs[i]
            .dyn_active
            .min(self.tabs[i].dyn_fields.len() - 1);
        let comps: Vec<DynComponent> = self.tabs[i]
            .dyn_fields
            .iter()
            .map(|f| f.component)
            .collect();
        let cur_buf = self.tabs[i].dyn_fields[active].buffer.clone();
        match (comps.as_slice(), active) {
            // First polar field — `,` switches to cartesian, locking the
            // typed value as X.
            ([DynComponent::Distance, DynComponent::Angle], 0) | ([DynComponent::Distance], 0) => {
                let mut x_field = DynFieldEntry::new(DynComponent::X);
                x_field.buffer = cur_buf;
                self.tabs[i].dyn_fields = vec![x_field, DynFieldEntry::new(DynComponent::Y)];
                self.tabs[i].dyn_active = 1;
            }
            // Already cartesian X (first field) — just advance to Y.
            ([DynComponent::X, DynComponent::Y], 0)
            | ([DynComponent::X, DynComponent::Y, DynComponent::Z], 0) => {
                self.tabs[i].dyn_active = 1;
            }
            // Cartesian Y — extend to 3-D by appending Z.
            ([DynComponent::X, DynComponent::Y], 1) => {
                self.tabs[i]
                    .dyn_fields
                    .push(DynFieldEntry::new(DynComponent::Z));
                self.tabs[i].dyn_active = 2;
            }
            // Cartesian Y in the 3-D set — advance to Z.
            ([DynComponent::X, DynComponent::Y, DynComponent::Z], 1) => {
                self.tabs[i].dyn_active = 2;
            }
            // Z, Angle, or any singleton: nothing further to advance to.
            _ => {}
        }
    }

    /// Whether the current dynamic field set represents a point coordinate
    /// that can be switched with `@` / `#`.
    pub(in crate::app) fn dyn_has_coordinate_fields(&self, i: usize) -> bool {
        use crate::app::document::DynComponent;
        let comps: Vec<DynComponent> = self.tabs[i]
            .dyn_fields
            .iter()
            .map(|field| field.component)
            .collect();
        comps.iter().any(|component| {
            matches!(
                component,
                DynComponent::X | DynComponent::Y | DynComponent::Z
            )
        }) || matches!(
            comps.as_slice(),
            [DynComponent::Distance, DynComponent::Angle]
        )
    }

    /// Switch the current dynamic point entry between relative (`@`) and
    /// absolute (`#`) UCS coordinates. Polar fields become cartesian because
    /// the selected mode applies to coordinate components, not distance/angle.
    pub(in crate::app) fn dyn_set_coordinate_mode(&mut self, absolute: bool) {
        use crate::app::document::{DynComponent, DynFieldEntry};
        let i = self.active_tab;
        self.dyn_coord_absolute = absolute;
        self.tabs[i].dyn_coord_relative_explicit = !absolute;

        let comps: Vec<DynComponent> = self.tabs[i]
            .dyn_fields
            .iter()
            .map(|field| field.component)
            .collect();
        // A FROM offset is already relative to its base: `@` there keeps the
        // polar pair instead of turning it into X/Y boxes.
        if matches!(
            comps.as_slice(),
            [DynComponent::Distance, DynComponent::Angle]
        ) && self.offset_base(i).is_none()
        {
            let first_buffer = self.tabs[i].dyn_fields[0].buffer.clone();
            let mut x = DynFieldEntry::new(DynComponent::X);
            x.buffer = first_buffer;
            self.tabs[i].dyn_fields = vec![x, DynFieldEntry::new(DynComponent::Y)];
            self.tabs[i].dyn_active = usize::from(self.tabs[i].dyn_fields[0].locked());
        }

        self.dyn_user_reshaped = true;
        self.sync_dyn_fields();
    }

    /// If dynamic input has at least one locked (typed) field, resolve the
    /// implied point, feed it to the active command as a point pick, reset
    /// the field buffers, and return the resulting task. Returns `None`
    /// when there is nothing typed, so the caller falls back to its normal
    /// Enter handling.
    pub(in crate::app) fn try_dyn_commit(&mut self) -> Option<Task<Message>> {
        let i = self.active_tab;
        if !self.dyn_input
            || self.tabs[i].active_cmd.is_none()
            || self.tabs[i].dyn_fields.is_empty()
        {
            return None;
        }
        let has_typed_value = self.tabs[i].dyn_fields.iter().any(|field| {
            field
                .buffer
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty())
        });
        if !has_typed_value {
            // Backspacing a field to empty restores the ordinary Enter/default
            // lifecycle. Drop only empty buffers so the next pointer pick is
            // treated as a pointer pick, not as malformed typed input.
            for field in &mut self.tabs[i].dyn_fields {
                if field
                    .buffer
                    .as_deref()
                    .is_some_and(|value| value.trim().is_empty())
                {
                    field.buffer = None;
                }
            }
            return None;
        }
        let values = match self.validated_dyn_values() {
            Ok(values) => values,
            Err(error) => return Some(self.reject_point_input(error)),
        };
        // OTRACK and Extension both allow a typed scalar to act as a
        // distance measured along the active reference ray.
        let ray_distance_field = self.tabs[i].dyn_fields.len() == 1
            && self.tabs[i].dyn_fields[0].component
                == crate::app::document::DynComponent::Distance;
        if ray_distance_field {
            if let Some((base, dir)) = self.active_distance_ray(i) {
                if !self.dyn_typed_text_step(i) {
                    let Some(dist) = values.iter().flatten().copied().next() else {
                        return Some(self.reject_point_input(
                            "Enter a valid finite distance along the reference ray.",
                        ));
                    };
                    let checked = match self
                        .point_context(i)
                        .check_world(base + dir * dist, PointSource::Dynamic)
                    {
                        Ok(point) => point,
                        Err(error) => return Some(self.reject_point_input(error)),
                    };
                    if !self.command_point_allowed(i, checked.world, checked.source) {
                        return Some(Task::none());
                    }
                    let world = checked.world;
                    let task = self.accept_checked_point(checked);
                    // Remember the ray only for a point that was really accepted.
                    if self.last_point == Some(world) {
                        self.snapper.remember_distance_reference(dir);
                        self.refresh_active_cmd_preview(i);
                    }
                    return Some(task);
                }
            }
        }
        // A text-input step reads its single box as a string and commits via
        // `on_text_input` (a count, radius, distance) rather than resolving a
        // point. Only the typed buffer matters here — a mouse-driven live
        // value commits through the viewport click, not Enter.
        // A point-with-keywords step (PLINE) commits a typed distance/angle as
        // a point, not as text, so it is excluded here.
        if self.dyn_typed_text_step(i) {
            // A typed angle is explicit, as on the command line: `+` counter-
            // clockwise per ANGDIR, `-` clockwise. The cursor side plays no part,
            // so Enter, a click and the preview read the same value.
            let text = self.dyn_typed_text(i);
            let result = self.tabs[i]
                .active_cmd
                .as_mut()
                .and_then(|c| c.on_text_input(&text));
            let Some(result) = result else {
                return Some(self.reject_point_input(
                    "The active command did not accept this dynamic value.",
                ));
            };
            for f in self.tabs[i].dyn_fields.iter_mut() {
                f.buffer = None;
            }
            self.tabs[i].dyn_active = 0;
            self.dyn_user_reshaped = false;
            self.dyn_coord_absolute = false;
            self.tabs[i].dyn_coord_relative_explicit = false;
            self.sync_dyn_fields();
            let prompt = self.tabs[i].active_cmd.as_ref().map(|c| c.prompt());
            if let Some(p) = prompt {
                self.command_line.push_info(&p);
            }
            self.refresh_active_cmd_preview(i);
            return Some(self.apply_cmd_result(result));
        }
        let checked = match self.dyn_checked_point() {
            Ok(Some(point)) => point,
            Ok(None) => {
                return Some(self.reject_point_input(
                    "These dynamic fields do not resolve to a point.",
                ));
            }
            Err(error) => return Some(self.reject_point_input(error)),
        };
        Some(self.accept_checked_point(checked))
    }

    /// Mutable access to the currently selected table style.

    /// Re-run the active command's preview hook against the current
    /// cursor world position. Keyboard-driven point commits (typed
    /// coordinates in the command line or dynamic input) don't fire a
    /// mouse-move event, so without this the rubber-band preview keeps
    /// dangling from the previous `last_point` until the user actually
    /// moves the mouse. See #32.
    pub(in crate::app) fn refresh_active_cmd_preview(&mut self, i: usize) {
        if self.tabs[i].active_cmd.is_none() {
            return;
        }
        // The candidate comes from the typed DYN fields while they hold a value,
        // otherwise from the pointer. Only the candidate is stored: the raw
        // pointer (`last_cursor_world`) belongs to the pointer path, so a typed
        // value never overwrites it and clearing the fields returns to it at once.
        let checked = if self.dyn_has_typed_value(i) {
            self.dyn_checked_point()
        } else {
            self.checked_pointer_point(i, self.tabs[i].last_cursor_world)
                .map(Some)
        };
        let point = checked.ok().flatten();
        self.tabs[i].point_preview = point;
        // A DYN keystroke can update a preview without a pointer event; keep
        // the command's construction frame synchronized with its checked point.
        self.push_ucs_to_cmd(i);
        self.push_ctrl_to_cmd(i);
        let (previews, hide_sources) = match (self.dyn_text_preview(i), point) {
            (Some(wires), _) => (wires, true),
            (None, Some(point)) => (self.dyn_command_preview_wires(i, point.world), true),
            (None, None) => (Vec::new(), false),
        };
        if hide_sources {
            self.refresh_active_preview_hidden(i);
        } else {
            self.tabs[i].scene.set_command_preview_hidden(&[]);
        }
        self.tabs[i].scene.set_preview_wires(previews);
    }

    /// Apply the active command's hide slice without copying it on every move.
    pub(in crate::app) fn refresh_active_preview_hidden(&mut self, i: usize) {
        let tab = &mut self.tabs[i];
        let handles = tab
            .active_cmd
            .as_ref()
            .map(|command| command.preview_hidden_handles())
            .unwrap_or(&[]);
        tab.scene.set_command_preview_hidden(handles);
    }

    /// Whether a dynamic-input box holds a typed (non-blank) value.
    pub(in crate::app) fn dyn_has_typed_value(&self, i: usize) -> bool {
        self.tabs[i].dyn_fields.iter().any(|field| {
            field
                .buffer
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty())
        })
    }

    /// Whether the active step commits its typed DYN value as text through
    /// `on_text_input` rather than resolving a point. Enter, a click and the
    /// preview all ask this one question.
    pub(in crate::app) fn dyn_typed_text_step(&self, i: usize) -> bool {
        self.tabs[i].active_cmd.as_ref().is_some_and(|c| {
            (c.input_kind().wants_text() && !c.point_step_accepts_keywords())
                || c.dyn_commit_as_text()
        })
    }

    /// The typed value a text step commits: the first non-blank box. Prose is
    /// committed as typed, as the command line commits it; a value reads its
    /// unit forms before arithmetic.
    pub(in crate::app) fn dyn_typed_text(&self, i: usize) -> String {
        let raw = self.tabs[i]
            .dyn_fields
            .iter()
            .find_map(|f| f.buffer.as_deref().filter(|v| !v.trim().is_empty()))
            .unwrap_or("");
        let prose = self.tabs[i]
            .active_cmd
            .as_ref()
            .is_some_and(|c| c.is_free_text_step());
        if prose {
            return raw.trim().to_string();
        }
        crate::app::expr_eval::typed_scalar_text(raw.trim())
    }

    /// The target of a live Tangent snap under the pointer, if one is active.
    pub(in crate::app) fn live_tangent_object(
        &self,
        i: usize,
    ) -> Option<crate::command::TangentObject> {
        self.tabs[i].snap_result.and_then(|s| {
            if s.snap_type == crate::snap::SnapType::Tangent {
                s.tangent_obj
            } else {
                None
            }
        })
    }

    /// Preview wires of the active command at its candidate `world`, with the
    /// same tangent-snap context the pointer path uses.
    pub(in crate::app) fn dyn_command_preview_wires(
        &mut self,
        i: usize,
        world: glam::DVec3,
    ) -> Vec<crate::scene::WireModel> {
        let live_tangent = self.live_tangent_object(i);
        let Some(command) = self.tabs[i].active_cmd.as_mut() else {
            return Vec::new();
        };
        let mut wires = command.on_preview_wires_with_tangent(world, live_tangent);
        let ghosts = command.preview_entities(world);
        let moved = command.preview_moved_entities(world);
        // Command ghosts are tessellated by the scene, as the objects they stand for are.
        wires.extend(self.tabs[i].scene.wires_for_entities(&ghosts));
        // A moved entity is previewed from the tessellation the scene draws it with.
        for mut wire in self.tabs[i].scene.wires_for_entities(&moved) {
            wire.color = crate::scene::WireModel::PREVIEW;
            wire.selected = false;
            for vertex in &mut wire.text_verts {
                vertex.color = crate::scene::WireModel::PREVIEW;
            }
            wires.push(wire);
        }
        wires
    }

    /// The wires a typed value previews for a text step: what `on_text_input`
    /// would commit, when the step answers through `on_text_preview`. A typed
    /// text value does not need to resolve to a point to be previewed.
    pub(in crate::app) fn dyn_text_preview(
        &mut self,
        i: usize,
    ) -> Option<Vec<crate::scene::WireModel>> {
        if !self.dyn_has_typed_value(i) || !self.dyn_typed_text_step(i) {
            return None;
        }
        let text = self.dyn_typed_text(i);
        self.tabs[i].active_cmd.as_mut()?.on_text_preview(&text)
    }
}

#[cfg(test)]
mod tests {
    use super::eval_dynamic_angle;
    use crate::entities::common::{set_unit_context, unit_context};

    #[test]
    fn dynamic_angle_expressions_follow_drawing_units() {
        let previous = unit_context();
        let mut context = previous;

        context.aunits = 2;
        set_unit_context(context);
        assert!(
            (eval_dynamic_angle("2 * 50").unwrap() - std::f64::consts::FRAC_PI_2).abs()
                < 1e-12
        );

        context.aunits = 3;
        set_unit_context(context);
        assert!(
            (eval_dynamic_angle("1.5707963267948966").unwrap()
                - std::f64::consts::FRAC_PI_2)
                .abs()
                < 1e-12
        );

        set_unit_context(previous);
    }
}
