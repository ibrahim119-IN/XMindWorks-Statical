// The grip-edit prompt of an associative array and ARRAYEDIT, as AutoCAD words
// them (probed in AutoCAD 2027):
//   Select grip to edit array or [ASsociative/Base point/...]<eXit>:   (after ARRAYRECT,
//       ARRAYPOLAR, ARRAYPATH make one)
//   Enter an option [Source/REPlace/Base point/...] <eXit>:           (ARRAYEDIT)
//
// Each option asks its own prompts (a count, a distance, an elevation, ...). The
// answers go to a draft; when the option's last prompt is answered the array is
// regenerated from the same layout construction as creation, as one undo step.
// Enter keeps a prompt's current value; eXit ends the command.

use codec::{EntityType, Handle};
use glam::DVec3;

use crate::command::{CadCommand, CmdResult, DynField};
use crate::entities::common::{square_grip, triangle_grip};
use crate::entities::curve::entity_curve_xy;
use crate::scene::array_assoc::{
    polar_angle_between, polar_placements, rectangular_placements, rotate_z, ArrayItemPicks,
    ArrayKind, ArrayLayout, ArrayParams, ArrayRecord, ArrayReplaceTarget,
};
use crate::scene::model::object::{GripApply, GripDef, GripMenuAction, GripMenuItem};
use crate::scene::model::wire_model::WireModel;

use super::array::{
    array_items_within_limit, divided_spacing, path_array_placements, path_lies_in_xy_plane,
    path_max_items, MAX_ARRAY_ITEMS,
};

inventory::submit!(crate::command::CommandRegistration {
    names: &["ARRAYEDIT"]
});

/// Whether the prompt is the grip edit that follows creation, or ARRAYEDIT.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EditMode {
    Grip,
    ArrayEdit,
}

/// One answer an option asks for. Chained answers carry the values already
/// given, so the next prompt can show them.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Field {
    CountRows,
    CountColumns,
    SpacingRows,
    SpacingColumns,
    Rows,
    RowSpacing { rows: u32 },
    RowElevation { rows: u32 },
    Columns,
    ColumnSpacing,
    Levels,
    LevelSpacing,
    Items,
    ItemsDistance,
    AngleBetween,
    FillAngle,
    RotateItems,
    AlignItems,
    Method,
    Associative,
    /// Z direction of a path array's items: maintained from the source, or not.
    ZDirection,
    /// REPlace: the objects picked become the replacement.
    ReplaceObjects,
    /// REPlace: the base point of the replacement objects, or Enter for their centre.
    ReplaceBase,
    /// REPlace: the items picked, or Source objects, that the replacement takes.
    ReplaceTargets,
    /// Source: the item picked, whose source opens for editing.
    SourceItem,
    BasePoint,
    /// Tangent direction of a path array: the first point of the tangent vector,
    /// or Normal for the path's normal at its start.
    TangentFirst,
    /// The second point of the tangent vector, after `first`.
    TangentSecond {
        first: DVec3,
    },
}

/// The array at `insert`, edited at its prompt.
pub struct ArrayEditCommand {
    command: &'static str,
    mode: EditMode,
    insert: Handle,
    /// The array as the drawing holds it.
    params: ArrayParams,
    base: DVec3,
    anchor: DVec3,
    /// The parameters an option is answering; committed when it completes.
    draft: ArrayParams,
    /// The path curve of a path array, which its items are placed along.
    path: Option<EntityType>,
    step: Option<Field>,
    /// The objects picked for REPlace, in pick order.
    replace_picks: Vec<Handle>,
    /// REPlace: the base point of the replacement objects; `None` for their centre.
    replace_base: Option<DVec3>,
    /// REPlace: the items picked, and Source when the source is replaced.
    replace_targets: Vec<ArrayReplaceTarget>,
    /// The geometry picks on the items are tested against; `None` for grip edits.
    picks: Option<ArrayItemPicks>,
    /// Whether this session opened its undo group, which ends with the command.
    owns_group: bool,
    total_spacing: bool,
    expression: bool,
}

/// The spacing a divided path array takes along `path`: its length shared among
/// `items`. Refused when there is no path with a length or too few items. (M3-015)
fn divided_spacing_along(path: Option<&EntityType>, items: u32) -> Result<f64, String> {
    path.and_then(|path| divided_spacing(path, items)).ok_or_else(|| {
        crate::t!("ARRAYEDIT: Divide needs a path with a length and at least two items.").into_owned()
    })
}

/// The options this array edit does not offer yet: named in the message.
fn unsupported(option: &str) -> CmdResult {
    CmdResult::ReportError(
        crate::tf!("ARRAYEDIT: {option} is not supported yet.", option = option).into_owned(),
    )
}

fn not_an_option() -> CmdResult {
    CmdResult::ReportError(
        crate::t!("Select an option from the list, or press Enter to finish.").into_owned(),
    )
}

/// A typed count, or `None` for Enter (keep the current value). Counts are
/// whole numbers of at least `minimum`.
fn typed_count(text: &str, minimum: u32) -> Result<Option<u32>, CmdResult> {
    if text.is_empty() {
        return Ok(None);
    }
    match text.parse::<u32>() {
        Ok(value) if value >= minimum => Ok(Some(value)),
        _ => Err(CmdResult::ReportError(
            crate::tf!("Enter a whole number of {} or more.", minimum).into_owned(),
        )),
    }
}

/// A typed length, or `None` for Enter.
fn typed_length(text: &str) -> Result<Option<f64>, CmdResult> {
    if text.is_empty() {
        return Ok(None);
    }
    crate::entities::common::parse_typed_length(text)
        .map(Some)
        .ok_or_else(|| {
            CmdResult::ReportError(
                crate::tf!("Enter a spacing as a number, such as 2.5 or 9 1/2.").into_owned(),
            )
        })
}

/// A typed angle in radians, or `None` for Enter.
fn typed_angle(text: &str) -> Result<Option<f64>, CmdResult> {
    if text.is_empty() {
        return Ok(None);
    }
    crate::entities::common::parse_typed_angle(text)
        .map(Some)
        .ok_or_else(|| {
            CmdResult::ReportError(
                crate::tf!("Enter an angle, such as 360 or 90d30'.").into_owned(),
            )
        })
}

/// A Yes or No answer, or `None` for Enter.
fn typed_yes_no(text: &str) -> Result<Option<bool>, CmdResult> {
    match text.to_ascii_uppercase().as_str() {
        "" => Ok(None),
        "Y" | "YES" => Ok(Some(true)),
        "N" | "NO" => Ok(Some(false)),
        _ => Err(CmdResult::ReportError(
            crate::tf!("Enter Yes or No.").into_owned(),
        )),
    }
}

impl ArrayEditCommand {
    /// The command for the array described by `record`. `path` is the curve a
    /// path array follows, `None` for the other arrays.
    pub(crate) fn new(
        command: &'static str,
        mode: EditMode,
        record: &ArrayRecord,
        path: Option<EntityType>,
    ) -> Self {
        Self {
            command,
            mode,
            insert: record.insert,
            params: record.params.clone(),
            base: record.base,
            anchor: record.anchor,
            draft: record.params.clone(),
            path,
            step: None,
            replace_picks: Vec::new(),
            replace_base: None,
            replace_targets: Vec::new(),
            picks: None,
            owns_group: false,
            total_spacing: false,
            expression: false,
        }
    }

    /// The ARRAYEDIT session: the item picks REPlace and Source resolve against, and
    /// whether the session opened its undo group (which then ends with the command).
    pub(crate) fn with_item_picks(mut self, picks: ArrayItemPicks, owns_group: bool) -> Self {
        self.picks = Some(picks);
        self.owns_group = owns_group;
        self
    }

    /// The location of the item whose INSERT the pick reported, when the session has picks.
    fn item_location(&self, item: Handle) -> Option<[i32; 3]> {
        self.picks.as_ref()?.location_of(item)
    }

    /// The layout the parameters describe, with the array's anchor kept.
    fn layout(&self, params: &ArrayParams, base: DVec3) -> Result<ArrayLayout, String> {
        if !array_items_within_limit(&[params.item_count()]) {
            return Err(
                crate::tf!("Array size exceeds the limit of {} items.", MAX_ARRAY_ITEMS)
                    .into_owned(),
            );
        }
        let placements = match params {
            ArrayParams::Rectangular {
                columns,
                column_spacing,
                angle,
                ..
            } => rectangular_placements(
                *columns,
                *column_spacing,
                *angle,
                params.stacking(),
                base - self.anchor,
            ),
            ArrayParams::Polar {
                items,
                fill_angle,
                rotate_items,
                axis,
                ..
            } => polar_placements(
                *items,
                *fill_angle,
                *rotate_items,
                self.anchor,
                base,
                *axis,
                params.stacking(),
            ),
            ArrayParams::Path {
                items,
                item_spacing,
                align_items,
                divide,
                tangent,
                ..
            } => {
                let Some(path) = self.path.as_ref() else {
                    return Err(crate::t!(
                        "ARRAYEDIT: the path curve of this array is not in the drawing."
                    )
                    .into_owned());
                };
                // A divided array shares the path's current length among its items.
                let spacing = if *divide {
                    divided_spacing(path, *items).ok_or_else(|| {
                        crate::t!("ARRAYEDIT: Divide needs a path with a length and at least two items.")
                            .into_owned()
                    })?
                } else {
                    *item_spacing
                };
                path_array_placements(
                    path,
                    base,
                    self.anchor,
                    *items,
                    spacing,
                    *align_items,
                    *tangent,
                    params.stacking(),
                )
                .ok_or_else(|| {
                    crate::t!("ARRAYEDIT: the items do not fit along the path.").into_owned()
                })?
            }
        };
        Ok(ArrayLayout {
            params: params.clone(),
            base,
            anchor: self.anchor,
            placements,
        })
    }

    /// Commits the draft: the array is regenerated and the option is complete.
    /// On an error the draft and the prompt stay, so the answer can be retyped.
    fn commit(&mut self) -> CmdResult {
        let draft = self.draft.clone();
        match self.layout(&draft, self.base) {
            Ok(layout) => {
                self.params = draft;
                self.step = None;
                CmdResult::RegenerateAssociativeArray {
                    command: self.command,
                    insert: self.insert,
                    layout,
                }
            }
            Err(message) => CmdResult::ReportError(message),
        }
    }

    /// Ends the option in progress without a change.
    fn finish_option(&mut self) -> CmdResult {
        self.step = None;
        self.total_spacing = false;
        self.expression = false;
        self.draft = self.params.clone();
        self.replace_picks.clear();
        self.replace_base = None;
        self.replace_targets.clear();
        CmdResult::NeedPoint
    }

    /// Ends REPlace with what it has picked: the replacement goes to the drawing and
    /// the command returns to its prompt. Nothing picked changes nothing.
    fn apply_replace(&mut self) -> CmdResult {
        let objects = std::mem::take(&mut self.replace_picks);
        let targets = std::mem::take(&mut self.replace_targets);
        let base = self.replace_base.take();
        self.step = None;
        if targets.is_empty() || objects.is_empty() {
            return CmdResult::NeedPoint;
        }
        CmdResult::ReplaceArrayItems {
            command: self.command,
            insert: self.insert,
            objects,
            base,
            targets,
        }
    }

    /// The spacing a divided path array takes: its path's length shared among
    /// `items` items. Refused when the path has no length or too few items. (M3-015)
    fn divided_spacing_for(&self, items: u32) -> Result<f64, String> {
        divided_spacing_along(self.path.as_ref(), items)
    }

    /// Sets the draft path array's tangent direction (an absolute angle) and
    /// regenerates the array.
    fn set_tangent(&mut self, tangent: f64) -> CmdResult {
        if let ArrayParams::Path {
            tangent: stored, ..
        } = &mut self.draft
        {
            *stored = tangent;
        }
        self.commit()
    }

