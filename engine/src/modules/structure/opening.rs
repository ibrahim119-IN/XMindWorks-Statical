//! The OPENING tool (S1-B, `plan/phases/S1.md`): a closed rectangle on
//! `STR OPENING` with both diagonals, which the ETABS export reads as the opening.
//!
//! The rectangle is the object, carrying its record. Each diagonal is a
//! drawing-only LINE piece on `STR OPENING`, linked to the rectangle by its `Piece`
//! record. Preview, commit and Convert share the construction below.

use codec::entities::{Line, LwPolyline};
use codec::types::{Handle, Vector2, Vector3};
use codec::EntityType;
use glam::{DVec2, DVec3};

use crate::command::{CadCommand, CmdOption, CmdResult, InputKind, SelectionEntity, WorkingPlane};
use crate::structural::{self, PieceKind, StructError, StructKind, StructRecord, StructuralCommit};

use super::column::{self, closed_polyline, convert_selection, Rectangle};

inventory::submit!(crate::command::CommandRegistration {
    names: &["OPENING"]
});

/// The opening object for `poly`, already in its own frame, with its record on
/// it, and its two diagonals as pieces. `replaces` names the entity it takes
/// the place of, for Convert.
pub(crate) fn opening_commit(
    mut poly: LwPolyline,
    replaces: Option<Handle>,
) -> Result<StructuralCommit, StructError> {
    let kind = StructKind::Opening;
    poly.common.layer = structural::layer_for(&kind);
    StructRecord::Object(kind).write_xdata(&mut poly.common.extended_data)?;
    let corners: Vec<DVec2> = column::positions(&poly);
    if corners.len() != 4 {
        return Err(StructError::NotARectangle);
    }
    let mut pieces = Vec::with_capacity(2);
    for (a, b) in [(corners[0], corners[2]), (corners[1], corners[3])] {
        let mut line = Line::from_points(
            Vector3::new(a.x, a.y, poly.elevation),
            Vector3::new(b.x, b.y, poly.elevation),
        );
        line.normal = poly.normal;
        pieces.push((PieceKind::OpeningDiagonal, EntityType::Line(line)));
    }
    Ok(StructuralCommit {
        object: EntityType::LwPolyline(poly),
        replaces,
        pieces,
    })
}

/// Rebuild the two diagonals by the commit's four-corner rule.
pub(crate) fn plan_regenerate(
    source: &impl structural::RecordSource,
    handle: Handle,
    record: &StructRecord,
) -> Result<(Vec<(Handle, EntityType)>, Vec<EntityType>, Vec<Handle>), StructError> {
    if !matches!(record, StructRecord::Object(StructKind::Opening)) {
        return Ok((Vec::new(), Vec::new(), Vec::new()));
    }
    let doc = source.structural_document();
    let Some(EntityType::LwPolyline(poly)) = doc.get_entity(handle) else {
        return Ok((Vec::new(), Vec::new(), Vec::new()));
    };
    if column::read_rectangle(poly).is_err() {
        return Ok((Vec::new(), Vec::new(), Vec::new()));
    }
    let commit = opening_commit(poly.clone(), Some(handle))?;
    let mut existing = column::pieces_of(source, handle)
        .into_iter()
        .filter(|piece| {
            matches!(
                StructRecord::read(doc, *piece),
                Ok(Some(StructRecord::Piece {
                    part: PieceKind::OpeningDiagonal,
                    ..
                }))
            )
        })
        .collect::<Vec<_>>();
    existing.sort_by_key(|piece| piece.value());
    let mut regenerated = Vec::new();
    let mut added = Vec::new();
    for (index, (part, mut piece)) in commit.pieces.into_iter().enumerate() {
        match existing.get(index) {
            Some(&old) => regenerated.push((old, piece)),
            None => {
                piece.common_mut().layer = structural::piece_layer(part).to_owned();
                StructRecord::Piece {
                    part,
                    parent: handle,
                }
                .write_xdata(&mut piece.common_mut().extended_data)?;
                added.push(piece);
            }
        }
    }
    Ok((regenerated, added, existing.into_iter().skip(2).collect()))
}

/// The opening rectangle with corners `a` and `b` (plane-local) and elevation
/// `elevation`, as a closed outline.
fn rectangle_between(a: DVec2, b: DVec2, elevation: f64) -> LwPolyline {
    let (x0, x1) = (a.x.min(b.x), a.x.max(b.x));
    let (y0, y1) = (a.y.min(b.y), a.y.max(b.y));
    closed_polyline(
        &[
            DVec2::new(x0, y0),
            DVec2::new(x1, y0),
            DVec2::new(x1, y1),
            DVec2::new(x0, y1),
        ],
        elevation,
    )
}

