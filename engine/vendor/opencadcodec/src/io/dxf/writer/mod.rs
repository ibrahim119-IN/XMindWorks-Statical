//! DXF writer module

mod binary_writer;
mod section_writer;
mod stream_writer;
mod text_writer;

pub use binary_writer::DxfBinaryWriter;
pub use section_writer::SectionWriter;
pub use stream_writer::{value_type_for_code, DxfStreamWriter, DxfStreamWriterExt};
pub use text_writer::DxfTextWriter;

use crate::document::CadDocument;
use crate::entities::EntityType;
use crate::error::Result;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

/// DXF file writer
pub struct DxfWriter<'a> {
    document: &'a CadDocument,
    /// Whether to write binary DXF format
    pub binary: bool,
}

impl<'a> DxfWriter<'a> {
    /// Create a new DXF writer for ASCII output
    pub fn new(document: &'a CadDocument) -> Self {
        Self {
            document,
            binary: false,
        }
    }

    /// Create a new DXF writer for binary output
    pub fn new_binary(document: &'a CadDocument) -> Self {
        Self {
            document,
            binary: true,
        }
    }

    /// Set whether to write binary format
    pub fn set_binary(&mut self, binary: bool) {
        self.binary = binary;
    }

    /// Write to a file
    pub fn write_to_file<P: AsRef<Path>>(&self, path: P) -> Result<()> {
        let file = File::create(path)?;
        let mut writer = BufWriter::new(file);
        self.write_to_writer(&mut writer)?;
        // A buffered writer discards its flush error when dropped: take it here
        // and sync the file before the caller replaces the previous drawing.
        let file = writer
            .into_inner()
            .map_err(|error| crate::error::DxfError::Io(error.into_error()))?;
        file.sync_all()?;
        Ok(())
    }

    /// Write to any writer
    pub fn write_to_writer<W: Write>(&self, writer: W) -> Result<()> {
        if self.binary {
            let mut stream_writer = DxfBinaryWriter::new(writer)?;
            self.write_dxf(&mut stream_writer)?;
            stream_writer.flush()?;
        } else {
            let mut stream_writer = DxfTextWriter::new(writer);
            self.write_dxf(&mut stream_writer)?;
            stream_writer.flush()?;
        }
        Ok(())
    }

    /// Write to a byte vector (useful for testing)
    pub fn write_to_vec(&self) -> Result<Vec<u8>> {
        // Pre-allocate based on entity count: ~512 bytes per entity is a reasonable estimate
        let entity_count = self.document.entities().count();
        let estimated = (entity_count + 64) * 512;
        let mut buffer = Vec::with_capacity(estimated);
        self.write_to_writer(&mut buffer)?;
        Ok(buffer)
    }

    /// Write DXF content to a stream writer
    fn write_dxf<W: DxfStreamWriter>(&self, writer: &mut W) -> Result<()> {
        let mut prepared = crate::io::loft_parameters::prepared(self.document);
        // DXF and DWG share the same ownership graph. Repair table-backed
        // entities before either writer snapshots handles, otherwise an
        // ACAD_TABLE can emit a null/nonexistent block-record pointer.
        crate::io::dwg::dwg_writer::prepare_database_references(&mut prepared);
        // An in-place table rename leaves the entry keyed under its old name,
        // so entity layer/linetype lookups miss and reference a name the
        // written table no longer defines (issue #80).
        crate::io::dwg::dwg_writer::prepare_table_keys(&mut prepared);
        self.write_prepared_dxf(writer, prepared.as_ref())
    }

    fn write_prepared_dxf<W: DxfStreamWriter>(
        &self,
        writer: &mut W,
        document: &CadDocument,
    ) -> Result<()> {
        let handle_start = compute_max_handle(document);
        let extra_handles = count_extra_handles(document);
        let handle_seed = handle_start + extra_handles + 1;
        let mut section_writer = SectionWriter::new(writer, handle_start, handle_seed);
        section_writer.set_version(document.version);
        section_writer.build_valid_handles(document);

        // Write all sections
        section_writer.write_header(document)?;
        section_writer.write_classes(document)?;
        section_writer::located(section_writer.write_tables(document), || {
            " in TABLES section".to_string()
        })?;
        section_writer::located(section_writer.write_blocks(document), || {
            " in BLOCKS section".to_string()
        })?;
        section_writer.write_entities(document)?;
        section_writer::located(section_writer.write_objects(document), || {
            " in OBJECTS section".to_string()
        })?;
        section_writer.write_acdsdata()?;

        // Write EOF
        writer.write_string(0, "EOF")?;

        Ok(())
    }

    /// Get a reference to the document
    pub fn document(&self) -> &CadDocument {
        &self.document
    }
}