    /// Normal: the tangent direction is the path's normal at its start, a quarter
    /// turn from the path's direction there.
    fn normal_tangent(&mut self) -> CmdResult {
        let heading = self.path.as_ref().and_then(|path| {
            crate::modules::draw::modify::array::path_start_heading(path, self.base)
        });
        match heading {
            Some(heading) => self.set_tangent(heading + std::f64::consts::FRAC_PI_2),
            None => CmdResult::ReportError(
                crate::t!("ARRAYEDIT: the path has no direction to take a normal to.").into_owned(),
            ),
        }
    }

    /// Sets the draft path array's Z direction. No needs a path in the XY plane:
    /// the items are turned only in that plane, so another path is refused.
    fn set_maintain_z(&mut self, maintain: bool) -> Result<(), CmdResult> {
        if !maintain && !self.path.as_ref().is_some_and(path_lies_in_xy_plane) {
            return Err(CmdResult::ReportError(
                crate::t!("ARRAYEDIT: Z direction No needs a path in the XY plane.")
                    .into_owned(),
            ));
        }
        if let ArrayParams::Path { maintain_z, .. } = &mut self.draft {
            *maintain_z = maintain;
        }
        Ok(())
    }

    /// Sets the draft path array's method. Divide records the spacing the path
    /// gives the draft's item count; a refused Divide leaves the method as it was.
    fn set_path_divide(&mut self, divide: bool) -> Result<(), CmdResult> {
        let items = match &self.draft {
            ArrayParams::Path { items, .. } => *items,
            _ => return Ok(()),
        };
        let spacing = if divide {
            Some(self.divided_spacing_for(items).map_err(CmdResult::ReportError)?)
        } else {
            None
        };
        if let ArrayParams::Path {
            item_spacing,
            divide: flag,
            ..
        } = &mut self.draft
        {
            if let Some(spacing) = spacing {
                *item_spacing = spacing;
            }
            *flag = divide;
        }
        Ok(())
    }

    /// A divided path array keeps its spacing as the path shares it among the
    /// draft's items, so the spacing follows an item count change.
    fn refresh_divided_spacing(&mut self) -> Result<(), CmdResult> {
        let items = match &self.draft {
            ArrayParams::Path {
                items,
                divide: true,
                ..
            } => *items,
            _ => return Ok(()),
        };
        let spacing = self.divided_spacing_for(items).map_err(CmdResult::ReportError)?;
        if let ArrayParams::Path { item_spacing, .. } = &mut self.draft {
            *item_spacing = spacing;
        }
        Ok(())
    }

    /// Starts the option a keyword names; `None` for a keyword this array has no
    /// such option for.
    fn start_option(&mut self, keyword: &str) -> Option<CmdResult> {
        let keyword = keyword.trim().to_ascii_uppercase();
        let grip = self.mode == EditMode::Grip;
        let field = match (&self.params, keyword.as_str()) {
            // eXit ends the command with the array kept, printing nothing.
            (_, "X" | "EXIT") => return Some(CmdResult::Finish),
            (_, "B" | "BASE" | "BASE POINT") => Field::BasePoint,
            (ArrayParams::Rectangular { .. }, "COU" | "COUNT") if grip => Field::CountRows,
            (ArrayParams::Rectangular { .. }, "S" | "SPACING") if grip => Field::SpacingRows,
            // RESet restores every replaced item at once and stays at the prompt.
            (_, "RES" | "RESET") if !grip => {
                return Some(CmdResult::ResetArrayItems {
                    command: self.command,
                    insert: self.insert,
                });
            }
            (_, "S" | "SOURCE") if !grip => Field::SourceItem,
            (_, "RE" | "REPLACE") if !grip => Field::ReplaceObjects,
            (_, "AS" | "ASSOCIATIVE") => Field::Associative,
            (ArrayParams::Rectangular { .. }, "R" | "ROWS") => Field::Rows,
            (ArrayParams::Rectangular { .. }, "C" | "COL" | "COLUMNS" | "COLUMN") => Field::Columns,
            (ArrayParams::Rectangular { .. }, "L" | "LEVELS" | "LEVEL") => Field::Levels,
            (ArrayParams::Polar { .. }, "I" | "ITEMS") => Field::Items,
            (ArrayParams::Polar { .. }, "A" | "ANGLE BETWEEN" | "ANGLEBETWEEN") => {
                Field::AngleBetween
            }
            (ArrayParams::Polar { .. }, "F" | "FILL ANGLE" | "FILLANGLE") => Field::FillAngle,
            (ArrayParams::Polar { .. }, "RO" | "ROW" | "ROWS") => Field::Rows,
            (ArrayParams::Polar { .. }, "L" | "LEVELS" | "LEVEL") => Field::Levels,
            (ArrayParams::Polar { .. }, "ROT" | "ROTATE" | "ROTATE ITEMS") => Field::RotateItems,
            // Measure asks the spacing first, which shows the most items it fits, and
            // then the count; Divide shares the path and asks the count alone.
            (ArrayParams::Path { divide: false, .. }, "I" | "ITEMS") => Field::ItemsDistance,
            (ArrayParams::Path { .. }, "I" | "ITEMS") => Field::Items,
            (ArrayParams::Path { .. }, "R" | "ROWS") => Field::Rows,
            (ArrayParams::Path { .. }, "L" | "LEVELS" | "LEVEL") => Field::Levels,
            (ArrayParams::Path { .. }, "A" | "ALIGN ITEMS" | "ALIGNITEMS") => Field::AlignItems,
            (ArrayParams::Path { .. }, "M" | "METHOD") => Field::Method,
            (ArrayParams::Path { .. }, "T" | "TANGENT DIRECTION") => Field::TangentFirst,
            (ArrayParams::Path { .. }, "Z" | "Z DIRECTION") => Field::ZDirection,
            _ => return None,
        };
        self.draft = self.params.clone();
        self.total_spacing = false;
        self.expression = false;
        self.step = Some(field);
        Some(CmdResult::NeedPoint)
    }

    /// Answers the current field with `text`; `None` when the option goes on to
    /// its next prompt.
    fn answer(&mut self, field: Field, text: &str) -> Option<CmdResult> {
        if matches!(
            field,
            Field::CountRows
                | Field::CountColumns
                | Field::SpacingRows
                | Field::SpacingColumns
                | Field::Rows
                | Field::RowSpacing { .. }
                | Field::RowElevation { .. }
                | Field::Columns
                | Field::ColumnSpacing
                | Field::Levels
                | Field::LevelSpacing
                | Field::Items
                | Field::ItemsDistance
                | Field::AngleBetween
                | Field::FillAngle
        ) && matches!(text.to_ascii_uppercase().as_str(), "E" | "EX" | "EXPRESSION")
        {
            self.expression = true;
            return Some(CmdResult::NeedPoint);
        }
        let total_count = match (&self.draft, field) {
            (
                ArrayParams::Rectangular { rows, .. },
                Field::SpacingRows | Field::RowSpacing { .. },
            ) => Some(*rows),
            (
                ArrayParams::Rectangular { columns, .. },
                Field::SpacingColumns | Field::ColumnSpacing,
            ) => Some(*columns),
            (ArrayParams::Rectangular { levels, .. }, Field::LevelSpacing) => Some(*levels),
            _ => None,
        };
        if total_count.is_some() && matches!(text.to_ascii_uppercase().as_str(), "T" | "TOTAL") {
            self.total_spacing = true;
            return Some(CmdResult::NeedPoint);
        }
        let evaluated;
        let text = if self.expression {
            evaluated = crate::app::expr_eval::typed_scalar_text(text);
            evaluated.as_str()
        } else {
            text
        };
        let spacing_text;
        let text = if self.total_spacing {
            match (typed_length(text), total_count) {
                (Ok(Some(total)), Some(count)) => match spacing_for_total(total, count) {
                    Ok(spacing) => {
                        spacing_text = spacing.to_string();
                        spacing_text.as_str()
                    }
                    Err(error) => return Some(error),
                },
                (Err(error), _) => return Some(error),
                _ => text,
            }
        } else {
            text
        };
        let result = self.answer_value(field, text);
        if !matches!(&result, Some(CmdResult::ReportError(_))) {
            self.total_spacing = false;
            self.expression = false;
        }
        result
    }

