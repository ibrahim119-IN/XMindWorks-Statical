//! Consolidated integration test runner for OpenCADStudio.
//!
//! Gathers and executes all integration test suites as submodules within a
//! single test binary.

// The owned codec is deliberately excluded from workspace membership, and its
// upstream benchmark/property-test dev dependencies are outside our frozen
// application lock. Compile its exact identity source module here so its unit
// contracts run in the existing locked integration lane without new packages.
use codec::entities::{EntityType, LwVertex};
use codec::{entities, types, xdata};
#[path = "../vendor/opencadcodec/src/entities/path_identity.rs"]
mod owned_codec_path_identity;

#[path = "active_space_roundtrip.rs"]
mod active_space_roundtrip;

#[path = "annotative_context_roundtrip.rs"]
mod annotative_context_roundtrip;

#[path = "annotative_context_synthesis.rs"]
mod annotative_context_synthesis;

#[path = "block_hatch_export.rs"]
mod block_hatch_export;

#[path = "block_text_draw_depth.rs"]
mod block_text_draw_depth;

#[path = "dim_copy_check.rs"]
mod dim_copy_check;

#[path = "dim_leader_render_check.rs"]
mod dim_leader_render_check;

#[path = "dim_line_color_roundtrip.rs"]
mod dim_line_color_roundtrip;

#[path = "dimstyle_txtdirection_dxf.rs"]
mod dimstyle_txtdirection_dxf;

#[path = "dwg_large_arrays.rs"]
mod dwg_large_arrays;

#[path = "explode_regression.rs"]
mod explode_regression;

#[path = "flatten_regression.rs"]
mod flatten_regression;

#[path = "hatch_shader_lod.rs"]
mod hatch_shader_lod;

#[path = "mesh_shader_limits.rs"]
mod mesh_shader_limits;

#[path = "t6x3c_lossy_networks.rs"]
mod t6x3c_lossy_networks;

#[path = "page_setup_root_repair.rs"]
mod page_setup_root_repair;

#[path = "parametric_constraints_solve.rs"]
mod parametric_constraints_solve;

#[path = "pdf_export_images_check.rs"]
mod pdf_export_images_check;

#[path = "pdf_export_text_check.rs"]
mod pdf_export_text_check;

#[path = "presspull_curved_boundary.rs"]
mod presspull_curved_boundary;

#[path = "section_plane_roundtrip.rs"]
mod section_plane_roundtrip;

#[path = "text_font_rendering.rs"]
mod text_font_rendering;

#[path = "text_shader_minification.rs"]
mod text_shader_minification;

#[path = "ucs_face_plane.rs"]
mod ucs_face_plane;

#[path = "viewport_wide_polyline_plot_width.rs"]
mod viewport_wide_polyline_plot_width;

#[path = "viewport_outline_plot.rs"]
mod viewport_outline_plot;

#[path = "xclip_plot_test.rs"]
mod xclip_plot_test;

#[path = "named_plot_style_roundtrip.rs"]
mod named_plot_style_roundtrip;

#[path = "zoom_extents_coverage.rs"]
mod zoom_extents_coverage;

#[path = "zoom_extents_xline.rs"]
mod zoom_extents_xline;

#[path = "dxf_autocad_object_layouts.rs"]
mod dxf_autocad_object_layouts;

#[path = "dwg_autocad_handseed.rs"]
mod dwg_autocad_handseed;

#[path = "t6f_fields.rs"]
mod t6f_fields;
mod t6x5_dynamic_actions;

#[path = "t6p1_polyline_linetype.rs"]
mod t6p1_polyline_linetype;

#[path = "t6p1_scale_action.rs"]
mod t6p1_scale_action;

#[path = "t6p4_dynamic_copy_prune.rs"]
mod t6p4_dynamic_copy_prune;

#[path = "t6p4_eval_graph_prune.rs"]
mod t6p4_eval_graph_prune;
#[path = "dwg_dimstyle_template.rs"]
mod dwg_dimstyle_template;

#[path = "dwg_mentalray_version.rs"]
mod dwg_mentalray_version;

#[path = "t6p7_block_record_names.rs"]
mod t6p7_block_record_names;

#[path = "t6p7_unknown_class_records.rs"]
mod t6p7_unknown_class_records;

#[path = "t6p8_r2004_proxy_strings.rs"]
mod t6p8_r2004_proxy_strings;

#[path = "entity_roundtrip_matrix.rs"]
mod entity_roundtrip_matrix;

#[path = "autocad_sample_roundtrip.rs"]
mod autocad_sample_roundtrip;

/// `autotests` is off, so a `tests/*.rs` file that is not named above is compiled into nothing and
/// its tests never run, with no sign in the output. This fails instead.
#[test]
fn every_test_file_is_registered_in_this_runner() {
    let registered = include_str!("integration.rs");
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/tests");
    let mut missing = Vec::new();
    for entry in std::fs::read_dir(folder).expect("the tests folder") {
        let name = entry.expect("a tests folder entry").file_name().to_string_lossy().into_owned();
        if !name.ends_with(".rs") || name == "integration.rs" {
            continue;
        }
        // Registered either with a #[path = "name.rs"] or as a plain `mod name;`.
        let stem = name.trim_end_matches(".rs");
        if !registered.contains(&format!("\"{name}\"")) && !registered.contains(&format!("mod {stem};")) {
            missing.push(name);
        }
    }
    assert!(missing.is_empty(), "not registered in tests/integration.rs, so they never run: {missing:?}");
}