/// The opening between two opposite corners, `a` and `b`, in the plane's frame.
fn placed_opening(plane: WorkingPlane, a: DVec3, b: DVec3) -> Result<StructuralCommit, String> {
    if (a.x - b.x).abs() <= 0.0 || (a.y - b.y).abs() <= 0.0 {
        return Err("Opening width and height must be nonzero.".to_owned());
    }
    let poly = rectangle_between(DVec2::new(a.x, a.y), DVec2::new(b.x, b.y), a.z);
    let EntityType::LwPolyline(poly) = plane.place_entity(EntityType::LwPolyline(poly)) else {
        return Err(StructError::Malformed.to_string());
    };
    opening_commit(poly, None).map_err(|error| error.to_string())
}

/// The opening that converts the existing rectangle `rectangle`, drawn as
/// `original` with handle `handle`.
fn converted_opening(
    handle: Handle,
    original: &LwPolyline,
    rectangle: &Rectangle,
) -> Result<StructuralCommit, StructError> {
    let mut poly = original.clone();
    poly.vertices = rectangle
        .corners
        .iter()
        .map(|corner| codec::entities::LwVertex::new(Vector2::new(corner.x, corner.y)))
        .collect();
    poly.is_closed = true;
    opening_commit(poly, Some(handle))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Corner,
    Opposite,
    Convert,
}

/// The OPENING tool: a rectangle picked by two opposite corners, or converted
/// from closed rectangles picked from the drawing.
pub struct OpeningCommand {
    step: Step,
    first: Option<DVec3>,
    plane: WorkingPlane,
    selection: Vec<SelectionEntity>,
    chosen: Vec<Handle>,
}

impl Default for OpeningCommand {
    fn default() -> Self {
        Self::new()
    }
}

impl OpeningCommand {
    pub fn new() -> Self {
        Self {
            step: Step::Corner,
            first: None,
            plane: WorkingPlane::default(),
            selection: Vec::new(),
            chosen: Vec::new(),
        }
    }

    /// The opening between the first corner and `cursor`, as its entities: the
    /// rectangle and its two diagonals. Empty before the first corner.
    fn pieces_at(&self, cursor: DVec3) -> Option<StructuralCommit> {
        let first = self.first?;
        placed_opening(
            self.plane,
            self.plane.to_local(first),
            self.plane.to_local(cursor),
        )
        .ok()
    }

    fn finish_convert(&mut self) -> CmdResult {
        self.step = Step::Corner;
        let chosen = std::mem::take(&mut self.chosen);
        let selection = std::mem::take(&mut self.selection);
        if chosen.is_empty() {
            return CmdResult::NeedPoint;
        }
        let conversion = convert_selection(&selection, &chosen, converted_opening);
        let note = conversion.skipped_note();
        if conversion.commits.is_empty() {
            return CmdResult::ReportError(
                note.unwrap_or_else(|| "No closed rectangle was selected.".to_owned()),
            );
        }
        let result = CmdResult::CommitStructural(conversion.commits);
        match note {
            Some(note) => CmdResult::Noted {
                result: Box::new(result),
                note,
            },
            None => result,
        }
    }
}