    fn answer_value(&mut self, field: Field, text: &str) -> Option<CmdResult> {
        match field {
            Field::Rows => {
                let rows = match typed_count(text, 1) {
                    Ok(value) => value,
                    Err(error) => return Some(error),
                };
                if let Some(rows) = rows {
                    set_rows(&mut self.draft, rows);
                }
                self.step = Some(Field::RowSpacing {
                    rows: self.draft.stacking().rows,
                });
                None
            }
            Field::RowSpacing { rows } => {
                let spacing = match typed_length(text) {
                    Ok(value) => value,
                    Err(error) => return Some(error),
                };
                if let Some(spacing) = spacing {
                    set_row_spacing(&mut self.draft, spacing);
                }
                self.step = Some(Field::RowElevation { rows });
                None
            }
            Field::RowElevation { .. } => {
                let elevation = match typed_length(text) {
                    Ok(value) => value,
                    Err(error) => return Some(error),
                };
                if let Some(elevation) = elevation {
                    set_row_elevation(&mut self.draft, elevation);
                }
                Some(self.commit())
            }
            Field::CountRows => {
                let rows = match typed_count(text, 1) {
                    Ok(value) => value,
                    Err(error) => return Some(error),
                };
                if let (Some(rows), ArrayParams::Rectangular { rows: r, .. }) =
                    (rows, &mut self.draft)
                {
                    *r = rows;
                }
                self.step = Some(Field::CountColumns);
                None
            }
            Field::CountColumns => {
                let columns = match typed_count(text, 1) {
                    Ok(value) => value,
                    Err(error) => return Some(error),
                };
                if let (Some(columns), ArrayParams::Rectangular { columns: c, .. }) =
                    (columns, &mut self.draft)
                {
                    *c = columns;
                }
                Some(self.commit())
            }
            Field::SpacingRows => {
                let spacing = match typed_length(text) {
                    Ok(value) => value,
                    Err(error) => return Some(error),
                };
                if let (Some(spacing), ArrayParams::Rectangular { row_spacing, .. }) =
                    (spacing, &mut self.draft)
                {
                    *row_spacing = spacing;
                }
                self.step = Some(Field::SpacingColumns);
                None
            }
            Field::SpacingColumns => {
                let spacing = match typed_length(text) {
                    Ok(value) => value,
                    Err(error) => return Some(error),
                };
                if let (Some(spacing), ArrayParams::Rectangular { column_spacing, .. }) =
                    (spacing, &mut self.draft)
                {
                    *column_spacing = spacing;
                }
                Some(self.commit())
            }
            Field::Columns => {
                let columns = match typed_count(text, 1) {
                    Ok(value) => value,
                    Err(error) => return Some(error),
                };
                if let (Some(columns), ArrayParams::Rectangular { columns: c, .. }) =
                    (columns, &mut self.draft)
                {
                    *c = columns;
                }
                self.step = Some(Field::ColumnSpacing);
                None
            }
            Field::ColumnSpacing => {
                let spacing = match typed_length(text) {
                    Ok(value) => value,
                    Err(error) => return Some(error),
                };
                if let (Some(spacing), ArrayParams::Rectangular { column_spacing, .. }) =
                    (spacing, &mut self.draft)
                {
                    *column_spacing = spacing;
                }
                Some(self.commit())
            }
            Field::Levels => {
                let levels = match typed_count(text, 1) {
                    Ok(value) => value,
                    Err(error) => return Some(error),
                };
                if let Some(levels) = levels {
                    set_levels(&mut self.draft, levels);
                }
                self.step = Some(Field::LevelSpacing);
                None
            }
            Field::LevelSpacing => {
                let spacing = match typed_length(text) {
                    Ok(value) => value,
                    Err(error) => return Some(error),
                };
                if let Some(spacing) = spacing {
                    set_level_spacing(&mut self.draft, spacing);
                }
                Some(self.commit())
            }
            Field::Items => {
                let minimum = match self.draft {
                    ArrayParams::Rectangular { .. } => 1,
                    _ => 2,
                };
                // Fill entire path: the most items the Measure spacing fits on an open path.
                let fill = matches!(self.draft, ArrayParams::Path { divide: false, .. })
                    && matches!(
                        text.to_ascii_uppercase().as_str(),
                        "F" | "FILL" | "FILL ENTIRE PATH"
                    );
                let items = if fill {
                    let spacing = match &self.draft {
                        ArrayParams::Path { item_spacing, .. } => *item_spacing,
                        _ => 0.0,
                    };
                    match self
                        .path
                        .as_ref()
                        .and_then(|path| path_max_items(path, spacing))
                    {
                        Some(count) => Some(count),
                        None => {
                            return Some(CmdResult::ReportError(
                                crate::tf!(
                                    "ARRAYEDIT: Fill entire path needs an open path that the spacing fits."
                                )
                                .into_owned(),
                            ))
                        }
                    }
                } else {
                    match typed_count(text, minimum) {
                        Ok(value) => value,
                        Err(error) => return Some(error),
                    }
                };
                if let Some(items) = items {
                    match &mut self.draft {
                        ArrayParams::Polar { items: i, .. }
                        | ArrayParams::Path { items: i, .. } => {
                            *i = items;
                        }
                        ArrayParams::Rectangular { .. } => {}
                    }
                }
                if let Err(error) = self.refresh_divided_spacing() {
                    return Some(error);
                }
                Some(self.commit())
            }
            Field::ItemsDistance => {
                let spacing = match typed_length(text) {
                    Ok(value) => value,
                    Err(error) => return Some(error),
                };
                if let (Some(spacing), ArrayParams::Path { item_spacing, .. }) =
                    (spacing, &mut self.draft)
                {
                    *item_spacing = spacing;
                }
                let spacing = match &self.draft {
                    ArrayParams::Path { item_spacing, .. } => *item_spacing,
                    _ => 0.0,
                };
                if !(spacing > 0.0) {
                    return Some(CmdResult::ReportError(
                        crate::tf!("ARRAYEDIT: the distance between items must be more than zero.")
                            .into_owned(),
                    ));
                }
                // The count is asked next, after the most items the spacing fits.
                self.step = Some(Field::Items);
                let maximum = self
                    .path
                    .as_ref()
                    .and_then(|path| path_max_items(path, spacing));
                maximum.map(|count| {
                    CmdResult::ReportMeasurement(
                        crate::tf!("Maximum items = {count}", count = count).into_owned(),
                    )
                })
            }
            Field::AngleBetween => {
                let between = match typed_angle(text) {
                    Ok(value) => value,
                    Err(error) => return Some(error),
                };
                if let (
                    Some(between),
                    ArrayParams::Polar {
                        items, fill_angle, ..
                    },
                ) = (between, &mut self.draft)
                {
                    // AutoCAD: the fill is the angle between items times the spaces.
                    *fill_angle = between * f64::from(items.saturating_sub(1));
                }
                Some(self.commit())
            }
            Field::FillAngle => {
                let fill = match typed_angle(text) {
                    Ok(value) => value,
                    Err(error) => return Some(error),
                };
                if let (Some(fill), ArrayParams::Polar { fill_angle, .. }) = (fill, &mut self.draft)
                {
                    if fill == 0.0 {
                        return Some(CmdResult::ReportError(
                            crate::tf!("ARRAYEDIT: the angle to fill must not be zero.")
                                .into_owned(),
                        ));
                    }
                    *fill_angle = fill;
                }
                Some(self.commit())
            }
            Field::RotateItems => {
                let rotate = match typed_yes_no(text) {
                    Ok(value) => value,
                    Err(error) => return Some(error),
                };
                if let (Some(rotate), ArrayParams::Polar { rotate_items, .. }) =
                    (rotate, &mut self.draft)
                {
                    *rotate_items = rotate;
                }
                Some(self.commit())
            }
            Field::AlignItems => {
                let align = match typed_yes_no(text) {
                    Ok(value) => value,
                    Err(error) => return Some(error),
                };
                if let (Some(align), ArrayParams::Path { align_items, .. }) =
                    (align, &mut self.draft)
                {
                    *align_items = align;
                }
                Some(self.commit())
            }
            Field::Method => {
                // Measure spaces the items by the stored distance; Divide shares the path.
                let divide = match text.to_ascii_uppercase().as_str() {
                    "" | "M" | "MEASURE" => false,
                    "D" | "DIVIDE" => true,
                    _ => {
                        return Some(CmdResult::ReportError(
                            crate::tf!("Enter Divide or Measure.").into_owned(),
                        ))
                    }
                };
                if let Err(error) = self.set_path_divide(divide) {
                    return Some(error);
                }
                // An answer that changes nothing finishes the option without a regeneration.
                if self.draft == self.params {
                    Some(self.finish_option())
                } else {
                    Some(self.commit())
                }
            }
            // Enter ends the picks; an empty pick set keeps the prompt.
            Field::ZDirection => {
                let maintain = match typed_yes_no(text) {
                    Ok(value) => value,
                    Err(error) => return Some(error),
                };
                if let Some(maintain) = maintain {
                    if let Err(error) = self.set_maintain_z(maintain) {
                        return Some(error);
                    }
                }
                if self.draft == self.params {
                    Some(self.finish_option())
                } else {
                    Some(self.commit())
                }
            }
            Field::ReplaceObjects => {
                if !text.is_empty() {
                    return Some(CmdResult::ReportError(
                        crate::t!("Select the objects to replace with, then press Enter.")
                            .into_owned(),
                    ));
                }
                if self.replace_picks.is_empty() {
                    return Some(CmdResult::NeedPoint);
                }
                self.step = Some(Field::ReplaceBase);
                Some(CmdResult::NeedPoint)
            }
            // Enter takes the centre of the objects; a typed point is handled by on_point.
            Field::ReplaceBase => match text {
                "" => {
                    self.replace_base = None;
                    self.step = Some(Field::ReplaceTargets);
                    Some(CmdResult::NeedPoint)
                }
                _ => Some(CmdResult::ReportError(
                    crate::t!("Enter a point, or press Enter for the centre of the objects.")
                        .into_owned(),
                )),
            },
            Field::ReplaceTargets => match text.trim().to_ascii_uppercase().as_str() {
                "" => Some(self.apply_replace()),
                "S" | "SOURCE" => {
                    if !self.replace_targets.contains(&ArrayReplaceTarget::Source) {
                        self.replace_targets.push(ArrayReplaceTarget::Source);
                    }
                    Some(self.apply_replace())
                }
                _ => Some(CmdResult::ReportError(
                    crate::t!("Select an item in the array, or Source objects.").into_owned(),
                )),
            },
            Field::SourceItem => match text {
                "" => Some(self.finish_option()),
                _ => Some(CmdResult::ReportError(
                    crate::t!("Select an item in the array.").into_owned(),
                )),
            },
            Field::Associative => match typed_yes_no(text) {
                // No removes the array definition and leaves the items as objects.
                Ok(Some(false)) => Some(CmdResult::DissociateAssociativeArray {
                    command: self.command,
                    insert: self.insert,
                }),
                // Yes (or Enter) keeps the array associative: nothing to change.
                Ok(_) => Some(self.finish_option()),
                Err(error) => Some(error),
            },
            // Normal, or a point picked: the tangent answer is a point, not typed text.
            Field::TangentFirst => match text.trim().to_ascii_uppercase().as_str() {
                "" => None,
                "N" | "NORMAL" => Some(self.normal_tangent()),
                _ => Some(CmdResult::ReportError(
                    crate::tf!("Enter a point or Normal.").into_owned(),
                )),
            },
            Field::TangentSecond { .. } => None,
            Field::BasePoint => Some(self.finish_option()),
        }
    }
}

fn set_rows(params: &mut ArrayParams, value: u32) {
    match params {
        ArrayParams::Rectangular { rows, .. }
        | ArrayParams::Polar { rows, .. }
        | ArrayParams::Path { rows, .. } => *rows = value,
    }
}

fn set_levels(params: &mut ArrayParams, value: u32) {
    match params {
        ArrayParams::Rectangular { levels, .. }
        | ArrayParams::Polar { levels, .. }
        | ArrayParams::Path { levels, .. } => *levels = value,
    }
}

fn set_row_spacing(params: &mut ArrayParams, value: f64) {
    match params {
        ArrayParams::Rectangular { row_spacing, .. }
        | ArrayParams::Polar { row_spacing, .. }
        | ArrayParams::Path { row_spacing, .. } => *row_spacing = value,
    }
}

fn set_row_elevation(params: &mut ArrayParams, value: f64) {
    match params {
        ArrayParams::Rectangular { row_elevation, .. }
        | ArrayParams::Polar { row_elevation, .. }
        | ArrayParams::Path { row_elevation, .. } => *row_elevation = value,
    }
}

fn set_level_spacing(params: &mut ArrayParams, value: f64) {
    match params {
        ArrayParams::Rectangular { level_spacing, .. }
        | ArrayParams::Polar { level_spacing, .. }
        | ArrayParams::Path { level_spacing, .. } => *level_spacing = value,
    }
}

impl CadCommand for ArrayEditCommand {
    fn accepts_grip_pick(&self) -> bool {
        self.mode == EditMode::Grip && self.step.is_none()
    }

    fn needs_entity_pick(&self) -> bool {
        matches!(
            self.step,
            Some(Field::ReplaceObjects | Field::ReplaceTargets | Field::SourceItem)
        )
    }

    fn entity_pick_array_items(&self) -> Option<Handle> {
        matches!(self.step, Some(Field::ReplaceTargets | Field::SourceItem)).then_some(self.insert)
    }

    /// REPlace: each object picked joins the replacement; the array itself does not.
    /// An item picked for REPLACE or SOURCE is the item INSERT its pick reported.
    fn on_entity_pick(&mut self, handle: Handle, _pt: DVec3) -> CmdResult {
        match self.step {
            Some(Field::ReplaceObjects) => {
                if !handle.is_null()
                    && handle != self.insert
                    && !self.replace_picks.contains(&handle)
                {
                    self.replace_picks.push(handle);
                }
                CmdResult::NeedPoint
            }
            Some(Field::ReplaceTargets) => match self.item_location(handle) {
                Some(location) => {
                    let target = ArrayReplaceTarget::Item(location);
                    if !self.replace_targets.contains(&target) {
                        self.replace_targets.push(target);
                    }
                    CmdResult::NeedPoint
                }
                None => CmdResult::ReportError(
                    crate::t!("No item of the array is at that point.").into_owned(),
                ),
            },
            Some(Field::SourceItem) => match self.item_location(handle) {
                Some(location) => {
                    self.step = None;
                    CmdResult::EditArraySource {
                        insert: self.insert,
                        location,
                        group: self.owns_group,
                    }
                }
                None => CmdResult::ReportError(
                    crate::t!("No item of the array is at that point.").into_owned(),
                ),
            },
            _ => CmdResult::NeedPoint,
        }
    }

    fn owns_undo_group(&self) -> bool {
        self.owns_group
    }

    fn array_tab(&self) -> Option<ArrayTabModel> {
        Some(self.tab_model())
    }

    fn array_tab_action(&mut self, action: ArrayTabAction, text: &str) -> Option<CmdResult> {
        Some(self.tab_action(action, text))
    }

