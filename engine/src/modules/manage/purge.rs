// PURGE — removes unused definitions and empty objects, as AutoCAD's -PURGE
// does for the categories TYREX has: Groups, Blocks, Dimstyles, LAyers, LTypes,
// MUltileaderstyles, Mlinestyles, textSTyles, Tablestyles, Regapps, Zero-length
// geometry, Empty text objects and Orphaned data.
//
// Nothing in use is purged. Layer 0, Defpoints, the current layer, text style,
// linetype and dimension style, the Standard styles and the ACAD application
// are never purged.
//
// The bare command asks for the type, then the names (or each name), as the
// -PURGE prompts do. A typed type and names run it directly: `PURGE LA *` purges
// every unused layer; `PURGE LA LAY1,LAY2` names two.

use codec::objects::ObjectType;
use codec::{CadDocument, EntityType, Handle};

use crate::command::{CadCommand, CmdOption, CmdResult};
use crate::modules::{IconKind, ModuleEvent, ToolDef};
use crate::t;

pub const ICON: IconKind = IconKind::Svg(include_bytes!("../../../assets/icons/purge.svg"));

pub fn tool() -> ToolDef {
    ToolDef {
        id: "PURGE",
        label: "Purge",
        icon: ICON,
        event: ModuleEvent::Command("PURGE".to_string()),
    }
}

/// The categories, in the order a purge removes them: what frees names is
/// removed before the names it frees.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    ZeroLength,
    EmptyText,
    Groups,
    Blocks,
    Dimstyles,
    MLineStyles,
    MLeaderStyles,
    TableStyles,
    Layers,
    Linetypes,
    TextStyles,
    Regapps,
    Orphaned,
}

impl Kind {
    const ALL: [Kind; 13] = [
        Kind::ZeroLength,
        Kind::EmptyText,
        Kind::Groups,
        Kind::Blocks,
        Kind::Dimstyles,
        Kind::MLineStyles,
        Kind::MLeaderStyles,
        Kind::TableStyles,
        Kind::Layers,
        Kind::Linetypes,
        Kind::TextStyles,
        Kind::Regapps,
        Kind::Orphaned,
    ];

    /// What All removes: every category but orphaned data. AutoCAD's All leaves
    /// orphaned data in place; only the Orphaned data option removes it.
    fn for_all() -> Vec<Kind> {
        Kind::ALL
            .iter()
            .copied()
            .filter(|kind| *kind != Kind::Orphaned)
            .collect()
    }

    /// The typed answer that names this category (AutoCAD's capital letters).
    pub fn code(self) -> &'static str {
        match self {
            Kind::ZeroLength => "Z",
            Kind::EmptyText => "E",
            Kind::Groups => "G",
            Kind::Blocks => "B",
            Kind::Dimstyles => "D",
            Kind::MLineStyles => "ML",
            Kind::MLeaderStyles => "MU",
            Kind::TableStyles => "T",
            Kind::Layers => "LA",
            Kind::Linetypes => "LT",
            Kind::TextStyles => "ST",
            Kind::Regapps => "R",
            Kind::Orphaned => "O",
        }
    }

    /// Whether the category takes names. Zero-length geometry, empty text and
    /// orphaned data are removed without names.
    fn named(self) -> bool {
        !matches!(self, Kind::ZeroLength | Kind::EmptyText | Kind::Orphaned)
    }

    /// The words for this category's count in the report.
    fn parts_label(self, count: usize) -> String {
        match self {
            Kind::ZeroLength => crate::tf!("{count} zero-length object(s)", count = count).into_owned(),
            Kind::EmptyText => crate::tf!("{count} empty text object(s)", count = count).into_owned(),
            Kind::Blocks => {
                let n_blocks = count;
                crate::tf!("{n_blocks} block(s)", n_blocks = n_blocks).into_owned()
            }
            Kind::Dimstyles => crate::tf!("{count} dimension style(s)", count = count).into_owned(),
            Kind::MLineStyles => crate::tf!("{count} mline style(s)", count = count).into_owned(),
            Kind::MLeaderStyles => crate::tf!("{count} multileader style(s)", count = count).into_owned(),
            Kind::TableStyles => crate::tf!("{count} table style(s)", count = count).into_owned(),
            Kind::Layers => {
                let n_layers = count;
                crate::tf!("{n_layers} layer(s)", n_layers = n_layers).into_owned()
            }
            Kind::Linetypes => {
                let n_lts = count;
                crate::tf!("{n_lts} linetype(s)", n_lts = n_lts).into_owned()
            }
            Kind::TextStyles => {
                let n_styles = count;
                crate::tf!("{n_styles} text style(s)", n_styles = n_styles).into_owned()
            }
            Kind::Regapps => crate::tf!("{count} registered application(s)", count = count).into_owned(),
            Kind::Groups => crate::tf!("{count} group(s)", count = count).into_owned(),
            Kind::Orphaned => crate::tf!("{count} orphaned object(s)", count = count).into_owned(),
        }
    }
}

/// What a typed type answer means: one category, or every one (`None`).
fn parse_type(token: &str) -> Option<Option<Kind>> {
    Some(match token.trim().to_ascii_uppercase().as_str() {
        "A" | "ALL" => None,
        "B" | "BLOCK" | "BLOCKS" => Some(Kind::Blocks),
        "G" | "GROUP" | "GROUPS" => Some(Kind::Groups),
        "O" | "ORPHANED" | "ORPHANED DATA" => Some(Kind::Orphaned),
        "D" | "DIMSTYLE" | "DIMSTYLES" => Some(Kind::Dimstyles),
        "LA" | "LAYER" | "LAYERS" => Some(Kind::Layers),
        "LT" | "LTYPE" | "LTYPES" | "LINETYPE" | "LINETYPES" => Some(Kind::Linetypes),
        "MU" | "MLEADERSTYLE" | "MLEADERSTYLES" | "MULTILEADERSTYLES" => Some(Kind::MLeaderStyles),
        "ML" | "MLINESTYLE" | "MLINESTYLES" | "MLSTYLE" | "MLSTYLES" => Some(Kind::MLineStyles),
        "ST" | "STYLE" | "STYLES" | "TEXTSTYLE" | "TEXTSTYLES" => Some(Kind::TextStyles),
        "T" | "TABLESTYLE" | "TABLESTYLES" => Some(Kind::TableStyles),
        "R" | "REGAPP" | "REGAPPS" => Some(Kind::Regapps),
        "Z" | "ZERO" | "ZERO-LENGTH" | "ZERO-LENGTH GEOMETRY" => Some(Kind::ZeroLength),
        "E" | "EMPTY" | "EMPTY TEXT" | "EMPTY TEXT OBJECTS" => Some(Kind::EmptyText),
        _ => return None,
    })
}

