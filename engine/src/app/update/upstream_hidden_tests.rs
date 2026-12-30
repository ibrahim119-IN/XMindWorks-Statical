//! Upstream services are hidden in this release (brand.rs). While they are, the
//! Plugin Manager requests nothing from upstream and shows no online catalog,
//! and a missing font is not downloaded from the community repository.

use crate::app::{Message, ModalKind, OpenCADStudio};
use iced::Size;
use iced_test::core::Settings;
use iced_test::simulator::Simulator;

/// Opening the Plugin Manager starts no marketplace request: the registry,
/// the release lists and the READMEs are not loading, and no repository is
/// selected for them.
#[test]
fn opening_the_plugin_manager_requests_nothing_from_upstream() {
    let mut app = OpenCADStudio::new_for_test();
    let _ = app.update(Message::PluginManagerOpen);
    assert_eq!(app.active_modal, Some(ModalKind::PluginManager));
    assert!(
        !app.plugin_registry_loading,
        "the plugin registry was requested"
    );
    assert!(
        app.plugin_readme_loading.is_empty(),
        "a README was requested"
    );
    assert_eq!(app.selected_plugin_repo, None);
}

/// The Plugin Manager is on screen, without its online catalog or the control
/// that links a GitHub repository.
#[test]
fn the_plugin_manager_shows_no_online_catalog() {
    let mut app = OpenCADStudio::new_for_test();
    let _ = app.update(Message::PluginManagerOpen);
    let mut ui = Simulator::with_size(
        Settings::default(),
        Size::new(1200.0, 900.0),
        app.view_main(),
    );
    assert!(
        ui.find("Plugins").is_ok(),
        "the Plugin Manager is not on screen"
    );
    assert!(
        ui.find("Available plugins").is_err(),
        "the online catalog is on screen"
    );
    assert!(
        ui.find("Add repository").is_err(),
        "a GitHub repository can still be linked"
    );
}

/// A repository typed into the Plugin Manager is not linked while the online
/// catalog is hidden, so nothing is fetched for it.
#[test]
fn a_repository_is_not_linked_while_upstream_services_are_hidden() {
    let mut app = OpenCADStudio::new_for_test();
    app.plugin_repo_input = "owner/example-plugin".to_string();
    let _ = app.update(Message::PluginRepoAdd);
    assert!(app.plugin_repos.is_empty(), "the repository was linked");
    assert!(!app.plugin_registry_loading);
    assert!(app.plugin_readme_loading.is_empty());
}

/// No font is fetched from the community repository while upstream services
/// are hidden. The missing-font report stays open.
#[test]
fn missing_fonts_are_not_downloaded_from_the_community_repository() {
    let mut app = OpenCADStudio::new_for_test();
    app.missing_fonts = Some(vec!["romans.shx".to_string()]);
    app.font_source_input = String::new();
    let _ = app.update(Message::MissingFontsDownload);
    assert!(
        !app.missing_fonts_downloading,
        "a font download was started"
    );
    assert_eq!(app.missing_fonts.as_ref().map(Vec::len), Some(1));
}