    fn name(&self) -> &'static str {
        "ARRAYEDIT"
    }

    fn prompt(&self) -> String {
        if self.expression {
            return crate::t!("Enter an expression:").into_owned();
        }
        let cmd = self.command;
        let draft = &self.draft;
        if self.total_spacing {
            let direction = match self.step {
                Some(Field::SpacingRows | Field::RowSpacing { .. }) => "rows",
                Some(Field::SpacingColumns | Field::ColumnSpacing) => "columns",
                Some(Field::LevelSpacing) => "levels",
                _ => "",
            };
            return crate::tf!(
                "{cmd}  Specify the distance between first and last {direction} or [Expression]:",
                cmd = cmd, direction = direction
            )
            .into_owned();
        }
        let spacing_options = if matches!(draft, ArrayParams::Rectangular { .. }) {
            "Unit cell/Total/Expression"
        } else {
            "Total/Expression"
        };
        match self.step {
            None => match (self.mode, &self.params) {
                (EditMode::Grip, ArrayParams::Rectangular { .. }) => crate::tf!(
                    "{cmd}  Select grip to edit array or [ASsociative/Base point/COUnt/Spacing/COLumns/Rows/Levels/eXit]<eXit>:", cmd = cmd
                )
                .into_owned(),
                (EditMode::Grip, ArrayParams::Polar { .. }) => crate::tf!(
                    "{cmd}  Select grip to edit array or [ASsociative/Base point/Items/Angle between/Fill angle/ROWs/Levels/ROTate items/eXit]<eXit>:", cmd = cmd
                )
                .into_owned(),
                (EditMode::Grip, ArrayParams::Path { .. }) => crate::tf!(
                    "{cmd}  Select grip to edit array or [ASsociative/Method/Base point/Tangent direction/Items/Rows/Levels/Align items/Z direction/eXit]<eXit>:", cmd = cmd
                )
                .into_owned(),
                (EditMode::ArrayEdit, ArrayParams::Rectangular { .. }) => crate::tf!(
                    "{cmd}  Enter an option [Source/REPlace/Base point/Rows/Columns/Levels/RESet/eXit] <eXit>:", cmd = cmd
                )
                .into_owned(),
                (EditMode::ArrayEdit, ArrayParams::Polar { .. }) => crate::tf!(
                    "{cmd}  Enter an option [Source/REPlace/Base point/Items/Angle between/Fill angle/Rows/Levels/ROTate items/RESet/eXit] <eXit>:", cmd = cmd
                )
                .into_owned(),
                (EditMode::ArrayEdit, ArrayParams::Path { .. }) => crate::tf!(
                    "{cmd}  Enter an option [Source/REPlace/Method/Base point/Items/Rows/Levels/Align items/Z direction/RESet/eXit] <eXit>:", cmd = cmd
                )
                .into_owned(),
            },
            Some(Field::CountRows) => {
                let rows = draft.stacking().rows;
                crate::tf!("{cmd}  Enter number of rows or [Expression] <{rows}>:", cmd = cmd, rows = rows).into_owned()
            }
            Some(Field::CountColumns) => match draft {
                ArrayParams::Rectangular { columns, .. } => {
                    crate::tf!("{cmd}  Enter number of columns or [Expression] <{columns}>:", cmd = cmd, columns = columns).into_owned()
                }
                _ => String::new(),
            },
            Some(Field::SpacingRows) => crate::tf!(
                "{cmd}  Specify the distance between rows or [Unit cell/Total/Expression] <{:.4}>:",
                draft.stacking().row_spacing; cmd = cmd
            )
            .into_owned(),
            Some(Field::SpacingColumns) => match draft {
                ArrayParams::Rectangular { column_spacing, .. } => crate::tf!(
                    "{cmd}  Specify the distance between columns or [Unit cell/Total/Expression] <{:.4}>:",
                    column_spacing; cmd = cmd
                )
                .into_owned(),
                _ => String::new(),
            },
            Some(Field::Rows) => {
                let rows = draft.stacking().rows;
                crate::tf!("{cmd}  Enter the number of rows or [Expression] <{rows}>:", cmd = cmd, rows = rows).into_owned()
            }
            Some(Field::RowSpacing { .. }) => crate::tf!(
                "{cmd}  Specify the distance between rows or [{spacing_options}] <{:.4}>:",
                draft.stacking().row_spacing; cmd = cmd, spacing_options = spacing_options
            )
            .into_owned(),
            Some(Field::RowElevation { .. }) => crate::tf!(
                "{cmd}  Specify the incrementing elevation between rows or [Expression] <{:.4}>:",
                draft.stacking().row_elevation; cmd = cmd
            )
            .into_owned(),
            Some(Field::Columns) => match draft {
                ArrayParams::Rectangular { columns, .. } => crate::tf!(
                    "{cmd}  Enter the number of columns or [Expression] <{columns}>:", cmd = cmd, columns = columns
                )
                .into_owned(),
                _ => String::new(),
            },
            Some(Field::ColumnSpacing) => match draft {
                ArrayParams::Rectangular { column_spacing, .. } => crate::tf!(
                    "{cmd}  Specify the distance between columns or [Unit cell/Total/Expression] <{:.4}>:",
                    column_spacing; cmd = cmd
                )
                .into_owned(),
                _ => String::new(),
            },
            Some(Field::Levels) => {
                let levels = draft.stacking().levels;
                crate::tf!("{cmd}  Enter the number of levels or [Expression] <{levels}>:", cmd = cmd, levels = levels).into_owned()
            }
            Some(Field::LevelSpacing) => crate::tf!(
                "{cmd}  Specify the distance between levels or [{spacing_options}] <{:.4}>:",
                draft.stacking().level_spacing; cmd = cmd, spacing_options = spacing_options
            )
            .into_owned(),
            Some(Field::Items) => match draft {
                ArrayParams::Path { items, .. } => crate::tf!(
                    "{cmd}  Specify number of items or [Fill entire path/Expression] <{items}>:", cmd = cmd, items = items
                )
                .into_owned(),
                ArrayParams::Polar { items, .. } => crate::tf!(
                    "{cmd}  Enter number of items in array or [Expression] <{items}>:", cmd = cmd, items = items
                )
                .into_owned(),
                ArrayParams::Rectangular { .. } => String::new(),
            },
            Some(Field::ItemsDistance) => match draft {
                ArrayParams::Path { item_spacing, .. } => crate::tf!(
                    "{cmd}  Specify the distance between items along path or [Expression] <{:.4}>:",
                    item_spacing; cmd = cmd
                )
                .into_owned(),
                _ => String::new(),
            },
            Some(Field::TangentFirst) => crate::tf!(
                "{cmd}  Specify first point of tangent direction vector or [Normal]:", cmd = cmd
            )
            .into_owned(),
            Some(Field::TangentSecond { .. }) => {
                crate::tf!("{cmd}  Specify second point of tangent direction vector:", cmd = cmd).into_owned()
            }
            Some(Field::AngleBetween) => match draft {
                ArrayParams::Polar { items, fill_angle, .. } => {
                    let between = polar_angle_between(*items, *fill_angle);
                    crate::tf!(
                        "{cmd}  Specify angle between items or [EXpression] <{:.0}>:",
                        between.to_degrees(); cmd = cmd
                    )
                    .into_owned()
                }
                _ => String::new(),
            },
            Some(Field::FillAngle) => match draft {
                ArrayParams::Polar { fill_angle, .. } => crate::tf!(
                    "{cmd}  Specify the angle to fill (+=ccw, -=cw) or [EXpression] <{:.0}>:",
                    fill_angle.to_degrees(); cmd = cmd
                )
                .into_owned(),
                _ => String::new(),
            },
            Some(Field::RotateItems) => match draft {
                ArrayParams::Polar { rotate_items, .. } => {
                    let current = if *rotate_items { "Yes" } else { "No" };
                    crate::tf!("{cmd}  Rotate arrayed items? [Yes/No] <{current}>:", cmd = cmd, current = current).into_owned()
                }
                _ => String::new(),
            },
            Some(Field::AlignItems) => match draft {
                ArrayParams::Path { align_items, .. } => {
                    let current = if *align_items { "Yes" } else { "No" };
                    crate::tf!("{cmd}  Align arrayed items to path? [Yes/No] <{current}>:", cmd = cmd, current = current).into_owned()
                }
                _ => String::new(),
            },
            Some(Field::Method) => {
                crate::tf!("{cmd}  Enter path method [Divide/Measure] <Measure>:", cmd = cmd).into_owned()
            }
            // The polar array's ASsociative option asks AutoCAD's own question; the
            // other arrays keep their existing wording.
            Some(Field::Associative) if cmd == "ARRAYPOLAR" => {
                crate::tf!("{cmd}  Create associative array [Yes/No] <Yes>:", cmd = cmd).into_owned()
            }
            Some(Field::Associative) => {
                crate::tf!("{cmd}  Associative [Yes/No] <Yes>:", cmd = cmd).into_owned()
            }
            Some(Field::ReplaceObjects) => {
                crate::tf!("{cmd}  Select replacement objects:", cmd = cmd).into_owned()
            }
            Some(Field::ReplaceBase) => crate::tf!(
                "{cmd}  Select base point of replacement objects or [Key Point] <centroid>:", cmd = cmd
            )
            .into_owned(),
            Some(Field::ReplaceTargets) => crate::tf!(
                "{cmd}  Select an item in the array to replace or [Source objects]:", cmd = cmd
            )
            .into_owned(),
            Some(Field::SourceItem) => crate::tf!("{cmd}  Select item in array:", cmd = cmd).into_owned(),
            Some(Field::ZDirection) => match draft {
                ArrayParams::Path { maintain_z, .. } => {
                    let current = if *maintain_z { "Yes" } else { "No" };
                    crate::tf!("{cmd}  Maintain Z direction of items? [Yes/No] <{current}>:", cmd = cmd, current = current)
                        .into_owned()
                }
                _ => String::new(),
            },
            Some(Field::BasePoint) => crate::tf!("{cmd}  Specify base point:", cmd = cmd).into_owned(),
        }
    }

    fn wants_text_input(&self) -> bool {
        !matches!(
            self.step,
            Some(Field::BasePoint | Field::TangentSecond { .. })
        )
    }

    fn dyn_field(&self) -> DynField {
        if matches!(
            self.step,
            Some(
                Field::BasePoint
                    | Field::ReplaceBase
                    | Field::TangentFirst
                    | Field::TangentSecond { .. }
            )
        ) {
            DynField::Point
        } else {
            DynField::Scalar
        }
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        // A typed base point keeps its comma-separated coordinates, so it is read before
        // the decimal-comma normalisation the other answers use.
        if self.step == Some(Field::ReplaceBase) && !text.trim().is_empty() {
            let keyword = text.trim().to_ascii_uppercase();
            if keyword == "K" || keyword == "KEY POINT" {
                return Some(unsupported("Key Point"));
            }
            return Some(match crate::app::helpers::parse_coord(text.trim()) {
                Some((point, _)) => self.on_point(point),
                None => CmdResult::ReportError(
                    crate::t!("Enter a point, or press Enter for the centre of the objects.")
                        .into_owned(),
                ),
            });
        }
        let t = text.trim().replace(',', ".");
        match self.step {
            None => {
                if t.is_empty() {
                    return Some(CmdResult::Cancel);
                }
                Some(self.start_option(&t).unwrap_or_else(not_an_option))
            }
            Some(field) => match self.answer(field, &t) {
                Some(result) => Some(result),
                None => Some(CmdResult::NeedPoint),
            },
        }
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        match self.step {
            Some(Field::TangentFirst) => {
                self.step = Some(Field::TangentSecond { first: pt });
                return CmdResult::NeedPoint;
            }
            Some(Field::TangentSecond { first }) => {
                // The tangent direction runs from the first point to the second.
                let direction = pt - first;
                if !(direction.truncate().length() > 1e-12) {
                    return CmdResult::ReportError(
                        crate::t!(
                            "ARRAYEDIT: the two points of the tangent direction must differ."
                        )
                        .into_owned(),
                    );
                }
                return self.set_tangent(direction.y.atan2(direction.x));
            }
            Some(Field::BasePoint) => {}
            Some(Field::ReplaceBase) => {
                self.replace_base = Some(pt);
                self.step = Some(Field::ReplaceTargets);
                return CmdResult::NeedPoint;
            }
            // An item is picked as an entity (see `on_entity_pick`), so a point names none.
            Some(Field::ReplaceTargets | Field::SourceItem) => {
                return CmdResult::ReportError(
                    crate::t!("No item of the array is at that point.").into_owned(),
                );
            }
            _ => return CmdResult::NeedPoint,
        }
        // The source objects follow the base point; the grid stays where it is.
        self.step = None;
        let params = self.params.clone();
        match self.layout(&params, pt) {
            Ok(layout) => {
                self.base = pt;
                CmdResult::RegenerateAssociativeArray {
                    command: self.command,
                    insert: self.insert,
                    layout,
                }
            }
            Err(message) => CmdResult::ReportError(message),
        }
    }

    fn on_preview_wires(&mut self, _pt: DVec3) -> Vec<WireModel> {
        vec![]
    }

    fn on_enter(&mut self) -> CmdResult {
        match self.step {
            None => CmdResult::Finish,
            Some(Field::BasePoint) => self.finish_option(),
            Some(field) => match self.answer(field, "") {
                Some(result) => result,
                None => CmdResult::NeedPoint,
            },
        }
    }

    fn on_escape(&mut self) -> CmdResult {
        if self.step.is_some() {
            return self.finish_option();
        }
        CmdResult::Cancel
    }
}

