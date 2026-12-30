//! The UI3 icon spec for the ribbon buttons the Home, Output and Add-ins tabs
//! gained: a 24-unit grid, strokes only, round caps and joins, stroke width 1.5,
//! the three tones of the theme (existing objects `#b4b6b9`, created result
//! `#6db7ed`, guide `#888888` dashed), and no style, text or metadata.

/// The colour tones an icon may use.
const TONES: &[&str] = &["#b4b6b9", "#6db7ed", "#888888"];

/// The icons added by UI3, read at compile time from the asset folder. UI5-B9
/// redrew the last of them (preview, plotstyle, publish, export, pluginmanager)
/// under the UI5 tone spec, so the list is now empty.
const NEW_ICONS: &[(&str, &[u8])] = &[];

/// The value of attribute `name` on `element`, when it has one.
fn attr<'a>(element: &'a str, name: &str) -> Option<&'a str> {
    let needle = format!(" {name}=\"");
    let start = element.find(&needle)? + needle.len();
    let end = element[start..].find('"')? + start;
    Some(&element[start..end])
}

/// Every `#rrggbb` or `#rgb` colour the source names, lowercased.
fn colour_tokens(source: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let bytes = source.as_bytes();
    for (index, byte) in bytes.iter().enumerate() {
        if *byte != b'#' {
            continue;
        }
        let length = bytes[index + 1..]
            .iter()
            .take_while(|b| b.is_ascii_hexdigit())
            .count();
        if matches!(length, 3 | 6) {
            tokens.push(source[index..index + 1 + length].to_ascii_lowercase());
        }
    }
    tokens
}

/// Every way `source` breaks the UI3 icon spec, one line each.
fn spec_violations(source: &str) -> Vec<String> {
    let mut problems = Vec::new();
    if !source.trim_start().starts_with("<svg") {
        problems.push("does not start with <svg".to_string());
    }
    if !source.contains("viewBox=\"0 0 24 24\"") {
        problems.push("is not on the 0 0 24 24 grid".to_string());
    }
    for banned in [
        "style",
        "class=",
        "<text",
        "<title",
        "<desc",
        "<metadata",
        "<style",
    ] {
        if source.contains(banned) {
            problems.push(format!("contains {banned}"));
        }
    }
    for token in colour_tokens(source) {
        if !TONES.contains(&token.as_str()) {
            problems.push(format!("uses colour {token}"));
        }
    }
    // Each drawn element is a stroke with the same caps, joins and width.
    for element in source.split('<').skip(1) {
        if element.starts_with("svg") || element.starts_with('/') {
            continue;
        }
        let Some(stroke) = attr(element, "stroke") else {
            problems.push(format!("element without a stroke: <{}", element.trim_end()));
            continue;
        };
        if attr(element, "fill").is_some_and(|fill| fill != "none") {
            problems.push(format!("filled element: <{}", element.trim_end()));
        }
        if attr(element, "stroke-width") != Some("1.5") {
            problems.push(format!("stroke width is not 1.5: <{}", element.trim_end()));
        }
        if attr(element, "stroke-linecap") != Some("round")
            || attr(element, "stroke-linejoin") != Some("round")
        {
            problems.push(format!(
                "caps or joins are not round: <{}",
                element.trim_end()
            ));
        }
        if stroke == "#888888" && attr(element, "stroke-dasharray") != Some("3 2") {
            problems.push(format!(
                "guide tone is not dashed 3 2: <{}",
                element.trim_end()
            ));
        }
    }
    problems
}

#[test]
fn every_new_ui3_icon_follows_the_two_tone_spec() {
    let mut problems = Vec::new();
    for (name, bytes) in NEW_ICONS {
        let source = std::str::from_utf8(bytes).expect("icons are UTF-8 SVG");
        for problem in spec_violations(source) {
            problems.push(format!("{name}: {problem}"));
        }
    }
    assert!(problems.is_empty(), "{problems:#?}");
}

/// The spec check rejects what it names, so a passing icon test means something.
#[test]
fn the_icon_spec_check_rejects_a_style_a_foreign_colour_and_a_filled_shape() {
    let bad = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M1 1" style="fill:red" stroke="#ff0000" stroke-width="1.625"/><rect fill="#b4b6b9" stroke="#888888" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
    let problems = spec_violations(bad);
    assert!(problems.iter().any(|p| p.contains("style")), "{problems:?}");
    assert!(
        problems.iter().any(|p| p.contains("#ff0000")),
        "{problems:?}"
    );
    assert!(
        problems.iter().any(|p| p.contains("stroke width")),
        "{problems:?}"
    );
    assert!(
        problems.iter().any(|p| p.contains("filled")),
        "{problems:?}"
    );
    assert!(
        problems.iter().any(|p| p.contains("dashed")),
        "{problems:?}"
    );
}

