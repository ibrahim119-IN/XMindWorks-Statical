// CHANGE (W20-C PA1-001): AutoCAD 2027's CHANGE, measured in the AutoCAD
// console. After the selection, the change point moves the nearer end of a
// LINE (projected when ORTHOMODE is on), moves a TEXT or block insertion point,
// and sets a circle's radius to its distance from the centre. In a set of
// several objects the point moves only the LINEs, and each circle, TEXT or block
// then asks its prompts after "Change point ignored". A typed number is a
// circle's radius for circles alone, and a distance from the last point otherwise.
// A justified TEXT moves its alignment point and its
// start point follows. A single TEXT or block reference then asks its
// properties in turn. Enter at the change point runs the TEXT or INSERT
// prompts first. Properties sets the same properties CHPROP does. Every edit of
// one command is one undo step, and a refused value changes nothing.
//
// Two things here are shared with CHPROP so one property means one setter:
// `apply_property_edit` writes a property, and `style_property_edit` checks a
// typed value against the drawing's layers, linetypes and text styles.

use crate::command::{CadCommand, CmdOption, CmdResult, SelectionEntity};
use codec::types::{Color, LineWeight, Transparency};
use codec::{CadDocument, EntityType, Handle};
use glam::DVec3;

/// One property written to an object's common data (CHPROP and CHANGE).
#[derive(Clone)]
pub enum PropertyEdit {
    Layer { name: String, handle: Option<Handle> },
    Color(Color),
    Linetype { name: String, handle: Option<Handle> },
    LinetypeScale(f64),
    LineWeight(LineWeight),
    Transparency(Transparency),
}

/// Writes `edit` to the common data of `entity`.
pub fn apply_property_edit(entity: &mut EntityType, edit: &PropertyEdit) {
    let common = entity.common_mut();
    match edit {
        PropertyEdit::Layer { name, handle } => {
            common.layer = name.clone();
            common.layer_handle = *handle;
        }
        PropertyEdit::Color(color) => {
            common.color = *color;
            common.color_name = None;
            common.color_book_handle = None;
        }
        PropertyEdit::Linetype { name, handle } => {
            common.linetype = name.clone();
            common.linetype_handle = *handle;
        }
        PropertyEdit::LinetypeScale(scale) => common.linetype_scale = *scale,
        PropertyEdit::LineWeight(weight) => common.line_weight = *weight,
        PropertyEdit::Transparency(transparency) => common.transparency = *transparency,
    }
}

/// The drawing's layer, linetype and text style names, which typed property
/// values are checked against.
pub struct NameTables {
    layers: Vec<(String, Handle)>,
    linetypes: Vec<(String, Handle)>,
    text_styles: Vec<String>,
    /// The text styles and the drawing's folder, which the text layout reads to
    /// place a justified TEXT from its alignment point (W20-C).
    layout: CadDocument,
}

impl NameTables {
    pub fn of(document: &CadDocument) -> Self {
        let mut layout = CadDocument::new();
        layout.text_styles = document.text_styles.clone();
        layout.source_path = document.source_path.clone();
        Self {
            layers: document.layers.iter().map(|layer| (layer.name.clone(), layer.handle)).collect(),
            linetypes: document.line_types.iter().map(|lt| (lt.name.clone(), lt.handle)).collect(),
            text_styles: document.text_styles.iter().map(|style| style.name.clone()).collect(),
            layout,
        }
    }

    fn layer(&self, name: &str) -> Option<(String, Handle)> {
        self.layers
            .iter()
            .find(|(layer, _)| layer.eq_ignore_ascii_case(name))
            .cloned()
    }

    fn linetype(&self, name: &str) -> Option<(String, Handle)> {
        self.linetypes
            .iter()
            .find(|(linetype, _)| linetype.eq_ignore_ascii_case(name))
            .cloned()
    }

    fn text_style(&self, name: &str) -> Option<String> {
        self.text_styles
            .iter()
            .find(|style| style.eq_ignore_ascii_case(name))
            .cloned()
    }
}

/// The value a CHPROP or CHANGE property takes, checked against the drawing.
/// LAYER and LINETYPE name a defined layer or linetype (LINETYPE also takes
/// ByLayer, ByBlock and an empty name); COLOR is ByLayer, ByBlock, a colour name
/// or an index from 1 to 255; LTSCALE is a positive number; TRANSPARENCY is a
/// percentage from 0 to 90. `command` is the name the message begins with.
pub fn style_property_edit(
    tables: &NameTables,
    command: &str,
    prop: &str,
    value: &str,
) -> Result<PropertyEdit, String> {
    let invalid = || crate::tf!("{}: invalid value '{}' for {}.", command, value, prop).into_owned();
    match prop {
        "LAYER" => tables
            .layer(value)
            .map(|(name, handle)| PropertyEdit::Layer { name, handle: Some(handle) })
            .ok_or_else(|| crate::tf!("{}: layer \"{}\" is not defined.", command, value).into_owned()),
        "LINETYPE" | "LT" => {
            if value.is_empty() || value.eq_ignore_ascii_case("BYLAYER") {
                Ok(PropertyEdit::Linetype { name: "ByLayer".to_string(), handle: None })
            } else if value.eq_ignore_ascii_case("BYBLOCK") {
                Ok(PropertyEdit::Linetype { name: "ByBlock".to_string(), handle: None })
            } else {
                tables
                    .linetype(value)
                    .map(|(name, handle)| PropertyEdit::Linetype { name, handle: Some(handle) })
                    .ok_or_else(|| {
                        crate::tf!("{}: linetype \"{}\" is not loaded.", command, value).into_owned()
                    })
            }
        }
        "LTSCALE" => value
            .parse::<f64>()
            .ok()
            .filter(|scale| scale.is_finite() && *scale > 0.0)
            .map(PropertyEdit::LinetypeScale)
            .ok_or_else(invalid),
        "COLOR" => chprop_colour(value).map(PropertyEdit::Color).ok_or_else(invalid),
        // TRANSPARENCY is a percentage from 0 to 90, as its prompt says.
        "TRANSPARENCY" => value
            .parse::<f64>()
            .ok()
            .filter(|percent| percent.is_finite() && (0.0..=90.0).contains(percent))
            .map(|percent| PropertyEdit::Transparency(Transparency::from_percent(percent / 100.0)))
            .ok_or_else(invalid),
        _ => Err(crate::tf!("{}: unknown property '{}'.", command, prop).into_owned()),
    }
}

