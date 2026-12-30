//! Comprehensive roundtrip integrity tests for DXF and DWG formats.
//!
//! These tests verify that reading and writing CAD files preserves all data
//! losslessly — both in terms of integrity (field values) and quantity
//! (entity/table/object counts).
//!
//! Strategy:
//!   1. Build a document with known entities/tables
//!   2. Write → Read → compare (single roundtrip)
//!   3. Write → Read → Write → Read → compare (double roundtrip for stability)

use std::io::Cursor;

use opencadcodec::entities::dimension::DimensionLinear;
use opencadcodec::entities::hatch::{
    BoundaryEdge, BoundaryPath, BoundaryPathFlags, CircularArcEdge, EllipticArcEdge, LineEdge,
    PolylineEdge, SplineEdge,
};
use opencadcodec::entities::mesh::Mesh;
use opencadcodec::entities::mline::{MLine, MLineFlags};
use opencadcodec::entities::multileader::MultiLeader;
use opencadcodec::entities::polyface_mesh::PolyfaceMesh;
use opencadcodec::entities::*;
use opencadcodec::tables::{BlockRecord, LineType, LineTypeComplexContent, LineTypeElement};
use opencadcodec::types::{Color, DxfVersion, Handle, Vector2, Vector3};
use opencadcodec::{CadDocument, DwgReader, DwgWriter, DxfReader, DxfWriter};

// ═══════════════════════════════════════════════════════════════════════════
//  HELPER: build a document with a rich set of entities for testing
// ═══════════════════════════════════════════════════════════════════════════

/// Builds a document populated with many different entity types.
/// Returns (doc, expected_entity_count).
fn build_rich_document(version: DxfVersion) -> (CadDocument, usize) {
    let mut doc = CadDocument::with_version(version);
    let mut count = 0usize;

    // ── Simple geometry ────────────────────────────────────────────
    doc.add_entity(EntityType::Point(Point::from_coords(50.0, 50.0, 0.0)))
        .unwrap();
    count += 1;

    doc.add_entity(EntityType::Line(Line::from_coords(
        0.0, 0.0, 0.0, 100.0, 100.0, 0.0,
    )))
    .unwrap();
    count += 1;

    doc.add_entity(EntityType::Circle(Circle::from_coords(
        50.0, 50.0, 0.0, 25.0,
    )))
    .unwrap();
    count += 1;

    doc.add_entity(EntityType::Arc(Arc::from_coords(
        50.0,
        50.0,
        0.0,
        25.0,
        0.0,
        std::f64::consts::PI,
    )))
    .unwrap();
    count += 1;

    doc.add_entity(EntityType::Ellipse(Ellipse::from_center_axes(
        Vector3::new(50.0, 50.0, 0.0),
        Vector3::new(40.0, 0.0, 0.0),
        0.5,
    )))
    .unwrap();
    count += 1;

    doc.add_entity(EntityType::Ray(Ray::new(
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(1.0, 1.0, 0.0),
    )))
    .unwrap();
    count += 1;

    doc.add_entity(EntityType::XLine(XLine::new(
        Vector3::new(50.0, 50.0, 0.0),
        Vector3::new(1.0, 0.0, 0.0),
    )))
    .unwrap();
    count += 1;

    // ── Solids / faces ─────────────────────────────────────────────
    doc.add_entity(EntityType::Solid(Solid::new(
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(10.0, 0.0, 0.0),
        Vector3::new(10.0, 10.0, 0.0),
        Vector3::new(0.0, 10.0, 0.0),
    )))
    .unwrap();
    count += 1;

    doc.add_entity(EntityType::Face3D(Face3D::new(
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(10.0, 0.0, 0.0),
        Vector3::new(10.0, 10.0, 5.0),
        Vector3::new(0.0, 10.0, 5.0),
    )))
    .unwrap();
    count += 1;

    // ── Text ───────────────────────────────────────────────────────
    doc.add_entity(EntityType::Text(Text::with_value(
        "Hello World",
        Vector3::new(0.0, 0.0, 0.0),
    )))
    .unwrap();
    count += 1;

    doc.add_entity(EntityType::MText(MText::with_value(
        "Multi\\Pline\\PText",
        Vector3::new(0.0, 0.0, 0.0),
    )))
    .unwrap();
    count += 1;

    // ── Polylines ──────────────────────────────────────────────────
    doc.add_entity(EntityType::LwPolyline(LwPolyline::from_points(vec![
        Vector2::new(0.0, 0.0),
        Vector2::new(10.0, 0.0),
        Vector2::new(10.0, 10.0),
        Vector2::new(0.0, 10.0),
    ])))
    .unwrap();
    count += 1;

    {
        let mut pl = Polyline2D::new();
        pl.add_vertex(Vertex2D::new(Vector3::new(0.0, 0.0, 0.0)));
        pl.add_vertex(Vertex2D::new(Vector3::new(20.0, 0.0, 0.0)));
        pl.add_vertex(Vertex2D::new(Vector3::new(20.0, 20.0, 0.0)));
        doc.add_entity(EntityType::Polyline2D(pl)).unwrap();
        count += 1;
    }

    doc.add_entity(EntityType::Polyline3D(Polyline3D::from_points(vec![
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(10.0, 0.0, 5.0),
        Vector3::new(20.0, 10.0, 10.0),
    ])))
    .unwrap();
    count += 1;

    doc.add_entity(EntityType::Spline(Spline::from_control_points(
        3,
        vec![
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(5.0, 10.0, 0.0),
            Vector3::new(10.0, 0.0, 0.0),
            Vector3::new(15.0, 10.0, 0.0),
        ],
    )))
    .unwrap();
    count += 1;

    // ── Annotations ────────────────────────────────────────────────
    doc.add_entity(EntityType::Leader(Leader::two_point(
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(10.0, 10.0, 0.0),
    )))
    .unwrap();
    count += 1;

    doc.add_entity(EntityType::Dimension(Dimension::Linear(
        DimensionLinear::new(Vector3::new(0.0, 0.0, 0.0), Vector3::new(100.0, 0.0, 0.0)),
    )))
    .unwrap();
    count += 1;

    doc.add_entity(EntityType::Tolerance(Tolerance::with_text(
        Vector3::new(10.0, 10.0, 0.0),
        "{\\Fgdt;p}%%v0.5",
    )))
    .unwrap();
    count += 1;

    doc.add_entity(EntityType::Shape(Shape::with_name(
        Vector3::new(50.0, 50.0, 0.0),
        "BOX",
        5.0,
    )))
    .unwrap();
    count += 1;

    // ── Viewport ───────────────────────────────────────────────────
    doc.add_entity(EntityType::Viewport(Viewport::new()))
        .unwrap();
    count += 1;

    // ── Insert ─────────────────────────────────────────────────────
    doc.add_entity(EntityType::Insert(Insert::new(
        "*Model_Space",
        Vector3::new(0.0, 0.0, 0.0),
    )))
    .unwrap();
    count += 1;

    // ── Hatch ──────────────────────────────────────────────────────
    {
        let mut hatch = Hatch::solid();
        let mut path = BoundaryPath::new();
        path.add_edge(BoundaryEdge::Polyline(PolylineEdge::new(
            vec![
                Vector2::new(0.0, 0.0),
                Vector2::new(100.0, 0.0),
                Vector2::new(100.0, 100.0),
                Vector2::new(0.0, 100.0),
            ],
            true,
        )));
        hatch.add_path(path);
        doc.add_entity(EntityType::Hatch(hatch)).unwrap();
        count += 1;
    }

    // ── MLine ──────────────────────────────────────────────────────
    doc.add_entity(EntityType::MLine(MLine::from_points(&[
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(50.0, 0.0, 0.0),
        Vector3::new(50.0, 50.0, 0.0),
    ])))
    .unwrap();
    count += 1;

    // ── PolyfaceMesh ───────────────────────────────────────────────
    {
        let mut pf = PolyfaceMesh::new();
        let v1 = pf.add_vertex_xyz(0.0, 0.0, 0.0);
        let v2 = pf.add_vertex_xyz(10.0, 0.0, 0.0);
        let v3 = pf.add_vertex_xyz(5.0, 10.0, 0.0);
        let v4 = pf.add_vertex_xyz(10.0, 10.0, 5.0);
        pf.add_triangle(v1, v2, v3);
        pf.add_triangle(v2, v4, v3);
        doc.add_entity(EntityType::PolyfaceMesh(pf)).unwrap();
        count += 1;
    }

    // ── MultiLeader ────────────────────────────────────────────────
    doc.add_entity(EntityType::MultiLeader(Box::new(MultiLeader::with_text(
        "Label",
        Vector3::new(20.0, 20.0, 0.0),
        vec![Vector3::new(0.0, 0.0, 0.0), Vector3::new(10.0, 10.0, 0.0)],
    ))))
    .unwrap();
    count += 1;

    // ── Mesh ───────────────────────────────────────────────────────
    doc.add_entity(EntityType::Mesh(Mesh::from_triangles(
        vec![
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(10.0, 0.0, 0.0),
            Vector3::new(5.0, 10.0, 5.0),
        ],
        &[(0, 1, 2)],
    )))
    .unwrap();
    count += 1;

    (doc, count)
}

/// Builds a minimal document with a single entity for focused testing.
fn build_minimal_document(version: DxfVersion, entity: EntityType) -> CadDocument {
    let mut doc = CadDocument::with_version(version);
    doc.add_entity(entity).unwrap();
    doc
}

// ═══════════════════════════════════════════════════════════════════════════
//  HELPER: deep comparison with detailed diagnostics
// ═══════════════════════════════════════════════════════════════════════════

/// A structured diff report between two documents.
struct DiffReport {
    differences: Vec<String>,
}

impl DiffReport {
    fn new() -> Self {
        Self {
            differences: Vec::new(),
        }
    }

    fn add(&mut self, msg: String) {
        self.differences.push(msg);
    }

    fn is_empty(&self) -> bool {
        self.differences.is_empty()
    }