/// The current settings a purge must keep.
#[derive(Clone, Debug, Default)]
pub struct Current {
    /// The header's current layer and the active tab's layer.
    layers: Vec<String>,
    text_style: String,
    linetype: String,
    dimstyle: String,
}

impl Current {
    pub fn of(doc: &CadDocument, active_layer: &str) -> Self {
        let header = &doc.header;
        Self {
            layers: vec![header.current_layer_name.clone(), active_layer.to_string()],
            text_style: header.current_text_style_name.clone(),
            linetype: header.current_linetype_name.clone(),
            dimstyle: header.current_dimstyle_name.clone(),
        }
    }
}

/// The names a purge is asked for: `None` means every unused one.
#[derive(Clone, Debug)]
pub struct Request {
    kinds: Vec<Kind>,
    names: Option<Vec<String>>,
}

impl Request {
    /// The request a typed `PURGE <type> <names>` makes. Names are comma
    /// separated; `*` or nothing means every unused name, `-` none.
    pub fn parse(code: &str, names: &str) -> Option<Self> {
        let kinds = match parse_type(code)? {
            None => Kind::for_all(),
            Some(kind) => vec![kind],
        };
        let names = match names.trim() {
            "" | "*" => None,
            "-" => Some(Vec::new()),
            list => Some(
                list.split(',')
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .map(str::to_string)
                    .collect(),
            ),
        };
        Some(Self { kinds, names })
    }

    /// The request for one category and the names a purge prompt settled on.
    pub fn for_names(kind: Kind, names: &[String]) -> String {
        if names.is_empty() {
            format!("PURGE {} -", kind.code())
        } else {
            format!("PURGE {} {}", kind.code(), names.join(","))
        }
    }
}

/// What a purge removed, and the names it was asked for but could not purge.
#[derive(Clone, Debug, Default)]
pub struct Report {
    pub removed: Vec<(Kind, usize)>,
    pub stale_draw_orders: usize,
    pub refused: Vec<String>,
}

impl Report {
    pub fn changed(&self) -> bool {
        self.stale_draw_orders > 0 || self.removed.iter().any(|(_, n)| *n > 0)
    }

    /// The report line: the count of each category removed.
    pub fn summary(&self) -> String {
        let total: usize =
            self.removed.iter().map(|(_, n)| n).sum::<usize>() + self.stale_draw_orders;
        let mut parts: Vec<String> = self
            .removed
            .iter()
            .filter(|(_, n)| *n > 0)
            .map(|(kind, n)| kind.parts_label(*n))
            .collect();
        if self.stale_draw_orders > 0 {
            let n_sortents = self.stale_draw_orders;
            parts.push(
                crate::tf!(
                    "{n_sortents} stale draw-order table(s)",
                    n_sortents = n_sortents
                )
                .into_owned(),
            );
        }
        crate::tf!("PURGE: {} item(s) removed — {}.", total, parts.join(", ")).into_owned()
    }
}

// ── Usage ─────────────────────────────────────────────────────────────────

fn key(name: &str) -> String {
    name.to_ascii_lowercase()
}

fn is_one_of(name: &str, names: &[&str]) -> bool {
    names
        .iter()
        .any(|candidate| candidate.eq_ignore_ascii_case(name))
}

/// Layer names entities, the header and viewport freeze lists use. A layer a
/// viewport freezes stays: the freeze is part of the viewport.
fn used_layers(doc: &CadDocument, current: &Current) -> rustc_hash::FxHashSet<String> {
    let frozen: rustc_hash::FxHashSet<Handle> = doc
        .entities()
        .flat_map(|e| match e {
            EntityType::Viewport(v) => v.frozen_layers.clone(),
            _ => Vec::new(),
        })
        .collect();
    doc.entities()
        .map(|e| key(&e.common().layer))
        .chain(
            doc.layers
                .iter()
                .filter(|layer| frozen.contains(&layer.handle))
                .map(|layer| key(&layer.name)),
        )
        .chain(current.layers.iter().map(|name| key(name)))
        .chain(["0".to_string(), "defpoints".to_string()])
        .collect()
}

/// The linetype names an entity, a multiline style or a multileader style
/// names directly, or by handle, and the header use.
fn used_linetypes(doc: &CadDocument, current: &Current) -> rustc_hash::FxHashSet<String> {
    let by_handle: rustc_hash::FxHashMap<Handle, String> = doc
        .line_types
        .iter()
        .map(|lt| (lt.handle, lt.name.clone()))
        .collect();
    let by_handle = |handle: Option<Handle>| handle.and_then(|h| by_handle.get(&h).cloned());
    let entity_names = doc.entities().flat_map(|e| {
        let mut names = vec![e.common().linetype.clone()];
        if let EntityType::MultiLeader(m) = e {
            names.extend(by_handle(m.line_type_handle));
            for root in &m.context.leader_roots {
                names.extend(
                    root.lines
                        .iter()
                        .filter_map(|line| by_handle(line.line_type_handle)),
                );
            }
        }
        names
    });
    let object_names = doc.objects.values().flat_map(|object| match object {
        ObjectType::MLineStyle(style) => style
            .elements
            .iter()
            .map(|element| element.linetype.clone())
            .collect::<Vec<_>>(),
        ObjectType::MultiLeaderStyle(style) => {
            by_handle(style.line_type_handle).into_iter().collect()
        }
        _ => Vec::new(),
    });
    entity_names
        .chain(object_names)
        .filter(|lt| !lt.is_empty() && !is_one_of(lt, &["ByLayer", "ByBlock"]))
        .chain(doc.layers.iter().map(|layer| layer.line_type.clone()))
        .chain(std::iter::once(current.linetype.clone()))
        .map(|name| key(&name))
        .collect()
}