/// The colour a CHPROP COLOR value names: ByLayer, ByBlock, one of the seven
/// standard names, or an ACI index from 1 to 255. Anything else is `None`, so
/// a value that would wrap or clamp is refused rather than painted.
pub fn chprop_colour(text: &str) -> Option<Color> {
    let word = text.trim().to_ascii_uppercase();
    Some(match word.as_str() {
        "BYLAYER" => Color::ByLayer,
        "BYBLOCK" => Color::ByBlock,
        "RED" => Color::Index(1),
        "YELLOW" => Color::Index(2),
        "GREEN" => Color::Index(3),
        "CYAN" => Color::Index(4),
        "BLUE" => Color::Index(5),
        "MAGENTA" => Color::Index(6),
        "WHITE" => Color::Index(7),
        number => match number.parse::<u16>().ok()? {
            index @ 1..=255 => Color::Index(index as u8),
            _ => return None,
        },
    })
}

/// The sub-prompts of the Properties keyword, one per property.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Field {
    Color,
    Elevation,
    Layer,
    Linetype,
    LinetypeScale,
    LineWeight,
    Thickness,
    Transparency,
    Annotative,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Stage {
    /// "Select objects:", until Enter.
    Select,
    /// "Specify change point or [Properties]:".
    ChangePoint,
    /// "Specify new circle radius <no change>:" for a circle in a set of several objects.
    CircleRadius,
    /// The prompts of a single TEXT object, after Enter at the change point.
    TextInsert,
    TextStyle,
    TextHeight,
    TextRotation,
    TextString,
    /// The prompts of a single block reference, after Enter at the change point.
    InsertPoint,
    InsertRotation,
    /// "Enter property to change [...]:", until Enter.
    Property,
    /// One property's value.
    Value(Field),
}

/// One object being changed: a working copy, and whether an edit wrote to it.
struct Work {
    handle: Handle,
    entity: EntityType,
    changed: bool,
}

pub struct ChangeCommand {
    stage: Stage,
    /// The selection as the driver last reported it, with the entities.
    selection: Vec<SelectionEntity>,
    /// The objects being changed. Edits write here and commit together at the end.
    work: Vec<Work>,
    /// Index into `work` of the TEXT or block reference an Enter-prompt run changes.
    edit_index: usize,
    /// The objects of a set of several that still take their prompts, in order.
    pending: Vec<usize>,
    /// LASTPOINT when the command started: the base of a typed distance at the change point.
    lastpoint: DVec3,
    /// Notes printed before the next prompt, such as "Change point ignored".
    notes: Vec<String>,
    tables: NameTables,
    /// ORTHOMODE: a LINE end moves along the axis from its fixed end.
    ortho: bool,
}

impl ChangeCommand {
    /// A CHANGE that gathers its selection first. `ortho` is the drawing's
    /// ORTHOMODE state; `tables` are the drawing's names.
    pub fn new(tables: NameTables, ortho: bool, lastpoint: DVec3) -> Self {
        Self {
            stage: Stage::Select,
            selection: Vec::new(),
            work: Vec::new(),
            edit_index: 0,
            pending: Vec::new(),
            lastpoint,
            notes: Vec::new(),
            tables,
            ortho,
        }
    }

    /// Starts the change at the change point on the selection already given.
    /// Does nothing when the selection is empty, so the command keeps gathering.
    pub fn begin_with_selection(&mut self) {
        if !self.selection.is_empty() {
            self.stage = Stage::ChangePoint;
        }
    }

    fn current(&self, index: usize) -> &EntityType {
        &self.work[index].entity
    }

    /// Wraps `result` so the pending notes print first.
    fn done(&mut self, result: CmdResult) -> CmdResult {
        let notes = std::mem::take(&mut self.notes);
        notes.into_iter().rev().fold(result, |result, note| CmdResult::Noted {
            result: Box::new(result),
            note,
        })
    }

