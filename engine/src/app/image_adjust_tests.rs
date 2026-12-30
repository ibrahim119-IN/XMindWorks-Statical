//! IMAGEADJUST (and the ADJUST name it shares): brightness, contrast and fade are
//! stored on the IMAGE entity, change the pixels the display and the plot draw, and
//! undo as one step.

#[cfg(test)]
use crate::app::test_outcome::{refused, reply_ok, succeeds};
use super::{Message, OpenCADStudio};
use crate::scene::model::image_adjust::channel_map;
use crate::scene::model::image_model::ImageModel;
use codec::entities::RasterImage;
use codec::types::Vector3;
use codec::{EntityType, Handle};

/// A 2 x 2 PNG on disk for the IMAGE to reference, in a scratch file of its own.
fn test_png(name: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!(
        "tyrex-imageadjust-{}-{name}.png",
        std::process::id()
    ));
    let img = image::RgbaImage::from_fn(2, 2, |x, _| image::Rgba([(x * 200) as u8, 60, 200, 255]));
    img.save(&path).expect("write the test PNG");
    path
}

/// A drawing with one raster image, selected.
fn app_with_selected_image(name: &str) -> (OpenCADStudio, Handle) {
    let mut app = OpenCADStudio::new_for_test();
    reply_ok(&app.automation_op(r#"{"op":"new"}"#));
    let path = test_png(name);
    let image = RasterImage::new(
        &path.to_string_lossy(),
        Vector3::new(0.0, 0.0, 0.0),
        2.0,
        2.0,
    );
    let handle = app
        .commit_entity_handle(EntityType::RasterImage(image))
        .expect("the image is added");
    let i = app.active_tab;
    app.tabs[i].scene.selected.insert(handle);
    (app, handle)
}

fn stored(app: &OpenCADStudio, handle: Handle) -> (u8, u8, u8) {
    let i = app.active_tab;
    match app.tabs[i].scene.document.get_entity(handle) {
        Some(EntityType::RasterImage(img)) => (img.brightness, img.contrast, img.fade),
        other => panic!("expected a raster image, found {other:?}"),
    }
}

fn error_text(app: &OpenCADStudio) -> String {
    app.command_line.last_error.clone().unwrap_or_default()
}

#[test]
fn imageadjust_brightness_is_stored_and_changes_the_pixels_drawn() {
    let (mut app, handle) = app_with_selected_image("brightness");
    succeeds(&mut app, |a| a.run_command_line("IMAGEADJUST BRIGHTNESS 75"));
    assert_eq!(stored(&app, handle), (75, 50, 0));
    let i = app.active_tab;
    let Some(EntityType::RasterImage(img)) = app.tabs[i].scene.document.get_entity(handle) else {
        panic!("the image is still there");
    };
    let plain = ImageModel::from_raster_image(&RasterImage {
        brightness: 50,
        ..img.clone()
    })
    .expect("the test image decodes");
    let adjusted = ImageModel::from_raster_image(img).expect("the test image decodes");
    // The first pixel is red 0, green 60, blue 200: its channels follow the measured map.
    let map = channel_map(75, 50, 0);
    assert_eq!(adjusted.pixels[1], map[60], "green is mapped");
    assert_eq!(adjusted.pixels[2], map[200], "blue is mapped");
    assert_eq!(adjusted.pixels[3], 255, "alpha is kept");
    assert_ne!(adjusted.pixels, plain.pixels, "the drawn pixels change");
    assert_eq!(adjusted.opacity, 1.0, "fade is not opacity");
}

#[test]
fn imageadjust_contrast_and_fade_are_stored_and_fade_is_part_of_the_pixels() {
    let (mut app, handle) = app_with_selected_image("contrast-fade");
    succeeds(&mut app, |a| a.run_command_line("IMAGEADJUST CONTRAST 30"));
    succeeds(&mut app, |a| a.run_command_line("IMAGEADJUST FADE 40"));
    assert_eq!(stored(&app, handle), (50, 30, 40));
    let i = app.active_tab;
    let Some(EntityType::RasterImage(img)) = app.tabs[i].scene.document.get_entity(handle) else {
        panic!("the image is still there");
    };
    let model = ImageModel::from_raster_image(img).expect("the test image decodes");
    assert_eq!(model.opacity, 1.0);
    let map = channel_map(50, 30, 40);
    assert_eq!(
        model.pixels[1], map[60],
        "contrast and fade are both in the pixels"
    );
}

#[test]
fn imageadjust_values_are_checked_and_each_change_is_one_undo_step() {
    let (mut app, handle) = app_with_selected_image("undo");
    succeeds(&mut app, |a| a.run_command_line("IMAGEADJUST BRIGHTNESS 120"));
    assert_eq!(stored(&app, handle).0, 100, "values above 100 stop at 100");
    succeeds(&mut app, |a| a.run_command_line("IMAGEADJUST CONTRAST 20"));
    assert_eq!(stored(&app, handle).1, 20);
    app.active_modal = None;
    let _ = app.update(Message::Undo);
    assert_eq!(stored(&app, handle).1, 50, "one undo step");
    assert_eq!(stored(&app, handle).0, 100, "the earlier change stays");
}

#[test]
fn imageadjust_with_no_image_selected_refuses_and_changes_nothing() {
    let (mut app, handle) = app_with_selected_image("refuse");
    let i = app.active_tab;
    app.tabs[i].scene.selected.clear();
    refused(&mut app, "ADJUST: select raster image(s) first.", |a| a.run_command_line("IMAGEADJUST BRIGHTNESS 75"));
    assert!(
        error_text(&app).contains("select raster image(s) first"),
        "{}",
        error_text(&app)
    );
    assert_eq!(stored(&app, handle), (50, 50, 0));
}

#[test]
fn image_adjust_values_survive_dxf_and_dwg_round_trips() {
    let (mut app, handle) = app_with_selected_image("round-trip");
    succeeds(&mut app, |a| a.run_command_line("IMAGEADJUST BRIGHTNESS 70"));
    succeeds(&mut app, |a| a.run_command_line("IMAGEADJUST CONTRAST 30"));
    succeeds(&mut app, |a| a.run_command_line("IMAGEADJUST FADE 40"));
    let i = app.active_tab;
    let values = |document: &codec::CadDocument| match document.get_entity(handle) {
        Some(EntityType::RasterImage(img)) => (img.brightness, img.contrast, img.fade),
        other => panic!("expected a raster image, found {other:?}"),
    };
    let dxf = codec::DxfWriter::new(&app.tabs[i].scene.document)
        .write_to_vec()
        .expect("write DXF");
    let read = codec::DxfReader::from_reader(std::io::Cursor::new(dxf))
        .expect("open DXF")
        .read()
        .expect("read DXF");
    assert_eq!(values(&read), (70, 30, 40), "DXF keeps 281/282/283");
    let dwg = codec::DwgWriter::write_to_vec(&app.tabs[i].scene.document).expect("write DWG");
    let read = codec::DwgReader::from_stream(std::io::Cursor::new(dwg))
        .read()
        .expect("read DWG");
    assert_eq!(values(&read), (70, 30, 40), "DWG keeps the same values");
}

#[test]
fn the_adjust_name_still_adjusts_the_selected_image() {
    let (mut app, handle) = app_with_selected_image("adjust-name");
    succeeds(&mut app, |a| a.run_command_line("ADJUST FADE 25"));
    assert_eq!(stored(&app, handle), (50, 50, 25));
}