/// The text style names a table names: its cells, rows, columns and base
/// style, the legacy name list, and the table style's cell formats. A name is
/// given directly or by handle.
fn table_text_style_uses(table: &codec::entities::Table) -> Vec<(String, Option<Handle>)> {
    let cells = || table.rows.iter().flat_map(|row| row.cells.iter());
    let mut uses: Vec<(String, Option<Handle>)> = table
        .base_style
        .iter()
        .chain(table.rows.iter().filter_map(|row| row.style.as_ref()))
        .chain(
            table
                .columns
                .iter()
                .filter_map(|column| column.style.as_ref()),
        )
        .chain(cells().filter_map(|cell| cell.style.as_ref()))
        .map(|style| (style.text_style_name.clone(), style.text_style_handle))
        .collect();
    uses.extend(
        cells()
            .flat_map(|cell| cell.contents.iter())
            .map(|content| (content.text_style_name.clone(), content.text_style_handle)),
    );
    if let Some(legacy) = &table.legacy_style_override {
        uses.extend(
            legacy
                .text_style_names
                .iter()
                .map(|name| (name.clone(), None)),
        );
        uses.extend(
            legacy
                .text_style_handles
                .iter()
                .map(|handle| (String::new(), Some(*handle))),
        );
    }
    uses
}

/// Text style names text, attributes (of blocks too), tables, multileaders,
/// table styles, dimension styles and the header use.
fn used_text_styles(doc: &CadDocument, current: &Current) -> rustc_hash::FxHashSet<String> {
    let by_handle: rustc_hash::FxHashMap<Handle, String> = doc
        .text_styles
        .iter()
        .map(|style| (style.handle, style.name.clone()))
        .collect();
    let mut uses: Vec<(String, Option<Handle>)> = Vec::new();
    for e in doc.entities() {
        match e {
            EntityType::Text(t) => uses.push((t.style.clone(), None)),
            EntityType::MText(t) => uses.push((t.style.clone(), None)),
            EntityType::AttributeDefinition(a) => uses.push((a.text_style.clone(), None)),
            EntityType::AttributeEntity(a) => uses.push((a.text_style.clone(), None)),
            EntityType::Insert(ins) => {
                uses.extend(ins.attributes.iter().map(|a| (a.text_style.clone(), None)));
            }
            EntityType::Table(table) => uses.extend(table_text_style_uses(table)),
            EntityType::MultiLeader(m) => {
                uses.push((String::new(), m.text_style_handle));
                uses.push((String::new(), m.context.text_style_handle));
            }
            _ => {}
        }
    }
    for object in doc.objects.values() {
        match object {
            ObjectType::MultiLeaderStyle(style) => {
                uses.push((String::new(), style.text_style_handle))
            }
            ObjectType::TableStyle(style) => {
                for row in [
                    &style.data_row_style,
                    &style.header_row_style,
                    &style.title_row_style,
                ] {
                    uses.push((row.text_style_name.clone(), row.text_style_handle));
                }
                let named = style
                    .modern_style
                    .iter()
                    .chain(style.modern_overrides.iter().map(|(_, s)| s));
                uses.extend(
                    named.map(|s| (String::new(), Some(s.cell_style.content_format.text_style))),
                );
            }
            _ => {}
        }
    }
    let mut names: rustc_hash::FxHashSet<String> = uses
        .iter()
        .filter(|(name, _)| !name.is_empty())
        .map(|(name, _)| key(name))
        .collect();
    names.extend(
        uses.iter()
            .filter_map(|(_, handle)| (*handle).and_then(|h| by_handle.get(&h)))
            .map(|name| key(name)),
    );
    names.extend(doc.dim_styles.iter().map(|style| key(&style.dimtxsty)));
    names.extend((!current.text_style.is_empty()).then(|| key(&current.text_style)));
    names
}

/// Dimension style names dimensions, leaders, tolerances and the header use.
fn used_dimstyles(doc: &CadDocument, current: &Current) -> rustc_hash::FxHashSet<String> {
    doc.entities()
        .filter_map(|e| match e {
            EntityType::Dimension(d) => Some(d.base().style_name.clone()),
            EntityType::Leader(l) => Some(l.dimension_style.clone()),
            EntityType::Tolerance(t) => Some(t.dimension_style_name.clone()),
            _ => None,
        })
        .chain(std::iter::once(current.dimstyle.clone()))
        .map(|name| key(&name))
        .collect()
}