/// ARRAYEDIT's first prompt: the array to edit, picked.
pub struct ArrayEditPick;

impl CadCommand for ArrayEditPick {
    fn name(&self) -> &'static str {
        "ARRAYEDIT"
    }

    fn prompt(&self) -> String {
        crate::tf!("ARRAYEDIT  Select array:").into_owned()
    }

    fn needs_entity_pick(&self) -> bool {
        true
    }

    fn on_entity_pick(&mut self, handle: Handle, _pt: DVec3) -> CmdResult {
        if handle.is_null() {
            return CmdResult::NeedPoint;
        }
        CmdResult::EditAssociativeArray(handle)
    }

    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Cancel
    }

    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
}

inventory::submit!(crate::command::CommandRegistration {
    names: &["ARRAYCLOSE"]
});

/// ARRAYCLOSE: ends the source edit of an array. Yes saves the edited source, which
/// every item draws; No discards it. The inquiry commands carry out the answer.
pub struct ArrayCloseCommand;

impl ArrayCloseCommand {
    pub fn new() -> Self {
        Self
    }

    fn close(save: bool) -> CmdResult {
        let target = if save {
            "ARRAYCLOSE_SAVE"
        } else {
            "ARRAYCLOSE_DISCARD"
        };
        CmdResult::Relaunch(target.to_string(), Vec::new())
    }
}

impl CadCommand for ArrayCloseCommand {
    fn name(&self) -> &'static str {
        "ARRAYCLOSE"
    }

    fn prompt(&self) -> String {
        crate::tf!("ARRAYCLOSE  Save changes to array [Yes/No] <Yes>:").into_owned()
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        Some(match typed_yes_no(text.trim()) {
            Ok(Some(save)) => Self::close(save),
            Ok(None) => Self::close(true),
            Err(error) => error,
        })
    }

    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_enter(&mut self) -> CmdResult {
        Self::close(true)
    }

    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
}

// ---- Grips of an associative array ------------------------------------------

/// The grip roles an associative array shows. A grip's id is its role's index,
/// so an edit reads its role from the id alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ArrayGrip {
    /// The origin item. Dragging it moves the whole array.
    Base = 0,
    /// The columns of a rectangular array, or the items of a polar or path one.
    Count = 1,
    /// The rows of a rectangular array.
    Rows = 2,
    /// The column spacing of a rectangular array, the angle between the items
    /// of a polar one, or the distance between the items of a path one.
    Spacing = 3,
    /// The row spacing, measured from the item at row one.
    RowSpacing = 4,
    /// The levels of the array.
    Levels = 5,
    /// The level spacing, measured from the item at level one.
    LevelSpacing = 6,
}

impl ArrayGrip {
    fn from_id(id: usize) -> Option<Self> {
        Some(match id {
            0 => Self::Base,
            1 => Self::Count,
            2 => Self::Rows,
            3 => Self::Spacing,
            4 => Self::RowSpacing,
            5 => Self::Levels,
            6 => Self::LevelSpacing,
            _ => return None,
        })
    }
}

/// A full turn: the items share the circle, so the angle between them is the
/// fill divided by the item count. The tolerance matches `polar_angle_between`.
fn is_full_turn(fill_angle: f64) -> bool {
    (fill_angle.abs() - std::f64::consts::TAU).abs() <= 1e-9
}

/// The world position of the item at `location`, `None` when no such item is
/// placed.
fn item_at(record: &ArrayRecord, location: [i32; 3]) -> Option<DVec3> {
    record
        .placements
        .iter()
        .find(|placement| placement.location == location)
        .map(|placement| record.anchor + placement.offset)
}

/// The world position of the origin item, the array's base point.
fn origin_of(record: &ArrayRecord) -> Option<DVec3> {
    item_at(record, [0, 0, 0])
}

/// The row and level grips, which every array type shows the same way.
fn stacking_grip_points(record: &ArrayRecord, origin: DVec3, out: &mut Vec<(ArrayGrip, DVec3)>) {
    let stacking = record.params.stacking();
    if stacking.rows > 1 {
        if let Some(point) = item_at(record, [0, 1, 0]) {
            out.push((ArrayGrip::RowSpacing, point));
        }
    }
    if stacking.levels > 1 {
        out.push((
            ArrayGrip::Levels,
            origin + DVec3::Z * (stacking.level_spacing * f64::from(stacking.levels)),
        ));
        out.push((
            ArrayGrip::LevelSpacing,
            origin + DVec3::Z * stacking.level_spacing,
        ));
    }
}

/// Where each grip of `record` sits, in world coordinates. A count grip sits
/// one step past the last item, so a drag to it adds that item (rectangular
/// arrays) or on the last item itself (polar and path arrays, whose next step
/// may not fit). A path array's count and spacing grips need its path in the
/// XY plane, which is where its distances are read.
fn array_grip_points(record: &ArrayRecord, path: Option<&EntityType>) -> Vec<(ArrayGrip, DVec3)> {
    let Some(origin) = origin_of(record) else {
        return Vec::new();
    };
    let mut out = vec![(ArrayGrip::Base, origin)];
    match &record.params {
        ArrayParams::Rectangular {
            columns,
            column_spacing,
            angle,
            ..
        } => {
            let stacking = record.params.stacking();
            let (sin, cos) = angle.sin_cos();
            let column_step = DVec3::new(cos, sin, 0.0) * *column_spacing;
            let row_step = DVec3::new(-sin, cos, 0.0) * stacking.row_spacing
                + DVec3::Z * stacking.row_elevation;
            out.push((ArrayGrip::Count, origin + column_step * f64::from(*columns)));
            out.push((
                ArrayGrip::Rows,
                origin + row_step * f64::from(stacking.rows),
            ));
            if *columns > 1 {
                out.push((ArrayGrip::Spacing, origin + column_step));
            }
            stacking_grip_points(record, origin, &mut out);
        }
        ArrayParams::Polar {
            items, fill_angle, ..
        } => {
            let full = is_full_turn(*fill_angle);
            let step = polar_angle_between(*items, *fill_angle);
            let radius = origin - record.anchor;
            let count = if full {
                if *items > 1 {
                    item_at(record, [*items as i32 - 1, 0, 0]).unwrap_or(origin)
                } else {
                    origin
                }
            } else {
                record.anchor + rotate_z(radius, step * f64::from(*items))
            };
            out.push((ArrayGrip::Count, count));
            if !full && *items > 1 {
                if let Some(point) = item_at(record, [1, 0, 0]) {
                    out.push((ArrayGrip::Spacing, point));
                }
            }
            stacking_grip_points(record, origin, &mut out);
        }
        ArrayParams::Path { items, .. } => {
            if path.is_some_and(|path| entity_curve_xy(path).is_some()) {
                let last = if *items > 1 {
                    item_at(record, [*items as i32 - 1, 0, 0]).unwrap_or(origin)
                } else {
                    origin
                };
                out.push((ArrayGrip::Count, last));
                if *items > 1 {
                    if let Some(point) = item_at(record, [1, 0, 0]) {
                        out.push((ArrayGrip::Spacing, point));
                    }
                }
            }
            stacking_grip_points(record, origin, &mut out);
        }
    }
    out
}

/// The grips drawn on an associative array, as the selection shows them.
pub(crate) fn array_grip_defs(record: &ArrayRecord, path: Option<&EntityType>) -> Vec<GripDef> {
    array_grip_points(record, path)
        .into_iter()
        .map(|(role, world)| {
            let id = role as usize;
            match role {
                ArrayGrip::Base => GripDef {
                    is_midpoint: true,
                    ..square_grip(id, world)
                },
                ArrayGrip::Count | ArrayGrip::Rows | ArrayGrip::Levels => triangle_grip(id, world),
                ArrayGrip::Spacing | ArrayGrip::RowSpacing | ArrayGrip::LevelSpacing => {
                    square_grip(id, world)
                }
            }
        })
        .collect()
}

/// `angle` turned by a whole number of turns, the representative nearest `target`.
fn angle_near(angle: f64, target: f64) -> f64 {
    let turn = std::f64::consts::TAU;
    angle + ((target - angle) / turn).round() * turn
}

/// The angle of `point` about `centre`, in the XY plane.
fn point_angle(point: DVec3, centre: DVec3) -> f64 {
    let v = point - centre;
    v.y.atan2(v.x)
}

/// How many `step`s from the origin `offset` reaches along `step`.
fn steps_along(offset: DVec3, step: DVec3, what: &str) -> Result<f64, String> {
    let length_sq = step.length_squared();
    if !length_sq.is_finite() || length_sq <= 1e-18 {
        return Err(crate::tf!(
            "The {} is zero, so this count cannot be set by its grip.",
            what
        )
        .into_owned());
    }
    Ok(offset.dot(step) / length_sq)
}

/// A count from a step index. `bias` is 1 when the grip sits on the last item
/// rather than one step past it. A count is at least one.
fn count_from(index: f64, bias: i64) -> Result<u32, String> {
    if !index.is_finite() {
        return Err(crate::t!("The grip position is not a finite distance.").into_owned());
    }
    let count = (index.round() as i64 + bias).max(1);
    u32::try_from(count)
        .map_err(|_| crate::t!("Array size exceeds the limit of items.").into_owned())
}

/// The distance along a path from the end nearest the array's base point, to
/// the point of the path nearest `point`. The path must lie in the XY plane.
fn distance_along_path(
    path: Option<&EntityType>,
    base: DVec3,
    point: DVec3,
) -> Result<f64, String> {
    let curve = path.and_then(entity_curve_xy).ok_or_else(|| {
        crate::t!("The path must lie in the XY plane to set its items by grip.").into_owned()
    })?;
    let total = curve.length();
    if !total.is_finite() || total <= 0.0 {
        return Err(crate::t!("The path has no length to place items along.").into_owned());
    }
    let closest = kernel::geom2d::containment::closest_point(&curve, [point.x, point.y]);
    let from_start = curve.length_to(closest.t);
    let start = curve.point_at(0.0);
    let end = curve.point_at(1.0);
    let base_xy = [base.x, base.y];
    let distance_sq = |p: [f64; 2]| (p[0] - base_xy[0]).powi(2) + (p[1] - base_xy[1]).powi(2);
    let reversed = !curve.is_closed() && distance_sq(end) < distance_sq(start);
    Ok(if reversed {
        total - from_start
    } else {
        from_start
    })
}

