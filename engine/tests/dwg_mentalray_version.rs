//! MENTALRAYRENDERSETTINGS stores its base class version exactly as AutoCAD
//! writes it. AutoCAD writes 2 for it: an AutoCAD-saved drawing with MentalRay
//! settings holds 2 in its file, and AutoCAD's own DXF output of that drawing
//! shows the same 2 in the AcDbRenderSettings subclass. TYREX used to add 1 to
//! that version for R2013+ drawings and subtract it again when reading, so its
//! own round trips hid the change while a MentalRay record saved to a 2018
//! drawing went out as 3, which AutoCAD refuses.

use std::io::Cursor;

use codec::objects::{
    ClassObject, ClassObjectData, MentalRayRenderSettings, ObjectType, RenderSettings,
};
use codec::types::DxfVersion;
use codec::{CadDocument, DwgReader, DwgWriter, DxfReader, DxfWriter};

/// The version AutoCAD writes for the base render settings of a MentalRay record.
const AUTOCAD_WRITES: i32 = 2;

fn mental_ray_drawing() -> CadDocument {
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    let handle = doc.allocate_handle();
    let owner = doc.header.named_objects_dict_handle;
    let mut object = ClassObject::new(ClassObjectData::MentalRayRenderSettings(
        MentalRayRenderSettings {
            base: RenderSettings {
                class_version: AUTOCAD_WRITES,
                name: "Final".to_string(),
                ..RenderSettings::default()
            },
            ..MentalRayRenderSettings::default()
        },
    ));
    object.handle = handle;
    object.owner = owner;
    doc.objects.insert(handle, ObjectType::ClassObject(object));
    doc
}

/// The base class version (group 90 after the AcDbRenderSettings subclass
/// marker) of the MENTALRAYRENDERSETTINGS record in a DXF text.
fn mental_ray_base_version_in_dxf(text: &str) -> i32 {
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    let pairs: Vec<(&str, &str)> = lines
        .chunks(2)
        .filter_map(|c| match c {
            [code, value] => Some((*code, *value)),
            _ => None,
        })
        .collect();
    let start = pairs
        .iter()
        .position(|&(code, value)| code == "0" && value == "MENTALRAYRENDERSETTINGS")
        .expect("the DXF holds a MENTALRAYRENDERSETTINGS record");
    let mut in_base = false;
    for &(code, value) in &pairs[start + 1..] {
        if code == "0" {
            break;
        }
        if code == "100" {
            in_base = value == "AcDbRenderSettings";
        } else if code == "90" && in_base {
            return value.parse().expect("integer class version");
        }
    }
    panic!("the MENTALRAYRENDERSETTINGS record has no base class version");
}

fn mental_ray_version(doc: &CadDocument) -> i32 {
    doc.objects
        .values()
        .find_map(|object| match object {
            ObjectType::ClassObject(ClassObject {
                data: ClassObjectData::MentalRayRenderSettings(settings),
                ..
            }) => Some(settings.base.class_version),
            _ => None,
        })
        .expect("a MentalRay render settings object")
}

#[test]
fn mental_ray_settings_are_written_to_dxf_with_the_autocad_version() {
    let dxf = DxfWriter::new(&mental_ray_drawing())
        .write_to_vec()
        .expect("write dxf");
    assert_eq!(
        mental_ray_base_version_in_dxf(&String::from_utf8_lossy(&dxf)),
        AUTOCAD_WRITES,
        "the DXF shows a MentalRay base class version AutoCAD does not write"
    );
}

#[test]
fn mental_ray_settings_keep_the_autocad_version_through_a_2018_dwg() {
    let bytes = DwgWriter::write_to_vec(&mental_ray_drawing()).expect("write dwg");
    let loaded = DwgReader::from_stream(Cursor::new(bytes))
        .read()
        .expect("read dwg");
    assert_eq!(
        mental_ray_version(&loaded),
        AUTOCAD_WRITES,
        "the MentalRay base class version changed through a DWG save"
    );
    let dxf = DxfWriter::new(&loaded).write_to_vec().expect("write dxf");
    assert_eq!(
        mental_ray_base_version_in_dxf(&String::from_utf8_lossy(&dxf)),
        AUTOCAD_WRITES,
    );
}

#[test]
fn mental_ray_settings_read_from_autocad_dxf_keep_the_autocad_version() {
    let dxf = DxfWriter::new(&mental_ray_drawing())
        .write_to_vec()
        .expect("write dxf");
    let read_back = DxfReader::from_reader(Cursor::new(dxf))
        .expect("open dxf")
        .read()
        .expect("read dxf");
    assert_eq!(
        mental_ray_version(&read_back),
        AUTOCAD_WRITES,
        "a DXF MentalRay record read back does not keep AutoCAD's base class version"
    );
}

