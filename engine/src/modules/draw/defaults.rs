// Last-used command values for this session. FILLET and CHAMFER sizes are drawing
// variables (FILLETRAD, CHAMFERA to CHAMFERD) and are not kept here.

use std::cell::Cell;

thread_local! {
    static CIRCLE_RADIUS:   Cell<f64> = Cell::new(1.0);
    static ROTATE_ANGLE:    Cell<f64> = Cell::new(0.0);   // degrees
    static SCALE_FACTOR:    Cell<f64> = Cell::new(1.0);
    static OFFSET_DIST:     Cell<f64> = Cell::new(1.0);
    static DISTANCE:        Cell<f64> = Cell::new(0.0);
    static AREA:            Cell<f64> = Cell::new(0.0);
    static PERIMETER:       Cell<f64> = Cell::new(0.0);
    static ARRAY_ROWS:      Cell<f64> = Cell::new(4.0);   // AutoCAD starts the array counts at 4
    static ARRAY_COLS:      Cell<f64> = Cell::new(4.0);
    static ARRAY_ROW_SP:    Cell<f64> = Cell::new(100.0);
    static ARRAY_COL_SP:    Cell<f64> = Cell::new(100.0);
    static ARRAY_P_COUNT:   Cell<f64> = Cell::new(4.0);
    static ARRAY_P_ANGLE:   Cell<f64> = Cell::new(360.0); // degrees
    static ARRAY_PATH_COUNT: Cell<f64> = Cell::new(6.0);
    static POLYGON_SIDES:   Cell<f64> = Cell::new(6.0);
    static RECT_ELEVATION:  Cell<f64> = Cell::new(0.0);
    static RECT_THICKNESS:  Cell<f64> = Cell::new(0.0);
    static RECT_WIDTH:      Cell<f64> = Cell::new(0.0);
    static PLINE_WIDTH:     Cell<f64> = Cell::new(0.0);   // PLINEWID
    static TRACE_WIDTH:     Cell<f64> = Cell::new(0.05);  // TRACEWID (AutoCAD default)
    static RECT_ROTATION:   Cell<f64> = Cell::new(0.0);   // degrees
    static RECT_CHAMFER1:   Cell<f64> = Cell::new(0.0);
    static RECT_CHAMFER2:   Cell<f64> = Cell::new(0.0);
    static RECT_FILLET:     Cell<f64> = Cell::new(0.0);
    static DONUT_INNER_DIAMETER: Cell<f64> = Cell::new(0.5);
    static DONUT_OUTER_DIAMETER: Cell<f64> = Cell::new(1.0);
    static HELIX_BASE_RADIUS: Cell<f64> = Cell::new(1.0);
    static HELIX_HEIGHT: Cell<f64> = Cell::new(1.0);
    static HELIX_TURNS: Cell<f64> = Cell::new(3.0);
    static HELIX_COUNTER_CLOCKWISE: Cell<bool> = Cell::new(true);
    static FILLET_TRIM:     Cell<bool> = Cell::new(true);   // TRIMMODE
    static CHAMFER_BY_ANGLE: Cell<bool> = Cell::new(false); // CHAMFER Method: Angle
    static POLYGON_CIRCUMSCRIBED: Cell<bool> = Cell::new(false); // POLYGON option: last used
    static ARRAY_ASSOCIATIVE: Cell<bool> = Cell::new(true); // ARRAY Associative (AutoCAD default Yes)
}

macro_rules! accessors {
    ($get:ident, $set:ident, $var:ident) => {
        pub fn $get() -> f64 {
            $var.with(|c| c.get())
        }
        pub fn $set(v: f64) {
            $var.with(|c| c.set(v));
        }
    };
}

accessors!(get_circle_radius, set_circle_radius, CIRCLE_RADIUS);
pub fn get_circle_diam() -> f64 {
    get_circle_radius() * 2.0
}

pub fn set_circle_diam(value: f64) {
    set_circle_radius(value * 0.5);
}
accessors!(get_rotate_angle, set_rotate_angle, ROTATE_ANGLE);
accessors!(get_scale_factor, set_scale_factor, SCALE_FACTOR);
accessors!(get_offset_dist, set_offset_dist, OFFSET_DIST);

pub fn parse_offset_dist(text: &str) -> Result<f64, &'static str> {
    text.trim().parse::<f64>().ok().filter(|value| value.is_finite())
        .ok_or("SETVAR: finite number required.")
}

accessors!(get_distance, set_distance, DISTANCE);
accessors!(get_area, set_area, AREA);
accessors!(get_perimeter, set_perimeter, PERIMETER);

/// Session inquiry values shared by commands, control requests and fields.
pub fn inquiry_variable(name: &str) -> Option<f64> {
    match name.trim().to_ascii_uppercase().as_str() {
        "OFFSETDIST" => Some(get_offset_dist()),
        "DISTANCE" => Some(get_distance()),
        "AREA" => Some(get_area()),
        "PERIMETER" => Some(get_perimeter()),
        _ => None,
    }
}

pub fn inquiry_variable_read_only(name: &str) -> bool {
    inquiry_variable(name).is_some() && !name.trim().eq_ignore_ascii_case("OFFSETDIST")
}

pub fn get_chamfer_by_angle() -> bool {
    CHAMFER_BY_ANGLE.with(|value| value.get())
}