    fn summary(&self) -> String {
        if self.is_empty() {
            "No differences found — PERFECT roundtrip".to_string()
        } else {
            format!(
                "{} difference(s) found:\n{}",
                self.differences.len(),
                self.differences
                    .iter()
                    .enumerate()
                    .map(|(i, d)| format!("  {}. {}", i + 1, d))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        }
    }
}

/// Generate a human-readable diff between two Debug-format strings.
/// Shows only the lines that differ, with context.
fn generate_field_diff(orig: &str, rt: &str) -> String {
    let orig_lines: Vec<&str> = orig.lines().collect();
    let rt_lines: Vec<&str> = rt.lines().collect();
    let max_lines = orig_lines.len().max(rt_lines.len());
    let mut diffs = Vec::new();

    for i in 0..max_lines {
        let orig_line = orig_lines.get(i).unwrap_or(&"<missing>");
        let rt_line = rt_lines.get(i).unwrap_or(&"<missing>");
        if orig_line != rt_line {
            diffs.push(format!(
                "      line {}: orig: {}\n              rt:   {}",
                i + 1,
                orig_line.trim(),
                rt_line.trim()
            ));
        }
    }

    if diffs.is_empty() {
        "      (Debug repr differs but line-by-line comparison found no diff — whitespace?)"
            .to_string()
    } else if diffs.len() > 20 {
        let first10: Vec<_> = diffs[..10].to_vec();
        format!(
            "{}\n      ... and {} more differences",
            first10.join("\n"),
            diffs.len() - 10
        )
    } else {
        diffs.join("\n")
    }
}

/// Compare two documents in detail, reporting differences.
fn compare_documents(original: &CadDocument, roundtripped: &CadDocument) -> DiffReport {
    let mut report = DiffReport::new();

    // ── Version ───────────────────────────────────────────────────
    if original.version != roundtripped.version {
        report.add(format!(
            "Version mismatch: {:?} vs {:?}",
            original.version, roundtripped.version
        ));
    }

    // ── Entity counts ─────────────────────────────────────────────
    let orig_count = original.entity_count();
    let rt_count = roundtripped.entity_count();
    if orig_count != rt_count {
        report.add(format!(
            "Entity count mismatch: {} vs {}",
            orig_count, rt_count
        ));
    }

    // ── Entity type distribution ──────────────────────────────────
    let orig_types = entity_type_counts(original);
    let rt_types = entity_type_counts(roundtripped);
    if orig_types != rt_types {
        report.add(format!(
            "Entity type distribution mismatch:\n    original:    {:?}\n    roundtripped: {:?}",
            orig_types, rt_types
        ));
    }

    // ── Tables ────────────────────────────────────────────────────
    compare_table_count(
        &mut report,
        "Layer",
        original.layers.len(),
        roundtripped.layers.len(),
    );
    compare_table_count(
        &mut report,
        "LineType",
        original.line_types.len(),
        roundtripped.line_types.len(),
    );
    compare_table_count(
        &mut report,
        "TextStyle",
        original.text_styles.len(),
        roundtripped.text_styles.len(),
    );
    compare_table_count(
        &mut report,
        "BlockRecord",
        original.block_records.len(),
        roundtripped.block_records.len(),
    );
    compare_table_count(
        &mut report,
        "DimStyle",
        original.dim_styles.len(),
        roundtripped.dim_styles.len(),
    );
    compare_table_count(
        &mut report,
        "AppId",
        original.app_ids.len(),
        roundtripped.app_ids.len(),
    );
    compare_table_count(
        &mut report,
        "View",
        original.views.len(),
        roundtripped.views.len(),
    );
    compare_table_count(
        &mut report,
        "VPort",
        original.vports.len(),
        roundtripped.vports.len(),
    );
    compare_table_count(
        &mut report,
        "Ucs",
        original.ucss.len(),
        roundtripped.ucss.len(),
    );

    // ── Objects ───────────────────────────────────────────────────
    if original.objects.len() != roundtripped.objects.len() {
        report.add(format!(
            "Object count mismatch: {} vs {}",
            original.objects.len(),
            roundtripped.objects.len()
        ));
    }

    // ── Classes ───────────────────────────────────────────────────
    if original.classes.len() != roundtripped.classes.len() {
        report.add(format!(
            "Class count mismatch: {} vs {}",
            original.classes.len(),
            roundtripped.classes.len()
        ));
    }

    // ── Per-entity field comparison ───────────────────────────────
    // Match entities by type and order within each type for detailed comparison.
    compare_entities_by_type(&mut report, original, roundtripped);

    // ── Header variables (selected critical fields) ───────────────
    compare_header_variables(&mut report, &original.header, &roundtripped.header);

    report
}

fn compare_table_count(report: &mut DiffReport, name: &str, orig: usize, rt: usize) {
    if orig != rt {
        report.add(format!("{} table count mismatch: {} vs {}", name, orig, rt));
    }
}

fn entity_type_counts(doc: &CadDocument) -> std::collections::BTreeMap<String, usize> {
    let mut map = std::collections::BTreeMap::new();
    for entity in doc.entities() {
        let name = entity_variant_name(entity);
        *map.entry(name).or_insert(0) += 1;
    }
    map
}

/// Returns the Rust enum variant name for an entity, which is more precise
/// than the DXF entity type name. For example, Polyline2D, Polyline3D,
/// PolyfaceMesh, and Polyline all return "POLYLINE" from entity_type(),
/// but this function returns their distinct variant names.
fn entity_variant_name(entity: &EntityType) -> String {
    // Use Debug format to get the variant name (e.g., "Polyline2D(Polyline2D { ... })")
    // and extract just the variant prefix.
    let dbg = format!("{:?}", entity);
    if let Some(paren_pos) = dbg.find('(') {
        dbg[..paren_pos].to_string()
    } else {
        dbg
    }
}

fn compare_entities_by_type(report: &mut DiffReport, orig: &CadDocument, rt: &CadDocument) {
    // Group entities by variant name (not DXF entity type, which groups different variants)
    let mut orig_by_type: std::collections::BTreeMap<String, Vec<&EntityType>> =
        std::collections::BTreeMap::new();
    let mut rt_by_type: std::collections::BTreeMap<String, Vec<&EntityType>> =
        std::collections::BTreeMap::new();

    for e in orig.entities() {
        let name = entity_variant_name(e);
        orig_by_type.entry(name).or_default().push(e);
    }
    for e in rt.entities() {
        let name = entity_variant_name(e);
        rt_by_type.entry(name).or_default().push(e);
    }

    for (type_name, orig_entities) in &orig_by_type {
        if let Some(rt_entities) = rt_by_type.get(type_name) {
            if orig_entities.len() != rt_entities.len() {
                report.add(format!(
                    "{}: count mismatch {} vs {}",
                    type_name,
                    orig_entities.len(),
                    rt_entities.len()
                ));
                continue;
            }
            // Compare each entity pair (matched by position within type group)
            for (i, (orig_e, rt_e)) in orig_entities.iter().zip(rt_entities.iter()).enumerate() {
                compare_single_entity(report, type_name, i, orig_e, rt_e);
            }
        } else {
            report.add(format!(
                "{}: present in original ({} entities) but missing after roundtrip",
                type_name,
                orig_entities.len()
            ));
        }
    }

    // Check for extra types in roundtripped
    for type_name in rt_by_type.keys() {
        if !orig_by_type.contains_key(type_name) {
            report.add(format!(
                "{}: appeared in roundtripped but not in original",
                type_name
            ));
        }
    }
}

fn compare_single_entity(
    report: &mut DiffReport,
    type_name: &str,
    index: usize,
    orig: &EntityType,
    rt: &EntityType,
) {
    let orig_common = orig.common();
    let rt_common = rt.common();

    // Compare common entity fields (excluding handle/owner which may be reassigned)
    if orig_common.layer != rt_common.layer {
        report.add(format!(
            "{}[{}] layer: {:?} vs {:?}",
            type_name, index, orig_common.layer, rt_common.layer
        ));
    }
    if orig_common.color != rt_common.color {
        report.add(format!(
            "{}[{}] color: {:?} vs {:?}",
            type_name, index, orig_common.color, rt_common.color
        ));
    }
    if orig_common.line_weight != rt_common.line_weight {
        report.add(format!(
            "{}[{}] line_weight: {:?} vs {:?}",
            type_name, index, orig_common.line_weight, rt_common.line_weight
        ));
    }
    if orig_common.linetype != rt_common.linetype {
        report.add(format!(
            "{}[{}] linetype: {:?} vs {:?}",
            type_name, index, orig_common.linetype, rt_common.linetype
        ));
    }
    if (orig_common.linetype_scale - rt_common.linetype_scale).abs() > 1e-10 {
        report.add(format!(
            "{}[{}] linetype_scale: {} vs {}",
            type_name, index, orig_common.linetype_scale, rt_common.linetype_scale
        ));
    }
    if orig_common.invisible != rt_common.invisible {
        report.add(format!(
            "{}[{}] invisible: {} vs {}",
            type_name, index, orig_common.invisible, rt_common.invisible
        ));
    }

    // Compare type-specific geometry:
    // Normalize handles, computed fields, floats, style case, and sort edges.
    let mut orig_clone = orig.clone();
    let mut rt_clone = rt.clone();
    normalize_entity_for_comparison(&mut orig_clone);
    normalize_entity_for_comparison(&mut rt_clone);

    if orig_clone != rt_clone {
        // Generate a detailed diff by comparing Debug output line by line
        let orig_dbg = format!("{:#?}", orig_clone);
        let rt_dbg = format!("{:#?}", rt_clone);
        let diff = generate_field_diff(&orig_dbg, &rt_dbg);
        report.add(format!(
            "{}[{}] entity data differs:\n{}",
            type_name, index, diff,
        ));
    }
}

/// Normalize an EntityCommon struct by zeroing out handle-related fields.
fn normalize_entity_common(common: &mut opencadcodec::entities::EntityCommon) {
    common.handle = Handle::NULL;
    common.owner_handle = Handle::NULL;
    common.reactors.clear();
    common.xdictionary_handle = None;
    // entity_mode is DWG-internal and not set for programmatic documents;
    // normalize to None to avoid false differences in DWG roundtrip tests.
    common.entity_mode = None;
    // raw_record is the source-bytes provenance cache the DWG reader attaches
    // to every entity it decodes. A programmatically built document has None,
    // a document read back from DWG has Some(..), and the field is in
    // EntityCommon's derived PartialEq — so leaving it set makes every DWG
    // roundtrip comparison fail before a single geometry field is examined.
    // It is not part of the drawing's data, so it is normalized away.
    common.raw_record = None;
    // layer_handle is the source-file layer reference the DWG reader keeps
    // (#113); a programmatic document has None. The layer name is compared.
    common.layer_handle = None;
}

/// Comprehensive normalization for roundtrip comparison.
/// Zeros out ALL handle fields (common + entity-specific),
/// normalizes computed fields, rounds direction vectors, sorts
/// non-ordered collections, and case-normalizes style names.
fn normalize_entity_for_comparison(entity: &mut EntityType) {
    // ── Common handles ─────────────────────────────────────────
    normalize_entity_common(entity.common_mut());

    // ── Entity-specific handles & computed fields ──────────────
    match entity {
        // Polyline3D: vertex handles and layers
        EntityType::Polyline3D(p) => {
            p.seqend_handle = None;
            for v in &mut p.vertices {
                v.handle = Handle::NULL;
                // Layer may be inherited from the polyline after write/read
                v.layer = String::new();
            }
        }
        // Polyline2D: vertex and SEQEND handles, which the writer gives a drawing that has none
        EntityType::Polyline2D(p) => {
            p.seqend_handle = None;
            for v in &mut p.vertices {
                v.handle = Handle::NULL;
            }
        }
        // PolyfaceMesh: seqend handle + nested vertex/face EntityCommon
        EntityType::PolyfaceMesh(pf) => {
            pf.seqend_handle = None;
            for v in &mut pf.vertices {
                normalize_entity_common(&mut v.common);
            }
            for f in &mut pf.faces {
                normalize_entity_common(&mut f.common);
            }
        }
        // Hatch: boundary path handles
        EntityType::Hatch(h) => {
            for path in &mut h.paths {
                path.boundary_handles.clear();
            }
        }
        // MLine: style handle + nested style handles
        EntityType::MLine(ml) => {
            ml.style_handle = None;
        }
        // MText: this is a lossless cache of the raw DWG X-axis vector.
        // Programmatic entities leave it empty and the writer derives the
        // equivalent vector from rotation, so it is not part of semantic
        // roundtrip equality.
        EntityType::MText(m) => {
            m.dwg_x_direction = None;
        }
        EntityType::Spline(s) => {
            s.dwg_scenario = None;
        }
        EntityType::Helix(h) => {
            h.spline.dwg_scenario = None;
        }
        // MultiLeader: many handle fields at multiple levels
        EntityType::MultiLeader(mld) => {
            mld.style_handle = None;
            mld.line_type_handle = None;
            mld.arrowhead_handle = None;
            mld.text_style_handle = None;
            mld.block_content_handle = None;
            mld.context.text_style_handle = None;
            mld.context.block_content_handle = None;
            mld.context.scale_handle = None;
            for root in &mut mld.context.leader_roots {
                for line in &mut root.lines {
                    line.line_type_handle = None;
                    line.arrowhead_handle = None;
                }
            }
            for attr in &mut mld.block_attributes {
                attr.attribute_definition_handle = None;
            }
        }
        // Tolerance: dimension style handle
        EntityType::Tolerance(t) => {
            t.dimension_style_handle = None;
        }
        // Shape: style handle
        EntityType::Shape(s) => {
            s.style_handle = None;
        }
        // Leader: annotation handle
        EntityType::Leader(l) => {
            l.annotation_handle = Handle::NULL;
        }
        // Viewport: many handle fields
        EntityType::Viewport(v) => {
            v.ucs_handle = Handle::NULL;
            v.base_ucs_handle = Handle::NULL;
            v.background_handle = Handle::NULL;
            v.shade_plot_handle = Handle::NULL;
            v.visual_style_handle = Handle::NULL;
        }
        // Dimension: block_name is generated by writer, actual_measurement is computed
        EntityType::Dimension(d) => {
            let base = d.base_mut();
            base.block_name = String::new();
            base.actual_measurement = 0.0;
        }
        // Mesh: sort edges and normalize crease None → Some(0.0)
        EntityType::Mesh(m) => {
            for edge in &mut m.edges {
                if edge.crease.is_none() {
                    edge.crease = Some(0.0);
                }
            }
            m.edges
                .sort_by(|a, b| a.start.cmp(&b.start).then(a.end.cmp(&b.end)));
        }
        _ => {}
    }

    // ── Round direction vectors (ULP-level drift from f64→text→f64) ──
    match entity {
        EntityType::Ray(r) => {
            r.direction = round_vector3(r.direction, 14);
        }
        EntityType::XLine(x) => {
            x.direction = round_vector3(x.direction, 14);
        }
        EntityType::MLine(ml) => {
            for v in &mut ml.vertices {
                v.direction = round_vector3(v.direction, 14);
                v.miter = round_vector3(v.miter, 14);
            }
        }
        _ => {}
    }

    // ── Case-normalize style names (DWG may return different case) ──
    match entity {
        EntityType::Text(t) => {
            t.style = t.style.to_uppercase();
        }
        EntityType::MText(m) => {
            m.style = m.style.to_uppercase();
        }
        EntityType::Leader(l) => {
            l.dimension_style = l.dimension_style.to_uppercase();
        }
        EntityType::Tolerance(t) => {
            t.dimension_style_name = t.dimension_style_name.to_uppercase();
        }
        _ => {}
    }
}

fn round_f64(v: f64, decimals: u32) -> f64 {
    let mult = 10f64.powi(decimals as i32);
    (v * mult).round() / mult
}

fn round_vector3(v: Vector3, decimals: u32) -> Vector3 {
    Vector3::new(
        round_f64(v.x, decimals),
        round_f64(v.y, decimals),
        round_f64(v.z, decimals),
    )
}

fn compare_header_variables(
    report: &mut DiffReport,
    orig: &opencadcodec::document::HeaderVariables,
    rt: &opencadcodec::document::HeaderVariables,
) {
    // Compare critical header fields that should survive roundtrip
    macro_rules! cmp_header {
        ($field:ident) => {
            if orig.$field != rt.$field {
                report.add(format!(
                    "Header.{}: {:?} vs {:?}",
                    stringify!($field),
                    orig.$field,
                    rt.$field
                ));
            }
        };
    }

    // Drawing mode flags
    cmp_header!(associate_dimensions);
    cmp_header!(ortho_mode);
    cmp_header!(fill_mode);
    cmp_header!(quick_text_mode);
    cmp_header!(mirror_text);
    cmp_header!(regen_mode);
    cmp_header!(limit_check);
    cmp_header!(show_model_space);
    cmp_header!(world_view);
    cmp_header!(retain_xref_visibility);
    cmp_header!(display_silhouette);

    // Unit settings
    cmp_header!(linear_unit_format);
    cmp_header!(linear_unit_precision);
    cmp_header!(angular_unit_format);
    cmp_header!(angular_unit_precision);
    cmp_header!(insertion_units);

    // Scale/size defaults
    cmp_header!(linetype_scale);
    cmp_header!(text_height);

    // Dimension variables (selected critical ones)
    cmp_header!(dim_scale);
    cmp_header!(dim_arrow_size);
    cmp_header!(dim_text_height);
    cmp_header!(dim_tolerance);
    cmp_header!(dim_limits);
    cmp_header!(dim_decimal_places);

    // Extents and limits
    cmp_header!(model_space_insertion_base);
    cmp_header!(model_space_limits_min);
    cmp_header!(model_space_limits_max);

    // Measurement
    cmp_header!(measurement);
}

// ═══════════════════════════════════════════════════════════════════════════
//  DXF ROUNDTRIP TESTS
// ═══════════════════════════════════════════════════════════════════════════

/// DXF write → read roundtrip with entity count check.
fn dxf_roundtrip(doc: CadDocument) -> CadDocument {
    let writer = DxfWriter::new(&doc);
    let bytes = writer.write_to_vec().expect("DXF write failed");
    let reader = DxfReader::from_reader(Cursor::new(bytes)).expect("DXF reader init failed");
    reader.read().expect("DXF read failed")
}

#[test]
fn dxf_roundtrip_preserves_polyline_tangent_radians() {
    let mut polyline = Polyline2D::new();
    let mut vertex = Vertex2D::new(Vector3::new(1.0, 2.0, 0.0));
    vertex.flags = VertexFlags::CURVE_FIT_TANGENT;
    vertex.curve_tangent = std::f64::consts::FRAC_PI_3;
    polyline.add_vertex(vertex);

    let mut doc = CadDocument::with_version(DxfVersion::AC1021);
    doc.add_entity(EntityType::Polyline2D(polyline)).unwrap();
    let roundtripped = dxf_roundtrip(doc);
    let EntityType::Polyline2D(polyline) = roundtripped.entities().next().unwrap() else {
        panic!("expected 2D polyline");
    };

    assert!((polyline.vertices[0].curve_tangent - std::f64::consts::FRAC_PI_3).abs() < 1e-12);
}

#[test]
fn dxf_roundtrip_preserves_spline_extension_and_construction_flags() {
    let mut spline = Spline::from_control_points(
        2,
        vec![
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(1.0, 1.0, 0.0),
            Vector3::new(2.0, 0.0, 0.0),
        ],
    );
    spline.flags.planar = true;
    spline.dxf_flags = 1 << 10;
    spline.dwg_flags1 = 1;

    let mut doc = CadDocument::with_version(DxfVersion::AC1021);
    doc.add_entity(EntityType::Spline(spline)).unwrap();
    let roundtripped = dxf_roundtrip(doc);
    let EntityType::Spline(spline) = roundtripped.entities().next().unwrap() else {
        panic!("expected spline");
    };

    assert_eq!(spline.dxf_flags & (1 << 10), 1 << 10);
    assert_eq!(spline.dwg_flags1 & 1, 1);
    assert!(spline.flags.planar);
}

#[test]
fn dxf_acis_preserves_tokens_and_splits_at_utf8_boundaries() {
    use opencadcodec::entities::solid3d::{AcisVersion, Solid3D};

    let first_chunk = "x".repeat(2048);
    let remainder = "é compact_bool F";
    let mut solid = Solid3D::new();
    solid.acis_data.version = AcisVersion::Version2;
    solid.acis_data.sat_data = format!("{first_chunk}{remainder}\n");

    let mut doc = CadDocument::with_version(DxfVersion::AC1021);
    doc.add_entity(EntityType::Solid3D(solid)).unwrap();

    let output = String::from_utf8(DxfWriter::new(&doc).write_to_vec().unwrap()).unwrap();
    // The long line wraps at its first space; the 2050-byte head is then
    // split before the two-byte `é`.
    let expected = format!("  1\r\n{first_chunk}\r\n  3\r\né\r\n  1\r\n compact_bool F\r\n");
    assert!(output.contains(&expected));
}

/// DWG write → read roundtrip with entity count check.
fn dwg_roundtrip(doc: &CadDocument) -> CadDocument {
    let bytes = DwgWriter::write_to_vec(doc).expect("DWG write failed");
    let mut reader = DwgReader::from_stream(Cursor::new(bytes));
    reader.read().expect("DWG read failed")
}

// ── AcDs SAB round-trip (issue 225) ───────────────────────────────────────
//
// On R2013+ a 3DSOLID/REGION/BODY's geometry is not inline — it lives as a SAB
// blob in the `AcDb:AcDsPrototype_1b` data-store section, and the entity carries
// a `has_ds_data` flag telling readers to look there. Two regressions this
// guards against: (1) the writer never set `has_ds_data`, so AutoCAD/BricsCAD
// dropped every solid as "data stream is empty"; (2) blobs were paired with
// entities positionally in handle-sorted order rather than object-stream order,
// so each solid came back with the *wrong* geometry.

/// Fabricate a minimal SAB blob the AcDs reader recognises: the ASM binary
/// magic, a distinctive body, and the `End-of-ASM-data` terminator.
fn fake_sab_blob(tag: u8, body_len: usize) -> Vec<u8> {
    let mut b = b"ASM BinaryFile".to_vec();
    b.extend(std::iter::repeat(tag).take(body_len));
    b.extend_from_slice(b"\x0E\x03End\x0E\x02of\x0E\x03ASM\x0D\x04data");
    b
}

fn solid_with_sab(sab: Vec<u8>) -> EntityType {
    let mut s = opencadcodec::entities::solid3d::Solid3D::new();
    s.acis_data.sab_data = sab;
    s.acis_data.is_binary = true;
    s.acis_data.version = opencadcodec::entities::solid3d::AcisVersion::Version2;
    EntityType::Solid3D(s)
}

#[test]
fn dwg_r2018_planar_body_solid_survives_roundtrip() {
    // A 3DSOLID built from an exact planar B-rep (build_planar_body) must save
    // to R2018 DWG and reload with its ACIS geometry intact and linked via the
    // has_ds_data flag — the full exact-export path (issue 225 + Problem 1).
    use opencadcodec::entities::acis::primitives::build_planar_body;
    use opencadcodec::entities::solid3d::Solid3D;

    let vertices = [
        [0.0, 0.0, 0.0],
        [2.0, 0.0, 0.0],
        [2.0, 2.0, 0.0],
        [0.0, 2.0, 0.0],
        [0.0, 0.0, 2.0],
        [2.0, 0.0, 2.0],
        [2.0, 2.0, 2.0],
        [0.0, 2.0, 2.0],
    ];
    let faces = vec![
        vec![0, 3, 2, 1],
        vec![4, 5, 6, 7],
        vec![0, 1, 5, 4],
        vec![3, 7, 6, 2],
        vec![1, 2, 6, 5],
        vec![0, 4, 7, 3],
    ];
    let sat = build_planar_body(&vertices, &faces).expect("cube builds");

    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    let mut solid = Solid3D::new();
    solid.set_sat_document(&sat);
    assert!(
        solid.acis_data.has_data(),
        "solid must carry ACIS data pre-save"
    );
    let handle = doc.add_entity(EntityType::Solid3D(solid)).unwrap();

    let rt = dwg_roundtrip(&doc);
    let e = rt
        .get_entity(handle)
        .expect("solid present after roundtrip");
    let EntityType::Solid3D(s) = e else {
        panic!("entity is not a 3DSOLID after roundtrip");
    };
    assert!(
        s.acis_data.has_data(),
        "planar-body solid lost its ACIS geometry on DWG roundtrip"
    );
    assert!(
        s.common.has_ds_data,
        "planar-body solid was not linked to its AcDs SAB blob (would be dropped)"
    );
}

#[test]
fn dwg_r2018_acds_sab_pairs_with_correct_solid() {
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    // Distinct sizes so a mis-pairing (shift) fails the byte-equality assert.
    let blobs = [
        fake_sab_blob(0xA1, 300),
        fake_sab_blob(0xB2, 900),
        fake_sab_blob(0xC3, 150),
    ];
    let handles: Vec<Handle> = blobs
        .iter()
        .map(|b| doc.add_entity(solid_with_sab(b.clone())).unwrap())
        .collect();

    let rt = dwg_roundtrip(&doc);

    for (h, expected) in handles.iter().zip(blobs.iter()) {
        let e = rt.get_entity(*h).expect("solid missing after roundtrip");
        let EntityType::Solid3D(s) = e else {
            panic!("handle {h:?} is not a 3DSOLID after roundtrip");
        };
        assert_eq!(
            &s.acis_data.sab_data, expected,
            "solid {h:?} came back with the wrong SAB blob (mis-paired)"
        );
        assert!(
            s.common.has_ds_data,
            "solid {h:?} lost its has_ds_data link — other CAD apps would \
             drop it as an empty data stream"
        );
    }
}

// ── DXF: Entity count preservation ────────────────────────────────────

#[test]
fn dxf_roundtrip_entity_count_r2018() {
    let (doc, expected) = build_rich_document(DxfVersion::AC1032);
    assert_eq!(doc.entity_count(), expected, "pre-roundtrip count wrong");
    let rt = dxf_roundtrip(doc);
    assert_eq!(
        rt.entity_count(),
        expected,
        "DXF R2018 roundtrip lost entities: expected {}, got {}",
        expected,
        rt.entity_count()
    );
}

#[test]
fn dxf_roundtrip_entity_count_r2000() {
    let (doc, expected) = build_rich_document(DxfVersion::AC1015);
    let rt = dxf_roundtrip(doc);
    assert_eq!(
        rt.entity_count(),
        expected,
        "DXF R2000 roundtrip lost entities: expected {}, got {}",
        expected,
        rt.entity_count()
    );
}

// ── DXF: Deep field comparison ────────────────────────────────────────
// These tests identify real roundtrip data loss in the library.
// Known issues per format are documented with expected difference counts.
// If you fix a roundtrip issue, reduce the expected count accordingly.

#[test]
fn dxf_roundtrip_deep_r2018() {
    let (doc, _) = build_rich_document(DxfVersion::AC1032);
    let rt = dxf_roundtrip(doc.clone());
    let report = compare_documents(&doc, &rt);
    // Known DXF roundtrip issues:
    //   - Entity type distribution mismatch from Polyline type collapse (1 diff)
    //   - Polyline2D/3D/PolyfaceMesh read back as legacy Polyline (3 missing + 1 appeared = 4 diffs)
    //   - MultiLeader leader_roots not preserved in DXF (1 diff)
    let max_known = 6;
    if !report.is_empty() {
        eprintln!(
            "DXF R2018 roundtrip: {} known issue(s):\n{}",
            report.differences.len(),
            report.summary()
        );
    }
    assert!(
        report.differences.len() <= max_known,
        "DXF R2018 roundtrip REGRESSION: {} diffs (expected ≤ {}):\n{}",
        report.differences.len(),
        max_known,
        report.summary()
    );
}

#[test]
fn dxf_roundtrip_deep_r2000() {
    let (doc, _) = build_rich_document(DxfVersion::AC1015);
    let rt = dxf_roundtrip(doc.clone());
    let report = compare_documents(&doc, &rt);
    let max_known = 6; // same known issues as R2018
    if !report.is_empty() {
        eprintln!(
            "DXF R2000 roundtrip: {} known issue(s):\n{}",
            report.differences.len(),
            report.summary()
        );
    }
    assert!(
        report.differences.len() <= max_known,
        "DXF R2000 roundtrip REGRESSION: {} diffs (expected ≤ {}):\n{}",
        report.differences.len(),
        max_known,
        report.summary()
    );
}

// ── DXF: Double roundtrip stability ───────────────────────────────────

#[test]
fn dxf_double_roundtrip_stability() {
    let (doc, expected) = build_rich_document(DxfVersion::AC1032);
    let rt1 = dxf_roundtrip(doc);
    let rt2 = dxf_roundtrip(rt1.clone());

    assert_eq!(
        rt2.entity_count(),
        expected,
        "DXF double roundtrip entity count: expected {}, got {}",
        expected,
        rt2.entity_count()
    );

    // Compare rt1 vs rt2 (both already went through one DXF roundtrip).
    // Known issues: MultiLeader data drift (1), Polyline data mixing (3)
    let report = compare_documents(&rt1, &rt2);
    let max_known = 4;
    if !report.is_empty() {
        eprintln!(
            "DXF double roundtrip: {} known issue(s):\n{}",
            report.differences.len(),
            report.summary()
        );
    }
    assert!(
        report.differences.len() <= max_known,
        "DXF double roundtrip REGRESSION: {} diffs (expected ≤ {}):\n{}",
        report.differences.len(),
        max_known,
        report.summary()
    );
}

// ── DXF: Table preservation ───────────────────────────────────────────

#[test]
fn dxf_roundtrip_tables_preserved() {
    let (doc, _) = build_rich_document(DxfVersion::AC1032);
    let orig_layers = doc.layers.len();
    let orig_linetypes = doc.line_types.len();
    let orig_textstyles = doc.text_styles.len();
    let orig_dimstyles = doc.dim_styles.len();
    let orig_appids = doc.app_ids.len();

    let rt = dxf_roundtrip(doc);

    assert_eq!(rt.layers.len(), orig_layers, "Layer count changed");
    assert_eq!(
        rt.line_types.len(),
        orig_linetypes,
        "LineType count changed"
    );
    assert_eq!(
        rt.text_styles.len(),
        orig_textstyles,
        "TextStyle count changed"
    );
    assert_eq!(
        rt.dim_styles.len(),
        orig_dimstyles,
        "DimStyle count changed"
    );
    assert_eq!(rt.app_ids.len(), orig_appids, "AppId count changed");
}

// ── DXF: Individual entity type roundtrip ─────────────────────────────

macro_rules! dxf_entity_roundtrip {
    ($test_name:ident, $entity_expr:expr) => {
        #[test]
        fn $test_name() {
            let entity = $entity_expr;
            let doc = build_minimal_document(DxfVersion::AC1032, entity);
            let rt = dxf_roundtrip(doc.clone());

            assert_eq!(
                rt.entity_count(),
                doc.entity_count(),
                "Entity count changed in roundtrip"
            );

            let report = compare_documents(&doc, &rt);
            assert!(
                report.is_empty(),
                "DXF roundtrip for {} failed:\n{}",
                stringify!($test_name),
                report.summary()
            );
        }
    };
}

dxf_entity_roundtrip!(
    dxf_rt_line,
    EntityType::Line(Line::from_coords(0.0, 0.0, 0.0, 100.0, 50.0, 0.0))
);
dxf_entity_roundtrip!(
    dxf_rt_circle,
    EntityType::Circle(Circle::from_coords(50.0, 50.0, 0.0, 25.0))
);
dxf_entity_roundtrip!(
    dxf_rt_arc,
    EntityType::Arc(Arc::from_coords(
        50.0,
        50.0,
        0.0,
        25.0,
        0.0,
        std::f64::consts::PI
    ))
);
dxf_entity_roundtrip!(
    dxf_rt_ellipse,
    EntityType::Ellipse(Ellipse::from_center_axes(
        Vector3::new(50.0, 50.0, 0.0),
        Vector3::new(40.0, 0.0, 0.0),
        0.5
    ))
);
dxf_entity_roundtrip!(
    dxf_rt_point,
    EntityType::Point(Point::from_coords(10.0, 20.0, 30.0))
);
dxf_entity_roundtrip!(
    dxf_rt_ray,
    EntityType::Ray(Ray::new(
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(1.0, 1.0, 0.0)
    ))
);
dxf_entity_roundtrip!(
    dxf_rt_xline,
    EntityType::XLine(XLine::new(
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(1.0, 0.0, 0.0)
    ))
);
dxf_entity_roundtrip!(
    dxf_rt_solid,
    EntityType::Solid(Solid::new(
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(10.0, 0.0, 0.0),
        Vector3::new(10.0, 10.0, 0.0),
        Vector3::new(0.0, 10.0, 0.0)
    ))
);
dxf_entity_roundtrip!(
    dxf_rt_face3d,
    EntityType::Face3D(Face3D::new(
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(10.0, 0.0, 0.0),
        Vector3::new(10.0, 10.0, 5.0),
        Vector3::new(0.0, 10.0, 5.0)
    ))
);
dxf_entity_roundtrip!(
    dxf_rt_text,
    EntityType::Text(Text::with_value("Test text", Vector3::new(0.0, 0.0, 0.0)))
);
dxf_entity_roundtrip!(
    dxf_rt_mtext,
    EntityType::MText(MText::with_value(
        "Multi\\Pline test",
        Vector3::new(0.0, 0.0, 0.0)
    ))
);
dxf_entity_roundtrip!(
    dxf_rt_lwpolyline,
    EntityType::LwPolyline(LwPolyline::from_points(vec![
        Vector2::new(0.0, 0.0),
        Vector2::new(10.0, 0.0),
        Vector2::new(10.0, 10.0),
    ]))
);
dxf_entity_roundtrip!(
    dxf_rt_spline,
    EntityType::Spline(Spline::from_control_points(
        3,
        vec![
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(5.0, 10.0, 0.0),
            Vector3::new(10.0, 0.0, 0.0),
            Vector3::new(15.0, 10.0, 0.0),
        ]
    ))
);
dxf_entity_roundtrip!(
    dxf_rt_leader,
    EntityType::Leader(Leader::two_point(
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(10.0, 10.0, 0.0)
    ))
);
dxf_entity_roundtrip!(
    dxf_rt_dimension,
    EntityType::Dimension(Dimension::Linear(DimensionLinear::new(
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(100.0, 0.0, 0.0)
    )))
);
dxf_entity_roundtrip!(
    dxf_rt_tolerance,
    EntityType::Tolerance(Tolerance::with_text(
        Vector3::new(10.0, 10.0, 0.0),
        "{\\Fgdt;p}%%v0.5"
    ))
);
dxf_entity_roundtrip!(dxf_rt_viewport, EntityType::Viewport(Viewport::new()));

// ═══════════════════════════════════════════════════════════════════════════
//  DWG ROUNDTRIP TESTS
// ═══════════════════════════════════════════════════════════════════════════

/// All DWG versions to test
const DWG_VERSIONS: &[(DxfVersion, &str)] = &[
    (DxfVersion::AC1015, "R2000"),
    (DxfVersion::AC1018, "R2004"),
    (DxfVersion::AC1021, "R2007"),
    (DxfVersion::AC1024, "R2010"),
    (DxfVersion::AC1027, "R2013"),
    (DxfVersion::AC1032, "R2018"),
];

// ── DWG: Entity count preservation across versions ────────────────────

#[test]
fn dwg_roundtrip_entity_count_all_versions() {
    for &(version, label) in DWG_VERSIONS {
        let (doc, expected) = build_rich_document(version);
        assert_eq!(
            doc.entity_count(),
            expected,
            "{}: pre-roundtrip count wrong",
            label
        );
        let rt = dwg_roundtrip(&doc);
        assert_eq!(
            rt.entity_count(),
            expected,
            "DWG {} roundtrip lost entities: expected {}, got {}",
            label,
            expected,
            rt.entity_count()
        );
    }
}

// ── DWG: Deep field comparison ────────────────────────────────────────

#[test]
fn dwg_roundtrip_deep_r2018() {
    let (doc, _) = build_rich_document(DxfVersion::AC1032);
    let rt = dwg_roundtrip(&doc);
    let report = compare_documents(&doc, &rt);
    // Known issues: Shape name not resolvable in DWG (1)
    let max_known = 1;
    if !report.is_empty() {
        eprintln!(
            "DWG R2018 roundtrip: {} known issue(s):\n{}",
            report.differences.len(),
            report.summary()
        );
    }
    assert!(
        report.differences.len() <= max_known,
        "DWG R2018 roundtrip REGRESSION: {} diffs (expected ≤ {}):\n{}",
        report.differences.len(),
        max_known,
        report.summary()
    );
}

#[test]
fn dwg_roundtrip_deep_r2000() {
    let (doc, _) = build_rich_document(DxfVersion::AC1015);
    let rt = dwg_roundtrip(&doc);
    let report = compare_documents(&doc, &rt);
    assert_eq!(rt.classes.len(), 38);
    // 13 objects, plus the ACAD_MLEADERSTYLE dictionary and its Standard style,
    // which an R2000 save keeps (C4-019).
    assert_eq!(rt.objects.len(), 15);

    let expected_profile_changes = ["Object count mismatch:", "Class count mismatch:"];
    let unexpected = DiffReport {
        differences: report
            .differences
            .iter()
            .filter(|difference| {
                !expected_profile_changes
                    .iter()
                    .any(|prefix| difference.starts_with(prefix))
            })
            .cloned()
            .collect(),
    };

    // Known issue: Shape name (1)
    let max_known = 1;
    if !report.is_empty() {
        eprintln!(
            "DWG R2000 roundtrip: {} known issue(s):\n{}",
            report.differences.len(),
            report.summary()
        );
    }
    assert!(
        unexpected.differences.len() <= max_known,
        "DWG R2000 roundtrip REGRESSION: {} diffs (expected ≤ {}):\n{}",
        unexpected.differences.len(),
        max_known,
        unexpected.summary()
    );
}

#[test]
fn dwg_roundtrip_deep_r2013() {
    let (doc, _) = build_rich_document(DxfVersion::AC1027);
    let rt = dwg_roundtrip(&doc);
    let report = compare_documents(&doc, &rt);
    // Known issues: Shape name not resolvable in DWG (1)
    let max_known = 1;
    if !report.is_empty() {
        eprintln!(
            "DWG R2013 roundtrip: {} known issue(s):\n{}",
            report.differences.len(),
            report.summary()
        );
    }
    assert!(
        report.differences.len() <= max_known,
        "DWG R2013 roundtrip REGRESSION: {} diffs (expected ≤ {}):\n{}",
        report.differences.len(),
        max_known,
        report.summary()
    );
}

// ── DWG: Double roundtrip stability ───────────────────────────────────

#[test]
fn dwg_double_roundtrip_stability() {
    let (doc, expected) = build_rich_document(DxfVersion::AC1032);
    let rt1 = dwg_roundtrip(&doc);
    let rt2 = dwg_roundtrip(&rt1);

    assert_eq!(
        rt2.entity_count(),
        expected,
        "DWG double roundtrip entity count: expected {}, got {}",
        expected,
        rt2.entity_count()
    );

    let report = compare_documents(&rt1, &rt2);
    assert!(
        report.is_empty(),
        "DWG double roundtrip instability:\n{}",
        report.summary()
    );
}

// ── DWG: Table preservation ───────────────────────────────────────────

#[test]
fn dwg_roundtrip_tables_preserved() {
    let (doc, _) = build_rich_document(DxfVersion::AC1032);
    let orig_layers = doc.layers.len();
    let orig_linetypes = doc.line_types.len();
    let orig_textstyles = doc.text_styles.len();
    let orig_dimstyles = doc.dim_styles.len();
    let orig_appids = doc.app_ids.len();

    let rt = dwg_roundtrip(&doc);

    assert_eq!(rt.layers.len(), orig_layers, "Layer count changed");
    assert_eq!(
        rt.line_types.len(),
        orig_linetypes,
        "LineType count changed"
    );
    assert_eq!(
        rt.text_styles.len(),
        orig_textstyles,
        "TextStyle count changed"
    );
    assert_eq!(
        rt.dim_styles.len(),
        orig_dimstyles,
        "DimStyle count changed"
    );
    assert_eq!(rt.app_ids.len(), orig_appids, "AppId count changed");
}

// ── DWG: Individual entity type roundtrip ─────────────────────────────

macro_rules! dwg_entity_roundtrip {
    ($test_name:ident, $entity_expr:expr) => {
        #[test]
        fn $test_name() {
            let entity = $entity_expr;
            let doc = build_minimal_document(DxfVersion::AC1032, entity);
            let rt = dwg_roundtrip(&doc);

            assert_eq!(
                rt.entity_count(),
                doc.entity_count(),
                "Entity count changed in DWG roundtrip"
            );

            let report = compare_documents(&doc, &rt);
            assert!(
                report.is_empty(),
                "DWG roundtrip for {} failed:\n{}",
                stringify!($test_name),
                report.summary()
            );
        }
    };
}

dwg_entity_roundtrip!(
    dwg_rt_line,
    EntityType::Line(Line::from_coords(0.0, 0.0, 0.0, 100.0, 50.0, 0.0))
);
dwg_entity_roundtrip!(
    dwg_rt_circle,
    EntityType::Circle(Circle::from_coords(50.0, 50.0, 0.0, 25.0))
);
dwg_entity_roundtrip!(
    dwg_rt_arc,
    EntityType::Arc(Arc::from_coords(
        50.0,
        50.0,
        0.0,
        25.0,
        0.0,
        std::f64::consts::PI
    ))
);
dwg_entity_roundtrip!(
    dwg_rt_ellipse,
    EntityType::Ellipse(Ellipse::from_center_axes(
        Vector3::new(50.0, 50.0, 0.0),
        Vector3::new(40.0, 0.0, 0.0),
        0.5
    ))
);
dwg_entity_roundtrip!(
    dwg_rt_point,
    EntityType::Point(Point::from_coords(10.0, 20.0, 30.0))
);
dwg_entity_roundtrip!(
    dwg_rt_ray,
    EntityType::Ray(Ray::new(
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(1.0, 1.0, 0.0)
    ))
);
dwg_entity_roundtrip!(
    dwg_rt_xline,
    EntityType::XLine(XLine::new(
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(1.0, 0.0, 0.0)
    ))
);
dwg_entity_roundtrip!(
    dwg_rt_solid,
    EntityType::Solid(Solid::new(
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(10.0, 0.0, 0.0),
        Vector3::new(10.0, 10.0, 0.0),
        Vector3::new(0.0, 10.0, 0.0)
    ))
);
dwg_entity_roundtrip!(
    dwg_rt_face3d,
    EntityType::Face3D(Face3D::new(
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(10.0, 0.0, 0.0),
        Vector3::new(10.0, 10.0, 5.0),
        Vector3::new(0.0, 10.0, 5.0)
    ))
);
dwg_entity_roundtrip!(
    dwg_rt_text,
    EntityType::Text(Text::with_value("Test text", Vector3::new(0.0, 0.0, 0.0)))
);
dwg_entity_roundtrip!(
    dwg_rt_mtext,
    EntityType::MText(MText::with_value(
        "Multi\\Pline test",
        Vector3::new(0.0, 0.0, 0.0)
    ))
);
dwg_entity_roundtrip!(
    dwg_rt_lwpolyline,
    EntityType::LwPolyline(LwPolyline::from_points(vec![
        Vector2::new(0.0, 0.0),
        Vector2::new(10.0, 0.0),
        Vector2::new(10.0, 10.0),
    ]))
);
dwg_entity_roundtrip!(
    dwg_rt_spline,
    EntityType::Spline(Spline::from_control_points(
        3,
        vec![
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(5.0, 10.0, 0.0),
            Vector3::new(10.0, 0.0, 0.0),
            Vector3::new(15.0, 10.0, 0.0),
        ]
    ))
);
dwg_entity_roundtrip!(
    dwg_rt_leader,
    EntityType::Leader(Leader::two_point(
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(10.0, 10.0, 0.0)
    ))
);
dwg_entity_roundtrip!(
    dwg_rt_dimension,
    EntityType::Dimension(Dimension::Linear(DimensionLinear::new(
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(100.0, 0.0, 0.0)
    )))
);
dwg_entity_roundtrip!(
    dwg_rt_tolerance,
    EntityType::Tolerance(Tolerance::with_text(
        Vector3::new(10.0, 10.0, 0.0),
        "{\\Fgdt;p}%%v0.5"
    ))
);
dwg_entity_roundtrip!(dwg_rt_viewport, EntityType::Viewport(Viewport::new()));

// ═══════════════════════════════════════════════════════════════════════════
//  CROSS-FORMAT ROUNDTRIP TESTS
// ═══════════════════════════════════════════════════════════════════════════

/// DXF → DWG → DXF roundtrip: write DXF, read, write DWG, read, compare.
#[test]
fn cross_format_dxf_to_dwg_to_dxf() {
    let (orig_doc, expected) = build_rich_document(DxfVersion::AC1032);

    // Write DXF → Read back
    let dxf_bytes = DxfWriter::new(&orig_doc).write_to_vec().unwrap();
    let doc_from_dxf = DxfReader::from_reader(Cursor::new(dxf_bytes))
        .unwrap()
        .read()
        .unwrap();
    assert_eq!(
        doc_from_dxf.entity_count(),
        expected,
        "DXF read lost entities"
    );

    // Write DWG → Read back
    let dwg_bytes = DwgWriter::write_to_vec(&doc_from_dxf).unwrap();
    let doc_from_dwg = DwgReader::from_stream(Cursor::new(dwg_bytes))
        .read()
        .unwrap();

    // Known: DXF reader converts Polyline2D/3D/PolyfaceMesh to legacy Polyline,
    // which DWG writer doesn't support → 3 entities lost.
    let max_entity_loss = 3;
    let actual_loss = expected as i64 - doc_from_dwg.entity_count() as i64;
    if actual_loss > 0 {
        let orig_types = entity_type_counts(&doc_from_dxf);
        let rt_types = entity_type_counts(&doc_from_dwg);
        eprintln!(
            "DXF→DWG: {} entities lost (known: ≤{})\n  before: {:?}\n  after:  {:?}",
            actual_loss, max_entity_loss, orig_types, rt_types
        );
    }
    assert!(
        actual_loss <= max_entity_loss as i64,
        "DXF→DWG REGRESSION: lost {} entities (expected ≤ {})\n  before: {:?}\n  after:  {:?}",
        actual_loss,
        max_entity_loss,
        entity_type_counts(&doc_from_dxf),
        entity_type_counts(&doc_from_dwg)
    );

    // Write DXF again → Read back
    let remaining = doc_from_dwg.entity_count();
    let dxf_bytes2 = DxfWriter::new(&doc_from_dwg).write_to_vec().unwrap();
    let final_doc = DxfReader::from_reader(Cursor::new(dxf_bytes2))
        .unwrap()
        .read()
        .unwrap();
    assert_eq!(
        final_doc.entity_count(),
        remaining,
        "DXF→DWG→DXF: further entity loss in final DXF write: {} → {}",
        remaining,
        final_doc.entity_count()
    );
}

/// DWG → DXF → DWG roundtrip.
#[test]
fn cross_format_dwg_to_dxf_to_dwg() {
    let (orig_doc, expected) = build_rich_document(DxfVersion::AC1032);

    // Write DWG → Read back
    let dwg_bytes = DwgWriter::write_to_vec(&orig_doc).unwrap();
    let doc_from_dwg = DwgReader::from_stream(Cursor::new(dwg_bytes))
        .read()
        .unwrap();
    assert_eq!(
        doc_from_dwg.entity_count(),
        expected,
        "DWG read lost entities"
    );

    // Write DXF → Read back
    let dxf_bytes = DxfWriter::new(&doc_from_dwg).write_to_vec().unwrap();
    let doc_from_dxf = DxfReader::from_reader(Cursor::new(dxf_bytes))
        .unwrap()
        .read()
        .unwrap();
    assert_eq!(
        doc_from_dxf.entity_count(),
        expected,
        "DWG→DXF lost entities: {} → {}",
        expected,
        doc_from_dxf.entity_count()
    );

    // Write DWG again → Read back
    // Known: DXF reader converts Polyline2D/3D/PolyfaceMesh to legacy Polyline,
    // which DWG writer doesn't support → 3 entities lost.
    let dwg_bytes2 = DwgWriter::write_to_vec(&doc_from_dxf).unwrap();
    let final_doc = DwgReader::from_stream(Cursor::new(dwg_bytes2))
        .read()
        .unwrap();
    let max_entity_loss = 3;
    let actual_loss = expected as i64 - final_doc.entity_count() as i64;
    if actual_loss > 0 {
        eprintln!(
            "DWG→DXF→DWG: {} entities lost (known: ≤{})\n  final types: {:?}",
            actual_loss,
            max_entity_loss,
            entity_type_counts(&final_doc)
        );
    }
    assert!(
        actual_loss <= max_entity_loss as i64,
        "DWG→DXF→DWG REGRESSION: lost {} entities (expected ≤ {})",
        actual_loss,
        max_entity_loss
    );
}

// ═══════════════════════════════════════════════════════════════════════════
//  ENTITY WITH CUSTOM PROPERTIES ROUNDTRIP
// ═══════════════════════════════════════════════════════════════════════════

/// Test that entity properties (layer, color, lineweight) survive roundtrip.
#[test]
fn dxf_roundtrip_entity_properties() {
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);

