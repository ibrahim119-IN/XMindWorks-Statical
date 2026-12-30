use crate::command::CadCommand;
use crate::modules::draw::modify::block_edit::BlockEditSession;
use crate::modules::draw::modify::refedit::RefEditSession;
use crate::scene::pick::grip::{GripAnchor, GripEdit};
use crate::scene::GripDef;
use crate::scene::{ObjectIsolationState, Scene};
use crate::snap::SnapResult;
use crate::t;
use crate::ui::{LayerPanel, PropertiesPanel};
use codec::tables::{normalize_name, Ucs};
use codec::{CadDocument, EntityType, Handle};
use iced;
use std::any::Any;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// The inputs a saved thumbnail depends on besides the drawing's geometry.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct ThumbnailKey {
    pub(super) version: codec::DxfVersion,
    /// The tab's model-space background colour.
    pub(super) background: [f32; 4],
    /// The window of the drawing's `*Active` view, `None` when it has none.
    pub(super) view: Option<(f64, f64, f64, f64)>,
}

/// The last thumbnail a save rendered for a drawing, kept while its geometry
/// epoch and [`ThumbnailKey`] stay the same (C4-013).
#[derive(Clone)]
pub(super) struct ThumbnailCache {
    pub(super) epoch: u64,
    pub(super) key: ThumbnailKey,
    pub(super) preview: codec::Preview,
}

/// Shared between a tab and the save worker that may render into it.
pub(super) type ThumbnailSlot = Arc<Mutex<Option<ThumbnailCache>>>;

static NEXT_DOCUMENT_TAB_ID: AtomicU64 = AtomicU64::new(1);

// ── Dynamic input ──────────────────────────────────────────────────────────

/// One quantity shown in the dynamic-input overlay near the cursor.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum DynComponent {
    /// Absolute X ordinate.
    X,
    /// Absolute Y ordinate.
    Y,
    /// Absolute Z ordinate (only visible after the user types a second
    /// `,` separator from a cartesian X/Y configuration).
    Z,
    /// Linear distance from the last point.
    Distance,
    /// Angle from the last point, displayed and entered in the drawing's units.
    Angle,
    /// A scalar the command reads from the command line (a count, a radius,
    /// a delta). Typed-only — it has no geometric live value derived from
    /// the cursor unless the command supplies one via `dyn_live_value`.
    Scalar,
}

/// A single editable dynamic-input field. `buffer == None` means the box
/// tracks the cursor live; once the user types, the typed text is held in
/// `buffer` and the box stops following the cursor (it is "locked").
#[derive(Clone, Debug)]
pub(super) struct DynFieldEntry {
    pub(super) component: DynComponent,
    /// Semantic role — drives the label and value scaling (e.g. diameter).
    /// Defaults to the role matching `component` on the legacy path.
    pub(super) role: crate::command::DynRole,
    pub(super) buffer: Option<String>,
}

impl DynFieldEntry {
    pub(super) fn new(component: DynComponent) -> Self {
        Self {
            component,
            role: default_role_for(component),
            buffer: None,
        }
    }
    /// Build from an explicit role (spec-driven path); the resolution
    /// component is derived from the role.
    pub(super) fn from_role(role: crate::command::DynRole) -> Self {
        Self {
            component: component_for_role(role),
            role,
            buffer: None,
        }
    }
    pub(super) fn locked(&self) -> bool {
        self.buffer.is_some()
    }
}

/// Map a [`DynRole`](crate::command::DynRole) to the ordinate/distance/angle
/// component used by point resolution.
pub(super) fn component_for_role(role: crate::command::DynRole) -> DynComponent {
    use crate::command::DynRole;
    match role {
        DynRole::X | DynRole::Width => DynComponent::X,
        DynRole::Y | DynRole::Height => DynComponent::Y,
        DynRole::Z => DynComponent::Z,
        DynRole::Distance | DynRole::Radius | DynRole::Diameter => DynComponent::Distance,
        DynRole::Angle => DynComponent::Angle,
        DynRole::Factor | DynRole::Count => DynComponent::Scalar,
    }
}

fn default_role_for(component: DynComponent) -> crate::command::DynRole {
    use crate::command::DynRole;
    match component {
        DynComponent::X => DynRole::X,
        DynComponent::Y => DynRole::Y,
        DynComponent::Z => DynRole::Z,
        DynComponent::Distance => DynRole::Distance,
        DynComponent::Angle => DynRole::Angle,
        DynComponent::Scalar => DynRole::Factor,
    }
}

/// An open sketch — the state CREATESKETCH parks so FINISHSKETCH can put it
/// back.
///
/// A sketch here is a *mode*, not a document object: the drawing plane, a
/// square-on view, and snapping forced live. The geometry it produces is
/// ordinary model-space entities, which is what keeps the result a normal
/// DWG that other software can open. `opened_with` is the handle set at the
/// moment the sketch opened, so the difference on finish is exactly what the
/// user drew — that difference is what gets offered to EXTRUDE.
pub(super) struct SketchSession {
    /// Display name, e.g. `"Sketch1"`.
    pub(super) name: String,
    /// UCS active before the sketch opened. Restored on finish.
    pub(super) previous_ucs: Option<Ucs>,
    /// Snap master state before the sketch forced it on, so a user who works
    /// with snapping off gets that back rather than silently keeping it.
    pub(super) previous_snap_enabled: bool,
    /// Entity handles already present when the sketch opened.
    pub(super) opened_with: std::collections::HashSet<codec::Handle>,
}

// ── Per-document tab state ─────────────────────────────────────────────────

