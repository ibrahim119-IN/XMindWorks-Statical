//! Selection-driven tools: while only underlays of one kind (or only xrefs) are
//! selected their actions show on the right-edge toolbar; they go when the
//! selection changes. Contrast and fade stay in the Properties panel.

use super::*;
use crate::modules::{ModuleEvent, ToolDef};

/// The switches of the selected underlay (the first one) the toolbar shows
/// as on.
#[derive(Clone, Debug, PartialEq)]
pub struct UnderlayContext {
    pub kind: codec::entities::UnderlayType,
    pub monochrome: bool,
    pub shown: bool,
    pub snap: bool,
}

fn tool(id: &'static str, label: &'static str, icon: &'static [u8]) -> ToolDef {
    ToolDef {
        id,
        label,
        icon: IconKind::Svg(icon),
        event: ModuleEvent::Command(id.to_string()),
    }
}

const CLIP: &[u8] = include_bytes!("../../../assets/icons/xclip.svg");
/// Remove clipping: the boundary shown as a guide, the object restored.
const UNCLIP: &[u8] = include_bytes!("../../../assets/icons/xclip_remove.svg");
/// The External References palette (xref list), shared by every toolbar.
const EXTERNAL_REFERENCES: &[u8] = include_bytes!("../../../assets/icons/externalreferences.svg");

/// Underlay tools: display, clipping, options, layers and (PDF only)
/// import.
pub fn pdf_underlay_tools(kind: codec::entities::UnderlayType) -> Vec<ToolDef> {
    let mut tools = vec![
        tool(
            "_PDFULMONO",
            "Display in\nMonochrome",
            include_bytes!("../../../assets/icons/underlay_mono.svg"),
        ),
        tool("_PDFULCLIP", "Create Clipping\nBoundary", CLIP),
        tool("_PDFULUNCLIP", "Remove\nClipping", UNCLIP),
        tool(
            "_PDFULSHOW",
            "Show\nUnderlay",
            include_bytes!("../../../assets/icons/underlay_show.svg"),
        ),
        tool(
            "_PDFULSNAP",
            "Enable\nSnap",
            include_bytes!("../../../assets/icons/snap_underlays.svg"),
        ),
        tool(
            "EXTERNALREFERENCES",
            "External\nReferences",
            EXTERNAL_REFERENCES,
        ),
        tool(
            "ULAYERS",
            "Edit\nLayers",
            include_bytes!("../../../assets/icons/underlay_layers.svg"),
        ),
    ];
    if kind == codec::entities::UnderlayType::Pdf {
        tools.push(tool(
            "_PDFULIMPORT",
            "Import As\nObjects",
            include_bytes!("../../../assets/icons/pdf_import.svg"),
        ));
    }
    tools
}

/// Point cloud tools: the three crops, showing, inverting and removing
/// them, and the palette.
pub fn point_cloud_tools() -> Vec<ToolDef> {
    vec![
        tool(
            "_PCCROPRECT",
            "Rectangular\nCrop",
            include_bytes!("../../../assets/icons/pc_crop_rect.svg"),
        ),
        tool(
            "_PCCROPPOLY",
            "Polygonal\nCrop",
            include_bytes!("../../../assets/icons/pc_crop_poly.svg"),
        ),
        tool(
            "_PCCROPCIRC",
            "Circular\nCrop",
            include_bytes!("../../../assets/icons/pc_crop_circ.svg"),
        ),
        tool(
            "_PCCROPSHOW",
            "Show\nCropping",
            include_bytes!("../../../assets/icons/pc_crop_show.svg"),
        ),
        tool(
            "_PCCROPINVERT",
            "Invert\nCropping",
            include_bytes!("../../../assets/icons/pc_crop_invert.svg"),
        ),
        tool(
            "_PCUNCROP",
            "Remove All\nCropping",
            include_bytes!("../../../assets/icons/pc_crop_remove.svg"),
        ),
        tool(
            "EXTERNALREFERENCES",
            "External\nReferences",
            EXTERNAL_REFERENCES,
        ),
    ]
}

/// External reference tools: edit, open, clipping and the palette.
pub fn xref_tools() -> Vec<ToolDef> {
    vec![
        tool(
            "_XREFEDIT",
            "Edit Reference\nIn-Place",
            include_bytes!("../../../assets/icons/refedit.svg"),
        ),
        tool(
            "_XREFOPEN",
            "Open\nReference",
            include_bytes!("../../../assets/icons/xref_open.svg"),
        ),
        tool("_XREFCLIP", "Create Clipping\nBoundary", CLIP),
        tool("_XREFUNCLIP", "Remove\nClipping", UNCLIP),
        tool(
            "EXTERNALREFERENCES",
            "External\nReferences",
            EXTERNAL_REFERENCES,
        ),
    ]
}

impl Ribbon {
    /// The selection context: the selected underlay's switches, or that
    /// only xrefs are selected, or neither.
    pub fn set_underlay_context(&mut self, context: Option<UnderlayContext>, xref: bool) {
        self.underlay_ctx = context;
        self.xref_ctx = xref;
    }

    pub fn underlay_context(&self) -> Option<&UnderlayContext> {
        self.underlay_ctx.as_ref()
    }

    pub fn xref_context(&self) -> bool {
        self.xref_ctx
    }

    /// Only point clouds are selected: whether the first shows its crops.
    pub fn set_point_cloud_context(&mut self, context: Option<bool>) {
        self.point_cloud_ctx = context;
    }

    pub fn point_cloud_context(&self) -> Option<bool> {
        self.point_cloud_ctx
    }

    /// Select a tab by its module id.
    pub fn select_by_id(&mut self, id: &str) -> bool {
        match self.modules.iter().position(|m| m.id() == id) {
            Some(index) => {
                self.select(index);
                true
            }
            None => false,
        }
    }
}
