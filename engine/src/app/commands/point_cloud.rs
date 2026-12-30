//! POINTCLOUDATTACH: the point cloud, its definition (one per file, in
//! ACAD_POINTCLOUD_EX_DICT) and the reactor linking them, added as one undo
//! step.

use super::*;
use codec::objects::{
    ClassObject, ClassObjectData, Dictionary, ObjectType, PointCloudDefinition,
    PointCloudDefinitionReactor,
};
use codec::types::{Handle, Vector3};

use crate::modules::insert::pc_attach::PointCloudPlacement;

const DEFINITIONS: &str = "ACAD_POINTCLOUD_EX_DICT";

fn vector(v: glam::DVec3) -> Vector3 {
    Vector3::new(v.x, v.y, v.z)
}

/// The point cloud definitions dictionary under the named-objects root,
/// created when the drawing has none.
fn definitions_dictionary(document: &mut codec::CadDocument) -> Option<Handle> {
    let root = document.header.named_objects_dict_handle;
    let Some(ObjectType::Dictionary(root_dictionary)) = document.objects.get(&root) else {
        return None;
    };
    if let Some(existing) = root_dictionary.get(DEFINITIONS) {
        if matches!(document.objects.get(&existing), Some(ObjectType::Dictionary(_))) {
            return Some(existing);
        }
    }
    let handle = document.allocate_handle();
    let mut dictionary = Dictionary::new();
    dictionary.handle = handle;
    dictionary.owner = root;
    document.objects.insert(handle, ObjectType::Dictionary(dictionary));
    if let Some(ObjectType::Dictionary(root_dictionary)) = document.objects.get_mut(&root) {
        root_dictionary.add_entry(DEFINITIONS, handle);
    }
    Some(handle)
}

/// The definition for a file: the existing one, or a new one registered
/// under the file's name ("Chair", "Chair(2)" …). Its point count and
/// extents come from the file.
fn ensure_definition(
    document: &mut codec::CadDocument,
    path: &str,
    name: &str,
    points: &crate::scene::model::point_cloud::CloudPoints,
) -> (Handle, Vector3, Vector3) {
    let [lo, hi] = points.bounds.unwrap_or_default();
    let (min, max) = (Vector3::new(lo[0], lo[1], lo[2]), Vector3::new(hi[0], hi[1], hi[2]));
    let same = |stored: &str| stored.replace('/', "\\").eq_ignore_ascii_case(&path.replace('/', "\\"));
    let existing = document.objects.iter().find_map(|(handle, object)| match object {
        ObjectType::ClassObject(object) => match &object.data {
            ClassObjectData::PointCloudDefinitionEx(def) if same(&def.source_filename) => Some(*handle),
            _ => None,
        },
        _ => None,
    });
    if let Some(handle) = existing {
        return (handle, min, max);
    }
    let handle = document.allocate_handle();
    let mut definition = ClassObject::new(ClassObjectData::PointCloudDefinitionEx(PointCloudDefinition {
        class_version: 1,
        source_filename: path.to_string(),
        is_loaded: true,
        point_count: points.total_points as i64,
        extents_min: min,
        extents_max: max,
    }));
    definition.handle = handle;
    if let Some(dictionary) = definitions_dictionary(document) {
        definition.owner = dictionary;
        definition.reactors.push(dictionary);
        if let Some(ObjectType::Dictionary(entries)) = document.objects.get_mut(&dictionary) {
            let mut key = name.to_string();
            let mut suffix = 1;
            while entries.get(&key).is_some() {
                suffix += 1;
                key = format!("{name}({suffix})");
            }
            entries.add_entry(key, handle);
        }
    }
    document.objects.insert(handle, ObjectType::ClassObject(definition));
    (handle, min, max)
}