pub(super) struct DocumentTab {
    /// Stable identity across tab insert/remove operations. Background work
    /// must never target a tab by its transient vector index.
    pub(super) id: u64,
    pub(super) scene: Scene,
    pub(super) current_path: Option<PathBuf>,
    /// When the drawing in this tab was opened or created in this session. TIME
    /// adds the time since then to the drawing's stored editing totals.
    pub(super) opened_at: std::time::Instant,
    /// Session time counted before `opened_at`: zero for a drawing opened now.
    /// A test sets it to back-date a session. Subtracting from an `Instant`
    /// panics on a machine that booted less recently, since `Instant` counts
    /// from boot.
    pub(super) session_offset: std::time::Duration,
    /// Persistent native edit lease for the drawing currently at
    /// `current_path`. The sidecar portion survives atomic file replacement.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) edit_lease: Option<crate::io::edit_lock::EditLease>,
    /// True when another editor owns the drawing lease. Direct Save stays
    /// blocked until Retry acquires it or the user chooses Save As.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) edit_lock_conflict: bool,
    /// Disk state observed after open or the latest successful save.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) disk_fingerprint: Option<crate::io::edit_lock::FileFingerprint>,
    pub(super) dirty: bool,
    /// Entities removed by this drawing's most recent ERASE, kept so OOPS in
    /// the same drawing can restore them. Per drawing: OOPS in another drawing
    /// has nothing of its own to restore.
    pub(super) oops_cache: Vec<Arc<EntityType>>,
    /// The groups the last ERASE took the `oops_cache` entities out of, each with
    /// its member list before the erase, so OOPS can put them back in order.
    pub(super) oops_groups: Vec<(Handle, Vec<Handle>)>,
    /// The objects the last ERASE removed with the `oops_cache` entities (solid
    /// history, section managers, settings), as they were before the erase.
    pub(super) oops_objects: Vec<(Handle, codec::objects::ObjectType)>,
    /// Direct Save is redirected to Save As after open-time repairs so the
    /// source drawing cannot be overwritten accidentally.
    pub(super) recovery_save_as_required: bool,
    /// Monotonic committed-edit/undo/redo revision. Background save completion
    /// uses it with scene epochs so an older snapshot never clears newer work.
    pub(super) edit_revision: u64,
    /// The thumbnail the last save rendered for this drawing (C4-013).
    pub(super) thumbnail_cache: ThumbnailSlot,
    pub(super) tab_title: String,
    pub(super) properties: PropertiesPanel,
    pub(super) layers: LayerPanel,
    /// The paper layout tabs selected with Ctrl/Shift-click or Select All Layouts,
    /// in tab order. Delete and Publish Selected Layouts act on them.
    pub(super) layout_selection: Vec<String>,
    /// The tab a Shift-click extends the selection from.
    pub(super) layout_anchor: Option<String>,
    pub(super) active_cmd: Option<Box<dyn CadCommand>>,
    /// Remaining command tokens queued behind a PAUSE (or `\`) awaiting user interaction.
    pub(super) pending_pause_tokens: Option<Vec<String>>,
    pub(super) last_cmd: Option<String>,
    /// Most recently created path drawable. A fresh LINE/PLINE can accept its
    /// current final endpoint with Enter before the first click.
    pub(super) last_draw_anchor: Option<Handle>,
    pub(super) snap_result: Option<SnapResult>,
    /// The section and kind BEAM draws with, kept for the session of this tab.
    pub(super) beam_settings: crate::modules::structure::beam::BeamSettings,
    /// The type and thickness SLAB draws with, kept for the session of this tab.
    pub(super) slab_settings: crate::modules::structure::slab::SlabSettings,
    /// The thickness and state WALL draws with, kept for the session of this tab.
    pub(super) wall_settings: crate::modules::structure::wall::WallSettings,
    /// The sizes STRFOOTING draws with, kept for the session of this tab.
    pub(super) footing_settings: crate::modules::structure::footing::FootingSettings,
    /// The size, angle and state COLUMN draws with, kept for the session of this tab.
    pub(super) column_settings: crate::modules::structure::column::ColumnSettings,
    pub(super) active_grip: Option<GripEdit>,
    pub(super) selected_grips: Vec<GripDef>,
    /// Entity handle for each entry in `selected_grips`.
    pub(super) selected_grip_handles: Vec<Handle>,
    /// End point and tangent of this drawing's last line or arc: ARC_CONT
    /// continues from it.
    pub(super) cont_anchor: Option<(glam::DVec3, glam::DVec3)>,
    /// Block references whose Uniform scale is unchecked (the Scale X/Y/Z rows
    /// are shown). Belongs to this drawing's entities, so it is dropped with it.
    pub(super) props_asym_scale: rustc_hash::FxHashSet<Handle>,
    /// The members each group centre grip moves, indexed by the grip's index.
    pub(super) selected_group_grip_members: Vec<Vec<Handle>>,
    /// Shift-selected grips, keyed by entity and object-local grip id.
    pub(super) hot_grips: rustc_hash::FxHashSet<(Handle, usize)>,
    /// Grip-mode "Copy" toggle (context menu): each grip placement leaves the
    /// original in place and adds a modified copy, until Enter / Esc.
    pub(super) grip_copy: bool,
    /// This hot-grip session owns an undo group (an enclosing user group stays open).
    pub(super) grip_owns_history_group: bool,
    /// Grip-mode "Base Point" (context menu): the next left-click re-bases
    /// the active grip edit instead of committing it.
    pub(super) grip_base_pending: bool,
    /// The hot grip of a running grip command mode (MOVE, ROTATE, SCALE,
    /// MIRROR). Set while that mode runs or while it returns to STRETCH.
    pub(super) grip_anchor: Option<GripAnchor>,
    /// The Shift-clicked hot grip picked last. A grip command mode started from
    /// several hot grips takes it as the base point.
    pub(super) hot_grip_last: Option<(Handle, usize)>,
    pub(super) selected_handle: Option<Handle>,
    /// Dynamic-block visibility grip for the current single selection.
    pub(super) visibility_grip: Option<super::visibility::VisibilityGrip>,
    pub(super) wireframe: bool,
    pub(super) render_mode: codec::entities::ViewportRenderMode,
    pub(super) visual_style: String,
    pub(super) last_cursor_world: glam::DVec3,
    /// The checked input consumed by the last point step and the live DYN
    /// preview. Neither is document geometry or persistent feature identity.
    pub(super) last_point_input: Option<super::helpers::CheckedPoint>,
    /// LASTPOINT (IN1-018): the last point a command accepted in this drawing, world
    /// space. It outlives the command, so a bare `@` before a command has a point
    /// of its own is relative to it. Starts at the origin, as AutoCAD's does.
    pub(super) lastpoint: glam::DVec3,
    pub(super) point_preview: Option<super::helpers::CheckedPoint>,
    pub(super) point_angle_override: Option<f64>,
    pub(super) dyn_coord_relative_explicit: bool,
    pub(super) last_cursor_screen: iced::Point,
    /// Base point (`App::last_point`) projected to viewport pixels, refreshed
    /// on cursor move. Lets the dynamic-input overlay place the distance label
    /// along the rubber-band line and the angle label at its end.
    pub(super) last_point_screen: Option<iced::Point>,
    /// Dynamic-input fields shown near the cursor while a command waits
    /// for a point/distance/angle. Rebuilt whenever the active command's
    /// `dyn_field()` or the presence of a base point changes. Empty when
    /// dynamic input is not active.
    pub(super) dyn_fields: Vec<DynFieldEntry>,
    /// Guide geometry the overlay draws for the current step (set alongside
    /// `dyn_fields`). Polar arc, radius line, axis-delta projections, etc.
    pub(super) dyn_guide: crate::command::DynGuide,
    /// World-space anchor the current step's values are measured from. `None`
    /// falls back to `App::last_point`.
    pub(super) dyn_anchor: Option<glam::DVec3>,
    /// Far end of a reference line through `dyn_anchor` (for the `Perp` guide:
    /// the base edge / major axis the offset is measured square to).
    pub(super) dyn_ref: Option<glam::DVec3>,
    /// `dyn_ref` projected to viewport pixels.
    pub(super) dyn_ref_screen: Option<iced::Point>,
    /// Index of the field that TAB has focused (the one keystrokes edit).
    pub(super) dyn_active: usize,
    pub(super) history: HistoryState,
    pub(super) active_layer: String,
    /// The origin HATCH set without storing it (Store as default origin: No). It is the
    /// origin the next HATCH in this drawing session uses; it is not saved.
    pub(super) hatch_session_origin: Option<[f64; 2]>,
    /// LAYISO's (off, locked) states before and after isolation, for LAYUNISO.
    /// `None` while nothing is isolated.
    pub(super) layer_isolation: Option<Vec<(String, (bool, bool), (bool, bool))>>,
    pub(super) layer_isolation_lock: bool,
    pub(super) layfrz_vp_freeze: bool,
    pub(super) text_justification: (
        codec::entities::TextHorizontalAlignment,
        codec::entities::TextVerticalAlignment,
    ),
    /// Node graph shown by the command line's graph button.
    pub(super) graph: crate::ui::node_graph::Graph,
    /// Currently active UCS. `None` means WCS (identity transform).
    pub(super) active_ucs: Option<Ucs>,
    /// Open sketch, if CREATESKETCH is in effect. `None` is the normal
    /// direct-modelling state.
    pub(super) sketch_session: Option<SketchSession>,
    /// Sketches opened in this tab so far, so each gets a distinct name.
    pub(super) sketch_count: u32,
    /// Custom model-space background color.  `None` = default dark grey.
    pub(super) bg_color: Option<[f32; 4]>,
    /// Custom paper-space background color.  `None` = default off-white grey.
    pub(super) paper_bg_color: Option<[f32; 4]>,
    /// Active REFEDIT session, if any.
    pub(super) refedit_session: Option<RefEditSession>,
    /// COUNT mode, while it is on.
    pub(crate) count: Option<crate::ui::window::count_palette::CountMode>,
    /// Open BEDIT block tabs. Definitions are edited live; each tab owns its
    /// entry snapshot and camera so nested blocks can remain open independently.
    pub(super) block_edits: Vec<BlockEditSession>,
    /// Index of the block tab currently shown, or `None` for Model/Paper space.
    pub(super) active_block_edit: Option<usize>,
    /// Set on a BTESTBLOCK copy: the drawing and the block it was made from.
    pub(super) block_test: Option<crate::app::dynamic_author::BlockTest>,
    /// Currently active MLeader style name.
    pub(super) active_mleader_style: String,
    /// Last camera_generation value written back to the document.
    pub(super) last_synced_camera_gen: u64,
    /// Session set of unloaded reference keys (Task 8b). Owns the set that
    /// `collect_entries` takes as `unloaded`, so CLI and palette agree.
    pub(super) xref_unloaded: crate::io::xref_model::UnloadSet,
    /// References attached with a relative path while the drawing had no
    /// file yet: stored full until the first save, then made relative.
    pub(super) xref_relative_on_save: rustc_hash::FxHashSet<String>,
    /// Load-time mtimes per reference key (Task 8b). Written on every
    /// palette refresh; `Stale` is detectable from the second refresh on.
    pub(super) xref_stat_cache: crate::io::xref_model::RefStatCache,
    /// NotFound count from the last file-open xref resolution (Task 8b).
    /// The palette renders a neutral "open EXTERNALREFERENCES" notice while non-zero;
    /// never auto-opens a modal. Cleared by a clean palette refresh.
    pub(super) xref_missing: usize,
    /// Sentinel "Welcome / Start" tab. Always at index 0 when present.
    /// Cannot be closed; the viewport area renders a welcome page instead
    /// of the model-space shader. The scene is still constructed so the
    /// rest of the code can treat it as a normal tab when reading.
    pub(super) is_start: bool,
    /// Interactive PAN mode (the PAN command / tool). While active, a left-
    /// button drag pans the view instead of selecting — the only pan path on a
    /// device with no middle mouse button (a trackpad / web client). Exited
    /// with Esc or by starting another command.
    pub(super) pan_mode: bool,
    /// Interactive 3-D orbit mode. While active, a left-button drag follows
    /// the same camera-orbit path as Shift + middle-button drag.
    pub(super) orbit_mode: bool,
    /// Interactive ZOOM Dynamic mode. A left drag pans horizontally and zooms
    /// vertically until Escape or another command ends the mode.
    pub(super) zoom_dynamic_mode: bool,
    /// Per-plugin document state (`plugin::BuiltinPlugin` manifest id → state).
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(super) plugin_state: HashMap<&'static str, Box<dyn Any + Send + Sync>>,
    pub(super) suspended_cmd: Option<Box<dyn CadCommand>>,
    /// Older suspended parents, with the nearest parent last. `suspended_cmd`
    /// remains the immediate parent of the active command.
    pub(super) suspended_cmd_stack: Vec<(Box<dyn CadCommand>, bool)>,
    pub(super) suspended_cmd_transparent: bool,
    /// `suspended_cmd` was parked by a transparent command (`'ZOOM`) and is
    /// restored as soon as the transparent one ends.
    pub(super) transparent_resume: bool,
    /// The LAYER option menu is open (a bare `LAYER`). An option answered at its
    /// step prompt then returns to the menu, as AutoCAD's -LAYER does; only
    /// Enter at the menu ends the command. Cleared when the command ends.
    pub(super) layer_menu_session: bool,
    /// Model-space corners of the last crossing window drawn with no command
    /// running: STRETCH on that selection stretches through it (#1068).
    pub(super) last_crossing_window: Option<([f64; 2], [f64; 2])>,
}

