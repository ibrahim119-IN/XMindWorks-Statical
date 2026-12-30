use super::{FindMatchKey, FindScope, Message, OpenCADStudio};
use crate::app::control::text_ops::{
    decode_dxf_escapes, entity_text_matches, TextFilter, TextMatcher,
};
use codec::EntityType;
use iced::Task;

impl OpenCADStudio {
    pub(super) fn open_find_replace(&mut self) -> Task<Message> {
        self.find_replace.current_match = None;
        self.find_replace.status.clear();
        self.active_modal = Some(super::ModalKind::FindReplace);
        self.modal_offset = iced::Vector::ZERO;
        self.modal_resize = iced::Vector::ZERO;
        iced::widget::operation::focus(iced::widget::Id::new(
            crate::ui::window::find_replace::FIND_INPUT_ID,
        ))
    }

    pub(super) fn find_replace_search_changed(&mut self, value: String) {
        self.find_replace.search = value;
        self.find_replace.current_match = None;
        self.find_replace.status.clear();
    }

    pub(super) fn find_replace_replacement_changed(&mut self, value: String) {
        self.find_replace.replacement = value;
    }

    /// An option or the Search in choice changed: the current match and the
    /// status belong to the old search, so both are cleared.
    fn find_replace_option_changed(&mut self) {
        self.find_replace.current_match = None;
        self.find_replace.status.clear();
    }

    pub(super) fn find_replace_set_match_case(&mut self, on: bool) {
        self.find_replace.match_case = on;
        self.find_replace_option_changed();
    }

    pub(super) fn find_replace_set_whole_word(&mut self, on: bool) {
        self.find_replace.whole_word = on;
        self.find_replace_option_changed();
    }

    pub(super) fn find_replace_set_wildcards(&mut self, on: bool) {
        self.find_replace.wildcards = on;
        self.find_replace_option_changed();
    }

    pub(super) fn find_replace_set_scope(&mut self, scope: FindScope) {
        self.find_replace.scope = scope;
        self.find_replace_option_changed();
    }

    /// The matcher the dialog's options describe. Accents count as written, as
    /// the drawing shows them; the search is trimmed as it always was.
    fn find_matcher(&self) -> TextMatcher {
        TextMatcher::new(
            self.find_replace.search.trim().to_string(),
            self.find_replace.match_case,
            self.find_replace.whole_word,
            false,
        )
        .with_wildcards(self.find_replace.wildcards)
    }

    /// What the Search in choice covers.
    fn find_filter(&self, i: usize) -> TextFilter {
        self.text_scope_filter(i, self.find_replace.scope)
    }

    /// The objects a text search or spelling check covers for `scope`.
    pub(super) fn text_scope_filter(&self, i: usize, scope: FindScope) -> TextFilter {
        match scope {
            FindScope::EntireDrawing => TextFilter::whole_drawing(),
            FindScope::CurrentLayout => TextFilter {
                scope: "active_space".to_string(),
                ..TextFilter::default()
            },
            FindScope::Selection => TextFilter {
                scope: "all".to_string(),
                handles: Some(
                    self.tabs[i]
                        .scene
                        .selected_entities()
                        .into_iter()
                        .map(|(handle, _)| handle)
                        .collect(),
                ),
                ..TextFilter::default()
            },
        }
    }

    /// The status line for a search that cannot run (an unsupported wildcard).
    fn find_pattern_error(&self) -> Option<String> {
        self.find_matcher().wildcard_error()
    }

