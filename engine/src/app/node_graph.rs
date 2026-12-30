//! Node graph handling. An object node's rows are the Properties panel's own
//! page for its entity, and every write goes through the panel's handlers (via
//! the control protocol's `set_property_value`) aimed at that entity. The
//! `graph` crate evaluates; [`AppHost`] gives it the drawing.

use super::{Message, OpenCADStudio};
use crate::scene::model::object::PropSection;
use crate::ui::node_graph::{Drag, GraphMsg, NodeRow, NodeSection, ObjectKind, RowWidget};
use codec::Handle;
use graph::{Kind, NodeId, Port};
use iced::Task;
use rustc_hash::FxHashMap as HashMap;
use serde_json::{json, Value};

#[cfg(test)]
thread_local! {
    /// Single-object Properties page builds the graph made on this thread (K5-016).
    static PAGE_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Whether a page row's protocol value already holds `wanted`. The page shows a
/// number as its text, so a text value that reads as the wanted number counts as
/// the same; any other pair is compared exactly, so a changed value is written.
fn same_value(current: &Value, wanted: &Value) -> bool {
    let read = |value: &Value| {
        value
            .as_str()
            .and_then(|text| text.trim().parse::<f64>().ok())
    };
    match (current, wanted) {
        (Value::String(_), Value::Number(_)) => read(current) == wanted.as_f64(),
        (Value::Number(_), Value::String(_)) => current.as_f64() == read(wanted),
        _ => current == wanted,
    }
}

/// Every row of a page as `(field, protocol value)`.
fn property_fields(sections: &[PropSection]) -> Vec<(String, Value)> {
    sections
        .iter()
        .flat_map(|section| &section.props)
        .map(|property| {
            let json = crate::app::control::property_json(property);
            (property.field.to_owned(), json["value"].clone())
        })
        .collect()
}

impl OpenCADStudio {
    /// The Properties panel's single-object page for `handle`.
    fn graph_panel_sections(&self, i: usize, handle: Handle) -> Vec<PropSection> {
        #[cfg(test)]
        PAGE_BUILDS.with(|count| count.set(count.get() + 1));
        let tab = &self.tabs[i];
        let Some(entity) = tab.scene.document.get_entity(handle) else {
            return Vec::new();
        };
        crate::entities::common::set_unit_context(crate::entities::common::UnitContext::from_header(
            &tab.scene.document.header,
        ));
        crate::entities::common::set_fixed_text_heights(&tab.scene.document);
        let text_style_names: Vec<String> = tab
            .scene
            .document
            .text_styles
            .iter()
            .map(|style| style.name.trim().to_string())
            .filter(|name| !name.is_empty())
            .collect();
        self.entity_property_sections(
            i,
            handle,
            entity,
            &text_style_names,
            tab.scene.displayed_annotation_scale_handle(),
            0,
        )
        .0
    }

    /// Every row of `handle`'s panel page as `(field, protocol value)`.
    fn graph_fields(&self, i: usize, handle: Handle) -> Vec<(String, Value)> {
        property_fields(&self.graph_panel_sections(i, handle))
    }

    /// An object node's rows: its object handle(s), then the panel page of its
    /// first entity. With several entities the values shown are the lists.
    fn graph_object_sections(&self, i: usize, id: NodeId) -> Vec<NodeSection> {
        let graph = &self.tabs[i].graph;
        let Some(&first) = graph.ui.get(&id).and_then(|ui| ui.handles.first()) else {
            return Vec::new();
        };
        let outputs = graph.engine.node(id).map(|node| &node.outputs);
        let listed = graph.ui.get(&id).is_some_and(|ui| ui.handles.len() > 1);
        let value = |field: &str, own: Value| match outputs.and_then(|outputs| outputs.get(field)) {
            Some(value) if listed => value.clone(),
            _ => own,
        };
        let panel = self.graph_panel_sections(i, first);
        if panel.is_empty() {
            return Vec::new();
        }
        let object = NodeRow {
            field: "object".to_owned(),
            label: crate::t!("Object").into_owned(),
            value: value("object", json!({ "handle": first.value() })),
            input: false,
            output: true,
            widget: RowWidget::Field,
        };
        std::iter::once(NodeSection { title: String::new(), rows: vec![object] })
            .chain(panel.into_iter().map(|section| NodeSection {
                title: section.title,
                rows: section
                    .props
                    .iter()
                    .map(|property| {
                        let json = crate::app::control::property_json(property);
                        NodeRow {
                            field: property.field.to_owned(),
                            label: property.label.clone(),
                            input: !matches!(
                                json["kind"].as_str(),
                                Some("readonly" | "specialized")
                            ),
                            output: true,
                            value: value(property.field, json["value"].clone()),
                            widget: RowWidget::Field,
                        }
                    })
                    .collect(),
            }))
            .collect()
    }

    /// Every node's rows, parallel to the graph's node list.
    pub(super) fn graph_all_sections(&self, i: usize) -> Vec<Vec<NodeSection>> {
        let graph = &self.tabs[i].graph;
        let objects: HashMap<NodeId, Vec<NodeSection>> = graph
            .engine
            .nodes
            .iter()
            .filter(|node| matches!(node.kind, Kind::Object(_)))
            .map(|node| (node.id, self.graph_object_sections(i, node.id)))
            .collect();
        graph.sections(objects)
    }

    /// Write one Properties row of `handle` through the panel's handlers.
    fn graph_write(&mut self, i: usize, handle: Handle, field: &str, value: &Value) -> Task<Message> {
        let Some(property) = self
            .graph_panel_sections(i, handle)
            .into_iter()
            .flat_map(|section| section.props)
            .find(|property| property.field == field)
        else {
            return Task::none();
        };
        self.graph_write_property(i, handle, property, value)
    }

    /// Write `value` into a Properties row the caller already has from `handle`'s
    /// page, so an evaluation does not rebuild the page for every field (K5-016).
    fn graph_write_property(
        &mut self,
        i: usize,
        handle: Handle,
        property: crate::scene::model::object::Property,
        value: &Value,
    ) -> Task<Message> {
        // An empty target falls back to the drawing defaults in some handlers.
        if self.tabs[i].scene.is_layer_locked(handle) {
            // The node keeps its value, so say why the drawing did not change (K5-017).
            match self.tabs[i].scene.locked_layer_name(handle) {
                Some(layer) if !self.tabs[i].scene.is_refedit_locked(handle) => {
                    self.command_line.push_error(
                        crate::tf!(
                            "Object is on locked layer \"{layer}\"; unlock the layer to change it.",
                            layer = layer
                        )
                        .as_ref(),
                    );
                }
                _ => {
                    self.reject_locked_edit(i, handle);
                }
            }
            return Task::none();
        }
        self.property_target_override = Some(handle);
        let result = self.set_property_value(property, value);
        self.property_target_override = None;
        result.unwrap_or_else(|error| {
            self.command_line
                .push_error(error["error"].as_str().unwrap_or_default());
            Task::none()
        })
    }

    /// Runs `edit`, then re-evaluates the graph, all as one undo step.
    fn graph_step(
        &mut self,
        i: usize,
        edit: impl FnOnce(&mut Self) -> Vec<Task<Message>>,
    ) -> Task<Message> {
        self.push_undo_snapshot(i, "GRAPH");
        self.graph_undo_open = true;
        let mut tasks = edit(self);
        let mut engine = std::mem::take(&mut self.tabs[i].graph.engine);
        let mut host = AppHost {
            app: self,
            i,
            tasks: Vec::new(),
            notices: std::cell::RefCell::new(Vec::new()),
        };
        engine.evaluate(&mut host);
        tasks.append(&mut host.tasks);
        let notices = host.notices.into_inner();
        for notice in &notices {
            self.command_line.push_info(notice);
        }
        self.tabs[i].graph.engine = engine;
        self.graph_undo_open = false;
        Task::batch(tasks)
    }

    fn graph_run(&mut self, i: usize) -> Task<Message> {
        self.graph_step(i, |_| Vec::new())
    }

    pub(super) fn on_graph(&mut self, message: GraphMsg) -> Task<Message> {
        let i = self.active_tab;
        self.tabs[i].graph.update_ui(&message);
        match message {
            GraphMsg::Toggle => {
                self.show_node_graph = !self.show_node_graph;
                if self.show_node_graph {
                    // The node library docks on the right on first use; after
                    // that it stays wherever the user moved it.
                    let id = crate::ui::dock::PanelId::NodeGraph;
                    if self.dock.location(id).is_none() {
                        self.dock
                            .dock(id, crate::app::config::DockSide::Right, usize::MAX);
                    }
                    self.dock_expanded = Some(id);
                    return self.graph_run(i);
                }
            }
            GraphMsg::PaletteRelease => {
                if let Some(Drag::Palette(item)) = self.tabs[i].graph.drag.take() {
                    let pos = self.tabs[i].graph.drop_position(false);
                    self.tabs[i].graph.add_node(item, Vec::new(), pos);
                    return self.graph_run(i);
                }
            }
            GraphMsg::Released => {
                let sections = self.graph_all_sections(i);
                match self.tabs[i].graph.drag.take() {
                    Some(Drag::Palette(item)) => {
                        let pos = self.tabs[i].graph.drop_position(true);
                        self.tabs[i].graph.add_node(item, Vec::new(), pos);
                        return self.graph_run(i);
                    }
                    Some(Drag::Link(from)) => {
                        if let Some(to) = self.tabs[i].graph.hit_input(&sections) {
                            self.tabs[i].graph.engine.connect(from, to);
                        }
                        // A link dropped on nothing was detached from an input.
                        return self.graph_run(i);
                    }
                    _ => {}
                }
            }
            GraphMsg::NodeDelete(id) => {
                let graph = &mut self.tabs[i].graph;
                graph.engine.remove(id);
                graph.drafts.retain(|port, _| port.node != id);
                let handles = graph.ui.remove(&id).map(|ui| ui.handles).unwrap_or_default();
                return self.graph_step(i, |app| {
                    let live: Vec<Handle> = handles
                        .into_iter()
                        .filter(|handle| app.tabs[i].scene.document.get_entity(*handle).is_some())
                        .collect();
                    if !live.is_empty() {
                        app.tabs[i].scene.erase_entities(&live);
                        app.tabs[i].dirty = true;
                        app.refresh_properties();
                    }
                    Vec::new()
                });
            }
            GraphMsg::Commit(port) => {
                let Some(raw) = self.tabs[i].graph.drafts.remove(&port) else {
                    return Task::none();
                };
                // Typed text is protocol JSON when it parses (numbers, true,
                // {"rgb":[..]}), otherwise a plain string.
                let value = serde_json::from_str(raw.trim()).unwrap_or(Value::String(raw));
                return self.graph_set(i, port, value);
            }
            GraphMsg::Set(port, value) => return self.graph_set(i, port, value),
            GraphMsg::New => self.tabs[i].graph = Default::default(),
            GraphMsg::Save => {
                // The file names the drawing by its fingerprint so reopening it
                // elsewhere cannot take over unrelated entities; a drawing that
                // never had one gets it now and saves it with its next save.
                let tab = &mut self.tabs[i];
                let header = &mut tab.scene.document.header;
                if header.fingerprint_guid.is_empty() {
                    header.fingerprint_guid =
                        format!("{{{}}}", crate::app::control::new_guid_v4().to_uppercase());
                    tab.dirty = true;
                }
                let bytes = tab.graph.to_file(&tab.scene.document.header.fingerprint_guid);
                return Task::perform(
                    async move {
                        let handle = crate::sys::file_dialog()
                            .set_title(crate::t!("Save Node Graph").as_ref())
                            .add_filter(crate::t!("Node Graph").as_ref(), &["ocg"])
                            .set_file_name("graph.ocg")
                            .save_file()
                            .await?;
                        let name = crate::sys::handle_path(&handle).to_string_lossy().into_owned();
                        Some(handle.write(&bytes).await.map(|()| name).map_err(|e| e.to_string()))
                    },
                    |result| Message::Graph(GraphMsg::Saved(result)),
                );
            }
            GraphMsg::Saved(Some(Ok(name))) => {
                self.command_line
                    .push_output(crate::tf!("Node graph saved to {}", name).as_ref());
            }
            GraphMsg::Saved(Some(Err(error))) => self.command_line.push_error(&error),
            GraphMsg::Open => {
                return Task::perform(
                    async {
                        let handle = crate::sys::file_dialog()
                            .set_title(crate::t!("Open Node Graph").as_ref())
                            .add_filter(crate::t!("Node Graph").as_ref(), &["ocg"])
                            .pick_file()
                            .await?;
                        let _ = crate::sys::handle_path(&handle);
                        Some(handle.read().await)
                    },
                    |bytes| Message::Graph(GraphMsg::Loaded(bytes)),
                );
            }
            GraphMsg::Loaded(Some(bytes)) => {
                let (mut graph, drawing) = match crate::ui::node_graph::Graph::from_file(&bytes) {
                    Ok(loaded) => loaded,
                    Err(error) => {
                        self.command_line.push_error(&error);
                        return Task::none();
                    }
                };
                // Entities are reused only in the drawing the graph was saved
                // against, and only while they are still the node's kind;
                // otherwise evaluation creates fresh ones.
                let document = &self.tabs[i].scene.document;
                let same_drawing =
                    !drawing.is_empty() && drawing == document.header.fingerprint_guid;
                for node in &graph.engine.nodes {
                    let kind = match &node.kind {
                        Kind::Object(name) => ObjectKind::from_name(name),
                        Kind::Op(_) => None,
                    };
                    if let Some(ui) = graph.ui.get_mut(&node.id) {
                        ui.handles.retain(|handle| {
                            same_drawing
                                && kind.zip(document.get_entity(*handle)).is_some_and(
                                    |(kind, entity)| kind.matches(entity),
                                )
                        });
                    }
                }
                self.tabs[i].graph = graph;
                return self.graph_run(i);
            }
            _ => {}
        }
        Task::none()
    }

    /// An edited input: an operation keeps it as a parameter; an object node
    /// writes it to every entity it owns.
    fn graph_set(&mut self, i: usize, port: Port, value: Value) -> Task<Message> {
        let graph = &mut self.tabs[i].graph;
        let Some(node) = graph.engine.node_mut(port.node) else {
            return Task::none();
        };
        if let Kind::Op(_) = node.kind {
            node.params.insert(port.field, value);
            return self.graph_run(i);
        }
        let handles = graph.ui.get(&port.node).map(|ui| ui.handles.clone()).unwrap_or_default();
        self.graph_step(i, |app| {
            handles
                .into_iter()
                .map(|handle| app.graph_write(i, handle, &port.field, &value))
                .collect()
        })
    }
}

/// The drawing as the graph sees it.
struct AppHost<'a> {
    app: &'a mut OpenCADStudio,
    i: usize,
    tasks: Vec<Task<Message>>,
    /// What the evaluation reported, shown on the command line afterwards (K5-018).
    notices: std::cell::RefCell<Vec<String>>,
}

