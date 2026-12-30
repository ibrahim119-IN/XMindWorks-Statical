//! Sheet-level and environment automation operations — layouts, page setups,
//! system variables, the document lifecycle and saved selection sets.

use super::*;

impl OpenCADStudio {
    /// `close` — close a document tab. A dirty
    /// document is refused unless `"discard":true`; discarding clears the
    /// dirty flag so the close path skips the unsaved-changes dialog.
    pub(super) fn control_close(&mut self, req: &Value) -> Result<Task<Message>, Value> {
        let index = if let Some(id) = req["document_id"].as_u64() {
            self.tabs
                .iter()
                .position(|t| t.id == id)
                .ok_or_else(|| failure("document_closed", "Document absent"))?
        } else {
            self.active_tab
        };
        if self.tabs[index].is_start {
            self.set_control_result(json!({ "closed": false, "reason": "start_page" }));
            return Ok(Task::none());
        }
        if self.tabs[index].dirty && !req["discard"].as_bool().unwrap_or(false) {
            return Err(failure(
                "document_dirty",
                "Save the document or pass discard:true",
            ));
        }
        self.tabs[index].dirty = false;
        let remaining = self.tabs.len();
        // Resolve the stable id now; the message may be handled after other
        // batched messages have shifted `index`.
        let tab_id = self.tabs[index].id;
        // The close may queue async work (autosave cleanup) — return the
        // task so the runtime drives it.
        let close_task = self.update(Message::TabClose(tab_id));
        let closed_document = req["document_id"].as_u64();
        self.set_control_result(json!({
            "closed": true,
            "documents_before": remaining,
            "documents_after": self.tabs.len(),
            "closed_document_id": closed_document,
        }));
        Ok(close_task)
    }

    /// `sysvar` — read/write the curated system-variable registry
    /// (read and write).
    /// `{"op":"sysvar","get":["LTSCALE","EXTMIN"]}` reads; `{"op":"sysvar",
    /// "set":{"MIRRTEXT":0}}` writes (one undo step, validated per name).
    pub(super) fn control_sysvar(&mut self, req: &Value) -> Result<Task<Message>, Value> {
        if let Some(set) = req["set"].as_object() {
            // Every name is validated against a staged copy of the header
            // before anything is written, so a refused request (one bad name
            // among good ones) leaves the drawing, revision and history as
            // they were. The copy holds only the header; the layer and style
            // lookups read the tables in place.
            let i = self.active_tab;
            let document = &self.tabs[i].scene.document;
            let mut staged = document.header.clone();
            let mut offset_distance = None;
            let mut applied = serde_json::Map::new();
            for (name, value) in set {
                set_sysvar(document, &mut staged, &mut offset_distance, name, value)?;
                applied.insert(name.to_ascii_lowercase(), value.clone());
            }
            if !(set.len() == 1 && offset_distance.is_some()) {
                self.push_undo_snapshot(i, "SYSVAR");
            }
            if let Some(distance) = offset_distance {
                crate::modules::draw::defaults::set_offset_dist(distance);
            }
            let changed = staged != self.tabs[i].scene.document.header;
            self.tabs[i].scene.document.header = staged;
            if changed {
                // The scene caches sizes and scales that these variables set
                // (LTSCALE, PDSIZE, TEXTSIZE and the rest), so it is rebuilt as
                // a header edit through the record path is.
                self.tabs[i].scene.bump_geometry();
                self.tabs[i].dirty = true;
            }
            self.set_control_result(json!({ "set": applied }));
        }
        if let Some(get) = req["get"].as_array() {
            let scene = &self.tabs[self.active_tab].scene;
            let mut values = serde_json::Map::new();
            for name in get {
                let name = name.as_str().unwrap_or("");
                values.insert(
                    name.to_ascii_lowercase(),
                    read_sysvar(scene, name).ok_or_else(|| {
                        failure(
                            "unknown_sysvar",
                            format!(
                                "Unknown system variable '{name}'. Readable: {}",
                                READABLE_SYSVARS.join(", ")
                            ),
                        )
                    })?,
                );
            }
            self.set_control_result(json!({ "values": values }));
        }
        if req.get("get").is_none() && req.get("set").is_none() {
            return Err(failure(
                "get_or_set_required",
                "Supply get:[names] and/or set:{name:value}",
            ));
        }
        Ok(Task::none())
    }

    /// `layout_create` — add a layout the way the layout tab does: the default
    /// sheet of the drawing's units, and the LAYOUTCREATEVIEWPORT viewport.
    pub(super) fn control_layout_create(
        &mut self,
        req: &Value,
    ) -> Result<Task<Message>, Value> {
        let name = string(req, "name")?.to_owned();
        if name.is_empty() {
            return Err(failure("name_required", "Supply a layout name"));
        }
        let i = self.active_tab;
        if self.tabs[i].scene.layout_names().iter().any(|n| n.eq_ignore_ascii_case(&name)) {
            return Err(failure(
                "layout_exists",
                format!("Layout '{name}' already exists"),
            ));
        }
        self.push_undo_snapshot(i, "LAYOUTCREATE");
        let plot_style = self.active_plot_style_name();
        let with_viewport = self.layout_create_viewport;
        self.tabs[i]
            .scene
            .create_layout(&name, &plot_style, with_viewport)
            .map_err(|e| failure("layout_failed", e))?;
        self.tabs[i].dirty = true;
        let layouts = self.tabs[i].scene.layout_names();
        self.set_control_result(json!({ "layout": name, "layouts": layouts }));
        Ok(Task::none())
    }