pub fn set_chamfer_by_angle(value: bool) {
    CHAMFER_BY_ANGLE.with(|current| current.set(value));
}
/// `true` when the last POLYGON option answer was Circumscribed; the option
/// prompt offers it as the default, as AutoCAD does.
pub fn get_polygon_circumscribed() -> bool {
    POLYGON_CIRCUMSCRIBED.with(|value| value.get())
}
pub fn set_polygon_circumscribed(value: bool) {
    POLYGON_CIRCUMSCRIBED.with(|current| current.set(value));
}
accessors!(get_array_rows, set_array_rows, ARRAY_ROWS);
accessors!(get_array_cols, set_array_cols, ARRAY_COLS);
accessors!(get_array_row_sp, set_array_row_sp, ARRAY_ROW_SP);
accessors!(get_array_col_sp, set_array_col_sp, ARRAY_COL_SP);
accessors!(get_array_p_count, set_array_p_count, ARRAY_P_COUNT);
accessors!(get_array_p_angle, set_array_p_angle, ARRAY_P_ANGLE);
accessors!(get_array_path_count, set_array_path_count, ARRAY_PATH_COUNT);
accessors!(get_polygon_sides, set_polygon_sides, POLYGON_SIDES);
accessors!(get_rect_elevation, set_rect_elevation, RECT_ELEVATION);
accessors!(get_rect_thickness, set_rect_thickness, RECT_THICKNESS);
accessors!(get_rect_width, set_rect_width, RECT_WIDTH);
accessors!(get_pline_width, set_pline_width, PLINE_WIDTH);
accessors!(get_trace_width, set_trace_width, TRACE_WIDTH);
accessors!(get_rect_rotation, set_rect_rotation, RECT_ROTATION);
accessors!(get_rect_chamfer1, set_rect_chamfer1, RECT_CHAMFER1);
accessors!(get_rect_chamfer2, set_rect_chamfer2, RECT_CHAMFER2);
accessors!(get_rect_fillet, set_rect_fillet, RECT_FILLET);
accessors!(get_helix_base_radius, set_helix_base_radius, HELIX_BASE_RADIUS);
accessors!(get_helix_height, set_helix_height, HELIX_HEIGHT);
accessors!(get_helix_turns, set_helix_turns, HELIX_TURNS);
pub fn get_helix_counter_clockwise() -> bool {
    HELIX_COUNTER_CLOCKWISE.with(|value| value.get())
}

pub fn set_helix_counter_clockwise(value: bool) {
    HELIX_COUNTER_CLOCKWISE.with(|current| current.set(value));
}
/// Whether ARRAYRECT / ARRAYPOLAR / ARRAYPATH make one associative array
/// (ARRAYASSOCIATIVITY, AutoCAD's default Yes) or separate copies.
pub fn get_array_associative() -> bool {
    ARRAY_ASSOCIATIVE.with(|value| value.get())
}

pub fn set_array_associative(value: bool) {
    ARRAY_ASSOCIATIVE.with(|current| current.set(value));
}

pub fn get_fillet_trim() -> bool {
    FILLET_TRIM.with(|value| value.get())
}

pub fn set_fillet_trim(value: bool) {
    FILLET_TRIM.with(|current| current.set(value));
}
accessors!(
    get_donut_inner_diameter,
    set_donut_inner_diameter,
    DONUT_INNER_DIAMETER
);
accessors!(
    get_donut_outer_diameter,
    set_donut_outer_diameter,
    DONUT_OUTER_DIAMETER
);

/// TRIM / EXTEND projection (PROJMODE): how the cutting or boundary edges are
/// taken against the object being trimmed or extended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectMode {
    /// Only edges that meet the object in 3D count.
    None,
    /// Edges are taken on the drawing plane (the default).
    Ucs,
    /// Edges are taken along the view; exact in a plan view only.
    View,
}

thread_local! {
    static PROJECT_MODE: Cell<ProjectMode> = Cell::new(ProjectMode::Ucs);
}

pub fn get_project_mode() -> ProjectMode {
    PROJECT_MODE.with(|value| value.get())
}

pub fn set_project_mode(mode: ProjectMode) {
    PROJECT_MODE.with(|current| current.set(mode));
}

/// TRIM / EXTEND mode (TRIMEXTENDMODE): Quick takes every object as an edge
/// and offers the short option list; Standard takes the cutting or boundary
/// edges first and adds Fence and Edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditMode {
    /// TRIMEXTENDMODE 1, the default.
    Quick,
    /// TRIMEXTENDMODE 0.
    Standard,
}

thread_local! {
    static TRIM_EXTEND_MODE: Cell<EditMode> = Cell::new(EditMode::Quick);
}

pub fn get_trim_extend_mode() -> EditMode {
    TRIM_EXTEND_MODE.with(|value| value.get())
}

pub fn set_trim_extend_mode(mode: EditMode) {
    TRIM_EXTEND_MODE.with(|current| current.set(mode));
}

thread_local! {
    static IMPLIED_EDGES: Cell<bool> = const { Cell::new(false) };
}

/// The Edge setting of TRIM and EXTEND (EDGEMODE): whether a boundary is
/// extended past its drawn ends. It is kept for later commands, as AutoCAD keeps it.
pub fn get_implied_edges() -> bool {
    IMPLIED_EDGES.with(|value| value.get())
}

pub fn set_implied_edges(value: bool) {
    IMPLIED_EDGES.with(|current| current.set(value));
}