impl DocumentTab {
    /// The editing time of the session so far.
    pub(super) fn session_elapsed(&self) -> std::time::Duration {
        self.opened_at.elapsed() + self.session_offset
    }

    /// Starts a new session now and drops any back-dated time.
    pub(super) fn restart_session(&mut self) {
        self.opened_at = std::time::Instant::now();
        self.session_offset = std::time::Duration::ZERO;
    }

    /// Records `world` as LASTPOINT. Called only where a command accepts a point.
    pub(super) fn set_lastpoint(&mut self, world: glam::DVec3) {
        self.lastpoint = world;
    }

    pub(super) fn rename_layer(&mut self, old_name: &str, new_name: &str) -> bool {
        let active = normalize_name(&self.active_layer) == normalize_name(old_name);
        if !self.scene.rename_layer(old_name, new_name) {
            return false;
        }
        if active {
            self.active_layer = new_name.to_string();
        }
        self.dirty = true;
        true
    }

    pub(super) fn active_block_edit_session(&self) -> Option<&BlockEditSession> {
        self.active_block_edit
            .and_then(|index| self.block_edits.get(index))
    }

    pub(super) fn active_block_edit_session_mut(&mut self) -> Option<&mut BlockEditSession> {
        self.active_block_edit
            .and_then(|index| self.block_edits.get_mut(index))
    }

    /// The [`crate::scene::parametric_constraints::ParametricScope`] a new persistent
    /// constraint should attach to right now — whatever's actually being
    /// edited: the open block definition if a BEDIT session is active, model
    /// space otherwise.
    pub(super) fn current_parametric_scope(
        &self,
    ) -> crate::scene::parametric_constraints::ParametricScope {
        match self.active_block_edit_session() {
            Some(session) => {
                crate::scene::parametric_constraints::ParametricScope::Block(session.br_handle)
            }
            None => crate::scene::parametric_constraints::ParametricScope::ModelSpace,
        }
    }

    /// The active WCS↔UCS converter for this tab — identity when no UCS is set.
    /// Every consumer that needs UCS-relative coordinates goes through this.
    pub(super) fn ucs_xform(&self) -> super::helpers::UcsXform {
        super::helpers::UcsXform::from_active(self.active_ucs.as_ref())
    }

    /// World-space UCS origin in full f64 precision (stored f64 in the header /
    /// viewport). Used to anchor the UCS icon and as the cursor-pick plane point
    /// — `UcsXform`'s origin is f32 and would quantize the anchor at UTM scale.
    pub(super) fn ucs_origin_world(&self) -> glam::DVec3 {
        self.active_ucs
            .as_ref()
            .map(|u| glam::dvec3(u.origin.x, u.origin.y, u.origin.z))
            .unwrap_or(glam::DVec3::ZERO)
    }

    /// True when the active pane has a drawing coordinate plane.
    pub(super) fn editing_model_space(&self) -> bool {
        self.scene.current_layout == "Model"
            || self.scene.active_viewport.is_some()
            || self.active_ucs.is_some()
    }

    /// The document's saved model-space UCS (header), as a `Ucs`. `None` when it
    /// is identity (plain WCS).
    pub(super) fn model_ucs_from_header(&self) -> Option<Ucs> {
        let h = &self.scene.document.header;
        let mut u = if h.model_space_ucs_name.is_empty() {
            Ucs::new("*ACTIVE*")
        } else {
            self.scene
                .document
                .ucss
                .get(&h.model_space_ucs_name)
                .cloned()
                .unwrap_or_else(|| Ucs::new(h.model_space_ucs_name.clone()))
        };
        u.origin = h.model_space_ucs_origin;
        u.x_axis = h.model_space_ucs_x_axis;
        u.y_axis = h.model_space_ucs_y_axis;
        if h.model_space_ucs_name.is_empty() && super::helpers::UcsXform::from_ucs(&u).is_identity()
        {
            None
        } else {
            Some(u)
        }
    }

    /// A floating viewport's own per-viewport UCS, if it has one set. `None`
    /// when the viewport uses world coordinates or the handle is not a viewport.
    pub(super) fn ucs_from_viewport(&self, h: Handle) -> Option<Ucs> {
        let vp = match self.scene.document.get_entity(h) {
            Some(codec::EntityType::Viewport(vp)) => vp,
            _ => return None,
        };
        if !vp.ucs_per_viewport {
            return None;
        }
        let mut u = if vp.ucs_handle.is_null() {
            Ucs::new("*VPUCS*")
        } else {
            self.scene
                .document
                .ucss
                .iter()
                .find(|ucs| ucs.handle == vp.ucs_handle)
                .cloned()
                .unwrap_or_else(|| Ucs::new("*VPUCS*"))
        };
        u.origin = vp.ucs_origin;
        u.x_axis = vp.ucs_x_axis;
        u.y_axis = vp.ucs_y_axis;
        if vp.ucs_handle.is_null() && super::helpers::UcsXform::from_ucs(&u).is_identity() {
            None
        } else {
            Some(u)
        }
    }

