//! The Layer Manager's filter tree: nested filters show under their parents, a
//! picked node shows its layers through the table predicate, the name search and
//! its Invert flag narrow within it, and collapsing is UI state only.

use super::{Message, OpenCADStudio};
use crate::ui::window::layers::{LayerTreeNode, LayerTreeRow};
use codec::layer_filters::{LayerFilter, LayerFilterKind};
use codec::Handle;

fn fresh_app() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    let _ = app.automation_op(r#"{"op":"new"}"#);
    app
}

fn add_layer(app: &mut OpenCADStudio, name: &str) {
    let i = app.active_tab;
    let mut layer = codec::tables::Layer::new(name);
    layer.handle = app.tabs[i].scene.document.allocate_handle();
    app.tabs[i]
        .scene
        .document
        .layers
        .add(layer)
        .expect("layer is added");
}

/// Stores a property filter the way a drawing file holds it; `nested` names the
/// records of the filters it nests.
fn store_property_filter(
    app: &mut OpenCADStudio,
    name: &str,
    expression: &str,
    nested: Vec<Handle>,
) -> Handle {
    let i = app.active_tab;
    app.tabs[i].scene.document.store_layer_filter(LayerFilter {
        name: name.to_string(),
        kind: LayerFilterKind::Property {
            expression: expression.to_string(),
        },
        nested,
    })
}

fn open_layer_manager(app: &mut OpenCADStudio) {
    app.active_modal = Some(crate::app::ModalKind::Layers);
    app.refresh_layer_panel();
    app.refresh_layer_vp_views();
}

/// The tree as (label, depth, expanded), top to bottom.
fn tree(app: &OpenCADStudio) -> Vec<(String, usize, bool)> {
    app.tabs[app.active_tab]
        .layers
        .tree_rows()
        .into_iter()
        .map(
            |LayerTreeRow {
                 node,
                 depth,
                 expanded,
                 ..
             }| {
                let label = match node {
                    LayerTreeNode::All => "All".to_string(),
                    LayerTreeNode::AllUsed => "All Used Layers".to_string(),
                    LayerTreeNode::Filter(name) => name,
                };
                (label, depth, expanded)
            },
        )
        .collect()
}

/// The layers the table shows, in table order.
fn shown_layers(app: &OpenCADStudio) -> Vec<String> {
    let panel = &app.tabs[app.active_tab].layers;
    panel
        .layers
        .iter()
        .filter(|layer| panel.shows_layer(layer))
        .map(|layer| layer.name.clone())
        .collect()
}

/// A drawing with `Electrical` (all E- layers) nesting `Lights` (E-LIGHT layers).
fn electrical_drawing() -> OpenCADStudio {
    let mut app = fresh_app();
    add_layer(&mut app, "E-WALL");
    add_layer(&mut app, "E-LIGHT");
    add_layer(&mut app, "A-WALL");
    let lights = store_property_filter(&mut app, "Lights", "NAME==\"E-LIGHT*\"", Vec::new());
    store_property_filter(&mut app, "Electrical", "NAME==\"E-*\"", vec![lights]);
    open_layer_manager(&mut app);
    app
}

#[test]
fn a_nested_property_filter_shows_its_child_under_it_in_tree_order() {
    let app = electrical_drawing();
    assert_eq!(
        tree(&app),
        vec![
            ("All".to_string(), 0, true),
            ("All Used Layers".to_string(), 1, false),
            ("Electrical".to_string(), 1, true),
            ("Lights".to_string(), 2, true),
        ]
    );
}

#[test]
fn selecting_the_child_filter_shows_only_its_layers() {
    let mut app = electrical_drawing();
    let _ = app.update(Message::LayerTreeNodeSelected(LayerTreeNode::Filter(
        "Lights".to_string(),
    )));
    assert_eq!(shown_layers(&app), vec!["E-LIGHT".to_string()]);
    let _ = app.update(Message::LayerTreeNodeSelected(LayerTreeNode::All));
    assert!(shown_layers(&app).contains(&"A-WALL".to_string()));
}

#[test]
fn the_name_search_and_invert_narrow_within_the_selected_node() {
    let mut app = electrical_drawing();
    let _ = app.update(Message::LayerTreeNodeSelected(LayerTreeNode::Filter(
        "Electrical".to_string(),
    )));
    assert_eq!(
        shown_layers(&app),
        vec!["E-LIGHT".to_string(), "E-WALL".to_string()],
        "the table lists the node's layers in name order"
    );
    let _ = app.update(Message::LayerManagerFilterChanged("light".to_string()));
    assert_eq!(shown_layers(&app), vec!["E-LIGHT".to_string()]);
    let _ = app.update(Message::LayerManagerFilterInvertToggled(true));
    assert_eq!(shown_layers(&app), vec!["E-WALL".to_string()]);
}

#[test]
fn collapsing_a_filter_hides_its_nested_filters_and_leaves_the_drawing_alone() {
    let mut app = electrical_drawing();
    let _ = app.update(Message::LayerTreeNodeToggled("Electrical".to_string()));
    assert_eq!(
        tree(&app),
        vec![
            ("All".to_string(), 0, true),
            ("All Used Layers".to_string(), 1, false),
            ("Electrical".to_string(), 1, false),
        ]
    );
    let stored = app.tabs[app.active_tab].scene.document.layer_filters();
    assert_eq!(stored.len(), 2, "collapsing stores nothing");
    let _ = app.update(Message::LayerTreeNodeToggled("Electrical".to_string()));
    assert_eq!(
        tree(&app).len(),
        4,
        "expanding shows the nested filter again"
    );
}

#[test]
fn a_cycle_of_nested_filters_still_lists_each_filter_once() {
    let mut app = fresh_app();
    add_layer(&mut app, "E-WALL");
    let first = store_property_filter(&mut app, "First", "NAME==\"E-*\"", Vec::new());
    let second = store_property_filter(&mut app, "Second", "NAME==\"E-*\"", vec![first]);
    store_property_filter(&mut app, "First", "NAME==\"E-*\"", vec![second]);
    open_layer_manager(&mut app);
    let names: Vec<String> = tree(&app).into_iter().map(|(label, _, _)| label).collect();
    assert_eq!(names.iter().filter(|name| *name == "First").count(), 1);
    assert_eq!(names.iter().filter(|name| *name == "Second").count(), 1);
}