    /// The change as one replacement per object that an edit wrote, in one undo step.
    fn finish(&mut self) -> CmdResult {
        // A justified TEXT's start point follows the height, style, rotation and
        // string that the prompts may have set after the point (W20-C).
        let layout = &self.tables.layout;
        for work in self.work.iter_mut().filter(|work| work.changed) {
            if let EntityType::Text(text) = &mut work.entity {
                refresh_justified_start(text, layout);
            }
        }
        let replacements: Vec<(Handle, Vec<EntityType>)> = self
            .work
            .iter()
            .filter(|work| work.changed)
            .map(|work| (work.handle, vec![work.entity.clone()]))
            .collect();
        let result = if replacements.is_empty() {
            CmdResult::Cancel
        } else {
            CmdResult::ReplaceMany(replacements, Vec::new())
        };
        self.done(result)
    }

    /// A point given at the change point, for the set's objects.
    fn change_point(&mut self, point: DVec3) -> CmdResult {
        let applicable = self.work.iter().any(|work| {
            matches!(
                work.entity,
                EntityType::Line(_)
                    | EntityType::Text(_)
                    | EntityType::Insert(_)
                    | EntityType::Circle(_)
            )
        });
        if !applicable {
            // Only objects the point cannot move (an ARC, a block): nothing changes.
            return self.done(CmdResult::Noted {
                result: Box::new(CmdResult::Cancel),
                note: crate::t!("No changeable object selected").into_owned(),
            });
        }
        if self.only_circles() {
            return self.change_circles(point);
        }
        if self.work.len() == 1 {
            return self.change_single(point);
        }
        self.change_mixed(point)
    }

    /// Circles alone: the point is on each circle, and its distance from the
    /// circle's centre is the new radius.
    fn change_circles(&mut self, point: DVec3) -> CmdResult {
        let bad = self.work.iter().any(|work| match &work.entity {
            EntityType::Circle(circle) => {
                let radius = (point.x - circle.center.x).hypot(point.y - circle.center.y);
                !(radius.is_finite() && radius > 0.0)
            }
            _ => false,
        });
        if bad {
            return CmdResult::ReportError(
                crate::t!("CHANGE: a circle's radius must be above zero.").into_owned(),
            );
        }
        for work in &mut self.work {
            if let EntityType::Circle(circle) = &mut work.entity {
                circle.radius = (point.x - circle.center.x).hypot(point.y - circle.center.y);
            }
            work.changed = true;
        }
        self.finish()
    }

    /// One object that is not a circle set: a LINE moves its end, a TEXT moves and
    /// then asks its properties, and a block reference moves and asks its rotation.
    fn change_single(&mut self, point: DVec3) -> CmdResult {
        let ortho = self.ortho;
        match self.work[0].entity {
            EntityType::Line(_) => {
                if let EntityType::Line(line) = &mut self.work[0].entity {
                    move_line_end(line, point, ortho);
                }
                self.work[0].changed = true;
                self.finish()
            }
            EntityType::Text(_) => {
                self.edit_index = 0;
                self.place_text(0, point);
                self.stage = Stage::TextStyle;
                self.done(CmdResult::NeedPoint)
            }
            EntityType::Insert(_) => {
                self.edit_index = 0;
                if let EntityType::Insert(insert) = &mut self.work[0].entity {
                    insert.insert_point = to_vector3(point);
                }
                self.work[0].changed = true;
                self.stage = Stage::InsertRotation;
                self.done(CmdResult::NeedPoint)
            }
            _ => CmdResult::Cancel,
        }
    }

    /// A set of several objects: the point moves each LINE's near end, and then each
    /// circle, TEXT or block reference asks its prompts after "Change point ignored".
    fn change_mixed(&mut self, point: DVec3) -> CmdResult {
        let ortho = self.ortho;
        for work in &mut self.work {
            if let EntityType::Line(line) = &mut work.entity {
                move_line_end(line, point, ortho);
                work.changed = true;
            }
        }
        self.pending = self.waiting_objects();
        self.next_group_or_finish()
    }

    /// The objects of a set of several that take prompts of their own: circles,
    /// TEXT and block references, in selection order.
    fn waiting_objects(&self) -> Vec<usize> {
        self.indices_where(|entity| {
            matches!(
                entity,
                EntityType::Circle(_) | EntityType::Text(_) | EntityType::Insert(_)
            )
        })
    }

    /// Whether every object in the set is a circle.
    fn only_circles(&self) -> bool {
        !self.work.is_empty()
            && self
                .work
                .iter()
                .all(|work| matches!(work.entity, EntityType::Circle(_)))
    }

    /// Starts the prompts of the next object still waiting, or finishes the change
    /// when none is left. Each one is preceded by "Change point ignored", because the
    /// point does not move it.
    fn next_group_or_finish(&mut self) -> CmdResult {
        if self.pending.is_empty() {
            return self.finish();
        }
        let index = self.pending.remove(0);
        self.edit_index = index;
        self.notes
            .push(crate::t!("Change point ignored").into_owned());
        self.stage = match self.current(index) {
            EntityType::Circle(_) => Stage::CircleRadius,
            EntityType::Insert(_) => Stage::InsertPoint,
            _ => Stage::TextInsert,
        };
        self.done(CmdResult::NeedPoint)
    }

