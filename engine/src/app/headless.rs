//! The window-less app used by the AutoCAD drawing bridge.

use super::OpenCADStudio;
use crate::structural::style::{Element, HatchKind, StructStyle};
use codec::tables::TableEntry;
use codec::types::Color;
use codec::{CadDocument, EntityType};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Arc;

pub struct Headless {
    app: OpenCADStudio,
}

impl Headless {
    pub fn new() -> Self {
        let mut app = OpenCADStudio::new();
        app.tool_palette_file = None;
        app.config_hold_saves = true;
        app.savetime_min = 0;
        for tab in &mut app.tabs {
            tab.scene.skip_render_caches = true;
        }
        Self { app }
    }

    /// Loads a filtered DXF snapshot directly from memory without writing/reading a temporary file
    /// and without building unused GUI render caches.
    pub fn open_bytes(
        &mut self,
        path: &std::path::Path,
        bytes: Vec<u8>,
        convert_v1_mline_breaks: bool,
    ) -> Result<(), String> {
        let (doc, _) = crate::io::load_bytes_finalized_with_mline_conversion(
            path,
            bytes,
            convert_v1_mline_breaks,
        )
        .map_err(|e| format!("open: {e}"))?;
        let i = self.app.active_tab;
        self.app.tabs[i].scene.clear();
        self.app.tabs[i].scene.skip_render_caches = true;
        self.app.tabs[i].scene.document = doc;
        self.app.tabs[i].scene.bump_layout_epoch();
        self.app.tabs[i].scene.bump_scale_epoch();
        self.app.tabs[i].scene.bump_ucs_epoch();
        self.app.tabs[i].scene.load_named_parameters_from_document();
        self.app.tabs[i]
            .scene
            .load_parametric_constraints_from_document();
        self.app.tabs[i].scene.material_base_dir = path.parent().map(std::path::PathBuf::from);
        crate::app::style_ops::ensure_standard_styles(&mut self.app.tabs[i].scene.document);
        self.app.tabs[i].adopt_active_ucs_from_header();
        self.app.tabs[i].current_path = Some(path.to_path_buf());
        self.app.tabs[i].is_start = false;
        self.app.tabs[i].history = crate::app::document::HistoryState::default();
        self.app.tabs[i].edit_revision = self.app.tabs[i].edit_revision.wrapping_add(1);
        self.app.tabs[i].dirty = false;
        self.app.tabs[i].scene.rebuild_derived_caches();
        Ok(())
    }

    pub fn request(&mut self, mut req: Value) -> Value {
        if req.get("protocol").is_none() {
            return self.app.automation_op(&req.to_string());
        }
        let state = self.app.control_state();
        req["protocol"] = json!(1);
        req["document_id"] = state["document_id"].clone();
        req["client_id"] = json!("autocad");
        if let Some(object) = req.as_object_mut() {
            object.remove("revision");
        }
        if req.get("request_id").is_none() {
            req["request_id"] = json!(format!("req-{}", state["event_cursor"]));
        }
        let (reply, task) = self.app.control_request(req.clone());
        let driven = self.app.drive_headless_task(task);
        self.app.report_association_losses();
        if let Err(error) = driven {
            return json!({"ok":false,"status":"failed","error":error});
        }
        if matches!(reply["status"].as_str(), Some("accepted" | "running")) {
            self.app
                .control_request(json!({"op":"operation","request_id":req["request_id"]}))
                .0
        } else {
            reply
        }
    }

    pub fn document(&self) -> Option<&CadDocument> {
        let tab = &self.app.tabs[self.app.active_tab];
        (!tab.is_start).then_some(&tab.scene.document)
    }