    pub(super) fn ucs_from_layout(&self) -> Option<Ucs> {
        let layout = self.scene.document.objects.values().find_map(|object| {
            let codec::objects::ObjectType::Layout(layout) = object else {
                return None;
            };
            (layout.name == self.scene.current_layout).then_some(layout)
        })?;
        let mut ucs = self
            .scene
            .document
            .ucss
            .iter()
            .find(|ucs| ucs.handle == layout.named_ucs)
            .cloned()
            .unwrap_or_else(|| Ucs::new("*PAPERUCS*"));
        ucs.origin = codec::types::Vector3::new(
            layout.ucs_origin.0,
            layout.ucs_origin.1,
            layout.ucs_origin.2,
        );
        ucs.x_axis = codec::types::Vector3::new(
            layout.ucs_x_axis.0,
            layout.ucs_x_axis.1,
            layout.ucs_x_axis.2,
        );
        ucs.y_axis = codec::types::Vector3::new(
            layout.ucs_y_axis.0,
            layout.ucs_y_axis.1,
            layout.ucs_y_axis.2,
        );
        ucs.elevation = layout.elevation;
        ucs.ortho_type = layout.ucs_ortho_type;
        ucs.named_ucs_handle = layout.named_ucs;
        ucs.base_ucs_handle = layout.base_ucs;
        let is_world = layout.named_ucs.is_null()
            && layout.base_ucs.is_null()
            && layout.ucs_ortho_type == 0
            && layout.elevation.abs() <= f64::EPSILON
            && super::helpers::UcsXform::from_ucs(&ucs).is_identity();
        (!is_world).then_some(ucs)
    }

    /// Set `active_ucs` to the UCS of the *current pane*: the entered viewport's
    /// own per-viewport UCS, the model header UCS, or the layout UCS. Keeps the
    /// ViewCube in lock-step. Call on every pane
    /// change (enter/exit viewport, layout / tab switch, load) so one field
    /// drives all UCS-aware systems regardless of where editing happens.
    pub(super) fn refresh_active_ucs(&mut self) {
        self.active_ucs = if let Some(session) = self.active_block_edit_session() {
            session.editor_ucs.clone()
        } else if let Some(h) = self.scene.active_viewport {
            self.ucs_from_viewport(h)
        } else if self.scene.current_layout == "Model" {
            self.model_ucs_from_header()
        } else {
            self.ucs_from_layout()
        };
        if self.active_block_edit.is_none()
            && self.scene.active_viewport.is_none()
            && self.scene.current_layout != "Model"
        {
            self.sync_paper_ucs_header();
        }
        self.sync_ucs_to_scene();
    }

    fn sync_paper_ucs_header(&mut self) {
        use codec::types::Vector3;
        let header = &mut self.scene.document.header;
        match &self.active_ucs {
            Some(ucs) => {
                header.paper_space_ucs_origin = ucs.origin;
                header.paper_space_ucs_x_axis = ucs.x_axis;
                header.paper_space_ucs_y_axis = ucs.y_axis;
                header.paper_elevation = ucs.elevation;
                header.paper_space_ucs_name = if (ucs.named_ucs_handle.is_valid()
                    || ucs.handle.is_valid())
                    && !ucs.name.starts_with('*')
                {
                    ucs.name.clone()
                } else {
                    String::new()
                };
                header.paper_ucs_ortho_ref = ucs.base_ucs_handle;
                header.paper_ucs_ortho_view = ucs.ortho_type;
            }
            None => {
                header.paper_space_ucs_origin = Vector3::ZERO;
                header.paper_space_ucs_x_axis = Vector3::UNIT_X;
                header.paper_space_ucs_y_axis = Vector3::UNIT_Y;
                header.paper_elevation = 0.0;
                header.paper_space_ucs_name.clear();
                header.paper_ucs_ortho_ref = Handle::NULL;
                header.paper_ucs_ortho_view = 0;
            }
        }
    }

    /// Persist `active_ucs` back to its pane's storage so it round-trips: the
    /// entered viewport's per-viewport UCS fields, or the document header's
    /// model-space UCS in the Model tab, or the layout UCS. Call after a change.
    pub(super) fn persist_active_ucs(&mut self) {
        use codec::types::Vector3;
        if let Some(index) = self.active_block_edit {
            let active_ucs = self.active_ucs.clone();
            if let Some(session) = self.block_edits.get_mut(index) {
                session.editor_ucs = active_ucs;
            }
        } else if let Some(h) = self.scene.active_viewport {
            let (o, x, y, handle, per) = match &self.active_ucs {
                Some(u) => (u.origin, u.x_axis, u.y_axis, u.handle, true),
                None => (
                    Vector3::ZERO,
                    Vector3::UNIT_X,
                    Vector3::UNIT_Y,
                    Handle::NULL,
                    false,
                ),
            };
            if let Some(codec::EntityType::Viewport(vp)) = self.scene.document.get_entity_mut(h)
            {
                vp.ucs_origin = o;
                vp.ucs_x_axis = x;
                vp.ucs_y_axis = y;
                vp.ucs_handle = handle;
                vp.ucs_per_viewport = per;
            }
        } else if self.scene.current_layout == "Model" {
            let h = &mut self.scene.document.header;
            match &self.active_ucs {
                Some(u) => {
                    h.model_space_ucs_origin = u.origin;
                    h.model_space_ucs_x_axis = u.x_axis;
                    h.model_space_ucs_y_axis = u.y_axis;
                    h.model_space_ucs_name = u.name.clone();
                }
                None => {
                    h.model_space_ucs_origin = Vector3::ZERO;
                    h.model_space_ucs_x_axis = Vector3::UNIT_X;
                    h.model_space_ucs_y_axis = Vector3::UNIT_Y;
                    h.model_space_ucs_name.clear();
                }
            }
        } else {
            let (origin, x_axis, y_axis, elevation, ortho, named, base) = match &self.active_ucs {
                Some(ucs) => (
                    ucs.origin,
                    ucs.x_axis,
                    ucs.y_axis,
                    ucs.elevation,
                    ucs.ortho_type,
                    if ucs.named_ucs_handle.is_valid() {
                        ucs.named_ucs_handle
                    } else {
                        ucs.handle
                    },
                    ucs.base_ucs_handle,
                ),
                None => (
                    Vector3::ZERO,
                    Vector3::UNIT_X,
                    Vector3::UNIT_Y,
                    0.0,
                    0,
                    Handle::NULL,
                    Handle::NULL,
                ),
            };
            for object in self.scene.document.objects.values_mut() {
                let codec::objects::ObjectType::Layout(layout) = object else {
                    continue;
                };
                if layout.name == self.scene.current_layout {
                    layout.ucs_origin = (origin.x, origin.y, origin.z);
                    layout.ucs_x_axis = (x_axis.x, x_axis.y, x_axis.z);
                    layout.ucs_y_axis = (y_axis.x, y_axis.y, y_axis.z);
                    layout.elevation = elevation;
                    layout.ucs_ortho_type = ortho;
                    layout.named_ucs = named;
                    layout.base_ucs = base;
                    break;
                }
            }
            self.sync_paper_ucs_header();
        }
    }

    /// Adopt the active pane's UCS on load (the file's saved model-space UCS in
    /// the Model tab). Thin wrapper over [`refresh_active_ucs`] kept for the
    /// load call sites.
    pub(super) fn adopt_active_ucs_from_header(&mut self) {
        self.refresh_active_ucs();
    }

    /// Push the active UCS rotation into the scene so the ViewCube composes with
    /// it. Call after any change to `active_ucs`.
    pub(super) fn sync_ucs_to_scene(&mut self) {
        self.scene.viewcube_ucs = self.ucs_xform().rotation_mat();
    }

    /// Grid origin (world, f64) and UCS axes for grid snap and the grid overlay.
    /// The origin is not narrowed: at UTM scale an f32 origin moves the lattice
    /// by a quarter of a metre. Origin at zero and world axes outside model space.
    pub(super) fn ucs_grid_basis(&self) -> (glam::DVec3, (glam::DVec3, glam::DVec3, glam::DVec3)) {
        if !self.editing_model_space() {
            return (glam::DVec3::ZERO, (glam::DVec3::X, glam::DVec3::Y, glam::DVec3::Z));
        }
        let xf = self.ucs_xform();
        let (origin, x, y, z) = xf.axes();
        (origin, (x, y, z))
    }

