//! COMBINE footings (SD1 step 5a, the engineer 2026-11-17): two or more footings whose reinforced
//! (RC) outlines overlap become ONE combined footing carrying all their columns. The button is
//! "Combine Footings" (`STRFOOTCOMBINE`); it works on the selected footings, and asks for them
//! when none is selected.
//!
//! What ExtremeBIM does, and what this does the same way (paths relative to `L:\ExtremeBIM\src`):
//! - A footing is combined when it carries more than one column (`FootingState.cs:193`). The
//!   mark categories never mix: F isolated, CF combined, SF strip (`FootingTypes.cs:18-19`,
//!   `FootingMarks.cs:72-75`), so a combined footing is named `CF` and a number
//!   ([`super::footing::combined_name`]) apart from the isolated `F` series.
//! - Overlap is a penetration of more than 1 mm; footings that only touch do not overlap
//!   (`FootingModule.cs:29-31`, `FootingMerged.cs:347`, `PlanGeometry.cs:154-179`). So a selection
//!   whose RC outlines do not overlap each other is refused, and says which footing does not.
//! - Orientation (`FootingSizing.cs:390-418`): when the members' axes agree (their angles differ
//!   by multiples of 90 degrees within `SameAngleToleranceDeg`, line 374) the combined axis is the
//!   one along which the members' centres spread more, the first member's angle winning a tie;
//!   otherwise it is the line through the two members farthest apart.
//! - Shape and size (`FootingSizing.cs:136-148`): the smallest rectangle that holds every member's
//!   outline, L along the axis and B across it. This is the record's length and width, with B
//!   the edge the outline's first side runs along (the rest of this tool's convention).
//! - Depth: the envelope takes the largest (`FootingTypeAdapter.cs:13`, `:82`).
//! - Not reproduced: ExtremeBIM places the centre of a combined footing at the resultant of the
//!   column loads (`CombinedCentre`, `FootingSizing.cs`). This tool has no loads, so the centre is
//!   the centre of the enclosing rectangle (the engineer moves the footing afterwards if the
//!   resultant is elsewhere). ExtremeBIM refuses to merge strips of different depths or levels
//!   (`FootingMerged.cs:396-417`); the engineer's ruling for COMBINE overrides it: depth = the
//!   deepest, founding = the lowest top, and the command says so when members differed.
//!
//! The founding level is the TOP of the footing (T.O.F), so the combined footing stands at the
//! lowest top of its members and is as deep as the deepest, which keeps every member's underside
//! covered. The PC projection and PC thickness are the largest of the members' (an assumption the
//! engineer can change in the palette: neither ACI 318-25 nor ExtremeBIM states a rule).
//!
//! The lowest handle of the selection survives (it keeps its handle, so its columns and the
//! drawing's references stay), is resized, moved and renamed, and its pieces are regenerated; the
//! others are erased with their pieces. The merged PC outline then follows by the follow pass
//! ([`super::footing_pc`]). The whole change is one undo step (`App::apply_footing_combine`).
//! Drafting data: no clause of ACI 318-25 applies to the sizes and names here.

use codec::types::Handle;
use codec::EntityType;
use glam::DVec2;

use crate::command::{CadCommand, CmdResult};
use crate::modules::structure::column::{self, outline_about};
use crate::modules::structure::footing::{self, KnownFooting};
use crate::modules::structure::slab::{Units, TOLERANCE_CM};
use crate::structural::record::{checked_size, MEASURED_NOISE_CM};
use crate::structural::{model, PieceKind, RecordSource, StructKind, StructRecord};

inventory::submit!(crate::command::CommandRegistration {
    names: &["STRFOOTCOMBINE", "STRFOOTSTRIP"]
});

/// How far two footings must penetrate to overlap, in cm: 1 mm (`FootingModule.cs:29-31`).
pub(crate) const OVERLAP_CM: f64 = 0.1;

/// The angle within which two members' axes are the same, in degrees (`FootingSizing.cs:374`).
const SAME_ANGLE_TOLERANCE_DEG: f64 = 1.0e-6;

/// One footing of the selection.
struct Member {
    handle: Handle,
    kind: StructKind,
    /// The outline's corners: four for a rectangle, the polygon's for an L or any other outline.
    corners: Vec<DVec2>,
    frame: footing::Frame,
}

impl Member {
    fn label(&self) -> String {
        let StructKind::Footing { name, .. } = &self.kind else {
            return model::tag(self.handle);
        };
        format!("{name} ({})", model::tag(self.handle))
    }
}

/// The footing combined from the selection: what the surviving footing becomes.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Combined {
    /// The footing that stays (the lowest handle of the selection).
    pub(crate) survivor: Handle,
    /// The footings that are erased into it.
    pub(crate) erased: Vec<Handle>,
    /// The survivor's new record.
    pub(crate) kind: StructKind,
    /// The new outline: centre, and the direction of its B edge, with the plane of the members.
    pub(crate) frame: footing::Frame,
    /// What the engineer should know: the values taken where the members differed.
    pub(crate) notices: Vec<String>,
}