    let mut line = Line::from_coords(0.0, 0.0, 0.0, 100.0, 50.0, 0.0);
    line.common.layer = "TestLayer".to_string();
    line.common.color = Color::from_index(5); // Blue
    line.common.linetype_scale = 2.5;
    doc.add_entity(EntityType::Line(line)).unwrap();

    let rt = dxf_roundtrip(doc);
    let entity = rt.entities().next().expect("no entities after roundtrip");
    let common = entity.common();

    assert_eq!(common.layer, "TestLayer", "Layer not preserved");
    assert_eq!(common.color, Color::from_index(5), "Color not preserved");
    assert!(
        (common.linetype_scale - 2.5).abs() < 1e-10,
        "Linetype scale not preserved: {}",
        common.linetype_scale
    );
}

#[test]
fn dwg_roundtrip_entity_properties() {
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);

    // DWG requires the layer to exist in the layer table WITH a valid handle
    let mut test_layer = opencadcodec::Layer::new("TestLayer");
    test_layer.handle = doc.allocate_handle();
    doc.layers.add(test_layer).unwrap();

    let mut line = Line::from_coords(0.0, 0.0, 0.0, 100.0, 50.0, 0.0);
    line.common.layer = "TestLayer".to_string();
    line.common.color = Color::from_index(5); // Blue
    line.common.linetype_scale = 2.5;
    doc.add_entity(EntityType::Line(line)).unwrap();

    let rt = dwg_roundtrip(&doc);
    let entity = rt.entities().next().expect("no entities after roundtrip");
    let common = entity.common();

    assert_eq!(common.layer, "TestLayer", "Layer not preserved");
    assert_eq!(common.color, Color::from_index(5), "Color not preserved");
    assert!(
        (common.linetype_scale - 2.5).abs() < 1e-10,
        "Linetype scale not preserved: {}",
        common.linetype_scale
    );
}