    pub(super) fn new_drawing(n: usize) -> Self {
        let mut scene = Scene::new();
        scene.populate_new_drawing_defaults();
        Self {
            id: NEXT_DOCUMENT_TAB_ID.fetch_add(1, Ordering::Relaxed),
            scene,
            current_path: None,
            opened_at: std::time::Instant::now(),
            session_offset: std::time::Duration::ZERO,
            #[cfg(not(target_arch = "wasm32"))]
            edit_lease: None,
            #[cfg(not(target_arch = "wasm32"))]
            edit_lock_conflict: false,
            #[cfg(not(target_arch = "wasm32"))]
            disk_fingerprint: None,
            dirty: false,
            oops_cache: Vec::new(),
            oops_groups: Vec::new(),
            oops_objects: Vec::new(),
            recovery_save_as_required: false,
            edit_revision: 0,
            thumbnail_cache: Arc::new(Mutex::new(None)),
            tab_title: format!("Drawing{}", n),
            properties: PropertiesPanel::empty(),
            layers: LayerPanel::default(),
            layout_selection: Vec::new(),
            layout_anchor: None,
            active_cmd: None,
            pending_pause_tokens: None,
            last_cmd: None,
            last_draw_anchor: None,
            snap_result: None,
            beam_settings: Default::default(),
            slab_settings: Default::default(),
            wall_settings: Default::default(),
            column_settings: Default::default(),
            footing_settings: Default::default(),
            active_grip: None,
            selected_grips: vec![],
            selected_grip_handles: vec![],
            cont_anchor: None,
            props_asym_scale: rustc_hash::FxHashSet::default(),
            selected_group_grip_members: vec![],
            hot_grips: rustc_hash::FxHashSet::default(),
            grip_copy: false,
            grip_owns_history_group: false,
            grip_base_pending: false,
            grip_anchor: None,
            hot_grip_last: None,
            selected_handle: None,
            visibility_grip: None,
            wireframe: false,
            render_mode: codec::entities::ViewportRenderMode::Wireframe2D,
            visual_style: "Wireframe 2D".into(),
            last_cursor_world: glam::DVec3::ZERO,
            last_point_input: None,
            lastpoint: glam::DVec3::ZERO,
            point_preview: None,
            point_angle_override: None,
            dyn_coord_relative_explicit: false,
            last_cursor_screen: iced::Point::ORIGIN,
            last_point_screen: None,
            dyn_fields: Vec::new(),
            dyn_guide: crate::command::DynGuide::Polar,
            dyn_anchor: None,
            dyn_ref: None,
            dyn_ref_screen: None,
            dyn_active: 0,
            history: HistoryState::default(),
            active_layer: "0".to_string(),
            hatch_session_origin: None,
            layer_isolation: None,
            layer_isolation_lock: true,
            layfrz_vp_freeze: true,
            text_justification: (
                codec::entities::TextHorizontalAlignment::Left,
                codec::entities::TextVerticalAlignment::Baseline,
            ),
            graph: Default::default(),
            active_ucs: None,
            sketch_session: None,
            sketch_count: 0,
            bg_color: None,
            paper_bg_color: None,
            refedit_session: None,
            count: None,
            block_edits: Vec::new(),
            active_block_edit: None,
            block_test: None,
            active_mleader_style: "Standard".to_string(),
            last_synced_camera_gen: 0,
            xref_unloaded: crate::io::xref_model::UnloadSet::default(),
            xref_relative_on_save: rustc_hash::FxHashSet::default(),
            xref_stat_cache: crate::io::xref_model::RefStatCache::default(),
            xref_missing: 0,
            is_start: false,
            pan_mode: false,
            orbit_mode: false,
            zoom_dynamic_mode: false,
            plugin_state: HashMap::new(),
            suspended_cmd: None,
            suspended_cmd_stack: Vec::new(),
            suspended_cmd_transparent: false,
            transparent_resume: false,
            layer_menu_session: false,
            last_crossing_window: None,
        }
    }

    /// Welcome / Start tab. Carries a dummy Scene so the rest of the app
    /// can read tab state uniformly; the viewport renderer detects
    /// `is_start` and shows a welcome page instead.
    pub(super) fn new_start() -> Self {
        let mut t = Self::new_drawing(0);
        t.tab_title = "Start".to_string();
        t.is_start = true;
        t
    }

    pub(super) fn tab_display_name(&self) -> String {
        match &self.current_path {
            Some(p) => p
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string(),
            None => {
                if self.is_start {
                    t!("Start").into_owned()
                } else {
                    self.tab_title.clone()
                }
            }
        }
    }
}

/// Fixed bytes a step charges for each entity image it holds (the entry and its
/// handle); the image's own payload is charged on top, by [`entity_payload_bytes`].
const ENTITY_IMAGE_BYTES: usize = 512;

/// The sum of byte counts, saturating.
fn sum(counts: impl Iterator<Item = usize>) -> usize {
    counts.fold(0, usize::saturating_add)
}

/// Bytes of the elements of a list, each at its own size. Heap data an element
/// owns is counted by its family's function.
fn items<T>(elements: &[T]) -> usize {
    elements.len().saturating_mul(std::mem::size_of::<T>())
}

fn text(value: &str) -> usize {
    value.len()
}

/// Control points, fit points and knots of a spline.
fn spline_payload(spline: &codec::entities::Spline) -> usize {
    items(&spline.control_points)
        .saturating_add(items(&spline.fit_points))
        .saturating_add(items(&spline.knots))
        .saturating_add(items(&spline.weights))
}

/// The ACIS text and binary data and material bindings of a modeler solid.
fn acis_payload(data: &codec::entities::AcisData) -> usize {
    text(&data.sat_data)
        .saturating_add(data.sab_data.len())
        .saturating_add(items(&data.materials))
}

/// A modeler solid's ACIS data, its wire points, and those of each silhouette.
fn modeler_payload(
    acis: &codec::entities::AcisData,
    wires: &[codec::entities::Wire],
    silhouettes: &[codec::entities::Silhouette],
) -> usize {
    acis_payload(acis)
        .saturating_add(sum(wires.iter().map(|wire| items(&wire.points))))
        .saturating_add(items(silhouettes))
        .saturating_add(sum(silhouettes
            .iter()
            .flat_map(|silhouette| silhouette.wires.iter())
            .map(|wire| items(&wire.points))))
}

/// A hatch boundary edge's own point lists; a line or arc holds none.
fn boundary_edge_payload(edge: &codec::entities::BoundaryEdge) -> usize {
    use codec::entities::BoundaryEdge;
    match edge {
        BoundaryEdge::Line(_) | BoundaryEdge::CircularArc(_) | BoundaryEdge::EllipticArc(_) => 0,
        BoundaryEdge::Spline(spline) => items(&spline.control_points)
            .saturating_add(items(&spline.fit_points))
            .saturating_add(items(&spline.knots)),
        BoundaryEdge::Polyline(polyline) => items(&polyline.vertices),
    }
}

/// Hatch loops (both boundary and invalid loops), seed points and the pattern
/// and gradient names and lists. The loop edges and their point lists are counted
/// one by one, so a loop with many edges costs its edges.
fn hatch_payload(hatch: &codec::entities::Hatch) -> usize {
    let loops = hatch
        .paths
        .iter()
        .chain(hatch.mpolygon_invalid_loops.iter());
    sum(loops.map(|path| {
        items(&path.edges)
            .saturating_add(items(&path.boundary_handles))
            .saturating_add(sum(path.edges.iter().map(boundary_edge_payload)))
    }))
    .saturating_add(items(&hatch.seed_points))
    .saturating_add(text(&hatch.pattern.name))
    .saturating_add(text(&hatch.pattern.description))
    .saturating_add(sum(hatch
        .pattern
        .lines
        .iter()
        .map(|line| items(&line.dash_lengths))))
    .saturating_add(items(&hatch.gradient_color.colors))
    .saturating_add(text(&hatch.gradient_color.name))
}

/// The text of a dimension: its measurement, override, style and block names.
fn dimension_payload(dimension: &codec::entities::Dimension) -> usize {
    let base = dimension.base();
    text(&base.text)
        .saturating_add(base.user_text.as_deref().map_or(0, text))
        .saturating_add(text(&base.style_name))
        .saturating_add(text(&base.block_name))
}