/// Every field of the record holds a value other than its default, so a field
/// stored in the wrong place, read with the wrong type, or dropped on a save
/// changes the loaded record. The version fields are the only ones that keep
/// AutoCAD's value; the others are deliberately not AutoCAD's.
fn distinctive_mental_ray() -> MentalRayRenderSettings {
    MentalRayRenderSettings {
        base: RenderSettings {
            class_version: 4,
            name: "Distinct base".to_string(),
            fog_enabled: true,
            fog_background_enabled: false,
            backfaces_enabled: true,
            environment_image_enabled: false,
            environment_image_filename: "environment.hdr".to_string(),
            description: "base description".to_string(),
            display_index: 7,
            has_predefined: false,
        },
        version: 9,
        sampling_min: 3,
        sampling_max: 11,
        sampling_filter: 4,
        sampling_filter_width: 2.25,
        sampling_filter_height: 1.75,
        sampling_contrast: [0.11, 0.22, 0.33, 0.44],
        shadow_mode: 5,
        shadow_maps_enabled: true,
        ray_tracing_enabled: false,
        ray_trace_depth: [6, 7, 8],
        global_illumination_enabled: true,
        global_illumination_sample_count: 123,
        global_illumination_sample_radius_enabled: true,
        global_illumination_sample_radius: 0.625,
        photons_per_light: 4567,
        photon_trace_depth: [9, 10, 12],
        final_gathering_enabled: true,
        final_gathering_ray_count: 321,
        final_gathering_sample_radius_state: [true, false, true],
        final_gathering_sample_radius: [0.5, 2.5],
        light_luminance_scale: 1234.5,
        diagnostics_mode: 2,
        diagnostics_grid_mode: 3,
        diagnostics_grid_size: 6.5,
        diagnostics_photon_mode: 1,
        diagnostics_bsp_mode: 4,
        export_mi_enabled: true,
        description: "mental ray description".to_string(),
        tile_size: 48,
        tile_order: 3,
        memory_limit: 2048,
        diagnostics_samples_mode: true,
        energy_multiplier: 0.875,
    }
}

fn dwg_with_mental_ray(version: DxfVersion, settings: MentalRayRenderSettings) -> Vec<u8> {
    let mut doc = CadDocument::with_version(version);
    let handle = doc.allocate_handle();
    let owner = doc.header.named_objects_dict_handle;
    let mut object = ClassObject::new(ClassObjectData::MentalRayRenderSettings(settings));
    object.handle = handle;
    object.owner = owner;
    doc.objects.insert(handle, ObjectType::ClassObject(object));
    DwgWriter::write_to_vec(&doc).expect("write dwg")
}

fn load_mental_ray(bytes: Vec<u8>) -> MentalRayRenderSettings {
    let loaded = DwgReader::from_stream(Cursor::new(bytes))
        .read()
        .expect("read dwg");
    loaded
        .objects
        .values()
        .find_map(|object| match object {
            ObjectType::ClassObject(ClassObject {
                data: ClassObjectData::MentalRayRenderSettings(settings),
                ..
            }) => Some(settings.clone()),
            _ => None,
        })
        .expect("a MentalRay render settings object")
}

#[test]
fn mental_ray_every_field_survives_a_dwg_round_trip() {
    for version in [DxfVersion::AC1032, DxfVersion::AC1024] {
        let original = distinctive_mental_ray();
        let loaded = load_mental_ray(dwg_with_mental_ray(version, original.clone()));
        assert_eq!(
            loaded, original,
            "a MentalRay field changed through a DWG save ({version:?})"
        );
    }
}

#[test]
fn mental_ray_default_record_is_written_with_autocad_versions() {
    // AutoCAD refuses (ErrorStatus 53) a MENTALRAYRENDERSETTINGS whose subclass
    // version is 0, and silently drops one whose base class version is 0. A
    // record built from the defaults must therefore carry AutoCAD's 2 in both.
    let mut settings = MentalRayRenderSettings::default();
    settings.base.name = "Final".to_string();
    for version in [DxfVersion::AC1032, DxfVersion::AC1024] {
        let loaded = load_mental_ray(dwg_with_mental_ray(version, settings.clone()));
        assert_eq!(
            loaded.version, AUTOCAD_WRITES,
            "the default subclass version is not AutoCAD's ({version:?})"
        );
        assert_eq!(
            loaded.base.class_version, AUTOCAD_WRITES,
            "the default base class version is not AutoCAD's ({version:?})"
        );
    }
}