    pub(super) fn find_replace_next(&mut self) {
        if let Some(message) = self.find_pattern_error() {
            self.find_replace.current_match = None;
            self.find_replace.status = message;
            return;
        }
        let i = self.active_tab;
        let matches = self.find_navigation_matches(i);
        if matches.is_empty() {
            self.find_replace.current_match = None;
            self.find_replace.status = no_match_status(&self.find_replace.search);
            return;
        }

        let start = self
            .find_replace
            .current_match
            .and_then(|current| matches.iter().position(|candidate| *candidate == current))
            .map_or(0, |current| (current + 1) % matches.len());
        for offset in 0..matches.len() {
            let index = (start + offset) % matches.len();
            let target = matches[index];
            let centered = match target {
                FindMatchKey::Entity(handle) => self.tabs[i].scene.center_camera_on_entity(handle),
                FindMatchKey::BlockEntityInInsert { entity, insert } => self.tabs[i]
                    .scene
                    .center_camera_on_block_entity(insert, entity),
                FindMatchKey::InsertAttribute { insert, index } => self.tabs[i]
                    .scene
                    .center_camera_on_insert_attribute(insert, index),
            };
            if !centered {
                continue;
            }

            self.find_replace.current_match = Some(target);
            self.find_replace.status = crate::tf!(
                "{} of {} — {}",
                index + 1,
                matches.len(),
                match_label(target)
            )
            .into_owned();
            self.tabs[i].scene.deselect_all();
            self.tabs[i]
                .scene
                .select_entity(match_owner_handle(target), false);
            self.refresh_properties();
            return;
        }

        self.find_replace.current_match = None;
        self.find_replace.status = no_match_status(&self.find_replace.search);
    }

    /// Replace Found: one occurrence in the current match (or the first match),
    /// as one undo step.
    pub(super) fn find_replace_one(&mut self) {
        if let Some(message) = self.find_pattern_error() {
            self.find_replace.status = message;
            return;
        }
        let i = self.active_tab;
        let matches = self.find_text_matches(i);
        let Some(target) = self
            .find_replace
            .current_match
            .filter(|current| {
                matches.iter().any(|candidate| {
                    match_document_handle(*candidate) == match_document_handle(*current)
                })
            })
            .or_else(|| matches.first().copied())
        else {
            self.find_replace.current_match = None;
            self.find_replace.status = no_match_status(&self.find_replace.search);
            return;
        };

        if match_is_locked(&self.tabs[i].scene, target) {
            self.find_replace.status =
                crate::t!("The matching object is on a locked layer.").into_owned();
            return;
        }
        let matcher = self.find_matcher();
        let search = self.find_replace.search.clone();
        let replacement = self.find_replace.replacement.clone();
        let replaced = match target {
            FindMatchKey::InsertAttribute { insert, index } => {
                self.replace_insert_attribute_once(i, insert, index, &matcher, &replacement)
            }
            other => {
                let filter = TextFilter {
                    scope: "all".to_string(),
                    handles: Some(vec![match_document_handle(other)]),
                    ..TextFilter::default()
                };
                self.apply_text_replace(
                    i,
                    &[(matcher, replacement)],
                    &filter,
                    false,
                    false,
                    true,
                    "FIND/REPLACE",
                )
                .ok()
                .and_then(|result| result["replaced"].as_u64())
                .unwrap_or(0) as usize
            }
        };
        if replaced == 0 {
            self.find_replace.current_match = None;
            self.find_replace.status = no_match_status(&search);
            return;
        }

        self.find_replace.current_match = None;
        let remaining = self.find_text_matches(i).len();
        self.find_replace.status = crate::tf!(
            "Replaced 1 occurrence in {}; {remaining} matching object(s) remain.",
            match_label(target); remaining = remaining
        )
        .into_owned();
        self.refresh_properties();
    }