/// The Draw and Modify icons redrawn by UI5-B1 (Home panels, split children
/// and slide-outs), read at compile time from the asset folder.
const UI5_B1_ICONS: &[(&str, &[u8])] = &[
    (
        "align_bottom.svg",
        include_bytes!("../../assets/icons/align_bottom.svg"),
    ),
    (
        "align_hcenter.svg",
        include_bytes!("../../assets/icons/align_hcenter.svg"),
    ),
    (
        "align_left.svg",
        include_bytes!("../../assets/icons/align_left.svg"),
    ),
    (
        "align_right.svg",
        include_bytes!("../../assets/icons/align_right.svg"),
    ),
    (
        "align_top.svg",
        include_bytes!("../../assets/icons/align_top.svg"),
    ),
    (
        "align_vcenter.svg",
        include_bytes!("../../assets/icons/align_vcenter.svg"),
    ),
    (
        "arc/arc_3p.svg",
        include_bytes!("../../assets/icons/arc/arc_3p.svg"),
    ),
    (
        "arc/arc_cont.svg",
        include_bytes!("../../assets/icons/arc/arc_cont.svg"),
    ),
    (
        "arc/arc_csa.svg",
        include_bytes!("../../assets/icons/arc/arc_csa.svg"),
    ),
    (
        "arc/arc_cse.svg",
        include_bytes!("../../assets/icons/arc/arc_cse.svg"),
    ),
    (
        "arc/arc_csl.svg",
        include_bytes!("../../assets/icons/arc/arc_csl.svg"),
    ),
    (
        "arc/arc_sca.svg",
        include_bytes!("../../assets/icons/arc/arc_sca.svg"),
    ),
    (
        "arc/arc_sce.svg",
        include_bytes!("../../assets/icons/arc/arc_sce.svg"),
    ),
    (
        "arc/arc_scl.svg",
        include_bytes!("../../assets/icons/arc/arc_scl.svg"),
    ),
    (
        "arc/arc_sea.svg",
        include_bytes!("../../assets/icons/arc/arc_sea.svg"),
    ),
    (
        "arc/arc_sed.svg",
        include_bytes!("../../assets/icons/arc/arc_sed.svg"),
    ),
    (
        "arc/arc_ser.svg",
        include_bytes!("../../assets/icons/arc/arc_ser.svg"),
    ),
    (
        "array_path.svg",
        include_bytes!("../../assets/icons/array_path.svg"),
    ),
    (
        "array_polar.svg",
        include_bytes!("../../assets/icons/array_polar.svg"),
    ),
    (
        "array_rect.svg",
        include_bytes!("../../assets/icons/array_rect.svg"),
    ),
    ("blend.svg", include_bytes!("../../assets/icons/blend.svg")),
    (
        "boundary.svg",
        include_bytes!("../../assets/icons/boundary.svg"),
    ),
    (
        "chamfer.svg",
        include_bytes!("../../assets/icons/chamfer.svg"),
    ),
    (
        "circle/circle_2p.svg",
        include_bytes!("../../assets/icons/circle/circle_2p.svg"),
    ),
    (
        "circle/circle_3p.svg",
        include_bytes!("../../assets/icons/circle/circle_3p.svg"),
    ),
    (
        "circle/circle_cd.svg",
        include_bytes!("../../assets/icons/circle/circle_cd.svg"),
    ),
    (
        "circle/circle_cr.svg",
        include_bytes!("../../assets/icons/circle/circle_cr.svg"),
    ),
    (
        "circle/circle_ttr.svg",
        include_bytes!("../../assets/icons/circle/circle_ttr.svg"),
    ),
    (
        "circle/circle_ttt.svg",
        include_bytes!("../../assets/icons/circle/circle_ttt.svg"),
    ),
    ("copy.svg", include_bytes!("../../assets/icons/copy.svg")),
    (
        "divide.svg",
        include_bytes!("../../assets/icons/divide.svg"),
    ),
    ("donut.svg", include_bytes!("../../assets/icons/donut.svg")),
    (
        "ellipse/ellipse_arc.svg",
        include_bytes!("../../assets/icons/ellipse/ellipse_arc.svg"),
    ),
    (
        "ellipse/ellipse_axis.svg",
        include_bytes!("../../assets/icons/ellipse/ellipse_axis.svg"),
    ),
    (
        "ellipse/ellipse_ctr.svg",
        include_bytes!("../../assets/icons/ellipse/ellipse_ctr.svg"),
    ),
    ("erase.svg", include_bytes!("../../assets/icons/erase.svg")),
    (
        "explode.svg",
        include_bytes!("../../assets/icons/explode.svg"),
    ),
    (
        "extend.svg",
        include_bytes!("../../assets/icons/extend.svg"),
    ),
    (
        "fillet.svg",
        include_bytes!("../../assets/icons/fillet.svg"),
    ),
    (
        "hatch/hatch_boundary.svg",
        include_bytes!("../../assets/icons/hatch/hatch_boundary.svg"),
    ),
    (
        "hatch/hatch_gradient_home.svg",
        include_bytes!("../../assets/icons/hatch/hatch_gradient_home.svg"),
    ),
    (
        "hatch/hatch_lines_home.svg",
        include_bytes!("../../assets/icons/hatch/hatch_lines_home.svg"),
    ),
    ("helix.svg", include_bytes!("../../assets/icons/helix.svg")),
    (
        "line_home.svg",
        include_bytes!("../../assets/icons/line_home.svg"),
    ),
    (
        "measure_home.svg",
        include_bytes!("../../assets/icons/measure_home.svg"),
    ),
    (
        "mirror.svg",
        include_bytes!("../../assets/icons/mirror.svg"),
    ),
    ("mline.svg", include_bytes!("../../assets/icons/mline.svg")),
    (
        "modify_align.svg",
        include_bytes!("../../assets/icons/modify_align.svg"),
    ),
    (
        "modify_break.svg",
        include_bytes!("../../assets/icons/modify_break.svg"),
    ),
    (
        "modify_breakatpoint.svg",
        include_bytes!("../../assets/icons/modify_breakatpoint.svg"),
    ),
    (
        "modify_draworder.svg",
        include_bytes!("../../assets/icons/modify_draworder.svg"),
    ),
    (
        "modify_hatchedit.svg",
        include_bytes!("../../assets/icons/modify_hatchedit.svg"),
    ),
    (
        "modify_join.svg",
        include_bytes!("../../assets/icons/modify_join.svg"),
    ),
    (
        "modify_lengthen.svg",
        include_bytes!("../../assets/icons/modify_lengthen.svg"),
    ),
    (
        "modify_ncopy.svg",
        include_bytes!("../../assets/icons/modify_ncopy.svg"),
    ),
    (
        "modify_pedit.svg",
        include_bytes!("../../assets/icons/modify_pedit.svg"),
    ),
    (
        "modify_reverse_home.svg",
        include_bytes!("../../assets/icons/modify_reverse_home.svg"),
    ),
    (
        "modify_setbylayer.svg",
        include_bytes!("../../assets/icons/modify_setbylayer.svg"),
    ),
    (
        "modify_splinedit.svg",
        include_bytes!("../../assets/icons/modify_splinedit.svg"),
    ),
    ("move.svg", include_bytes!("../../assets/icons/move.svg")),
    (
        "multipoint.svg",
        include_bytes!("../../assets/icons/multipoint.svg"),
    ),
    (
        "offset.svg",
        include_bytes!("../../assets/icons/offset.svg"),
    ),
    (
        "overkill.svg",
        include_bytes!("../../assets/icons/overkill.svg"),
    ),
    ("point.svg", include_bytes!("../../assets/icons/point.svg")),
    (
        "polyline.svg",
        include_bytes!("../../assets/icons/polyline.svg"),
    ),
    ("ray.svg", include_bytes!("../../assets/icons/ray.svg")),
    (
        "region_home.svg",
        include_bytes!("../../assets/icons/region_home.svg"),
    ),
    (
        "revcloud_home.svg",
        include_bytes!("../../assets/icons/revcloud_home.svg"),
    ),
    (
        "rotate.svg",
        include_bytes!("../../assets/icons/rotate.svg"),
    ),
    ("scale.svg", include_bytes!("../../assets/icons/scale.svg")),
    (
        "shapes/poly_c.svg",
        include_bytes!("../../assets/icons/shapes/poly_c.svg"),
    ),
    (
        "shapes/poly_e.svg",
        include_bytes!("../../assets/icons/shapes/poly_e.svg"),
    ),
    (
        "shapes/poly_i.svg",
        include_bytes!("../../assets/icons/shapes/poly_i.svg"),
    ),
    (
        "shapes/rect_cen.svg",
        include_bytes!("../../assets/icons/shapes/rect_cen.svg"),
    ),
    (
        "shapes/rect_home.svg",
        include_bytes!("../../assets/icons/shapes/rect_home.svg"),
    ),
    (
        "shapes/rect_rot.svg",
        include_bytes!("../../assets/icons/shapes/rect_rot.svg"),
    ),
    (
        "sketch.svg",
        include_bytes!("../../assets/icons/sketch.svg"),
    ),
    (
        "spline.svg",
        include_bytes!("../../assets/icons/spline.svg"),
    ),
    (
        "spline_cv.svg",
        include_bytes!("../../assets/icons/spline_cv.svg"),
    ),
    (
        "stretch.svg",
        include_bytes!("../../assets/icons/stretch.svg"),
    ),
    ("trim.svg", include_bytes!("../../assets/icons/trim.svg")),
    (
        "wipeout.svg",
        include_bytes!("../../assets/icons/wipeout.svg"),
    ),
    ("xline.svg", include_bytes!("../../assets/icons/xline.svg")),
];

/// The UI5 tones: stroke colour, stroke width, and the dash of that tone. The
/// existing objects are 1.5, the created result 1.75, and the dashed guide
/// 1.25 with a `2.5 1.75` dash; only the guide is dashed.
const UI5_TONES: &[(&str, &str, Option<&str>)] = &[
    ("#b4b6b9", "1.5", None),
    ("#6db7ed", "1.75", None),
    ("#888888", "1.25", Some("2.5 1.75")),
];

/// Every way `source` breaks the UI5 tone spec, one line each.
fn ui5_spec_violations(source: &str) -> Vec<String> {
    let mut problems = Vec::new();
    if !source.trim_start().starts_with("<svg") {
        problems.push("does not start with <svg".to_string());
    }
    if !source.contains("viewBox=\"0 0 24 24\"") {
        problems.push("is not on the 0 0 24 24 grid".to_string());
    }
    if source.contains(" width=\"") || source.contains(" height=\"") {
        problems.push("sets a width or height".to_string());
    }
    for banned in [
        "style",
        "class=",
        "<text",
        "<title",
        "<desc",
        "<metadata",
        "<style",
        "<use",
    ] {
        if source.contains(banned) {
            problems.push(format!("contains {banned}"));
        }
    }
    for token in colour_tokens(source) {
        if !UI5_TONES.iter().any(|(colour, _, _)| *colour == token) {
            problems.push(format!("uses colour {token}"));
        }
    }
    for element in source.split('<').skip(1) {
        if element.starts_with("svg") || element.starts_with('/') {
            continue;
        }
        let shown = element.trim_end();
        let Some(stroke) = attr(element, "stroke") else {
            problems.push(format!("element without a stroke: <{shown}"));
            continue;
        };
        let Some((_, width, dash)) = UI5_TONES.iter().find(|(colour, _, _)| *colour == stroke)
        else {
            problems.push(format!("stroke is not a tone: <{shown}"));
            continue;
        };
        // A solid created face (the UI5 "solid mark" exception) may be filled with
        // the created tone only; existing and guide tones stay unfilled.
        let solid_created = stroke == "#6db7ed" && attr(element, "fill") == Some("#6db7ed");
        if attr(element, "fill") != Some("none") && !solid_created {
            problems.push(format!("element is not fill none: <{shown}"));
        }
        if attr(element, "stroke-width") != Some(*width) {
            problems.push(format!("stroke width is not {width}: <{shown}"));
        }
        if attr(element, "stroke-linecap") != Some("round")
            || attr(element, "stroke-linejoin") != Some("round")
        {
            problems.push(format!("caps or joins are not round: <{shown}"));
        }
        if attr(element, "stroke-dasharray") != *dash {
            problems.push(format!("dash is not {dash:?}: <{shown}"));
        }
    }
    problems
}