    /// `page_setup_set` — write a layout's plot configuration
    /// Explicit fields win; everything else
    /// keeps the layout's stored setup. Paper names resolve through the
    /// catalog; scales are `"fit"` or `"paper:drawing"` like `"1:100"`.
    pub(super) fn control_page_setup_set(
        &mut self,
        req: &Value,
    ) -> Result<Task<Message>, Value> {
        let layout = string(req, "layout")?.to_owned();
        let i = self.active_tab;
        if !self.tabs[i].scene.layout_names().iter().any(|n| n.eq_ignore_ascii_case(&layout)) {
            return Err(failure(
                "layout_missing",
                format!("Layout '{layout}' does not exist"),
            ));
        }
        let mut ps = self
            .tabs[i]
            .scene
            .plot_settings_for(&layout)
            .unwrap_or_else(|| codec::objects::PlotSettings::new(String::new()));
        if let Some(paper) = req["paper"].as_str().filter(|p| !p.is_empty()) {
            let resolved = crate::io::paper_catalog::resolve(paper)
                .ok_or_else(|| failure("invalid_paper", format!("Unknown paper '{paper}'")))?;
            ps.paper_size = resolved.canonical.to_string();
            let (width, height) = resolved.portrait_mm();
            ps.paper_width = width;
            ps.paper_height = height;
            ps.rotation = if req["orientation"].as_str().is_some_and(|o| o.eq_ignore_ascii_case("portrait")) {
                codec::objects::PlotRotation::None
            } else {
                codec::objects::PlotRotation::Degrees90
            };
        }
        if let Some(fit) = req["fit"].as_bool() {
            if fit {
                ps.set_scale_to_fit();
                ps.flags.use_standard_scale = true;
            } else {
                ps.flags.use_standard_scale = false;
            }
        }
        if let Some(scale) = req["scale"].as_str().filter(|s| !s.is_empty()) {
            let parsed = scale.split_once(':').and_then(|(a, b)| {
                let numerator = a.trim().parse::<f64>().ok()?;
                let denominator = b.trim().parse::<f64>().ok()?;
                (numerator > 0.0 && denominator > 0.0).then_some((numerator, denominator))
            });
            let Some((numerator, denominator)) = parsed else {
                return Err(failure(
                    "invalid_scale",
                    "scale must look like \"1:100\" (paper:drawing, both > 0)",
                ));
            };
            ps.scale_numerator = numerator;
            ps.scale_denominator = denominator;
            // The stored factor follows the file's convention for the sheet's
            // paper unit (x25.4 on millimetre sheets), as the dialog writes it.
            ps.standard_scale_factor =
                crate::app::update::stored_scale_factor(numerator / denominator, ps.paper_units);
            ps.flags.use_standard_scale = false;
        }
        if let Some(center) = req["center"].as_bool() {
            ps.flags.plot_centered = center;
        }
        if let Some(style) = req["plot_style"].as_str() {
            ps.current_style_sheet = style.to_owned();
            ps.flags.plot_plot_styles = !style.is_empty();
        }
        if !req["window"].is_null() {
            // The window is [x1,y1,x2,y2]: four finite numbers, or it is refused.
            let window = req["window"]
                .as_array()
                .filter(|v| v.len() == 4)
                .ok_or_else(|| failure("invalid_window", "window must be [x1,y1,x2,y2]"))?;
            let coord = |k: usize| {
                window[k]
                    .as_f64()
                    .filter(|n| n.is_finite())
                    .ok_or_else(|| failure("invalid_window", "window needs four finite numbers"))
            };
            ps.set_plot_window(coord(0)?, coord(1)?, coord(2)?, coord(3)?);
            ps.plot_type = codec::objects::PlotType::Window;
        }
        self.push_undo_snapshot(i, "PAGESETUP");
        if !self.tabs[i].scene.set_layout_plot_settings(&layout, &ps) {
            return Err(failure("layout_missing", format!("Layout '{layout}' vanished")));
        }
        self.tabs[i].dirty = true;
        self.set_control_result(json!({
            "layout": layout,
            "paper": ps.paper_size,
            "scale": json!({
                "numerator": ps.scale_numerator,
                "denominator": ps.scale_denominator,
                "fit": ps.flags.use_standard_scale,
            }),
            "plot_style": ps.current_style_sheet,
        }));
        Ok(Task::none())
    }