fn count_extra_handles(document: &CadDocument) -> u64 {
    use crate::objects::ObjectType;

    let mut count = 0u64;

    for entity in document.entities() {
        match entity {
            EntityType::Polyline(polyline) => {
                // Vertices + SEQEND all use allocate_handle()
                count += polyline.vertices.len() as u64 + 1;
            }
            EntityType::Polyline2D(polyline) => {
                // A VERTEX or SEQEND without a handle of its own is allocated on write.
                for vertex in &polyline.vertices {
                    if vertex.handle.is_null() {
                        count += 1;
                    }
                }
                if polyline.seqend_handle.is_none_or(|handle| handle.is_null()) {
                    count += 1;
                }
            }
            EntityType::Polyline3D(polyline) => {
                for vertex in &polyline.vertices {
                    if vertex.handle.is_null() {
                        count += 1;
                    }
                }
                if polyline.seqend_handle.is_none_or(|handle| handle.is_null()) {
                    count += 1;
                }
            }
            EntityType::PolyfaceMesh(mesh) => {
                for vertex in &mesh.vertices {
                    if vertex.common.handle.is_null() {
                        count += 1;
                    }
                }
                for face in &mesh.faces {
                    if face.common.handle.is_null() {
                        count += 1;
                    }
                }
                if mesh.seqend_handle.is_none() {
                    count += 1;
                }
            }
            EntityType::PolygonMesh(mesh) => {
                for vertex in &mesh.vertices {
                    if vertex.common.handle.is_null() {
                        count += 1;
                    }
                }
                if mesh.seqend_handle.is_none_or(|handle| handle.is_null()) {
                    count += 1;
                }
            }
            EntityType::Insert(insert) => {
                if insert.has_attribute_sequence() {
                    count += insert
                        .attributes
                        .iter()
                        .filter(|attribute| attribute.common.handle.is_null())
                        .count() as u64;
                    // SEQEND for attribute sequence
                    count += 1;
                }
            }
            _ => {}
        }
    }

    // Count SortEntitiesTable sort entries (allocate_handle used for each)
    for obj in document.objects.values() {
        if let ObjectType::SortEntitiesTable(table) = obj {
            count += table.len() as u64;
        }
    }

    // Null layer handles are allocated while writing the LAYER table.
    count += document
        .layers
        .iter()
        .filter(|layer| layer.handle.is_null())
        .count() as u64;

    count
}

/// Compute the true maximum handle across all document objects.
/// Returns max_handle + 1 (the first safe handle to allocate).
/// This is needed because DWG-loaded documents may have next_handle
/// below some object handles (DWG reader doesn't call resolve_references).
fn compute_max_handle(document: &CadDocument) -> u64 {
    let mut max = document.next_handle();

    for entity in document.entities() {
        let h = entity.common().handle.value();
        if h >= max {
            max = h + 1;
        }
        if let EntityType::Insert(insert) = entity {
            for attribute in &insert.attributes {
                max = max.max(attribute.common.handle.value().saturating_add(1));
            }
        }
        // Child records keep the handles the drawing gave them (3D polyline
        // vertices, mesh vertices and faces, a polyface SEQEND). The writer
        // allocates above this value, so they must not be reissued.
        match entity {
            EntityType::Polyline2D(polyline) => {
                for handle in polyline
                    .vertices
                    .iter()
                    .map(|vertex| vertex.handle)
                    .chain(polyline.seqend_handle)
                {
                    max = max.max(handle.value().saturating_add(1));
                }
            }
            EntityType::Polyline3D(polyline) => {
                for handle in polyline
                    .vertices
                    .iter()
                    .map(|vertex| vertex.handle)
                    .chain(polyline.seqend_handle)
                {
                    max = max.max(handle.value().saturating_add(1));
                }
            }
            EntityType::PolyfaceMesh(mesh) => {
                for handle in mesh
                    .vertices
                    .iter()
                    .map(|vertex| vertex.common.handle)
                    .chain(mesh.faces.iter().map(|face| face.common.handle))
                    .chain(mesh.seqend_handle)
                {
                    max = max.max(handle.value().saturating_add(1));
                }
            }
            EntityType::PolygonMesh(mesh) => {
                for handle in mesh
                    .vertices
                    .iter()
                    .map(|vertex| vertex.common.handle)
                    .chain(mesh.seqend_handle)
                {
                    max = max.max(handle.value().saturating_add(1));
                }
            }
            _ => {}
        }
    }
    for (handle, _) in &document.objects {
        let h = handle.value();
        if h >= max {
            max = h + 1;
        }
    }
    for br in document.block_records.iter() {
        let h = br.handle.value();
        if h >= max {
            max = h + 1;
        }
        for eh in &br.entity_handles {
            let h = eh.value();
            if h >= max {
                max = h + 1;
            }
        }
        // BLOCK/ENDBLK markers are excluded from document.entities(), so scan
        // their handles here explicitly to avoid re-issuing them.
        let h = br.block_entity_handle.value();
        if h >= max {
            max = h + 1;
        }
        let h = br.block_end_handle.value();
        if h >= max {
            max = h + 1;
        }
    }
    for r in document.layers.iter() {
        let h = r.handle.value();
        if h >= max {
            max = h + 1;
        }
    }
    for r in document.line_types.iter() {
        let h = r.handle.value();
        if h >= max {
            max = h + 1;
        }
    }
    for r in document.text_styles.iter() {
        let h = r.handle.value();
        if h >= max {
            max = h + 1;
        }
    }
    for r in document.dim_styles.iter() {
        let h = r.handle.value();
        if h >= max {
            max = h + 1;
        }
    }
    for r in document.app_ids.iter() {
        let h = r.handle.value();
        if h >= max {
            max = h + 1;
        }
    }
    for r in document.views.iter() {
        let h = r.handle.value();
        if h >= max {
            max = h + 1;
        }
    }
    for r in document.vports.iter() {
        let h = r.handle.value();
        if h >= max {
            max = h + 1;
        }
    }
    for r in document.ucss.iter() {
        let h = r.handle.value();
        if h >= max {
            max = h + 1;
        }
    }

    max
}