/// The layout a record holds, as the drawing has it.
fn layout_of_record(record: &ArrayRecord) -> ArrayLayout {
    ArrayLayout {
        params: record.params.clone(),
        base: record.base,
        anchor: record.anchor,
        placements: record.placements.clone(),
    }
}

/// The multifunction menu of an associative array's grip, opened on dwell:
/// Stretch drags the grip, and the option the grip stands for starts that option
/// at the grip prompt.
pub(crate) fn array_grip_menu(record: &ArrayRecord, grip_id: usize) -> Vec<GripMenuItem> {
    let Some(role) = ArrayGrip::from_id(grip_id) else {
        return Vec::new();
    };
    let (label, keyword) = match (role, &record.params) {
        (ArrayGrip::Base, _) => ("Base point", "BASE POINT"),
        (ArrayGrip::Count, ArrayParams::Rectangular { .. }) => ("Columns", "COLUMNS"),
        (ArrayGrip::Count, _) => ("Items", "ITEMS"),
        (ArrayGrip::Rows, _) => ("Rows", "ROWS"),
        (ArrayGrip::Spacing, ArrayParams::Rectangular { .. }) => ("Spacing", "SPACING"),
        (ArrayGrip::Spacing, ArrayParams::Polar { .. }) => ("Angle between", "ANGLE BETWEEN"),
        (ArrayGrip::Spacing, ArrayParams::Path { .. }) => ("Items", "ITEMS"),
        (ArrayGrip::RowSpacing, ArrayParams::Rectangular { .. }) => ("Spacing", "SPACING"),
        (ArrayGrip::RowSpacing, _) => ("Rows", "ROWS"),
        (ArrayGrip::Levels | ArrayGrip::LevelSpacing, _) => ("Levels", "LEVELS"),
    };
    vec![
        GripMenuItem {
            label: "Stretch",
            action: GripMenuAction::Stretch,
        },
        GripMenuItem {
            label,
            action: GripMenuAction::ArrayOption(keyword),
        },
    ]
}

/// One grip drag on an associative array. The drag keeps the array as it was
/// when the drag began and works out, for each point the cursor reaches, the
/// array that point would make. Nothing is written to the drawing until release.
pub(crate) struct ArrayGripDrag {
    original: ArrayRecord,
    path: Option<EntityType>,
    /// How far the base grip has moved the whole array.
    translation: DVec3,
    /// The layout the drag shows and release writes: the last layout a step
    /// could build.
    pub(crate) candidate: ArrayLayout,
    /// Why the latest step was refused. The candidate keeps the layout before it.
    pub(crate) error: Option<String>,
}

impl ArrayGripDrag {
    pub(crate) fn new(original: ArrayRecord, path: Option<EntityType>) -> Self {
        let candidate = layout_of_record(&original);
        Self {
            original,
            path,
            translation: DVec3::ZERO,
            candidate,
            error: None,
        }
    }

    /// The model-space INSERT of the array being dragged.
    pub(crate) fn insert(&self) -> Handle {
        self.original.insert
    }

    /// Whether release would change the array.
    pub(crate) fn changed(&self) -> bool {
        self.candidate != layout_of_record(&self.original)
    }

    /// The original record, with the base grip's translation applied to its anchor.
    fn reference(&self) -> ArrayRecord {
        let mut record = self.original.clone();
        record.anchor = self.original.anchor + self.translation;
        record
    }

    /// Applies one grip step. A refused step leaves the candidate as it was and
    /// records why.
    pub(crate) fn step(&mut self, grip_id: usize, apply: &GripApply) {
        match self.apply(grip_id, apply) {
            Ok((translation, layout)) => {
                self.translation = translation;
                self.candidate = layout;
                self.error = None;
            }
            Err(message) => self.error = Some(message),
        }
    }

    /// The translation the step leaves and the layout it makes.
    fn apply(&self, grip_id: usize, apply: &GripApply) -> Result<(DVec3, ArrayLayout), String> {
        let role = ArrayGrip::from_id(grip_id).ok_or_else(|| {
            crate::t!("This grip does not belong to an associative array.").into_owned()
        })?;
        if role == ArrayGrip::Base {
            let translation = match apply {
                GripApply::Translate(delta) => self.translation + *delta,
                GripApply::Absolute(point) => {
                    let origin = origin_of(&self.original)
                        .ok_or_else(|| crate::t!("The array has no origin item.").into_owned())?;
                    *point - origin
                }
            };
            let layout = ArrayLayout {
                params: self.original.params.clone(),
                base: self.original.base,
                anchor: self.original.anchor + translation,
                placements: self.original.placements.clone(),
            };
            return Ok((translation, layout));
        }
        let reference = self.reference();
        let point = match apply {
            GripApply::Absolute(point) => *point,
            GripApply::Translate(delta) => {
                let grip = array_grip_points(&reference, self.path.as_ref())
                    .into_iter()
                    .find(|(candidate, _)| *candidate == role)
                    .map(|(_, world)| world)
                    .ok_or_else(|| {
                        crate::t!("This array grip is not drawn for the array.").into_owned()
                    })?;
                grip + *delta
            }
        };
        let params = self.params_for(&reference, role, point)?;
        let layout = self.layout_for(params, &reference)?;
        Ok((self.translation, layout))
    }

    /// The layout the array takes with `params`, from the same construction
    /// ARRAYEDIT uses.
    fn layout_for(
        &self,
        params: ArrayParams,
        reference: &ArrayRecord,
    ) -> Result<ArrayLayout, String> {
        let command =
            ArrayEditCommand::new("ARRAYEDIT", EditMode::Grip, reference, self.path.clone());
        command.layout(&params, reference.base)
    }

    /// The parameters a grip drag to `point` sets: the count or spacing the grip
    /// stands for, measured from the origin item the way the grip is drawn.
    fn params_for(
        &self,
        reference: &ArrayRecord,
        role: ArrayGrip,
        point: DVec3,
    ) -> Result<ArrayParams, String> {
        let origin = origin_of(reference)
            .ok_or_else(|| crate::t!("The array has no origin item.").into_owned())?;
        let offset = point - origin;
        let stacking = reference.params.stacking();
        let mut params = reference.params.clone();
        match (&mut params, role) {
            (
                ArrayParams::Rectangular {
                    columns,
                    column_spacing,
                    angle,
                    ..
                },
                ArrayGrip::Count,
            ) => {
                let (sin, cos) = angle.sin_cos();
                let step = DVec3::new(cos, sin, 0.0) * *column_spacing;
                *columns = count_from(steps_along(offset, step, "column spacing")?, 0)?;
            }
            (ArrayParams::Rectangular { rows, angle, .. }, ArrayGrip::Rows) => {
                let (sin, cos) = angle.sin_cos();
                let step = DVec3::new(-sin, cos, 0.0) * stacking.row_spacing
                    + DVec3::Z * stacking.row_elevation;
                *rows = count_from(steps_along(offset, step, "row spacing")?, 0)?;
            }
            (
                ArrayParams::Rectangular {
                    column_spacing,
                    angle,
                    ..
                },
                ArrayGrip::Spacing,
            ) => {
                let (sin, cos) = angle.sin_cos();
                *column_spacing = offset.dot(DVec3::new(cos, sin, 0.0));
            }
            (
                ArrayParams::Rectangular {
                    row_spacing, angle, ..
                },
                ArrayGrip::RowSpacing,
            ) => {
                let (sin, cos) = angle.sin_cos();
                *row_spacing = offset.dot(DVec3::new(-sin, cos, 0.0));
            }
            (
                ArrayParams::Polar {
                    items, fill_angle, ..
                },
                ArrayGrip::Count,
            ) => {
                let step = polar_angle_between(*items, *fill_angle);
                if step.abs() <= 1e-12 {
                    return Err(crate::t!(
                        "The items are at the same angle, so their count cannot be set by its grip."
                    )
                    .into_owned());
                }
                let full = is_full_turn(*fill_angle);
                let radius = origin - reference.anchor;
                let turn = point_angle(point, reference.anchor) - radius.y.atan2(radius.x);
                let grip_index = if full {
                    f64::from(*items) - 1.0
                } else {
                    f64::from(*items)
                };
                let index = angle_near(turn, step * grip_index) / step;
                *items = count_from(index, i64::from(full))?;
            }
            (
                ArrayParams::Polar {
                    items, fill_angle, ..
                },
                ArrayGrip::Spacing,
            ) => {
                if *items <= 1 {
                    return Err(crate::t!("A single item has no angle between items.").into_owned());
                }
                let radius = origin - reference.anchor;
                let between = angle_near(
                    point_angle(point, reference.anchor) - radius.y.atan2(radius.x),
                    polar_angle_between(*items, *fill_angle),
                );
                if between.abs() <= 1e-12 {
                    return Err(crate::t!("The angle between items cannot be zero.").into_owned());
                }
                *fill_angle = between * f64::from(*items - 1);
            }
            (ArrayParams::Polar { row_spacing, .. }, ArrayGrip::RowSpacing) => {
                let radial = origin - reference.anchor;
                let outward = DVec3::new(radial.x, radial.y, 0.0).normalize_or_zero();
                if outward == DVec3::ZERO {
                    return Err(crate::t!(
                        "Row spacing cannot be measured from the centre of a polar array."
                    )
                    .into_owned());
                }
                *row_spacing = offset.dot(outward);
            }
            (
                ArrayParams::Path {
                    items,
                    item_spacing,
                    divide,
                    ..
                },
                ArrayGrip::Count,
            ) => {
                let distance = distance_along_path(self.path.as_ref(), reference.base, point)?;
                if *item_spacing <= 0.0 {
                    return Err(crate::t!("The item spacing must be positive.").into_owned());
                }
                *items = count_from(distance / *item_spacing, 1)?;
                if *divide {
                    *item_spacing = divided_spacing_along(self.path.as_ref(), *items)?;
                }
            }
            (ArrayParams::Path { divide: true, .. }, ArrayGrip::Spacing) => {
                return Err(crate::t!(
                    "Divide shares the path among the items, so the spacing follows the count; drag the count grip instead."
                )
                .into_owned());
            }
            (ArrayParams::Path { item_spacing, .. }, ArrayGrip::Spacing) => {
                let distance = distance_along_path(self.path.as_ref(), reference.base, point)?;
                if distance <= 1e-9 {
                    return Err(crate::t!("The item spacing must be positive.").into_owned());
                }
                *item_spacing = distance;
            }
            (ArrayParams::Path { row_spacing, .. }, ArrayGrip::RowSpacing) => {
                // Path rows step along the item's normal; the origin item's
                // normal is the Y axis (it is not turned).
                *row_spacing = offset.dot(DVec3::Y);
            }
            (
                ArrayParams::Rectangular {
                    levels,
                    level_spacing,
                    ..
                }
                | ArrayParams::Polar {
                    levels,
                    level_spacing,
                    ..
                }
                | ArrayParams::Path {
                    levels,
                    level_spacing,
                    ..
                },
                ArrayGrip::Levels,
            ) => {
                let step = DVec3::Z * *level_spacing;
                *levels = count_from(steps_along(offset, step, "level spacing")?, 0)?;
            }
            (
                ArrayParams::Rectangular { level_spacing, .. }
                | ArrayParams::Polar { level_spacing, .. }
                | ArrayParams::Path { level_spacing, .. },
                ArrayGrip::LevelSpacing,
            ) => {
                *level_spacing = offset.z;
            }
            _ => {
                return Err(crate::t!("This grip does not set a value of this array.").into_owned());
            }
        }
        Ok(params)
    }

    /// The preview of the candidate array: its items as exploded pieces, from
    /// the same placements release writes.
    pub(crate) fn preview_pieces(&self, document: &codec::CadDocument) -> Vec<EntityType> {
        let mut record = self.original.clone();
        record.params = self.candidate.params.clone();
        record.base = self.candidate.base;
        record.anchor = self.candidate.anchor;
        record.placements = self.candidate.placements.clone();
        crate::scene::array_assoc::exploded_array_pieces(document, &record)
    }
}