    /// `entities_copy_to` — copy entities into another open document
    /// Referenced layer definitions travel along;
    /// the new handles are returned.
    pub(super) fn control_entities_copy_to(
        &mut self,
        req: &Value,
    ) -> Result<Task<Message>, Value> {
        let handles = crate::app::control::entities::hex_handles(req, "handles")?;
        let target = req["target_document_id"]
            .as_u64()
            .or_else(|| req["document_id"].as_u64())
            .ok_or_else(|| failure("document_required", "Supply the target document_id"))?;
        let source_index = self.active_tab;
        let target_index = self
            .tabs
            .iter()
            .position(|t| t.id == target)
            .ok_or_else(|| failure("document_closed", "Target document absent"))?;
        crate::app::control::entities::require_existing(
            &self.tabs[source_index].scene.document,
            &handles,
        )?;

        // Clone out of the source first so the two tabs never borrow together.
        let cloned: Vec<codec::EntityType> = handles
            .iter()
            .filter_map(|handle| self.tabs[source_index].scene.document.get_entity(*handle))
            .map(|entity| entity.clone())
            .collect();

        // Everything the copies reference is worked out before either document
        // changes: a definition the source lacks refuses the whole copy.
        let needs = copy_needs(
            &self.tabs[source_index].scene.document,
            &self.tabs[target_index].scene.document,
            &cloned,
        )?;

        self.push_undo_snapshot(target_index, "COPYTO");
        let mut created = Vec::new();
        {
            let scene = &mut self.tabs[target_index].scene;
            crate::io::linetypes::populate_document(&mut scene.document);
            for layer_record in &needs.layers {
                if !scene.document.layers.contains(&layer_record.name) {
                    let mut layer_record = layer_record.clone();
                    layer_record.handle = scene.document.allocate_handle();
                    let _ = scene.document.layers.add(layer_record);
                }
            }
            for line_type in &needs.line_types {
                if !scene.document.line_types.contains(&line_type.name) {
                    let mut line_type = line_type.clone();
                    line_type.handle = scene.document.allocate_handle();
                    let _ = scene.document.line_types.add(line_type);
                }
            }
            for style in &needs.text_styles {
                if !scene.document.text_styles.contains(&style.name) {
                    let mut style = style.clone();
                    style.handle = scene.document.allocate_handle();
                    let _ = scene.document.text_styles.add(style);
                }
            }
            for style in &needs.dim_styles {
                if !scene.document.dim_styles.contains(&style.name) {
                    let mut style = style.clone();
                    style.handle = scene.document.allocate_handle();
                    let _ = scene.document.dim_styles.add(style);
                }
            }
            for (name, base, members) in needs.blocks {
                scene.define_block_raw(&name, base, members);
            }
            for entity in cloned {
                created.push(format!("{:X}", scene.add_entity_clone(entity).value()));
            }
        }
        self.tabs[target_index].dirty = true;
        self.post_ref_op(target_index);
        let created_count = created.len();
        self.set_control_result(json!({
            "document_id": target,
            "created": created,
            "count": created_count,
        }));
        Ok(Task::none())
    }

    /// `group_create` — attach a named group to the listed entities
    /// (stored in the drawing's group dictionary).
    pub(super) fn control_group_create(&mut self, req: &Value) -> Result<Task<Message>, Value> {
        let name = string(req, "name")?.to_owned();
        if name.is_empty() {
            return Err(failure("name_required", "Supply a group name"));
        }
        let handles = crate::app::control::entities::hex_handles(req, "handles")?;
        let i = self.active_tab;
        crate::app::control::entities::require_existing(&self.tabs[i].scene.document, &handles)?;
        // A refused name or an empty set changes nothing, not even the history.
        if handles.is_empty() {
            return Err(failure("handles_required", "Supply the entities to group"));
        }
        if let Err(error) = self.tabs[i].scene.check_group_name(&name, None) {
            return Err(failure("group_name_refused", crate::modules::draw::groups::name_error_message(&error)));
        }
        self.push_undo_snapshot(i, "GROUPCREATE");
        let handle = match self.tabs[i].scene.create_group(name.clone(), handles) {
            Ok(handle) => handle,
            Err(error) => return Err(failure("group_create_refused", format!("{error:?}"))),
        };
        self.tabs[i].dirty = true;
        self.set_control_result(json!({
            "group": name,
            "handle": format!("{:X}", handle.value()),
        }));
        Ok(Task::none())
    }

    /// `selection_set_save` — remember a named handle set for this session
    /// (session-scoped by design).
    pub(super) fn control_selection_set_save(
        &mut self,
        req: &Value,
    ) -> Result<Task<Message>, Value> {
        let name = string(req, "name")?.to_owned();
        if name.is_empty() {
            return Err(failure("name_required", "Supply a set name"));
        }
        let handles = crate::app::control::entities::hex_handles(req, "handles")?;
        let stored: Vec<String> = handles
            .iter()
            .map(|h| format!("{:X}", h.value()))
            .collect();
        self.control
            .selection_sets
            .insert(name.clone(), handles);
        let count = self
            .control
            .selection_sets
            .get(&name)
            .map(|set| set.len())
            .unwrap_or(0);
        self.set_control_result(json!({ "name": name, "handles": stored, "count": count }));
        Ok(Task::none())
    }

    /// `selection_set_load` — recall a saved set. With `"select":true`
    /// (default) the entities become the current selection.
    pub(super) fn control_selection_set_load(
        &mut self,
        req: &Value,
    ) -> Result<Task<Message>, Value> {
        let name = string(req, "name")?.to_owned();
        let handles = self
            .control
            .selection_sets
            .get(&name)
            .cloned()
            .ok_or_else(|| failure("selection_set_missing", format!("No set named '{name}'")))?;
        let stored: Vec<String> = handles
            .iter()
            .map(|h| format!("{:X}", h.value()))
            .collect();
        let select = req["select"].as_bool().unwrap_or(true);
        let mut selected = 0;
        if select {
            let i = self.active_tab;
            let scene = &mut self.tabs[i].scene;
            scene.deselect_all();
            for handle in &handles {
                if scene.document.get_entity(*handle).is_some() {
                    scene.select_entity(*handle, false);
                    selected += 1;
                }
            }
        }
        self.set_control_result(json!({
            "name": name,
            "handles": stored,
            "selected": selected,
        }));
        Ok(Task::none())
    }

    /// `new` with `"template"` — the web build reads no files from a path, so
    /// a template is refused there rather than silently ignored.
    #[cfg(target_arch = "wasm32")]
    pub(in crate::app) fn apply_template(&mut self, _template: &str) -> Result<usize, Value> {
        Err(failure(
            "invalid_request",
            "starting from a template needs the desktop build",
        ))
    }