    /// Replace the first occurrence in one block attribute, as one undo step.
    pub(super) fn replace_insert_attribute_once(
        &mut self,
        i: usize,
        insert: codec::Handle,
        index: usize,
        matcher: &TextMatcher,
        replacement: &str,
    ) -> usize {
        let value = match self.tabs[i].scene.document.get_entity(insert) {
            Some(EntityType::Insert(entity)) => entity
                .attributes
                .get(index)
                .map(|a| a.get_value().to_string()),
            _ => None,
        };
        let Some(value) = value else {
            return 0;
        };
        let (new_value, count) = matcher.replace_all_in(&value, replacement, false);
        if count == 0 {
            return 0;
        }
        self.push_undo_snapshot(i, "FIND/REPLACE");
        if let Some(EntityType::Insert(entity)) = self.tabs[i].scene.document.get_entity_mut(insert)
        {
            if let Some(attribute) = entity.attributes.get_mut(index) {
                attribute.set_value(new_value);
            }
        }
        if self.tabs[i].scene.entity_belongs_to_active_space(insert) {
            self.invalidate_property_targets(i, &[insert]);
        } else {
            self.tabs[i].scene.bump_geometry();
        }
        self.tabs[i].dirty = true;
        count
    }

    /// Replace All: every occurrence in every object the Search in choice
    /// covers, off locked layers, as one undo step.
    pub(super) fn find_replace_all(&mut self) {
        if let Some(message) = self.find_pattern_error() {
            self.find_replace.status = message;
            return;
        }
        let i = self.active_tab;
        if self.find_text_matches(i).is_empty() {
            self.find_replace.current_match = None;
            self.find_replace.status = no_match_status(&self.find_replace.search);
            return;
        }

        let matcher = self.find_matcher();
        let replacement = self.find_replace.replacement.clone();
        let filter = self.find_filter(i);
        let search = self.find_replace.search.clone();
        let result = self.apply_text_replace(
            i,
            &[(matcher, replacement)],
            &filter,
            true,
            false,
            true,
            "FIND/REPLACE ALL",
        );
        self.find_replace.current_match = None;
        match result {
            Ok(result) => {
                let replaced = result["replaced"].as_u64().unwrap_or(0);
                let objects = result["entities_changed"].as_u64().unwrap_or(0);
                self.find_replace.status = if replaced == 0 {
                    no_match_status(&search)
                } else {
                    crate::tf!(
                        "Replaced {replaced} occurrence(s) in {objects} object(s).",
                        replaced = replaced,
                        objects = objects
                    )
                    .into_owned()
                };
            }
            Err(error) => {
                self.find_replace.status = error["error"].as_str().unwrap_or_default().to_string();
            }
        }
        self.refresh_properties();
    }

    /// The find targets the dialog lists, visible ones first: every entity the
    /// Search in choice covers whose own text matches, and each block attribute
    /// that matches.
    fn find_text_matches(&self, i: usize) -> Vec<FindMatchKey> {
        let matcher = self.find_matcher();
        if matcher.search.is_empty() || matcher.wildcard_error().is_some() {
            return Vec::new();
        }
        let scene = &self.tabs[i].scene;
        let doc = &scene.document;
        let filter = self.find_filter(i);
        let mut visible = Vec::new();
        let mut definitions = Vec::new();
        for entity in doc.entities() {
            if !filter.allows(scene, entity) {
                continue;
            }
            let handle = entity.common().handle;
            let bucket = if scene.entity_belongs_to_active_space(handle) {
                &mut visible
            } else {
                &mut definitions
            };
            if let EntityType::Insert(insert) = entity {
                for (index, attribute) in insert.attributes.iter().enumerate() {
                    let raw = attribute.get_value();
                    if matcher.matches_text_or_raw(&decode_dxf_escapes(raw), raw) {
                        bucket.push(FindMatchKey::InsertAttribute {
                            insert: insert.common.handle,
                            index,
                        });
                    }
                }
            } else if entity_text_matches(entity, doc, &matcher) {
                bucket.push(FindMatchKey::Entity(handle));
            }
        }
        visible.extend(definitions);
        visible
    }