impl OpenCADStudio {
    /// Attach a cloud. Its first decode of the shown points runs on a background task
    /// that the returned task carries, so attach never decodes on the UI thread (PT1-027).
    pub(crate) fn attach_point_cloud(
        &mut self,
        i: usize,
        label: String,
        placement: PointCloudPlacement,
    ) -> Task<Message> {
        let Some(points) = crate::scene::model::point_cloud::load(&placement.path) else {
            self.command_line.push_error("All scans are not found or invalid.");
            self.command_line.push_error("Attach point cloud failed");
            return Task::none();
        };
        // A project's scans that are missing or unreadable are not shown: say so (PT1-028).
        if !points.missing_scans.is_empty() {
            self.command_line.push_info(&format!(
                "{} scan(s) of the project are missing or unreadable and are not shown: {}",
                points.missing_scans.len(),
                points.missing_scans.join(", ")
            ));
        }
        let path = placement.path.to_string_lossy().into_owned();
        let options = placement.options.clone();
        // The path stored: as chosen; relative to the drawing once it has a
        // file (until then the full path, made relative on the first save).
        let host = self.tabs[i].current_path.clone();
        let stored = match &options.stored {
            Some(stored) => stored.clone(),
            None if options.relative => host
                .as_deref()
                .and_then(|host| {
                    crate::io::xref_model::to_pathtype_result(&path, host, crate::io::xref_model::Pathtype::Relative).ok()
                })
                .map(|relative| relative.replace('/', "\\"))
                .unwrap_or_else(|| path.clone()),
            None => path.clone(),
        };
        let relative_later = options.relative && options.stored.is_none() && host.is_none();
        let name = placement
            .path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
        let pending = self.begin_undo(i, label, 1, false);
        let tab_id = self.tabs[i].id;
        let mut loading = Task::none();
        let document = &mut self.tabs[i].scene.document;
        // POINTCLOUDLOCK 1 attaches clouds locked.
        let locked = options.locked.unwrap_or_else(|| {
            crate::scene::model::point_cloud::setting("POINTCLOUDLOCK")
                .is_some_and(|setting| crate::scene::model::point_cloud::setting_value(document, setting) == 1)
        });
        // The definition names the file it was read from; the stored spelling
        // (relative or as chosen) is kept for save (PT1-001).
        let (definition, extents_min, extents_max) = ensure_definition(document, &path, &name, &points);
        if stored != path {
            crate::io::xref::keep_stored_underlay_spelling(
                &mut self.tabs[i].scene.underlay_sources,
                definition,
                &path,
                &stored,
            );
        }
        let [x, y, z] = placement.axes;
        // As the reference creates a cloud: scan colours, the intensity
        // range 0–100 as a gradient, crops shown.
        let data = codec::entities::PointCloudExData {
            class_version: 1,
            extents_min,
            extents_max,
            ucs_origin: vector(placement.insertion),
            ucs_x_direction: vector(x),
            ucs_y_direction: vector(y),
            ucs_z_direction: vector(z),
            locked,
            definition_handle: definition,
            reactor_handle: Handle::NULL,
            name,
            show_intensity: false,
            show_cropping: true,
            hidden_scans: Vec::new(),
            hidden_regions: Vec::new(),
            stylization_type: 1,
            intensity_color_scheme: String::new(),
            current_color_scheme: String::new(),
            classification_color_scheme: String::new(),
            elevation_min: 0.0,
            elevation_max: 0.0,
            intensity_min: 0,
            intensity_max: 100,
            intensity_out_of_range_behavior: 1,
            elevation_out_of_range_behavior: 1,
            elevation_apply_to_fixed_range: false,
            intensity_as_gradient: true,
            elevation_as_gradient: false,
            croppings: Vec::new(),
        };
        let entity = codec::EntityType::Extended(Box::new(codec::entities::ExtendedEntity {
            common: codec::entities::EntityCommon::new(),
            data: codec::entities::ExtendedEntityData::PointCloudEx(data),
        }));
        if let Some(cloud) = self.commit_entity_handle(entity) {
            // The reactor, owned by the cloud, tells the definition who uses it.
            let document = &mut self.tabs[i].scene.document;
            let reactor = document.allocate_handle();
            let mut object = ClassObject::new(ClassObjectData::PointCloudDefinitionReactorEx(
                PointCloudDefinitionReactor { class_version: 1 },
            ));
            object.handle = reactor;
            object.owner = cloud;
            document.objects.insert(reactor, ObjectType::ClassObject(object));
            if let Some(ObjectType::ClassObject(definition)) = document.objects.get_mut(&definition) {
                definition.reactors.push(reactor);
            }
            if let Some(codec::EntityType::Extended(extended)) = document.get_entity_mut(cloud) {
                if let codec::entities::ExtendedEntityData::PointCloudEx(data) = &mut extended.data {
                    data.reactor_handle = reactor;
                }
            }
            self.command_line.push_output("1 point cloud attached");
            if let Some(stride) = crate::scene::model::point_cloud::display_stride(
                &self.tabs[i].scene.document,
                &placement.path,
            ) {
                if crate::scene::model::point_cloud::begin_shown_decode(&placement.path, stride) {
                    self.command_line
                        .push_info(&format!("Loading point cloud: {path}"));
                    let file = placement.path.clone();
                    let message_path = path.clone();
                    loading = crate::app::update::background_task(
                        "point cloud load",
                        move || crate::scene::model::point_cloud::finish_shown_decode(&file, stride),
                        move |found| Message::PointCloudLoaded {
                            tab_id,
                            handle: cloud,
                            path: message_path,
                            found,
                        },
                    );
                }
            }
            if relative_later {
                self.tabs[i].xref_relative_on_save.insert(format!("{}{:X}", crate::io::xref::POINT_CLOUD_KEY, definition.value()));
            }
            if options.zoom {
                self.tabs[i].scene.zoom_to_entities(&[cloud]);
            }
        }
        self.tabs[i].dirty = true;
        if let Some(pd) = pending {
            self.commit_undo_delta(i, pd);
        }
        loading
    }