    /// `new` with `"template"` — start an untitled drawing from a DWG/DXF/DWT
    /// file. Tables and styles come from the template; the document keeps no
    /// source path.
    #[cfg(not(target_arch = "wasm32"))]
    pub(in crate::app) fn apply_template(&mut self, template: &str) -> Result<usize, Value> {
        let path = std::path::PathBuf::from(template);
        let bytes = self
            .read_drawing(&path)
            .map_err(|e| failure("template_missing", e))?;
        // DWT is a DWG-family file, but the io dispatcher keys on the file
        // extension — hand it a .dwg name and point the document's source
        // path back at the real template.
        let load_path = if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("dwt"))
        {
            path.with_extension("dwg")
        } else {
            path.clone()
        };
        let (mut document, purged) = crate::io::load_bytes_finalized(&load_path, bytes)
            .map_err(|e| failure("template_failed", e))?;
        document.source_path = Some(path.to_string_lossy().into_owned());
        let i = self.active_tab;
        {
            let scene = &mut self.tabs[i].scene;
            scene.clear();
            scene.document = document;
            scene.load_named_parameters_from_document();
            scene.load_parametric_constraints_from_document();
            scene.material_base_dir = None;
            scene.rebuild_derived_caches();
        }
        crate::app::style_ops::ensure_standard_styles(&mut self.tabs[i].scene.document);
        self.tabs[i].adopt_active_ucs_from_header();
        self.tabs[i].current_path = None;
        self.tabs[i].is_start = false;
        self.tabs[i].dirty = true;
        Ok(purged)
    }

    /// `file_identity` — stable per-document GUID (the drawing's SPMDOCUNIQUE value,
    /// Catalog §1.6). The identity lives on a single invisible marker text
    /// at the origin carrying the XData application "SPMDOCUNIQUE" — the
    /// same marker SPM.ACAD writes — so it survives save/open round trips.
    /// Idempotent get-or-create; `"renew":true` rewrites the marker with a
    /// fresh GUID instead of adding a second one.
    pub(super) fn control_file_identity(&mut self, req: &Value) -> Result<Task<Message>, Value> {
        let renew = req["renew"].as_bool().unwrap_or(false);
        let i = self.active_tab;
        let marker = find_file_identity_marker(&self.tabs[i].scene.document);
        if !renew {
            if let Some(handle) = marker {
                if let Some(identity) = marker_identity(&self.tabs[i].scene.document, handle) {
                    self.set_control_result(json!({ "identity": identity, "created": false }));
                    return Ok(Task::none());
                }
            }
        }
        let identity = new_guid_v4();
        self.push_undo_snapshot(i, "FILEIDENTITY");
        match marker {
            Some(handle) => {
                crate::scene::view::dispatch::set_entity_xdata(
                    &mut self.tabs[i].scene.document,
                    handle,
                    FILE_IDENTITY_APP,
                    Some(vec![codec::xdata::XDataValue::String(identity.clone())]),
                );
            }
            None => {
                let mut text = codec::entities::Text::with_value(
                    FILE_IDENTITY_APP,
                    codec::types::Vector3::ZERO,
                )
                .with_height(0.0001);
                text.common.invisible = true;
                let handle = self.tabs[i].scene.add_entity(codec::EntityType::Text(text));
                crate::scene::view::dispatch::set_entity_xdata(
                    &mut self.tabs[i].scene.document,
                    handle,
                    FILE_IDENTITY_APP,
                    Some(vec![codec::xdata::XDataValue::String(identity.clone())]),
                );
            }
        }
        self.tabs[i].dirty = true;
        self.post_ref_op(i);
        self.set_control_result(json!({ "identity": identity, "created": true }));
        Ok(Task::none())
    }
}

/// The XData application name that carries a drawing's stable identity.
const FILE_IDENTITY_APP: &str = "SPMDOCUNIQUE";

/// The handle of the entity carrying the file identity, if present.
fn find_file_identity_marker(document: &codec::CadDocument) -> Option<codec::Handle> {
    document
        .entities()
        .find(|entity| {
            entity
                .common()
                .extended_data
                .get_record(FILE_IDENTITY_APP)
                .is_some()
        })
        .map(|entity| entity.common().handle)
}

/// The identity GUID from the marker entity's XData.
fn marker_identity(document: &codec::CadDocument, handle: codec::Handle) -> Option<String> {
    let record = document
        .get_entity(handle)?
        .common()
        .extended_data
        .get_record(FILE_IDENTITY_APP)?;
    match record.values.first() {
        Some(codec::xdata::XDataValue::String(text)) => Some(text.clone()),
        _ => None,
    }
}