/// The footing `handle` stands for: the footing itself, or the footing a piece of it (its pick
/// area, its name, its level mark) belongs to. A merged PC outline is not a footing's (it belongs
/// to a group), a handle that is not in the drawing is nothing, and so is anything else.
pub(crate) fn footing_of(source: &impl RecordSource, handle: Handle) -> Option<Handle> {
    let doc = source.structural_document();
    let owner = match StructRecord::read(doc, handle) {
        Ok(Some(StructRecord::Piece { part, parent })) => {
            if part == PieceKind::FootingPc {
                return None;
            }
            parent
        }
        _ => handle,
    };
    matches!(
        StructRecord::read(doc, owner),
        Ok(Some(StructRecord::Object(StructKind::Footing { .. })))
    )
    .then_some(owner)
}

/// The footings among `handles`, in order of handle and each once (a footing and its pick area
/// selected together are one footing).
pub(crate) fn footings_of(source: &impl RecordSource, handles: &[Handle]) -> Vec<Handle> {
    let mut found: Vec<Handle> = Vec::new();
    for owner in handles.iter().filter_map(|&handle| footing_of(source, handle)) {
        if !found.contains(&owner) {
            found.push(owner);
        }
    }
    found.sort_by_key(|handle| handle.value());
    found
}

fn extent(rect: &[DVec2; 4], axis: DVec2) -> (f64, f64) {
    rect.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), corner| {
        let at = corner.dot(axis);
        (low.min(at), high.max(at))
    })
}

/// How deep two outlines penetrate each other: for rectangles the least overlap over the edge normals of both (the
/// separating axis test); for an outline that is a polygon, the deepest of its rectangles' against the other's. 0 or less
/// when they are apart or only touch.
fn penetration(a: &[DVec2], b: &[DVec2]) -> f64 {
    let pieces = |outline: &[DVec2]| -> Vec<[DVec2; 4]> {
        match <[DVec2; 4]>::try_from(outline) {
            Ok(rectangle) => vec![rectangle],
            Err(_) => crate::structural::footing_shape::world_rects(outline),
        }
    };
    let mut deepest = f64::NEG_INFINITY;
    for first in pieces(a) {
        for second in pieces(b) {
            deepest = deepest.max(rect_penetration(&first, &second));
        }
    }
    deepest
}

/// How deep two convex rectangles penetrate each other ([`penetration`]).
fn rect_penetration(a: &[DVec2; 4], b: &[DVec2; 4]) -> f64 {
    let mut least = f64::INFINITY;
    for rect in [a, b] {
        for side in 0..2 {
            let edge = rect[side + 1] - rect[side];
            let axis = DVec2::new(-edge.y, edge.x).normalize_or_zero();
            if axis == DVec2::ZERO {
                continue;
            }
            let ((a_low, a_high), (b_low, b_high)) = (extent(a, axis), extent(b, axis));
            least = least.min(a_high.min(b_high) - a_low.max(b_low));
        }
    }
    least
}

/// The combined axis of `members`: see the module notes (`FootingSizing.cs:390-418`).
fn combined_axis(members: &[Member], tolerance: f64) -> DVec2 {
    let first = members[0].frame.along;
    let same = members.iter().all(|member| {
        let along = member.frame.along;
        let angle = first.perp_dot(along).atan2(first.dot(along)).to_degrees().rem_euclid(90.0);
        angle <= SAME_ANGLE_TOLERANCE_DEG || 90.0 - angle <= SAME_ANGLE_TOLERANCE_DEG
    });
    if same {
        let across = DVec2::new(-first.y, first.x);
        let spread = |axis: DVec2| {
            let at: Vec<f64> = members.iter().map(|member| member.frame.centre.dot(axis)).collect();
            at.iter().cloned().fold(f64::NEG_INFINITY, f64::max)
                - at.iter().cloned().fold(f64::INFINITY, f64::min)
        };
        // The first member's angle wins a tie.
        return if spread(across) > spread(first) + tolerance { across } else { first };
    }
    let mut farthest = (0.0, first);
    for (i, a) in members.iter().enumerate() {
        for b in &members[i + 1..] {
            let apart = b.frame.centre - a.frame.centre;
            if apart.length() > farthest.0 {
                farthest = (apart.length(), apart.normalize());
            }
        }
    }
    farthest.1
}

/// `cm` as a size that is a whole step of the record, rounded UP so the combined outline always
/// holds every member (within the noise a measured length carries).
fn up_to_step(cm: f64) -> f64 {
    (((cm - MEASURED_NOISE_CM) * 10.0).ceil()) / 10.0
}