// ---- The Array tab ------------------------------------------------------------

/// A number field of the Array tab. Between and Total of one direction stay
/// consistent: Total is the spacing times the steps from the first item to the last.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ArrayField {
    Columns,
    ColumnBetween,
    ColumnTotal,
    Rows,
    RowBetween,
    RowTotal,
    Levels,
    LevelBetween,
    LevelTotal,
    Items,
    ItemBetween,
    ItemTotal,
    Fill,
}

/// A button of the Array tab that turns a property on or off, or names an option
/// this array does not support yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ArrayToggle {
    Associative,
    RotateItems,
    Direction,
    AlignItems,
    /// The path's method button: the array is measured, and Divide is not supported.
    Measure,
    TangentDirection,
    ZDirection,
}

/// What the Array tab asks of the array command: a control pressed, or a field
/// given its typed value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ArrayTabAction {
    Field(ArrayField),
    Toggle(ArrayToggle),
    BasePoint,
    Close,
}

/// The values the Array tab shows. Lengths are in drawing units, angles in degrees.
#[derive(Clone, Debug, PartialEq)]
pub struct ArrayTabModel {
    pub kind: ArrayKind,
    /// The array command is waiting at its prompt ("Array Creation"); otherwise the
    /// tab shows a selected array ("Array").
    pub creating: bool,
    pub columns: u32,
    pub column_between: f64,
    pub column_total: f64,
    pub rows: u32,
    pub row_between: f64,
    pub row_total: f64,
    pub levels: u32,
    pub level_between: f64,
    pub level_total: f64,
    pub items: u32,
    /// The distance between items (path), or the angle between them (polar, degrees).
    pub item_between: f64,
    pub item_total: f64,
    /// The fill angle of a polar array, in degrees; negative is clockwise.
    pub fill: f64,
    pub rotate_items: bool,
    pub clockwise: bool,
    pub align_items: bool,
}

impl ArrayTabModel {
    /// The tab's values for `params`.
    pub(crate) fn of(params: &ArrayParams, creating: bool) -> Self {
        let stacking = params.stacking();
        let mut model = Self {
            kind: params.kind(),
            creating,
            columns: 0,
            column_between: 0.0,
            column_total: 0.0,
            rows: stacking.rows,
            row_between: stacking.row_spacing,
            row_total: f64::from(stacking.rows.saturating_sub(1)) * stacking.row_spacing,
            levels: stacking.levels,
            level_between: stacking.level_spacing,
            level_total: f64::from(stacking.levels.saturating_sub(1)) * stacking.level_spacing,
            items: 0,
            item_between: 0.0,
            item_total: 0.0,
            fill: 0.0,
            rotate_items: false,
            clockwise: false,
            align_items: false,
        };
        match params {
            ArrayParams::Rectangular {
                columns,
                column_spacing,
                ..
            } => {
                model.columns = *columns;
                model.column_between = *column_spacing;
                model.column_total = f64::from(columns.saturating_sub(1)) * column_spacing;
            }
            ArrayParams::Polar {
                items,
                fill_angle,
                rotate_items,
                ..
            } => {
                model.items = *items;
                model.item_between = polar_angle_between(*items, *fill_angle).to_degrees();
                model.fill = fill_angle.to_degrees();
                model.rotate_items = *rotate_items;
                model.clockwise = *fill_angle < 0.0;
            }
            ArrayParams::Path {
                items,
                item_spacing,
                align_items,
                ..
            } => {
                model.items = *items;
                model.item_between = *item_spacing;
                model.item_total = f64::from(items.saturating_sub(1)) * item_spacing;
                model.align_items = *align_items;
            }
        }
        model
    }

    /// The field's value as the tab shows it.
    pub fn value(&self, field: ArrayField) -> String {
        match field {
            ArrayField::Columns => self.columns.to_string(),
            ArrayField::ColumnBetween => number(self.column_between),
            ArrayField::ColumnTotal => number(self.column_total),
            ArrayField::Rows => self.rows.to_string(),
            ArrayField::RowBetween => number(self.row_between),
            ArrayField::RowTotal => number(self.row_total),
            ArrayField::Levels => self.levels.to_string(),
            ArrayField::LevelBetween => number(self.level_between),
            ArrayField::LevelTotal => number(self.level_total),
            ArrayField::Items => self.items.to_string(),
            ArrayField::ItemBetween => number(self.item_between),
            ArrayField::ItemTotal => number(self.item_total),
            ArrayField::Fill => number(self.fill),
        }
    }
}

/// A value shown with up to four decimals, without trailing zeros.
fn number(value: f64) -> String {
    let text = format!("{value:.4}");
    let trimmed = text.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() || trimmed == "-" {
        "0".to_string()
    } else {
        trimmed.to_string()
    }
}

/// The field does not belong to this array type.
fn not_for_this_array() -> CmdResult {
    CmdResult::ReportError(crate::t!("This value does not belong to this array.").into_owned())
}

/// A count typed into `slot`; Enter keeps it.
fn set_count(slot: &mut u32, text: &str, minimum: u32) -> Result<(), CmdResult> {
    if let Some(value) = typed_count(text, minimum)? {
        *slot = value;
    }
    Ok(())
}

/// A length typed into `slot`; Enter keeps it.
fn set_length(slot: &mut f64, text: &str) -> Result<(), CmdResult> {
    if let Some(value) = typed_length(text)? {
        *slot = value;
    }
    Ok(())
}

/// The spacing that spreads `total` over `count` items, first to last.
fn spacing_for_total(total: f64, count: u32) -> Result<f64, CmdResult> {
    if count < 2 {
        return Err(CmdResult::ReportError(
            crate::t!("A total needs at least two items.").into_owned(),
        ));
    }
    Ok(total / f64::from(count - 1))
}

/// A total typed for `count` items, which sets the spacing between them.
fn set_total(spacing: &mut f64, count: u32, text: &str) -> Result<(), CmdResult> {
    if let Some(total) = typed_length(text)? {
        *spacing = spacing_for_total(total, count)?;
    }
    Ok(())
}

/// The rows and levels of any array type, as (rows, row spacing, levels, level spacing).
fn stacking_fields(params: &mut ArrayParams) -> (&mut u32, &mut f64, &mut u32, &mut f64) {
    match params {
        ArrayParams::Rectangular {
            rows,
            row_spacing,
            levels,
            level_spacing,
            ..
        }
        | ArrayParams::Polar {
            rows,
            row_spacing,
            levels,
            level_spacing,
            ..
        }
        | ArrayParams::Path {
            rows,
            row_spacing,
            levels,
            level_spacing,
            ..
        } => (rows, row_spacing, levels, level_spacing),
    }
}

/// Changes the field of `params` to the typed value, the way its option would.
fn apply_field(params: &mut ArrayParams, field: ArrayField, text: &str) -> Result<(), CmdResult> {
    match field {
        ArrayField::Columns | ArrayField::ColumnBetween | ArrayField::ColumnTotal => {
            let ArrayParams::Rectangular {
                columns,
                column_spacing,
                ..
            } = params
            else {
                return Err(not_for_this_array());
            };
            match field {
                ArrayField::Columns => set_count(columns, text, 1),
                ArrayField::ColumnBetween => set_length(column_spacing, text),
                _ => set_total(column_spacing, *columns, text),
            }
        }
        ArrayField::Rows | ArrayField::RowBetween | ArrayField::RowTotal => {
            let (rows, row_spacing, _, _) = stacking_fields(params);
            match field {
                ArrayField::Rows => set_count(rows, text, 1),
                ArrayField::RowBetween => set_length(row_spacing, text),
                _ => set_total(row_spacing, *rows, text),
            }
        }
        ArrayField::Levels | ArrayField::LevelBetween | ArrayField::LevelTotal => {
            let (_, _, levels, level_spacing) = stacking_fields(params);
            match field {
                ArrayField::Levels => set_count(levels, text, 1),
                ArrayField::LevelBetween => set_length(level_spacing, text),
                _ => set_total(level_spacing, *levels, text),
            }
        }
        ArrayField::Items => match params {
            ArrayParams::Polar { items, .. } | ArrayParams::Path { items, .. } => {
                set_count(items, text, 1)
            }
            ArrayParams::Rectangular { .. } => Err(not_for_this_array()),
        },
        ArrayField::ItemBetween => match params {
            ArrayParams::Path { item_spacing, .. } => set_length(item_spacing, text),
            ArrayParams::Polar {
                items, fill_angle, ..
            } => {
                if is_full_turn(*fill_angle) {
                    return Err(CmdResult::ReportError(
                        crate::t!("The items fill a full turn; change the Fill angle instead.")
                            .into_owned(),
                    ));
                }
                if *items < 2 {
                    return Err(CmdResult::ReportError(
                        crate::t!("A single item has no angle between items.").into_owned(),
                    ));
                }
                if let Some(angle) = typed_angle(text)? {
                    *fill_angle = angle * f64::from(*items - 1);
                }
                Ok(())
            }
            ArrayParams::Rectangular { .. } => Err(not_for_this_array()),
        },
        ArrayField::ItemTotal => match params {
            ArrayParams::Path {
                items,
                item_spacing,
                ..
            } => set_total(item_spacing, *items, text),
            _ => Err(not_for_this_array()),
        },
        ArrayField::Fill => match params {
            ArrayParams::Polar { fill_angle, .. } => {
                if let Some(angle) = typed_angle(text)? {
                    *fill_angle = angle;
                }
                Ok(())
            }
            _ => Err(not_for_this_array()),
        },
    }
}

impl ArrayEditCommand {
    /// The Array tab's values for this array. The tab shows "Array Creation" while
    /// the array command that made it waits, and "Array" for an array ARRAYEDIT edits.
    pub(crate) fn tab_model(&self) -> ArrayTabModel {
        let creating = matches!(self.command, "ARRAYRECT" | "ARRAYPOLAR" | "ARRAYPATH");
        ArrayTabModel::of(&self.params, creating)
    }

    /// Answers one Array tab control, or a value typed into a field, as the grip
    /// prompt's option would. Values commit through the same construction as
    /// ARRAYEDIT, so the array is regenerated as one step.
    pub(crate) fn tab_action(&mut self, action: ArrayTabAction, text: &str) -> CmdResult {
        match action {
            ArrayTabAction::Close => CmdResult::Finish,
            ArrayTabAction::BasePoint => self
                .start_option("BASE POINT")
                .unwrap_or_else(not_an_option),
            ArrayTabAction::Toggle(toggle) => self.toggle(toggle),
            ArrayTabAction::Field(field) => {
                let mut draft = self.params.clone();
                match apply_field(&mut draft, field, text) {
                    Ok(()) if draft == self.params => CmdResult::NeedPoint,
                    Ok(()) => {
                        self.draft = draft;
                        self.commit()
                    }
                    Err(result) => result,
                }
            }
        }
    }