    /// The positions in `work` of the objects `wanted` picks.
    fn indices_where(&self, wanted: impl Fn(&EntityType) -> bool) -> Vec<usize> {
        self.work
            .iter()
            .enumerate()
            .filter(|(_, work)| wanted(&work.entity))
            .map(|(index, _)| index)
            .collect()
    }

    /// Sets a TEXT's anchor at `point`: its alignment point when it is justified
    /// (the start point follows from the layout), otherwise its insertion point.
    fn place_text(&mut self, index: usize, point: DVec3) {
        let layout = &self.tables.layout;
        let work = &mut self.work[index];
        match &mut work.entity {
            EntityType::Text(text) => {
                if anchored_on_alignment(text) {
                    text.alignment_point = Some(to_vector3(point));
                    refresh_justified_start(text, layout);
                } else {
                    text.insertion_point = to_vector3(point);
                }
            }
            _ => return,
        }
        work.changed = true;
    }

    /// A typed number at the change point of circles alone: their radius.
    fn change_point_number(&mut self, radius: f64) -> CmdResult {
        if !self.only_circles() {
            return CmdResult::ReportError(
                crate::t!("CHANGE: give a change point, or Properties.").into_owned(),
            );
        }
        if !(radius.is_finite() && radius > 0.0) {
            return CmdResult::ReportError(
                crate::t!("CHANGE: a circle's radius must be above zero.").into_owned(),
            );
        }
        for work in &mut self.work {
            if let EntityType::Circle(circle) = &mut work.entity {
                circle.radius = radius;
            }
            work.changed = true;
        }
        self.finish()
    }

    /// Sets the radius of the circle whose prompt is current. `radius_for` gives it
    /// from the circle: the distance to a point, or a typed value. It must be above zero.
    fn set_current_radius(
        &mut self,
        radius_for: impl Fn(&codec::entities::Circle) -> f64,
    ) -> CmdResult {
        let index = self.edit_index;
        let EntityType::Circle(circle) = &self.work[index].entity else {
            return self.next_group_or_finish();
        };
        let radius = radius_for(circle);
        if !(radius.is_finite() && radius > 0.0) {
            return CmdResult::ReportError(
                crate::t!("CHANGE: a circle's radius must be above zero.").into_owned(),
            );
        }
        if let EntityType::Circle(circle) = &mut self.work[index].entity {
            circle.radius = radius;
        }
        self.work[index].changed = true;
        self.next_group_or_finish()
    }

    /// Enter at the change point gives no point. The LINEs stay, and each object that
    /// takes a point asks its prompts as a point would. A single TEXT or block
    /// reference asks its insertion point first.
    fn change_point_enter(&mut self) -> CmdResult {
        if self.work.len() > 1 && !self.only_circles() {
            self.pending = self.waiting_objects();
            return self.next_group_or_finish();
        }
        match self.work.first().map(|work| &work.entity) {
            Some(EntityType::Text(_)) => {
                self.edit_index = 0;
                self.stage = Stage::TextInsert;
                CmdResult::NeedPoint
            }
            Some(EntityType::Insert(_)) => {
                self.edit_index = 0;
                self.stage = Stage::InsertPoint;
                CmdResult::NeedPoint
            }
            _ => CmdResult::Cancel,
        }
    }

    /// Applies one Properties value to every object. An error changes nothing.
    fn apply_field(&mut self, field: Field, text: &str) -> Result<(), String> {
        let text = text.trim();
        match field {
            Field::Color => {
                let upper = text.to_ascii_uppercase();
                if upper.starts_with("TRUECOLOR") || upper.starts_with("COLORBOOK") || upper.starts_with("COLOURBOOK") {
                    return Err(crate::t!("CHANGE: Truecolor and colour book are not supported yet.").into_owned());
                }
                let edit = style_property_edit(&self.tables, "CHANGE", "COLOR", text)?;
                self.write_all(&edit);
            }
            Field::Layer => {
                let edit = style_property_edit(&self.tables, "CHANGE", "LAYER", text)?;
                self.write_all(&edit);
            }
            Field::Linetype => {
                let edit = style_property_edit(&self.tables, "CHANGE", "LINETYPE", text)?;
                self.write_all(&edit);
            }
            Field::LinetypeScale => {
                let edit = style_property_edit(&self.tables, "CHANGE", "LTSCALE", text)?;
                self.write_all(&edit);
            }
            Field::Transparency => {
                let edit = if text.eq_ignore_ascii_case("ByLayer") {
                    PropertyEdit::Transparency(Transparency::ByLayer)
                } else {
                    style_property_edit(&self.tables, "CHANGE", "TRANSPARENCY", text)?
                };
                self.write_all(&edit);
            }
            Field::LineWeight => {
                let weight = parse_lineweight(text).ok_or_else(|| {
                    crate::t!("CHANGE: lineweight must be ByLayer, ByBlock, Default or a standard weight from 0 to 2.11 mm.")
                        .into_owned()
                })?;
                self.write_all(&PropertyEdit::LineWeight(weight));
            }
            Field::Elevation => {
                let z = parse_finite(text).ok_or_else(|| crate::t!("CHANGE: elevation must be a number.").into_owned())?;
                self.write_elevation(z);
            }
            Field::Thickness => {
                let thickness =
                    parse_finite(text).ok_or_else(|| crate::t!("CHANGE: thickness must be a number.").into_owned())?;
                self.write_thickness(thickness);
            }
            Field::Annotative => match text.to_ascii_uppercase().as_str() {
                "" | "NO" | "N" => {}
                "YES" | "Y" => {
                    // A LINE or circle cannot be annotative, so Yes changes nothing there.
                    // The annotative types TYREX keeps are not changed yet.
                    let capable = self.work.iter().any(|work| {
                        matches!(
                            work.entity,
                            EntityType::Text(_)
                                | EntityType::MText(_)
                                | EntityType::MultiLeader(_)
                                | EntityType::AttributeEntity(_)
                                | EntityType::AttributeDefinition(_)
                        )
                    });
                    if capable {
                        return Err(crate::t!("CHANGE: Annotative is not supported for text or multileaders yet.")
                            .into_owned());
                    }
                }
                _ => return Err(crate::t!("CHANGE: enter Yes or No.").into_owned()),
            },
        }
        Ok(())
    }