/// The footing the selection `selected` combines into, or the reason it cannot be: fewer than
/// two footings, footings in different planes, a footing that is not a rectangle, members whose
/// outlines do not all overlap in one piece, or levels that cannot be taken (a footing without a
/// founding level when the project has none and another footing has one).
pub(crate) fn plan(source: &impl RecordSource, selected: &[Handle]) -> Result<Combined, String> {
    let doc = source.structural_document();
    let handles = footings_of(source, selected);
    if handles.len() < 2 {
        return Err(if handles.is_empty() {
            "STRFOOTCOMBINE: no footing selected; select two or more footings.".to_owned()
        } else {
            "STRFOOTCOMBINE: one footing selected; select two or more footings.".to_owned()
        });
    }
    let units = Units::of(doc).map_err(|error| error.to_string())?;
    let tolerance = units.cm(TOLERANCE_CM).map_err(|error| error.to_string())?;
    let penetrates = units.cm(OVERLAP_CM).map_err(|error| error.to_string())?;

    let drawn = footing::footings(doc);
    let mut members: Vec<Member> = Vec::new();
    for &handle in &handles {
        let (Some((_, kind, corners)), Some(EntityType::LwPolyline(poly))) = (
            drawn.iter().find(|(known, _, _)| *known == handle),
            doc.get_entity(handle),
        ) else {
            return Err(format!(
                "STRFOOTCOMBINE: footing {} is not a closed rectangle; it cannot be combined.",
                model::tag(handle)
            ));
        };
        let frame = footing::frame_of(poly).ok_or_else(|| {
            format!("STRFOOTCOMBINE: footing {} is not a closed rectangle.", model::tag(handle))
        })?;
        members.push(Member {
            handle,
            kind: kind.clone(),
            corners: corners.clone(),
            frame,
        });
    }

    let first = &members[0];
    if let Some(other) = members.iter().find(|member| {
        member.frame.normal != first.frame.normal
            || (member.frame.elevation - first.frame.elevation).abs() > tolerance
    }) {
        return Err(format!(
            "STRFOOTCOMBINE: footings {} and {} are not in the same plane; nothing was combined.",
            first.label(),
            other.label()
        ));
    }

    // The members must overlap in one piece: every member reached from the first through overlaps.
    let mut reached = vec![false; members.len()];
    reached[0] = true;
    let mut grew = true;
    while grew {
        grew = false;
        for i in 0..members.len() {
            for j in 0..members.len() {
                if reached[i]
                    && !reached[j]
                    && penetration(&members[i].corners, &members[j].corners) > penetrates
                {
                    reached[j] = true;
                    grew = true;
                }
            }
        }
    }
    let apart: Vec<String> = members
        .iter()
        .zip(&reached)
        .filter(|(_, reached)| !**reached)
        .map(|(member, _)| member.label())
        .collect();
    if !apart.is_empty() {
        return Err(format!(
            "STRFOOTCOMBINE: {} {} not overlap the other footings (the reinforced outlines must overlap by more than 1 mm; footings that only touch do not); nothing was combined.",
            apart.join(", "),
            if apart.len() == 1 { "does" } else { "do" }
        ));
    }

    // Orientation and the enclosing rectangle: L along the axis, B across it.
    let axis = combined_axis(&members, tolerance);
    let across = DVec2::new(-axis.y, axis.x);
    // The turn of B is the survivor's own, not its opposite: the pieces (name, depth circle,
    // T.O.F text) are regenerated about this direction, and the opposite one stood them on their
    // heads (the rectangle is the same either way).
    let across = if across.dot(members[0].frame.along) < -1.0e-9 { -across } else { across };
    let (mut along_low, mut along_high) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut across_low, mut across_high) = (f64::INFINITY, f64::NEG_INFINITY);
    for corner in members.iter().flat_map(|member| member.corners.iter()) {
        let (u, v) = (corner.dot(axis), corner.dot(across));
        along_low = along_low.min(u);
        along_high = along_high.max(u);
        across_low = across_low.min(v);
        across_high = across_high.max(v);
    }
    let centre = axis * ((along_low + along_high) / 2.0) + across * ((across_low + across_high) / 2.0);
    let length_cm = checked_size(
        "Footing L",
        up_to_step(units.to_cm(along_high - along_low).map_err(|error| error.to_string())?),
    )
    .map_err(|error| error.to_string())?;
    let width_cm = checked_size(
        "Footing B",
        up_to_step(units.to_cm(across_high - across_low).map_err(|error| error.to_string())?),
    )
    .map_err(|error| error.to_string())?;

    // Depth, the PC and the founding level, by the engineer's ruling.
    let field = |pick: fn(&StructKind) -> f64| -> (f64, bool) {
        let values: Vec<f64> = members.iter().map(|member| pick(&member.kind)).collect();
        let most = values.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
        (most, values.iter().any(|value| *value != most))
    };
    let (depth_cm, depths_differ) = field(|kind| match kind {
        StructKind::Footing { depth_cm, .. } => *depth_cm,
        _ => 0.0,
    });
    let (pc_projection_cm, projections_differ) = field(|kind| match kind {
        StructKind::Footing { pc_projection_cm, .. } => *pc_projection_cm,
        _ => 0.0,
    });
    let (pc_thickness_cm, thicknesses_differ) = field(|kind| match kind {
        StructKind::Footing { pc_thickness_cm, .. } => *pc_thickness_cm,
        _ => 0.0,
    });

    let project = footing::project_founding(doc);
    let tops: Vec<Option<f64>> = members
        .iter()
        .map(|member| match &member.kind {
            StructKind::Footing { founding_m, .. } => (*founding_m).or(project),
            _ => None,
        })
        .collect();
    let any_own = members
        .iter()
        .any(|member| matches!(&member.kind, StructKind::Footing { founding_m: Some(_), .. }));
    let founding_m = if tops.iter().all(Option::is_none) {
        None
    } else if let Some(unknown) = tops.iter().position(Option::is_none) {
        return Err(format!(
            "STRFOOTCOMBINE: footing {} has no founding level, and the project has none; set the founding level before combining footings that have one.",
            members[unknown].label()
        ));
    } else {
        let lowest = tops.iter().flatten().cloned().fold(f64::INFINITY, f64::min);
        // Footings that all follow the project's level keep following it.
        any_own.then_some(lowest)
    };
    let lowest_top = tops.iter().flatten().cloned().reduce(f64::min);
    let tops_differ = tops.iter().flatten().any(|top| Some(*top) != lowest_top);

    let survivor = members[0].handle;
    let erased: Vec<Handle> = members[1..].iter().map(|member| member.handle).collect();
    let known: Vec<KnownFooting> = drawn
        .iter()
        .filter(|(handle, _, _)| !handles.contains(handle))
        .filter_map(|(_, kind, _)| KnownFooting::of(kind))
        .collect();
    let kind = StructKind::Footing {
        width_cm,
        length_cm,
        depth_cm,
        pc_projection_cm,
        pc_thickness_cm,
        name: footing::combined_name(&known),
        founding_m,
        bars: None,
        polygon: None,
    }
    .normalized()
    .map_err(|error| error.to_string())?;
    let frame = footing::Frame {
        centre,
        along: across,
        normal: members[0].frame.normal,
        elevation: members[0].frame.elevation,
    };

    let mut notices = Vec::new();
    let names = members.iter().map(Member::label).collect::<Vec<_>>().join(", ");
    if depths_differ {
        notices.push(format!(
            "Combined footing takes the deepest depth, {} cm, of {names}.",
            crate::structural::size_text(depth_cm)
        ));
    }
    if tops_differ {
        if let Some(lowest) = lowest_top {
            notices.push(format!(
                "Combined footing takes the lowest top (founding level), {} m, of {names}.",
                crate::structural::level_text(lowest * 100.0)
            ));
        }
    }
    if projections_differ || thicknesses_differ {
        notices.push(format!(
            "Combined footing takes the largest PC projection ({} cm) and PC thickness ({} cm) of {names}.",
            crate::structural::size_text(pc_projection_cm),
            crate::structural::size_text(pc_thickness_cm)
        ));
    }
    // A footing that was not selected but the combined outline now overlaps.
    let new_corners = outline_about(
        centre,
        across,
        units.cm(width_cm).map_err(|error| error.to_string())?,
        units.cm(length_cm).map_err(|error| error.to_string())?,
    );
    for (handle, kind, corners) in &drawn {
        if handles.contains(handle) {
            continue;
        }
        if penetration(&new_corners, corners) > penetrates {
            if let Some(known) = KnownFooting::of(kind) {
                notices.push(format!(
                    "The combined footing overlaps footing {} ({}), which was not selected.",
                    known.name,
                    model::tag(*handle)
                ));
            }
        }
    }

    Ok(Combined {
        survivor,
        erased,
        kind,
        frame,
        notices,
    })
}