    pub fn refresh_structural_dependents(
        &mut self,
        changes: &[(codec::Handle, crate::scene::ChangeKind)],
        before: Vec<(codec::Handle, Option<Arc<EntityType>>)>,
    ) -> Result<Vec<String>, String> {
        use crate::scene::ChangeKind;
        use crate::structural::{PieceKind, StructRecord};

        let scene = &mut self.app.tabs[self.app.active_tab].scene;
        scene.begin_undo_recording();
        for (handle, entity) in before {
            scene.record_undo_before(handle, entity);
        }
        let added: HashSet<_> = changes
            .iter()
            .filter(|(_, kind)| *kind == ChangeKind::Added)
            .map(|(handle, _)| *handle)
            .collect();
        // A pasted piece is regenerated with its element, except the label of a column, a column
        // group or a wall that was pasted with it: that label is the engineer's own, so the
        // copy keeps it (and is labelled), and a copy of the element alone has none.
        let pieces: Vec<_> = changes
            .iter()
            .filter_map(|(handle, kind)| {
                (*kind == ChangeKind::Added
                    && matches!(
                        StructRecord::read(&scene.document, *handle),
                        Ok(Some(StructRecord::Piece { part, parent }))
                            if !(matches!(part, PieceKind::ColumnMark | PieceKind::WallMark)
                                && added.contains(&parent))
                    ))
                .then_some(*handle)
            })
            .collect();
        let erased: HashSet<_> = scene
            .erase_regenerated_pieces(&pieces)
            .into_iter()
            .collect();
        let changes: Vec<_> = changes
            .iter()
            .map(|&(handle, kind)| {
                (
                    handle,
                    if erased.contains(&handle) {
                        ChangeKind::Removed
                    } else {
                        kind
                    },
                )
            })
            .collect();
        scene.refresh_structural_dependents(&changes);
        drop(scene.take_undo_recording());
        let notices = scene.take_structural_follow_notices();
        match scene.take_structural_follow_refusal() {
            Some(refusal) => Err(refusal),
            None => Ok(notices),
        }
    }

    pub fn convert_v1_mline_breaks(
        &mut self,
        handles: &HashSet<codec::Handle>,
    ) -> Result<(), String> {
        let tab = &mut self.app.tabs[self.app.active_tab];
        crate::structural::record::convert_v1_mline_breaks_where(
            &mut tab.scene.document,
            |handle| handles.contains(&handle),
        )
        .map_err(|error| error.to_string())?;
        tab.scene.bump_geometry();
        Ok(())
    }

    pub fn structure_panel(&self) -> Option<crate::modules::structure::ribbon::StructurePanel> {
        self.app.tabs[self.app.active_tab]
            .active_cmd
            .as_ref()
            .and_then(|command| command.structure_panel())
    }

    /// A structural ribbon field changed while a tool runs. This is the path ExtremeCAD's
    /// own ribbon field takes (`Message::StructurePanelControl`): the tool goes to the prompt
    /// that reads the option, takes it and returns to the step it was at. The returned task
    /// only focuses widgets, so it is dropped. The option pick inside it is routed like a
    /// control request, so the AutoCAD client keeps the tool for its next input.
    pub fn structure_control(
        &mut self,
        control: crate::modules::structure::ribbon::StructureControl,
    ) {
        let routing = std::mem::replace(&mut self.app.control.routing, true);
        let _focus = self
            .app
            .update(super::Message::StructurePanelControl(control));
        self.app.control.routing = routing;
        self.app.report_association_losses();
    }

    /// The Structure tab's Options panel for objects selected outside the app, from
    /// their records alone (`structural_props::selection_panel`): `read` gives an
    /// object's record and, for a block reference, its rotation in radians.
    pub fn selection_panel(
        selected: impl IntoIterator<Item = codec::Handle>,
        read: impl FnMut(codec::Handle) -> Option<(crate::structural::StructRecord, Option<f64>)>,
    ) -> Option<crate::modules::structure::ribbon::StructurePanel> {
        super::structural_props::selection_panel(selected, read)
    }

    /// The Structure tab's Options panel for the current selection while no tool runs
    /// (`structural_ribbon_panel`), as ExtremeCAD's update gives it to the ribbon.
    pub fn selection_structure_panel(
        &mut self,
    ) -> Option<crate::modules::structure::ribbon::StructurePanel> {
        self.app.structural_ribbon_panel()
    }