/// Application names extended data records carry.
fn used_regapps(doc: &CadDocument) -> rustc_hash::FxHashSet<String> {
    doc.entities()
        .flat_map(|e| {
            e.common()
                .extended_data
                .records()
                .iter()
                .map(|record| key(&record.application_name))
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The style objects of one kind, with their handles, in object-table order.
fn style_objects(doc: &CadDocument, kind: Kind) -> Vec<(Handle, String)> {
    doc.objects
        .iter()
        .filter_map(|(handle, object)| {
            use codec::objects::ObjectType;
            let name = match (kind, object) {
                (Kind::MLineStyles, ObjectType::MLineStyle(s)) => s.name.clone(),
                (Kind::MLeaderStyles, ObjectType::MultiLeaderStyle(s)) => s.name.clone(),
                (Kind::TableStyles, ObjectType::TableStyle(s)) => s.name.clone(),
                _ => return None,
            };
            Some((*handle, name))
        })
        .collect()
}

/// The blocks nothing reaches: layouts and document references are the roots;
/// xref definitions and the model and paper spaces are never purged.
pub(crate) fn unreachable_blocks(doc: &CadDocument) -> Vec<String> {
    let is_real_layout = |br: &codec::BlockRecord| -> bool {
        let up = br.name.to_ascii_uppercase();
        up.starts_with("*MODEL_SPACE")
            || up.starts_with("*PAPER_SPACE")
            || matches!(
                doc.objects.get(&br.layout),
                Some(codec::objects::ObjectType::Layout(_))
            )
    };
    let children = |name: &str| -> Vec<String> {
        let mut out = Vec::new();
        let Some(br) = doc.block_records.get(name) else {
            return out;
        };
        for &h in &br.entity_handles {
            let Some(entity) = doc.get_entity(h) else {
                continue;
            };
            out.extend(
                crate::scene::render_graph::entity_block_uses(doc, entity, 1.0)
                    .into_iter()
                    .filter(|block_use| !block_use.block.is_null())
                    .map(|block_use| block_use.insert.block_name),
            );
        }
        out
    };
    let mut live = rustc_hash::FxHashSet::default();
    let mut stack: Vec<String> = doc
        .block_records
        .iter()
        .filter(|&br| is_real_layout(br))
        .map(|br| br.name.clone())
        .collect();
    stack.extend(
        crate::scene::render_graph::document_block_uses(doc)
            .into_iter()
            .map(|block_use| block_use.insert.block_name),
    );
    // A dynamic reference's definition is in use while the reference is: its
    // anonymous copy names the copy, not the definition.
    stack.extend(
        doc.block_representations
            .values()
            .filter_map(|definition| doc.block_records.iter().find(|br| br.handle == *definition))
            .map(|br| br.name.clone()),
    );
    while let Some(n) = stack.pop() {
        if !live.insert(n.clone()) {
            continue;
        }
        for c in children(&n) {
            if !live.contains(&c) {
                stack.push(c);
            }
        }
    }
    doc.block_records
        .iter()
        .filter(|br| {
            let up = br.name.to_ascii_uppercase();
            !br.flags.is_xref
                && !br.flags.is_xref_overlay
                && !up.starts_with("*MODEL_SPACE")
                && !up.starts_with("*PAPER_SPACE")
                && !live.contains(&br.name)
        })
        .map(|br| br.name.clone())
        .collect()
}

/// Whether every point is the same point (and there is at least one).
fn all_coincident(points: impl IntoIterator<Item = [f64; 3]>) -> bool {
    let mut points = points.into_iter();
    match points.next() {
        Some(first) => points.all(|point| point == first),
        None => false,
    }
}

/// Whether an entity has no length: a line or polyline whose points coincide,
/// an arc of zero radius, or a spline whose control and fit points coincide.
/// A spline of coincident points is measured by neither the kernel's arc
/// length (which returns nothing for it) nor its curve, so its points decide.
fn is_zero_length(entity: &EntityType) -> bool {
    let at = |x: f64, y: f64, z: f64| [x, y, z];
    match entity {
        EntityType::Line(l) => all_coincident([
            at(l.start.x, l.start.y, l.start.z),
            at(l.end.x, l.end.y, l.end.z),
        ]),
        EntityType::LwPolyline(p) => all_coincident(
            p.vertices
                .iter()
                .map(|v| at(v.location.x, v.location.y, 0.0)),
        ),
        EntityType::Polyline(p) => all_coincident(
            p.vertices
                .iter()
                .map(|v| at(v.location.x, v.location.y, v.location.z)),
        ),
        EntityType::Polyline2D(p) => all_coincident(
            p.vertices
                .iter()
                .map(|v| at(v.location.x, v.location.y, v.location.z)),
        ),
        EntityType::Polyline3D(p) => all_coincident(
            p.vertices
                .iter()
                .map(|v| at(v.position.x, v.position.y, v.position.z)),
        ),
        EntityType::Arc(_) => {
            crate::entities::curve::entity_curve(entity).is_some_and(|curve| curve.length() == 0.0)
        }
        EntityType::Spline(s) => all_coincident(
            s.control_points
                .iter()
                .chain(s.fit_points.iter())
                .map(|p| at(p.x, p.y, p.z)),
        ),
        _ => false,
    }
}

/// Handles of the zero-length geometry (see [`is_zero_length`]).
fn zero_length_handles(doc: &CadDocument) -> Vec<Handle> {
    doc.entities()
        .filter(|e| is_zero_length(e))
        .map(|e| e.common().handle)
        .collect()
}

/// Handles of the text and MText objects with no text in them.
fn empty_text_handles(doc: &CadDocument) -> Vec<Handle> {
    doc.entities()
        .filter(|e| match e {
            EntityType::Text(t) => t.value.trim().is_empty(),
            EntityType::MText(t) => t.value.trim().is_empty(),
            _ => false,
        })
        .map(|e| e.common().handle)
        .collect()
}

/// Names of the unused definitions of a named category, in table order.
fn unused_names(doc: &CadDocument, kind: Kind, current: &Current) -> Vec<String> {
    match kind {
        Kind::Layers => {
            let used = used_layers(doc, current);
            doc.layers
                .iter()
                .filter(|layer| !used.contains(&key(&layer.name)))
                .map(|layer| layer.name.clone())
                .collect()
        }
        Kind::Linetypes => {
            let used = used_linetypes(doc, current);
            doc.line_types
                .iter()
                .filter(|lt| {
                    !is_one_of(&lt.name, &["Continuous", "ByLayer", "ByBlock"])
                        && !used.contains(&key(&lt.name))
                })
                .map(|lt| lt.name.clone())
                .collect()
        }
        Kind::TextStyles => {
            let used = used_text_styles(doc, current);
            doc.text_styles
                .iter()
                .filter(|style| {
                    !is_one_of(&style.name, &["Standard"]) && !used.contains(&key(&style.name))
                })
                .map(|style| style.name.clone())
                .collect()
        }
        Kind::Dimstyles => {
            let used = used_dimstyles(doc, current);
            doc.dim_styles
                .iter()
                .filter(|style| {
                    !is_one_of(&style.name, &["Standard"]) && !used.contains(&key(&style.name))
                })
                .map(|style| style.name.clone())
                .collect()
        }
        Kind::Regapps => {
            let used = used_regapps(doc);
            doc.app_ids
                .iter()
                .filter(|app| !is_one_of(&app.name, &["ACAD"]) && !used.contains(&key(&app.name)))
                .map(|app| app.name.clone())
                .collect()
        }
        Kind::MLineStyles => {
            let used: rustc_hash::FxHashSet<String> = doc
                .entities()
                .filter_map(|e| match e {
                    EntityType::MLine(m) => Some(key(&m.style_name)),
                    _ => None,
                })
                .collect();
            style_objects(doc, kind)
                .into_iter()
                .filter(|(_, name)| !is_one_of(name, &["Standard"]) && !used.contains(&key(name)))
                .map(|(_, name)| name)
                .collect()
        }
        Kind::MLeaderStyles => {
            let used: rustc_hash::FxHashSet<Handle> = doc
                .entities()
                .filter_map(|e| match e {
                    EntityType::MultiLeader(m) => m.style_handle,
                    _ => None,
                })
                .collect();
            style_objects(doc, kind)
                .into_iter()
                .filter(|(handle, name)| !is_one_of(name, &["Standard"]) && !used.contains(handle))
                .map(|(_, name)| name)
                .collect()
        }
        Kind::TableStyles => {
            let used: rustc_hash::FxHashSet<Handle> = doc
                .entities()
                .filter_map(|e| match e {
                    EntityType::Table(t) => t.table_style_handle,
                    _ => None,
                })
                .collect();
            style_objects(doc, kind)
                .into_iter()
                .filter(|(handle, name)| !is_one_of(name, &["Standard"]) && !used.contains(handle))
                .map(|(_, name)| name)
                .collect()
        }
        Kind::Blocks => unreachable_blocks(doc),
        Kind::Groups => unused_groups(doc)
            .into_iter()
            .map(|(name, _)| name)
            .collect(),
        Kind::ZeroLength | Kind::EmptyText | Kind::Orphaned => Vec::new(),
    }
}

/// The groups with no member left in the drawing, by name, with their handles,
/// in name order. A group whose members were all erased is empty, as one that
/// never had any.
fn unused_groups(doc: &CadDocument) -> Vec<(String, Handle)> {
    let mut groups: Vec<(String, Handle)> = doc
        .objects
        .values()
        .filter_map(|object| match object {
            ObjectType::Group(group) => Some(group),
            _ => None,
        })
        .filter(|group| !group.entities.iter().any(|h| doc.get_entity(*h).is_some()))
        .map(|group| (group.name.clone(), group.handle))
        .collect();
    groups.sort_by(|a, b| a.0.to_ascii_lowercase().cmp(&b.0.to_ascii_lowercase()));
    groups
}

/// Handles of the objects nothing in the drawing owns: the XRECORDs and
/// dictionaries whose owner chain reaches neither the named-object dictionary
/// nor a table entry, block record or entity. An entity's extension dictionary
/// is kept because its owner chain reaches the entity.
fn orphaned_handles(doc: &CadDocument) -> Vec<Handle> {
    let mut attached: rustc_hash::FxHashSet<Handle> = rustc_hash::FxHashSet::default();
    attached.insert(doc.header.named_objects_dict_handle);
    attached.extend(doc.entities().map(|e| e.common().handle));
    attached.extend(doc.layers.iter().map(|t| t.handle));
    attached.extend(doc.line_types.iter().map(|t| t.handle));
    attached.extend(doc.text_styles.iter().map(|t| t.handle));
    attached.extend(doc.block_records.iter().map(|t| t.handle));
    attached.extend(doc.dim_styles.iter().map(|t| t.handle));
    attached.extend(doc.app_ids.iter().map(|t| t.handle));
    attached.extend(doc.views.iter().map(|t| t.handle));
    attached.extend(doc.vports.iter().map(|t| t.handle));
    attached.extend(doc.ucss.iter().map(|t| t.handle));
    let reaches_attached = |start: Handle| {
        let mut current = start;
        for _ in 0..64 {
            if attached.contains(&current) {
                return true;
            }
            match doc.object_owner(current) {
                Some(next) if !next.is_null() && next != current => current = next,
                _ => return false,
            }
        }
        false
    };
    doc.objects
        .iter()
        .filter(|(_, object)| matches!(object, ObjectType::XRecord(_) | ObjectType::Dictionary(_)))
        .map(|(handle, _)| *handle)
        .filter(|handle| !reaches_attached(*handle))
        .collect()
}

/// Removes orphaned objects until none is left: removing a dictionary orphans
/// the objects it owned, so the walk repeats. Returns how many were removed.
fn remove_orphaned(doc: &mut CadDocument) -> usize {
    let mut removed = 0;
    loop {
        let orphans = orphaned_handles(doc);
        if orphans.is_empty() {
            return removed;
        }
        for handle in &orphans {
            doc.objects.remove(handle);
        }
        removed += orphans.len();
    }
}

/// Removes the groups the request names (all unused ones when it names none)
/// through the group's own removal, so the group dictionary and member reactors
/// follow. Returns how many went; a named group that is not unused is refused.
fn remove_groups(
    scene: &mut crate::scene::Scene,
    request: &Request,
    refused: &mut Vec<String>,
) -> usize {
    let unused = unused_groups(&scene.document);
    if let Some(list) = &request.names {
        for name in list {
            if !unused.iter().any(|(u, _)| u.eq_ignore_ascii_case(name)) {
                refused.push(name.clone());
            }
        }
    }
    let selected: Vec<Handle> = unused
        .into_iter()
        .filter(|(name, _)| match &request.names {
            None => true,
            Some(list) => list
                .iter()
                .any(|candidate| candidate.eq_ignore_ascii_case(name)),
        })
        .map(|(_, handle)| handle)
        .collect();
    selected
        .into_iter()
        .filter(|handle| scene.dissolve_group(*handle))
        .count()
}

/// For each named category, its unused names as the document has them now.
pub fn unused_by_kind(doc: &CadDocument, current: &Current) -> Vec<(Kind, Vec<String>)> {
    Kind::ALL
        .iter()
        .filter(|kind| kind.named())
        .map(|&kind| (kind, unused_names(doc, kind, current)))
        .collect()
}

/// Whether applying `request` would remove anything: the undo step is taken
/// only then.
pub fn has_work(doc: &CadDocument, request: &Request, current: &Current) -> bool {
    request.kinds.iter().any(|&kind| {
        if kind.named() {
            match &request.names {
                None => !unused_names(doc, kind, current).is_empty(),
                Some(list) => {
                    let unused = unused_names(doc, kind, current);
                    list.iter()
                        .any(|name| unused.iter().any(|u| u.eq_ignore_ascii_case(name)))
                }
            }
        } else {
            match kind {
                Kind::ZeroLength => !zero_length_handles(doc).is_empty(),
                Kind::Orphaned => !orphaned_handles(doc).is_empty(),
                _ => !empty_text_handles(doc).is_empty(),
            }
        }
    })
}

// ── Removal ───────────────────────────────────────────────────────────────

/// Remove the unused definitions and empty objects `request` names. A name
/// that is in use, or not there, is refused and named in the report.
///
/// Zero-length and empty text objects leave the scene as an ERASE removes them,
/// so selection, groups and cached geometry follow; an object on a locked
/// layer stays, as it does for ERASE, and is not counted.
pub fn apply(scene: &mut crate::scene::Scene, request: &Request, current: &Current) -> Report {
    let mut report = Report::default();
    for &kind in &request.kinds {
        match kind {
            Kind::ZeroLength | Kind::EmptyText => {
                let handles = if kind == Kind::ZeroLength {
                    zero_length_handles(&scene.document)
                } else {
                    empty_text_handles(&scene.document)
                };
                scene.erase_entities(&handles);
                let removed = handles
                    .iter()
                    .filter(|handle| scene.document.get_entity(**handle).is_none())
                    .count();
                report.removed.push((kind, removed));
            }
            Kind::Groups => {
                let removed = remove_groups(scene, request, &mut report.refused);
                report.removed.push((kind, removed));
            }
            Kind::Orphaned => {
                let removed = remove_orphaned(&mut scene.document);
                report.removed.push((kind, removed));
            }
            _ => {
                let doc = &mut scene.document;
                let removed = remove_named(doc, kind, request, current, &mut report.refused);
                if kind == Kind::Blocks {
                    report.stale_draw_orders += remove_stale_draw_orders(doc);
                }
                report.removed.push((kind, removed));
            }
        }
    }
    report
}

/// Removes the requested unused names of one named category. Blocks repeat,
/// since a block only a removed block used becomes unused in turn.
fn remove_named(
    doc: &mut CadDocument,
    kind: Kind,
    request: &Request,
    current: &Current,
    refused: &mut Vec<String>,
) -> usize {
    let mut removed = 0;
    let mut first_pass = true;
    loop {
        let unused = unused_names(doc, kind, current);
        let selected: Vec<String> = match &request.names {
            None => unused,
            Some(list) => {
                if first_pass {
                    for name in list {
                        if !unused.iter().any(|u| u.eq_ignore_ascii_case(name)) {
                            refused.push(name.clone());
                        }
                    }
                }
                unused
                    .into_iter()
                    .filter(|u| list.iter().any(|name| name.eq_ignore_ascii_case(u)))
                    .collect()
            }
        };
        first_pass = false;
        if selected.is_empty() {
            break;
        }
        let mut progressed = 0;
        for name in &selected {
            progressed += remove_one(doc, kind, name);
        }
        removed += progressed;
        if kind != Kind::Blocks || progressed == 0 {
            break;
        }
    }
    removed
}

/// Removes one unused definition; returns 1 when it was removed, 0 when the
/// table could not address it.
fn remove_one(doc: &mut CadDocument, kind: Kind, name: &str) -> usize {
    let gone = match kind {
        Kind::Layers => doc.layers.remove(name).is_some(),
        Kind::Linetypes => doc.line_types.remove(name).is_some(),
        Kind::TextStyles => doc.text_styles.remove(name).is_some(),
        Kind::Dimstyles => doc.dim_styles.remove(name).is_some(),
        Kind::Regapps => doc.app_ids.remove(name).is_some(),
        Kind::MLineStyles | Kind::MLeaderStyles | Kind::TableStyles => {
            let handles: Vec<Handle> = style_objects(doc, kind)
                .into_iter()
                .filter(|(_, n)| n.eq_ignore_ascii_case(name))
                .map(|(handle, _)| handle)
                .collect();
            for handle in &handles {
                doc.objects.remove(handle);
            }
            !handles.is_empty()
        }
        // The record, its members and both delimiters leave together, so no
        // orphaned geometry or marker survives in the entity list.
        Kind::Blocks => doc.remove_block_definition(name),
        // Groups are removed through the scene, and orphaned data without names.
        Kind::ZeroLength | Kind::EmptyText | Kind::Groups | Kind::Orphaned => false,
    };
    usize::from(gone)
}

/// Draw-order tables whose owning block is gone.
fn remove_stale_draw_orders(doc: &mut CadDocument) -> usize {
    let live_blocks: rustc_hash::FxHashSet<Handle> =
        doc.block_records.iter().map(|br| br.handle).collect();
    let orphans: Vec<Handle> = doc
        .objects
        .iter()
        .filter_map(|(h, o)| match o {
            codec::objects::ObjectType::SortEntitiesTable(s)
                if !live_blocks.contains(&s.block_owner_handle) =>
            {
                Some(*h)
            }
            _ => None,
        })
        .collect();
    for h in &orphans {
        doc.objects.remove(h);
    }
    orphans.len()
}

// ── Command ───────────────────────────────────────────────────────────────

/// Where the PURGE prompts are.
enum Step {
    /// The type of unused object to purge.
    Type,
    /// The names to purge, for a named category.
    Names(Kind),
    /// Whether to verify each name before it goes.
    Verify(Kind, Vec<String>),
    /// Each name in turn, with the names chosen so far.
    Each {
        kind: Kind,
        queue: Vec<String>,
        chosen: Vec<String>,
    },
}

/// The PURGE prompts of AutoCAD's -PURGE, for the categories TYREX has. The
/// answer is run through the same request a typed `PURGE <type> <names>` makes.
pub struct PurgeCommand {
    step: Step,
    unused: Vec<(Kind, Vec<String>)>,
}

impl PurgeCommand {
    /// `unused` is each named category's unused names, as the document has them
    /// when PURGE starts; it is what `*` stands for and what each name is checked against.
    pub fn new(unused: Vec<(Kind, Vec<String>)>) -> Self {
        Self {
            step: Step::Type,
            unused,
        }
    }

    fn unused_of(&self, kind: Kind) -> Vec<String> {
        self.unused
            .iter()
            .find(|(k, _)| *k == kind)
            .map(|(_, names)| names.clone())
            .unwrap_or_default()
    }

    /// Dispatch the purge of `kind` for the names that were chosen.
    fn run(kind: Kind, names: &[String]) -> CmdResult {
        CmdResult::Dispatch(Request::for_names(kind, names))
    }

    fn all_run() -> CmdResult {
        CmdResult::Dispatch("PURGE A *".to_string())
    }
}

impl CadCommand for PurgeCommand {
    fn name(&self) -> &'static str {
        "PURGE"
    }

    fn prompt(&self) -> String {
        match &self.step {
            Step::Type => t!("PURGE  Enter type of unused objects to purge [Blocks/Dimstyles/Groups/LAyers/LTypes/MUltileaderstyles/Mlinestyles/textSTyles/Tablestyles/Regapps/Zero-length geometry/Empty text objects/Orphaned data/All] <All>:").into_owned(),
            Step::Names(_) => t!("PURGE  Enter name(s) to purge <*>:").into_owned(),
            Step::Verify(..) => t!("PURGE  Verify each name to be purged? [Yes/No] <Y>:").into_owned(),
            Step::Each { queue, chosen: _, .. } => {
                let name = queue.first().cloned().unwrap_or_default();
                t!("PURGE  Purge \"%{name}\"? [Yes/No] <Y>:", name = name).into_owned()
            }
        }
    }

    fn wants_text_input(&self) -> bool {
        true
    }

    fn options(&self) -> Vec<CmdOption> {
        if !matches!(self.step, Step::Type) {
            return Vec::new();
        }
        vec![
            CmdOption::new("Blocks", "B"),
            CmdOption::new("Dimstyles", "D"),
            CmdOption::new("Groups", "G"),
            CmdOption::new("LAyers", "LA"),
            CmdOption::new("LTypes", "LT"),
            CmdOption::new("MUltileaderstyles", "MU"),
            CmdOption::new("Mlinestyles", "ML"),
            CmdOption::new("textSTyles", "ST"),
            CmdOption::new("Tablestyles", "T"),
            CmdOption::new("Regapps", "R"),
            CmdOption::new("Zero-length geometry", "Z"),
            CmdOption::new("Empty text objects", "E"),
            CmdOption::new("Orphaned data", "O"),
            CmdOption::new("All", "A"),
        ]
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let answer = text.trim();
        let step = std::mem::replace(&mut self.step, Step::Type);
        Some(match step {
            Step::Type => {
                if answer.is_empty() {
                    return Some(Self::all_run());
                }
                match parse_type(answer) {
                    None => CmdResult::ReportError(
                        t!(
                            "PURGE: \"%{word}\" is not a type of unused object.",
                            word = answer
                        )
                        .into_owned(),
                    ),
                    Some(None) => Self::all_run(),
                    // Zero-length geometry and empty text need no names.
                    Some(Some(kind)) if !kind.named() => {
                        CmdResult::Dispatch(format!("PURGE {} *", kind.code()))
                    }
                    Some(Some(kind)) => {
                        self.step = Step::Names(kind);
                        CmdResult::NeedPoint
                    }
                }
            }
            Step::Names(kind) => {
                let names: Vec<String> = if answer.is_empty() || answer == "*" {
                    self.unused_of(kind)
                } else {
                    answer
                        .split(',')
                        .map(str::trim)
                        .filter(|name| !name.is_empty())
                        .map(str::to_string)
                        .collect()
                };
                if names.is_empty() {
                    return Some(Self::run(kind, &[]));
                }
                self.step = Step::Verify(kind, names);
                CmdResult::NeedPoint
            }
            Step::Verify(kind, names) => {
                if matches!(answer.to_ascii_uppercase().as_str(), "N" | "NO") {
                    Self::run(kind, &names)
                } else {
                    self.step = Step::Each {
                        kind,
                        queue: names,
                        chosen: Vec::new(),
                    };
                    CmdResult::NeedPoint
                }
            }
            Step::Each {
                kind,
                mut queue,
                mut chosen,
            } => {
                let name = queue.remove(0);
                if !matches!(answer.to_ascii_uppercase().as_str(), "N" | "NO") {
                    chosen.push(name);
                }
                if queue.is_empty() {
                    Self::run(kind, &chosen)
                } else {
                    self.step = Step::Each {
                        kind,
                        queue,
                        chosen,
                    };
                    CmdResult::NeedPoint
                }
            }
        })
    }

    fn on_enter(&mut self) -> CmdResult {
        match std::mem::replace(&mut self.step, Step::Type) {
            Step::Type => Self::all_run(),
            Step::Names(kind) => {
                let names = self.unused_of(kind);
                if names.is_empty() {
                    Self::run(kind, &[])
                } else {
                    self.step = Step::Verify(kind, names);
                    CmdResult::NeedPoint
                }
            }
            step @ Step::Verify(..) => {
                self.step = step;
                self.on_text_input("Y").unwrap_or(CmdResult::NeedPoint)
            }
            step @ Step::Each { .. } => {
                self.step = step;
                self.on_text_input("Y").unwrap_or(CmdResult::NeedPoint)
            }
        }
    }

    /// The PURGE prompts take words and names, not points.
    fn on_point(&mut self, _pt: glam::DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
}

#[cfg(test)]
mod tests {
    use super::{apply, Current, Kind, PurgeCommand, Request};
    use crate::scene::Scene;
    use codec::entities::Line;
    use codec::objects::{Dictionary, Group, ObjectType, XRecord};
    use codec::types::Vector3;
    use codec::{EntityType, Handle};

    /// Adds a group named `name` with `members` (none when empty) straight to the
    /// object table, the way a drawing read from file holds one.
    fn add_group(scene: &mut Scene, name: &str, members: Vec<Handle>) -> Handle {
        let doc = &mut scene.document;
        let handle = doc.allocate_handle();
        let mut group = Group::new(name);
        group.handle = handle;
        group.entities = members;
        doc.objects.insert(handle, ObjectType::Group(group));
        handle
    }

    fn group_names(scene: &Scene) -> Vec<String> {
        let mut names: Vec<String> = scene.groups().map(|g| g.name.clone()).collect();
        names.sort();
        names
    }

    /// Runs the request a typed `PURGE <code> <names>` makes.
    fn purge(scene: &mut Scene, code: &str, names: &str) -> super::Report {
        let request = Request::parse(code, names).expect("a known type");
        let current = Current::of(&scene.document, "0");
        apply(scene, &request, &current)
    }

    #[test]
    fn purge_blocks_removes_an_unused_block_with_its_record_and_both_markers() {
        let mut scene = Scene::new();
        scene.define_block_raw(
            "UNUSEDBLK",
            Vector3::new(0.0, 0.0, 0.0),
            vec![EntityType::Line(Line::from_points(
                Vector3::new(0.0, 0.0, 0.0),
                Vector3::new(1.0, 0.0, 0.0),
            ))],
        );
        let (owner, begin, end) = {
            let record = scene
                .document
                .block_records
                .get("UNUSEDBLK")
                .expect("the block is defined");
            (record.handle, record.block_entity_handle, record.block_end_handle)
        };
        let member = scene
            .document
            .entities()
            .find(|entity| entity.common().owner_handle == owner)
            .map(|entity| entity.common().handle)
            .expect("the member line is stored");

        let report = purge(&mut scene, "B", "*");

        assert!(
            report.removed.iter().any(|(kind, n)| *kind == Kind::Blocks && *n == 1),
            "one block is purged: {:?}",
            report.removed
        );
        assert!(scene.document.block_records.get("UNUSEDBLK").is_none());
        for handle in [begin, end, member] {
            assert!(
                scene.document.get_entity(handle).is_none(),
                "{handle:?} leaves with the block"
            );
        }
    }

    #[test]
    fn purge_groups_removes_the_empty_group_and_keeps_one_with_members() {
        let mut scene = Scene::new();
        let line = scene.add_entity(EntityType::Line(Line::from_points(
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(5.0, 0.0, 0.0),
        )));
        add_group(&mut scene, "EMPTY", Vec::new());
        add_group(&mut scene, "MEMBERED", vec![line]);

        let report = purge(&mut scene, "G", "*");

        assert_eq!(report.removed, vec![(Kind::Groups, 1)]);
        assert_eq!(group_names(&scene), vec!["MEMBERED".to_string()]);
    }

    #[test]
    fn purge_groups_refuses_a_named_group_that_still_has_members() {
        let mut scene = Scene::new();
        let line = scene.add_entity(EntityType::Line(Line::from_points(
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(5.0, 0.0, 0.0),
        )));
        add_group(&mut scene, "MEMBERED", vec![line]);

        let report = purge(&mut scene, "G", "MEMBERED");

        assert_eq!(report.refused, vec!["MEMBERED".to_string()]);
        assert_eq!(report.removed, vec![(Kind::Groups, 0)]);
        assert_eq!(group_names(&scene), vec!["MEMBERED".to_string()]);
    }

    #[test]
    fn purge_all_includes_the_empty_group() {
        let mut scene = Scene::new();
        add_group(&mut scene, "EMPTY", Vec::new());
        let report = purge(&mut scene, "A", "*");
        assert!(
            report.removed.contains(&(Kind::Groups, 1)),
            "{:?}",
            report.removed
        );
        assert!(
            report.summary().contains("1 group(s)"),
            "{}",
            report.summary()
        );
        assert!(group_names(&scene).is_empty());
    }

    #[test]
    fn the_purge_prompt_offers_groups_and_orphaned_data() {
        let cmd = PurgeCommand::new(Vec::new());
        let prompt = crate::command::CadCommand::prompt(&cmd);
        assert!(prompt.contains("/Groups/"), "{prompt}");
        assert!(prompt.contains("/Orphaned data/All]"), "{prompt}");
    }

    #[test]
    fn purge_orphaned_removes_what_nothing_owns_and_keeps_what_hangs_off_the_root() {
        let mut scene = Scene::new();
        let doc = &mut scene.document;
        let root = doc.header.named_objects_dict_handle;
        let ghost = doc.allocate_handle(); // never added: nothing is owned by it

        let kept_dict = doc.allocate_handle();
        let mut dict = Dictionary::new();
        dict.handle = kept_dict;
        dict.owner = root;
        doc.objects.insert(kept_dict, ObjectType::Dictionary(dict));
        let kept_record = doc.allocate_handle();
        let mut record = XRecord::new();
        record.handle = kept_record;
        record.owner = kept_dict;
        doc.objects.insert(kept_record, ObjectType::XRecord(record));

        // A dictionary owned by nothing takes the record it owns with it.
        let orphan_dict = doc.allocate_handle();
        let mut dict = Dictionary::new();
        dict.handle = orphan_dict;
        dict.owner = ghost;
        doc.objects
            .insert(orphan_dict, ObjectType::Dictionary(dict));
        let orphan_record = doc.allocate_handle();
        let mut record = XRecord::new();
        record.handle = orphan_record;
        record.owner = orphan_dict;
        doc.objects
            .insert(orphan_record, ObjectType::XRecord(record));

        let report = purge(&mut scene, "O", "*");

        let doc = &scene.document;
        assert!(
            !doc.objects.contains_key(&orphan_dict),
            "the orphaned dictionary goes"
        );
        assert!(
            !doc.objects.contains_key(&orphan_record),
            "the record it owned goes"
        );
        assert!(
            doc.objects.contains_key(&kept_dict),
            "a dictionary under the root stays"
        );
        assert!(
            doc.objects.contains_key(&kept_record),
            "a record in it stays"
        );
        assert_eq!(report.removed, vec![(Kind::Orphaned, 2)]);
    }

    /// All leaves orphaned data alone, as AutoCAD does; the Orphaned data option
    /// removes it.
    #[test]
    fn purge_all_leaves_orphaned_data_and_the_orphaned_option_removes_it() {
        let mut scene = Scene::new();
        let doc = &mut scene.document;
        let ghost = doc.allocate_handle(); // never added: nothing owns it
        let orphan_dict = doc.allocate_handle();
        let mut dict = Dictionary::new();
        dict.handle = orphan_dict;
        dict.owner = ghost;
        doc.objects
            .insert(orphan_dict, ObjectType::Dictionary(dict));

        let report = purge(&mut scene, "A", "*");
        assert!(
            scene.document.objects.contains_key(&orphan_dict),
            "All keeps orphaned data"
        );
        assert!(
            !report
                .removed
                .iter()
                .any(|(kind, _)| *kind == Kind::Orphaned),
            "{:?}",
            report.removed
        );

        let report = purge(&mut scene, "O", "*");
        assert!(
            !scene.document.objects.contains_key(&orphan_dict),
            "the Orphaned data option removes it"
        );
        assert_eq!(report.removed, vec![(Kind::Orphaned, 1)]);
    }
}