#[test]
fn every_ui5_b1_icon_follows_the_tone_spec() {
    let mut problems = Vec::new();
    for (name, bytes) in UI5_B1_ICONS {
        let source = std::str::from_utf8(bytes).expect("icons are UTF-8 SVG");
        for problem in ui5_spec_violations(source) {
            problems.push(format!("{name}: {problem}"));
        }
    }
    assert!(problems.is_empty(), "{problems:#?}");
}

/// The Annotation panel and Annotate tab icons redrawn by UI5-B2 (Text,
/// Dimension and Leader families, split children, style-combo rows, the
/// centre tools and the annotation-scale tools), read at compile time.
const UI5_B2_ICONS: &[(&str, &[u8])] = &[
    (
        "add_scale.svg",
        include_bytes!("../../assets/icons/add_scale.svg"),
    ),
    (
        "annoreset.svg",
        include_bytes!("../../assets/icons/annoreset.svg"),
    ),
    (
        "center_disassoc.svg",
        include_bytes!("../../assets/icons/center_disassoc.svg"),
    ),
    (
        "center_reassoc.svg",
        include_bytes!("../../assets/icons/center_reassoc.svg"),
    ),
    (
        "center_reset.svg",
        include_bytes!("../../assets/icons/center_reset.svg"),
    ),
    (
        "centerline.svg",
        include_bytes!("../../assets/icons/centerline.svg"),
    ),
    (
        "centermark.svg",
        include_bytes!("../../assets/icons/centermark.svg"),
    ),
    (
        "data_extract_table.svg",
        include_bytes!("../../assets/icons/data_extract_table.svg"),
    ),
    (
        "data_link.svg",
        include_bytes!("../../assets/icons/data_link.svg"),
    ),
    (
        "ddedit.svg",
        include_bytes!("../../assets/icons/ddedit.svg"),
    ),
    (
        "delete_scale.svg",
        include_bytes!("../../assets/icons/delete_scale.svg"),
    ),
    (
        "dim_aligned.svg",
        include_bytes!("../../assets/icons/dim_aligned.svg"),
    ),
    (
        "dim_angular.svg",
        include_bytes!("../../assets/icons/dim_angular.svg"),
    ),
    (
        "dim_arc.svg",
        include_bytes!("../../assets/icons/dim_arc.svg"),
    ),
    (
        "dim_baseline.svg",
        include_bytes!("../../assets/icons/dim_baseline.svg"),
    ),
    (
        "dim_break.svg",
        include_bytes!("../../assets/icons/dim_break.svg"),
    ),
    (
        "dim_continue.svg",
        include_bytes!("../../assets/icons/dim_continue.svg"),
    ),
    (
        "dim_diameter.svg",
        include_bytes!("../../assets/icons/dim_diameter.svg"),
    ),
    (
        "dim_edit.svg",
        include_bytes!("../../assets/icons/dim_edit.svg"),
    ),
    (
        "dim_jog.svg",
        include_bytes!("../../assets/icons/dim_jog.svg"),
    ),
    (
        "dim_jogged.svg",
        include_bytes!("../../assets/icons/dim_jogged.svg"),
    ),
    (
        "dim_linear.svg",
        include_bytes!("../../assets/icons/dim_linear.svg"),
    ),
    (
        "dim_ordinate.svg",
        include_bytes!("../../assets/icons/dim_ordinate.svg"),
    ),
    (
        "dim_radius.svg",
        include_bytes!("../../assets/icons/dim_radius.svg"),
    ),
    (
        "dim_space.svg",
        include_bytes!("../../assets/icons/dim_space.svg"),
    ),
    (
        "dim_tedit.svg",
        include_bytes!("../../assets/icons/dim_tedit.svg"),
    ),
    ("find.svg", include_bytes!("../../assets/icons/find.svg")),
    (
        "leader.svg",
        include_bytes!("../../assets/icons/leader.svg"),
    ),
    (
        "mleader.svg",
        include_bytes!("../../assets/icons/mleader.svg"),
    ),
    (
        "mleader_add.svg",
        include_bytes!("../../assets/icons/mleader_add.svg"),
    ),
    (
        "mleader_align.svg",
        include_bytes!("../../assets/icons/mleader_align.svg"),
    ),
    (
        "mleader_collect.svg",
        include_bytes!("../../assets/icons/mleader_collect.svg"),
    ),
    (
        "mleader_remove.svg",
        include_bytes!("../../assets/icons/mleader_remove.svg"),
    ),
    ("mtext.svg", include_bytes!("../../assets/icons/mtext.svg")),
    ("qdim.svg", include_bytes!("../../assets/icons/qdim.svg")),
    (
        "scale_list_edit.svg",
        include_bytes!("../../assets/icons/scale_list_edit.svg"),
    ),
    (
        "table_home.svg",
        include_bytes!("../../assets/icons/table_home.svg"),
    ),
    ("text.svg", include_bytes!("../../assets/icons/text.svg")),
    (
        "tolerance.svg",
        include_bytes!("../../assets/icons/tolerance.svg"),
    ),
];

#[test]
fn every_ui5_b2_icon_follows_the_tone_spec() {
    let mut problems = Vec::new();
    for (name, bytes) in UI5_B2_ICONS {
        let source = std::str::from_utf8(bytes).expect("icons are UTF-8 SVG");
        for problem in ui5_spec_violations(source) {
            problems.push(format!("{name}: {problem}"));
        }
    }
    assert!(problems.is_empty(), "{problems:#?}");
}