/// A random RFC 4122 version-4 GUID string, from the OS entropy pool.
pub(crate) fn new_guid_v4() -> String {
    use std::fmt::Write as _;
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("OS entropy unavailable");
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let mut out = String::with_capacity(36);
    for (index, byte) in bytes.iter().enumerate() {
        if matches!(index, 4 | 6 | 8 | 10) {
            out.push('-');
        }
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// The readable registry; `WRITABLE_SYSVARS` is the subset `set` accepts.
const READABLE_SYSVARS: &[&str] = &[
    "area", "distance", "offsetdist", "perimeter",
    "celtscale", "clayer", "ctextstyle", "extmax", "extmin", "filletrad",
    "insunits", "ltscale", "mirrtext", "osmode", "pdmode", "pdsize",
    "textsize",
];

/// Definitions a copy must carry into the target, each one the target lacks
/// and the source has. Block definitions keep their members, base point and
/// nested references.
struct CopyNeeds {
    layers: Vec<codec::tables::Layer>,
    line_types: Vec<codec::tables::LineType>,
    text_styles: Vec<codec::tables::TextStyle>,
    dim_styles: Vec<codec::tables::DimStyle>,
    blocks: Vec<(String, codec::types::Vector3, Vec<codec::EntityType>)>,
}

/// Work out what copying `entities` from `source` into `target` must carry.
/// Nothing is changed. A referenced definition that the source does not have
/// refuses the copy with `missing_definition`, naming each one, so the copy
/// never lands with references that resolve to nothing.
fn copy_needs(
    source: &codec::CadDocument,
    target: &codec::CadDocument,
    entities: &[codec::EntityType],
) -> Result<CopyNeeds, Value> {
    let mut needs = CopyNeeds {
        layers: Vec::new(),
        line_types: Vec::new(),
        text_styles: Vec::new(),
        dim_styles: Vec::new(),
        blocks: Vec::new(),
    };
    let mut missing: Vec<String> = Vec::new();
    let mut blocks_seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut work: Vec<codec::EntityType> = entities.to_vec();

    while let Some(entity) = work.pop() {
        let common = entity.common();
        let layer = common.layer.as_str();
        if !(layer.is_empty()
            || layer == "0"
            || target.layers.contains(layer)
            || needs.layers.iter().any(|l| l.name == layer))
        {
            match source.layers.get(layer) {
                Some(record) => needs.layers.push(record.clone()),
                None => missing.push(format!("layer {layer}")),
            }
        }
        let linetype = common.linetype.as_str();
        if !matches!(linetype, "" | "ByLayer" | "ByBlock")
            && !target.line_types.contains(linetype)
            && !needs.line_types.iter().any(|t| t.name == linetype)
        {
            match source.line_types.get(linetype) {
                Some(record) => needs.line_types.push(record.clone()),
                None => missing.push(format!("linetype {linetype}")),
            }
        }
        match &entity {
            codec::EntityType::Text(text) => {
                copy_text_style(source, target, &text.style, &mut needs, &mut missing)
            }
            codec::EntityType::MText(mtext) => {
                copy_text_style(source, target, &mtext.style, &mut needs, &mut missing)
            }
            codec::EntityType::AttributeDefinition(attribute) => {
                copy_text_style(source, target, &attribute.text_style, &mut needs, &mut missing)
            }
            codec::EntityType::AttributeEntity(attribute) => {
                copy_text_style(source, target, &attribute.text_style, &mut needs, &mut missing)
            }
            codec::EntityType::Dimension(dimension) => {
                copy_dim_style(
                    source,
                    target,
                    &dimension.base().style_name,
                    &mut needs,
                    &mut missing,
                );
                // A dimension draws from its anonymous geometry block.
                let geometry = dimension.base().block_name.as_str();
                copy_block(source, target, geometry, &mut needs, &mut missing, &mut work, &mut blocks_seen);
            }
            codec::EntityType::Insert(insert) => {
                copy_block(
                    source,
                    target,
                    &insert.block_name,
                    &mut needs,
                    &mut missing,
                    &mut work,
                    &mut blocks_seen,
                );
            }
            // A leader draws with a dimension style of its own.
            codec::EntityType::Leader(leader) => copy_dim_style(
                source,
                target,
                &leader.dimension_style,
                &mut needs,
                &mut missing,
            ),
            _ => {}
        }
    }

    if missing.is_empty() {
        Ok(needs)
    } else {
        Err(json!({
            "ok": false,
            "status": "failed",
            "code": "missing_definition",
            "error": format!(
                "the copy references definitions the source does not have: {}",
                missing.join(", ")
            ),
            "missing": missing,
        }))
    }
}

fn copy_dim_style(
    source: &codec::CadDocument,
    target: &codec::CadDocument,
    style: &str,
    needs: &mut CopyNeeds,
    missing: &mut Vec<String>,
) {
    if style.is_empty()
        || target.dim_styles.contains(style)
        || needs.dim_styles.iter().any(|s| s.name == style)
    {
        return;
    }
    match source.dim_styles.get(style) {
        Some(record) => needs.dim_styles.push(record.clone()),
        None => missing.push(format!("dimension style {style}")),
    }
}

fn copy_text_style(
    source: &codec::CadDocument,
    target: &codec::CadDocument,
    style: &str,
    needs: &mut CopyNeeds,
    missing: &mut Vec<String>,
) {
    if style.is_empty()
        || target.text_styles.contains(style)
        || needs.text_styles.iter().any(|s| s.name == style)
    {
        return;
    }
    match source.text_styles.get(style) {
        Some(record) => needs.text_styles.push(record.clone()),
        None => missing.push(format!("text style {style}")),
    }
}

/// Queue block `name` for copying when the target lacks it: its members join
/// the work list, so their own layers, styles and nested blocks are carried
/// too. An empty name is no reference; a name the source lacks is missing.
fn copy_block(
    source: &codec::CadDocument,
    target: &codec::CadDocument,
    name: &str,
    needs: &mut CopyNeeds,
    missing: &mut Vec<String>,
    work: &mut Vec<codec::EntityType>,
    seen: &mut std::collections::HashSet<String>,
) {
    if name.is_empty() || target.block_records.get(name).is_some() {
        return;
    }
    if !seen.insert(name.to_ascii_uppercase()) {
        return;
    }
    let Some(record) = source.block_records.get(name) else {
        missing.push(format!("block {name}"));
        return;
    };
    let base = match source.get_entity(record.block_entity_handle) {
        Some(codec::EntityType::Block(block)) => block.base_point,
        _ => {
            missing.push(format!("block {name}"));
            return;
        }
    };
    let members: Vec<codec::EntityType> = source
        .entities()
        .filter(|entity| entity.common().owner_handle == record.handle)
        .cloned()
        .collect();
    work.extend(members.iter().cloned());
    needs.blocks.push((name.to_owned(), base, members));
}

fn read_sysvar(scene: &crate::scene::Scene, name: &str) -> Option<Value> {
    if let Some(value) = crate::modules::draw::defaults::inquiry_variable(name) {
        return Some(json!(value));
    }
    let header = &scene.document.header;
    let value = match name.to_ascii_lowercase().as_str() {
        "ltscale" => json!(header.linetype_scale),
        "pdmode" => json!(header.point_display_mode),
        "pdsize" => json!(header.point_display_size),
        "celtscale" => json!(header.current_entity_linetype_scale),
        "textsize" => json!(header.text_height),
        "filletrad" => json!(header.fillet_radius),
        "mirrtext" => json!(i16::from(header.mirror_text)),
        "insunits" => json!(header.insertion_units),
        "osmode" => json!(header.object_snap_mode),
        "clayer" => json!(header.current_layer_name),
        "ctextstyle" => json!(header.current_text_style_name),
        "extmin" => {
            let (min, _) = scene.model_space_extents()?;
            json!([min.x, min.y, min.z])
        }
        "extmax" => {
            let (_, max) = scene.model_space_extents()?;
            json!([max.x, max.y, max.z])
        }
        _ => return None,
    };
    Some(value)
}

/// Validate one system-variable write and stage it into `header`. `document`
/// is read only: CLAYER and CTEXTSTYLE check the layer and style tables.
fn set_sysvar(
    document: &codec::CadDocument,
    header: &mut codec::document::HeaderVariables,
    offset_distance: &mut Option<f64>,
    name: &str,
    value: &Value,
) -> Result<(), Value> {
    let failure = |message: &str| crate::app::control::failure("invalid_sysvar_value", message);
    if crate::modules::draw::defaults::inquiry_variable_read_only(name) {
        return Err(failure(&format!("System variable '{name}' is read-only.")));
    }
    match name.to_ascii_lowercase().as_str() {
        "offsetdist" => {
            *offset_distance = Some(crate::modules::draw::defaults::parse_offset_dist(&value.to_string())
                .map_err(failure)?);
        }
        "ltscale" => {
            header.linetype_scale = positive(value, "ltscale", failure)?;
        }
        "pdmode" => {
            header.point_display_mode = integer(value, "pdmode", failure)?;
        }
        "pdsize" => {
            header.point_display_size = value.as_f64().filter(|v| v.is_finite()).ok_or_else(|| {
                failure("pdsize needs a finite number")
            })?;
        }
        "celtscale" => {
            header.current_entity_linetype_scale = positive(value, "celtscale", failure)?;
        }
        "textsize" => {
            header.text_height = positive(value, "textsize", failure)?;
        }
        "filletrad" => {
            header.fillet_radius = value
                .as_f64()
                .filter(|v| v.is_finite() && *v >= 0.0)
                .ok_or_else(|| failure("filletrad needs a finite number >= 0"))?;
        }
        "mirrtext" => {
            // A JSON boolean, or an integer (nonzero is on). Anything else is
            // refused, not read as on.
            header.mirror_text = match value {
                Value::Bool(flag) => *flag,
                _ => value
                    .as_i64()
                    .map(|n| n != 0)
                    .ok_or_else(|| failure("mirrtext needs a boolean or an integer"))?,
            };
        }
        "insunits" => {
            header.insertion_units = integer(value, "insunits", failure)?;
        }
        "osmode" => {
            header.object_snap_mode = value
                .as_i64()
                .and_then(|v| i32::try_from(v).ok())
                .ok_or_else(|| failure("osmode needs an integer"))?;
        }
        "clayer" => {
            let name = value.as_str().filter(|s| !s.is_empty()).ok_or_else(|| {
                failure("clayer needs a layer name")
            })?;
            let handle = document
                .layers
                .get(name)
                .map(|layer| layer.handle)
                .ok_or_else(|| {
                    failure(&format!("Layer '{name}' does not exist"))
                })?;
            header.current_layer_name = name.to_owned();
            header.current_layer_handle = handle;
        }
        "ctextstyle" => {
            let name = value.as_str().filter(|s| !s.is_empty()).ok_or_else(|| {
                failure("ctextstyle needs a text style name")
            })?;
            let handle = document
                .text_styles
                .get(name)
                .map(|style| style.handle)
                .ok_or_else(|| {
                    failure(&format!("Text style '{name}' does not exist"))
                })?;
            header.current_text_style_name = name.to_owned();
            header.current_text_style_handle = handle;
        }
        other => {
            return Err(crate::app::control::failure(
                "unknown_sysvar",
                format!(
                    "System variable '{other}' is read-only or unknown. Writable: {}",
                    "celtscale, clayer, ctextstyle, filletrad, insunits, ltscale, mirrtext, offsetdist, osmode, pdmode, pdsize, textsize"
                ),
            ))
        }
    }
    Ok(())
}

fn positive(
    value: &Value,
    name: &str,
    failure: impl Fn(&str) -> Value,
) -> Result<f64, Value> {
    value
        .as_f64()
        .filter(|v| v.is_finite() && *v > 0.0)
        .ok_or_else(|| failure(&format!("{name} needs a finite number > 0")))
}

fn integer(
    value: &Value,
    name: &str,
    failure: impl Fn(&str) -> Value,
) -> Result<i16, Value> {
    value
        .as_i64()
        .and_then(|v| i16::try_from(v).ok())
        .ok_or_else(|| failure(&format!("{name} needs a 16-bit integer")))
}

#[cfg(test)]
mod tests {
    use crate::app::OpenCADStudio;
    use serde_json::{json, Value};

    fn sysvar(app: &mut OpenCADStudio, request_id: &str, set: Value) -> Value {
        let state = app.automation_op(r#"{"protocol":1,"op":"state"}"#);
        let doc = state["document_id"].as_u64().unwrap();
        app.automation_op(
            &json!({
                "protocol": 1,
                "op": "sysvar",
                "request_id": request_id,
                "document_id": doc,
                "set": set,
            })
            .to_string(),
        )
    }

    /// One bad name in a `set` refuses the whole request: the earlier, valid
    /// names are not applied, and no revision, undo entry or open history
    /// step is left behind.
    /// MIRRTEXT takes a boolean or an integer. A string is refused, not read as on.
    #[test]
    fn mirrtext_refuses_a_value_that_is_not_a_switch() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        app.tabs[i].scene.document.header.mirror_text = true;
        let refused = sysvar(&mut app, "sv-mirr-bad", json!({"mirrtext": "yes"}));
        assert_eq!(refused["ok"], false, "{refused}");
        assert_eq!(refused["code"], "invalid_sysvar_value", "{refused}");
        assert!(app.tabs[i].scene.document.header.mirror_text, "a refused value changes nothing");

        let accepted = sysvar(&mut app, "sv-mirr", json!({"mirrtext": false}));
        assert_eq!(accepted["ok"], true, "{accepted}");
        assert!(!app.tabs[i].scene.document.header.mirror_text);
    }

    /// A changed system variable rebuilds the scene, as a header edit does; a
    /// value that is already set changes nothing.
    #[test]
    fn sysvar_set_rebuilds_the_scene_when_a_value_changes() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        let epoch_before = app.tabs[i].scene.geometry_epoch;
        let reply = sysvar(&mut app, "sv-ltscale", json!({"ltscale": 2}));
        assert_eq!(reply["ok"], true, "{reply}");
        let epoch_changed = app.tabs[i].scene.geometry_epoch;
        assert!(epoch_changed > epoch_before, "LTSCALE 2 rebuilds the scene");

        let same = sysvar(&mut app, "sv-same", json!({"ltscale": 2}));
        assert_eq!(same["ok"], true, "{same}");
        assert_eq!(app.tabs[i].scene.geometry_epoch, epoch_changed, "an unchanged value rebuilds nothing");
    }

    #[test]
    fn sysvar_set_with_a_bad_name_changes_nothing() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        let scale_before = app.tabs[i].scene.document.header.linetype_scale;
        let undo_before = app.tabs[i].history.undo_stack.len();
        let revision_before = app.tabs[i].edit_revision;

        let reply = sysvar(&mut app, "sv-bad", json!({"ltscale": 2, "zbogus": 1}));
        assert_eq!(reply["ok"], false, "{reply}");
        assert_eq!(reply["code"], "unknown_sysvar", "{reply}");
        assert_eq!(app.tabs[i].scene.document.header.linetype_scale, scale_before);
        assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before);
        assert!(app.tabs[i].history.pending.is_none(), "no history step is opened");
        assert_eq!(app.tabs[i].edit_revision, revision_before);

        // The same valid name on its own is written and undoable (normal case).
        let reply = sysvar(&mut app, "sv-ok", json!({"ltscale": 2}));
        assert_eq!(reply["ok"], true, "{reply}");
        assert!((app.tabs[i].scene.document.header.linetype_scale - 2.0).abs() < 1e-9);
        assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before + 1);
    }

    /// Copying an INSERT carries its block definition, members included, into
    /// an empty target, so nothing dangles there. An INSERT whose block the
    /// source lacks refuses the copy with missing_definition and the target
    /// stays as it was.
    #[test]
    fn copy_to_carries_block_definitions_and_refuses_missing_ones() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app.automation_op(r#"{"op":"run","cmd":"LINE 0,0 10,0"}"#);
        let line = app.automation_op(r#"{"op":"query","type":"Line","detail":"summary"}"#)
            ["entities"][0]["handle"]
            .as_str()
            .unwrap()
            .to_owned();
        let state = app.automation_op(r#"{"protocol":1,"op":"state"}"#);
        let doc = state["document_id"].as_u64().unwrap();
        let defined = app.automation_op(&format!(
            r#"{{"protocol":1,"op":"block_define","request_id":"cb-1","document_id":{doc},"name":"DOOR","base":[0,0,0],"handles":["{line}"]}}"#
        ));
        assert_eq!(defined["ok"], true, "{defined}");
        let placed = app.automation_op(&format!(
            r#"{{"protocol":1,"op":"entities_create","request_id":"cb-2","document_id":{doc},"entities":[{{"type":"Insert","block":"DOOR","position":[20,0]}}]}}"#
        ));
        assert_eq!(placed["ok"], true, "{placed}");
        let insert = placed["result"]["handles"][0].as_str().unwrap().to_owned();

        app.tabs.push(crate::app::document::DocumentTab::new_drawing(99));
        let target = app.tabs[1].id;
        let copied = app.automation_op(&format!(
            r#"{{"protocol":1,"op":"entities_copy_to","request_id":"cb-3","document_id":{target},"handles":["{insert}"]}}"#
        ));
        assert_eq!(copied["ok"], true, "{copied}");
        let target_document = &app.tabs[1].scene.document;
        let record = target_document
            .block_records
            .get("DOOR")
            .expect("the block definition travels with its insert");
        let members = target_document
            .entities()
            .filter(|entity| entity.common().owner_handle == record.handle)
            .count();
        assert_eq!(members, 1, "the definition keeps its member");

        // A reference the source cannot resolve refuses the whole copy.
        let ghost = app.tabs[0].scene.add_entity(codec::EntityType::Insert(
            codec::entities::Insert::new("GHOST", codec::types::Vector3::ZERO),
        ));
        let before = app.tabs[1].scene.document.entities().count();
        app.active_tab = 0;
        let refused = app.automation_op(&format!(
            r#"{{"protocol":1,"op":"entities_copy_to","request_id":"cb-4","document_id":{target},"handles":["{:X}"]}}"#,
            ghost.value()
        ));
        app.active_tab = 0;
        assert_eq!(refused["ok"], false, "{refused}");
        assert_eq!(refused["code"], "missing_definition", "{refused}");
        assert_eq!(app.tabs[1].scene.document.entities().count(), before);
        assert!(app.tabs[1].scene.document.block_records.get("GHOST").is_none());
    }

    /// A leader draws with its dimension style: the copy carries a style the
    /// target lacks, and a style the source lacks refuses the copy.
    #[test]
    fn copy_to_carries_a_leader_dimension_style_or_refuses() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app.tabs.push(crate::app::document::DocumentTab::new_drawing(98));
        let target = app.tabs[1].id;
        assert!(app.tabs[0]
            .scene
            .document
            .dim_styles
            .add(codec::tables::DimStyle::new("SKETCHDIM"))
            .is_ok());
        let styled = app.tabs[0].scene.add_entity(codec::EntityType::Leader(
            codec::entities::Leader::new().with_dimension_style("SKETCHDIM"),
        ));
        let copied = app.automation_op(&format!(
            r#"{{"protocol":1,"op":"entities_copy_to","request_id":"ld-1","document_id":{target},"handles":["{:X}"]}}"#,
            styled.value()
        ));
        assert_eq!(copied["ok"], true, "{copied}");
        assert!(app.tabs[1].scene.document.dim_styles.contains("SKETCHDIM"));

        let unstyled = app.tabs[0].scene.add_entity(codec::EntityType::Leader(
            codec::entities::Leader::new().with_dimension_style("NOSUCHDIM"),
        ));
        let before = app.tabs[1].scene.document.entities().count();
        let refused = app.automation_op(&format!(
            r#"{{"protocol":1,"op":"entities_copy_to","request_id":"ld-2","document_id":{target},"handles":["{:X}"]}}"#,
            unstyled.value()
        ));
        assert_eq!(refused["ok"], false, "{refused}");
        assert_eq!(refused["code"], "missing_definition", "{refused}");
        assert_eq!(app.tabs[1].scene.document.entities().count(), before);
    }

    /// A `--read-only` session writes no drawing file through any route:
    /// control save, save_verified and wblock, and the legacy save, are refused
    /// with read_only and leave nothing on disk. Once read-only is off the same
    /// save writes the file (normal case).
    #[test]
    fn read_only_session_refuses_drawing_writes_through_every_route() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app.automation_op(r#"{"op":"run","cmd":"LINE 0,0 10,0"}"#);
        let dir = std::env::temp_dir().join(format!(
            "ocs_read_only_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        std::fs::create_dir_all(&dir).unwrap();
        // A drawing already sits at `target`: a refused write must leave its
        // bytes and modification time as they were. `absent` must stay absent.
        let target = dir.join("ro.dxf");
        let absent = dir.join("absent.dxf");
        std::fs::write(&target, b"existing drawing").unwrap();
        let existing_mtime = std::fs::metadata(&target).unwrap().modified().unwrap();
        let state = app.automation_op(r#"{"protocol":1,"op":"state"}"#);
        let doc = state["document_id"].as_u64().unwrap();

        app.read_only = true;
        let refusals = [
            json!({"protocol":1,"op":"save","request_id":"ro-save","document_id":doc,"path":target}),
            json!({"protocol":1,"op":"save_verified","request_id":"ro-verified","document_id":doc,"path":target,"target_format":"dxf","overwrite":true}),
            json!({"protocol":1,"op":"wblock","request_id":"ro-wblock","document_id":doc,"path":target}),
            json!({"op":"save","path":target}),
            json!({"protocol":1,"op":"save","request_id":"ro-new","document_id":doc,"path":absent}),
        ];
        for request in refusals {
            let reply = app.automation_op(&request.to_string());
            assert_eq!(reply["ok"], false, "{reply}");
            assert_eq!(reply["code"], "read_only", "{reply}");
        }
        assert_eq!(std::fs::read(&target).unwrap(), b"existing drawing", "a refused write changes no byte");
        assert_eq!(
            std::fs::metadata(&target).unwrap().modified().unwrap(),
            existing_mtime,
            "a refused write leaves the modification time"
        );
        assert!(!absent.exists(), "a refused write creates no file");

        app.read_only = false;
        let saved = app.automation_op(&json!({"op":"save","path":absent}).to_string());
        assert_eq!(saved["ok"], true, "{saved}");
        assert!(absent.is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
