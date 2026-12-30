//! The read-only view of the connections the analysis model is built from (`etabs_model`).
//!
//! The nodes of [`Connections`] are private; this child module reads them and gives the analysis model what it needs in ONE
//! frame, the building's: every point is the drawing's point less the base point of its floor (the same point of the axes
//! in every floor, `floors.rs`), metres. A column's and a footing's centre were already made so ([`ColumnFacts`]); the
//! beams, walls, slabs and openings, which stay in the drawing's axes in the connections, are moved here. Nothing is
//! judged and nothing is computed beyond that move: drafting data, no ACI 318-25 or ECP 203-2025 clause applies.

use super::{
    centroid, short_side_deg, BeamKind, Connections, SlabType,
};
use crate::structural::model::tag;

/// One floor: name, level of its top (m) and height (m).
#[derive(Debug, Clone)]
pub(crate) struct ViewFloor {
    pub(crate) name: String,
    pub(crate) level: Option<f64>,
    pub(crate) height: Option<f64>,
    /// The floor's base point in the drawing, metres: what the building's frame is measured from.
    pub(crate) base: [f64; 2],
}

/// One column. `centre` is in the building's frame.
#[derive(Debug, Clone)]
pub(crate) struct ViewColumn {
    pub(crate) handle: String,
    pub(crate) label: String,
    pub(crate) floor: Option<usize>,
    pub(crate) centre: [f64; 2],
    pub(crate) width_cm: f64,
    pub(crate) depth_cm: f64,
    /// The direction of the section's smaller side in plan, degrees.
    pub(crate) axis_deg: Option<f64>,
    /// The level of the column's foot (the footing's top for the lowest column of a stack on a footing), metres.
    pub(crate) bottom_m: Option<f64>,
    pub(crate) on_footing: bool,
    /// The column of the floor below / above that this one stands on / carries.
    pub(crate) below: Option<usize>,
}

/// One beam. `path` is its axis in the building's frame.
#[derive(Debug, Clone)]
pub(crate) struct ViewBeam {
    pub(crate) handle: String,
    pub(crate) label: String,
    pub(crate) floor: Option<usize>,
    pub(crate) kind: BeamKind,
    pub(crate) width_cm: f64,
    pub(crate) depth_cm: f64,
    pub(crate) upper_cm: f64,
    pub(crate) path: Vec<[f64; 2]>,
    pub(crate) closed: bool,
    /// A tie beam of the foundations plan.
    pub(crate) foundation: bool,
    /// Whether a slab is found beside it, on its left and on its right.
    pub(crate) slab_sides: [bool; 2],
}

/// One slab. `ring` is in the building's frame.
#[derive(Debug, Clone)]
pub(crate) struct ViewSlab {
    pub(crate) handle: String,
    pub(crate) floor: Option<usize>,
    pub(crate) ring: Vec<[f64; 2]>,
    pub(crate) thickness_cm: f64,
    pub(crate) slab_type: SlabType,
    /// The slab's top against the floor's top, centimetres (negative when sunk).
    pub(crate) level_cm: f64,
    pub(crate) topping_cm: f64,
    pub(crate) rib_width_cm: f64,
}

/// One wall (shear wall or core). `path` is its centre line in the building's frame.
#[derive(Debug, Clone)]
pub(crate) struct ViewWall {
    pub(crate) handle: String,
    pub(crate) floor: Option<usize>,
    pub(crate) path: Vec<[f64; 2]>,
    pub(crate) closed: bool,
    pub(crate) thickness_m: f64,
}

/// One slab opening. `ring` is in the building's frame.
#[derive(Debug, Clone)]
pub(crate) struct ViewOpening {
    pub(crate) floor: Option<usize>,
    pub(crate) ring: Vec<[f64; 2]>,
}