// ═══════════════════════════════════════════════════════════════════════════
//  HEADER VARIABLE ROUNDTRIP
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn dxf_roundtrip_header_variables() {
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    doc.header.fill_mode = false;
    doc.header.ortho_mode = true;
    doc.header.linetype_scale = 3.14;
    doc.header.text_height = 5.0;
    doc.header.linear_unit_format = 2;
    doc.header.insertion_units = 4;
    doc.header.dim_scale = 2.0;
    doc.header.dim_arrow_size = 0.25;

    let rt = dxf_roundtrip(doc);

    assert_eq!(rt.header.fill_mode, false, "fill_mode not preserved");
    assert_eq!(rt.header.ortho_mode, true, "ortho_mode not preserved");
    assert!(
        (rt.header.linetype_scale - 3.14).abs() < 1e-10,
        "linetype_scale not preserved"
    );
    assert!(
        (rt.header.text_height - 5.0).abs() < 1e-10,
        "text_height not preserved"
    );
    assert_eq!(
        rt.header.linear_unit_format, 2,
        "linear_unit_format not preserved"
    );
    assert_eq!(
        rt.header.insertion_units, 4,
        "insertion_units not preserved"
    );
    assert!(
        (rt.header.dim_scale - 2.0).abs() < 1e-10,
        "dim_scale not preserved"
    );
    assert!(
        (rt.header.dim_arrow_size - 0.25).abs() < 1e-10,
        "dim_arrow_size not preserved"
    );
}

#[test]
fn dwg_roundtrip_header_variables() {
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    doc.header.fill_mode = false;
    doc.header.ortho_mode = true;
    doc.header.linetype_scale = 3.14;
    doc.header.text_height = 5.0;
    doc.header.linear_unit_format = 2;
    doc.header.insertion_units = 4;
    doc.header.dim_scale = 2.0;
    doc.header.dim_arrow_size = 0.25;

    let rt = dwg_roundtrip(&doc);

    assert_eq!(rt.header.fill_mode, false, "fill_mode not preserved");
    assert_eq!(rt.header.ortho_mode, true, "ortho_mode not preserved");
    assert!(
        (rt.header.linetype_scale - 3.14).abs() < 1e-10,
        "linetype_scale not preserved"
    );
    assert!(
        (rt.header.text_height - 5.0).abs() < 1e-10,
        "text_height not preserved"
    );
    assert_eq!(
        rt.header.linear_unit_format, 2,
        "linear_unit_format not preserved"
    );
    assert_eq!(
        rt.header.insertion_units, 4,
        "insertion_units not preserved"
    );
    assert!(
        (rt.header.dim_scale - 2.0).abs() < 1e-10,
        "dim_scale not preserved"
    );
    assert!(
        (rt.header.dim_arrow_size - 0.25).abs() < 1e-10,
        "dim_arrow_size not preserved"
    );
}

// ═══════════════════════════════════════════════════════════════════════════
//  BINARY DXF ROUNDTRIP
// ═══════════════════════════════════════════════════════════════════════════

fn binary_dxf_roundtrip(doc: CadDocument) -> CadDocument {
    let writer = DxfWriter::new_binary(&doc);
    let bytes = writer.write_to_vec().expect("Binary DXF write failed");
    let reader = DxfReader::from_reader(Cursor::new(bytes)).expect("Binary DXF reader init failed");
    reader.read().expect("Binary DXF read failed")
}

#[test]
fn binary_dxf_roundtrip_entity_count() {
    let (doc, expected) = build_rich_document(DxfVersion::AC1032);
    let rt = binary_dxf_roundtrip(doc);
    assert_eq!(
        rt.entity_count(),
        expected,
        "Binary DXF roundtrip lost entities"
    );
}

#[test]
fn binary_dxf_roundtrip_deep() {
    let (doc, _) = build_rich_document(DxfVersion::AC1032);
    let rt = binary_dxf_roundtrip(doc.clone());
    let report = compare_documents(&doc, &rt);
    // Same known issues as ASCII DXF (Polyline type, Hatch, MultiLeader, etc.)
    let max_known = 7;
    if !report.is_empty() {
        eprintln!(
            "Binary DXF roundtrip: {} known issue(s):\n{}",
            report.differences.len(),
            report.summary()
        );
    }
    assert!(
        report.differences.len() <= max_known,
        "Binary DXF roundtrip REGRESSION: {} diffs (expected ≤ {}):\n{}",
        report.differences.len(),
        max_known,
        report.summary()
    );
}

// ═══════════════════════════════════════════════════════════════════════════
//  REAL-FILE ROUNDTRIP (using .dwg files in workspace root)
// ═══════════════════════════════════════════════════════════════════════════

/// Test roundtrip of actual DWG files included in the repository.
macro_rules! real_dwg_roundtrip {
    ($test_name:ident, $file:expr) => {
        #[test]
        fn $test_name() {
            let path = concat!(env!("CARGO_MANIFEST_DIR"), "/", $file);
            if !std::path::Path::new(path).exists() {
                eprintln!("Skipping {}: file not found", $file);
                return;
            }

            let mut reader = DwgReader::from_file(path).expect("Failed to open DWG file");
            let doc = reader.read().expect("Failed to read DWG file");
            let orig_entity_count = doc.entity_count();
            let orig_layer_count = doc.layers.len();
            let orig_linetype_count = doc.line_types.len();
            let orig_object_count = doc.objects.len();

            // Write it back out and read again
            let bytes = DwgWriter::write_to_vec(&doc).expect("DWG write failed");
            let mut reader2 = DwgReader::from_stream(Cursor::new(bytes));
            let rt = reader2.read().expect("DWG re-read failed");

            assert_eq!(
                rt.entity_count(),
                orig_entity_count,
                "{}: entity count changed {} → {}",
                $file,
                orig_entity_count,
                rt.entity_count()
            );
            assert_eq!(
                rt.layers.len(),
                orig_layer_count,
                "{}: layer count changed",
                $file
            );
            assert_eq!(
                rt.line_types.len(),
                orig_linetype_count,
                "{}: linetype count changed",
                $file
            );
            assert_eq!(
                rt.objects.len(),
                orig_object_count,
                "{}: object count changed {} → {}",
                $file,
                orig_object_count,
                rt.objects.len()
            );
        }
    };
}

real_dwg_roundtrip!(real_dwg_cylinder_r2013, "cylinder_r2013.dwg");
real_dwg_roundtrip!(real_dwg_cylinder_r2000, "cylinder_r2000.dwg");
real_dwg_roundtrip!(real_dwg_box_r2013, "box_r2013.dwg");
real_dwg_roundtrip!(real_dwg_pyramid_r2013, "pyramid_r2013.dwg");
real_dwg_roundtrip!(real_dwg_wedge_r2013, "wedge_r2013.dwg");
real_dwg_roundtrip!(real_dwg_solid3d_r2013, "solid3d_r2013.dwg");
real_dwg_roundtrip!(real_dwg_solid3d_r2004, "solid3d_r2004.dwg");
real_dwg_roundtrip!(real_dwg_solid3d_r2000, "solid3d_r2000.dwg");
real_dwg_roundtrip!(real_dwg_morki_general, "acadrust_morki/General.dwg");

// ═══════════════════════════════════════════════════════════════════════════
//  EMPTY DOCUMENT ROUNDTRIP
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn dxf_roundtrip_empty_document() {
    let doc = CadDocument::with_version(DxfVersion::AC1032);
    let rt = dxf_roundtrip(doc.clone());
    assert_eq!(rt.entity_count(), 0, "Empty doc should have 0 entities");
    assert_eq!(
        rt.layers.len(),
        doc.layers.len(),
        "Layer count changed for empty doc"
    );
}

#[test]
fn dwg_roundtrip_empty_document() {
    let doc = CadDocument::with_version(DxfVersion::AC1032);
    let rt = dwg_roundtrip(&doc);
    assert_eq!(rt.entity_count(), 0, "Empty doc should have 0 entities");
    assert_eq!(
        rt.layers.len(),
        doc.layers.len(),
        "Layer count changed for empty doc"
    );
}

// ═══════════════════════════════════════════════════════════════════════════
//  MULTI-VERSION DWG INDIVIDUAL ENTITY ROUNDTRIP MATRIX
// ═══════════════════════════════════════════════════════════════════════════

/// Tests individual entity types across multiple DWG versions.
#[test]
fn dwg_version_matrix_line() {
    for &(version, label) in DWG_VERSIONS {
        let doc = build_minimal_document(
            version,
            EntityType::Line(Line::from_coords(0.0, 0.0, 0.0, 100.0, 50.0, 0.0)),
        );
        let rt = dwg_roundtrip(&doc);
        assert_eq!(
            rt.entity_count(),
            1,
            "DWG {} Line: entity count changed",
            label
        );
    }
}

#[test]
fn dwg_version_matrix_circle() {
    for &(version, label) in DWG_VERSIONS {
        let doc = build_minimal_document(
            version,
            EntityType::Circle(Circle::from_coords(50.0, 50.0, 0.0, 25.0)),
        );
        let rt = dwg_roundtrip(&doc);
        assert_eq!(
            rt.entity_count(),
            1,
            "DWG {} Circle: entity count changed",
            label
        );
    }
}

#[test]
fn dwg_version_matrix_text() {
    for &(version, label) in DWG_VERSIONS {
        let doc = build_minimal_document(
            version,
            EntityType::Text(Text::with_value("Hello", Vector3::new(0.0, 0.0, 0.0))),
        );
        let rt = dwg_roundtrip(&doc);
        assert_eq!(
            rt.entity_count(),
            1,
            "DWG {} Text: entity count changed",
            label
        );
    }
}

#[test]
fn dwg_version_matrix_mtext() {
    for &(version, label) in DWG_VERSIONS {
        let doc = build_minimal_document(
            version,
            EntityType::MText(MText::with_value("Multi", Vector3::new(0.0, 0.0, 0.0))),
        );
        let rt = dwg_roundtrip(&doc);
        assert_eq!(
            rt.entity_count(),
            1,
            "DWG {} MText: entity count changed",
            label
        );
    }
}

// ── DWG: MTEXT background fill + columns roundtrip ─────────────────────
//
// These lock in the conditional background-fill block (BD scale / CMC color /
// BL transparency, gated on flag 0x01 or the R2018+ text-frame bit 0x10) and
// the R2018+ non-annotative column block. A regression in either desyncs the
// object stream, so the entity must survive byte-for-byte.

/// Round-trip `mtext` through DWG at `version` and return the recovered MTEXT.
/// Extracts the entity directly rather than asserting on `entity_count()`,
/// which also counts the model/paper-space block markers.
fn dwg_roundtrip_mtext(version: DxfVersion, mtext: MText) -> MText {
    let doc = build_minimal_document(version, EntityType::MText(mtext));
    let rt = dwg_roundtrip(&doc);
    let found = rt.entities().find_map(|e| match e {
        EntityType::MText(m) => Some(m.clone()),
        _ => None,
    });
    found.expect("MTEXT missing after DWG roundtrip")
}

#[test]
fn dwg_mtext_background_fill_r2018() {
    let mut mtext = MText::with_value("Background fill", Vector3::new(1.0, 2.0, 0.0));
    mtext.height = 2.5;
    mtext.rectangle_width = 20.0;
    // UseBackgroundFillColor
    mtext.background_fill_flags = 0x01;
    mtext.background_scale = 1.75;
    mtext.background_color = Color::from_index(1); // red, indexed (round-trips via CMC)
    mtext.background_transparency = 0;

    let rt = dwg_roundtrip_mtext(DxfVersion::AC1032, mtext.clone());
    assert_eq!(rt.background_fill_flags, 0x01, "R2018 background flags");
    assert_eq!(rt.background_scale, 1.75, "R2018 background scale");
    assert_eq!(
        rt.background_color,
        Color::from_index(1),
        "R2018 background color"
    );
    assert_eq!(
        rt.background_transparency, 0,
        "R2018 background transparency"
    );
    assert_eq!(rt.value, "Background fill", "R2018 value desynced");
    assert_eq!(rt.height, 2.5, "R2018 height desynced");
}

#[test]
fn dwg_mtext_background_fill_r2004() {
    let mut mtext = MText::with_value("BG R2004", Vector3::new(0.0, 0.0, 0.0));
    mtext.background_fill_flags = 0x01;
    mtext.background_scale = 1.5;
    mtext.background_color = Color::from_index(3); // green

    let rt = dwg_roundtrip_mtext(DxfVersion::AC1018, mtext.clone());
    assert_eq!(rt.background_fill_flags, 0x01, "R2004 background flags");
    assert_eq!(rt.background_scale, 1.5, "R2004 background scale");
    assert_eq!(
        rt.background_color,
        Color::from_index(3),
        "R2004 background color"
    );
    assert_eq!(rt.value, "BG R2004", "R2004 value desynced");
}

#[test]
fn dwg_mtext_background_fill_byblock_r2018() {
    // ByBlock is encoded as a distinct CMC method; make sure it survives the
    // background-color round-trip rather than degrading to an indexed color.
    let mut mtext = MText::with_value("BG byblock", Vector3::new(0.0, 0.0, 0.0));
    mtext.background_fill_flags = 0x01;
    mtext.background_scale = 1.5;
    mtext.background_color = Color::ByBlock;

    let rt = dwg_roundtrip_mtext(DxfVersion::AC1032, mtext.clone());
    assert_eq!(rt.background_fill_flags, 0x01, "byblock flags");
    assert_eq!(
        rt.background_color,
        Color::ByBlock,
        "byblock color desynced"
    );
    assert_eq!(rt.value, "BG byblock", "byblock value desynced");
}

#[test]
fn dwg_mtext_text_frame_r2018() {
    // The text-frame bit (0x10) alone triggers the fill block only for R2018+.
    let mut mtext = MText::with_value("Framed", Vector3::new(0.0, 0.0, 0.0));
    mtext.background_fill_flags = 0x10; // TextFrame, no fill color bit
    mtext.background_scale = 2.0;
    mtext.background_color = Color::from_index(5); // blue

    let rt = dwg_roundtrip_mtext(DxfVersion::AC1032, mtext.clone());
    assert_eq!(rt.background_fill_flags, 0x10, "R2018 text-frame flag");
    assert_eq!(rt.background_scale, 2.0, "R2018 text-frame scale");
    assert_eq!(
        rt.background_color,
        Color::from_index(5),
        "R2018 text-frame color"
    );
    assert_eq!(rt.value, "Framed", "R2018 text-frame value desynced");
}

#[test]
fn dwg_mtext_text_frame_r2004_not_stored() {
    // At R2004 the text-frame bit (0x10) does NOT trigger the fill block, so the
    // flag survives but the scale/color are not persisted (stay at defaults).
    // This locks in the version-gated read/write condition.
    let mut mtext = MText::with_value("Framed04", Vector3::new(0.0, 0.0, 0.0));
    mtext.background_fill_flags = 0x10; // TextFrame only
    mtext.background_scale = 9.0; // would be lost: no block written at R2004
    mtext.background_color = Color::from_index(5);

    let rt = dwg_roundtrip_mtext(DxfVersion::AC1018, mtext.clone());
    assert_eq!(
        rt.background_fill_flags, 0x10,
        "R2004 text-frame flag survives"
    );
    // No fill block at R2004 → scale/color come back as the reader defaults.
    assert_eq!(
        rt.background_scale, 1.5,
        "R2004 text-frame scale not stored"
    );
    assert_eq!(
        rt.background_color,
        Color::ByLayer,
        "R2004 text-frame color not stored"
    );
    assert_eq!(rt.value, "Framed04", "R2004 text-frame value desynced");
}