/// The Home panels' Layers, Block, Properties, Groups, Utilities and Clipboard
/// icons redrawn by UI5-B3, read at compile time. The Block editor's Parameter,
/// Action, Visibility States and Save As tools and the Reference Edit tool have
/// their own files, so no two tools share a picture.
const UI5_B3_ICONS: &[(&str, &[u8])] = &[
    ("area.svg", include_bytes!("../../assets/icons/area.svg")),
    (
        "attdef.svg",
        include_bytes!("../../assets/icons/attdef.svg"),
    ),
    (
        "attedit.svg",
        include_bytes!("../../assets/icons/attedit.svg"),
    ),
    (
        "attman.svg",
        include_bytes!("../../assets/icons/attman.svg"),
    ),
    (
        "attsync.svg",
        include_bytes!("../../assets/icons/attsync.svg"),
    ),
    (
        "base_point.svg",
        include_bytes!("../../assets/icons/base_point.svg"),
    ),
    (
        "block_action.svg",
        include_bytes!("../../assets/icons/block_action.svg"),
    ),
    (
        "block_parameter.svg",
        include_bytes!("../../assets/icons/block_parameter.svg"),
    ),
    (
        "block_saveas.svg",
        include_bytes!("../../assets/icons/block_saveas.svg"),
    ),
    (
        "block_vstate.svg",
        include_bytes!("../../assets/icons/block_vstate.svg"),
    ),
    (
        "blocks/block.svg",
        include_bytes!("../../assets/icons/blocks/block.svg"),
    ),
    (
        "blocks/insert.svg",
        include_bytes!("../../assets/icons/blocks/insert.svg"),
    ),
    (
        "copy_base.svg",
        include_bytes!("../../assets/icons/copy_base.svg"),
    ),
    (
        "copy_clip.svg",
        include_bytes!("../../assets/icons/copy_clip.svg"),
    ),
    ("cut.svg", include_bytes!("../../assets/icons/cut.svg")),
    (
        "edit_block.svg",
        include_bytes!("../../assets/icons/edit_block.svg"),
    ),
    ("group.svg", include_bytes!("../../assets/icons/group.svg")),
    (
        "group_selection.svg",
        include_bytes!("../../assets/icons/group_selection.svg"),
    ),
    ("id.svg", include_bytes!("../../assets/icons/id.svg")),
    (
        "layers/layfrz.svg",
        include_bytes!("../../assets/icons/layers/layfrz.svg"),
    ),
    (
        "layers/layiso.svg",
        include_bytes!("../../assets/icons/layers/layiso.svg"),
    ),
    (
        "layers/laylck.svg",
        include_bytes!("../../assets/icons/layers/laylck.svg"),
    ),
    (
        "layers/laymatch.svg",
        include_bytes!("../../assets/icons/layers/laymatch.svg"),
    ),
    (
        "layers/laymcur.svg",
        include_bytes!("../../assets/icons/layers/laymcur.svg"),
    ),
    (
        "layers/layoff.svg",
        include_bytes!("../../assets/icons/layers/layoff.svg"),
    ),
    (
        "layers/layon.svg",
        include_bytes!("../../assets/icons/layers/layon.svg"),
    ),
    (
        "layers/laythw.svg",
        include_bytes!("../../assets/icons/layers/laythw.svg"),
    ),
    (
        "layers/layulk.svg",
        include_bytes!("../../assets/icons/layers/layulk.svg"),
    ),
    (
        "layers/layuniso.svg",
        include_bytes!("../../assets/icons/layers/layuniso.svg"),
    ),
    (
        "layers/layvpfrz.svg",
        include_bytes!("../../assets/icons/layers/layvpfrz.svg"),
    ),
    (
        "layers/layvpthw.svg",
        include_bytes!("../../assets/icons/layers/layvpthw.svg"),
    ),
    (
        "layers/panel.svg",
        include_bytes!("../../assets/icons/layers/panel.svg"),
    ),
    ("list.svg", include_bytes!("../../assets/icons/list.svg")),
    (
        "match_prop.svg",
        include_bytes!("../../assets/icons/match_prop.svg"),
    ),
    (
        "measure.svg",
        include_bytes!("../../assets/icons/measure.svg"),
    ),
    (
        "measure_angle.svg",
        include_bytes!("../../assets/icons/measure_angle.svg"),
    ),
    (
        "measure_radius.svg",
        include_bytes!("../../assets/icons/measure_radius.svg"),
    ),
    ("paste.svg", include_bytes!("../../assets/icons/paste.svg")),
    (
        "paste_block.svg",
        include_bytes!("../../assets/icons/paste_block.svg"),
    ),
    (
        "paste_orig.svg",
        include_bytes!("../../assets/icons/paste_orig.svg"),
    ),
    (
        "paste_special.svg",
        include_bytes!("../../assets/icons/paste_special.svg"),
    ),
    (
        "qselect.svg",
        include_bytes!("../../assets/icons/qselect.svg"),
    ),
    (
        "refedit.svg",
        include_bytes!("../../assets/icons/refedit.svg"),
    ),
    (
        "selectall.svg",
        include_bytes!("../../assets/icons/selectall.svg"),
    ),
    (
        "ungroup.svg",
        include_bytes!("../../assets/icons/ungroup.svg"),
    ),
];

#[test]
fn every_ui5_b3_icon_follows_the_tone_spec() {
    let mut problems = Vec::new();
    for (name, bytes) in UI5_B3_ICONS {
        let source = std::str::from_utf8(bytes).expect("icons are UTF-8 SVG");
        for problem in ui5_spec_violations(source) {
            problems.push(format!("{name}: {problem}"));
        }
    }
    assert!(problems.is_empty(), "{problems:#?}");
}

/// The Insert tab icons redrawn by UI5-B4 (Reference, Block, Import and Content
/// panels, the underlay and point cloud toolbars, the split dropdown children,
/// and the REFEDIT and BEDIT session buttons), read at compile time. A tool that shows a different picture has
/// its own file; the Block Definition icons are the B3 files, reused.
const UI5_B4_ICONS: &[(&str, &[u8])] = &[
    (
        "attedit_multi.svg",
        include_bytes!("../../assets/icons/attedit_multi.svg"),
    ),
    (
        "attmode_normal.svg",
        include_bytes!("../../assets/icons/attmode_normal.svg"),
    ),
    (
        "attmode_off.svg",
        include_bytes!("../../assets/icons/attmode_off.svg"),
    ),
    (
        "attmode_on.svg",
        include_bytes!("../../assets/icons/attmode_on.svg"),
    ),
    (
        "bedit_discard.svg",
        include_bytes!("../../assets/icons/bedit_discard.svg"),
    ),
    (
        "bedit_save.svg",
        include_bytes!("../../assets/icons/bedit_save.svg"),
    ),
    (
        "blockpalette.svg",
        include_bytes!("../../assets/icons/blockpalette.svg"),
    ),
    (
        "content_browser.svg",
        include_bytes!("../../assets/icons/content_browser.svg"),
    ),
    (
        "design_center.svg",
        include_bytes!("../../assets/icons/design_center.svg"),
    ),
    (
        "dgn_attach.svg",
        include_bytes!("../../assets/icons/dgn_attach.svg"),
    ),
    (
        "dwf_attach.svg",
        include_bytes!("../../assets/icons/dwf_attach.svg"),
    ),
    (
        "externalreferences.svg",
        include_bytes!("../../assets/icons/externalreferences.svg"),
    ),
    (
        "frames_hide.svg",
        include_bytes!("../../assets/icons/frames_hide.svg"),
    ),
    (
        "frames_noplot.svg",
        include_bytes!("../../assets/icons/frames_noplot.svg"),
    ),
    (
        "frames_vary.svg",
        include_bytes!("../../assets/icons/frames_vary.svg"),
    ),
    (
        "import_obj.svg",
        include_bytes!("../../assets/icons/import_obj.svg"),
    ),
    (
        "landxml.svg",
        include_bytes!("../../assets/icons/landxml.svg"),
    ),
    (
        "minsert.svg",
        include_bytes!("../../assets/icons/minsert.svg"),
    ),
    (
        "pc_attach.svg",
        include_bytes!("../../assets/icons/pc_attach.svg"),
    ),
    (
        "pc_crop_circ.svg",
        include_bytes!("../../assets/icons/pc_crop_circ.svg"),
    ),
    (
        "pc_crop_invert.svg",
        include_bytes!("../../assets/icons/pc_crop_invert.svg"),
    ),
    (
        "pc_crop_poly.svg",
        include_bytes!("../../assets/icons/pc_crop_poly.svg"),
    ),
    (
        "pc_crop_rect.svg",
        include_bytes!("../../assets/icons/pc_crop_rect.svg"),
    ),
    (
        "pc_crop_remove.svg",
        include_bytes!("../../assets/icons/pc_crop_remove.svg"),
    ),
    (
        "pc_crop_show.svg",
        include_bytes!("../../assets/icons/pc_crop_show.svg"),
    ),
    (
        "pdf_attach.svg",
        include_bytes!("../../assets/icons/pdf_attach.svg"),
    ),
    (
        "pdf_import.svg",
        include_bytes!("../../assets/icons/pdf_import.svg"),
    ),
    (
        "refclose_discard.svg",
        include_bytes!("../../assets/icons/refclose_discard.svg"),
    ),
    (
        "refclose_save.svg",
        include_bytes!("../../assets/icons/refclose_save.svg"),
    ),
    (
        "snap_underlays.svg",
        include_bytes!("../../assets/icons/snap_underlays.svg"),
    ),
    (
        "underlay_frames.svg",
        include_bytes!("../../assets/icons/underlay_frames.svg"),
    ),
    (
        "underlay_layers.svg",
        include_bytes!("../../assets/icons/underlay_layers.svg"),
    ),
    (
        "underlay_mono.svg",
        include_bytes!("../../assets/icons/underlay_mono.svg"),
    ),
    (
        "underlay_show.svg",
        include_bytes!("../../assets/icons/underlay_show.svg"),
    ),
    (
        "uosnap_off.svg",
        include_bytes!("../../assets/icons/uosnap_off.svg"),
    ),
    (
        "wblock.svg",
        include_bytes!("../../assets/icons/wblock.svg"),
    ),
    (
        "xadjust.svg",
        include_bytes!("../../assets/icons/xadjust.svg"),
    ),
    (
        "xattach.svg",
        include_bytes!("../../assets/icons/xattach.svg"),
    ),
    ("xclip.svg", include_bytes!("../../assets/icons/xclip.svg")),
    (
        "xclip_remove.svg",
        include_bytes!("../../assets/icons/xclip_remove.svg"),
    ),
    (
        "xref_open.svg",
        include_bytes!("../../assets/icons/xref_open.svg"),
    ),
];