    /// Flips a property the array has, or names the option this array does not support.
    fn toggle(&mut self, toggle: ArrayToggle) -> CmdResult {
        let mut draft = self.params.clone();
        match (&mut draft, toggle) {
            (ArrayParams::Polar { rotate_items, .. }, ArrayToggle::RotateItems) => {
                *rotate_items = !*rotate_items;
            }
            (ArrayParams::Polar { fill_angle, .. }, ArrayToggle::Direction) => {
                *fill_angle = -*fill_angle;
            }
            (ArrayParams::Path { align_items, .. }, ArrayToggle::AlignItems) => {
                *align_items = !*align_items;
            }
            (ArrayParams::Path { items, item_spacing, divide, .. }, ArrayToggle::Measure) => {
                *divide = !*divide;
                if *divide {
                    match self.divided_spacing_for(*items) {
                        Ok(spacing) => *item_spacing = spacing,
                        Err(error) => return CmdResult::ReportError(error),
                    }
                }
            }
            // The array is associative; switching the button off makes it independent.
            (_, ArrayToggle::Associative) => {
                return CmdResult::DissociateAssociativeArray {
                    command: self.command,
                    insert: self.insert,
                }
            }
            (_, ArrayToggle::TangentDirection) => return unsupported("Tangent direction"),
            (ArrayParams::Path { maintain_z, .. }, ArrayToggle::ZDirection) => {
                let next = !*maintain_z;
                if !next && !self.path.as_ref().is_some_and(path_lies_in_xy_plane) {
                    return CmdResult::ReportError(
                        crate::t!("ARRAYEDIT: Z direction No needs a path in the XY plane.")
                            .into_owned(),
                    );
                }
                *maintain_z = next;
            }
            (_, ArrayToggle::ZDirection) => return unsupported("Z direction"),
            _ => return not_for_this_array(),
        }
        self.draft = draft;
        self.commit()
    }
}

/// The Array tab's values for a selected array, which has no command yet.
pub(crate) fn array_tab_model_of(record: &ArrayRecord) -> ArrayTabModel {
    ArrayTabModel::of(&record.params, false)
}

#[cfg(test)]
mod path_items_round_trip_tests {
    //! ARRAYEDIT Items on a path array, saved to DWG and DXF: the stored
    //! parameters alone recompute the items the drawing holds (KN1-047).
    use super::*;
    use crate::modules::draw::modify::array::path_array_with;
    use crate::scene::Scene;
    use codec::entities::{Circle, Line};
    use codec::objects::{AssociativeData, AssociativeObject, ObjectType};
    use codec::types::Vector3;
    use std::io::Cursor;

    /// A path array of five items along a 30-long line, made as ARRAYPATH makes
    /// it (Measure, spacing 3), then Items 4 by ARRAYEDIT.
    fn path_array_edited_to_four_items() -> (Scene, Handle) {
        let mut scene = Scene::new();
        let path = Line::from_points(Vector3::new(0.0, 10.0, 0.0), Vector3::new(30.0, 10.0, 0.0));
        let path_handle = scene.add_entity(EntityType::Line(path));
        let mut circle = Circle::new();
        circle.radius = 1.0;
        let source = scene.add_entity(EntityType::Circle(circle));
        let path_entity = scene.document.get_entity(path_handle).cloned().expect("path");
        let made = path_array_with(
            &[source],
            &path_entity,
            DVec3::new(15.0, 10.0, 0.0),
            true,
            5,
            3.0,
            3.0,
            false,
            true,
        );
        let CmdResult::CreateAssociativeArray { layout, .. } = made else {
            panic!("the path array is made");
        };
        let insert = scene
            .create_associative_array(&[source], &layout)
            .expect("the array is created");
        let record = scene.associative_array(insert).expect("associative");
        let mut edit = ArrayEditCommand::new("ARRAYEDIT", EditMode::ArrayEdit, &record, Some(path_entity));
        // Items on a Measure path asks the spacing first (kept at 3), then the count.
        assert!(matches!(
            edit.on_text_input("I"),
            Some(CmdResult::NeedPoint)
        ));
        assert!(matches!(
            edit.on_text_input("3"),
            Some(CmdResult::ReportMeasurement(_))
        ));
        let Some(CmdResult::RegenerateAssociativeArray { layout, .. }) = edit.on_text_input("4")
        else {
            panic!("Items 4 with the spacing kept regenerates the array");
        };
        assert!(scene.regenerate_associative_array(insert, &layout));
        (scene, insert)
    }

    fn through_dxf(scene: &Scene) -> Scene {
        let bytes = codec::DxfWriter::new(&scene.document)
            .write_to_vec()
            .expect("the drawing writes to DXF");
        let doc = codec::DxfReader::from_reader(Cursor::new(bytes))
            .expect("open DXF")
            .read()
            .expect("read DXF");
        let mut reopened = Scene::new();
        reopened.document = doc;
        reopened
    }

    fn through_dwg(scene: &Scene) -> Scene {
        let bytes = codec::DwgWriter::write_to_vec(&scene.document).expect("the drawing writes to DWG");
        let doc = codec::DwgReader::from_stream(Cursor::new(bytes))
            .read()
            .expect("read DWG");
        let mut reopened = Scene::new();
        reopened.document = doc;
        reopened
    }

    /// The items the stored parameters describe, computed from the path curve and
    /// the parameters alone, equal the item records the drawing holds.
    fn assert_parameters_recompute_the_items(scene: &Scene, insert: Handle) {
        let record = scene.associative_array(insert).expect("still associative");
        let ArrayParams::Path {
            items,
            item_spacing,
            align_items,
            divide,
            path,
            ..
        } = record.params.clone()
        else {
            panic!("a path array reads back as a path array");
        };
        assert_eq!(items, 4, "Items 4 is stored");
        assert!(!divide, "Measure is stored");
        assert!((item_spacing - 3.0).abs() <= 1e-9, "the spacing is kept");
        let path_entity = scene
            .document
            .get_entity(path)
            .cloned()
            .expect("the path curve is in the drawing");
        let tangent = match record.params {
            ArrayParams::Path { tangent, .. } => tangent,
            _ => panic!("a path array"),
        };
        let recomputed = crate::modules::draw::modify::array::path_array_placements(
            &path_entity,
            record.base,
            record.anchor,
            items,
            item_spacing,
            align_items,
            tangent,
            record.params.stacking(),
        )
        .expect("the stored parameters place items along the path");
        assert_eq!(recomputed.len(), record.placements.len(), "item count");
        for (ours, stored) in record.placements.iter().zip(&recomputed) {
            assert_eq!(ours.location, stored.location);
            assert!((ours.offset - stored.offset).length() <= 1e-9, "{:?} != {:?}", ours.offset, stored.offset);
        }
        assert!(
            (record.placements[3].offset - DVec3::new(9.0, 10.0, 0.0)).length() <= 1e-9,
            "the fourth item sits 9 along the path"
        );
        // Measure writes AutoCAD's eleven values, with no Divide value.
        let Some(ObjectType::Associative(AssociativeObject {
            data: AssociativeData::Action(action),
            ..
        })) = scene.document.objects.get(&record.action)
        else {
            panic!("the array's action is in the drawing");
        };
        let names: Vec<&str> = action.values.iter().map(|value| value.name.as_str()).collect();
        assert_eq!(names.len(), 11, "{names:?}");
        assert!(!names.contains(&"Divide"), "{names:?}");
    }

    #[test]
    fn items_edited_in_the_drawing_are_recomputed_from_the_stored_parameters_after_dxf() {
        let (scene, insert) = path_array_edited_to_four_items();
        let reopened = through_dxf(&scene);
        assert_parameters_recompute_the_items(&reopened, insert);
    }

    /// ARRAYEDIT Z direction No on the XY path regenerates the array with the choice
    /// stored as MaintainZ; the choice reads back after a save and reopen (KN1-046).
    fn z_direction_no_survives(reopen: fn(&Scene) -> Scene) {
        let (mut scene, insert) = path_array_edited_to_four_items();
        let record = scene.associative_array(insert).expect("associative");
        let ArrayParams::Path { path, .. } = record.params.clone() else {
            panic!("a path array");
        };
        let path_entity = scene.document.get_entity(path).cloned().expect("path");
        let mut edit =
            ArrayEditCommand::new("ARRAYEDIT", EditMode::ArrayEdit, &record, Some(path_entity));
        assert!(matches!(edit.on_text_input("Z"), Some(CmdResult::NeedPoint)));
        let Some(CmdResult::RegenerateAssociativeArray { layout, .. }) = edit.on_text_input("N")
        else {
            panic!("Z direction No regenerates the array");
        };
        assert!(scene.regenerate_associative_array(insert, &layout));
        let reopened = reopen(&scene);
        let read = reopened.associative_array(insert).expect("still associative");
        assert!(
            matches!(read.params, ArrayParams::Path { maintain_z: false, items: 4, .. }),
            "{:?}",
            read.params
        );
        assert_eq!(read.placements.len(), 4);
    }

    #[test]
    fn z_direction_no_is_stored_and_read_back_after_dxf() {
        z_direction_no_survives(through_dxf);
    }

    #[test]
    fn z_direction_no_is_stored_and_read_back_after_dwg() {
        z_direction_no_survives(through_dwg);
    }

    /// Tangent direction Normal on the path array is stored as TangentOrientationAngle
    /// (pi/2 on a path along +X) and turns the items a quarter turn; both read back
    /// after a save and reopen (M3-015).
    fn tangent_normal_survives(reopen: fn(&Scene) -> Scene) {
        let (mut scene, insert) = path_array_edited_to_four_items();
        let record = scene.associative_array(insert).expect("associative");
        let ArrayParams::Path { path, .. } = record.params.clone() else {
            panic!("a path array");
        };
        let path_entity = scene.document.get_entity(path).cloned().expect("path");
        let mut edit =
            ArrayEditCommand::new("ARRAYEDIT", EditMode::ArrayEdit, &record, Some(path_entity));
        assert!(matches!(edit.on_text_input("T"), Some(CmdResult::NeedPoint)));
        let Some(CmdResult::RegenerateAssociativeArray { layout, .. }) = edit.on_text_input("N")
        else {
            panic!("Tangent direction Normal regenerates the array");
        };
        assert!(scene.regenerate_associative_array(insert, &layout));
        let reopened = reopen(&scene);
        let read = reopened.associative_array(insert).expect("still associative");
        match read.params {
            ArrayParams::Path { tangent, items: 4, .. } => assert!(
                (tangent - std::f64::consts::FRAC_PI_2).abs() <= 1e-9,
                "tangent {tangent}"
            ),
            other => panic!("a four-item path array expected: {other:?}"),
        }
        assert_eq!(read.placements.len(), 4);
        for placement in &read.placements {
            let turn = (placement.rotation + std::f64::consts::FRAC_PI_2)
                .rem_euclid(std::f64::consts::TAU);
            assert!(
                turn < 1e-9 || turn > std::f64::consts::TAU - 1e-9,
                "item {:?} turned {}",
                placement.location,
                placement.rotation
            );
        }
    }

    #[test]
    fn tangent_normal_is_stored_and_read_back_after_dxf() {
        tangent_normal_survives(through_dxf);
    }

    #[test]
    fn tangent_normal_is_stored_and_read_back_after_dwg() {
        tangent_normal_survives(through_dwg);
    }

    /// Z direction No on a path that rises out of the XY plane is refused by name, and
    /// the draft keeps Yes, so the array is not regenerated (KN1-046).
    #[test]
    fn z_direction_no_is_refused_on_a_path_off_the_xy_plane() {
        let (scene, insert) = path_array_edited_to_four_items();
        let record = scene.associative_array(insert).expect("associative");
        let rising = Line::from_points(
            Vector3::new(0.0, 10.0, 0.0),
            Vector3::new(30.0, 10.0, 10.0),
        );
        let mut edit = ArrayEditCommand::new(
            "ARRAYEDIT",
            EditMode::ArrayEdit,
            &record,
            Some(EntityType::Line(rising)),
        );
        assert!(matches!(edit.on_text_input("Z"), Some(CmdResult::NeedPoint)));
        assert!(
            matches!(
                edit.on_text_input("N"),
                Some(CmdResult::ReportError(message))
                    if message.contains("Z direction No needs a path in the XY plane")
            ),
            "the rising path is refused by name"
        );
    }

    #[test]
    fn items_edited_in_the_drawing_are_recomputed_from_the_stored_parameters_after_dwg() {
        let (scene, insert) = path_array_edited_to_four_items();
        let reopened = through_dwg(&scene);
        assert_parameters_recompute_the_items(&reopened, insert);
    }
}