/// The strip footing a row of columns stands on (STRFOOTSTRIP, the engineer 2026-11-17: a button
/// that picks a row of columns and gives one strip footing): ONE footing named `SF` and a number
/// under every selected column. Its axis is the line through the two column centres farthest
/// apart; B (the palette's footing B) runs across that line and L along it. B is centred on the
/// columns' extent across the axis, and L reaches past the end columns by the same projection the
/// sides have, so every outer column face is `(B - row width) / 2` from the edge. A strip may be a
/// neighbour footing like any other (the engineer: the strip itself may also be a neighbour): a
/// side is taken to 0 in the palette's footing picture. Depth, PC and founding level are the
/// Footing tool's. The footings under any of the columns are replaced by the strip (the lowest
/// handle keeps its handle). Drafting sizes: no clause of ACI 318-25 or ECP 203-2025 applies.
pub(crate) fn strip_plan(
    source: &impl RecordSource,
    selected: &[Handle],
    settings: &footing::FootingSettings,
) -> Result<Strip, String> {
    let doc = source.structural_document();
    let units = Units::of(doc).map_err(|error| error.to_string())?;
    let tolerance = units.cm(TOLERANCE_CM).map_err(|error| error.to_string())?;
    let penetrates = units.cm(OVERLAP_CM).map_err(|error| error.to_string())?;
    let columns: Vec<[DVec2; 4]> = column::column_instances(doc)
        .map_err(|error| error.to_string())?
        .into_iter()
        .filter(|column| selected.contains(&column.entity))
        .map(|column| column.corners)
        .collect();
    if columns.len() < 2 {
        return Err("STRFOOTSTRIP: select two or more columns in a row.".to_owned());
    }
    let centres: Vec<DVec2> = columns.iter().map(|c| (c[0] + c[1] + c[2] + c[3]) / 4.0).collect();
    let (mut first, mut last, mut far) = (0, 1, -1.0);
    for i in 0..centres.len() {
        for j in i + 1..centres.len() {
            let apart = centres[i].distance(centres[j]);
            if apart > far {
                (first, last, far) = (i, j, apart);
            }
        }
    }
    if far <= tolerance {
        return Err("STRFOOTSTRIP: the columns stand on one spot; select a row of columns.".to_owned());
    }
    let axis = (centres[last] - centres[first]).normalize();
    // B runs across the row; of its two directions the one whose text reads upright.
    let across = DVec2::new(-axis.y, axis.x);
    let across = if across.x < -1.0e-9 || (across.x.abs() <= 1.0e-9 && across.y < 0.0) { -across } else { across };
    let (mut u_low, mut u_high, mut v_low, mut v_high) =
        (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
    for corner in columns.iter().flatten() {
        let (u, v) = (corner.dot(axis), corner.dot(across));
        (u_low, u_high, v_low, v_high) = (u_low.min(u), u_high.max(u), v_low.min(v), v_high.max(v));
    }
    let width = units.cm(settings.width_cm).map_err(|error| error.to_string())?;
    let row = v_high - v_low;
    if row > width + tolerance {
        return Err(format!(
            "STRFOOTSTRIP: the columns are {} cm wide across their row, more than the footing B of {} cm; set a wider B or select columns in one row.",
            crate::structural::size_text(units.to_cm(row).map_err(|error| error.to_string())?),
            crate::structural::size_text(settings.width_cm)
        ));
    }
    let projection = ((width - row) / 2.0).max(0.0);
    let length_cm = checked_size(
        "Footing L",
        up_to_step(units.to_cm(u_high - u_low + 2.0 * projection).map_err(|error| error.to_string())?),
    )
    .map_err(|error| error.to_string())?;
    let centre = axis * ((u_low + u_high) / 2.0) + across * ((v_low + v_high) / 2.0);

    // The footings under the columns are replaced; one the strip only overlaps is named.
    let drawn = footing::footings(doc);
    let replaced: Vec<Handle> = drawn
        .iter()
        .filter(|(_, _, corners)| {
            centres.iter().any(|centre| footing::outline_contains(corners, *centre, tolerance))
        })
        .map(|(handle, _, _)| *handle)
        .collect();
    let known: Vec<KnownFooting> = drawn
        .iter()
        .filter(|(handle, _, _)| !replaced.contains(handle))
        .filter_map(|(_, kind, _)| KnownFooting::of(kind))
        .collect();
    let name = settings.name.clone().unwrap_or_else(|| footing::strip_name(&known));
    let kind = match settings.kind(name) {
        StructKind::Footing { width_cm, depth_cm, pc_projection_cm, pc_thickness_cm, name, founding_m, .. } => {
            StructKind::Footing { width_cm, length_cm, depth_cm, pc_projection_cm, pc_thickness_cm, name, founding_m, bars: None, polygon: None }
        }
        other => other,
    }
    .normalized()
    .map_err(|error| error.to_string())?;
    let mut notices = Vec::new();
    let names: Vec<String> = drawn
        .iter()
        .filter(|(handle, _, _)| replaced.contains(handle))
        .filter_map(|(handle, kind, _)| match kind {
            StructKind::Footing { name, .. } => Some(format!("{name} ({})", model::tag(*handle))),
            _ => None,
        })
        .collect();
    if !names.is_empty() {
        notices.push(format!("The strip footing replaces footing {}.", names.join(", ")));
    }
    let corners = outline_about(centre, across, width, units.cm(length_cm).map_err(|error| error.to_string())?);
    for (handle, kind, other) in &drawn {
        if !replaced.contains(handle) && penetration(&corners, other) > penetrates {
            if let StructKind::Footing { name, .. } = kind {
                notices.push(format!(
                    "The strip footing overlaps footing {name} ({}), which carries none of the selected columns.",
                    model::tag(*handle)
                ));
            }
        }
    }
    let (normal, elevation) = match replaced.first().and_then(|handle| doc.get_entity(*handle)) {
        Some(EntityType::LwPolyline(poly)) => (poly.normal, poly.elevation),
        _ => (codec::types::Vector3::new(0.0, 0.0, 1.0), 0.0),
    };
    Ok(Strip {
        replaced,
        columns: columns.len(),
        kind,
        frame: footing::Frame { centre, along: across, normal, elevation },
        notices,
    })
}

/// The strip footing of a row of columns ([`strip_plan`]).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Strip {
    /// The footings under the columns, in order of handle: the first is resized into the strip,
    /// the others erased. None: the strip is a new footing.
    pub(crate) replaced: Vec<Handle>,
    /// How many columns it carries.
    pub(crate) columns: usize,
    pub(crate) kind: StructKind,
    pub(crate) frame: footing::Frame,
    pub(crate) notices: Vec<String>,
}