#[test]
fn dwg_mtext_dynamic_columns_r2018() {
    let mut mtext = MText::with_value("Columns", Vector3::new(0.0, 0.0, 0.0));
    mtext.is_annotative = false;
    mtext.column_data = MTextColumnData {
        column_type: 2, // dynamic
        column_count: 2,
        flow_reversed: true,
        auto_height: false,
        width: 50.0,
        gutter: 5.0,
        heights: vec![30.0, 40.0],
    };

    let rt = dwg_roundtrip_mtext(DxfVersion::AC1032, mtext.clone());
    assert!(!rt.is_annotative, "R2018 annotative flag desynced");
    assert_eq!(
        rt.column_data, mtext.column_data,
        "R2018 column data desynced"
    );
    assert_eq!(rt.value, "Columns", "R2018 columns value desynced");
}

#[test]
fn dwg_mtext_static_columns_r2018() {
    let mut mtext = MText::with_value("Static cols", Vector3::new(0.0, 0.0, 0.0));
    mtext.is_annotative = false;
    mtext.column_data = MTextColumnData {
        column_type: 1, // static
        column_count: 3,
        flow_reversed: false,
        auto_height: true,
        width: 25.0,
        gutter: 2.5,
        heights: vec![], // static columns store no per-column heights
    };

    let rt = dwg_roundtrip_mtext(DxfVersion::AC1032, mtext.clone());
    assert!(!rt.is_annotative, "R2018 static annotative flag desynced");
    assert_eq!(
        rt.column_data, mtext.column_data,
        "R2018 static column data desynced"
    );
}

#[test]
fn dwg_mtext_background_no_regression_all_versions() {
    // A plain MTEXT (no fill) must still round-trip its core data on every
    // supported version after the background/column changes.
    for &(version, label) in DWG_VERSIONS {
        let mut mtext = MText::with_value("Plain", Vector3::new(7.0, 8.0, 0.0));
        mtext.height = 3.0;
        let rt = dwg_roundtrip_mtext(version, mtext);
        assert_eq!(
            rt.value, "Plain",
            "DWG {} plain MTEXT value desynced",
            label
        );
        assert_eq!(rt.height, 3.0, "DWG {} plain MTEXT height desynced", label);
        assert_eq!(
            rt.background_fill_flags, 0,
            "DWG {} plain MTEXT spurious flags",
            label
        );
        // A plain (default) MTEXT is non-annotative on every version: R2018+
        // round-trips the false inline bit, and older versions carry no bit at
        // all. Annotativeness comes from the context/style, not a fresh entity.
        assert!(
            !rt.is_annotative,
            "DWG {} plain MTEXT should be non-annotative",
            label
        );
    }
}

#[test]
fn dwg_version_matrix_lwpolyline() {
    for &(version, label) in DWG_VERSIONS {
        let doc = build_minimal_document(
            version,
            EntityType::LwPolyline(LwPolyline::from_points(vec![
                Vector2::new(0.0, 0.0),
                Vector2::new(10.0, 0.0),
                Vector2::new(10.0, 10.0),
            ])),
        );
        let rt = dwg_roundtrip(&doc);
        assert_eq!(
            rt.entity_count(),
            1,
            "DWG {} LwPolyline: entity count changed",
            label
        );
    }
}

#[test]
fn dwg_version_matrix_spline() {
    for &(version, label) in DWG_VERSIONS {
        let doc = build_minimal_document(
            version,
            EntityType::Spline(Spline::from_control_points(
                3,
                vec![
                    Vector3::new(0.0, 0.0, 0.0),
                    Vector3::new(5.0, 10.0, 0.0),
                    Vector3::new(10.0, 0.0, 0.0),
                    Vector3::new(15.0, 10.0, 0.0),
                ],
            )),
        );
        let rt = dwg_roundtrip(&doc);
        assert_eq!(
            rt.entity_count(),
            1,
            "DWG {} Spline: entity count changed",
            label
        );
    }
}

// ═══════════════════════════════════════════════════════════════════════════
//  HATCH EDGE ROUNDTRIP TESTS
// ═══════════════════════════════════════════════════════════════════════════

/// Helper: create a doc with a single hatch containing one boundary path with given edges.
fn build_hatch_doc(edges: Vec<BoundaryEdge>, flags: BoundaryPathFlags) -> CadDocument {
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    let mut hatch = Hatch::solid();
    let mut path = BoundaryPath::with_flags(flags);
    for e in edges {
        path.edges.push(e);
    }
    hatch.add_path(path);
    doc.add_entity(EntityType::Hatch(hatch)).unwrap();
    doc
}

/// Helper: extract first hatch's first boundary path from a document.
fn extract_hatch_path(doc: &CadDocument) -> &BoundaryPath {
    for entity in doc.entities() {
        if let EntityType::Hatch(h) = entity {
            return &h.paths[0];
        }
    }
    panic!("No hatch found in document");
}

#[test]
fn hatch_line_edge_roundtrip() {
    let edge = BoundaryEdge::Line(LineEdge {
        start: Vector2::new(1.0, 2.0),
        end: Vector2::new(3.0, 4.0),
    });
    let mut flags = BoundaryPathFlags::new();
    flags.set_external(true);
    let doc = build_hatch_doc(
        vec![
            edge.clone(),
            BoundaryEdge::Line(LineEdge {
                start: Vector2::new(3.0, 4.0),
                end: Vector2::new(1.0, 2.0),
            }),
        ],
        flags,
    );
    let rt = dxf_roundtrip(doc);
    let path = extract_hatch_path(&rt);
    assert!(path.flags.is_external(), "external flag lost");
    assert_eq!(path.edges.len(), 2, "edge count");
    if let BoundaryEdge::Line(e) = &path.edges[0] {
        assert!((e.start.x - 1.0).abs() < 1e-6);
        assert!((e.start.y - 2.0).abs() < 1e-6);
        assert!((e.end.x - 3.0).abs() < 1e-6);
        assert!((e.end.y - 4.0).abs() < 1e-6);
    } else {
        panic!("Expected Line edge");
    }
}

#[test]
fn hatch_circular_arc_edge_roundtrip() {
    let edge = BoundaryEdge::CircularArc(CircularArcEdge {
        center: Vector2::new(5.0, 5.0),
        radius: 10.0,
        start_angle: 0.0,
        end_angle: std::f64::consts::FRAC_PI_2,
        counter_clockwise: true,
    });
    let mut flags = BoundaryPathFlags::new();
    flags.set_external(true);
    let doc = build_hatch_doc(vec![edge], flags);
    let rt = dxf_roundtrip(doc);
    let path = extract_hatch_path(&rt);
    assert_eq!(path.edges.len(), 1);
    if let BoundaryEdge::CircularArc(a) = &path.edges[0] {
        assert!((a.center.x - 5.0).abs() < 1e-6);
        assert!((a.center.y - 5.0).abs() < 1e-6);
        assert!((a.radius - 10.0).abs() < 1e-6);
        assert!((a.start_angle - 0.0).abs() < 1e-4);
        assert!((a.end_angle - std::f64::consts::FRAC_PI_2).abs() < 1e-4);
        assert!(a.counter_clockwise);
    } else {
        panic!("Expected CircularArc edge");
    }
}

#[test]
fn hatch_elliptic_arc_edge_roundtrip() {
    let edge = BoundaryEdge::EllipticArc(EllipticArcEdge {
        center: Vector2::new(10.0, 20.0),
        major_axis_endpoint: Vector2::new(15.0, 0.0),
        minor_axis_ratio: 0.5,
        start_angle: 0.0,
        end_angle: std::f64::consts::PI,
        counter_clockwise: true,
    });
    let mut flags = BoundaryPathFlags::new();
    flags.set_external(true);
    let doc = build_hatch_doc(vec![edge], flags);
    let rt = dxf_roundtrip(doc);
    let path = extract_hatch_path(&rt);
    assert_eq!(path.edges.len(), 1);
    if let BoundaryEdge::EllipticArc(e) = &path.edges[0] {
        assert!((e.center.x - 10.0).abs() < 1e-6);
        assert!((e.center.y - 20.0).abs() < 1e-6);
        assert!((e.major_axis_endpoint.x - 15.0).abs() < 1e-6);
        assert!((e.minor_axis_ratio - 0.5).abs() < 1e-6);
        assert!((e.start_angle - 0.0).abs() < 1e-4);
        assert!((e.end_angle - std::f64::consts::PI).abs() < 1e-4);
        assert!(e.counter_clockwise);
    } else {
        panic!("Expected EllipticArc edge");
    }
}

#[test]
fn hatch_spline_edge_roundtrip() {
    let edge = BoundaryEdge::Spline(SplineEdge {
        degree: 3,
        rational: false,
        periodic: false,
        knots: vec![0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
        control_points: vec![
            Vector3::new(0.0, 0.0, 1.0),
            Vector3::new(5.0, 10.0, 1.0),
            Vector3::new(10.0, 10.0, 1.0),
            Vector3::new(15.0, 0.0, 1.0),
        ],
        fit_points: Vec::new(),
        start_tangent: Vector2::new(0.0, 0.0),
        end_tangent: Vector2::new(0.0, 0.0),
    });
    let mut flags = BoundaryPathFlags::new();
    flags.set_external(true);
    let doc = build_hatch_doc(vec![edge], flags);
    let rt = dxf_roundtrip(doc);
    let path = extract_hatch_path(&rt);
    assert_eq!(path.edges.len(), 1);
    if let BoundaryEdge::Spline(s) = &path.edges[0] {
        assert_eq!(s.degree, 3);
        assert_eq!(s.knots.len(), 8);
        assert_eq!(s.control_points.len(), 4);
        assert!((s.control_points[1].x - 5.0).abs() < 1e-6);
        assert!((s.control_points[1].y - 10.0).abs() < 1e-6);
    } else {
        panic!("Expected Spline edge");
    }
}

#[test]
fn hatch_polyline_edge_roundtrip() {
    let edge = BoundaryEdge::Polyline(PolylineEdge::new(
        vec![
            Vector2::new(0.0, 0.0),
            Vector2::new(100.0, 0.0),
            Vector2::new(100.0, 100.0),
            Vector2::new(0.0, 100.0),
        ],
        true,
    ));
    let mut flags = BoundaryPathFlags::new();
    flags.set_external(true);
    flags.set_polyline(true);
    let doc = build_hatch_doc(vec![edge], flags);
    let rt = dxf_roundtrip(doc);
    let path = extract_hatch_path(&rt);
    assert!(path.flags.is_polyline(), "polyline flag lost");
    assert_eq!(path.edges.len(), 1);
    if let BoundaryEdge::Polyline(p) = &path.edges[0] {
        assert_eq!(p.vertices.len(), 4);
        assert!(p.is_closed);
        assert!((p.vertices[0].x - 0.0).abs() < 1e-6);
        assert!((p.vertices[1].x - 100.0).abs() < 1e-6);
        assert!((p.vertices[2].y - 100.0).abs() < 1e-6);
    } else {
        panic!("Expected Polyline edge");
    }
}

// ═══════════════════════════════════════════════════════════════════════════
//  VPORT render mode (visual style) — DXF code 281 / DWG RC 281
// ═══════════════════════════════════════════════════════════════════════════

/// Distinct per-tile visual styles on duplicate `*Active` VPORT entries must
/// survive both DXF and DWG roundtrips.
#[test]
fn roundtrip_vport_render_mode() {
    use opencadcodec::entities::ViewportRenderMode as M;
    use opencadcodec::tables::VPort;

    let (mut doc, _) = build_rich_document(DxfVersion::AC1032);
    // Replace the vport table with two tiled *Active entries carrying
    // distinct visual styles (the model-tile scenario).
    doc.vports.clear();
    let mut a = VPort::new("*Active");
    a.view_height = 100.0;
    a.render_mode = M::FlatShaded;
    a.handle = doc.allocate_handle();
    let mut b = VPort::new("*Active");
    b.view_height = 200.0;
    b.render_mode = M::GouraudShadedWithEdges;
    b.handle = doc.allocate_handle();
    doc.vports.add_allow_duplicate(a);
    doc.vports.add_allow_duplicate(b);

    let modes = |d: &CadDocument| -> Vec<M> {
        d.vports
            .iter()
            .filter(|v| v.name == "*Active")
            .map(|v| v.render_mode)
            .collect()
    };

    let dxf = modes(&dxf_roundtrip(doc.clone()));
    assert!(dxf.contains(&M::FlatShaded), "DXF lost FlatShaded: {dxf:?}");
    assert!(
        dxf.contains(&M::GouraudShadedWithEdges),
        "DXF lost GouraudShadedWithEdges: {dxf:?}"
    );

    let dwg = modes(&dwg_roundtrip(&doc));
    assert!(dwg.contains(&M::FlatShaded), "DWG lost FlatShaded: {dwg:?}");
    assert!(
        dwg.contains(&M::GouraudShadedWithEdges),
        "DWG lost GouraudShadedWithEdges: {dwg:?}"
    );
}

// ═══════════════════════════════════════════════════════════════════════════
//  Annotative flag round-trip
//
//  Per the DXF/DWG standard the flag lives in different places per record:
//   • MLEADERSTYLE — native attribute (DXF group 296, DWG bit).
//   • STYLE / DIMSTYLE / TABLESTYLE — XDATA under the `AcadAnnotative`
//     application: `AnnotativeData { 1 <flag> }`.
// ═══════════════════════════════════════════════════════════════════════════

fn build_annotative_document() -> CadDocument {
    use opencadcodec::objects::{MultiLeaderStyle, ObjectType, TableStyle};
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);

    if let Some(s) = doc.text_styles.get_mut("Standard") {
        s.annotative = true;
    }
    if let Some(d) = doc.dim_styles.get_mut("Standard") {
        d.annotative = true;
    }

    let mut mls = MultiLeaderStyle::new("AnnoML");
    mls.handle = doc.allocate_handle();
    mls.is_annotative = true;
    doc.objects
        .insert(mls.handle, ObjectType::MultiLeaderStyle(mls));

    let mut tbs = TableStyle::new("AnnoTS");
    tbs.handle = doc.allocate_handle();
    tbs.annotative = true;
    doc.objects.insert(tbs.handle, ObjectType::TableStyle(tbs));

    doc
}

fn mleader_is_annotative(doc: &CadDocument) -> bool {
    use opencadcodec::objects::ObjectType;
    // Order-independent: the objects map is a HashMap, so a find_map here
    // raced between the default "Standard" style (not annotative) and the
    // test's annotative one (issue #51 class of bugs).
    doc.objects
        .values()
        .any(|o| matches!(o, ObjectType::MultiLeaderStyle(s) if s.is_annotative))
}

fn table_is_annotative(doc: &CadDocument) -> bool {
    use opencadcodec::objects::ObjectType;
    doc.objects
        .values()
        .any(|o| matches!(o, ObjectType::TableStyle(s) if s.annotative))
}

#[test]
fn dxf_roundtrip_annotative_styles() {
    let rt = dxf_roundtrip(build_annotative_document());
    assert!(
        rt.text_styles
            .get("Standard")
            .map(|s| s.annotative)
            .unwrap_or(false),
        "DXF: text style annotative lost"
    );
    assert!(
        rt.dim_styles
            .get("Standard")
            .map(|d| d.annotative)
            .unwrap_or(false),
        "DXF: dim style annotative lost"
    );
    assert!(
        mleader_is_annotative(&rt),
        "DXF: mleader style annotative lost"
    );
    assert!(table_is_annotative(&rt), "DXF: table style annotative lost");
}

#[test]
fn dwg_roundtrip_annotative_styles() {
    // MLEADERSTYLE: native DWG bit. STYLE/DIMSTYLE: AcadAnnotative EED.
    // (TABLESTYLE is not yet serialized to DWG — tracked separately.)
    let rt = dwg_roundtrip(&build_annotative_document());
    assert!(
        rt.text_styles
            .get("Standard")
            .map(|s| s.annotative)
            .unwrap_or(false),
        "DWG: text style annotative lost"
    );
    assert!(
        rt.dim_styles
            .get("Standard")
            .map(|d| d.annotative)
            .unwrap_or(false),
        "DWG: dim style annotative lost"
    );
    assert!(
        mleader_is_annotative(&rt),
        "DWG: mleader style annotative lost"
    );
}

#[test]
fn dxf_roundtrip_complex_linetype_shape() {
    use opencadcodec::tables::LineTypeComplexData;
    let mut doc = build_minimal_document(DxfVersion::AC1032, EntityType::Point(Point::new()));

    let mut lt = LineType::new("SHAPELT");
    let mut dash = LineTypeElement::dash(5.0);
    dash.complex = Some(LineTypeComplexData {
        content: LineTypeComplexContent::Shape { shape_number: 42 },
        style_handle: Handle::new(0x80),
        scale: 2.0,
        rotation: 30.0,
        absolute_rotation: false,
        offset: [1.0, 0.5],
    });
    let mut space = LineTypeElement::space(2.0);
    space.complex = Some(LineTypeComplexData::default());
    lt.elements.push(dash);
    lt.elements.push(space);
    lt.pattern_length = 7.0;

    doc.line_types.add(lt).ok();

    let rt = dxf_roundtrip(doc);
    let rt_lt = rt.line_types.get("SHAPELT").expect("linetype lost");
    assert!(rt_lt.is_complex());
    assert_eq!(rt_lt.elements.len(), 2);
    let c0 = rt_lt.elements[0].complex.as_ref().expect("complex lost");
    assert!(c0.is_shape());
    assert_eq!(c0.shape_number(), Some(42));
    assert!((c0.scale - 2.0).abs() < 1e-6);
    assert!((c0.rotation - 30.0).abs() < 1e-6);
    assert!(!c0.is_absolute_rotation());
}

#[test]
fn dxf_roundtrip_complex_linetype_text() {
    use opencadcodec::tables::LineTypeComplexData;
    let mut doc = build_minimal_document(DxfVersion::AC1032, EntityType::Point(Point::new()));

    let mut lt = LineType::new("TEXTLT");
    let mut dash = LineTypeElement::dash(3.0);
    dash.complex = Some(LineTypeComplexData {
        content: LineTypeComplexContent::Text {
            text: "X".to_string(),
        },
        style_handle: Handle::new(0x80),
        scale: 1.5,
        rotation: 45.0,
        absolute_rotation: true,
        offset: [0.0, 0.25],
    });
    lt.elements.push(dash);
    lt.pattern_length = 3.0;

    doc.line_types.add(lt).ok();

    let rt = dxf_roundtrip(doc);
    let rt_lt = rt.line_types.get("TEXTLT").expect("linetype lost");
    assert!(rt_lt.is_complex());
    let c0 = rt_lt.elements[0].complex.as_ref().expect("complex lost");
    assert!(c0.is_text());
    assert_eq!(c0.text(), Some("X"));
    assert!(c0.is_absolute_rotation());
}

