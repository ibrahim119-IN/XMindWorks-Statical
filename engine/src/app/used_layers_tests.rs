//! All Used Layers in the Layer Manager: the table shows only the layers the
//! drawing's entities use, and turning it off shows every layer again.

use super::test_outcome::reply_ok;
use super::{Message, OpenCADStudio};
use crate::ui::window::layers::LayerTreeNode;
use codec::EntityType;

fn fresh_app() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    reply_ok(&app.automation_op(r#"{"op":"new"}"#));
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

fn open_layer_manager(app: &mut OpenCADStudio) {
    app.active_modal = Some(crate::app::ModalKind::Layers);
    app.refresh_layer_panel();
    app.refresh_layer_vp_views();
}

/// The table rows that are shown, in table order.
fn shown_rows(app: &OpenCADStudio) -> Vec<String> {
    let panel = &app.tabs[app.active_tab].layers;
    panel
        .layers
        .iter()
        .filter(|row| panel.shows_used_layer(&row.name))
        .map(|row| row.name.clone())
        .collect()
}

#[test]
fn all_used_layers_shows_only_the_layers_the_entities_use() {
    let mut app = fresh_app();
    add_layer(&mut app, "WALLS");
    add_layer(&mut app, "EMPTY");
    let mut line = codec::entities::Line::new();
    line.common.layer = "WALLS".into();
    let _ = app.commit_entity_handle(EntityType::Line(line));
    open_layer_manager(&mut app);
    let _ = app.update(Message::LayerTreeNodeSelected(LayerTreeNode::AllUsed));
    assert_eq!(shown_rows(&app), vec!["WALLS".to_string()]);
    let _ = app.update(Message::LayerTreeNodeSelected(LayerTreeNode::All));
    assert!(
        shown_rows(&app).contains(&"EMPTY".to_string()),
        "turning All Used Layers off shows every layer again"
    );
}