    fn find_navigation_matches(&self, i: usize) -> Vec<FindMatchKey> {
        let scene = &self.tabs[i].scene;
        let mut matches = Vec::new();
        for target in self.find_text_matches(i) {
            let owner = match_owner_handle(target);
            if scene.entity_belongs_to_active_space(owner) {
                matches.push(target);
                continue;
            }

            let FindMatchKey::Entity(entity) = target else {
                continue;
            };
            for candidate in scene.document.entities() {
                let EntityType::Insert(insert) = candidate else {
                    continue;
                };
                if !scene.entity_belongs_to_active_space(insert.common.handle) {
                    continue;
                }
                let mut visited = Vec::new();
                if block_contains_entity(&scene.document, &insert.block_name, entity, &mut visited)
                {
                    matches.push(FindMatchKey::BlockEntityInInsert {
                        entity,
                        insert: insert.common.handle,
                    });
                }
            }
        }
        matches
    }

    /// The handles of the entities the command-line FIND lists or replaces in:
    /// every entity whose own text matches (and every INSERT with a matching
    /// attribute), in drawing order. Case-insensitive, as FIND always was.
    pub(crate) fn find_text_handles(&self, i: usize, search: &str) -> Vec<codec::Handle> {
        let matcher = TextMatcher::new(search.trim().to_string(), false, false, false);
        let scene = &self.tabs[i].scene;
        let doc = &scene.document;
        let mut handles = Vec::new();
        for entity in doc.entities() {
            let handle = entity.common().handle;
            let hit = match entity {
                EntityType::Insert(insert) => insert.attributes.iter().any(|attribute| {
                    let raw = attribute.get_value();
                    matcher.matches_text_or_raw(&decode_dxf_escapes(raw), raw)
                }),
                _ => entity_text_matches(entity, doc, &matcher),
            };
            if hit {
                handles.push(handle);
            }
        }
        handles
    }
}

fn no_match_status(search: &str) -> String {
    if search.trim().is_empty() {
        crate::t!("Enter text to find.").into_owned()
    } else {
        crate::tf!("\"{search}\" was not found.", search = search).into_owned()
    }
}

fn match_is_locked(scene: &crate::scene::Scene, target: FindMatchKey) -> bool {
    scene.is_layer_locked(match_owner_handle(target))
        || scene.is_layer_locked(match_document_handle(target))
}

pub(super) fn match_label(target: FindMatchKey) -> String {
    match target {
        FindMatchKey::Entity(handle) => crate::tf!("handle {:X}", handle.value()).into_owned(),
        FindMatchKey::BlockEntityInInsert { entity, insert } => {
            crate::tf!("block {:X}, text {:X}", insert.value(), entity.value()).into_owned()
        }
        FindMatchKey::InsertAttribute { insert, index } => {
            crate::tf!("block {:X}, attribute {}", insert.value(), index + 1).into_owned()
        }
    }
}

fn match_owner_handle(target: FindMatchKey) -> codec::Handle {
    match target {
        FindMatchKey::Entity(handle) => handle,
        FindMatchKey::BlockEntityInInsert { insert, .. } => insert,
        FindMatchKey::InsertAttribute { insert, .. } => insert,
    }
}

fn match_document_handle(target: FindMatchKey) -> codec::Handle {
    match target {
        FindMatchKey::Entity(handle) => handle,
        FindMatchKey::BlockEntityInInsert { entity, .. } => entity,
        FindMatchKey::InsertAttribute { insert, .. } => insert,
    }
}

fn block_contains_entity(
    document: &codec::CadDocument,
    block_name: &str,
    target: codec::Handle,
    visited: &mut Vec<String>,
) -> bool {
    if visited
        .iter()
        .any(|name| name.eq_ignore_ascii_case(block_name))
    {
        return false;
    }
    let Some(record) = document
        .block_records
        .iter()
        .find(|record| record.name.eq_ignore_ascii_case(block_name))
    else {
        return false;
    };
    visited.push(record.name.clone());
    let found = record.entity_handles.iter().any(|handle| {
        if *handle == target {
            return true;
        }
        matches!(
            document.get_entity(*handle),
            Some(EntityType::Insert(insert))
                if block_contains_entity(document, &insert.block_name, target, visited)
        )
    });
    visited.pop();
    found
}