#[test]
fn dwg_roundtrip_complex_linetype_shape() {
    use opencadcodec::tables::LineTypeComplexData;
    let mut doc = build_minimal_document(DxfVersion::AC1032, EntityType::Point(Point::new()));

    let mut lt = LineType::new("SHAPELT");
    // Assign a valid handle so the DWG writer can reference it correctly.
    // User-created linetypes with Handle::NULL may not survive DWG roundtrip
    // without additional handle pre-allocation logic.
    lt.handle = Handle::new(0xF0);
    let mut dash = LineTypeElement::dash(4.0);
    dash.complex = Some(LineTypeComplexData {
        content: LineTypeComplexContent::Shape { shape_number: 10 },
        style_handle: Handle::NULL,
        scale: 1.0,
        rotation: 0.0,
        absolute_rotation: false,
        offset: [0.0, 0.0],
    });
    lt.elements.push(dash);
    lt.pattern_length = 4.0;

    doc.line_types.add(lt).ok();

    let rt = dwg_roundtrip(&doc);
    let rt_lt = rt.line_types.get("SHAPELT").expect("linetype lost");
    assert!(rt_lt.is_complex());
    let c0 = rt_lt.elements[0].complex.as_ref().expect("complex lost");
    assert!(c0.is_shape());
    assert_eq!(c0.shape_number(), Some(10));
}

// ── DWG: structured XDATA (records) round-trip (issue 249) ─────────────
// A plugin attaches XDATA to an entity via `write_record`, which lands in
// `ExtendedData::records`. The DWG writer used to serialize only verbatim
// `raw_dwg_eed` and drop `records`, so the data vanished on the first save.
// These assert the values survive a full write → read cycle in both the
// R2007+ UTF-16 string branch and the pre-R2007 codepage branch.
fn xdata_record_survives_dwg_roundtrip(version: DxfVersion) {
    use opencadcodec::tables::AppId;
    use opencadcodec::xdata::{ExtendedDataRecord, XDataValue};

    let mut doc = CadDocument::with_version(version);
    let mut app = AppId::new("DEMO_SURVEY");
    app.handle = doc.allocate_handle();
    let _ = doc.app_ids.add(app);
    let h = doc
        .add_entity(EntityType::Point(Point::from_coords(5.0, 6.0, 0.0)))
        .expect("add point");

    let mut rec = ExtendedDataRecord::new("DEMO_SURVEY");
    rec.add_value(XDataValue::String("PNT-1".to_string()));
    rec.add_value(XDataValue::Integer16(7));
    rec.add_value(XDataValue::Integer32(123456));
    rec.add_value(XDataValue::Real(1.25));
    rec.add_value(XDataValue::Point3D(Vector3::new(9.0, 8.0, 7.0)));
    doc.get_entity_mut(h)
        .expect("entity")
        .common_mut()
        .extended_data
        .add_record(rec);

    let rt = dwg_roundtrip(&doc);
    let got = rt
        .entities()
        .find_map(|e| match e {
            EntityType::Point(_) => e.common().extended_data.get_record("DEMO_SURVEY"),
            _ => None,
        })
        .expect("record survived save+reopen");
    assert_eq!(
        got.values,
        vec![
            XDataValue::String("PNT-1".to_string()),
            XDataValue::Integer16(7),
            XDataValue::Integer32(123456),
            XDataValue::Real(1.25),
            XDataValue::Point3D(Vector3::new(9.0, 8.0, 7.0)),
        ],
        "XDATA values changed across DWG roundtrip ({version:?})"
    );
    // The application must stay registered so other CAD apps accept the EED.
    assert!(rt.app_ids.get("DEMO_SURVEY").is_some(), "APPID lost");
}

#[test]
fn xdata_record_survives_dwg_roundtrip_r2018() {
    xdata_record_survives_dwg_roundtrip(DxfVersion::AC1032);
}

#[test]
fn xdata_record_survives_dwg_roundtrip_r2004() {
    xdata_record_survives_dwg_roundtrip(DxfVersion::AC1018);
}

// ── DWG: MLINE open/closed flag ────────────────────────────────────────
//
// `Openclosed BS` (open 1 / closed 3) is DXF group 71 narrowed to
// `HAS_VERTICES = 1` and `CLOSED = 2`. The DWG reader parsed it into
// `MLineData.openclosed` but never copied it onto the entity, so a multiline
// came back with `MLine::new()`'s default `HAS_VERTICES` and every closed
// multiline silently opened (#99). The open direction is already exercised by
// the MLINE in `build_rich_document`, which the deep roundtrip tests compare
// field by field; this locks in both directions explicitly, because the bug was
// invisible for an open multiline.

/// Round-trip `mline` through DWG and return the recovered MLINE.
fn dwg_roundtrip_mline(version: DxfVersion, mline: MLine) -> MLine {
    let doc = build_minimal_document(version, EntityType::MLine(mline));
    let rt = dwg_roundtrip(&doc);
    let found = rt.entities().find_map(|e| match e {
        EntityType::MLine(m) => Some(m.clone()),
        _ => None,
    });
    found.expect("MLINE missing after DWG roundtrip")
}

#[test]
fn dwg_mline_closed_flag_roundtrips() {
    let corners = [
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(40.0, 0.0, 0.0),
        Vector3::new(40.0, 40.0, 0.0),
        Vector3::new(0.0, 40.0, 0.0),
    ];

    let closed = MLine::closed_from_points(&corners);
    assert_eq!(
        closed.flags.bits(),
        3,
        "a closed MLINE must be HAS_VERTICES | CLOSED before writing"
    );
    let rt = dwg_roundtrip_mline(DxfVersion::AC1032, closed);
    assert!(
        rt.flags.contains(MLineFlags::CLOSED),
        "closed MLINE came back open: flags = {:?}",
        rt.flags
    );
    assert!(
        rt.flags.contains(MLineFlags::HAS_VERTICES),
        "closed MLINE lost HAS_VERTICES: flags = {:?}",
        rt.flags
    );

    // The mirror case: reading the flag must not invent a closure either.
    let open = MLine::from_points(&corners);
    assert_eq!(open.flags.bits(), 1, "an open MLINE must be HAS_VERTICES");
    let rt = dwg_roundtrip_mline(DxfVersion::AC1032, open);
    assert!(
        !rt.flags.contains(MLineFlags::CLOSED),
        "open MLINE came back closed: flags = {:?}",
        rt.flags
    );
}

#[test]
fn dwg_mline_cap_suppression_bits_roundtrip() {
    let corners = [
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(40.0, 0.0, 0.0),
        Vector3::new(40.0, 40.0, 0.0),
        Vector3::new(0.0, 40.0, 0.0),
    ];
    for version in [DxfVersion::AC1018, DxfVersion::AC1032] {
        let mut open = MLine::from_points(&corners);
        open.suppress_start_caps();
        open.suppress_end_caps();
        assert_eq!(open.flags.bits(), 13, "authored flags");
        let rt = dwg_roundtrip_mline(version, open);
        assert_eq!(
            rt.flags.bits(),
            13,
            "{version:?}: cap suppression lost on a DWG write"
        );

        let mut closed = MLine::closed_from_points(&corners);
        closed.suppress_start_caps();
        assert_eq!(closed.flags.bits(), 7, "authored flags");
        let rt = dwg_roundtrip_mline(version, closed);
        assert_eq!(
            rt.flags.bits(),
            7,
            "{version:?}: closed MLINE lost its suppressed start cap"
        );
    }
}

// ═══════════════════════════════════════════════════════════════════════════
//  FILE EXCHANGE: header coverage, angles, non-finite values
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn dxf_header_angle_base_and_direction_round_trip() {
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    // ANGBASE is stored in radians; 45 degrees is pi/4.
    doc.header.angle_base = std::f64::consts::FRAC_PI_4;
    doc.header.angle_direction = 1;

    let text = String::from_utf8(DxfWriter::new(&doc).write_to_vec().unwrap()).unwrap();
    assert!(
        text.contains("$ANGBASE\r\n 50\r\n0.7853981633974483\r\n"),
        "{text}"
    );
    assert!(text.contains("$ANGDIR\r\n 70\r\n     1\r\n"), "{text}");

    let rt = dxf_roundtrip(doc);
    assert_eq!(rt.header.angle_base, std::f64::consts::FRAC_PI_4);
    assert_eq!(rt.header.angle_direction, 1);
}