impl graph::Host for AppHost<'_> {
    fn notice(&self, text: &str) {
        self.notices.borrow_mut().push(text.to_string());
    }

    fn objects(
        &mut self,
        node: NodeId,
        kind: &str,
        instances: &[Vec<(String, Value)>],
    ) -> Vec<Vec<(String, Value)>> {
        let (app, i) = (&mut *self.app, self.i);
        let Some(kind) = ObjectKind::from_name(kind) else {
            return Vec::new();
        };
        let mut handles: Vec<Handle> = app.tabs[i]
            .graph
            .ui
            .get(&node)
            .map(|ui| ui.handles.clone())
            .unwrap_or_default();
        handles.retain(|handle| app.tabs[i].scene.document.get_entity(*handle).is_some());
        // New entities copy the node's first one, so edits made by hand to
        // unlinked rows carry over to every element.
        while handles.len() < instances.len() {
            let mut entity = handles
                .first()
                .and_then(|handle| app.tabs[i].scene.document.get_entity(*handle))
                .cloned()
                .unwrap_or_else(|| kind.entity());
            entity.common_mut().handle = Handle::NULL;
            let Some(handle) = app.commit_entity_handle(entity) else {
                break;
            };
            handles.push(handle);
            app.tabs[i].dirty = true;
        }
        if handles.len() > instances.len() {
            let extra = handles.split_off(instances.len());
            app.tabs[i].scene.erase_entities(&extra);
            app.tabs[i].dirty = true;
        }
        if let Some(ui) = app.tabs[i].graph.ui.get_mut(&node) {
            ui.handles = handles.clone();
        }
        // One Properties page build per object, not one per field (K5-016): the
        // page is read once for the comparison, its rows serve the writes, and
        // it is read again only when a write changed something.
        let mut read_back: Vec<Vec<(String, Value)>> = Vec::with_capacity(handles.len());
        for (handle, fields) in handles.iter().zip(instances) {
            let sections = app.graph_panel_sections(i, *handle);
            let current_fields = property_fields(&sections);
            let mut wrote = false;
            for (field, value) in fields {
                let current = current_fields
                    .iter()
                    .find(|(name, _)| name == field)
                    .map(|(_, value)| value);
                if !current.is_some_and(|current| same_value(current, value)) {
                    let Some(property) = sections
                        .iter()
                        .flat_map(|section| &section.props)
                        .find(|property| property.field == field)
                        .cloned()
                    else {
                        continue;
                    };
                    let task = app.graph_write_property(i, *handle, property, value);
                    self.tasks.push(task);
                    wrote = true;
                }
            }
            read_back.push(if wrote {
                app.graph_fields(i, *handle)
            } else {
                current_fields
            });
        }
        handles
            .iter()
            .zip(read_back)
            .map(|(handle, mut fields)| {
                fields.push(("object".to_owned(), json!({ "handle": handle.value() })));
                fields
            })
            .collect()
    }

    fn curve(&self, object: &Value) -> Option<kernel::space::PlanarCurve> {
        let handle = Handle::new(object.get("handle")?.as_u64()?);
        let entity = self.app.tabs[self.i].scene.document.get_entity(handle)?;
        crate::entities::curve::entity_curve(entity)
    }

    fn expression(&self, text: &str) -> Option<f64> {
        crate::app::expr_eval::eval_number(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::node_graph::{ObjectKind, PaletteItem};
    use codec::entities::Line;
    use codec::types::Vector3;
    use codec::EntityType;
    use graph::Host as _;

    /// A row's number, whether the page shows it as text or the graph sends a number.
    fn field(row: &[(String, Value)], name: &str) -> Option<f64> {
        row.iter()
            .find(|(field, _)| field == name)
            .and_then(|(_, value)| match value {
                Value::String(text) => text.trim().parse().ok(),
                other => other.as_f64(),
            })
    }

    /// A line on the drawing with its node, and the instance the graph sends for it.
    fn line_node(app: &mut OpenCADStudio, end_x: f64) -> (usize, graph::NodeId) {
        let i = app.active_tab;
        let line = app.tabs[i]
            .scene
            .add_entity(EntityType::Line(Line::from_points(
                Vector3::ZERO,
                Vector3::new(end_x, 0.0, 0.0),
            )));
        let node = app.tabs[i].graph.add_node(
            PaletteItem::Object(ObjectKind::Line),
            vec![line],
            iced::Point::new(0.0, 0.0),
        );
        (i, node)
    }

    /// Two changed fields of one line go through the graph's write: the page is
    /// built once to compare, the writes reuse its rows, and one read-back builds
    /// it again for the new values. The count does not grow with the field count;
    /// a per-field rebuild would give 2 + 2 here (K5-016).
    #[test]
    fn writing_two_fields_of_an_object_builds_its_page_once() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let (i, node) = line_node(&mut app, 1.0);
        let instance = vec![
            ("start_x".to_owned(), json!(3.0)),
            ("end_x".to_owned(), json!(7.0)),
        ];

        PAGE_BUILDS.with(|count| count.set(0));
        let mut host = AppHost {
            app: &mut app,
            i,
            tasks: Vec::new(),
            notices: std::cell::RefCell::new(Vec::new()),
        };
        let rows = host.objects(node, "Line", &[instance]);
        let writes = host.tasks.len();
        let builds = PAGE_BUILDS.with(|count| count.get());

        assert_eq!(writes, 2, "both changed fields are written");
        assert_eq!(rows.len(), 1);
        assert_eq!(field(&rows[0], "start_x"), Some(3.0));
        assert_eq!(field(&rows[0], "end_x"), Some(7.0));
        assert_eq!(
            builds, 2,
            "one page build to compare, one to read the rows back"
        );
    }

    /// Values the page already holds are not written again, and then the page is
    /// built once, for the comparison alone.
    #[test]
    fn an_unchanged_object_is_not_written_and_builds_its_page_once() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let (i, node) = line_node(&mut app, 7.0);
        let instance = vec![
            ("start_x".to_owned(), json!(0.0)),
            ("end_x".to_owned(), json!(7.0)),
        ];

        PAGE_BUILDS.with(|count| count.set(0));
        let mut host = AppHost {
            app: &mut app,
            i,
            tasks: Vec::new(),
            notices: std::cell::RefCell::new(Vec::new()),
        };
        let rows = host.objects(node, "Line", &[instance]);
        let writes = host.tasks.len();
        let builds = PAGE_BUILDS.with(|count| count.get());

        assert_eq!(writes, 0, "no field differs, so none is written");
        assert_eq!(field(&rows[0], "end_x"), Some(7.0));
        assert_eq!(builds, 1);
    }
}