impl CadCommand for OpeningCommand {
    fn name(&self) -> &'static str {
        "OPENING"
    }

    fn set_working_plane(&mut self, plane: WorkingPlane) {
        self.plane = plane;
    }

    fn prompt(&self) -> String {
        match self.step {
            Step::Corner => "Opening  Specify first corner or [Convert]:".to_owned(),
            Step::Opposite => "Opening  Specify opposite corner:".to_owned(),
            Step::Convert => {
                "Opening  Select closed rectangular polylines to convert, then press Enter:"
                    .to_owned()
            }
        }
    }

    fn options(&self) -> Vec<CmdOption> {
        match self.step {
            Step::Corner => vec![CmdOption::new("Convert", "CONVERT")],
            _ => Vec::new(),
        }
    }

    fn point_step_accepts_keywords(&self) -> bool {
        self.step == Step::Corner
    }

    fn input_kind(&self) -> InputKind {
        InputKind::Point
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        match (self.step, text.trim().to_ascii_uppercase().as_str()) {
            (Step::Corner, "C" | "CONVERT") => {
                self.step = Step::Convert;
                Some(CmdResult::NeedPoint)
            }
            _ => None,
        }
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        match self.step {
            Step::Corner => {
                self.first = Some(pt);
                self.step = Step::Opposite;
                CmdResult::NeedPoint
            }
            Step::Opposite => {
                let Some(first) = self.first else {
                    self.step = Step::Corner;
                    return CmdResult::NeedPoint;
                };
                let result = placed_opening(
                    self.plane,
                    self.plane.to_local(first),
                    self.plane.to_local(pt),
                );
                match result {
                    Ok(commit) => {
                        self.first = None;
                        self.step = Step::Corner;
                        CmdResult::CommitStructural(vec![commit])
                    }
                    Err(message) => CmdResult::ReportError(message),
                }
            }
            Step::Convert => CmdResult::NeedPoint,
        }
    }

    fn on_enter(&mut self) -> CmdResult {
        match self.step {
            Step::Corner => CmdResult::Cancel,
            Step::Convert => self.finish_convert(),
            Step::Opposite => {
                self.first = None;
                self.step = Step::Corner;
                CmdResult::NeedPoint
            }
        }
    }

    fn on_escape(&mut self) -> CmdResult {
        match self.step {
            Step::Corner => CmdResult::Cancel,
            _ => {
                self.first = None;
                self.chosen.clear();
                self.step = Step::Corner;
                CmdResult::NeedPoint
            }
        }
    }

    fn preview_entities(&self, pt: DVec3) -> Vec<EntityType> {
        if self.step != Step::Opposite {
            return Vec::new();
        }
        match self.pieces_at(pt) {
            Some(commit) => std::iter::once(commit.object)
                .chain(commit.pieces.into_iter().map(|(_, piece)| piece))
                .collect(),
            None => Vec::new(),
        }
    }

    fn is_selection_gathering(&self) -> bool {
        self.step == Step::Convert
    }

    fn selection_entities_exclude_locked(&self) -> bool {
        true
    }

    fn inject_selection_entities(&mut self, entities: Vec<SelectionEntity>) {
        self.selection = entities;
    }

    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CmdResult {
        self.chosen = handles;
        CmdResult::NeedPoint
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use codec::entities::LwVertex;

    fn a_rectangle(x0: f64, y0: f64, x1: f64, y1: f64) -> LwPolyline {
        let mut poly = LwPolyline::new();
        poly.vertices = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
            .iter()
            .map(|&(x, y)| LwVertex::new(Vector2::new(x, y)))
            .collect();
        poly.is_closed = true;
        poly
    }

    #[test]
    fn an_opening_commit_has_its_record_layer_and_two_diagonals() {
        let commit = opening_commit(a_rectangle(0.0, 0.0, 2.0, 1.0), None).unwrap();
        let EntityType::LwPolyline(poly) = &commit.object else {
            panic!("the object is a polyline");
        };
        assert_eq!(poly.common.layer, "STR OPENING");
        assert_eq!(
            StructRecord::from_xdata(&poly.common.extended_data),
            Ok(Some(StructRecord::Object(StructKind::Opening)))
        );
        assert_eq!(commit.pieces.len(), 2);
        for (part, piece) in &commit.pieces {
            assert_eq!(*part, PieceKind::OpeningDiagonal);
            assert!(matches!(piece, EntityType::Line(_)));
        }
        let EntityType::Line(first) = &commit.pieces[0].1 else {
            panic!("a diagonal is a line");
        };
        assert_eq!(first.start, Vector3::new(0.0, 0.0, 0.0));
        assert_eq!(first.end, Vector3::new(2.0, 1.0, 0.0));
        let EntityType::Line(second) = &commit.pieces[1].1 else {
            panic!("a diagonal is a line");
        };
        assert_eq!(second.start, Vector3::new(2.0, 0.0, 0.0));
        assert_eq!(second.end, Vector3::new(0.0, 1.0, 0.0));
    }

    #[test]
    fn a_degenerate_opening_is_refused() {
        let plane = WorkingPlane::default();
        assert!(placed_opening(plane, DVec3::ZERO, DVec3::new(0.0, 5.0, 0.0)).is_err());
        assert!(placed_opening(plane, DVec3::ZERO, DVec3::new(5.0, 0.0, 0.0)).is_err());
    }

    #[test]
    fn a_rectangle_is_converted_only_when_it_is_one() {
        let square = a_rectangle(0.0, 0.0, 2.0, 1.0);
        let mut skewed = square.clone();
        skewed.vertices[2].location = Vector2::new(3.0, 1.0);
        let selection = vec![
            SelectionEntity {
                handle: Handle::new(10),
                entity: EntityType::LwPolyline(square),
                surface_area: None,
            },
            SelectionEntity {
                handle: Handle::new(11),
                entity: EntityType::LwPolyline(skewed),
                surface_area: None,
            },
        ];
        let conversion = convert_selection(
            &selection,
            &[Handle::new(10), Handle::new(11)],
            converted_opening,
        );
        assert_eq!(conversion.commits.len(), 1);
        assert_eq!(
            conversion.skipped_note().as_deref(),
            Some("Skipped 1 of the selected objects: 1 not a rectangle.")
        );
    }
}