#[test]
fn every_ui5_b4_icon_follows_the_tone_spec() {
    let mut problems = Vec::new();
    for (name, bytes) in UI5_B4_ICONS {
        let source = std::str::from_utf8(bytes).expect("icons are UTF-8 SVG");
        for problem in ui5_spec_violations(source) {
            problems.push(format!("{name}: {problem}"));
        }
    }
    assert!(problems.is_empty(), "{problems:#?}");
}

/// The UI5 check rejects a created-result stroke at the existing-object width
/// and a solid guide, so a passing icon test means something.
#[test]
fn the_ui5_spec_check_rejects_a_wrong_tone_width_and_a_solid_guide() {
    let bad = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M1 1" fill="none" stroke="#6db7ed" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/><path d="M2 2" fill="none" stroke="#888888" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
    let problems = ui5_spec_violations(bad);
    assert!(
        problems
            .iter()
            .any(|p| p.contains("stroke width is not 1.75")),
        "{problems:?}"
    );
    assert!(
        problems.iter().any(|p| p.contains("dash is not")),
        "{problems:?}"
    );
}

/// The UI5 check allows a solid fill only on the created tone: a filled created
/// face passes, and a filled existing object still fails.
#[test]
fn the_ui5_spec_check_allows_a_solid_created_face_and_rejects_a_filled_object() {
    let good = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M1 1h4v4H1z" fill="#6db7ed" stroke="#6db7ed" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
    assert!(
        ui5_spec_violations(good).is_empty(),
        "{:?}",
        ui5_spec_violations(good)
    );
    let bad = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M1 1h4v4H1z" fill="#b4b6b9" stroke="#b4b6b9" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
    let problems = ui5_spec_violations(bad);
    assert!(
        problems.iter().any(|p| p.contains("is not fill none")),
        "{problems:?}"
    );
}

/// The View tab and viewport navigation icons redrawn by UI5-B5 (visual styles,
/// view presets, viewports, windows and tabs, Pan, Orbit, Zoom and the
/// ViewCube navigation bar), read at compile time from the asset folder.
const UI5_B5_ICONS: &[(&str, &[u8])] = &[
    (
        "cascade.svg",
        include_bytes!("../../assets/icons/cascade.svg"),
    ),
    (
        "data_extract.svg",
        include_bytes!("../../assets/icons/data_extract.svg"),
    ),
    (
        "file_tabs.svg",
        include_bytes!("../../assets/icons/file_tabs.svg"),
    ),
    (
        "hidden.svg",
        include_bytes!("../../assets/icons/hidden.svg"),
    ),
    (
        "layout_tabs.svg",
        include_bytes!("../../assets/icons/layout_tabs.svg"),
    ),
    ("orbit.svg", include_bytes!("../../assets/icons/orbit.svg")),
    ("ortho.svg", include_bytes!("../../assets/icons/ortho.svg")),
    ("pan.svg", include_bytes!("../../assets/icons/pan.svg")),
    ("persp.svg", include_bytes!("../../assets/icons/persp.svg")),
    (
        "sheetset.svg",
        include_bytes!("../../assets/icons/sheetset.svg"),
    ),
    ("solid.svg", include_bytes!("../../assets/icons/solid.svg")),
    (
        "tile_horiz.svg",
        include_bytes!("../../assets/icons/tile_horiz.svg"),
    ),
    (
        "tile_vert.svg",
        include_bytes!("../../assets/icons/tile_vert.svg"),
    ),
    (
        "tool_palettes.svg",
        include_bytes!("../../assets/icons/tool_palettes.svg"),
    ),
    (
        "ucs_icon.svg",
        include_bytes!("../../assets/icons/ucs_icon.svg"),
    ),
    (
        "view_front.svg",
        include_bytes!("../../assets/icons/view_front.svg"),
    ),
    (
        "view_iso.svg",
        include_bytes!("../../assets/icons/view_iso.svg"),
    ),
    (
        "view_right.svg",
        include_bytes!("../../assets/icons/view_right.svg"),
    ),
    (
        "view_top.svg",
        include_bytes!("../../assets/icons/view_top.svg"),
    ),
    (
        "viewcube.svg",
        include_bytes!("../../assets/icons/viewcube.svg"),
    ),
    (
        "vports_config.svg",
        include_bytes!("../../assets/icons/vports_config.svg"),
    ),
    (
        "vports_join.svg",
        include_bytes!("../../assets/icons/vports_join.svg"),
    ),
    (
        "vports_named.svg",
        include_bytes!("../../assets/icons/vports_named.svg"),
    ),
    (
        "vports_restore.svg",
        include_bytes!("../../assets/icons/vports_restore.svg"),
    ),
    (
        "wireframe.svg",
        include_bytes!("../../assets/icons/wireframe.svg"),
    ),
    (
        "zoom_ext.svg",
        include_bytes!("../../assets/icons/zoom_ext.svg"),
    ),
    (
        "zoom_in.svg",
        include_bytes!("../../assets/icons/zoom_in.svg"),
    ),
    (
        "zoom_out.svg",
        include_bytes!("../../assets/icons/zoom_out.svg"),
    ),
    (
        "zoom_window.svg",
        include_bytes!("../../assets/icons/zoom_window.svg"),
    ),
];

#[test]
fn every_ui5_b5_icon_follows_the_tone_spec() {
    let mut problems = Vec::new();
    for (name, bytes) in UI5_B5_ICONS {
        let source = std::str::from_utf8(bytes).expect("icons are UTF-8 SVG");
        for problem in ui5_spec_violations(source) {
            problems.push(format!("{name}: {problem}"));
        }
    }
    assert!(problems.is_empty(), "{problems:#?}");
}

/// The Parametric tab icons redrawn by UI5-B6 (the geometric, show and hide,
/// and dimensional constraint tools, Manage, and their dropdown children), read
/// at compile time from the asset folder.
const UI5_B6_ICONS: &[(&str, &[u8])] = &[
    (
        "constrain/angle.svg",
        include_bytes!("../../assets/icons/constrain/angle.svg"),
    ),
    (
        "constrain/auto.svg",
        include_bytes!("../../assets/icons/constrain/auto.svg"),
    ),
    (
        "constrain/center_point.svg",
        include_bytes!("../../assets/icons/constrain/center_point.svg"),
    ),
    (
        "constrain/coincident.svg",
        include_bytes!("../../assets/icons/constrain/coincident.svg"),
    ),
    (
        "constrain/colinear.svg",
        include_bytes!("../../assets/icons/constrain/colinear.svg"),
    ),
    (
        "constrain/concentric.svg",
        include_bytes!("../../assets/icons/constrain/concentric.svg"),
    ),
    (
        "constrain/convert.svg",
        include_bytes!("../../assets/icons/constrain/convert.svg"),
    ),
    (
        "constrain/dc_aligned.svg",
        include_bytes!("../../assets/icons/constrain/dc_aligned.svg"),
    ),
    (
        "constrain/dc_diameter.svg",
        include_bytes!("../../assets/icons/constrain/dc_diameter.svg"),
    ),
    (
        "constrain/dc_linear.svg",
        include_bytes!("../../assets/icons/constrain/dc_linear.svg"),
    ),
    (
        "constrain/dc_radius.svg",
        include_bytes!("../../assets/icons/constrain/dc_radius.svg"),
    ),
    (
        "constrain/delete.svg",
        include_bytes!("../../assets/icons/constrain/delete.svg"),
    ),
    (
        "constrain/distance.svg",
        include_bytes!("../../assets/icons/constrain/distance.svg"),
    ),
    (
        "constrain/distance_x.svg",
        include_bytes!("../../assets/icons/constrain/distance_x.svg"),
    ),
    (
        "constrain/distance_y.svg",
        include_bytes!("../../assets/icons/constrain/distance_y.svg"),
    ),
    (
        "constrain/equal.svg",
        include_bytes!("../../assets/icons/constrain/equal.svg"),
    ),
    (
        "constrain/equal_distance.svg",
        include_bytes!("../../assets/icons/constrain/equal_distance.svg"),
    ),
    (
        "constrain/fixed.svg",
        include_bytes!("../../assets/icons/constrain/fixed.svg"),
    ),
    (
        "constrain/hide.svg",
        include_bytes!("../../assets/icons/constrain/hide.svg"),
    ),
    (
        "constrain/hide_all.svg",
        include_bytes!("../../assets/icons/constrain/hide_all.svg"),
    ),
    (
        "constrain/horizontal.svg",
        include_bytes!("../../assets/icons/constrain/horizontal.svg"),
    ),
    (
        "constrain/midpoint.svg",
        include_bytes!("../../assets/icons/constrain/midpoint.svg"),
    ),
    (
        "constrain/normal.svg",
        include_bytes!("../../assets/icons/constrain/normal.svg"),
    ),
    (
        "constrain/parallel.svg",
        include_bytes!("../../assets/icons/constrain/parallel.svg"),
    ),
    (
        "constrain/parameters.svg",
        include_bytes!("../../assets/icons/constrain/parameters.svg"),
    ),
    (
        "constrain/perpendicular.svg",
        include_bytes!("../../assets/icons/constrain/perpendicular.svg"),
    ),
    (
        "constrain/point_on_curve.svg",
        include_bytes!("../../assets/icons/constrain/point_on_curve.svg"),
    ),
    (
        "constrain/reset.svg",
        include_bytes!("../../assets/icons/constrain/reset.svg"),
    ),
    (
        "constrain/show.svg",
        include_bytes!("../../assets/icons/constrain/show.svg"),
    ),
    (
        "constrain/show_all.svg",
        include_bytes!("../../assets/icons/constrain/show_all.svg"),
    ),
    (
        "constrain/smooth.svg",
        include_bytes!("../../assets/icons/constrain/smooth.svg"),
    ),
    (
        "constrain/symmetric.svg",
        include_bytes!("../../assets/icons/constrain/symmetric.svg"),
    ),
    (
        "constrain/tangent.svg",
        include_bytes!("../../assets/icons/constrain/tangent.svg"),
    ),
    (
        "constrain/vertical.svg",
        include_bytes!("../../assets/icons/constrain/vertical.svg"),
    ),
];