    fn write_all(&mut self, edit: &PropertyEdit) {
        for work in &mut self.work {
            apply_property_edit(&mut work.entity, edit);
            work.changed = true;
        }
    }

    /// Writes an elevation to the types that have one, and notes the rest.
    fn write_elevation(&mut self, z: f64) {
        let mut skipped = 0usize;
        for work in &mut self.work {
            if set_elevation(&mut work.entity, z) {
                work.changed = true;
            } else {
                skipped += 1;
            }
        }
        if skipped > 0 {
            self.notes.push(crate::tf!("CHANGE: {} object(s) have no elevation; they are unchanged.", skipped).into_owned());
        }
    }

    fn write_thickness(&mut self, thickness: f64) {
        let mut skipped = 0usize;
        for work in &mut self.work {
            if set_thickness(&mut work.entity, thickness) {
                work.changed = true;
            } else {
                skipped += 1;
            }
        }
        if skipped > 0 {
            self.notes.push(crate::tf!("CHANGE: {} object(s) have no thickness; they are unchanged.", skipped).into_owned());
        }
    }

    /// The default a value prompt shows: the first object's current value.
    fn field_default(&self, field: Field) -> String {
        let Some(work) = self.work.first() else {
            return String::new();
        };
        let common = work.entity.common();
        match field {
            Field::Color => "BYLAYER".to_string(),
            Field::Elevation => format!("{:.4}", elevation_of(&work.entity).unwrap_or(0.0)),
            Field::Layer => common.layer.clone(),
            Field::Linetype => {
                if common.linetype.is_empty() {
                    "ByLayer".to_string()
                } else {
                    common.linetype.clone()
                }
            }
            Field::LinetypeScale => format!("{:.4}", common.linetype_scale),
            Field::LineWeight => lineweight_text(common.line_weight),
            Field::Thickness => format!("{:.4}", thickness_of(&work.entity).unwrap_or(0.0)),
            Field::Transparency => "ByLayer".to_string(),
            Field::Annotative => "No".to_string(),
        }
    }

    fn value_prompt(&self, field: Field) -> String {
        let default = self.field_default(field);
        match field {
            Field::Color => crate::t!("New color [Truecolor/COlorbook] <BYLAYER>:").into_owned(),
            Field::Elevation => format!("Specify new elevation <{default}>:"),
            Field::Layer => format!("Enter new layer name <{default}>:"),
            Field::Linetype => format!("Enter new linetype name <{default}>:"),
            Field::LinetypeScale => format!("Specify new linetype scale <{default}>:"),
            Field::LineWeight => format!("Enter new lineweight <{default}>:"),
            Field::Thickness => format!("Specify new thickness <{default}>:"),
            Field::Transparency => format!("Specify transparency value <{default}>:"),
            Field::Annotative => "Make Annotative? [Yes/No] <No>:".to_string(),
        }
    }
}

/// The Properties keyword: its full name or AutoCAD's short form.
fn property_field(word: &str) -> Option<Field> {
    Some(match word.to_ascii_uppercase().as_str() {
        "COLOR" | "C" => Field::Color,
        "ELEV" | "E" => Field::Elevation,
        "LAYER" | "LA" => Field::Layer,
        "LTYPE" | "LT" | "LINETYPE" => Field::Linetype,
        "LTSCALE" | "S" => Field::LinetypeScale,
        "LWEIGHT" | "LW" => Field::LineWeight,
        "THICKNESS" | "T" => Field::Thickness,
        "TRANSPARENCY" | "TR" => Field::Transparency,
        "ANNOTATIVE" | "AN" => Field::Annotative,
        _ => return None,
    })
}

fn parse_finite(text: &str) -> Option<f64> {
    text.trim().parse::<f64>().ok().filter(|value| value.is_finite())
}

/// ByLayer (-1), ByBlock (-2), Default (-3), or a standard weight in millimetres.
fn parse_lineweight(text: &str) -> Option<LineWeight> {
    match text.trim().to_ascii_uppercase().as_str() {
        "BYLAYER" => Some(LineWeight::ByLayer),
        "BYBLOCK" => Some(LineWeight::ByBlock),
        "DEFAULT" => Some(LineWeight::Default),
        other => {
            let mm = other.parse::<f64>().ok().filter(|mm| mm.is_finite() && (0.0..=2.11).contains(mm))?;
            let value = (mm * 100.0).round() as i16;
            match LineWeight::Value(value).to_dwg_index() < 24 {
                true => Some(LineWeight::Value(value)),
                false => None,
            }
        }
    }
}