/// STRFOOTCOMBINE or STRFOOTSTRIP with too little selected: asks for the footings (or the
/// columns), then hands them to `<verb>_PICKED` at Enter.
pub(crate) struct FootCombineCommand {
    verb: &'static str,
    selected: Vec<Handle>,
}

impl FootCombineCommand {
    /// The question of STRFOOTCOMBINE: the footings to combine.
    pub(crate) fn combine() -> Self {
        Self { verb: "STRFOOTCOMBINE", selected: Vec::new() }
    }

    /// The question of STRFOOTSTRIP: the row of columns.
    pub(crate) fn strip() -> Self {
        Self { verb: "STRFOOTSTRIP", selected: Vec::new() }
    }

    fn strip_asked(&self) -> bool {
        self.verb == "STRFOOTSTRIP"
    }
}

impl CadCommand for FootCombineCommand {
    fn name(&self) -> &'static str {
        self.verb
    }

    fn prompt(&self) -> String {
        if self.strip_asked() {
            "Select the row of columns for the strip footing, then Enter:".to_owned()
        } else {
            "Select the footings to combine, then Enter:".to_owned()
        }
    }

    fn is_selection_gathering(&self) -> bool {
        true
    }

    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CmdResult {
        self.selected = handles;
        CmdResult::NeedPoint
    }

    fn on_point(&mut self, _point: glam::DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_enter(&mut self) -> CmdResult {
        if self.selected.is_empty() {
            return CmdResult::CancelWithMessage(if self.strip_asked() {
                "STRFOOTSTRIP: no column selected; select two or more columns in a row.".to_owned()
            } else {
                "STRFOOTCOMBINE: no footing selected; select two or more footings.".to_owned()
            });
        }
        CmdResult::Relaunch(format!("{}_PICKED", self.verb), self.selected.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::structural::model::test_support;
    use codec::CadDocument;

    /// A footing record of `depth_cm` and `founding_m`, as a closed 2 m by 2 m rectangle about
    /// `centre`, turned by `degrees` (the test drawing is in metres).
    fn footing_at(
        doc: &mut CadDocument,
        name: &str,
        centre: [f64; 2],
        degrees: f64,
        depth_cm: f64,
        founding_m: Option<f64>,
    ) -> Handle {
        let (sin, cos) = degrees.to_radians().sin_cos();
        let corner = |x: f64, y: f64| [centre[0] + x * cos - y * sin, centre[1] + x * sin + y * cos];
        let handle = test_support::polyline(
            doc,
            &[corner(-1.0, -1.0), corner(1.0, -1.0), corner(1.0, 1.0), corner(-1.0, 1.0)],
            true,
        );
        test_support::place(
            doc,
            handle,
            &StructRecord::Object(StructKind::Footing {
                width_cm: 200.0,
                length_cm: 200.0,
                depth_cm,
                pc_projection_cm: 10.0,
                pc_thickness_cm: 10.0,
                name: name.to_owned(),
                founding_m,
                bars: None,
                polygon: None,
            }),
        );
        handle
    }

    fn record(combined: &Combined) -> (f64, f64, f64, Option<f64>, String) {
        let StructKind::Footing { width_cm, length_cm, depth_cm, founding_m, name, .. } = &combined.kind else {
            panic!("a footing");
        };
        (*width_cm, *length_cm, *depth_cm, *founding_m, name.clone())
    }

    /// An L footing about `centre` (metres): a 3.0 x 2.0 m box, a 1.5 x 1.0 m notch at its upper right.
    fn l_at(doc: &mut CadDocument, name: &str, centre: [f64; 2], depth_cm: f64) -> Handle {
        let at = |x: f64, y: f64| [centre[0] + x, centre[1] + y];
        let handle = test_support::polyline(
            doc,
            &[at(-1.5, -1.0), at(1.5, -1.0), at(1.5, 0.0), at(0.0, 0.0), at(0.0, 1.0), at(-1.5, 1.0)],
            true,
        );
        test_support::place(
            doc,
            handle,
            &StructRecord::Object(StructKind::Footing {
                width_cm: 300.0,
                length_cm: 200.0,
                depth_cm,
                pc_projection_cm: 10.0,
                pc_thickness_cm: 10.0,
                name: name.to_owned(),
                founding_m: Some(-1.5),
                bars: None,
                polygon: Some(vec![[0.0, 0.0], [300.0, 0.0], [300.0, 100.0], [150.0, 100.0], [150.0, 200.0], [0.0, 200.0]]),
            }),
        );
        handle
    }

    /// COMBINE of an L footing with a rectangular one keeps the enclosing rectangle, as ExtremeBIM does (the engineer
    /// 2026-11-22): the L (x -1.5 to 1.5, y -1 to 1) and a 2 m square about (2, -0.5) (x 1 to 3, y -1.5 to 0.5) overlap in
    /// the L's lower arm; the combined footing is the rectangle x -1.5 to 3, y -1.5 to 1, 4.5 m along x by 2.5 m across, with
    /// no outline polygon. A footing only in the notch of the L does not overlap it and is refused.
    #[test]
    fn an_l_footing_combines_into_its_enclosing_rectangle() {
        let mut doc = test_support::metre_doc();
        let l = l_at(&mut doc, "F1", [0.0, 0.0], 50.0);
        let beside = footing_at(&mut doc, "F2", [2.0, -0.5], 0.0, 60.0, Some(-1.5));
        let combined = plan(&doc, &[beside, l]).unwrap();
        assert_eq!(combined.survivor, l, "the lowest handle stays");
        let (width, length, depth, _, name) = record(&combined);
        assert_eq!((width, length, depth), (250.0, 450.0, 60.0));
        assert_eq!(name, "CF1");
        let StructKind::Footing { polygon, .. } = &combined.kind else { panic!("a footing") };
        assert!(polygon.is_none(), "the combined footing is the enclosing rectangle");
        assert!((combined.frame.centre - DVec2::new(0.75, -0.25)).length() < 1.0e-9, "{:?}", combined.frame.centre);
        // A square footing sitting in the notch (x 1.5 to 3.5, y 0.5 to 2.5 is clear of the L) does not overlap it.
        let mut apart = test_support::metre_doc();
        let first = l_at(&mut apart, "F1", [0.0, 0.0], 50.0);
        let notch = footing_at(&mut apart, "F2", [2.5, 1.5], 0.0, 50.0, Some(-1.5));
        let message = plan(&apart, &[first, notch]).unwrap_err();
        assert!(message.contains("does not overlap"), "{message}");
    }

    #[test]
    fn two_overlapping_footings_become_one_with_the_deepest_depth_and_the_lowest_top() {
        let mut doc = test_support::metre_doc();
        let a = footing_at(&mut doc, "F1", [0.0, 0.0], 0.0, 50.0, Some(-1.5));
        let b = footing_at(&mut doc, "F2", [1.5, 0.0], 0.0, 60.0, Some(-2.0));
        let combined = plan(&doc, &[b, a]).unwrap();
        assert_eq!(combined.survivor, a, "the lowest handle stays");
        assert_eq!(combined.erased, vec![b]);
        // The centres spread along x (1.5 m against 0 m): L = 3.5 m along x, B = 2 m across.
        let (width, length, depth, founding, name) = record(&combined);
        assert_eq!((width, length, depth), (200.0, 350.0, 60.0));
        assert_eq!(founding, Some(-2.0), "the lowest top");
        assert_eq!(name, "CF1");
        assert!((combined.frame.centre - DVec2::new(0.75, 0.0)).length() < 1.0e-9);
        assert!((combined.frame.along - DVec2::new(0.0, 1.0)).length() < 1.0e-9, "B runs across the axis");
        assert_eq!(combined.notices.len(), 2, "the depth and the top differed: {:?}", combined.notices);
        // The hand check of the levels: T.O.F -2.00, B.O.F -2.60 for the 60 cm.
        let levels = footing::levels(&combined.kind, None).unwrap();
        assert_eq!((levels.top, levels.bottom), (-2.0, -2.6));
    }

    #[test]
    fn the_combined_footing_keeps_the_turn_of_the_survivor_so_its_marks_are_not_upside_down() {
        let mut doc = test_support::metre_doc();
        let a = footing_at(&mut doc, "F1", [0.0, 0.0], 0.0, 50.0, Some(-1.5));
        let b = footing_at(&mut doc, "F2", [0.0, 1.5], 0.0, 50.0, Some(-1.5));
        // The centres spread along y: the axis is y and B runs along +x like the survivor's.
        let combined = plan(&doc, &[a, b]).unwrap();
        assert!((combined.frame.along - DVec2::new(1.0, 0.0)).length() < 1.0e-9, "{:?}", combined.frame.along);
    }

    #[test]
    fn footings_that_only_touch_or_stand_apart_are_refused_and_the_one_apart_is_named() {
        let mut doc = test_support::metre_doc();
        let a = footing_at(&mut doc, "F1", [0.0, 0.0], 0.0, 50.0, Some(-1.5));
        let b = footing_at(&mut doc, "F2", [2.0, 0.0], 0.0, 50.0, Some(-1.5));
        let message = plan(&doc, &[a, b]).unwrap_err();
        assert!(message.contains("does not overlap") && message.contains("F2"), "{message}");
        let c = footing_at(&mut doc, "F3", [1.5, 0.0], 0.0, 50.0, Some(-1.5));
        assert!(plan(&doc, &[a, c]).is_ok(), "F3 overlaps F1");
        // F2 overlaps F3, so the three are one piece through F3.
        assert!(plan(&doc, &[a, b, c]).is_ok());
        assert!(plan(&doc, &[a]).is_err(), "one footing is nothing to combine");
    }

    #[test]
    fn members_whose_axes_differ_are_enclosed_along_the_line_through_the_two_farthest() {
        let mut doc = test_support::metre_doc();
        let a = footing_at(&mut doc, "F1", [0.0, 0.0], 0.0, 50.0, Some(-1.5));
        let b = footing_at(&mut doc, "F2", [1.5, 1.5], 45.0, 50.0, Some(-1.5));
        let combined = plan(&doc, &[a, b]).unwrap();
        let axis = DVec2::new(1.0, 1.0).normalize();
        assert!((combined.frame.along.dot(axis)).abs() < 1.0e-9, "B is across the line of the centres");
        let units = Units::of(&doc).unwrap();
        let (width, length) = match &combined.kind {
            StructKind::Footing { width_cm, length_cm, .. } => (*width_cm, *length_cm),
            _ => unreachable!(),
        };
        let corners = outline_about(
            combined.frame.centre,
            combined.frame.along,
            units.cm(width).unwrap(),
            units.cm(length).unwrap(),
        );
        for member in footing::footings(&doc) {
            for corner in member.2 {
                assert!(footing::rectangle_contains(&corners, corner, 1.0e-9), "{corner:?} is inside");
            }
        }
    }

    #[test]
    fn a_footing_without_a_founding_level_cannot_join_one_that_has_one_unless_the_project_has_it() {
        let mut doc = test_support::metre_doc();
        let a = footing_at(&mut doc, "F1", [0.0, 0.0], 0.0, 50.0, Some(-1.5));
        let b = footing_at(&mut doc, "F2", [1.5, 0.0], 0.0, 50.0, None);
        let message = plan(&doc, &[a, b]).unwrap_err();
        assert!(message.contains("no founding level"), "{message}");
        // Both without: they keep following the project's level.
        let mut doc = test_support::metre_doc();
        let a = footing_at(&mut doc, "F1", [0.0, 0.0], 0.0, 50.0, None);
        let b = footing_at(&mut doc, "F2", [1.5, 0.0], 0.0, 50.0, None);
        assert_eq!(record(&plan(&doc, &[a, b]).unwrap()).3, None);
    }

    #[test]
    fn the_combined_name_skips_the_numbers_the_drawing_uses_and_keeps_apart_from_isolated_names() {
        let mut doc = test_support::metre_doc();
        let a = footing_at(&mut doc, "F1", [0.0, 0.0], 0.0, 50.0, None);
        let b = footing_at(&mut doc, "F2", [1.5, 0.0], 0.0, 50.0, None);
        footing_at(&mut doc, "CF1", [10.0, 0.0], 0.0, 50.0, None);
        assert_eq!(record(&plan(&doc, &[a, b]).unwrap()).4, "CF2");
    }

    #[test]
    fn a_piece_of_a_footing_stands_for_the_footing_and_a_merged_pc_outline_for_none() {
        let mut doc = test_support::metre_doc();
        let a = footing_at(&mut doc, "F1", [0.0, 0.0], 0.0, 50.0, None);
        let area = test_support::line(&mut doc, [0.0, 0.0], [1.0, 0.0]);
        test_support::place(&mut doc, area, &StructRecord::Piece { part: PieceKind::FootingArea, parent: a });
        let pc = test_support::line(&mut doc, [0.0, 0.0], [1.0, 0.0]);
        test_support::place(&mut doc, pc, &StructRecord::Piece { part: PieceKind::FootingPc, parent: a });
        assert_eq!(footing_of(&doc, a), Some(a));
        assert_eq!(footing_of(&doc, area), Some(a));
        assert_eq!(footing_of(&doc, pc), None);
        assert_eq!(footings_of(&doc, &[area, a, pc]), vec![a], "a footing and its piece are one footing");
    }
}