/// Convenience function to write a document to a file
pub fn write_dxf<P: AsRef<Path>>(document: &CadDocument, path: P) -> Result<()> {
    let writer = DxfWriter::new(document);
    writer.write_to_file(path)
}

/// Convenience function to write a document to a binary DXF file
pub fn write_binary_dxf<P: AsRef<Path>>(document: &CadDocument, path: P) -> Result<()> {
    let writer = DxfWriter::new_binary(document);
    writer.write_to_file(path)
}

/// Down-conversions a DXF save of `document` at `version` performs that the file
/// cannot represent, as messages for the user. The writer keeps the drawing
/// usable and drops only these parts, so a save must say so rather than do it
/// silently. Each check mirrors the writer's own guard for that group.
/// Whether ACIS data cannot be written, so the saved entity has no geometry.
/// Mirrors the two write paths: from AC1027 the SAB record is queued for
/// ACDSDATA (only a binary record, or SAT text that parses, queues one); before
/// that, SAB-only data must read back as SAT text.
fn acis_lost_on_save(
    acis: &crate::entities::solid3d::AcisData,
    version: crate::types::DxfVersion,
) -> bool {
    let has_data = !acis.sat_data.is_empty() || !acis.sab_data.is_empty();
    if !has_data {
        return false;
    }
    if version >= crate::types::DxfVersion::AC1027 {
        let queued = (acis.is_binary && !acis.sab_data.is_empty())
            || (!acis.sat_data.is_empty()
                && crate::entities::acis::SatDocument::parse(&acis.sat_data).is_ok());
        !queued
    } else {
        acis.sat_data.is_empty() && crate::entities::acis::SabReader::read(&acis.sab_data).is_err()
    }
}

pub fn dxf_down_conversion_warnings(
    document: &CadDocument,
    version: crate::types::DxfVersion,
) -> Vec<String> {
    let mut warnings = Vec::new();
    if version < crate::types::DxfVersion::AC1018 {
        let gradients = document
            .entities()
            .filter(|entity| {
                matches!(entity, EntityType::Hatch(hatch) if hatch.gradient_color.enabled)
            })
            .count();
        if gradients > 0 {
            warnings.push(format!(
                "{gradients} gradient hatch{} saved without the gradient (DXF R2000 has no gradient fills)",
                if gradients == 1 { "" } else { "es" }
            ));
        }
    }
    // R12 is written as R13: $ACADVER says AC1012, so R12-only readers fail.
    if version == crate::types::DxfVersion::AC1009 {
        warnings.push(
            "DXF R12 (AC1009) is written as R13 (AC1012); R12-only readers will not open it"
                .to_string(),
        );
    }
    // A solid, region or body whose ACIS data cannot be converted is written
    // without its geometry: name each one rather than let the loss pass.
    let lost: Vec<String> = document
        .entities()
        .filter_map(|entity| {
            let (handle, acis) = match entity {
                EntityType::Solid3D(e) => (e.common.handle, &e.acis_data),
                EntityType::Region(e) => (e.common.handle, &e.acis_data),
                EntityType::Body(e) => (e.common.handle, &e.acis_data),
                _ => return None,
            };
            acis_lost_on_save(acis, version).then(|| format!("{:X}", handle.value()))
        })
        .collect();
    if !lost.is_empty() {
        warnings.push(format!(
            "{} ACIS bod{} could not be converted and {} saved without geometry: handles {}",
            lost.len(),
            if lost.len() == 1 { "y" } else { "ies" },
            if lost.len() == 1 { "is" } else { "are" },
            lost.join(", ")
        ));
    }
    // Objects read from a DWG with no DXF codes (their DXF form is not modeled)
    // are kept in DWG saves only; name them rather than leave them out silently.
    let mut dwg_only: std::collections::BTreeMap<&str, usize> = Default::default();
    for object in document.objects.values() {
        if let crate::objects::ObjectType::Unknown {
            type_name,
            raw_dxf_codes: None,
            ..
        } = object
        {
            *dwg_only.entry(type_name.as_str()).or_default() += 1;
        }
    }
    for (type_name, count) in dwg_only {
        warnings.push(format!(
            "{count} {type_name} object{} not saved to DXF (no DXF form is modeled; DWG saves keep {})",
            if count == 1 { "" } else { "s" },
            if count == 1 { "it" } else { "them" }
        ));
    }
    warnings
}