/// The tag, value and style of a block attribute.
fn attribute_payload(attribute: &codec::entities::AttributeEntity) -> usize {
    text(&attribute.tag)
        .saturating_add(text(&attribute.value))
        .saturating_add(text(&attribute.text_style))
}

/// A definition's prompt and default text, and its embedded text if any.
fn attribute_definition_payload(definition: &codec::entities::AttributeDefinition) -> usize {
    text(&definition.tag)
        .saturating_add(text(&definition.prompt))
        .saturating_add(text(&definition.default_value))
        .saturating_add(text(&definition.text_style))
        .saturating_add(definition.embedded_mtext.as_deref().map_or(0, |mtext| {
            text(&mtext.value).saturating_add(text(&mtext.style))
        }))
}

/// A table's block name, and every row's cells with their contents: each
/// cell's tooltip, each content's style name and cell value text and binary data.
fn table_payload(table: &codec::entities::Table) -> usize {
    text(&table.block_name)
        .saturating_add(items(&table.rows))
        .saturating_add(sum(table.rows.iter().map(|row| {
            items(&row.cells).saturating_add(sum(row.cells.iter().map(|cell| {
                text(&cell.tooltip)
                    .saturating_add(items(&cell.contents))
                    .saturating_add(sum(cell.contents.iter().map(|content| {
                        text(&content.text_style_name)
                            .saturating_add(text(&content.value.text))
                            .saturating_add(text(&content.value.format))
                            .saturating_add(text(&content.value.formatted_value))
                            .saturating_add(items(&content.value.binary_value))
                    })))
            })))
        })))
}

/// Recursive payload of a structured-storage tree: names, and the records of
/// the binary streams. Decoded property-set and VBA streams are charged their
/// name only.
fn compound_payload(storage: &codec::compound_file::CompoundStorage) -> usize {
    use codec::compound_file::{CompoundEntry, CompoundStreamContent};
    text(&storage.name).saturating_add(sum(storage.entries.iter().map(|entry| match entry {
        CompoundEntry::Storage(child) => compound_payload(child),
        CompoundEntry::Stream(stream) => {
            text(&stream.name).saturating_add(match &stream.content {
                CompoundStreamContent::Binary(records) => {
                    sum(records.iter().map(|record| items(&record.data)))
                }
                CompoundStreamContent::PropertySet(_)
                | CompoundStreamContent::VbaDirectory(_)
                | CompoundStreamContent::VbaModule(_) => 0,
            })
        }
    })))
}

/// A multileader's roots, each with its breaks and leader lines (their points,
/// breaks and per-segment break data), the content text and the column sizes.
fn multileader_context_payload(context: &codec::entities::MultiLeaderAnnotContext) -> usize {
    items(&context.leader_roots)
        .saturating_add(sum(context.leader_roots.iter().map(|root| {
            items(&root.break_points).saturating_add(sum(root.lines.iter().map(|line| {
                items(&line.points)
                    .saturating_add(items(&line.break_points))
                    .saturating_add(items(&line.break_infos))
                    .saturating_add(sum(line
                        .break_infos
                        .iter()
                        .map(|info| items(&info.break_points))))
            })))
        })))
        .saturating_add(text(&context.text_string))
        .saturating_add(items(&context.column_sizes))
}

/// An OLE frame's source name, its wrapper records and its structured storage.
fn ole_payload(frame: &codec::entities::Ole2Frame) -> usize {
    let storage = &frame.storage;
    text(&frame.source_application)
        .saturating_add(sum(storage
            .leading_records
            .iter()
            .chain(storage.trailing_records.iter())
            .map(|record| items(&record.data))))
        .saturating_add(
            storage
                .compound_file
                .as_ref()
                .map_or(0, |file| compound_payload(&file.root)),
        )
}

/// Heap bytes an entity image owns beyond its fixed-size struct, by family. A
/// list is charged its length at its element's size, so a long polyline or
/// spline costs its vertices. Exhaustive over `EntityType`: a new variant must
/// say how its payload is counted. Two families keep their payload outside the
/// counted lists: an extended entity's typed data (its variants hold their own
/// records) and the parts of a multileader that are not point lists.
fn entity_payload_bytes(entity: &codec::EntityType) -> usize {
    use codec::EntityType;
    match entity {
        EntityType::Point(_)
        | EntityType::Line(_)
        | EntityType::Circle(_)
        | EntityType::Arc(_)
        | EntityType::Ellipse(_)
        | EntityType::Solid(_)
        | EntityType::Face3D(_)
        | EntityType::Ray(_)
        | EntityType::XLine(_)
        | EntityType::BlockEnd(_)
        | EntityType::Seqend(_)
        | EntityType::ViewBorder(_)
        | EntityType::Extended(_) => 0,
        EntityType::Polyline(polyline) => items(&polyline.vertices),
        EntityType::Polyline2D(polyline) => items(&polyline.vertices),
        EntityType::Polyline3D(polyline) => items(&polyline.vertices),
        EntityType::LwPolyline(polyline) => items(&polyline.vertices),
        EntityType::Text(text_entity) => {
            text(&text_entity.value).saturating_add(text(&text_entity.style))
        }
        EntityType::MText(mtext) => text(&mtext.value).saturating_add(text(&mtext.style)),
        EntityType::Spline(spline) => spline_payload(spline),
        EntityType::Helix(helix) => spline_payload(&helix.spline),
        EntityType::Dimension(dimension) => dimension_payload(dimension),
        EntityType::Hatch(hatch) => hatch_payload(hatch),
        EntityType::Insert(insert) => text(&insert.block_name)
            .saturating_add(sum(insert.attributes.iter().map(attribute_payload))),
        EntityType::Block(block) => text(&block.name)
            .saturating_add(text(&block.description))
            .saturating_add(text(&block.xref_path)),
        EntityType::AttributeDefinition(definition) => attribute_definition_payload(definition),
        EntityType::AttributeEntity(attribute) => attribute_payload(attribute),
        EntityType::Viewport(viewport) => {
            items(&viewport.frozen_layers).saturating_add(text(&viewport.style_sheet))
        }
        EntityType::Leader(leader) => {
            items(&leader.vertices).saturating_add(text(&leader.dimension_style))
        }
        EntityType::MultiLeader(multileader) => {
            multileader_context_payload(&multileader.context)
                .saturating_add(sum(multileader
                    .block_attributes
                    .iter()
                    .map(|attribute| text(&attribute.text))))
                .saturating_add(items(&multileader.block_attributes))
                .saturating_add(items(&multileader.arrowhead_overrides))
        }
        EntityType::MLine(mline) => items(&mline.vertices)
            .saturating_add(sum(mline.vertices.iter().map(|vertex| {
                items(&vertex.segments).saturating_add(sum(vertex.segments.iter().map(
                    |segment| {
                        items(&segment.parameters)
                            .saturating_add(items(&segment.area_fill_parameters))
                    },
                )))
            })))
            .saturating_add(text(&mline.style_name)),
        EntityType::Mesh(mesh) => items(&mesh.vertices)
            .saturating_add(items(&mesh.faces))
            .saturating_add(items(&mesh.edges))
            .saturating_add(sum(mesh.faces.iter().map(|face| items(&face.vertices)))),
        EntityType::RasterImage(image) => {
            items(&image.clip_boundary.vertices).saturating_add(text(&image.file_path))
        }
        EntityType::Solid3D(solid) => text(&solid.uid).saturating_add(modeler_payload(
            &solid.acis_data,
            &solid.wires,
            &solid.silhouettes,
        )),
        EntityType::Region(region) => text(&region.uid).saturating_add(modeler_payload(
            &region.acis_data,
            &region.wires,
            &region.silhouettes,
        )),
        EntityType::Body(body) => text(&body.uid).saturating_add(modeler_payload(
            &body.acis_data,
            &body.wires,
            &body.silhouettes,
        )),
        EntityType::Surface(surface) => {
            modeler_payload(&surface.acis_data, &surface.wires, &surface.silhouettes)
        }
        EntityType::Table(table) => table_payload(table),
        EntityType::Tolerance(tolerance) => {
            text(&tolerance.text).saturating_add(text(&tolerance.dimension_style_name))
        }
        EntityType::PolyfaceMesh(mesh) => items(&mesh.vertices).saturating_add(items(&mesh.faces)),
        EntityType::Wipeout(wipeout) => items(&wipeout.clip_boundary_vertices),
        EntityType::Shape(shape) => text(&shape.shape_name).saturating_add(text(&shape.style_name)),
        EntityType::Underlay(underlay) => items(&underlay.clip_boundary_vertices),
        EntityType::Ole2Frame(frame) => ole_payload(frame),
        EntityType::PolygonMesh(mesh) => items(&mesh.vertices),
        EntityType::Light(light) => text(&light.name),
        EntityType::SectionSymbol(symbol) => items(&symbol.points)
            .saturating_add(text(&symbol.label))
            .saturating_add(sum(symbol.points.iter().map(|point| text(&point.label)))),
        EntityType::Unknown(unknown) => text(&unknown.dxf_name)
            .saturating_add(unknown.raw_dwg_data.as_deref().map_or(0, <[u8]>::len))
            .saturating_add(unknown.raw_dxf_codes.as_deref().map_or(0, |codes| {
                sum(codes.iter().map(|(_, value)| text(value)))
            })),
    }
}