#[test]
fn every_ui5_b6_icon_follows_the_tone_spec() {
    let mut problems = Vec::new();
    for (name, bytes) in UI5_B6_ICONS {
        let source = std::str::from_utf8(bytes).expect("icons are UTF-8 SVG");
        for problem in ui5_spec_violations(source) {
            problems.push(format!("{name}: {problem}"));
        }
    }
    assert!(problems.is_empty(), "{problems:#?}");
}

/// The Hatch Creation and Hatch Editor tab icons redrawn by UI5-B7 (the Boundaries,
/// Pattern, Properties, Origin, Options and Close panels and their dropdown
/// children), and the colour palette the hatch colour and the Layers colour share,
/// read at compile time from the asset folder.
const UI5_B7_ICONS: &[(&str, &[u8])] = &[
    (
        "color_palette.svg",
        include_bytes!("../../assets/icons/color_palette.svg"),
    ),
    (
        "hatch/annotative.svg",
        include_bytes!("../../assets/icons/hatch/annotative.svg"),
    ),
    (
        "hatch/associative.svg",
        include_bytes!("../../assets/icons/hatch/associative.svg"),
    ),
    (
        "hatch/associative_off.svg",
        include_bytes!("../../assets/icons/hatch/associative_off.svg"),
    ),
    (
        "hatch/close.svg",
        include_bytes!("../../assets/icons/hatch/close.svg"),
    ),
    (
        "hatch/draw_order.svg",
        include_bytes!("../../assets/icons/hatch/draw_order.svg"),
    ),
    (
        "hatch/gallery_expand.svg",
        include_bytes!("../../assets/icons/hatch/gallery_expand.svg"),
    ),
    (
        "hatch/hatch_cross.svg",
        include_bytes!("../../assets/icons/hatch/hatch_cross.svg"),
    ),
    (
        "hatch/hatch_gradient.svg",
        include_bytes!("../../assets/icons/hatch/hatch_gradient.svg"),
    ),
    (
        "hatch/hatch_lines.svg",
        include_bytes!("../../assets/icons/hatch/hatch_lines.svg"),
    ),
    (
        "hatch/hatch_solid.svg",
        include_bytes!("../../assets/icons/hatch/hatch_solid.svg"),
    ),
    (
        "hatch/island_ignore.svg",
        include_bytes!("../../assets/icons/hatch/island_ignore.svg"),
    ),
    (
        "hatch/island_none.svg",
        include_bytes!("../../assets/icons/hatch/island_none.svg"),
    ),
    (
        "hatch/island_normal.svg",
        include_bytes!("../../assets/icons/hatch/island_normal.svg"),
    ),
    (
        "hatch/island_outer.svg",
        include_bytes!("../../assets/icons/hatch/island_outer.svg"),
    ),
    (
        "hatch/match_properties.svg",
        include_bytes!("../../assets/icons/hatch/match_properties.svg"),
    ),
    (
        "hatch/origin_bottom_left.svg",
        include_bytes!("../../assets/icons/hatch/origin_bottom_left.svg"),
    ),
    (
        "hatch/origin_bottom_right.svg",
        include_bytes!("../../assets/icons/hatch/origin_bottom_right.svg"),
    ),
    (
        "hatch/origin_center.svg",
        include_bytes!("../../assets/icons/hatch/origin_center.svg"),
    ),
    (
        "hatch/origin_current.svg",
        include_bytes!("../../assets/icons/hatch/origin_current.svg"),
    ),
    (
        "hatch/origin_set.svg",
        include_bytes!("../../assets/icons/hatch/origin_set.svg"),
    ),
    (
        "hatch/origin_top_left.svg",
        include_bytes!("../../assets/icons/hatch/origin_top_left.svg"),
    ),
    (
        "hatch/origin_top_right.svg",
        include_bytes!("../../assets/icons/hatch/origin_top_right.svg"),
    ),
    (
        "hatch/pick_points.svg",
        include_bytes!("../../assets/icons/hatch/pick_points.svg"),
    ),
    (
        "hatch/recreate.svg",
        include_bytes!("../../assets/icons/hatch/recreate.svg"),
    ),
    (
        "hatch/remove_loop.svg",
        include_bytes!("../../assets/icons/hatch/remove_loop.svg"),
    ),
    (
        "hatch/select_objects.svg",
        include_bytes!("../../assets/icons/hatch/select_objects.svg"),
    ),
    (
        "hatch/separate.svg",
        include_bytes!("../../assets/icons/hatch/separate.svg"),
    ),
    (
        "hatch/store_default.svg",
        include_bytes!("../../assets/icons/hatch/store_default.svg"),
    ),
];

#[test]
fn every_ui5_b7_icon_follows_the_tone_spec() {
    let mut problems = Vec::new();
    for (name, bytes) in UI5_B7_ICONS {
        let source = std::str::from_utf8(bytes).expect("icons are UTF-8 SVG");
        for problem in ui5_spec_violations(source) {
            problems.push(format!("{name}: {problem}"));
        }
    }
    assert!(problems.is_empty(), "{problems:#?}");
}