#[cfg(test)]
mod tests {
    use crate::app::test_outcome::succeeds;
    use super::super::{FindScope, Message, OpenCADStudio};
    use codec::entities::{
        AttributeDefinition, AttributeEntity, Dimension, DimensionLinear, Insert, MText,
        MultiLeader, Table, Text,
    };
    use codec::types::Vector3;
    use codec::{EntityType, Handle};

    fn fresh_app() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app
    }

    fn add(app: &mut OpenCADStudio, entity: EntityType) -> Handle {
        let i = app.active_tab;
        app.tabs[i].scene.add_entity(entity)
    }

    fn text_entity(value: &str) -> EntityType {
        let mut text = Text::new();
        text.value = value.to_string();
        EntityType::Text(text)
    }

    fn value_of(app: &OpenCADStudio, handle: Handle) -> String {
        match app.tabs[app.active_tab].scene.document.get_entity(handle) {
            Some(EntityType::Text(text)) => text.value.clone(),
            Some(EntityType::MText(text)) => text.value.clone(),
            Some(EntityType::AttributeDefinition(a)) => a.default_value.clone(),
            other => panic!("unexpected entity {other:?}"),
        }
    }

    fn set_search(app: &mut OpenCADStudio, find: &str, replacement: &str) {
        let _ = app.update(Message::FindReplaceSearchChanged(find.to_string()));
        let _ = app.update(Message::FindReplaceReplacementChanged(
            replacement.to_string(),
        ));
    }

    fn status(app: &OpenCADStudio) -> String {
        app.find_replace.status.clone()
    }

    /// Replace All changes TEXT, MTEXT (keeping its format codes) and block
    /// attribute values together, as one undo step.
    #[test]
    fn replace_all_changes_text_mtext_and_attributes_and_undoes_in_one_step() {
        let mut app = fresh_app();
        let text = add(&mut app, text_entity("cat sat"));
        let mut mtext = MText::new();
        mtext.value = "{\\fArial|b1;cat} and cat".to_string();
        let mtext = add(&mut app, EntityType::MText(mtext));
        let mut insert = Insert::new("BLK", Vector3::new(0.0, 0.0, 0.0));
        insert
            .attributes
            .push(AttributeEntity::new("TAG".to_string(), "cat".to_string()));
        let insert = add(&mut app, EntityType::Insert(insert));

        set_search(&mut app, "cat", "dog");
        let _ = app.update(Message::FindReplaceAll);

        assert_eq!(value_of(&app, text), "dog sat");
        // The MTEXT is re-serialised around its parsed runs: the font code and
        // the plain text are what must hold.
        let mtext_value = value_of(&app, mtext);
        assert!(mtext_value.contains("\\fArial|b1;dog}"), "{mtext_value}");
        assert_eq!(
            codec::entities::mtext_format::parse_mtext(&mtext_value, true).to_plain_text(),
            "dog and dog"
        );
        let Some(EntityType::Insert(entity)) =
            app.tabs[app.active_tab].scene.document.get_entity(insert)
        else {
            panic!("insert missing");
        };
        assert_eq!(entity.attributes[0].get_value(), "dog");
        assert!(
            status(&app).starts_with("Replaced 4 occurrence(s)"),
            "{}",
            status(&app)
        );

        let _ = app.update(Message::Undo);
        assert_eq!(value_of(&app, text), "cat sat");
        assert_eq!(value_of(&app, mtext), "{\\fArial|b1;cat} and cat");
    }

    /// Replace changes only the current match, one occurrence.
    #[test]
    fn replace_changes_only_the_current_match() {
        let mut app = fresh_app();
        let first = add(&mut app, text_entity("cat"));
        let second = add(&mut app, text_entity("cat"));
        set_search(&mut app, "cat", "dog");
        let _ = app.update(Message::FindReplaceOne);
        assert_eq!(value_of(&app, first), "dog");
        assert_eq!(value_of(&app, second), "cat");
        assert!(
            status(&app).contains("1 matching object(s) remain"),
            "{}",
            status(&app)
        );
    }

    /// Dimension override text, MULTILEADER text and TABLE cell text are
    /// searched and replaced.
    #[test]
    fn dimension_multileader_and_table_text_are_searched() {
        let mut app = fresh_app();
        let mut linear =
            DimensionLinear::new(Vector3::new(0.0, 0.0, 0.0), Vector3::new(10.0, 0.0, 0.0));
        linear
            .base
            .set_text_override(Some("cat length".to_string()));
        let dimension = add(&mut app, EntityType::Dimension(Dimension::Linear(linear)));
        let mut leader = MultiLeader::new();
        leader.set_text("cat leader");
        let leader = add(&mut app, EntityType::MultiLeader(Box::new(leader)));
        let mut table = Table::new(Vector3::new(0.0, 0.0, 0.0), 2, 2);
        table.set_cell_text(0, 0, "cat");
        table.set_cell_text(1, 1, "not it");
        let table = add(&mut app, EntityType::Table(Box::new(table)));

        set_search(&mut app, "cat", "dog");
        let _ = app.update(Message::FindReplaceAll);

        let document = &app.tabs[app.active_tab].scene.document;
        let Some(EntityType::Dimension(Dimension::Linear(linear))) = document.get_entity(dimension)
        else {
            panic!("dimension missing");
        };
        assert_eq!(linear.base.text_override(), Some("dog length"));
        let Some(EntityType::MultiLeader(leader)) = document.get_entity(leader) else {
            panic!("leader missing");
        };
        assert_eq!(leader.text(), Some("dog leader"));
        let Some(EntityType::Table(table)) = document.get_entity(table) else {
            panic!("table missing");
        };
        assert_eq!(
            table
                .cell(0, 0)
                .map(|c| c.text_value().to_string())
                .as_deref(),
            Some("dog")
        );
        assert_eq!(
            table
                .cell(1, 1)
                .map(|c| c.text_value().to_string())
                .as_deref(),
            Some("not it")
        );
    }

    /// An attribute definition's default value is searched (ATTDEF).
    #[test]
    fn attribute_definition_default_value_is_searched() {
        let mut app = fresh_app();
        let attdef = add(
            &mut app,
            EntityType::AttributeDefinition(AttributeDefinition::new(
                "TAG".to_string(),
                "prompt".to_string(),
                "cat tag".to_string(),
            )),
        );
        set_search(&mut app, "cat", "dog");
        let _ = app.update(Message::FindReplaceAll);
        assert_eq!(value_of(&app, attdef), "dog tag");
    }

    /// Whole words only: `cat` does not match inside `concat`.
    #[test]
    fn whole_words_only_skips_matches_inside_words() {
        let mut app = fresh_app();
        let word = add(&mut app, text_entity("a cat"));
        let inside = add(&mut app, text_entity("concat"));
        set_search(&mut app, "cat", "dog");
        let _ = app.update(Message::FindReplaceWholeWordChanged(true));
        let _ = app.update(Message::FindReplaceAll);
        assert_eq!(value_of(&app, word), "a dog");
        assert_eq!(value_of(&app, inside), "concat");
    }

    /// Match case: `Cat` is not `cat`.
    #[test]
    fn match_case_separates_upper_and_lower_case() {
        let mut app = fresh_app();
        let upper = add(&mut app, text_entity("Cat"));
        let lower = add(&mut app, text_entity("cat"));
        set_search(&mut app, "cat", "dog");
        let _ = app.update(Message::FindReplaceMatchCaseChanged(true));
        let _ = app.update(Message::FindReplaceAll);
        assert_eq!(value_of(&app, upper), "Cat");
        assert_eq!(value_of(&app, lower), "dog");
    }

    /// Without match case, the same search finds both spellings.
    #[test]
    fn without_match_case_both_spellings_match() {
        let mut app = fresh_app();
        let upper = add(&mut app, text_entity("Cat"));
        set_search(&mut app, "cat", "dog");
        let _ = app.update(Message::FindReplaceAll);
        assert_eq!(value_of(&app, upper), "dog");
    }

    /// Wildcards: `c?t#*` is a c, any character, a t, a digit and then any
    /// run, so `cat22 tail` matches (the whole text) and `cut` does not.
    #[test]
    fn wildcards_match_patterns() {
        let mut app = fresh_app();
        let one = add(&mut app, text_entity("cat1"));
        let two = add(&mut app, text_entity("cat22 tail"));
        let other = add(&mut app, text_entity("cut"));
        set_search(&mut app, "c?t#*", "X");
        let _ = app.update(Message::FindReplaceWildcardsChanged(true));
        let _ = app.update(Message::FindReplaceAll);
        assert_eq!(value_of(&app, one), "X");
        assert_eq!(value_of(&app, two), "X");
        assert_eq!(value_of(&app, other), "cut");
    }

    /// A wildcard the dialog does not support is reported, and nothing changes.
    #[test]
    fn an_unsupported_wildcard_reports_and_changes_nothing() {
        let mut app = fresh_app();
        let text = add(&mut app, text_entity("cat"));
        set_search(&mut app, "c~t", "dog");
        let _ = app.update(Message::FindReplaceWildcardsChanged(true));
        let _ = app.update(Message::FindReplaceAll);
        assert!(status(&app).contains("not supported"), "{}", status(&app));
        assert_eq!(value_of(&app, text), "cat");
    }

    /// Search in the selection changes only the selected objects.
    #[test]
    fn selected_objects_scope_limits_the_replacement() {
        let mut app = fresh_app();
        let selected = add(&mut app, text_entity("cat"));
        let other = add(&mut app, text_entity("cat"));
        let i = app.active_tab;
        app.tabs[i].scene.select_entity(selected, false);
        set_search(&mut app, "cat", "dog");
        let _ = app.update(Message::FindReplaceScopeChanged(FindScope::Selection));
        let _ = app.update(Message::FindReplaceAll);
        assert_eq!(value_of(&app, selected), "dog");
        assert_eq!(value_of(&app, other), "cat");
    }

    /// Objects on a locked layer are not changed.
    #[test]
    fn locked_layer_objects_are_not_changed() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let mut layer = codec::tables::Layer::new("Locked");
        layer.flags.locked = true;
        app.tabs[i].scene.document.layers.add_or_replace(layer);
        let mut text = Text::new();
        text.value = "cat".to_string();
        text.common.layer = "Locked".to_string();
        let handle = add(&mut app, EntityType::Text(text));
        set_search(&mut app, "cat", "dog");
        let _ = app.update(Message::FindReplaceAll);
        assert_eq!(value_of(&app, handle), "cat");
    }

    /// The command-line FIND REPLACE runs the same replacement as the dialog:
    /// FIND changes the first object, FINDALL every object.
    #[test]
    fn command_line_find_replace_uses_the_same_engine() {
        let mut app = fresh_app();
        let first = add(&mut app, text_entity("cat one"));
        let second = add(&mut app, text_entity("cat two"));
        succeeds(&mut app, |a| a.run_command_line("FIND cat REPLACE dog"));
        assert_eq!(value_of(&app, first), "dog one");
        assert_eq!(value_of(&app, second), "cat two");
        succeeds(&mut app, |a| a.run_command_line("FINDALL cat REPLACE dog"));
        assert_eq!(
            value_of(&app, second),
            "dog two",
            "{}",
            app.command_line.history_plain_text()
        );
    }
}