/// What the analysis model is built from.
#[derive(Debug, Clone)]
pub(crate) struct View {
    pub(crate) floors: Vec<ViewFloor>,
    /// Whether the drawing has a floors table (else its one floor has no level).
    pub(crate) defined: bool,
    pub(crate) columns: Vec<ViewColumn>,
    pub(crate) beams: Vec<ViewBeam>,
    pub(crate) slabs: Vec<ViewSlab>,
    pub(crate) walls: Vec<ViewWall>,
    pub(crate) openings: Vec<ViewOpening>,
    /// What the connections could not read (their notes) and the elements outside every floor.
    pub(crate) notes: Vec<String>,
}

impl Connections {
    /// The view of the connections for the analysis model ([`View`]).
    pub(crate) fn view(&self) -> View {
        let moved = |floor: Option<usize>, point: [f64; 2]| -> [f64; 2] {
            let base = floor.map_or([0.0, 0.0], |floor| self.floors[floor].base);
            // a nanometre grid: the drawing's centimetre arithmetic leaves 1e-13 noise that would split equal joints
            let clean = |value: f64| (value * 1e9).round() / 1e9;
            [clean(point[0] - base[0]), clean(point[1] - base[1])]
        };
        let ring_of = |floor: Option<usize>, points: &[[f64; 2]]| -> Vec<[f64; 2]> {
            points.iter().map(|&point| moved(floor, point)).collect()
        };
        let columns = self
            .columns
            .iter()
            .enumerate()
            .map(|(index, column)| ViewColumn {
                handle: tag(column.handle),
                label: column.label.clone(),
                floor: column.floor,
                centre: moved(column.floor, column.centre),
                width_cm: column.width_cm,
                depth_cm: column.depth_cm,
                axis_deg: short_side_deg(&column.ring, column.width_cm.min(column.depth_cm) / 100.0),
                bottom_m: self.column_bottom(index),
                on_footing: self.starts_on_footing(index) && column.below.is_none(),
                below: column.below,
            })
            .collect();
        let beams = self
            .beams
            .iter()
            .map(|beam| {
                ViewBeam {
                    handle: tag(beam.handle),
                    label: beam.label.clone(),
                    floor: beam.floor,
                    kind: beam.kind,
                    width_cm: beam.width_cm,
                    depth_cm: beam.depth_cm,
                    upper_cm: beam.upper_cm,
                    path: ring_of(beam.floor, &beam.path),
                    closed: beam.closed,
                    foundation: beam.foundation,
                    slab_sides: [!beam.left.is_empty(), !beam.right.is_empty()],
                }
            })
            .collect();
        let slabs = self
            .slabs
            .iter()
            .map(|slab| ViewSlab {
                handle: tag(slab.handle),
                floor: slab.floor,
                ring: ring_of(slab.floor, &slab.ring.points),
                thickness_cm: slab.thickness_cm,
                slab_type: slab.slab_type,
                level_cm: slab.level_cm,
                topping_cm: slab.topping_cm,
                rib_width_cm: slab.rib_width_cm,
            })
            .collect();
        let walls = self
            .walls
            .iter()
            .map(|wall| ViewWall {
                handle: tag(wall.handle),
                floor: wall.floor,
                path: ring_of(wall.floor, &wall.path),
                closed: wall.closed,
                thickness_m: 2.0 * wall.half_width,
            })
            .collect();
        let openings = self
            .openings
            .iter()
            .map(|opening| {
                let centre = centroid(&opening.points);
                let floor = if self.defined {
                    self.floors.iter().position(|floor| {
                        floor
                            .bounds
                            .is_some_and(|(low, high)| (0..2).all(|axis| centre[axis] >= low[axis] && centre[axis] <= high[axis]))
                    })
                } else {
                    Some(0)
                };
                ViewOpening { floor, ring: ring_of(floor, &opening.points) }
            })
            .collect();
        let mut notes = self.notes.clone();
        for (kind, handle) in self.outside() {
            notes.push(format!("{kind} {handle} is outside every floor boundary and is not in the model."));
        }
        View {
            floors: self
                .floors
                .iter()
                .map(|floor| ViewFloor { name: floor.name.clone(), level: floor.level, height: floor.height, base: floor.base })
                .collect(),
            defined: self.defined,
            columns,
            beams,
            slabs,
            walls,
            openings,
            notes,
        }
    }
}