/// One undo/redo entry. Every edit is represented as a first-touch entity delta
/// plus an optional structure-only document image, so history never clones the
/// full entity store.
#[derive(Clone)]
pub(super) enum HistorySnapshot {
    // Boxed: `DeltaSnapshot` grew past the other variants once
    // `parametric_constraints` (ERASE-undo fix) was added, and every undo/redo
    // stack slot costs as much as this enum's largest variant regardless of
    // which one it actually holds.
    Delta(Box<DeltaSnapshot>),
    ObjectVisibility(ObjectVisibilitySnapshot),
    /// A BEgin…End group: its entries, oldest first. UNDO and MREDO take it as
    /// one step when Auto is off, and refuse at its edge when Auto is on.
    Group(Vec<HistorySnapshot>),
}

impl HistorySnapshot {
    pub(super) fn label(&self) -> &str {
        match self {
            HistorySnapshot::Delta(d) => &d.label,
            HistorySnapshot::ObjectVisibility(v) => &v.label,
            HistorySnapshot::Group(_) => "GROUP",
        }
    }

    /// Approximate retained history memory. Entity images are shared through
    /// `Arc`; the estimate conservatively budgets their payloads and optional
    /// structure state to keep pathological histories bounded.
    pub(super) fn estimated_bytes(&self) -> usize {
        match self {
            HistorySnapshot::Delta(d) => d
                .entities
                .iter()
                .fold(0usize, |sum, (_, before, after)| {
                    sum.saturating_add(ENTITY_IMAGE_BYTES)
                        .saturating_add(before.as_deref().map_or(0, entity_payload_bytes))
                        .saturating_add(after.as_deref().map_or(0, entity_payload_bytes))
                })
                .saturating_add(
                    d.structure
                        .as_ref()
                        .map_or(0, StructureSnapshot::estimated_bytes),
                )
                .saturating_add(d.selected_before.len().saturating_mul(16))
                .saturating_add(d.selected_after.len().saturating_mul(16))
                .saturating_add(d.active_layer.as_ref().map_or(0, |(before, after)| {
                    before.len().saturating_add(after.len())
                }))
                .saturating_add(
                    d.parametric_constraints
                        .iter()
                        .map(|entry| {
                            entry
                                .before
                                .constraints
                                .len()
                                .saturating_add(entry.after.constraints.len())
                        })
                        .sum::<usize>()
                        .saturating_mul(96),
                )
                .saturating_add(d.named_parameters.as_ref().map_or(0, |(before, after)| {
                    before.len().saturating_add(after.len()).saturating_mul(128)
                }))
                .saturating_add(d.label.len()),
            HistorySnapshot::ObjectVisibility(v) => v
                .before
                .hidden
                .len()
                .saturating_add(v.before.keep.as_ref().map_or(0, rustc_hash::FxHashSet::len))
                .saturating_add(v.after.hidden.len())
                .saturating_add(v.after.keep.as_ref().map_or(0, rustc_hash::FxHashSet::len))
                .saturating_add(v.selected_before.len())
                .saturating_add(v.selected_after.len())
                .saturating_mul(16)
                .saturating_add(v.label.len()),
            HistorySnapshot::Group(members) => members
                .iter()
                .map(HistorySnapshot::estimated_bytes)
                .sum::<usize>(),
        }
    }
}

/// Symmetric undo/redo image for session-only object visibility. It contains
/// no document entity data and therefore can never make isolation serializable.
#[derive(Clone)]
pub(super) struct ObjectVisibilitySnapshot {
    pub(super) before: ObjectIsolationState,
    pub(super) after: ObjectIsolationState,
    pub(super) selected_before: Vec<Handle>,
    pub(super) selected_after: Vec<Handle>,
    pub(super) label: String,
}

/// A transactional undo entry: for each touched handle, its before-image and
/// after-image (`None` = the entity was absent on that side, i.e. an add or an
/// erase). Symmetric — undo applies the before side, redo the after side — so
/// one delta moves between the undo and redo stacks without re-capturing. The
/// Optional structure state covers layers, objects, blocks and tables without
/// cloning the flat entity store.
#[derive(Clone)]
pub(super) struct DeltaSnapshot {
    pub(super) entities: Vec<(Handle, Option<Arc<EntityType>>, Option<Arc<EntityType>>)>,
    pub(super) current_layout_before: String,
    pub(super) current_layout_after: String,
    pub(super) selected_before: Vec<Handle>,
    pub(super) selected_after: Vec<Handle>,
    pub(super) dirty_before: bool,
    pub(super) dirty_after: bool,
    pub(super) active_layer: Option<(String, String)>,
    /// Opposite non-entity document state. `apply_delta_state` swaps this with
    /// the live structure, so the same allocation shuttles between undo/redo.
    pub(super) structure: Option<StructureSnapshot>,
    /// Parametric-constraint scopes this same command changed alongside its
    /// entities (e.g. ERASE removing a constraint set's touched constraints)
    /// — `parametric_constraints` lives on `Scene`, not in `document`/
    /// `document.objects`, so it needs its own channel here rather than
    /// riding along with `entities`/`structure`. Almost always empty.
    pub(super) parametric_constraints: Vec<ParametricConstraintsEntryDelta>,
    /// Drawing-wide parameter table changed by this transaction.
    pub(super) named_parameters: Option<(
        crate::scene::named_parameters::ParameterTable,
        crate::scene::named_parameters::ParameterTable,
    )>,
    pub(super) label: String,
}

#[derive(Clone)]
pub(super) enum StructureSnapshot {
    /// Compatibility fallback for genuinely broad structural commands.
    Full(CadDocument),
    /// Exact layer-table entries touched by one command.
    Layers(Vec<TableEntryDelta<codec::tables::Layer>>),
    /// Exact text-style entries touched by one command.
    TextStyles(Vec<TableEntryDelta<codec::tables::TextStyle>>),
    /// Exact dimension-style entries touched by one command.
    DimStyles(Vec<TableEntryDelta<codec::tables::DimStyle>>),
    /// Exact object-map entries touched by one command. This supports commands
    /// such as groups/dictionaries without retaining every unrelated object.
    Objects(Vec<ObjectEntryDelta>),
    /// The bounded set of style tables, style objects, current-style pointers,
    /// and matching ribbon state touched by one Style Manager transaction.
    Styles {
        before: super::style_ops::StyleStateSnapshot,
        after: super::style_ops::StyleStateSnapshot,
        text_names: Vec<String>,
        dim_names: Vec<String>,
        object_handles: Vec<Handle>,
    },
    /// Exactly the keyed records one command changed, with both sides of each.
    /// Restoring it gives the same document a `Full` image would. Used for every
    /// structure change the keyed parts can express (the rest of the document is
    /// kept whole, as `Full`, only when it changed).
    Delta(Box<StructureDelta>),
}