/// Every HEADER variable the DXF reader understands gets a non-default value,
/// is written back, and reads back with the same value (exact f64). Variables
/// the writer deliberately omits are set here but left out of the comparison;
/// the writer carries the reason next to each skip.
#[test]
fn dxf_header_every_read_variable_survives_save_and_read() {
    use opencadcodec::document::HeaderVariables;

    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    let d = HeaderVariables::default();
    let h = &mut doc.header;
    h.required_versions = d.required_versions + 1;
    h.code_page = "ANSI_1251".to_string();
    h.last_saved_by = "T_last_saved_by".to_string();
    h.fingerprint_guid = "T_fingerprint_guid".to_string();
    h.version_guid = "T_version_guid".to_string();
    h.menu_name = "T_menu_name".to_string();
    h.project_name = "T_project_name".to_string();
    h.hyperlink_base = "T_hyperlink_base".to_string();
    h.stylesheet = "T_stylesheet".to_string();
    h.associate_dimensions = !d.associate_dimensions;
    h.update_dimensions_while_dragging = !d.update_dimensions_while_dragging;
    h.ortho_mode = !d.ortho_mode;
    h.fill_mode = !d.fill_mode;
    h.quick_text_mode = !d.quick_text_mode;
    h.mirror_text = !d.mirror_text;
    h.regen_mode = !d.regen_mode;
    h.limit_check = !d.limit_check;
    h.paper_space_limit_check = !d.paper_space_limit_check;
    h.polyline_linetype_generation = !d.polyline_linetype_generation;
    h.paper_space_linetype_scaling = !d.paper_space_linetype_scaling;
    h.show_model_space = !d.show_model_space;
    h.user_timer = !d.user_timer;
    h.world_view = !d.world_view;
    h.retain_xref_visibility = !d.retain_xref_visibility;
    h.display_silhouette = !d.display_silhouette;
    h.spline_frame = !d.spline_frame;
    h.delete_objects = !d.delete_objects;
    h.record_solid_history = !d.record_solid_history;
    h.show_solid_history = 1;
    h.blip_mode = !d.blip_mode;
    h.attribute_request = !d.attribute_request;
    h.attribute_dialog = !d.attribute_dialog;
    h.drag_mode = d.drag_mode + 33;
    h.linear_unit_format = d.linear_unit_format + 34;
    h.linear_unit_precision = d.linear_unit_precision + 35;
    h.angular_unit_format = d.angular_unit_format + 36;
    h.angular_unit_precision = d.angular_unit_precision + 37;
    h.insertion_units = d.insertion_units + 38;
    h.attribute_visibility = d.attribute_visibility + 39;
    h.point_display_mode = d.point_display_mode + 40;
    h.user_int1 = d.user_int1 + 41;
    h.user_int2 = d.user_int2 + 42;
    h.user_int3 = d.user_int3 + 43;
    h.user_int4 = d.user_int4 + 44;
    h.user_int5 = d.user_int5 + 45;
    h.coords_mode = d.coords_mode + 46;
    h.object_snap_mode = d.object_snap_mode + 47;
    h.pick_style = d.pick_style + 48;
    h.spline_type = d.spline_type + 49;
    h.spline_segments = d.spline_segments + 50;
    h.surface_u_density = d.surface_u_density + 51;
    h.surface_v_density = d.surface_v_density + 52;
    h.surface_type = d.surface_type + 53;
    h.surface_tab1 = d.surface_tab1 + 54;
    h.surface_tab2 = d.surface_tab2 + 55;
    h.shade_edge = d.shade_edge + 56;
    h.shade_diffuse = d.shade_diffuse + 57;
    h.max_active_viewports = d.max_active_viewports + 58;
    h.isolines = d.isolines + 59;
    h.multiline_justification = d.multiline_justification + 60;
    h.text_quality = d.text_quality + 61;
    h.sort_entities = d.sort_entities + 62;
    h.index_control = d.index_control + 63;
    h.hide_text = d.hide_text + 64;
    h.xclip_frame = 1;
    h.dwf_frame = 1;
    h.dgn_frame = 1;
    h.halo_gap = d.halo_gap + 68;
    h.obscured_color = d.obscured_color + 69;
    h.obscured_linetype = d.obscured_linetype + 70;
    h.intersection_display = d.intersection_display + 71;
    h.intersection_color = d.intersection_color + 72;
    h.dimension_associativity = d.dimension_associativity + 73;
    h.measurement = d.measurement + 74;
    h.proxy_graphics = d.proxy_graphics + 75;
    h.tree_depth = d.tree_depth + 76;
    h.linetype_scale = d.linetype_scale + 77.5;
    h.text_height = d.text_height + 78.5;
    h.trace_width = d.trace_width + 79.5;
    h.sketch_increment = d.sketch_increment + 80.5;
    h.sketch_type = 1;
    h.sketch_tolerance = d.sketch_tolerance + 82.5; // skipped by the writer: application state
    h.thickness = d.thickness + 83.5;
    h.point_display_size = d.point_display_size + 84.5;
    h.polyline_width = d.polyline_width + 85.5;
    h.current_entity_linetype_scale = d.current_entity_linetype_scale + 86.5;
    h.view_twist = d.view_twist + 87.5;
    h.fillet_radius = d.fillet_radius + 88.5;
    h.chamfer_distance_a = d.chamfer_distance_a + 89.5;
    h.chamfer_distance_b = d.chamfer_distance_b + 90.5;
    h.chamfer_length = d.chamfer_length + 91.5;
    h.chamfer_angle = d.chamfer_angle + 92.5;
    h.angle_base = d.angle_base + std::f64::consts::FRAC_PI_4;
    h.angle_direction = d.angle_direction + 94;
    h.elevation = d.elevation + 95.5;
    h.paper_elevation = d.paper_elevation + 96.5;
    h.facet_resolution = d.facet_resolution + 97.5;
    h.multiline_scale = d.multiline_scale + 98.5;
    h.user_real1 = d.user_real1 + 99.5;
    h.user_real2 = d.user_real2 + 100.5;
    h.user_real3 = d.user_real3 + 101.5;
    h.user_real4 = d.user_real4 + 102.5;
    h.user_real5 = d.user_real5 + 103.5;
    h.viewport_scale_factor = d.viewport_scale_factor + 104.5;
    h.current_annotation_scale = "T_current_annotation_scale".to_string(); // skipped by the writer (issue #51)
    h.annotation_scale_value = d.annotation_scale_value + 106.5; // skipped by the writer (issue #51)
    h.shadow_plane_location = d.shadow_plane_location + 107.5;
    h.loft_angle1 = d.loft_angle1 + 108.5;
    h.loft_angle2 = d.loft_angle2 + 109.5;
    h.loft_magnitude1 = d.loft_magnitude1 + 110.5;
    h.loft_magnitude2 = d.loft_magnitude2 + 111.5;
    h.loft_param = d.loft_param + 112;
    h.loft_normals = d.loft_normals + 113;
    h.latitude = d.latitude + 114.5;
    h.longitude = d.longitude + 115.5;
    h.north_direction = d.north_direction + 116.5;
    h.timezone = d.timezone + 117;
    h.steps_per_second = d.steps_per_second + 118.5;
    h.step_size = d.step_size + 119.5;
    h.lens_length = d.lens_length + 120.5;
    h.camera_height = d.camera_height + 121.5;
    h.camera_display = !d.camera_display;
    h.current_entity_color = Color::Index(3);
    h.current_line_weight = 50;
    h.current_plotstyle_type = d.current_plotstyle_type + 125;
    h.end_caps = d.end_caps + 126;
    h.join_style = d.join_style + 127;
    h.lineweight_display = !d.lineweight_display;
    h.xedit = !d.xedit;
    h.extended_names = !d.extended_names;
    h.plotstyle_mode = !d.plotstyle_mode;
    h.ole_startup = !d.ole_startup;
    h.dim_scale = d.dim_scale + 133.5;
    h.dim_arrow_size = d.dim_arrow_size + 134.5;
    h.dim_ext_line_offset = d.dim_ext_line_offset + 135.5;
    h.dim_line_increment = d.dim_line_increment + 136.5;
    h.dim_ext_line_extension = d.dim_ext_line_extension + 137.5;
    h.dim_rounding = d.dim_rounding + 138.5;
    h.dim_line_extension = d.dim_line_extension + 139.5;
    h.dim_tolerance_plus = d.dim_tolerance_plus + 140.5;
    h.dim_tolerance_minus = d.dim_tolerance_minus + 141.5;
    h.dim_text_height = d.dim_text_height + 142.5;
    h.dim_center_mark = d.dim_center_mark + 143.5;
    h.dim_tick_size = d.dim_tick_size + 144.5;
    h.dim_alt_scale = d.dim_alt_scale + 145.5;
    h.dim_linear_scale = d.dim_linear_scale + 146.5;
    h.dim_text_vertical_pos = d.dim_text_vertical_pos + 147.5;
    h.dim_tolerance_scale = d.dim_tolerance_scale + 148.5;
    h.dim_line_gap = d.dim_line_gap + 149.5;
    h.dim_alt_rounding = d.dim_alt_rounding + 150.5;
    h.dim_tolerance = !d.dim_tolerance;
    h.dim_limits = !d.dim_limits;
    h.dim_text_inside_horizontal = !d.dim_text_inside_horizontal;
    h.dim_text_outside_horizontal = !d.dim_text_outside_horizontal;
    h.dim_suppress_ext1 = !d.dim_suppress_ext1;
    h.dim_suppress_ext2 = !d.dim_suppress_ext2;
    h.dim_text_above = d.dim_text_above + 157;
    h.dim_zero_suppression = d.dim_zero_suppression + 158;
    h.dim_alt_zero_suppression = d.dim_alt_zero_suppression + 159;
    h.dim_alternate_units = !d.dim_alternate_units;
    h.dim_alt_decimal_places = d.dim_alt_decimal_places + 161;
    h.dim_force_line_inside = !d.dim_force_line_inside;
    h.dim_separate_arrows = !d.dim_separate_arrows;
    h.dim_force_text_inside = !d.dim_force_text_inside;
    h.dim_suppress_outside_ext = !d.dim_suppress_outside_ext;
    h.dim_line_color = Color::Index(3);
    h.dim_ext_line_color = Color::Index(3);
    h.dim_text_color = Color::Index(3);
    h.dim_angular_decimal_places = d.dim_angular_decimal_places + 169;
    h.dim_decimal_places = d.dim_decimal_places + 170;
    h.dim_tolerance_decimal_places = d.dim_tolerance_decimal_places + 171;
    h.dim_alt_units_format = d.dim_alt_units_format + 172;
    h.dim_alt_tolerance_decimal_places = d.dim_alt_tolerance_decimal_places + 173;
    h.dim_angular_units = d.dim_angular_units + 174;
    h.dim_fraction_format = d.dim_fraction_format + 175;
    h.dim_linear_unit_format = d.dim_linear_unit_format + 176;
    h.dim_decimal_separator = ',';
    h.dim_text_movement = d.dim_text_movement + 178;
    h.dim_horizontal_justification = d.dim_horizontal_justification + 179;
    h.dim_suppress_line1 = !d.dim_suppress_line1;
    h.dim_suppress_line2 = !d.dim_suppress_line2;
    h.dim_tolerance_justification = d.dim_tolerance_justification + 182;
    h.dim_tolerance_zero_suppression = d.dim_tolerance_zero_suppression + 183;
    h.dim_alt_tolerance_zero_suppression = d.dim_alt_tolerance_zero_suppression + 184;
    h.dim_alt_tolerance_zero_tight = d.dim_alt_tolerance_zero_tight + 185;
    h.dim_fit = d.dim_fit + 186;
    h.dim_user_positioned_text = !d.dim_user_positioned_text;
    h.dim_post = "T_dim_post".to_string();
    h.dim_alt_post = "T_dim_alt_post".to_string();
    h.dim_arrow_block = "T_dim_arrow_block".to_string();
    h.dim_arrow_block1 = "T_dim_arrow_block1".to_string();
    h.dim_arrow_block2 = "T_dim_arrow_block2".to_string();
    h.dim_leader_arrow_block = "T_dim_leader_arrow_block".to_string();
    h.dim_line_weight = d.dim_line_weight + 194;
    h.dim_ext_line_weight = d.dim_ext_line_weight + 195;
    h.current_layer_name = "T_current_layer_name".to_string();
    h.current_linetype_name = "T_current_linetype_name".to_string();
    h.current_text_style_name = "T_current_text_style_name".to_string();
    h.current_dimstyle_name = "T_current_dimstyle_name".to_string();
    h.multiline_style = "T_multiline_style".to_string();
    h.current_table_style_name = "T_current_table_style_name".to_string();
    h.current_mleader_style_name = "T_current_mleader_style_name".to_string();
    h.ucs_base = "T_ucs_base".to_string();
    h.model_space_ucs_name = "T_model_space_ucs_name".to_string();
    h.paper_space_ucs_name = "T_paper_space_ucs_name".to_string();
    h.ucs_ortho_view = d.ucs_ortho_view + 206;
    h.paper_ucs_ortho_view = d.paper_ucs_ortho_view + 207;
    h.create_date_julian = d.create_date_julian + 208.5;
    h.universal_create_date_julian = d.universal_create_date_julian + 209.5;
    h.update_date_julian = d.update_date_julian + 210.5;
    h.universal_update_date_julian = d.universal_update_date_julian + 211.5;
    h.total_editing_time = d.total_editing_time + 212.5;
    h.user_elapsed_time = d.user_elapsed_time + 213.5;
    h.model_space_insertion_base = Vector3::new(214.5, -214.25, 214.75);
    h.model_space_extents_min = Vector3::new(215.5, -215.25, 215.75);
    h.model_space_extents_max = Vector3::new(216.5, -216.25, 216.75);
    h.model_space_limits_min = Vector2::new(217.5, -217.25);
    h.model_space_limits_max = Vector2::new(218.5, -218.25);
    h.paper_space_insertion_base = Vector3::new(219.5, -219.25, 219.75);
    h.paper_space_extents_min = Vector3::new(220.5, -220.25, 220.75);
    h.paper_space_extents_max = Vector3::new(221.5, -221.25, 221.75);
    h.paper_space_limits_min = Vector2::new(222.5, -222.25);
    h.paper_space_limits_max = Vector2::new(223.5, -223.25);
    h.model_space_ucs_origin = Vector3::new(224.5, -224.25, 224.75);
    h.model_space_ucs_x_axis = Vector3::new(225.5, -225.25, 225.75);
    h.model_space_ucs_y_axis = Vector3::new(226.5, -226.25, 226.75);
    h.paper_space_ucs_origin = Vector3::new(227.5, -227.25, 227.75);
    h.paper_space_ucs_x_axis = Vector3::new(228.5, -228.25, 228.75);
    h.paper_space_ucs_y_axis = Vector3::new(229.5, -229.25, 229.75);
    let expected = doc.header.clone();
    let read_back = dxf_roundtrip(doc).header;

    let mut mismatches = Vec::new();
    macro_rules! compare_fields {
        ($($field:ident),* $(,)?) => {
            $(
                if expected.$field != read_back.$field {
                    mismatches.push(format!(
                        "{}: wrote {:?}, read {:?}",
                        stringify!($field),
                        expected.$field,
                        read_back.$field
                    ));
                }
            )*
        };
    }
    compare_fields!(
        required_versions,                  // $REQUIREDVERSIONS
        code_page,                          // $DWGCODEPAGE
        last_saved_by,                      // $LASTSAVEDBY
        fingerprint_guid,                   // $FINGERPRINTGUID
        version_guid,                       // $VERSIONGUID
        menu_name,                          // $MENU
        project_name,                       // $PROJECTNAME
        hyperlink_base,                     // $HYPERLINKBASE
        stylesheet,                         // $STYLESHEET
        associate_dimensions,               // $DIMASO
        update_dimensions_while_dragging,   // $DIMSHO
        ortho_mode,                         // $ORTHOMODE
        fill_mode,                          // $FILLMODE
        quick_text_mode,                    // $QTEXTMODE
        mirror_text,                        // $MIRRTEXT
        regen_mode,                         // $REGENMODE
        limit_check,                        // $LIMCHECK
        paper_space_limit_check,            // $PLIMCHECK
        polyline_linetype_generation,       // $PLINEGEN
        paper_space_linetype_scaling,       // $PSLTSCALE
        show_model_space,                   // $TILEMODE
        user_timer,                         // $USRTIMER
        world_view,                         // $WORLDVIEW
        retain_xref_visibility,             // $VISRETAIN
        display_silhouette,                 // $DISPSILH
        spline_frame,                       // $SPLFRAME
        delete_objects,                     // $DELOBJ
        record_solid_history,               // $SOLIDHIST
        show_solid_history,                 // $SHOWHIST
        blip_mode,                          // $BLIPMODE
        attribute_request,                  // $ATTREQ
        attribute_dialog,                   // $ATTDIA
        drag_mode,                          // $DRAGMODE
        linear_unit_format,                 // $LUNITS
        linear_unit_precision,              // $LUPREC
        angular_unit_format,                // $AUNITS
        angular_unit_precision,             // $AUPREC
        insertion_units,                    // $INSUNITS
        attribute_visibility,               // $ATTMODE
        point_display_mode,                 // $PDMODE
        user_int1,                          // $USERI1
        user_int2,                          // $USERI2
        user_int3,                          // $USERI3
        user_int4,                          // $USERI4
        user_int5,                          // $USERI5
        coords_mode,                        // $COORDS
        object_snap_mode,                   // $OSMODE
        pick_style,                         // $PICKSTYLE
        spline_type,                        // $SPLINETYPE
        spline_segments,                    // $SPLINESEGS
        surface_u_density,                  // $SURFU
        surface_v_density,                  // $SURFV
        surface_type,                       // $SURFTYPE
        surface_tab1,                       // $SURFTAB1
        surface_tab2,                       // $SURFTAB2
        shade_edge,                         // $SHADEDGE
        shade_diffuse,                      // $SHADEDIF
        max_active_viewports,               // $MAXACTVP
        isolines,                           // $ISOLINES
        multiline_justification,            // $CMLJUST
        text_quality,                       // $TEXTQLTY
        sort_entities,                      // $SORTENTS
        index_control,                      // $INDEXCTL
        hide_text,                          // $HIDETEXT
        xclip_frame,                        // $XCLIPFRAME
        dwf_frame,                          // $DWFFRAME
        dgn_frame,                          // $DGNFRAME
        halo_gap,                           // $HALOGAP
        obscured_color,                     // $OBSCOLOR
        obscured_linetype,                  // $OBSLTYPE
        intersection_display,               // $INTERSECTIONDISPLAY
        intersection_color,                 // $INTERSECTIONCOLOR
        dimension_associativity,            // $DIMASSOC
        measurement,                        // $MEASUREMENT
        proxy_graphics,                     // $PROXYGRAPHICS
        tree_depth,                         // $TREEDEPTH
        linetype_scale,                     // $LTSCALE
        text_height,                        // $TEXTSIZE
        trace_width,                        // $TRACEWID
        sketch_increment,                   // $SKETCHINC
        sketch_type,                        // $SKPOLY
        thickness,                          // $THICKNESS
        point_display_size,                 // $PDSIZE
        polyline_width,                     // $PLINEWID
        current_entity_linetype_scale,      // $CELTSCALE
        view_twist,                         // $VIEWTWIST
        fillet_radius,                      // $FILLETRAD
        chamfer_distance_a,                 // $CHAMFERA
        chamfer_distance_b,                 // $CHAMFERB
        chamfer_length,                     // $CHAMFERC
        chamfer_angle,                      // $CHAMFERD
        angle_base,                         // $ANGBASE
        angle_direction,                    // $ANGDIR
        elevation,                          // $ELEVATION
        paper_elevation,                    // $PELEVATION
        facet_resolution,                   // $FACETRES
        multiline_scale,                    // $CMLSCALE
        user_real1,                         // $USERR1
        user_real2,                         // $USERR2
        user_real3,                         // $USERR3
        user_real4,                         // $USERR4
        user_real5,                         // $USERR5
        viewport_scale_factor,              // $PSVPSCALE
        shadow_plane_location,              // $SHADOWPLANELOCATION
        loft_angle1,                        // $LOFTANG1
        loft_angle2,                        // $LOFTANG2
        loft_magnitude1,                    // $LOFTMAG1
        loft_magnitude2,                    // $LOFTMAG2
        loft_param,                         // $LOFTPARAM
        loft_normals,                       // $LOFTNORMALS
        latitude,                           // $LATITUDE
        longitude,                          // $LONGITUDE
        north_direction,                    // $NORTHDIRECTION
        timezone,                           // $TIMEZONE
        steps_per_second,                   // $STEPSPERSEC
        step_size,                          // $STEPSIZE
        lens_length,                        // $LENSLENGTH
        camera_height,                      // $CAMERAHEIGHT
        camera_display,                     // $CAMERADISPLAY
        current_entity_color,               // $CECOLOR
        current_line_weight,                // $CELWEIGHT
        current_plotstyle_type,             // $CEPSNTYPE
        end_caps,                           // $ENDCAPS
        join_style,                         // $JOINSTYLE
        lineweight_display,                 // $LWDISPLAY
        xedit,                              // $XEDIT
        extended_names,                     // $EXTNAMES
        plotstyle_mode,                     // $PSTYLEMODE
        ole_startup,                        // $OLESTARTUP
        dim_scale,                          // $DIMSCALE
        dim_arrow_size,                     // $DIMASZ
        dim_ext_line_offset,                // $DIMEXO
        dim_line_increment,                 // $DIMDLI
        dim_ext_line_extension,             // $DIMEXE
        dim_rounding,                       // $DIMRND
        dim_line_extension,                 // $DIMDLE
        dim_tolerance_plus,                 // $DIMTP
        dim_tolerance_minus,                // $DIMTM
        dim_text_height,                    // $DIMTXT
        dim_center_mark,                    // $DIMCEN
        dim_tick_size,                      // $DIMTSZ
        dim_alt_scale,                      // $DIMALTF
        dim_linear_scale,                   // $DIMLFAC
        dim_text_vertical_pos,              // $DIMTVP
        dim_tolerance_scale,                // $DIMTFAC
        dim_line_gap,                       // $DIMGAP
        dim_alt_rounding,                   // $DIMALTRND
        dim_tolerance,                      // $DIMTOL
        dim_limits,                         // $DIMLIM
        dim_text_inside_horizontal,         // $DIMTIH
        dim_text_outside_horizontal,        // $DIMTOH
        dim_suppress_ext1,                  // $DIMSE1
        dim_suppress_ext2,                  // $DIMSE2
        dim_text_above,                     // $DIMTAD
        dim_zero_suppression,               // $DIMZIN
        dim_alt_zero_suppression,           // $DIMAZIN
        dim_alternate_units,                // $DIMALT
        dim_alt_decimal_places,             // $DIMALTD
        dim_force_line_inside,              // $DIMTOFL
        dim_separate_arrows,                // $DIMSAH
        dim_force_text_inside,              // $DIMTIX
        dim_suppress_outside_ext,           // $DIMSOXD
        dim_line_color,                     // $DIMCLRD
        dim_ext_line_color,                 // $DIMCLRE
        dim_text_color,                     // $DIMCLRT
        dim_angular_decimal_places,         // $DIMADEC
        dim_decimal_places,                 // $DIMDEC
        dim_tolerance_decimal_places,       // $DIMTDEC
        dim_alt_units_format,               // $DIMALTU
        dim_alt_tolerance_decimal_places,   // $DIMALTTD
        dim_angular_units,                  // $DIMAUNIT
        dim_fraction_format,                // $DIMFRAC
        dim_linear_unit_format,             // $DIMLUNIT
        dim_decimal_separator,              // $DIMDSEP
        dim_text_movement,                  // $DIMTMOVE
        dim_horizontal_justification,       // $DIMJUST
        dim_suppress_line1,                 // $DIMSD1
        dim_suppress_line2,                 // $DIMSD2
        dim_tolerance_justification,        // $DIMTOLJ
        dim_tolerance_zero_suppression,     // $DIMTZIN
        dim_alt_tolerance_zero_suppression, // $DIMALTZ
        dim_alt_tolerance_zero_tight,       // $DIMALTTZ
        dim_fit,                            // $DIMATFIT
        dim_user_positioned_text,           // $DIMUPT
        dim_post,                           // $DIMPOST
        dim_alt_post,                       // $DIMAPOST
        dim_arrow_block,                    // $DIMBLK
        dim_arrow_block1,                   // $DIMBLK1
        dim_arrow_block2,                   // $DIMBLK2
        dim_leader_arrow_block,             // $DIMLDRBLK
        dim_line_weight,                    // $DIMLWD
        dim_ext_line_weight,                // $DIMLWE
        current_layer_name,                 // $CLAYER
        current_linetype_name,              // $CELTYPE
        current_text_style_name,            // $TEXTSTYLE
        current_dimstyle_name,              // $DIMSTYLE
        multiline_style,                    // $CMLSTYLE
        current_table_style_name,           // $CTABLESTYLE
        current_mleader_style_name,         // $CMLEADERSTYLE
        ucs_base,                           // $UCSBASE
        model_space_ucs_name,               // $UCSNAME
        paper_space_ucs_name,               // $PUCSNAME
        ucs_ortho_view,                     // $UCSORTHOVIEW
        paper_ucs_ortho_view,               // $PUCSORTHOVIEW
        create_date_julian,                 // $TDCREATE
        universal_create_date_julian,       // $TDUCREATE
        update_date_julian,                 // $TDUPDATE
        universal_update_date_julian,       // $TDUUPDATE
        total_editing_time,                 // $TDINDWG
        user_elapsed_time,                  // $TDUSRTIMER
        model_space_insertion_base,         // $INSBASE
        model_space_extents_min,            // $EXTMIN
        model_space_extents_max,            // $EXTMAX
        model_space_limits_min,             // $LIMMIN
        model_space_limits_max,             // $LIMMAX
        paper_space_insertion_base,         // $PINSBASE
        paper_space_extents_min,            // $PEXTMIN
        paper_space_extents_max,            // $PEXTMAX
        paper_space_limits_min,             // $PLIMMIN
        paper_space_limits_max,             // $PLIMMAX
        model_space_ucs_origin,             // $UCSORG
        model_space_ucs_x_axis,             // $UCSXDIR
        model_space_ucs_y_axis,             // $UCSYDIR
        paper_space_ucs_origin,             // $PUCSORG
        paper_space_ucs_x_axis,             // $PUCSXDIR
        paper_space_ucs_y_axis,             // $PUCSYDIR
    );
    assert!(
        mismatches.is_empty(),
        "header variables changed by DXF save/read:\n{}",
        mismatches.join("\n")
    );
}

/// DXF cannot store NaN or infinity. The save must fail naming the group code
/// and the entity (or header variable) that holds the value, rather than
/// writing 0.0 in its place. The in-memory document is left as it was.
#[test]
fn dxf_save_refuses_non_finite_values_and_names_the_owner() {
    for binary in [false, true] {
        let mut doc = CadDocument::with_version(DxfVersion::AC1032);
        let mut line = Line::from_coords(0.0, 0.0, 0.0, 10.0, 10.0, 0.0);
        line.end.y = f64::NAN;
        let handle = doc.add_entity(EntityType::Line(line)).unwrap();
        let writer = if binary {
            DxfWriter::new_binary(&doc)
        } else {
            DxfWriter::new(&doc)
        };
        let error = writer
            .write_to_vec()
            .expect_err("a NaN endpoint must not be saved")
            .to_string();
        assert!(error.contains("group code 21"), "binary={binary}: {error}");
        assert!(
            error.contains(&format!("LINE entity handle {:X}", handle.value())),
            "binary={binary}: {error}"
        );

        let EntityType::Line(stored) = doc.entities().next().unwrap() else {
            panic!("expected the LINE");
        };
        assert!(stored.end.y.is_nan(), "the document must not be changed");
    }

    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    doc.header.linetype_scale = f64::INFINITY;
    let error = DxfWriter::new(&doc)
        .write_to_vec()
        .expect_err("an infinite header value must not be saved")
        .to_string();
    assert!(error.contains("group code 40"), "{error}");
    assert!(error.contains("$LTSCALE"), "{error}");
}

/// A spline with a non-unity weight is rational even when its rational flag is
/// clear: the weights must be written and the flag must follow them, in DXF and
/// DWG alike. A spline whose weights are all 1 stays non-rational.
#[test]
fn spline_non_unity_weights_round_trip_and_set_rational() {
    let points = vec![
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(10.0, 20.0, 0.0),
        Vector3::new(30.0, 20.0, 0.0),
        Vector3::new(40.0, 0.0, 0.0),
    ];
    let weights = vec![1.0, 0.5, 2.0, 1.0];

    let mut spline = Spline::from_control_points(3, points.clone());
    spline.weights = weights.clone();
    assert!(!spline.flags.rational, "the spline must start non-rational");

    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    doc.add_entity(EntityType::Spline(spline)).unwrap();

    let check = |rt: &CadDocument, label: &str| {
        let EntityType::Spline(s) = rt.entities().next().unwrap() else {
            panic!("{label}: expected a spline");
        };
        assert!(s.flags.rational, "{label}: rational flag not set");
        assert_eq!(s.weights, weights, "{label}: weights changed");
        assert_eq!(s.control_points, points, "{label}: control points changed");
    };
    check(&dxf_roundtrip(doc.clone()), "DXF");
    check(&dwg_roundtrip(&doc), "DWG");

    let mut plain = Spline::from_control_points(3, points.clone());
    plain.weights = vec![1.0; 4];
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    doc.add_entity(EntityType::Spline(plain)).unwrap();
    let rt = dxf_roundtrip(doc.clone());
    let EntityType::Spline(s) = rt.entities().next().unwrap() else {
        panic!("expected a spline");
    };
    assert!(
        !s.flags.rational,
        "unit weights must not make a spline rational"
    );
    let rt = dwg_roundtrip(&doc);
    let EntityType::Spline(s) = rt.entities().next().unwrap() else {
        panic!("expected a spline");
    };
    assert!(
        !s.flags.rational,
        "DWG: unit weights must not make a spline rational"
    );
}