/// The Model tab icons redrawn by UI5-B8 (the solid primitives and their
/// dropdown children, the extrude-family and presspull tools, the boolean and
/// the solid-edit tools), read at compile time from the asset folder.
const UI5_B8_ICONS: &[(&str, &[u8])] = &[
    (
        "model/box.svg",
        include_bytes!("../../assets/icons/model/box.svg"),
    ),
    (
        "model/cylinder.svg",
        include_bytes!("../../assets/icons/model/cylinder.svg"),
    ),
    (
        "model/cone.svg",
        include_bytes!("../../assets/icons/model/cone.svg"),
    ),
    (
        "model/sphere.svg",
        include_bytes!("../../assets/icons/model/sphere.svg"),
    ),
    (
        "model/pyramid.svg",
        include_bytes!("../../assets/icons/model/pyramid.svg"),
    ),
    (
        "model/wedge.svg",
        include_bytes!("../../assets/icons/model/wedge.svg"),
    ),
    (
        "model/torus.svg",
        include_bytes!("../../assets/icons/model/torus.svg"),
    ),
    (
        "model/polysolid.svg",
        include_bytes!("../../assets/icons/model/polysolid.svg"),
    ),
    (
        "model/extrude.svg",
        include_bytes!("../../assets/icons/model/extrude.svg"),
    ),
    (
        "model/revolve.svg",
        include_bytes!("../../assets/icons/model/revolve.svg"),
    ),
    (
        "model/loft.svg",
        include_bytes!("../../assets/icons/model/loft.svg"),
    ),
    (
        "model/sweep.svg",
        include_bytes!("../../assets/icons/model/sweep.svg"),
    ),
    (
        "model/presspull.svg",
        include_bytes!("../../assets/icons/model/presspull.svg"),
    ),
    (
        "model/union.svg",
        include_bytes!("../../assets/icons/model/union.svg"),
    ),
    (
        "model/subtract.svg",
        include_bytes!("../../assets/icons/model/subtract.svg"),
    ),
    (
        "model/intersect.svg",
        include_bytes!("../../assets/icons/model/intersect.svg"),
    ),
    (
        "model/fillet.svg",
        include_bytes!("../../assets/icons/model/fillet.svg"),
    ),
    (
        "model/chamfer.svg",
        include_bytes!("../../assets/icons/model/chamfer.svg"),
    ),
    (
        "model/shell.svg",
        include_bytes!("../../assets/icons/model/shell.svg"),
    ),
];

#[test]
fn every_ui5_b8_icon_follows_the_tone_spec() {
    let mut problems = Vec::new();
    for (name, bytes) in UI5_B8_ICONS {
        let source = std::str::from_utf8(bytes).expect("icons are UTF-8 SVG");
        for problem in ui5_spec_violations(source) {
            problems.push(format!("{name}: {problem}"));
        }
    }
    assert!(problems.is_empty(), "{problems:#?}");
}

/// The Manage, Output and Add-ins tab icons redrawn by UI5-B9 (the Customization,
/// Cleanup and Application panels with their dropdown children, the Plot panel,
/// the Plugin Manager and Print All's own sheet-stack picture), read at compile
/// time from the asset folder.
const UI5_B9_ICONS: &[(&str, &[u8])] = &[
    ("about.svg", include_bytes!("../../assets/icons/about.svg")),
    ("audit.svg", include_bytes!("../../assets/icons/audit.svg")),
    (
        "cui_export.svg",
        include_bytes!("../../assets/icons/cui_export.svg"),
    ),
    (
        "cui_import.svg",
        include_bytes!("../../assets/icons/cui_import.svg"),
    ),
    (
        "edit_aliases.svg",
        include_bytes!("../../assets/icons/edit_aliases.svg"),
    ),
    (
        "export.svg",
        include_bytes!("../../assets/icons/export.svg"),
    ),
    (
        "find_nonpurgeable.svg",
        include_bytes!("../../assets/icons/find_nonpurgeable.svg"),
    ),
    (
        "options_tool.svg",
        include_bytes!("../../assets/icons/options_tool.svg"),
    ),
    (
        "pagesetup.svg",
        include_bytes!("../../assets/icons/pagesetup.svg"),
    ),
    ("plot.svg", include_bytes!("../../assets/icons/plot.svg")),
    (
        "plotstyle.svg",
        include_bytes!("../../assets/icons/plotstyle.svg"),
    ),
    (
        "pluginmanager.svg",
        include_bytes!("../../assets/icons/pluginmanager.svg"),
    ),
    (
        "preview.svg",
        include_bytes!("../../assets/icons/preview.svg"),
    ),
    (
        "printall.svg",
        include_bytes!("../../assets/icons/printall.svg"),
    ),
    (
        "publish.svg",
        include_bytes!("../../assets/icons/publish.svg"),
    ),
    ("purge.svg", include_bytes!("../../assets/icons/purge.svg")),
    (
        "user_interface.svg",
        include_bytes!("../../assets/icons/user_interface.svg"),
    ),
];

#[test]
fn every_ui5_b9_icon_follows_the_tone_spec() {
    let mut problems = Vec::new();
    for (name, bytes) in UI5_B9_ICONS {
        let source = std::str::from_utf8(bytes).expect("icons are UTF-8 SVG");
        for problem in ui5_spec_violations(source) {
            problems.push(format!("{name}: {problem}"));
        }
    }
    assert!(problems.is_empty(), "{problems:#?}");
}

/// The Structure tab icons added by S1-E2: command, file, and the file read at
/// compile time. They are original drawings on the UI5 tone spec.
const S1_STRUCTURE_ICONS: &[(&str, &str, &[u8])] = &[
    (
        "COLGROUP",
        "structure/column_group.svg",
        include_bytes!("../../assets/icons/structure/column_group.svg"),
    ),
    (
        "COLUMN",
        "structure/column.svg",
        include_bytes!("../../assets/icons/structure/column.svg"),
    ),
    (
        "WALL",
        "structure/wall.svg",
        include_bytes!("../../assets/icons/structure/wall.svg"),
    ),
    (
        "BEAM",
        "structure/beam.svg",
        include_bytes!("../../assets/icons/structure/beam.svg"),
    ),
    (
        "SLAB",
        "structure/slab.svg",
        include_bytes!("../../assets/icons/structure/slab.svg"),
    ),
    (
        "OPENING",
        "structure/opening.svg",
        include_bytes!("../../assets/icons/structure/opening.svg"),
    ),
    (
        "STRUCTCHECK",
        "structure/check.svg",
        include_bytes!("../../assets/icons/structure/check.svg"),
    ),
    (
        "ETABSOUT",
        "structure/etabs_dxf.svg",
        include_bytes!("../../assets/icons/structure/etabs_dxf.svg"),
    ),
    (
        "STRSCHEDULE",
        "structure/schedule.svg",
        include_bytes!("../../assets/icons/structure/schedule.svg"),
    ),
    (
        "STRSELECT",
        "structure/select_all.svg",
        include_bytes!("../../assets/icons/structure/select_all.svg"),
    ),
    (
        "STRPALETTE",
        "structure/properties.svg",
        include_bytes!("../../assets/icons/structure/properties.svg"),
    ),
    (
        "STRLABELS",
        "structure/labels.svg",
        include_bytes!("../../assets/icons/structure/labels.svg"),
    ),
    (
        "STRNUMBER",
        "structure/renumber.svg",
        include_bytes!("../../assets/icons/structure/renumber.svg"),
    ),
    (
        "STRLEVEL",
        "structure/slab_level.svg",
        include_bytes!("../../assets/icons/structure/slab_level.svg"),
    ),
];