    /// The background decode of an attached cloud's shown points finished. A decoded
    /// cloud is shown: its entity is refreshed. A cloud that did not decode is named.
    pub(crate) fn on_point_cloud_loaded(
        &mut self,
        tab_id: u64,
        handle: codec::Handle,
        path: &str,
        found: bool,
    ) {
        let Some(i) = self.tabs.iter().position(|t| t.id == tab_id) else {
            return;
        };
        if found {
            self.tabs[i]
                .scene
                .bump_entities(&[(handle, crate::scene::ChangeKind::Modified)]);
            self.command_line
                .push_output(&format!("Point cloud shown: {path}"));
        } else {
            self.command_line
                .push_error(&format!("Point cloud could not be decoded, so it is not shown: {path}"));
        }
    }
}

#[cfg(test)]
mod background_decode_tests {
    use crate::app::test_outcome::reply_ok;
    use crate::app::{Message, OpenCADStudio};
    use crate::modules::insert::pc_attach::{AttachOptions, PointCloudPlacement};
    use crate::scene::model::point_cloud;
    use glam::DVec3;

    /// PT1-027: the first attach of a cloud decodes its shown points on a background
    /// task. Attach decodes nothing on the calling thread, the command line says the
    /// cloud is loading, and the cloud shows when the task reports back. The check does
    /// not race the worker: the decode records the thread that ran it, the attach is
    /// judged by what it leaves behind (a registered decode, or a decode another thread
    /// finished), and the result is awaited with a deadline.
    #[test]
    fn a_first_attach_decodes_in_the_background_and_shows_when_ready() {
        let dir = std::env::temp_dir().join(format!("tyrex-pc-background-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("first-attach.rcs");
        std::fs::write(&file, point_cloud::rcs::synthetic_scan(&[5, 7, 3])).unwrap();

        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        let i = app.active_tab;
        let tab_id = app.tabs[i].id;
        let placement = PointCloudPlacement {
            path: file.clone(),
            insertion: DVec3::ZERO,
            axes: [DVec3::X, DVec3::Y, DVec3::Z],
            options: AttachOptions {
                stored: None,
                relative: false,
                locked: None,
                zoom: false,
                scale: None,
                rotation: None,
            },
        };
        let calling_thread = std::thread::current().id();
        let _loading = app.attach_point_cloud(i, "POINTCLOUDATTACH".to_string(), placement);
        assert!(
            app.command_line.history_plain_text().contains("Loading point cloud"),
            "the command line says the cloud is loading"
        );
        let stride = point_cloud::display_stride(&app.tabs[i].scene.document, &file)
            .expect("the cloud's header is read");

        // A decode that ran on the attaching thread was recorded before attach returned.
        assert!(
            point_cloud::decode_threads_of(&file)
                .iter()
                .all(|thread| *thread != calling_thread),
            "the attach decodes nothing on the calling thread"
        );
        // Whatever the worker has done by now, the attach left the decode registered as
        // pending or finished by another thread (a finished decode is cached before its
        // registration is cleared, so one of the two always holds).
        let finished_elsewhere = point_cloud::decode_threads_of(&file)
            .iter()
            .any(|thread| *thread != calling_thread);
        assert!(
            point_cloud::decode_pending(&file, stride) || finished_elsewhere,
            "the attach leaves the decode pending or finished on a background thread"
        );

        // Wait for the background task to finish its decode, with a deadline.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while point_cloud::decode_pending(&file, stride) {
            assert!(
                std::time::Instant::now() < deadline,
                "the background decode did not finish within 20 seconds"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let decoded_by = point_cloud::decode_threads_of(&file);
        assert_eq!(decoded_by.len(), 1, "the cloud decodes once");
        assert_ne!(decoded_by[0], calling_thread, "the decode ran on the background thread");

        // The decoded points are cached and shown.
        let decoded = point_cloud::shown(&file, stride).expect("the decoded points are cached");
        assert_eq!(decoded.positions.len(), 15, "every point of the synthetic scan is shown");
        let handle = app.tabs[i]
            .scene
            .document
            .entities()
            .find_map(|e| match e {
                codec::EntityType::Extended(ext) => Some(codec::Entity::handle(ext.as_ref())),
                _ => None,
            })
            .expect("the attached cloud is in the drawing");
        let _ = app.update(Message::PointCloudLoaded {
            tab_id,
            handle,
            path: file.to_string_lossy().into_owned(),
            found: true,
        });
        assert!(
            app.command_line.history_plain_text().contains("Point cloud shown"),
            "the cloud is reported as shown"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