/// A boundary handle that names no entity in the saved file is dropped on save.
/// The other handles of the hatch stay; the association flag is cleared only
/// when no boundary handle remains. Checked for HATCH and MPOLYGON in DXF and
/// for HATCH in DWG.
#[test]
fn hatch_dangling_boundary_handle_is_dropped_per_handle() {
    let dangling = Handle::new(0xDEAD_0001);

    let hatch_with_boundaries = |doc: &mut CadDocument, handles: Vec<Handle>, mpolygon: bool| {
        let mut hatch = Hatch::solid();
        hatch.is_mpolygon = mpolygon;
        hatch.is_associative = true;
        let mut path = BoundaryPath::with_flags(BoundaryPathFlags::EXTERNAL);
        path.edges.push(BoundaryEdge::Line(LineEdge {
            start: Vector2::new(0.0, 0.0),
            end: Vector2::new(10.0, 0.0),
        }));
        path.boundary_handles = handles;
        hatch.add_path(path);
        doc.add_entity(EntityType::Hatch(hatch)).unwrap();
    };

    let check = |rt: &CadDocument, expected: &[Handle], label: &str| {
        let hatch = rt
            .entities()
            .find_map(|entity| match entity {
                EntityType::Hatch(hatch) => Some(hatch),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{label}: no hatch read back"));
        let kept: Vec<Handle> = hatch
            .paths
            .iter()
            .flat_map(|p| p.boundary_handles.clone())
            .collect();
        assert_eq!(kept, expected, "{label}: boundary handles");
        assert_eq!(
            hatch.is_associative,
            !expected.is_empty(),
            "{label}: association flag"
        );
    };

    for mpolygon in [false, true] {
        let label = if mpolygon { "MPOLYGON" } else { "HATCH" };

        // One live boundary and one dangling handle: the live one is kept.
        let mut doc = CadDocument::with_version(DxfVersion::AC1032);
        let line = doc
            .add_entity(EntityType::Line(Line::from_coords(
                0.0, 0.0, 0.0, 10.0, 0.0, 0.0,
            )))
            .unwrap();
        hatch_with_boundaries(&mut doc, vec![line, dangling], mpolygon);
        check(
            &dxf_roundtrip(doc.clone()),
            &[line],
            &format!("DXF {label} mixed"),
        );

        // Only a dangling handle: nothing remains, so the association is cleared.
        let mut doc = CadDocument::with_version(DxfVersion::AC1032);
        doc.add_entity(EntityType::Line(Line::from_coords(
            0.0, 0.0, 0.0, 10.0, 0.0, 0.0,
        )))
        .unwrap();
        hatch_with_boundaries(&mut doc, vec![dangling], mpolygon);
        check(
            &dxf_roundtrip(doc),
            &[],
            &format!("DXF {label} dangling only"),
        );
    }

    // DWG HATCH: the same per-handle rule.
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    let line = doc
        .add_entity(EntityType::Line(Line::from_coords(
            0.0, 0.0, 0.0, 10.0, 0.0, 0.0,
        )))
        .unwrap();
    hatch_with_boundaries(&mut doc, vec![line, dangling], false);
    check(&dwg_roundtrip(&doc), &[line], "DWG HATCH mixed");

    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    doc.add_entity(EntityType::Line(Line::from_coords(
        0.0, 0.0, 0.0, 10.0, 0.0, 0.0,
    )))
    .unwrap();
    hatch_with_boundaries(&mut doc, vec![dangling], false);
    check(&dwg_roundtrip(&doc), &[], "DWG HATCH dangling only");
}

// ── Exact round trips of the core entity set (DXF ASCII, DXF binary, DWG) ──

/// Entity equality for round-trip checks: the drawing data must match exactly,
/// f64 bits included. Bookkeeping that a save may renumber (handles, owners,
/// reactors, the DWG source-bytes cache) is normalized away on both sides.
fn assert_entity_matches(label: &str, expected: &EntityType, actual: &EntityType) {
    let mut expected = expected.clone();
    let mut actual = actual.clone();
    normalize_entity_common(expected.common_mut());
    normalize_entity_common(actual.common_mut());
    // These fields are the file's own encoding of values compared elsewhere
    // (spline flag words and DWG fit/control scenario; the MText x-axis that
    // DWG stores beside the rotation, checked by its own test). A save derives
    // them, so they are not compared here.
    for entity in [&mut expected, &mut actual] {
        match entity {
            EntityType::Spline(spline) => {
                spline.dxf_flags = 0;
                spline.dwg_flags1 = 0;
                spline.dwg_scenario = None;
            }
            EntityType::MText(mtext) => mtext.dwg_x_direction = None,
            // A save gives a polyline's VERTEX and SEQEND handles that the drawing
            // did not set; the save's own allocation is checked by dxf_polyline_child_handles.
            EntityType::Polyline2D(polyline) => {
                for vertex in polyline.vertices.iter_mut() {
                    vertex.handle = Handle::NULL;
                }
                polyline.seqend_handle = None;
            }
            _ => {}
        }
    }
    assert_eq!(actual, expected, "{label}: entity changed on save/read");
}

/// Saves `doc` as ASCII DXF, binary DXF and DWG and checks that the one entity
/// of type `kind` in `doc` reopens exactly in each format.
fn assert_entity_round_trips_exactly(doc: &CadDocument, kind: &str) {
    let expected = doc
        .entities()
        .find(|entity| entity_variant_name(entity) == kind)
        .unwrap_or_else(|| panic!("{kind}: not in the document"))
        .clone();
    let reopened = [
        ("DXF", dxf_roundtrip(doc.clone())),
        ("binary DXF", binary_dxf_roundtrip(doc.clone())),
        ("DWG", dwg_roundtrip(doc)),
    ];
    for (format, rt) in &reopened {
        let found: Vec<&EntityType> = rt
            .entities()
            .filter(|entity| entity_variant_name(entity) == kind)
            .collect();
        assert_eq!(found.len(), 1, "{kind} {format}: expected one {kind} back");
        assert_entity_matches(&format!("{kind} {format}"), &expected, found[0]);
    }
}

fn single_entity_doc(entity: EntityType) -> CadDocument {
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    doc.add_entity(entity).unwrap();
    doc
}

#[test]
fn line_arc_circle_ellipse_round_trip_exactly() {
    let line = Line::from_coords(0.1, 0.2, 0.0, 12.345678901234567, -3.5, 0.0);
    assert_entity_round_trips_exactly(&single_entity_doc(EntityType::Line(line)), "Line");

    let arc = Arc::from_coords(1.1, -2.2, 0.3, 3.333_333_333_333_333_5, 0.1, 4.2);
    assert_entity_round_trips_exactly(&single_entity_doc(EntityType::Arc(arc)), "Arc");

    let circle = Circle::from_coords(-7.25, 9.125, 0.0, 2.000_000_000_000_000_4);
    assert_entity_round_trips_exactly(&single_entity_doc(EntityType::Circle(circle)), "Circle");

    let mut ellipse = Ellipse::from_center_axes(
        Vector3::new(4.0, 5.0, 0.0),
        Vector3::new(7.7, 1.1, 0.0),
        0.37,
    );
    ellipse.start_parameter = 0.2;
    ellipse.end_parameter = 5.1;
    assert_entity_round_trips_exactly(&single_entity_doc(EntityType::Ellipse(ellipse)), "Ellipse");
}

#[test]
fn lwpolyline_bulge_and_widths_round_trip_exactly() {
    // Per-vertex bulge and start/end widths.
    let mut open = LwPolyline::new();
    for (x, y, bulge, start, end) in [
        (0.0, 0.0, 0.5, 0.25, 0.5),
        (10.0, 0.0, 0.0, 0.0, 0.0),
        (10.0, 10.0, -0.3, 1.0, 0.75),
    ] {
        let mut vertex = LwVertex::new(Vector2::new(x, y));
        vertex.bulge = bulge;
        vertex.start_width = start;
        vertex.end_width = end;
        open.add_vertex(vertex);
    }
    assert_entity_round_trips_exactly(
        &single_entity_doc(EntityType::LwPolyline(open)),
        "LwPolyline",
    );

    // A closed polyline with one constant width.
    let mut closed = LwPolyline::from_points(vec![
        Vector2::new(0.0, 0.0),
        Vector2::new(5.0, 0.0),
        Vector2::new(5.0, 5.0),
        Vector2::new(0.0, 5.0),
    ]);
    closed.is_closed = true;
    closed.constant_width = 0.75;
    assert_entity_round_trips_exactly(
        &single_entity_doc(EntityType::LwPolyline(closed)),
        "LwPolyline",
    );
}

#[test]
fn polyline2d_bulge_and_widths_round_trip_exactly() {
    let vertices = [(0.0, 0.0, 0.4), (8.0, 0.0, 0.0), (8.0, 6.0, -0.2)];
    let with_vertices = |polyline: &mut Polyline2D| {
        for (x, y, bulge) in vertices {
            let mut vertex = Vertex2D::new(Vector3::new(x, y, 0.0));
            vertex.bulge = bulge;
            vertex.start_width = 0.1;
            vertex.end_width = 0.2;
            polyline.add_vertex(vertex);
        }
    };

    // The POLYLINE/VERTEX form (R13): every field comes back exactly. The
    // polyline-level default width is zero here: when vertices carry their own
    // widths the reader bakes them per vertex and drops the default (it would
    // otherwise bleed onto zero-width segments).
    let mut legacy = Polyline2D::new();
    with_vertices(&mut legacy);
    let mut doc = CadDocument::with_version(DxfVersion::AC1012);
    doc.add_entity(EntityType::Polyline2D(legacy)).unwrap();
    let expected = doc.entities().next().unwrap().clone();
    assert_entity_matches(
        "Polyline2D R13 DXF",
        &expected,
        dxf_roundtrip(doc.clone()).entities().next().unwrap(),
    );
    assert_entity_matches(
        "Polyline2D R13 binary DXF",
        &expected,
        binary_dxf_roundtrip(doc).entities().next().unwrap(),
    );

    // From R2000 a heavy 2D polyline stays POLYLINE, as AutoCAD writes it, and
    // every field comes back exactly as in the R13 form.
    let mut plain = Polyline2D::new();
    with_vertices(&mut plain);
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    doc.add_entity(EntityType::Polyline2D(plain.clone()))
        .unwrap();
    let expected = doc.entities().next().unwrap().clone();
    assert_entity_matches(
        "Polyline2D R2000 DXF",
        &expected,
        dxf_roundtrip(doc.clone()).entities().next().unwrap(),
    );

    // DWG keeps the POLYLINE_2D entity itself.
    let expected = doc.entities().next().unwrap().clone();
    assert_entity_matches(
        "Polyline2D DWG",
        &expected,
        dwg_roundtrip(&doc).entities().next().unwrap(),
    );
}

#[test]
fn spline_fit_control_and_rational_round_trip_exactly() {
    let mut fit = Spline::from_fit_points(vec![
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(3.3, 4.4, 0.0),
        Vector3::new(9.9, 1.1, 0.0),
    ]);
    fit.fit_tolerance = 0.000_5;
    fit.begin_tangent = Vector3::new(1.0, 0.5, 0.0);
    fit.end_tangent = Vector3::new(-1.0, 0.25, 0.0);
    assert_entity_round_trips_exactly(&single_entity_doc(EntityType::Spline(fit)), "Spline");

    let points = vec![
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(10.0, 20.0, 0.0),
        Vector3::new(30.0, 20.0, 0.0),
        Vector3::new(40.0, 0.0, 0.0),
    ];
    let control = Spline::from_control_points(3, points.clone());
    assert_entity_round_trips_exactly(&single_entity_doc(EntityType::Spline(control)), "Spline");

    // An authored rational spline (the flag set). A spline whose flag is clear
    // but whose weights differ from 1 is covered by spline_non_unity_weights_*.
    let mut rational = Spline::from_control_points(3, points);
    rational.weights = vec![1.0, 0.5, 2.0, 1.0];
    rational.flags.rational = true;
    assert_entity_round_trips_exactly(&single_entity_doc(EntityType::Spline(rational)), "Spline");
}

#[test]
fn hatch_outer_hole_and_associativity_round_trip_exactly() {
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    let outer_line = doc
        .add_entity(EntityType::Line(Line::from_coords(
            0.0, 0.0, 0.0, 10.0, 0.0, 0.0,
        )))
        .unwrap();
    let hole_line = doc
        .add_entity(EntityType::Line(Line::from_coords(
            3.0, 3.0, 0.0, 7.0, 3.0, 0.0,
        )))
        .unwrap();

    let line_edge = |a: (f64, f64), b: (f64, f64)| {
        BoundaryEdge::Line(LineEdge {
            start: Vector2::new(a.0, a.1),
            end: Vector2::new(b.0, b.1),
        })
    };
    let mut hatch = Hatch::solid();
    hatch.is_associative = true;
    hatch.seed_points.push(Vector2::new(5.0, 1.0));

    let mut outer = BoundaryPath::with_flags(BoundaryPathFlags::EXTERNAL);
    outer.edges = vec![
        line_edge((0.0, 0.0), (10.0, 0.0)),
        line_edge((10.0, 0.0), (10.0, 10.0)),
        line_edge((10.0, 10.0), (0.0, 10.0)),
        line_edge((0.0, 10.0), (0.0, 0.0)),
    ];
    outer.boundary_handles = vec![outer_line];
    hatch.add_path(outer);

    let mut hole = BoundaryPath::with_flags(BoundaryPathFlags::DEFAULT);
    hole.edges = vec![
        line_edge((3.0, 3.0), (7.0, 3.0)),
        line_edge((7.0, 3.0), (7.0, 7.0)),
        line_edge((7.0, 7.0), (3.0, 7.0)),
        line_edge((3.0, 7.0), (3.0, 3.0)),
    ];
    hole.boundary_handles = vec![hole_line];
    hatch.add_path(hole);

    doc.add_entity(EntityType::Hatch(hatch)).unwrap();
    assert_entity_round_trips_exactly(&doc, "Hatch");
}

#[test]
fn text_and_mtext_round_trip_exactly() {
    let mut text = Text::with_value("TYREX 2D 12.5", Vector3::new(1.5, -2.5, 0.0));
    text.height = 2.75;
    text.rotation = 0.3;
    text.width_factor = 0.9;
    text.oblique_angle = 0.1;
    assert_entity_round_trips_exactly(&single_entity_doc(EntityType::Text(text)), "Text");

    let mut mtext = MText::with_value("Line one\\PLine two", Vector3::new(-4.0, 8.25, 0.0));
    mtext.height = 3.5;
    mtext.rectangle_width = 120.0;
    mtext.rotation = 0.45;
    mtext.line_spacing_factor = 1.25;
    let doc = single_entity_doc(EntityType::MText(mtext));
    assert_entity_round_trips_exactly(&doc, "MText");
    // DWG stores the text x-axis beside the rotation; it must agree with it.
    let EntityType::MText(reread) = dwg_roundtrip(&doc).entities().next().unwrap().clone() else {
        panic!("expected MText from DWG");
    };
    let x_axis = reread.dwg_x_direction.expect("DWG stores the x-axis");
    assert!(
        (x_axis.x - 0.45f64.cos()).abs() < 1e-12,
        "x-axis {x_axis:?}"
    );
    assert!(
        (x_axis.y - 0.45f64.sin()).abs() < 1e-12,
        "x-axis {x_axis:?}"
    );
}

#[test]
fn insert_round_trips_exactly() {
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    let mut record = BlockRecord::new("TYREX_DOOR");
    record.handle = doc.allocate_handle();
    record.block_entity_handle = doc.allocate_handle();
    record.block_end_handle = doc.allocate_handle();
    let inner = doc
        .add_entity(EntityType::Line(Line::from_coords(
            0.0, 0.0, 0.0, 1.0, 0.0, 0.0,
        )))
        .unwrap();
    record.entity_handles.push(inner);
    doc.block_records.add(record).unwrap();

    let mut insert =
        Insert::new("TYREX_DOOR", Vector3::new(10.5, 20.25, 0.0)).with_scale(2.0, 1.5, 1.0);
    insert.rotation = std::f64::consts::FRAC_PI_4;
    doc.add_entity(EntityType::Insert(insert)).unwrap();
    assert_entity_round_trips_exactly(&doc, "Insert");
}

/// An associative dimension keeps the dependency object it reacts to: the
/// dimension lists it in its reactors, and the object's data comes back
/// unchanged, in DXF (ASCII and binary) and DWG.
#[test]
fn associative_linear_dimension_round_trips_with_its_dependency() {
    use opencadcodec::objects::{
        AssocDimDependencyBody, AssociativeData, AssociativeObject, ObjectType,
    };

    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    let dim_handle = doc
        .add_entity(EntityType::Dimension(Dimension::Linear(
            DimensionLinear::new(Vector3::new(0.0, 0.0, 0.0), Vector3::new(10.0, 0.0, 0.0)),
        )))
        .unwrap();
    let dependency_handle = doc.allocate_handle();
    let body = AssocDimDependencyBody {
        dependency_body_version: 1,
        base_version: 2,
        name: "TYREX_LINEAR".to_string(),
        class_version: 1,
    };
    doc.objects.insert(
        dependency_handle,
        ObjectType::Associative(AssociativeObject {
            handle: dependency_handle,
            owner: doc.header.named_objects_dict_handle,
            dxf_name: "ASSOCDIMDEPENDENCYBODY".to_string(),
            cpp_class_name: "AcDbAssocDimDependencyBody".to_string(),
            data: AssociativeData::DimDependencyBody(body.clone()),
            ..Default::default()
        }),
    );
    doc.get_entity_mut(dim_handle)
        .unwrap()
        .common_mut()
        .reactors
        .push(dependency_handle);

    let check = |rt: &CadDocument, label: &str| {
        let dim = rt
            .entities()
            .find(|entity| entity_variant_name(entity) == "Dimension")
            .unwrap_or_else(|| panic!("{label}: no dimension read back"));
        let reactor = *dim
            .common()
            .reactors
            .first()
            .unwrap_or_else(|| panic!("{label}: the dimension lost its dependency reactor"));
        match rt.objects.get(&reactor) {
            Some(ObjectType::Associative(object)) => {
                // DWG reads the class's own name (ACDB...), DXF the object name.
                assert_eq!(
                    opencadcodec::objects::associative_canonical_name(&object.dxf_name),
                    "ASSOCDIMDEPENDENCYBODY",
                    "{label}"
                );
                assert_eq!(
                    object.data,
                    AssociativeData::DimDependencyBody(body.clone()),
                    "{label}: dependency data changed"
                );
            }
            other => panic!("{label}: reactor {reactor:?} is not the dependency: {other:?}"),
        }
    };
    check(&dxf_roundtrip(doc.clone()), "DXF");
    check(&binary_dxf_roundtrip(doc.clone()), "binary DXF");
    check(&dwg_roundtrip(&doc), "DWG");
}