/// The icons of the buttons only the AutoCAD plugin has (`plugin_extras` in `ocs_structural_acad`): command,
/// file, and the file read at compile time. The standalone ribbon has no such button, so they are not in
/// `S1_STRUCTURE_ICONS`; they sit in the same folder and follow the same tone spec.
const PLUGIN_STRUCTURE_ICONS: &[(&str, &str, &[u8])] = &[
    (
        "STRFOOTING",
        "structure/footing.svg",
        include_bytes!("../../assets/icons/structure/footing.svg"),
    ),
    (
        "STRFOOTCOMBINE",
        "structure/footing_combine.svg",
        include_bytes!("../../assets/icons/structure/footing_combine.svg"),
    ),
    (
        "STRFOOTSTRIP",
        "structure/footing_strip.svg",
        include_bytes!("../../assets/icons/structure/footing_strip.svg"),
    ),
    (
        "STRSTRAPBEAM",
        "structure/strap_beam.svg",
        include_bytes!("../../assets/icons/structure/strap_beam.svg"),
    ),
    (
        "STRSELKIND",
        "structure/select_kind.svg",
        include_bytes!("../../assets/icons/structure/select_kind.svg"),
    ),
    (
        "STRSELSAME",
        "structure/select_same.svg",
        include_bytes!("../../assets/icons/structure/select_same.svg"),
    ),
    (
        "STRHIDE",
        "structure/hide_kind.svg",
        include_bytes!("../../assets/icons/structure/hide_kind.svg"),
    ),
    (
        "STRISOLATE",
        "structure/isolate_kind.svg",
        include_bytes!("../../assets/icons/structure/isolate_kind.svg"),
    ),
    (
        "STRSHOWALL",
        "structure/show_all.svg",
        include_bytes!("../../assets/icons/structure/show_all.svg"),
    ),
    (
        "STRZOOM",
        "structure/next_warning.svg",
        include_bytes!("../../assets/icons/structure/next_warning.svg"),
    ),
    (
        "STRMATCH",
        "structure/match.svg",
        include_bytes!("../../assets/icons/structure/match.svg"),
    ),
    (
        "STRAXISDIM",
        "structure/axis_dim.svg",
        include_bytes!("../../assets/icons/structure/axis_dim.svg"),
    ),
    (
        "STRFLOOR",
        "structure/floors.svg",
        include_bytes!("../../assets/icons/structure/floors.svg"),
    ),
    (
        "STRCONNECT",
        "structure/connections.svg",
        include_bytes!("../../assets/icons/structure/connections.svg"),
    ),
    (
        "STRCOLREBAR",
        "structure/column_rebar.svg",
        include_bytes!("../../assets/icons/structure/column_rebar.svg"),
    ),
    (
        "STRBEAMREBAR",
        "structure/beam_rebar.svg",
        include_bytes!("../../assets/icons/structure/beam_rebar.svg"),
    ),
    (
        "STRTYPES",
        "structure/type_creator.svg",
        include_bytes!("../../assets/icons/structure/type_creator.svg"),
    ),
    (
        "STRPLANSTEPS",
        "structure/plan_steps.svg",
        include_bytes!("../../assets/icons/structure/plan_steps.svg"),
    ),
    (
        "STRPLANLAYERS",
        "structure/plan_layers.svg",
        include_bytes!("../../assets/icons/structure/plan_layers.svg"),
    ),
    (
        "STRGRIDREAD",
        "structure/grid_read.svg",
        include_bytes!("../../assets/icons/structure/grid_read.svg"),
    ),
    (
        "STRPLANREAD",
        "structure/plan_read.svg",
        include_bytes!("../../assets/icons/structure/plan_read.svg"),
    ),
    (
        "STRSCHEDREAD",
        "structure/schedule_read.svg",
        include_bytes!("../../assets/icons/structure/schedule_read.svg"),
    ),
    (
        "STRSCHEDMANUAL",
        "structure/schedule_manual.svg",
        include_bytes!("../../assets/icons/structure/schedule_manual.svg"),
    ),
    (
        "STRXCLAYERS",
        "structure/xc_layers.svg",
        include_bytes!("../../assets/icons/structure/xc_layers.svg"),
    ),
    (
        "STREXPORTXBX",
        "structure/xbx_export.svg",
        include_bytes!("../../assets/icons/structure/xbx_export.svg"),
    ),
    (
        "STRCOLSCHEDULE",
        "structure/col_schedule.svg",
        include_bytes!("../../assets/icons/structure/col_schedule.svg"),
    ),
    (
        "STRFOOTDETAIL",
        "structure/foot_detail.svg",
        include_bytes!("../../assets/icons/structure/foot_detail.svg"),
    ),
    (
        "STRCOLDETAIL",
        "structure/col_detail.svg",
        include_bytes!("../../assets/icons/structure/col_detail.svg"),
    ),
    (
        "STRBEAMDETAIL",
        "structure/beam_detail.svg",
        include_bytes!("../../assets/icons/structure/beam_detail.svg"),
    ),
    (
        "STRWALLTYPES",
        "structure/wall_types.svg",
        include_bytes!("../../assets/icons/structure/wall_types.svg"),
    ),
    (
        "STRWALLOPENING",
        "structure/wall_opening.svg",
        include_bytes!("../../assets/icons/structure/wall_opening.svg"),
    ),
    (
        "STRWALLDETAIL",
        "structure/wall_detail.svg",
        include_bytes!("../../assets/icons/structure/wall_detail.svg"),
    ),
    (
        "STRLOADS",
        "structure/loads.svg",
        include_bytes!("../../assets/icons/structure/loads.svg"),
    ),
    (
        "STRETABS",
        "structure/etabs_model.svg",
        include_bytes!("../../assets/icons/structure/etabs_model.svg"),
    ),
    (
        "STRFLATSLAB",
        "structure/flat_slab.svg",
        include_bytes!("../../assets/icons/structure/flat_slab.svg"),
    ),
];

#[test]
fn every_s1_structure_icon_follows_the_tone_spec() {
    let mut problems = Vec::new();
    for (_, name, bytes) in S1_STRUCTURE_ICONS.iter().chain(PLUGIN_STRUCTURE_ICONS) {
        let source = std::str::from_utf8(bytes).expect("icons are UTF-8 SVG");
        for problem in ui5_spec_violations(source) {
            problems.push(format!("{name}: {problem}"));
        }
    }
    assert!(problems.is_empty(), "{problems:#?}");
}

/// The icon the core ribbon shows for `command`, as its file bytes.
fn ribbon_icon_bytes(command: &str) -> &'static [u8] {
    let (_, icon) = crate::modules::registry::ribbon_commands()
        .get(command)
        .unwrap_or_else(|| panic!("the core ribbon has no {command} button"));
    match icon {
        crate::modules::IconKind::Svg(bytes) => bytes,
        crate::modules::IconKind::Glyph(_) => panic!("{command} shows a glyph, not an SVG"),
    }
}

/// Every Structure button shows the icon file registered for it, and the folder
/// holds no SVG icon that no button shows (other files, such as a `Thumbs.db` the
/// OS adds, are not icons and are not counted).
#[test]
fn the_structure_buttons_show_their_registered_icons_and_the_folder_holds_no_other() {
    for (command, name, bytes) in S1_STRUCTURE_ICONS {
        assert_eq!(
            ribbon_icon_bytes(command),
            *bytes,
            "{command} does not show {name}"
        );
    }
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/icons/structure");
    let mut on_disk: Vec<String> = std::fs::read_dir(&folder)
        .expect("the structure icon folder exists")
        .map(|entry| {
            entry
                .expect("readable entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .filter(|name| name.to_ascii_lowercase().ends_with(".svg"))
        .collect();
    on_disk.sort();
    let mut registered: Vec<String> = S1_STRUCTURE_ICONS
        .iter()
        .chain(PLUGIN_STRUCTURE_ICONS)
        .map(|(_, name, _)| name.trim_start_matches("structure/").to_string())
        .collect();
    registered.sort();
    assert_eq!(on_disk, registered);
}

/// The `d` of every drawn element of an icon, in drawing order.
fn path_data(source: &str) -> Vec<String> {
    source
        .split('<')
        .skip(1)
        .filter_map(|element| attr(element, "d"))
        .map(str::to_string)
        .collect()
}

/// For every pair that includes a Structure icon, the two icons (the eight
/// Structure ones and the Line, Rectangle and Hatch ones) have no `d` path string in
/// common, compared as whole strings. A copy or a recolour shares all of its
/// strings; a shape drawn from different path data does not count as shared.
#[test]
fn the_structure_icons_are_distinct_from_each_other_and_from_line_rectangle_and_hatch() {
    let structural = |name: &str| {
        S1_STRUCTURE_ICONS
            .iter()
            .chain(PLUGIN_STRUCTURE_ICONS)
            .any(|(c, _, _)| *c == name)
    };
    let mut icons: Vec<(String, Vec<String>)> = S1_STRUCTURE_ICONS
        .iter()
        .chain(PLUGIN_STRUCTURE_ICONS)
        .map(|(command, _, bytes)| {
            let source = std::str::from_utf8(bytes).expect("icons are UTF-8 SVG");
            (command.to_string(), path_data(source))
        })
        .collect();
    for reference in ["LINE", "RECT", "HATCH"] {
        let source = std::str::from_utf8(ribbon_icon_bytes(reference)).expect("UTF-8 SVG");
        icons.push((reference.to_string(), path_data(source)));
    }
    for (name, shapes) in &icons {
        assert!(!shapes.is_empty(), "{name} draws nothing");
    }
    for (index, (first, first_shapes)) in icons.iter().enumerate() {
        for (second, second_shapes) in &icons[index + 1..] {
            // Only pairs that include a Structure icon are checked.
            if !structural(first) && !structural(second) {
                continue;
            }
            let shared: Vec<&String> = first_shapes
                .iter()
                .filter(|shape| second_shapes.contains(shape))
                .collect();
            assert!(
                shared.is_empty(),
                "{first} and {second} share drawn shapes {shared:?}"
            );
        }
    }
}