/// The structure a command changed, entry by entry. Each side is kept in the
/// state it restores, so undo and redo both read the same record.
#[derive(Clone)]
pub(super) struct StructureDelta {
    /// Allocation counter before and after; restored exactly.
    pub(super) next_handle: Option<(u64, u64)>,
    /// `header.handle_seed` before and after.
    pub(super) handle_seed: Option<(u64, u64)>,
    pub(super) layers: TableChanges<TableEntryDelta<codec::tables::Layer>>,
    pub(super) line_types: TableChanges<TableEntryDelta<codec::tables::LineType>>,
    pub(super) text_styles: TableChanges<TableEntryDelta<codec::tables::TextStyle>>,
    pub(super) dim_styles: TableChanges<TableEntryDelta<codec::tables::DimStyle>>,
    pub(super) app_ids: TableChanges<TableEntryDelta<codec::tables::AppId>>,
    pub(super) block_records: TableChanges<BlockRecordChange>,
    pub(super) objects: Vec<ObjectEntryDelta>,
}

/// The entries of one keyed table that changed, and the table's entry order when
/// keys were added, removed or moved (`None` when the order is unchanged).
#[derive(Clone)]
pub(super) struct TableChanges<E> {
    pub(super) entries: Vec<E>,
    /// Entry names in table order before and after.
    pub(super) order: Option<(Vec<String>, Vec<String>)>,
}

/// A block record that changed. Both sides keep the record with its two handle
/// lists emptied; the lists are kept as `inserts` and `entities` changes.
#[derive(Clone)]
pub(super) struct BlockRecordChange {
    pub(super) name: String,
    pub(super) before: Option<codec::tables::BlockRecord>,
    pub(super) after: Option<codec::tables::BlockRecord>,
    /// `entity_handles`: the members of the block.
    pub(super) entities: HandleListChange,
    /// `insert_handles`: the INSERTs that reference the block.
    pub(super) inserts: HandleListChange,
}

/// How one handle list changed. A splice keeps only the slice that differs, so
/// one erased member of a 200k-entity model space costs one handle.
#[derive(Clone)]
pub(super) enum HandleListChange {
    /// The same list on both sides.
    Same,
    /// The record exists on one side only, so each side's whole list is kept.
    Whole {
        before: Vec<Handle>,
        after: Vec<Handle>,
    },
    /// The record exists on both sides. From `start`, the `before` slice gives
    /// way to the `after` slice.
    Splice {
        start: usize,
        before: Vec<Handle>,
        after: Vec<Handle>,
    },
}

impl StructureDelta {
    pub(super) fn estimated_bytes(&self) -> usize {
        let records = self.layers.entries.len()
            + self.line_types.entries.len()
            + self.text_styles.entries.len()
            + self.dim_styles.entries.len()
            + self.app_ids.entries.len()
            + self.block_records.entries.len();
        let handles: usize = self
            .block_records
            .entries
            .iter()
            .map(|change| change.entities.handle_count() + change.inserts.handle_count())
            .sum();
        records
            .saturating_mul(256)
            .saturating_add(self.objects.len().saturating_mul(384))
            .saturating_add(handles.saturating_mul(8))
            .saturating_add(32)
    }
}

impl HandleListChange {
    fn handle_count(&self) -> usize {
        match self {
            Self::Same => 0,
            Self::Whole { before, after } => before.len() + after.len(),
            Self::Splice { before, after, .. } => before.len() + after.len(),
        }
    }
}

impl StructureSnapshot {
    pub(super) fn estimated_bytes(&self) -> usize {
        match self {
            Self::Delta(delta) => delta.estimated_bytes(),
            Self::Full(doc) => {
                // Block membership lists are copied whole (one handle each), and
                // every table record and object is an allocation of its own.
                let members: usize = doc
                    .block_records
                    .iter()
                    .map(|record| record.entity_handles.len())
                    .sum();
                let records = doc.layers.len()
                    + doc.line_types.len()
                    + doc.text_styles.len()
                    + doc.dim_styles.len()
                    + doc.block_records.len();
                doc.objects
                    .len()
                    .saturating_mul(192)
                    .saturating_add(members.saturating_mul(8))
                    .saturating_add(records.saturating_mul(256))
            }
            Self::Layers(entries) => entries.len().saturating_mul(256),
            Self::TextStyles(entries) => entries.len().saturating_mul(320),
            Self::DimStyles(entries) => entries.len().saturating_mul(1024),
            Self::Objects(entries) => entries.len().saturating_mul(384),
            Self::Styles { before, after, .. } => before
                .estimated_bytes()
                .saturating_add(after.estimated_bytes()),
        }
    }

    /// Whether the change can touch anything, so the derived caches are rebuilt
    /// after it (a `Delta` is as broad as a `Full` image, it only stores less).
    pub(super) fn is_full(&self) -> bool {
        matches!(self, Self::Full(_) | Self::Delta(_))
    }
}

#[derive(Clone)]
pub(super) struct TableEntryDelta<T> {
    pub(super) name: String,
    pub(super) before: Option<T>,
    pub(super) after: Option<T>,
}

#[derive(Clone)]
pub(super) struct ObjectEntryDelta {
    pub(super) handle: Handle,
    pub(super) before: Option<codec::objects::ObjectType>,
    pub(super) after: Option<codec::objects::ObjectType>,
}

/// One parametric-constraint scope's before/after image within an entity delta.
/// This keeps constraint cleanup atomic with edits such as entity erasure.
#[derive(Clone)]
pub(super) struct ParametricConstraintsEntryDelta {
    pub(super) scope: crate::scene::parametric_constraints::ParametricScope,
    pub(super) before: crate::scene::parametric_constraints::ParametricConstraintSet,
    pub(super) after: crate::scene::parametric_constraints::ParametricConstraintSet,
}

#[derive(Default)]
pub(super) struct HistoryState {
    pub(super) undo_stack: Vec<HistorySnapshot>,
    pub(super) redo_stack: Vec<HistorySnapshot>,
    pub(super) pending: Option<PendingHistorySnapshot>,
    /// The UNDO Mark: how many entries the undo stack held when it was set.
    /// Back undoes down to it.
    pub(super) mark: Option<usize>,
    /// The BEgin that has no End yet: the undo stack length it began at.
    pub(super) group_open: Option<usize>,
    /// UNDO Auto is off. The default (on) refuses to undo through a group.
    pub(super) undo_auto_off: bool,
    /// Consecutive entity commits made by one active LINE or COPY run remain
    /// separate while the run is active so its U option can undo one segment
    /// or copy. The app history owner folds them into one entry when that
    /// run ends.
    pub(super) line_group: Option<LineHistoryGroup>,
    /// The memory-limit notice has been printed for this drawing's undo history.
    pub(super) memory_notice_given: bool,
    /// Where the drawing was last saved, as an undo position (see [`SavedPoint`]).
    pub(super) saved: SavedPoint,
    /// The undo stack length at the last REFEDIT Save that wrote an xref's file. Undo
    /// does not go back past it: it cannot restore the file, so the drawing would
    /// disagree with it.
    pub(super) xref_floor: usize,
}

/// The undo position the drawing was last saved at. The modified flag after an
/// UNDO or REDO follows from it: the drawing is modified exactly when the
/// position differs from the saved one.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(super) enum SavedPoint {
    /// No save has been recorded since the drawing opened. Each step's recorded
    /// modified flag stands, and the opened state is the one the flags describe.
    #[default]
    Open,
    /// The drawing was saved with the undo stack at this length.
    At(usize),
    /// The saved state is no longer on the undo or redo stack (a new edit
    /// replaced it, or the memory guard dropped it), so every reachable state
    /// differs from it.
    Unreachable,
}

pub(super) struct LineHistoryGroup {
    pub(super) command_key: usize,
    pub(super) start_undo_index: usize,
}

pub(super) struct PendingHistorySnapshot {
    pub(super) label: String,
    pub(super) current_layout: String,
    pub(super) active_layer: String,
    pub(super) selected_before: Vec<Handle>,
    pub(super) dirty_before: bool,
    pub(super) structure_before: CadDocument,
    pub(super) recorder: Arc<codec::document::EntityChangeRecorder>,
    /// Kept as an undo step even when nothing changed.
    pub(super) keep_empty: bool,
}