    /// Edit the selected objects from the Structure tab's Options panel while no tool
    /// runs. The ribbon panel becomes the selection's, as ExtremeCAD's update makes it
    /// after a selection change, and `control` takes the ribbon's path
    /// ([`Self::structure_control`]). A row that panel does not draw is refused here,
    /// with the message for a row the selection lacks; ExtremeCAD's own refusals of
    /// the edit go to the command history.
    pub fn structure_selection_control(
        &mut self,
        control: crate::modules::structure::ribbon::StructureControl,
    ) -> Result<(), String> {
        let panel = self.app.structure_selection_panel_for(&control)?;
        self.app.ribbon.set_structure_panel(Some(panel));
        self.structure_control(control);
        Ok(())
    }

    /// The palette's footing picture: the projection `side` (left, right, bottom, top) of the one
    /// selected footing becomes `cm` from the column faces, only that edge moving
    /// ([`crate::app::OpenCADStudio::apply_footing_projection`]). The caller takes the one commit.
    pub fn structure_footing_projection(&mut self, side: usize, cm: f64) -> Result<(), String> {
        let i = self.app.active_tab;
        let selected = self.app.tabs[i].scene.selected_handles_in_order();
        self.app.apply_footing_projection(i, selected, side, cm)
    }

    /// STRFOOTREBAR: the reinforcement of the selected footings becomes `bars` (`None` takes it
    /// off) as one undo step ([`crate::app::OpenCADStudio::apply_footing_bars`]). The caller takes
    /// the one commit.
    pub fn structure_footing_bars(
        &mut self,
        bars: Option<crate::structural::record::FootingBars>,
    ) -> Result<(), String> {
        let i = self.app.active_tab;
        let selected = self.app.tabs[i].scene.selected_handles_in_order();
        self.app.apply_footing_bars(i, selected, bars)
    }

    /// STRCOLREBAR over `sets` (each the picked columns that take one value of bars, `None`
    /// taking it off): every set is checked first, so a refusal changes nothing, then each is
    /// written. The freed-number rule keeps a mark whose every column gains the same bars
    /// ([`crate::app::OpenCADStudio::apply_column_rebar`]). The caller takes the one commit.
    pub fn structure_column_rebar(
        &mut self,
        sets: Vec<(Vec<codec::Handle>, Option<crate::structural::rebar::ColumnBars>)>,
    ) -> Result<(), String> {
        let i = self.app.active_tab;
        self.app.check_column_rebar(i, &sets)?;
        for (handles, bars) in sets {
            self.app.apply_column_rebar(i, handles, bars)?;
        }
        Ok(())
    }

    /// The beam bars of each set (each the beams that take one value of bars, `None` taking it
    /// off), all checked before the first is written, so a refusal changes nothing (Read
    /// Schedule, the beam types editor). The freed-number rule keeps a mark whose every beam
    /// gains the same bars ([`crate::app::OpenCADStudio::apply_beam_rebar`]). The caller takes
    /// the one commit.
    pub fn structure_beam_rebar(
        &mut self,
        sets: Vec<(Vec<codec::Handle>, Option<crate::structural::rebar::BeamBars>)>,
    ) -> Result<(), String> {
        let i = self.app.active_tab;
        self.app.check_beam_rebar(i, &sets)?;
        for (handles, bars) in sets {
            self.app.apply_beam_rebar(i, handles, bars)?;
        }
        Ok(())
    }

    /// The types windows' names (columns and beams, Read Schedule): the type each column or
    /// beam of `names` has takes its name, numbered first when it has no mark yet; an empty name
    /// takes the name off. The names are one mapping, so two types may swap them.
    pub fn structure_name_column_types(
        &mut self,
        names: Vec<(codec::Handle, String)>,
    ) -> Result<(), String> {
        if names.is_empty() {
            return Ok(());
        }
        let i = self.app.active_tab;
        self.app.name_column_types(i, &names)
    }

    /// Erases foreign plan labels that the catalogue now names (Read Schedule). All or nothing.
    /// Each handle is a model-space TEXT or MTEXT of another office whose mark is the mark a
    /// column or beam type shows now (its name when it has one) and whose section, if it writes
    /// one, is that type's size (a beam's as width then depth); one that is not, or one on a
    /// locked layer, refuses them all with nothing changed. The caller takes the one commit.
    pub fn structure_erase_labels(&mut self, handles: Vec<codec::Handle>) -> Result<(), String> {
        let i = self.app.active_tab;
        self.app.erase_type_labels(i, &handles)
    }