fn lineweight_text(weight: LineWeight) -> String {
    match weight {
        LineWeight::ByLayer => "ByLayer".to_string(),
        LineWeight::ByBlock => "ByBlock".to_string(),
        LineWeight::Default => "Default".to_string(),
        LineWeight::Value(value) => format!("{:.2} mm", f64::from(value) / 100.0),
    }
}

/// Whether a TEXT is anchored on its alignment point: every justification but
/// plain Left/Baseline, and not Aligned or Fit, whose two points both stay live.
fn anchored_on_alignment(text: &codec::entities::Text) -> bool {
    use codec::entities::{TextHorizontalAlignment as H, TextVerticalAlignment as V};
    !matches!(
        (text.horizontal_alignment, text.vertical_alignment),
        (H::Left, V::Baseline)
    ) && !matches!(text.horizontal_alignment, H::Aligned | H::Fit)
}

/// The start point a justified TEXT takes from its alignment point. The layout
/// places the run from the anchor, so the start point is the anchor plus this
/// offset, for the text's height, style, rotation and string (W20-C).
fn justification_offset(text: &codec::entities::Text, layout: &CadDocument) -> [f64; 2] {
    let mut probe = text.clone();
    probe.alignment_point = Some(codec::types::Vector3::ZERO);
    probe.insertion_point = codec::types::Vector3::ZERO;
    crate::entities::text::text_run_placement_at_scale(&probe, layout, 1.0).origin
}

/// Recomputes a justified TEXT's start point from its alignment point. A text
/// without an alignment point, or plain Left text, keeps its insertion point.
fn refresh_justified_start(text: &mut codec::entities::Text, layout: &CadDocument) {
    if !anchored_on_alignment(text) {
        return;
    }
    let Some(anchor) = text.alignment_point else {
        return;
    };
    let offset = justification_offset(text, layout);
    text.insertion_point =
        codec::types::Vector3::new(anchor.x + offset[0], anchor.y + offset[1], anchor.z);
}

fn to_vector3(point: DVec3) -> codec::types::Vector3 {
    codec::types::Vector3::new(point.x, point.y, point.z)
}

fn from_vector3(v: &codec::types::Vector3) -> DVec3 {
    DVec3::new(v.x, v.y, v.z)
}

/// Moves the end of a LINE nearer to `point`. With ORTHOMODE the moved end is
/// projected from the fixed end along the axis the point lies further along.
fn move_line_end(line: &mut codec::entities::Line, point: DVec3, ortho: bool) {
    let start = from_vector3(&line.start);
    let end = from_vector3(&line.end);
    let moves_start = (start - point).length_squared() <= (end - point).length_squared();
    let (fixed, moved) = if moves_start { (end, &mut line.start) } else { (start, &mut line.end) };
    let target = if ortho {
        let d = point - fixed;
        if d.x.abs() >= d.y.abs() {
            DVec3::new(point.x, fixed.y, point.z)
        } else {
            DVec3::new(fixed.x, point.y, point.z)
        }
    } else {
        point
    };
    *moved = to_vector3(target);
}

/// The elevation an object has, if its type has one.
fn elevation_of(entity: &EntityType) -> Option<f64> {
    match entity {
        EntityType::Line(line) => Some(line.start.z),
        EntityType::Circle(circle) => Some(circle.center.z),
        EntityType::Arc(arc) => Some(arc.center.z),
        EntityType::Text(text) => Some(text.insertion_point.z),
        EntityType::Insert(insert) => Some(insert.insert_point.z),
        EntityType::LwPolyline(polyline) => Some(polyline.elevation),
        _ => None,
    }
}

/// Sets the elevation of an object whose type has one. `false` for the rest.
fn set_elevation(entity: &mut EntityType, z: f64) -> bool {
    match entity {
        EntityType::Line(line) => {
            line.start.z = z;
            line.end.z = z;
        }
        EntityType::Circle(circle) => circle.center.z = z,
        EntityType::Arc(arc) => arc.center.z = z,
        EntityType::Text(text) => text.insertion_point.z = z,
        EntityType::Insert(insert) => insert.insert_point.z = z,
        EntityType::LwPolyline(polyline) => polyline.elevation = z,
        _ => return false,
    }
    true
}

/// The thickness an object has, if its type has one.
fn thickness_of(entity: &EntityType) -> Option<f64> {
    match entity {
        EntityType::Line(line) => Some(line.thickness),
        EntityType::Circle(circle) => Some(circle.thickness),
        EntityType::Arc(arc) => Some(arc.thickness),
        EntityType::Text(text) => Some(text.thickness),
        EntityType::LwPolyline(polyline) => Some(polyline.thickness),
        _ => None,
    }
}

/// Sets the thickness of an object whose type has one. `false` for the rest.
fn set_thickness(entity: &mut EntityType, thickness: f64) -> bool {
    match entity {
        EntityType::Line(line) => line.thickness = thickness,
        EntityType::Circle(circle) => circle.thickness = thickness,
        EntityType::Arc(arc) => arc.thickness = thickness,
        EntityType::Text(text) => text.thickness = thickness,
        EntityType::LwPolyline(polyline) => polyline.thickness = thickness,
        _ => return false,
    }
    true
}

