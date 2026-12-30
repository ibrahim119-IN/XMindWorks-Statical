use super::*;

/// The first PE_URL string is the URL; later strings describe the link.
pub(crate) fn pe_url_of(entity: &EntityType) -> Option<&str> {
    entity.common().extended_data.get_record("PE_URL")
        .and_then(|record| {
            record.values.iter().find_map(|value| match value {
                codec::xdata::XDataValue::String(text) => Some(text.trim()),
                _ => None,
            })
        })
        .filter(|text| !text.is_empty())
}

/// Optional description stored after the URL in the standard PE_URL record.
pub(crate) fn pe_url_description_of(entity: &EntityType) -> Option<&str> {
    let record = entity.common().extended_data.get_record("PE_URL")?;
    record
        .values
        .iter()
        .filter_map(|value| match value {
            codec::xdata::XDataValue::String(text) => Some(text.trim()),
            _ => None,
        })
        .nth(1)
        .filter(|text| !text.is_empty())
}

#[cfg(test)]
thread_local! {
    /// Test-only: selection-order entries examined by erase, so a test can
    /// assert the rewrite is one pass rather than one pass per erased handle.
    pub(crate) static SELECTED_ORDER_VISITS: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
    /// Test-only: reads of the drawing's text style name list made for QSELECT
    /// property comparisons.
    pub(crate) static TEXT_STYLE_NAME_LIST_BUILDS: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
    /// Test-only: object-table passes by dimension refresh and native block-scope
    /// extension dictionary lookup. Indexed reads make none; the codec counts
    /// full builds of the object link index separately.
    pub(crate) static OBJECT_TABLE_WALKS: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
    /// Test-only: makes an erase leave its dimension association handles to the
    /// refresh's own pass, as before PF1-006, so a test can compare the two.
    pub(crate) static FORCE_TWO_PASS_ASSOCIATIONS: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

/// A text picture of the document for equality tests: every entity and object by
/// handle, in handle order, and the selection order.
#[cfg(test)]
pub(crate) fn document_snapshot_for_tests(scene: &Scene) -> String {
    let mut out = String::new();
    let mut entities: Vec<_> = scene.document.entities().collect();
    entities.sort_by_key(|entity| entity.common().handle.value());
    for entity in entities {
        out.push_str(&format!("E {:?}\n", entity));
    }
    let mut objects: Vec<_> = scene.document.objects.iter().collect();
    objects.sort_by_key(|(handle, _)| handle.value());
    for (handle, object) in objects {
        out.push_str(&format!("O {:X} {:?}\n", handle.value(), object));
    }
    out.push_str(&format!("S {:?}\n", scene.selected_handles_in_order()));
    out
}

/// Whether an erase hands its dimension associations to the refresh (PF1-006).
/// A test switches this off to run the two-pass code the erase had before.
fn erase_keeps_association_pass() -> bool {
    #[cfg(test)]
    {
        !FORCE_TWO_PASS_ASSOCIATIONS.with(std::cell::Cell::get)
    }
    #[cfg(not(test))]
    {
        true
    }
}

impl Scene {
    // ── Selection ─────────────────────────────────────────────────────────
    // A LEADER and its MTEXT note are separate objects: a pick, ERASE or COPY
    // of one acts on that object alone, as AutoCAD does. The association
    // (LEADER.annotation_handle) is data, not a selection link.

    pub fn select_entities(&mut self, handles: &[Handle]) {
        if handles.is_empty() {
            return;
        }
        self.selected_constraint = None;
        let mut changed = false;
        for &handle in handles {
            if self.selected.insert(handle) {
                self.selected_order.push(handle);
                changed = true;
            }
        }
        if changed {
            self.bump_selection_set();
        }
    }

    pub fn deselect_entities(&mut self, handles: &[Handle]) {
        if handles.is_empty() {
            return;
        }
        let doomed: HashSet<Handle> = handles.iter().copied().collect();
        let mut changed = false;
        for handle in &doomed {
            changed |= self.selected.remove(handle);
        }
        if changed {
            self.selected_order.retain(|handle| !doomed.contains(handle));
            self.bump_selection_set();
        }
    }

    /// `handles` plus the viewports whose clip boundary is among them, sorted and
    /// deduplicated: a viewport's clip boundary goes with its viewport, so picking
    /// the boundary selects both and erasing it erases the viewport.
    pub(crate) fn handles_expanded_for_viewport_boundaries(
        &self,
        handles: &[Handle],
    ) -> Vec<Handle> {
        let mut expanded: Vec<Handle> = handles.to_vec();
        let viewports: Vec<Handle> = expanded
            .iter()
            .filter_map(|h| self.document.get_entity(*h).map(|e| (*h, e)))
            .flat_map(|(h, e)| {
                e.common().reactors.iter().copied().filter(move |r| {
                    matches!(self.document.get_entity(*r),
                        Some(EntityType::Viewport(vp)) if vp.clip_boundary_handle == h)
                })
            })
            .collect();
        expanded.extend(viewports);
        expanded.sort_unstable_by_key(|handle| handle.value());
        expanded.dedup();
        expanded
    }

    pub fn select_entity(&mut self, handle: Handle, exclusive: bool) {
        self.selected_constraint = None;
        let handles = self.handles_expanded_for_viewport_boundaries(&[handle]);
        let mut changed = false;

        if exclusive {
            changed = self.selected.len() != handles.len()
                || handles.iter().any(|handle| !self.selected.contains(handle));
            self.selected.clear();
            self.selected_order.clear();
        }

        for handle in handles {
            if self.selected.insert(handle) {
                self.selected_order.push(handle);
                changed = true;
            }
        }
        if changed {
            self.bump_selection_set();
        }
    }

    pub fn deselect_all(&mut self) {
        self.selected_constraint = None;
        if self.selected.is_empty() {
            return;
        }
        self.selected.clear();
        self.selected_order.clear();
        self.bump_selection_set();
    }

    /// Script-facing replacement: preserve exactly the validated input order.
    /// UI picks still use `select_entity` and its leader/annotation expansion.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(crate) fn replace_selection_exact(&mut self, handles: &[Handle]) {
        if self.selected_handles_in_order() == handles { return; }
        self.selected_constraint = None;
        self.selected = handles.iter().copied().collect();
        self.selected_order = handles.to_vec();
        self.bump_selection_set();
    }

    /// The handles among `handles` that the active space can select right now:
    /// they still exist, belong to the active space, and no frozen or off
    /// layer, viewport freeze, annotation scale or selection filter hides them.
    /// ALL and the previous selection set both select through this one rule.
    pub fn selectable_now(&self, handles: &[Handle]) -> Vec<Handle> {
        let block = self.interaction_block_handle();
        let frozen: Option<HashSet<Handle>> = self
            .interaction_viewport_frozen_layers()
            .map(|layers| layers.iter().copied().collect());
        let annotation_scale = self.displayed_annotation_scale_handle();
        let all_visible = self.annotation_all_visible();
        handles
            .iter()
            .copied()
            .filter(|handle| self.passes_selection_filter(*handle))
            .filter(|handle| {
                self.document.get_entity(*handle).is_some_and(|entity| {
                    self.resident_entity_visible(
                        entity,
                        block,
                        frozen.as_ref(),
                        annotation_scale,
                        all_visible,
                    )
                })
            })
            .collect()
    }

    pub fn select_all_visible(&mut self) -> usize {
        let block = self.interaction_block_handle();
        let handles = self
            .document
            .block_records
            .iter()
            .find(|record| record.handle == block)
            .map(|record| record.entity_handles.clone())
            .unwrap_or_default();
        let selected: HashSet<Handle> = self.selectable_now(&handles).into_iter().collect();
        self.replace_selection(selected);
        self.selected.len()
    }

    #[cfg(any(test, not(target_arch = "wasm32")))]
    pub(crate) fn selection_fingerprint(&mut self) -> u64 {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};

        if self.selection_fingerprint_dirty {
            let mut fingerprint = self.selected.len() as u64;
            for handle in &self.selected {
                let mut hasher = DefaultHasher::new();
                handle.hash(&mut hasher);
                fingerprint ^= hasher.finish();
            }
            self.selection_fingerprint_cache = fingerprint;
            self.selection_fingerprint_dirty = false;
        }
        self.selection_fingerprint_cache
    }

    pub(crate) fn selected_handles_in_order(&self) -> Vec<Handle> {
        let mut seen = HashSet::default();
        let mut ordered: Vec<_> = self
            .selected_order
            .iter()
            .copied()
            .filter(|handle| self.selected.contains(handle) && seen.insert(*handle))
            .collect();
        let mut missing: Vec<_> = self
            .selected
            .iter()
            .copied()
            .filter(|handle| seen.insert(*handle))
            .collect();
        missing.sort_unstable_by_key(|handle| handle.value());
        ordered.extend(missing);
        ordered
    }

    /// Replace the complete selection and invalidate the GPU highlight overlay
    /// only when its contents actually changed. History/file/command paths must
    /// use this instead of assigning `selected` directly.
    pub(crate) fn replace_selection(&mut self, selected: HashSet<Handle>) {
        self.selected_constraint = None;
        let handles: Vec<Handle> = selected.iter().copied().collect();
        let selected: HashSet<Handle> = self
            .handles_expanded_for_viewport_boundaries(&handles)
            .into_iter()
            .collect();

        if self.selected != selected {
            let mut seen = HashSet::default();
            let mut order: Vec<_> = self
                .selected_order
                .iter()
                .copied()
                .filter(|handle| selected.contains(handle) && seen.insert(*handle))
                .collect();
            let mut added: Vec<_> = selected
                .iter()
                .copied()
                .filter(|handle| seen.insert(*handle))
                .collect();
            added.sort_unstable_by_key(|handle| handle.value());
            order.extend(added);
            self.selected = selected;
            self.selected_order = order;
            self.bump_selection_set();
        }
    }

    /// Remove a single entity from the selection (Shift+click subtractive pick).
    pub fn deselect_entity(&mut self, handle: Handle) {
        let handles = self.handles_expanded_for_viewport_boundaries(&[handle]);
        let mut changed = false;

        for handle in handles {
            changed |= self.selected.remove(&handle);
            self.selected_order.retain(|selected| *selected != handle);
        }

        if changed {
            self.bump_selection_set();
        }
    }

    pub fn selected_entities(&self) -> Vec<(Handle, &EntityType)> {
        self.selected_handles_in_order()
            .into_iter()
            .filter_map(|h| self.document.get_entity(h).map(|e| (h, e)))
            .collect()
    }

    /// Iterates every entity owned by the current layout's block-record.
    /// Returns an empty vec when the block-record is missing or holds no
    /// entity handles (legacy DXF without group-code 330 — we err on the
    /// side of "no candidates" instead of scanning the whole document, so
    /// model-block entities don't leak into a paper-layout selection).
    fn current_layout_entity_handles(&self) -> Vec<Handle> {
        let block = self.current_layout_block_handle();
        self.document
            .block_records
            .iter()
            .find(|br| br.handle == block)
            .map(|br| br.entity_handles.clone())
            .unwrap_or_default()
    }

    fn qselect_candidate_handles(&self, scope: crate::app::QSelectScope) -> Vec<Handle> {
        match scope {
            crate::app::QSelectScope::CurrentSpace => self.current_layout_entity_handles(),
            crate::app::QSelectScope::CurrentSelection => {
                self.selected_handles_in_order()
            }
        }
    }

    pub fn qselect_candidate_count(&self, scope: crate::app::QSelectScope) -> usize {
        self.qselect_candidate_handles(scope).len()
    }

    pub fn qselect_entity_type_names(&self, scope: crate::app::QSelectScope) -> Vec<String> {
        use crate::entities::traits::entity_type_name;
        let mut names = std::collections::BTreeSet::new();
        for h in self.qselect_candidate_handles(scope) {
            if let Some(entity) = self.document.get_entity(h) {
                names.insert(entity_type_name(entity).to_string());
            }
        }
        names.into_iter().collect()
    }

    /// Extends the current selection with every entity in the active layout
    /// that matches one of the selected entities on the properties SELECTSIMILARMODE
    /// names (see [`similar_key`]). The seed selection stays selected. No-op when
    /// nothing is selected. Returns the number of newly-added entities.
    pub fn select_similar(&mut self, mode: u32) -> usize {
        // A mode with none of the matched bits (Color 1 .. Name 128) matches nothing.
        if self.selected.is_empty() || mode & 0xFF == 0 {
            return 0;
        }
        let pairs: rustc_hash::FxHashSet<Vec<String>> = self
            .selected
            .iter()
            .filter_map(|h| self.document.get_entity(*h))
            .map(|e| similar_key(e, mode))
            .collect();
        let handles = self.selectable_now(&self.current_layout_entity_handles());
        let mut added = 0;
        for h in handles {
            if self.selected.contains(&h) {
                continue;
            }
            if let Some(e) = self.document.get_entity(h) {
                if pairs.contains(&similar_key(e, mode)) {
                    self.selected.insert(h);
                    self.selected_order.push(h);
                    added += 1;
                }
            }
        }
        if added > 0 {
            self.bump_selection_set();
        }
        added
    }

    /// Replace the selection with its complement: every selectable object
    /// in the active layout that isn't currently selected. The candidate
    /// set is the visible wire set, so objects on off/frozen layers (which
    /// can't be picked anyway) are excluded. Returns the new count.
    pub fn invert_selection(&mut self) -> usize {
        let prev: rustc_hash::FxHashSet<Handle> = self.selected.iter().copied().collect();
        let all: Vec<Handle> = self
            .entity_wires()
            .iter()
            .filter_map(|w| Self::handle_from_wire_name(&w.source_name()))
            .collect();
        self.selected.clear();
        self.selected_order.clear();
        for h in all {
            if !prev.contains(&h) {
                self.selected.insert(h);
                self.selected_order.push(h);
            }
        }
        if self.selected != prev {
            self.bump_selection_set();
        }
        self.selected.len()
    }

    /// Builds a selection from the chosen scope and filter. Exclude mode
    /// keeps candidates that do not match. Append mode unions the result
    /// with the selection that existed before the query.
    ///
    /// `type_name` of `None` means "any type". `property_field` of
    /// `None` skips the property test (only the type filter applies).
    /// The operator's `Any` variant also skips the property test.
    /// Numeric operators (`Gt` / `Lt`) parse both sides as `f64` and
    /// reject anything non-numeric.
    pub fn qselect(
        &mut self,
        scope: crate::app::QSelectScope,
        type_name: Option<&str>,
        property_field: Option<&str>,
        op: crate::app::QSelectOp,
        value: &str,
        mode: crate::app::QSelectMode,
        append: bool,
    ) -> usize {
        use crate::app::{QSelectMode, QSelectOp};
        use crate::entities::traits::entity_type_name;
        let previous = self.selected.clone();
        // Hidden, frozen, off and filtered-out objects are never candidates,
        // as with SELECTALL, so ERASE after QSELECT cannot delete them.
        let handles = self.selectable_now(&self.qselect_candidate_handles(scope));
        let mut result = HashSet::default();
        // The drawing's text style names are read once for the whole selection,
        // not once per candidate that needs a text-style property.
        let mut style_names: Option<Vec<String>> = None;
        for h in handles {
            let Some(e) = self.document.get_entity(h) else {
                continue;
            };
            let type_ok = type_name.is_none_or(|t| entity_type_name(e) == t);
            let prop_ok = if !type_ok {
                true
            } else {
                match (property_field, op) {
                    (None, _) | (_, QSelectOp::Any) => true,
                    (Some(field), op) => {
                        // Numeric fields compare the numbers themselves, so a
                        // length of exactly 12.5 matches `= 12.5` and a value just
                        // above a threshold is not rounded onto it.
                        let typed = crate::entities::common::parse_row_number(field, value);
                        if let (
                            Some(exact),
                            Some(typed),
                            QSelectOp::Eq | QSelectOp::Neq | QSelectOp::Gt | QSelectOp::Lt,
                        ) = (Self::exact_numeric_field(e, field), typed, op)
                        {
                            let equal = (exact - typed).abs() <= 1e-9 * typed.abs().max(1.0);
                            match op {
                                QSelectOp::Eq => equal,
                                QSelectOp::Neq => !equal,
                                QSelectOp::Gt => exact > typed && !equal,
                                _ => exact < typed && !equal,
                            }
                        } else {
                            match self.entity_property_value_cached(e, field, &mut style_names) {
                                Some(actual) => match op {
                                    QSelectOp::Eq => actual.eq_ignore_ascii_case(value),
                                    QSelectOp::Neq => !actual.eq_ignore_ascii_case(value),
                                    QSelectOp::Gt | QSelectOp::Lt => {
                                        match (
                                            crate::entities::common::parse_row_number(
                                                field, &actual,
                                            ),
                                            crate::entities::common::parse_row_number(field, value),
                                        ) {
                                            (Some(a), Some(b)) if matches!(op, QSelectOp::Gt) => {
                                                a > b
                                            }
                                            (Some(a), Some(b)) => a < b,
                                            _ => false,
                                        }
                                    }
                                    QSelectOp::Any => true,
                                },
                                None => false,
                            }
                        }
                    }
                }
            };
            let matches_filter = type_ok && prop_ok;
            let keep = match mode {
                QSelectMode::Include => matches_filter,
                QSelectMode::Exclude => !matches_filter,
            };
            if keep {
                result.insert(h);
            }
        }
        if append {
            result.extend(previous);
        }
        self.replace_selection(result);
        self.selected.len()
    }

    /// Entity type names in the current layout for the selection-filter menu.
    /// Pure additions are folded into the cached set; other changes rebuild it.
    pub fn entity_type_names_in_layout(&self) -> std::sync::Arc<Vec<String>> {
        use crate::entities::traits::entity_type_name;
        let block = self.current_layout_block_handle();
        let mut cached_epoch = None;
        {
            let cache = self.layout_type_names_cache.borrow();
            if let Some((epoch, cached_block, _, names)) = cache.as_ref() {
                if *cached_block == block {
                    if *epoch == self.geometry_epoch {
                        return std::sync::Arc::clone(names);
                    }
                    cached_epoch = Some(*epoch);
                }
            }
        }

        // Incremental: fold the changes since the cached epoch into the set.
        if let Some(since) = cached_epoch {
            if let Some(deltas) = self.replay_since(since) {
                if deltas
                    .iter()
                    .all(|(_, kind)| *kind == ChangeKind::Added)
                {
                    let mut cache = self.layout_type_names_cache.borrow_mut();
                    if let Some((epoch, _, present, names)) = cache.as_mut() {
                        let mut added = false;
                        for (handle, _) in &deltas {
                            if let Some(entity) = self.document.get_entity(*handle) {
                                if entity.common().owner_handle == block {
                                    // `contains` first: the common case is a
                                    // type already present, and that path must
                                    // not allocate.
                                    let name = entity_type_name(entity);
                                    if !present.contains(name) {
                                        present.insert(name.to_string());
                                        added = true;
                                    }
                                }
                            }
                        }
                        // Only rebuild the list when the set actually moved;
                        // otherwise the existing `Arc` is still the answer.
                        if added {
                            *names =
                                std::sync::Arc::new(present.iter().cloned().collect());
                        }
                        *epoch = self.geometry_epoch;
                        return std::sync::Arc::clone(names);
                    }
                }
            }
        }

        let mut present: std::collections::BTreeSet<String> =
            std::collections::BTreeSet::new();
        if let Some(record) = self
            .document
            .block_records
            .iter()
            .find(|record| record.handle == block)
        {
            for &handle in &record.entity_handles {
                if let Some(entity) = self.document.get_entity(handle) {
                    let name = entity_type_name(entity);
                    if !present.contains(name) {
                        present.insert(name.to_string());
                    }
                }
            }
        }
        let names: std::sync::Arc<Vec<String>> =
            std::sync::Arc::new(present.iter().cloned().collect());
        *self.layout_type_names_cache.borrow_mut() = Some((
            self.geometry_epoch,
            block,
            present,
            std::sync::Arc::clone(&names),
        ));
        names
    }

    /// True when `handle`'s entity type is allowed by the selection filter.
    /// The filter stores excluded type names; empty = everything allowed.
    pub fn passes_selection_filter(&self, handle: Handle) -> bool {
        if self.selection_filter.is_empty() {
            return true;
        }
        match self.document.get_entity(handle) {
            Some(e) => !self
                .selection_filter
                .contains(crate::entities::traits::entity_type_name(e)),
            None => true,
        }
    }

    /// True when the selection filter is excluding at least one type.
    pub fn selection_filter_active(&self) -> bool {
        !self.selection_filter.is_empty()
    }

    /// Returns common and type-specific filter properties with the editor
    /// each value needs. Choice editors are enriched from both document
    /// tables and values present in the selected candidate scope.
    pub fn qselect_properties(
        &self,
        type_name: Option<&str>,
        scope: crate::app::QSelectScope,
    ) -> Vec<crate::app::QSelectPropertyChoice> {
        use crate::entities::traits::{entity_type_name, EntityTypeOps};
        use crate::scene::model::object::PropValue;
        use crate::app::{QSelectPropertyChoice, QSelectValueEditor};

        let candidate_handles: Vec<Handle> = self
            .qselect_candidate_handles(scope)
            .into_iter()
            .filter(|h| {
                self.document.get_entity(*h).is_some_and(|entity| {
                    type_name.is_none_or(|t| entity_type_name(entity) == t)
                })
            })
            .collect();

        let mut layer_options: Vec<String> = self
            .document
            .layers
            .iter()
            .map(|layer| layer.name.clone())
            .collect();
        layer_options.sort_by_key(|value| value.to_lowercase());
        let mut linetype_options = vec!["ByLayer".to_string(), "ByBlock".to_string()];
        linetype_options.extend(
            self.document
                .line_types
                .iter()
                .map(|linetype| linetype.name.clone()),
        );

        let choice = |field: &str, label: String, editor: QSelectValueEditor| {
            QSelectPropertyChoice {
                field: field.to_string(),
                label,
                editor,
            }
        };
        let mut out = vec![
            choice("handle", crate::t!("Handle").into_owned(), QSelectValueEditor::Text),
            choice(
                "color",
                crate::t!("Color").into_owned(),
                QSelectValueEditor::Choice(vec!["ByLayer".into(), "ByBlock".into()]),
            ),
            choice(
                "layer",
                crate::t!("Layer").into_owned(),
                QSelectValueEditor::Choice(layer_options.clone()),
            ),
            choice(
                "linetype",
                crate::t!("Linetype").into_owned(),
                QSelectValueEditor::Choice(linetype_options.clone()),
            ),
            choice(
                "linetype_scale",
                crate::t!("Linetype scale").into_owned(),
                QSelectValueEditor::Number,
            ),
            choice(
                "plot_style",
                crate::t!("Plot style").into_owned(),
                QSelectValueEditor::Choice(vec![
                    "ByLayer".into(),
                    "ByBlock".into(),
                    "ByColor".into(),
                ]),
            ),
            choice(
                "lineweight",
                crate::t!("Lineweight").into_owned(),
                QSelectValueEditor::Choice(vec![
                    "ByLayer".into(),
                    "ByBlock".into(),
                    "Default".into(),
                ]),
            ),
            choice(
                "transparency",
                crate::t!("Transparency").into_owned(),
                QSelectValueEditor::Choice(vec!["ByLayer".into()]),
            ),
            choice(
                "hyperlink",
                crate::t!("Hyperlink").into_owned(),
                QSelectValueEditor::Text,
            ),
        ];
        if let Some(t) = type_name {
            let text_style_names: Vec<String> = self
                .document
                .text_styles
                .iter()
                .map(|s| s.name.clone())
                .collect();
            let sample = candidate_handles
                .iter()
                .copied()
                .filter_map(|h| self.document.get_entity(h))
                .find(|e| entity_type_name(e) == t);
            if let Some(sample) = sample {
                let mut sections = vec![crate::scene::cache::properties::general_section(sample)];
                if let Some(section) =
                    crate::scene::cache::properties::visualization_section(sample)
                {
                    sections.push(section);
                }
                sections.extend(sample.geometry_properties(&text_style_names));
                for section in sections {
                    for prop in section.props {
                        if out.iter().any(|item| item.field == prop.field) {
                            continue;
                        }
                        let editor = if prop.field == "material" {
                            QSelectValueEditor::Choice(vec![
                                "ByLayer".into(),
                                "ByBlock".into(),
                                "Custom".into(),
                            ])
                        } else {
                            match prop.value {
                                PropValue::PlainText(_) | PropValue::Hyperlink(_) => {
                                    QSelectValueEditor::Text
                                }
                                PropValue::ReadOnly(ref value)
                                | PropValue::ReadOnlyWithTooltip { ref value, .. }
                                | PropValue::EditText(ref value) => {
                                    let field = prop.field.to_ascii_lowercase();
                                    let textual = [
                                        "name",
                                        "text",
                                        "content",
                                        "style",
                                        "tag",
                                        "prompt",
                                        "value",
                                        "description",
                                        "format",
                                        "font",
                                        "path",
                                        "file",
                                        "url",
                                    ]
                                    .iter()
                                    .any(|part| field.contains(part));
                                    if !textual
                                        && crate::entities::common::parse_row_number(prop.field, value).is_some()
                                    {
                                        QSelectValueEditor::Number
                                    } else {
                                        QSelectValueEditor::Text
                                    }
                                }
                                PropValue::LayerChoice(_) => {
                                    QSelectValueEditor::Choice(layer_options.clone())
                                }
                                PropValue::Choice { ref options, .. } => {
                                    QSelectValueEditor::Choice(options.clone())
                                }
                                PropValue::EditChoice {
                                    ref value,
                                    ref options,
                                } => {
                                    let mut values = options.clone();
                                    if !values.iter().any(|item| item == value) {
                                        values.push(value.clone());
                                    }
                                    QSelectValueEditor::Choice(values)
                                }
                                PropValue::ColorChoice(_)
                                | PropValue::NamedColorChoice { .. } => QSelectValueEditor::Choice(vec![
                                    "ByLayer".into(),
                                    "ByBlock".into(),
                                ]),
                                PropValue::LwChoice(_)
                                | PropValue::FieldLwChoice { .. } => QSelectValueEditor::Choice(vec![
                                    "ByLayer".into(),
                                    "ByBlock".into(),
                                    "Default".into(),
                                ]),
                                PropValue::LinetypeChoice(_) => {
                                    QSelectValueEditor::Choice(linetype_options.clone())
                                }
                                PropValue::HatchPatternChoice(value) => {
                                    let mut patterns: Vec<String> =
                                        crate::scene::model::hatch_patterns::catalog()
                                            .iter()
                                            .map(|entry| entry.name.clone())
                                            .collect();
                                    if !patterns.iter().any(|item| item == &value) {
                                        patterns.push(value);
                                    }
                                    QSelectValueEditor::Choice(patterns)
                                }
                                PropValue::BoolToggle { .. } => {
                                    QSelectValueEditor::Choice(vec![
                                        "false".into(),
                                        "true".into(),
                                    ])
                                }
                                PropValue::AttrText { .. } => QSelectValueEditor::Text,
                                PropValue::Stepper { .. }
                                | PropValue::ColorVaries
                                | PropValue::LwVaries
                                | PropValue::FieldLwVaries { .. }
                                | PropValue::EntityLink { .. }
                                | PropValue::ParamRow { .. }
                                | PropValue::ParamAddRow
                                | PropValue::ParamsVisibilityToggle(_) => continue,
                            }
                        };
                        out.push(choice(prop.field, prop.label, editor));
                    }
                }
            }
        }

        for property in &mut out {
            let QSelectValueEditor::Choice(options) = &mut property.editor else {
                continue;
            };
            let common_choice = matches!(
                property.field.as_str(),
                "color"
                    | "layer"
                    | "linetype"
                    | "plot_style"
                    | "lineweight"
                    | "transparency"
                    | "material"
            );
            if !common_choice && !options.is_empty() {
                continue;
            }
            for handle in &candidate_handles {
                let Some(entity) = self.document.get_entity(*handle) else {
                    continue;
                };
                if let Some(value) = self.entity_property_value(entity, &property.field) {
                    if !options.iter().any(|option| option.eq_ignore_ascii_case(&value)) {
                        options.push(value);
                    }
                }
            }
            options.sort_by_key(|value| value.to_lowercase());
        }
        out
    }

    /// Reads a numeric QSELECT field as the entity holds it, in f64, for the
    /// fields whose value the entity keeps directly. `None` means the
    /// comparison works on the displayed text, as it does for every other field.
    fn exact_numeric_field(entity: &codec::EntityType, field: &str) -> Option<f64> {
        match (entity, field) {
            (codec::EntityType::Line(line), "length") => Some(line.length()),
            (codec::EntityType::Circle(circle), "radius") => Some(circle.radius),
            (codec::EntityType::Arc(arc), "radius") => Some(arc.radius),
            _ => None,
        }
    }

    /// The names of the drawing's text styles, as the geometry property rows take them.
    fn text_style_name_list(&self) -> Vec<String> {
        #[cfg(test)]
        TEXT_STYLE_NAME_LIST_BUILDS.with(|builds| builds.set(builds.get() + 1));
        self.document
            .text_styles
            .iter()
            .map(|s| s.name.clone())
            .collect()
    }

    /// Reads a property value from an entity for QSELECT comparison.
    /// Returns the canonical string used as the left-hand side of the
    /// operator test. Common properties have hand-rolled formatting so
    /// `"ByLayer"` / `"7"` / `"0.30mm"` are stable; everything else
    /// goes through `geometry_properties()` and pulls the matching
    /// row's value out.
    pub fn entity_property_value(
        &self,
        entity: &codec::EntityType,
        field: &str,
    ) -> Option<String> {
        self.entity_property_value_cached(entity, field, &mut None)
    }

    /// [`Self::entity_property_value`] with the drawing's text style names held
    /// by the caller: a selection that reads several entities fills them once.
    fn entity_property_value_cached(
        &self,
        entity: &codec::EntityType,
        field: &str,
        style_names: &mut Option<Vec<String>>,
    ) -> Option<String> {
        use crate::entities::traits::EntityTypeOps;
        use crate::scene::model::object::PropValue;
        // A reference's block name is its definition's, as Properties shows it.
        if let codec::EntityType::Insert(insert) = entity {
            if field == "block" {
                return Some(self.document.display_block_name(insert));
            }
        }
        match field {
            "handle" => Some(entity.common().handle.value().to_string()),
            "layer" => Some(entity.common().layer.clone()),
            "color" => Some(
                entity
                    .common()
                    .color_name
                    .clone()
                    .unwrap_or_else(|| Self::format_color(entity.common().color)),
            ),
            "linetype" => Some(if entity.common().linetype.is_empty() {
                "ByLayer".to_string()
            } else {
                entity.common().linetype.clone()
            }),
            "linetype_scale" => Some(format!("{:.4}", entity.common().linetype_scale)),
            "plot_style" => Some(
                match entity.common().plotstyle_flags {
                    0 => "ByLayer",
                    1 => "ByBlock",
                    _ => "ByColor",
                }
                .to_string(),
            ),
            "lineweight" => Some(Self::format_lineweight(entity.common().line_weight)),
            "transparency" => Some(match entity.common().transparency {
                codec::types::Transparency::ByLayer => "ByLayer".to_string(),
                codec::types::Transparency::ByBlock => "ByBlock".to_string(),
                codec::types::Transparency::Explicit(alpha) => {
                    ((alpha as f64 / 255.0 * 100.0).round() as u32).to_string()
                }
            }),
            "hyperlink" => Some(pe_url_of(entity).unwrap_or_default().to_owned()),
            "material" => Some(
                match entity.common().material_flags {
                    0 => "ByLayer",
                    1 => "ByBlock",
                    _ => "Custom",
                }
                .to_string(),
            ),
            _ => {
                // A plain line's geometry field is read directly: the same text its
                // row has, without building the rows of every line (L1-018).
                if let codec::EntityType::Line(line) = entity {
                    if let Some(text) = crate::entities::line::plain_field_text(line, field) {
                        return Some(text);
                    }
                }
                // The general and visualization rows come first. The geometry rows,
                // and the text style names they need, are built only when those
                // two do not hold the field.
                let mut sections = vec![crate::scene::cache::properties::general_section(entity)];
                if let Some(section) =
                    crate::scene::cache::properties::visualization_section(entity)
                {
                    sections.push(section);
                }
                let found = sections
                    .into_iter()
                    .flat_map(|s| s.props)
                    .find(|p| p.field == field);
                let prop = match found {
                    Some(prop) => prop,
                    None => {
                        let names = style_names.get_or_insert_with(|| self.text_style_name_list());
                        entity
                            .geometry_properties(names.as_slice())
                            .into_iter()
                            .flat_map(|s| s.props)
                            .find(|p| p.field == field)?
                    }
                };
                Some(match prop.value {
                    PropValue::ReadOnly(s)
                    | PropValue::ReadOnlyWithTooltip { value: s, .. }
                    | PropValue::EditText(s)
                    | PropValue::PlainText(s)
                    | PropValue::Hyperlink(s) => s,
                    PropValue::LayerChoice(s) => s,
                    PropValue::Choice { selected, .. } => selected,
                    PropValue::EditChoice { value, .. } => value,
                    PropValue::ColorChoice(c) => Self::format_color(c),
                    PropValue::NamedColorChoice { name, .. } => name,
                    PropValue::LwChoice(lw)
                    | PropValue::FieldLwChoice { value: lw, .. } => {
                        Self::format_lineweight(lw)
                    }
                    PropValue::LinetypeChoice(s) => s,
                    PropValue::HatchPatternChoice(s) => s,
                    PropValue::BoolToggle { value, .. } => value.to_string(),
                    PropValue::AttrText { value, .. } => value,
                    PropValue::Stepper { display, .. } => display,
                    PropValue::ColorVaries
                    | PropValue::LwVaries
                    | PropValue::FieldLwVaries { .. }
                    | PropValue::EntityLink { .. }
                    | PropValue::ParamRow { .. }
                    | PropValue::ParamAddRow
                    | PropValue::ParamsVisibilityToggle(_) => return None,
                })
            }
        }
    }

    fn format_color(c: codec::types::Color) -> String {
        use codec::types::Color;
        match c {
            Color::ByLayer => "ByLayer".to_string(),
            Color::None => "None".to_string(),
            Color::ByBlock => "ByBlock".to_string(),
            Color::Index(i) => i.to_string(),
            Color::Rgb { r, g, b } => format!("{},{},{}", r, g, b),
        }
    }

    fn format_lineweight(lw: codec::types::LineWeight) -> String {
        use codec::types::LineWeight;
        match lw {
            LineWeight::ByLayer => "ByLayer".to_string(),
            LineWeight::ByBlock => "ByBlock".to_string(),
            LineWeight::Default => "Default".to_string(),
            LineWeight::Value(v) => format!("{:.2}mm", v as f64 / 100.0),
        }
    }

    // ── Erase ─────────────────────────────────────────────────────────────

    pub fn erase_entities(&mut self, handles: &[Handle]) {
        self.erase_entities_collecting_groups(handles, false);
    }

    /// ERASE's erase. Removes `handles` and returns the groups that held any of
    /// them, with their member lists as they were before the erase (OOPS restores
    /// them). The groups are read in the pass that erases, so the command makes
    /// one pass over the object table (PF1-006).
    pub fn erase_entities_returning_groups(
        &mut self,
        handles: &[Handle],
    ) -> Vec<(Handle, Vec<Handle>)> {
        self.erase_entities_collecting_groups(handles, true)
    }

    pub(crate) fn erase_objects_with_pieces_returning_groups(
        &mut self,
        handles: &[Handle],
    ) -> Vec<(Handle, Vec<Handle>)> {
        let allowed = handles.iter().copied().filter(|handle| {
            !self.is_layer_locked(*handle) || matches!(
                crate::structural::StructRecord::read(&self.document, *handle),
                Ok(Some(crate::structural::StructRecord::Piece { parent, .. }))
                    if handles.contains(&parent) && !self.is_layer_locked(parent)
                        && !self.piece_is_held_by_lock(*handle)
            )
        }).collect::<Vec<_>>();
        let erases_any = allowed.iter().any(|handle| {
            self.document.get_entity(*handle).is_some() && !self.is_block_marker(*handle)
        });
        let lock_exempt = allowed
            .iter()
            .copied()
            .filter(|handle| self.is_layer_locked(*handle))
            .collect();
        let groups = self.remove_entities(&allowed, true, &lock_exempt, true);
        if erases_any {
            self.prev_selection.clear();
        }
        groups
    }

    fn erase_entities_collecting_groups(
        &mut self,
        handles: &[Handle],
        collect_groups: bool,
    ) -> Vec<(Handle, Vec<Handle>)> {
        let erases_any = handles.iter().any(|handle| {
            self.document.get_entity(*handle).is_some() && !self.is_block_marker(*handle)
        });
        let memberships = self.remove_entities(handles, true, &HashSet::default(), collect_groups);
        // Deleting objects from the drawing clears the previous selection set,
        // so P never brings an erased object back (AutoCAD's rule).
        if erases_any {
            self.prev_selection.clear();
        }
        memberships
    }

    /// Roll back entities created by the current command after a downstream
    /// registration failure. These entities were never successful command
    /// results, so locked-layer edit policy must not prevent their removal.
    /// The shared removal path keeps first-touch undo state, history objects,
    /// groups, selection, and derived caches coherent.
    pub(crate) fn rollback_new_entities(&mut self, handles: &[Handle]) {
        self.remove_entities(handles, false, &HashSet::default(), false);
    }

    /// Erases the drawing-only pieces an object's regeneration replaces. A piece
    /// belongs to its object and is regenerated with it, so its own layer
    /// (`piece_layer`) being locked does not keep the old one next to the new (the
    /// adds and in-place rewrites of a regeneration ignore locks the same way). A
    /// piece the engineer moved to another layer that is locked is theirs: it is
    /// left where it is, like an entity that carries no piece record. Returns the
    /// handles that were really removed, in order; a handle that is not in the
    /// drawing, is a block marker or is held by a lock is not among them.
    pub(crate) fn erase_regenerated_pieces(&mut self, handles: &[Handle]) -> Vec<Handle> {
        let present: Vec<Handle> = handles
            .iter()
            .copied()
            .filter(|handle| {
                self.document.get_entity(*handle).is_some()
                    && !self.is_block_marker(*handle)
                    && !self.piece_is_held_by_lock(*handle)
            })
            .collect();
        if present.is_empty() {
            return Vec::new();
        }
        self.remove_entities(&present, false, &HashSet::default(), false);
        // As an ERASE does, so P never brings an erased piece back.
        self.prev_selection.clear();
        present
            .into_iter()
            .filter(|handle| self.document.get_entity(*handle).is_none())
            .collect()
    }

    /// Whether `handle` sits on a locked layer and is not a structural piece on
    /// the layer its part is drawn on, so a regeneration may not erase it.
    fn piece_is_held_by_lock(&self, handle: Handle) -> bool {
        crate::modules::structure::column::piece_is_held(self, handle)
    }

    /// Drops `doomed` from the selection order in one pass over it. Erase calls
    /// this once per batch rather than once per erased handle.
    fn drop_from_selected_order(&mut self, doomed: &HashSet<Handle>) {
        #[cfg(test)]
        SELECTED_ORDER_VISITS.with(|visits| visits.set(visits.get() + self.selected_order.len()));
        self.selected_order.retain(|selected| !doomed.contains(selected));
    }

    /// Whether `handle` is a BLOCK or ENDBLK marker. A marker leaves only with its
    /// block definition (`CadDocument::remove_block_definition`); the erase path
    /// never removes it, so it records no change for it.
    fn is_block_marker(&self, handle: Handle) -> bool {
        self.document
            .get_entity(handle)
            .is_some_and(|entity| matches!(entity, EntityType::Block(_) | EntityType::BlockEnd(_)))
    }

    /// Removes `handles` (and what they own, and what names them) and returns, when
    /// `collect_groups` is set, the groups holding any of `handles` as they were
    /// before the removal. BLOCK and ENDBLK markers among `handles` are skipped.
    fn remove_entities(
        &mut self,
        handles: &[Handle],
        respect_layer_locks: bool,
        lock_exempt: &HashSet<Handle>,
        collect_groups: bool,
    ) -> Vec<(Handle, Vec<Handle>)> {
        let erase_handles = self.handles_expanded_for_viewport_boundaries(handles);
        let mut memberships: Vec<(Handle, Vec<Handle>)> = Vec::new();
        let wanted: HashSet<Handle> = if collect_groups {
            handles
                .iter()
                .copied()
                .filter(|handle| !self.is_block_marker(*handle))
                .collect()
        } else {
            HashSet::default()
        };

        let mut handle_set: HashSet<Handle> = HashSet::default();
        let mut erased: Vec<(Handle, ChangeKind)> = Vec::new();
        let mut erased_owners: Vec<(Handle, Option<Handle>)> = Vec::new();
        let mut erase_associations: Vec<Handle> = Vec::new();
        let mut selection_changed = false;
        let mut hover_changed = false;

        for &h in &erase_handles {
            // A BLOCK or ENDBLK marker is not erased here: no change is recorded
            // for it, and it leaves only with its block definition.
            if self.is_block_marker(h) {
                continue;
            }
            // Objects on a locked layer can't be erased.
            if respect_layer_locks && !lock_exempt.contains(&h) && self.is_layer_locked(h) {
                continue;
            }
            let owner = self.owner_of_entity(h);
            let settings_handle = self.document.get_entity(h).and_then(|entity| match entity {
                EntityType::Extended(extended) => match &extended.data {
                    codec::entities::ExtendedEntityData::SectionObject(data)
                        if !data.settings_handle.is_null() =>
                    {
                        Some(data.settings_handle)
                    }
                    _ => None,
                },
                _ => None,
            });
            // Delta-undo: capture the removed entity so an undo can re-insert it.
            if self.is_recording_undo() {
                let before = self.document.get_entity_arc(h);
                self.record_undo_before(h, before);
                if let Some(settings_handle) = settings_handle {
                    let before = self.document.objects.get(&settings_handle).cloned();
                    self.record_undo_object_before(settings_handle, before);
                }
            }
            self.delete_solid_history(h);
            if let Some(settings_handle) = settings_handle {
                self.document.objects.remove(&settings_handle);
            }
            self.remember_removed_cache_categories(h);
            // A dimension's anonymous *D block goes with it (its block record and
            // sub-entities are recorded for undo when a recording is open).
            let has_anonymous_block = matches!(
                self.document.get_entity(h),
                Some(EntityType::Dimension(dimension))
                    if crate::modules::draw::modify::explode::is_anonymous_dimension_block(
                        &dimension.base().block_name
                    )
            );
            if has_anonymous_block {
                self.invalidate_dim_block_recorded(h);
            }
            self.document.remove_entity_arc(h);
            selection_changed |= self.selected.remove(&h);
            if self.hover_highlight == Some(h) {
                self.hover_highlight = None;
                hover_changed = true;
            }
            hover_changed |= self.constraint_hover_highlights.remove(&h);
            if self
                .constraint_hover_refs
                .iter()
                .any(|reference| reference.entity == h)
            {
                self.constraint_hover_refs.clear();
                self.constraint_hover_wires.clear();
                self.constraint_hover_highlights.clear();
                hover_changed = true;
            }
            self.hatches.remove(&h);
            self.images.remove(&h);
            self.meshes.remove(&h);
            self.block_meshes.remove(&h);
            self.solid_models.remove(&h);
            handle_set.insert(h);
            erased.push((h, ChangeKind::Removed));
            erased_owners.push((h, owner));
        }
        if !handle_set.is_empty() {
            self.drop_from_selected_order(&handle_set);
        }
        if selection_changed {
            self.bump_selection_set();
        } else if hover_changed {
            self.bump_selection();
        }
        // The link index (PF1-006) names what the erased entities own, the groups and
        // section managers that hold them, and the dimension associations, so the
        // erase makes no pass over the object table. It is read before anything below
        // rewrites an object, and the before-images come from the same reads. A group
        // that loses every member stays, with no members, as AutoCAD keeps it. The
        // groups a caller asked for are listed as they are before the rewrite.
        if !handle_set.is_empty() || collect_groups {
            let recording = self.is_recording_undo();
            let mut owned: Vec<Handle> = Vec::new();
            let mut touched: std::collections::BTreeSet<Handle> = Default::default();
            let mut group_handles: std::collections::BTreeSet<Handle> = Default::default();
            {
                let links = self.document.objects.links();
                erase_associations = links.associations();
                for target in &handle_set {
                    for &(object, link) in links.naming(*target) {
                        match link {
                            codec::ObjectLink::Owner => owned.push(object),
                            codec::ObjectLink::GroupMember | codec::ObjectLink::SectionMember => {
                                touched.insert(object);
                            }
                        }
                    }
                }
                owned.sort_unstable();
                // An object an erased entity owns leaves with it: it is not rewritten,
                // and it is not a group the caller is told about.
                let owned_set: HashSet<Handle> = owned.iter().copied().collect();
                touched.retain(|object| !owned_set.contains(object));
                if collect_groups {
                    for handle in &wanted {
                        for &(object, link) in links.naming(*handle) {
                            if link == codec::ObjectLink::GroupMember
                                && !owned_set.contains(&object)
                            {
                                group_handles.insert(object);
                            }
                        }
                    }
                }
            }
            let mut affected: Vec<(Handle, Option<ObjectType>)> = Vec::new();
            for handle in touched {
                if let Some(object) = self.document.objects.get(&handle) {
                    affected.push((handle, recording.then(|| object.clone())));
                }
            }
            for group in group_handles {
                if let Some(ObjectType::Group(group_object)) = self.document.objects.get(&group) {
                    memberships.push((group, group_object.entities.clone()));
                }
            }
            // A surviving entity that still names an owned object as its extension
            // dictionary keeps it: a BLOCK clone takes its source's dictionary and
            // then the source is erased. The object is re-owned by that entity, with
            // an undo before-image, and it and its subtree stay in the drawing. One
            // pass over the entities finds them, and only when something is owned.
            if !owned.is_empty() {
                let owned_set: HashSet<Handle> = owned.iter().copied().collect();
                let mut adopters: Vec<(Handle, Handle)> = Vec::new();
                for entity in self.document.entities() {
                    let entity_handle = entity.common().handle;
                    if handle_set.contains(&entity_handle) {
                        continue;
                    }
                    if let Some(dictionary) = entity.common().xdictionary_handle {
                        if owned_set.contains(&dictionary) {
                            adopters.push((dictionary, entity_handle));
                        }
                    }
                }
                // Lowest entity handle first, so the choice does not depend on the
                // table's iteration order when more than one entity names the object.
                adopters.sort_unstable_by_key(|(dictionary, entity)| {
                    (dictionary.value(), entity.value())
                });
                let mut adopted: HashSet<Handle> = HashSet::default();
                for (dictionary, entity) in adopters {
                    if !adopted.insert(dictionary) {
                        continue;
                    }
                    if recording {
                        let before = self.document.objects.get(&dictionary).cloned();
                        self.record_undo_object_before(dictionary, before);
                    }
                    if let Some(slot) = self
                        .document
                        .objects
                        .get_mut(&dictionary)
                        .and_then(codec::CadDocument::object_owner_slot_mut)
                    {
                        *slot = entity;
                    }
                }
                owned.retain(|handle| !adopted.contains(handle));
            }
            // What an owned dictionary holds (XRECORDs, sub-dictionaries) is owned by
            // it too. Entries owned elsewhere are shared, so they stay.
            let mut seen: HashSet<Handle> = owned.iter().copied().collect();
            let mut next = 0;
            while next < owned.len() {
                let parent = owned[next];
                next += 1;
                let children: Vec<Handle> = match self.document.objects.get(&parent) {
                    Some(ObjectType::Dictionary(dictionary)) => {
                        dictionary.entries.iter().map(|(_, child)| *child).collect()
                    }
                    _ => Vec::new(),
                };
                for child in children {
                    let held = self.document.objects.get(&child).is_some_and(|object| {
                        codec::CadDocument::object_owner_of(object) == Some(parent)
                    });
                    if held && seen.insert(child) {
                        owned.push(child);
                    }
                }
            }
            for handle in owned {
                if recording {
                    let before = self.document.objects.get(&handle).cloned();
                    self.record_undo_object_before(handle, before);
                }
                self.document.objects.remove(&handle);
            }
            for (handle, before) in affected {
                if recording {
                    self.record_undo_object_before(handle, before);
                }
                match self.document.objects.get_mut(&handle) {
                    Some(ObjectType::ClassObject(object)) => {
                        if let codec::objects::ClassObjectData::SectionManager(manager) =
                            &mut object.data
                        {
                            manager.sections.retain(|section| !handle_set.contains(section));
                        }
                    }
                    Some(ObjectType::Group(group)) => {
                        group.entities.retain(|h| !handle_set.contains(h));
                    }
                    _ => {}
                }
            }
        }
        // Deleting top-level entities/inserts leaves block definitions intact.
        // Report the exact erased handles so derived caches drop just those and
        // the resident set removes only their wires (bump_entities drops them
        // from the tessellation memos too).
        if !erased.is_empty() {
            self.invalidate_dependency_index();
            // The associations that survived the removal above are the ones the
            // refresh may act on, so the list is taken after it.
            erase_associations.retain(|handle| self.document.objects.contains_key(handle));
            self.pending_erase_associations =
                erase_keeps_association_pass().then_some(erase_associations);
            // An erased block member changes every INSERT of its definition (B1-007).
            self.bump_entities_for_block_scope(&erased, &erased_owners);
            self.pending_erase_associations = None;
        }
        memberships
    }

    /// Restore erased Arc-backed entities without re-linking their still-present
    /// block-record handles. Used by OOPS and history replay.
    pub fn restore_erased_entities(&mut self, entities: Vec<Arc<EntityType>>) -> Vec<Handle> {
        let mut restored = Vec::with_capacity(entities.len());
        let mut changes = Vec::with_capacity(entities.len());
        for entity in entities {
            let handle = entity.common().handle;
            if handle.is_null() || self.document.get_entity(handle).is_some() {
                continue;
            }
            if self.is_recording_undo() {
                self.record_undo_before(handle, None);
            }
            if self.document.restore_entity_arc(entity).is_some() {
                self.reseed_derived_caches(handle);
                restored.push(handle);
                changes.push((handle, ChangeKind::Added));
            }
        }
        if !changes.is_empty() {
            self.invalidate_dependency_index();
            self.bump_entities(&changes);
        }
        restored
    }

    /// Put restored entities back into the groups an ERASE took them out of. A
    /// member returns at the position it had in its group's list before the erase,
    /// unless it is already a member again.
    pub fn reattach_group_members(
        &mut self,
        groups: &[(Handle, Vec<Handle>)],
        restored: &[Handle],
    ) {
        for (group_handle, original) in groups {
            let Some(ObjectType::Group(group)) = self.document.objects.get(group_handle) else {
                continue;
            };
            let before = group.clone();
            let mut members = before.entities.clone();
            for (position, member) in original.iter().enumerate() {
                if restored.contains(member) && !members.contains(member) {
                    members.insert(position.min(members.len()), *member);
                }
            }
            if members == before.entities {
                continue;
            }
            self.record_undo_object_before(*group_handle, Some(ObjectType::Group(before)));
            if let Some(ObjectType::Group(group)) = self.document.objects.get_mut(group_handle) {
                group.entities = members;
            }
            self.invalidate_group_expansion();
            self.invalidate_dependency_index();
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn pe_url_of_reads_standard_hyperlink_xdata() {
        use codec::entities::Point;
        use codec::xdata::{ExtendedDataRecord, XDataValue};

        let mut doc = CadDocument::new();

        // An entity carrying a PE_URL hyperlink resolves to that link.
        let mut linked = Point::new();
        let mut rec = ExtendedDataRecord::new("PE_URL");
        rec.add_value(XDataValue::String("https://example.com/gui".to_string()));
        linked.common.extended_data.add_record(rec);
        let linked_handle = doc
            .add_entity(EntityType::Point(linked))
            .expect("linked entity added");
        assert_eq!(
            pe_url_of(doc.get_entity(linked_handle).unwrap()),
            Some("https://example.com/gui")
        );

        // No PE_URL record -> None.
        let plain_handle = doc
            .add_entity(EntityType::Point(Point::new()))
            .expect("plain entity added");
        assert_eq!(pe_url_of(doc.get_entity(plain_handle).unwrap()), None);

        // Empty string in the record -> None.
        let mut empty = Point::new();
        let mut empty_rec = ExtendedDataRecord::new("PE_URL");
        empty_rec.add_value(XDataValue::String(String::new()));
        empty_rec.add_value(XDataValue::String("https://description.invalid/".into()));
        empty.common.extended_data.add_record(empty_rec);
        let empty_handle = doc
            .add_entity(EntityType::Point(empty))
            .expect("empty-link entity added");
        assert_eq!(pe_url_of(doc.get_entity(empty_handle).unwrap()), None);
    }

    /// An erase that names a BLOCK marker among ordinary handles removes the
    /// ordinary handles, leaves the marker, and records no change for it.
    #[test]
    fn erase_skips_a_block_marker_mixed_into_the_erased_handles() {
        use codec::entities::{Line, Point};
        use codec::types::Vector3;

        let mut scene = Scene::new();
        let line = scene.add_entity(EntityType::Line(Line::from_points(
            Vector3::ZERO,
            Vector3::new(10.0, 0.0, 0.0),
        )));
        scene.define_block_raw(
            "MARKERTEST",
            Vector3::ZERO,
            vec![EntityType::Point(Point::new())],
        );
        let marker = scene
            .document
            .block_records
            .get("MARKERTEST")
            .expect("the block is defined")
            .block_entity_handle;
        assert!(scene.document.get_entity(marker).is_some());

        scene.begin_undo_recording();
        scene.erase_entities(&[marker, line]);
        let recording = scene
            .take_undo_recording()
            .expect("the recording stays open");
        let (entities, _, _, _) = recording.into_recorded_images();
        let recorded: Vec<Handle> = entities.iter().map(|(handle, _)| *handle).collect();

        assert!(
            scene.document.get_entity(line).is_none(),
            "the ordinary handle is erased"
        );
        assert!(
            scene.document.get_entity(marker).is_some(),
            "the marker stays"
        );
        assert!(
            recorded.contains(&line),
            "the erased line is recorded for undo"
        );
        assert!(
            !recorded.contains(&marker),
            "no change is recorded for the marker"
        );
    }

    use super::*;

    /// L1-018 timing (ignored; run in release): QSELECT by Length over 100,000
    /// lines, and by a geometry field that has no direct numeric path (Delta X).
    #[test]
    #[ignore]
    fn perf_l1_018_qselect_over_100k_candidates() {
        use crate::app::{QSelectMode, QSelectOp, QSelectScope};
        use codec::entities::Line;
        use codec::types::Vector3;

        let mut scene = Scene::new();
        let mut lines = Vec::with_capacity(100_000);
        for k in 0..100_000usize {
            let x = k as f64;
            let run = (k % 200) as f64;
            lines.push(EntityType::Line(Line::from_points(
                Vector3::new(x, 0.0, 0.0),
                Vector3::new(x + run, 0.0, 0.0),
            )));
        }
        scene.add_entities(lines);
        let expected = (0..100_000usize).filter(|k| (k % 200) as f64 > 100.0).count();
        let start = std::time::Instant::now();
        let selected = scene.qselect(
            QSelectScope::CurrentSpace,
            Some("Line"),
            Some("length"),
            QSelectOp::Gt,
            "100",
            QSelectMode::Include,
            false,
        );
        let length_ms = start.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(selected, expected);
        let start = std::time::Instant::now();
        let selected = scene.qselect(
            QSelectScope::CurrentSpace,
            Some("Line"),
            Some("delta_x"),
            QSelectOp::Gt,
            "100",
            QSelectMode::Include,
            false,
        );
        let delta_ms = start.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(selected, expected);
        println!("[perf] L1-018 qselect 100k lines: length {length_ms:.1} ms, delta_x {delta_ms:.1} ms");
    }

    /// A QSELECT by a geometry property reads the drawing's text style names once
    /// for the whole selection, not once per candidate, and selects what a
    /// per-entity test selects.
    #[test]
    fn qselect_by_a_geometry_property_reads_the_text_style_names_once() {
        use crate::app::{QSelectMode, QSelectOp, QSelectScope};
        use codec::entities::Line;
        use codec::types::Vector3;

        let mut scene = Scene::new();
        for k in 0..300 {
            let x = k as f64;
            let run = (k % 5) as f64 + 1.0;
            scene.add_entity(EntityType::Line(Line::from_points(
                Vector3::new(x, 0.0, 0.0),
                Vector3::new(x + run, 0.0, 0.0),
            )));
        }
        TEXT_STYLE_NAME_LIST_BUILDS.with(|builds| builds.set(0));
        let selected = scene.qselect(
            QSelectScope::CurrentSpace,
            None,
            Some("delta_x"),
            QSelectOp::Gt,
            "3",
            QSelectMode::Include,
            false,
        );
        assert_eq!(selected, 120, "the lines whose run is 4 or 5 units");
        assert!(
            TEXT_STYLE_NAME_LIST_BUILDS.with(|builds| builds.get()) <= 1,
            "the text style names are read at most once for the selection, not once per line \
             (a plain line's geometry field is read directly, so it reads none)"
        );
    }

    #[test]
    fn bulk_selection_matches_selecting_one_at_a_time() {
        use codec::entities::Line;
        use codec::types::Vector3;

        let build = || {
            let mut scene = Scene::new();
            let handles: Vec<_> = (0..40)
                .map(|k| {
                    let x = k as f64;
                    scene.add_entity(EntityType::Line(Line::from_points(
                        Vector3::new(x, 0.0, 0.0),
                        Vector3::new(x + 1.0, 0.0, 0.0),
                    )))
                })
                .collect();
            (scene, handles)
        };

        // Picked in an order that is neither creation nor handle order.
        let picked = |handles: &[Handle]| -> Vec<Handle> {
            let mut order: Vec<_> = handles.iter().copied().collect();
            order.reverse();
            order.retain(|h| h.value() % 3 != 0);
            order
        };

        let (mut one_at_a_time, handles) = build();
        let order = picked(&handles);
        for &handle in &order {
            one_at_a_time.select_entity(handle, false);
        }

        let (mut in_bulk, handles) = build();
        in_bulk.select_entities(&picked(&handles));

        assert_eq!(
            in_bulk.selected_handles_in_order(),
            one_at_a_time.selected_handles_in_order(),
            "the bulk path must select the same entities in the same order",
        );

        // And removing a subset must agree too.
        let drop: Vec<_> = order.iter().copied().take(7).collect();
        for &handle in &drop {
            one_at_a_time.deselect_entity(handle);
        }
        in_bulk.deselect_entities(&drop);
        assert_eq!(
            in_bulk.selected_handles_in_order(),
            one_at_a_time.selected_handles_in_order(),
            "the bulk removal must leave the same selection in the same order",
        );
    }

    #[test]
    fn a_leader_and_its_note_are_picked_erased_and_copied_separately() {
        use codec::entities::{Leader, MText};
        use codec::types::Vector3;

        let mut scene = Scene::new();
        let note = scene.add_entity(EntityType::MText(MText {
            value: "NOTE".to_string(),
            insertion_point: Vector3::new(9.0, 8.0, 0.0),
            height: 2.5,
            ..Default::default()
        }));
        let mut leader = Leader::default();
        leader.annotation_handle = note;
        let leader = scene.add_entity(EntityType::Leader(leader));

        // A pick on either object selects that object alone (pick count 1).
        scene.select_entity(leader, true);
        assert_eq!(scene.selected_handles_in_order(), vec![leader]);
        scene.select_entity(note, true);
        assert_eq!(scene.selected_handles_in_order(), vec![note]);

        // The association is data and survives selection.
        let Some(EntityType::Leader(linked)) = scene.document.get_entity(leader) else {
            panic!("the leader is still in the drawing");
        };
        assert_eq!(linked.annotation_handle, note);

        // COPY of the leader alone copies the leader alone.
        scene.deselect_all();
        let copies = scene.copy_entities(
            &[leader],
            &crate::command::EntityTransform::Translate(glam::DVec3::new(20.0, 0.0, 0.0)),
        );
        assert_eq!(copies.len(), 1, "only the leader is copied");
        assert!(scene.document.get_entity(note).is_some());
        assert!(scene.document.get_entity(copies[0]).is_some_and(|entity| {
            matches!(entity, EntityType::Leader(_))
        }));

        // ERASE of the leader alone leaves the note in the drawing.
        scene.erase_entities(&[leader]);
        assert!(scene.document.get_entity(leader).is_none());
        assert!(scene.document.get_entity(note).is_some());
    }

    #[test]
    fn adding_a_type_already_present_reuses_the_list() {
        use codec::entities::{Circle, EntityType, Line};
        use codec::types::Vector3;
        use std::sync::Arc;

        let line = || {
            EntityType::Line(Line::from_points(
                Vector3::new(0.0, 0.0, 0.0),
                Vector3::new(1.0, 0.0, 0.0),
            ))
        };
        let mut scene = Scene::new();
        scene.add_entity(line());
        let first = scene.entity_type_names_in_layout();

        scene.add_entity(line());
        let second = scene.entity_type_names_in_layout();
        assert!(
            Arc::ptr_eq(&first, &second),
            "a second line changes no type name, so the list must be reused",
        );

        scene.add_entity(EntityType::Circle(Circle::new()));
        let third = scene.entity_type_names_in_layout();
        assert_eq!(third.as_slice(), ["Circle", "Line"], "a new type must appear");

        // The incremental answer has to be the answer a full walk gives.
        scene.layout_type_names_cache.borrow_mut().take();
        assert_eq!(
            scene.entity_type_names_in_layout().as_slice(),
            third.as_slice(),
            "folding edits in must match rebuilding from scratch",
        );
    }

    #[test]
    fn changing_an_entity_type_rebuilds_the_type_names() {
        use codec::entities::{Circle, EntityType, Line};
        use codec::types::Vector3;

        let mut scene = Scene::new();
        let handle = scene.add_entity(EntityType::Line(Line::from_points(
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(1.0, 0.0, 0.0),
        )));
        assert_eq!(scene.entity_type_names_in_layout().as_slice(), ["Line"]);

        let mut circle = Circle::new();
        circle.common.handle = handle;
        assert!(scene.update_entity(EntityType::Circle(circle)));
        assert_eq!(scene.entity_type_names_in_layout().as_slice(), ["Circle"]);
    }

    #[test]
    fn layout_type_cache_reuses_and_invalidates_on_edits_undo_and_layout() {
        use codec::entities::{Circle, EntityType, Line};
        use codec::types::Vector3;
        use std::sync::Arc;

        let mut scene = Scene::new();
        let empty = scene.entity_type_names_in_layout();
        assert!(empty.is_empty());
        assert!(Arc::ptr_eq(&empty, &scene.entity_type_names_in_layout()));
        scene.add_entity(EntityType::Line(Line::from_points(
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(1.0, 0.0, 0.0),
        )));
        let lines = scene.entity_type_names_in_layout();
        assert_eq!(lines.as_slice(), ["Line"]);
        assert!(Arc::ptr_eq(&lines, &scene.entity_type_names_in_layout()));
        let circle = scene.add_entity(EntityType::Circle(Circle::new()));
        let before = scene.document.get_entity_arc(circle);
        assert_eq!(
            scene.entity_type_names_in_layout().as_slice(),
            ["Circle", "Line"]
        );
        scene.erase_entities(&[circle]);
        assert_eq!(scene.entity_type_names_in_layout().as_slice(), ["Line"]);
        let changes = scene.apply_entity_delta(&[(circle, before, None)], true);
        scene.bump_entities(&changes);
        assert_eq!(
            scene.entity_type_names_in_layout().as_slice(),
            ["Circle", "Line"]
        );
        scene.set_current_layout("Layout1".to_owned());
        assert!(scene.entity_type_names_in_layout().is_empty());
        scene.set_current_layout("Model".to_owned());
        assert_eq!(
            scene.entity_type_names_in_layout().as_slice(),
            ["Circle", "Line"]
        );
    }

    #[test]
    fn selection_fingerprint_tracks_final_set_only() {
        let mut scene = Scene::default();
        let first = Handle::new(1);
        let second = Handle::new(2);
        scene.select_entity(first, false);
        scene.select_entity(second, false);
        let fingerprint = scene.selection_fingerprint();
        assert!(!scene.selection_fingerprint_dirty);

        scene.deselect_all();
        scene.select_entity(second, false);
        scene.select_entity(first, false);
        assert!(scene.selection_fingerprint_dirty);
        assert_eq!(scene.selection_fingerprint(), fingerprint);

        scene.set_hover_highlight(Some(Handle::new(3)));
        assert!(!scene.selection_fingerprint_dirty);
        assert_eq!(scene.selection_fingerprint(), fingerprint);
    }

    #[test]
    fn erasing_one_entity_at_a_time_makes_no_object_table_pass() {
        use codec::entities::Line;
        use codec::objects::XRecord;
        use codec::types::Vector3;

        let mut scene = Scene::new();
        for k in 0..5_000u64 {
            scene
                .document
                .objects
                .insert(Handle::new(0x10_0000 + k), ObjectType::XRecord(XRecord::new()));
        }
        let lines: Vec<EntityType> = (0..2_000)
            .map(|k| {
                let x = k as f64;
                EntityType::Line(Line::from_points(
                    Vector3::new(x, 0.0, 0.0),
                    Vector3::new(x + 1.0, 0.0, 0.0),
                ))
            })
            .collect();
        let handles = scene.add_entities(lines);

        OBJECT_TABLE_WALKS.with(|walks| walks.set(0));
        let builds = scene.document.objects.full_builds();
        for handle in &handles {
            scene.erase_entities(&[*handle]);
        }
        assert_eq!(
            OBJECT_TABLE_WALKS.with(|walks| walks.get()),
            0,
            "an erase makes no pass over the object table",
        );
        assert_eq!(
            scene.document.objects.full_builds(),
            builds,
            "an erase reads the link index without rebuilding it",
        );
        assert!(scene.document.entities().next().is_none());
    }

    #[test]
    fn erasing_a_large_selection_rewrites_the_selection_order_in_one_pass() {
        use codec::entities::Line;
        use codec::types::Vector3;

        let mut scene = Scene::new();
        let lines: Vec<EntityType> = (0..20_000)
            .map(|k| {
                let x = k as f64;
                EntityType::Line(Line::from_points(
                    Vector3::new(x, 0.0, 0.0),
                    Vector3::new(x + 1.0, 0.0, 0.0),
                ))
            })
            .collect();
        let handles = scene.add_entities(lines);
        scene.select_entities(&handles);
        let before = scene.selected_handles_in_order();
        assert_eq!(before.len(), handles.len());

        let doomed: HashSet<Handle> = handles.iter().copied().step_by(10).collect();
        let expected: Vec<Handle> = before
            .iter()
            .copied()
            .filter(|handle| !doomed.contains(handle))
            .collect();
        let doomed_list: Vec<Handle> = doomed.iter().copied().collect();

        SELECTED_ORDER_VISITS.with(|visits| visits.set(0));
        scene.erase_entities(&doomed_list);
        let visits = SELECTED_ORDER_VISITS.with(|visits| visits.get());

        assert_eq!(
            scene.selected_handles_in_order(),
            expected,
            "the surviving selection keeps its previous order",
        );
        assert!(
            visits <= before.len(),
            "erasing {} of {} selected entities examined {visits} selection entries; \
             one pass examines {}",
            doomed.len(),
            before.len(),
            before.len(),
        );

        let all = scene.selected_handles_in_order();
        scene.erase_entities(&all);
        assert!(scene.selected.is_empty());
        assert!(scene.selected_order.is_empty());
    }

    /// A drawing of `objects` XRecord objects and `lines` lines, in that order.
    fn scene_with_objects_and_lines(objects: u64, lines: usize) -> (Scene, Vec<Handle>) {
        use codec::entities::Line;
        use codec::objects::XRecord;
        use codec::types::Vector3;

        let mut scene = Scene::new();
        for k in 0..objects {
            scene
                .document
                .objects
                .insert(Handle::new(0x10_0000 + k), ObjectType::XRecord(XRecord::new()));
        }
        let entities: Vec<EntityType> = (0..lines)
            .map(|k| {
                let x = k as f64;
                EntityType::Line(Line::from_points(
                    Vector3::new(x, 0.0, 0.0),
                    Vector3::new(x + 1.0, 0.0, 0.0),
                ))
            })
            .collect();
        let handles = scene.add_entities(entities);
        (scene, handles)
    }

    /// PF1-006: 1,000 entities erased in one call make no pass over the object
    /// table, and leave the drawing as 1,000 single erases do.
    #[test]
    fn erasing_a_thousand_entities_in_one_call_makes_no_object_table_pass_and_matches_one_by_one() {
        let (mut batch, handles) = scene_with_objects_and_lines(1_000, 1_000);
        let (mut one_by_one, same) = scene_with_objects_and_lines(1_000, 1_000);
        assert_eq!(handles, same);

        OBJECT_TABLE_WALKS.with(|walks| walks.set(0));
        let builds = batch.document.objects.full_builds();
        batch.erase_entities(&handles);
        assert_eq!(
            OBJECT_TABLE_WALKS.with(|walks| walks.get()),
            0,
            "one erase call makes no pass over the object table",
        );
        assert_eq!(batch.document.objects.full_builds(), builds);

        for handle in &handles {
            one_by_one.erase_entities(&[*handle]);
        }
        assert_eq!(
            document_snapshot_for_tests(&batch),
            document_snapshot_for_tests(&one_by_one),
            "one call and one-by-one leave the same document",
        );
        assert!(batch.document.entities().next().is_none());
    }

    /// PF1-006 timing (ignored; run in release on one thread): 1,000 entities in a
    /// drawing of 100,000 objects, erased one at a time and then in one call.
    #[test]
    #[ignore]
    fn perf_pf1_006_erase_1000_with_100k_objects() {
        let (mut one_by_one, handles) = scene_with_objects_and_lines(100_000, 1_000);
        let start = std::time::Instant::now();
        for handle in &handles {
            one_by_one.erase_entities(&[*handle]);
        }
        let one_by_one_ms = start.elapsed().as_secs_f64() * 1000.0;

        let (mut batch, handles) = scene_with_objects_and_lines(100_000, 1_000);
        let start = std::time::Instant::now();
        batch.erase_entities(&handles);
        let batch_ms = start.elapsed().as_secs_f64() * 1000.0;

        assert!(one_by_one.document.entities().next().is_none());
        assert!(batch.document.entities().next().is_none());
        println!(
            "[perf] PF1-006 1000 entities, 100k objects: one at a time {one_by_one_ms:.1} ms, one call {batch_ms:.1} ms"
        );
    }
}

/// The properties SELECTSIMILAR matches an entity on, for a SELECTSIMILARMODE
/// value: Color (1), Layer (2), Linetype (4), Linetype scale (8), Lineweight (16)
/// and Name, the object type (128). Plot style (32) and object style (64) are not
/// stored on entities here, so they add nothing to the key.
fn similar_key(entity: &EntityType, mode: u32) -> Vec<String> {
    let common = entity.common();
    let mut key = Vec::new();
    if mode & 1 != 0 {
        key.push(format!("color {:?}", common.color));
    }
    if mode & 2 != 0 {
        key.push(format!("layer {}", common.layer));
    }
    if mode & 4 != 0 {
        key.push(format!("linetype {}", common.linetype));
    }
    if mode & 8 != 0 {
        key.push(format!("linetype-scale {}", common.linetype_scale.to_bits()));
    }
    if mode & 16 != 0 {
        key.push(format!("lineweight {:?}", common.line_weight));
    }
    if mode & 128 != 0 {
        key.push(format!(
            "type {}",
            crate::entities::traits::entity_type_name(entity)
        ));
    }
    key
}