    /// The drawing's structural styles as the Styles group of the Structure tab reads them: the
    /// drawing's own record over the app's default style.
    pub fn structure_style(&self) -> Result<StructStyle, String> {
        StructStyle::read(
            &self.app.tabs[self.app.active_tab].scene.document,
            &self.app.structural_style_default,
        )
    }

    /// The Styles group's colour edit of one element's layers (`set_structural_color`).
    pub fn structure_set_color(&mut self, element: Element, color: Color) -> Result<(), String> {
        self.app.set_structural_color(element, color)
    }

    /// The Styles group's hatch edit of one state (`set_structural_hatch`); `angle` `None`
    /// keeps the angle the drawing has.
    pub fn structure_set_hatch(
        &mut self,
        kind: HatchKind,
        pattern: String,
        scale: Option<f64>,
        angle: Option<f64>,
    ) -> Result<(), String> {
        self.app.set_structural_hatch(kind, pattern, scale, angle)
    }

    /// A refusal for the command history, as the host's message handlers push theirs: it
    /// reaches the AutoCAD client as an Error line of the reply.
    pub fn push_error(&mut self, message: &str) {
        self.app.command_line.push_error(message);
    }

    pub fn add_entities(&mut self, entities: Vec<EntityType>) -> usize {
        let i = self.app.active_tab;
        let tab = &mut self.app.tabs[i];
        if tab.is_start {
            return 0;
        }
        let doc = &tab.scene.document;
        let mut used: HashSet<_> = doc.entities().map(|e| e.common().handle).collect();
        used.extend(doc.objects.keys().copied());
        macro_rules! table_handles {
            ($($table:ident),+) => {$(
                used.insert(doc.$table.handle());
                for entry in doc.$table.iter() {
                    used.insert(entry.handle());
                    used.extend(entry.held_markers().into_iter().map(|(handle, _)| handle));
                }
            )+};
        }
        table_handles!(
            block_records,
            layers,
            line_types,
            text_styles,
            dim_styles,
            app_ids,
            views,
            vports,
            ucss,
            vx_table
        );
        let owner = doc.header.model_space_block_handle;
        let mut added = 0;
        for entity in entities {
            let handle = entity.common().handle;
            if used.insert(handle) && !tab.scene.add_entity_for_owner(entity, owner).is_null() {
                added += 1;
            }
        }
        if added > 0 {
            if let Some(command) = tab.active_cmd.as_mut() {
                command.on_document_extended(&tab.scene.document);
            }
            self.app.refresh_active_cmd_preview(i);
        }
        added
    }

    pub fn preview(&mut self, world: [f64; 3]) -> Vec<Vec<[f64; 3]>> {
        if !world
            .iter()
            .all(|coordinate| crate::entities::common::typed_value_in_range(*coordinate))
        {
            return Vec::new();
        }
        let i = self.app.active_tab;
        let mut polylines = Vec::new();
        for wire in self.app.dyn_command_preview_wires(i, world.into()) {
            let mut polyline = Vec::new();
            for (index, point) in wire.points.iter().enumerate() {
                if point.iter().any(|coordinate| coordinate.is_nan()) {
                    if !polyline.is_empty() {
                        polylines.push(std::mem::take(&mut polyline));
                    }
                    continue;
                }
                let low = wire.points_low.get(index).copied().unwrap_or([0.0; 3]);
                polyline.push(std::array::from_fn(|axis| {
                    point[axis] as f64 + low[axis] as f64
                }));
            }
            if !polyline.is_empty() {
                polylines.push(polyline);
            }
        }
        polylines
    }

    pub fn history_len(&self) -> usize {
        self.app.command_line.lines_left_out() + self.app.command_line.history.len()
    }

    pub fn history_since(&self, from: usize) -> Vec<(String, String)> {
        self.app
            .command_line
            .history
            .iter()
            .skip(from.saturating_sub(self.app.command_line.lines_left_out()))
            .map(|entry| (format!("{:?}", entry.kind), entry.text.clone()))
            .collect()
    }
}