/// Degrees for display, without trailing zeros: 0 for 0, 30 for 30 degrees.
fn degrees_text(radians: f64) -> String {
    let text = format!("{:.4}", radians.to_degrees());
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

impl CadCommand for ChangeCommand {
    fn name(&self) -> &'static str {
        "CHANGE"
    }

    fn prompt(&self) -> String {
        match self.stage {
            Stage::Select => crate::t!("Select objects:").into_owned(),
            Stage::ChangePoint => crate::t!("Specify change point or [Properties]:").into_owned(),
            Stage::CircleRadius => crate::t!("Specify new circle radius <no change>:").into_owned(),
            Stage::TextInsert => crate::t!("Specify new text insertion point <no change>:").into_owned(),
            Stage::TextStyle => {
                let style = match self.current(self.edit_index) {
                    EntityType::Text(text) => text.style.clone(),
                    _ => String::new(),
                };
                format!("Enter new text style <{style}>:")
            }
            Stage::TextHeight => {
                let height = match self.current(self.edit_index) {
                    EntityType::Text(text) => text.height,
                    _ => 0.0,
                };
                format!("Specify new height <{height:.4}>:")
            }
            Stage::TextRotation => {
                let rotation = match self.current(self.edit_index) {
                    EntityType::Text(text) => text.rotation,
                    _ => 0.0,
                };
                format!("Specify new rotation angle <{}>:", degrees_text(rotation))
            }
            Stage::TextString => {
                let value = match self.current(self.edit_index) {
                    EntityType::Text(text) => text.value.clone(),
                    _ => String::new(),
                };
                format!("Enter new text <{value}>:")
            }
            Stage::InsertPoint => crate::t!("Specify new block insertion point <no change>:").into_owned(),
            Stage::InsertRotation => {
                let rotation = match self.current(self.edit_index) {
                    EntityType::Insert(insert) => insert.rotation,
                    _ => 0.0,
                };
                format!("Specify new block rotation angle <{}>:", degrees_text(rotation))
            }
            Stage::Property => crate::t!(
                "Enter property to change [Color/Elev/LAyer/LType/ltScale/LWeight/Thickness/TRansparency/Material/Annotative]:"
            )
            .into_owned(),
            Stage::Value(field) => self.value_prompt(field),
        }
    }

    fn distance_base_point(&self) -> Option<DVec3> {
        Some(self.lastpoint)
    }

    fn input_kind(&self) -> crate::command::InputKind {
        // The prompts that take a point read typed coordinates as points. A typed
        // number at them is a distance, or a radius where a radius is asked.
        match self.stage {
            Stage::ChangePoint | Stage::CircleRadius | Stage::TextInsert | Stage::InsertPoint => {
                crate::command::InputKind::Point
            }
            _ => crate::command::InputKind::SingleToken,
        }
    }

    fn options(&self) -> Vec<CmdOption> {
        match self.stage {
            Stage::ChangePoint => vec![CmdOption::new("Properties", "Properties")],
            _ => Vec::new(),
        }
    }

    fn wants_text_input(&self) -> bool {
        self.stage != Stage::Select
    }

    fn is_selection_gathering(&self) -> bool {
        self.stage == Stage::Select
    }

    fn selection_entities_exclude_locked(&self) -> bool {
        true
    }

    fn inject_selection_entities(&mut self, entities: Vec<SelectionEntity>) {
        // Only the gathered selection is taken; later picks at a prompt do not
        // replace the objects an edit is already changing.
        if self.stage != Stage::Select {
            return;
        }
        self.work = entities
            .iter()
            .map(|entity| Work {
                handle: entity.handle,
                entity: entity.entity.clone(),
                changed: false,
            })
            .collect();
        self.selection = entities;
    }

    fn on_selection_complete(&mut self, _handles: Vec<Handle>) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_point(&mut self, point: DVec3) -> CmdResult {
        match self.stage {
            Stage::ChangePoint => self.change_point(point),
            Stage::CircleRadius => self.set_current_radius(|circle| {
                (point.x - circle.center.x).hypot(point.y - circle.center.y)
            }),
            Stage::TextInsert => {
                self.place_text(self.edit_index, point);
                self.stage = Stage::TextStyle;
                self.done(CmdResult::NeedPoint)
            }
            Stage::InsertPoint => {
                if let EntityType::Insert(insert) = &mut self.work[self.edit_index].entity {
                    insert.insert_point = to_vector3(point);
                    self.work[self.edit_index].changed = true;
                }
                self.stage = Stage::InsertRotation;
                self.done(CmdResult::NeedPoint)
            }
            _ => CmdResult::NeedPoint,
        }
    }

    fn on_enter(&mut self) -> CmdResult {
        match self.stage {
            Stage::Select => {
                if self.selection.is_empty() {
                    return CmdResult::Cancel;
                }
                self.stage = Stage::ChangePoint;
                CmdResult::NeedPoint
            }
            Stage::ChangePoint => self.change_point_enter(),
            Stage::CircleRadius => self.next_group_or_finish(),
            Stage::TextInsert => {
                self.stage = Stage::TextStyle;
                self.done(CmdResult::NeedPoint)
            }
            Stage::TextStyle => {
                self.stage = Stage::TextHeight;
                CmdResult::NeedPoint
            }
            Stage::TextHeight => {
                self.stage = Stage::TextRotation;
                CmdResult::NeedPoint
            }
            Stage::TextRotation => {
                self.stage = Stage::TextString;
                CmdResult::NeedPoint
            }
            Stage::TextString => self.next_group_or_finish(),
            Stage::InsertPoint => {
                self.stage = Stage::InsertRotation;
                CmdResult::NeedPoint
            }
            Stage::InsertRotation => self.next_group_or_finish(),
            Stage::Property => self.finish(),
            Stage::Value(_) => {
                self.stage = Stage::Property;
                CmdResult::NeedPoint
            }
        }
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let text = text.trim();
        Some(match self.stage {
            Stage::Select => return None,
            Stage::ChangePoint => {
                if text.eq_ignore_ascii_case("PROPERTIES") || text.eq_ignore_ascii_case("P") {
                    self.stage = Stage::Property;
                    CmdResult::NeedPoint
                } else if let Some(number) = parse_finite(text) {
                    if self.only_circles() {
                        self.change_point_number(number)
                    } else {
                        // In a set of other objects a typed distance is a point: the app
                        // measures it from the last point toward the cursor.
                        return None;
                    }
                } else {
                    CmdResult::ReportError(
                        crate::t!("CHANGE: give a change point, or Properties.").into_owned(),
                    )
                }
            }
            Stage::CircleRadius => match parse_finite(text) {
                Some(radius) => self.set_current_radius(|_| radius),
                None => CmdResult::ReportError(
                    crate::t!("CHANGE: give a point or a radius for the circle.").into_owned(),
                ),
            },
            Stage::TextInsert | Stage::InsertPoint => {
                // A typed distance is a point, measured by the app's direct-distance entry.
                if parse_finite(text).is_some() {
                    return None;
                }
                CmdResult::ReportError(
                    crate::t!("CHANGE: give a point for the new insertion point.").into_owned(),
                )
            }
            Stage::TextStyle => match self.tables.text_style(text) {
                Some(name) => {
                    if let EntityType::Text(text_entity) = &mut self.work[self.edit_index].entity {
                        text_entity.style = name;
                        self.work[self.edit_index].changed = true;
                    }
                    self.stage = Stage::TextHeight;
                    self.done(CmdResult::NeedPoint)
                }
                None => CmdResult::ReportError(
                    crate::tf!("CHANGE: text style \"{}\" is not defined.", text).into_owned(),
                ),
            },
            Stage::TextHeight => match parse_finite(text).filter(|height| *height > 0.0) {
                Some(height) => {
                    if let EntityType::Text(text_entity) = &mut self.work[self.edit_index].entity {
                        text_entity.height = height;
                        self.work[self.edit_index].changed = true;
                    }
                    self.stage = Stage::TextRotation;
                    self.done(CmdResult::NeedPoint)
                }
                None => CmdResult::ReportError(
                    crate::t!("CHANGE: height must be a number above zero.").into_owned(),
                ),
            },
            Stage::TextRotation => match parse_finite(text) {
                Some(degrees) => {
                    if let EntityType::Text(text_entity) = &mut self.work[self.edit_index].entity {
                        text_entity.rotation = degrees.to_radians();
                        self.work[self.edit_index].changed = true;
                    }
                    self.stage = Stage::TextString;
                    self.done(CmdResult::NeedPoint)
                }
                None => CmdResult::ReportError(crate::t!("CHANGE: rotation must be a number.").into_owned()),
            },
            Stage::TextString => {
                if let EntityType::Text(text_entity) = &mut self.work[self.edit_index].entity {
                    text_entity.value = text.to_string();
                    self.work[self.edit_index].changed = true;
                }
                self.next_group_or_finish()
            }
            Stage::InsertRotation => match parse_finite(text) {
                Some(degrees) => {
                    if let EntityType::Insert(insert) = &mut self.work[self.edit_index].entity {
                        insert.rotation = degrees.to_radians();
                        self.work[self.edit_index].changed = true;
                    }
                    self.next_group_or_finish()
                }
                None => CmdResult::ReportError(crate::t!("CHANGE: rotation must be a number.").into_owned()),
            },
            Stage::Property => {
                if text.eq_ignore_ascii_case("MATERIAL") || text.eq_ignore_ascii_case("M") {
                    CmdResult::ReportError(
                        crate::t!("CHANGE: Material is not kept on objects in TYREX.").into_owned(),
                    )
                } else {
                    match property_field(text) {
                        Some(field) => {
                            self.stage = Stage::Value(field);
                            CmdResult::NeedPoint
                        }
                        None => CmdResult::ReportError(
                            crate::t!("CHANGE: enter a property from the list.").into_owned(),
                        ),
                    }
                }
            }
            Stage::Value(field) => match self.apply_field(field, text) {
                Ok(()) => {
                    self.stage = Stage::Property;
                    self.done(CmdResult::NeedPoint)
                }
                Err(message) => CmdResult::ReportError(message),
            },
        })
    }
}
