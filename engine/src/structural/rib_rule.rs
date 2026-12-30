//! The rib direction rule of a hollow slab bay (AC3-F).
//!
//! One function says which way the ribs of a bay run, and both users read it:
//! `SLAB All` gives each new hollow slab the direction it returns, and
//! `STRUCTCHECK` warns about a stored hollow slab that differs from it. The rule:
//!
//! * the short span of a bay is the smaller side of its bounding rectangle,
//!   measured between the bounding beam and wall centrelines (a bay drawn by
//!   Pick or `SLAB All` has its corners on those centrelines, so its own
//!   outline is that measure);
//! * the ribs run along the short span, so a 7.20 x 4.00 m bay (7.20 along X)
//!   is `Y-DIR` and a 4.00 x 7.20 m bay is `X-DIR`;
//! * a short span of more than [`TWO_WAY_ABOVE_M`] is two-way, `XY-DIR`; a span
//!   of exactly that stays one-way.
//!
//! The box is the axis-aligned one, not the minimum-area rectangle. The
//! direction of a hollow slab is stored as `X`, `Y` or `XY` of the drawing's axes
//! (the rib hatch and the rib type's Z line run along those axes), so the only
//! spans its ribs can have are the extents along X and along Y. For a bay whose
//! sides are parallel to the axes, which is the building the tool is for, the two
//! boxes are the same rectangle. A skewed bay would give a number its ribs
//! cannot follow, and the axis-aligned box is never smaller than the chord a rib
//! has there, so it errs on the side of two-way. The check warns only for a bay
//! whose outline fills [`RULE_FILL_SHARE`] of its box (a skewed or notched
//! outline does not), so it says nothing about a bay the box does not describe.
//!
//! Spans are compared on the centimetre, the step the warning prints them in:
//! 5.004 m is "5.00 m" and stays one-way, 5.01 m is two-way. Two sides that are
//! equal on the centimetre are a square bay: either one-way direction is right
//! for it (the rule names X-DIR, and the check accepts X-DIR and Y-DIR).

use super::SlabType;

/// A bay whose short span is more than this many metres is two-way (`XY-DIR`).
/// A span of exactly this stays one-way.
///
/// This is the limit the hollow block tool has always used, and it has no clause: ACI 318-25 9.8.1 (one-way joists) and 8.8.1
/// (two-way joists) fix no span for either, and ECP 203-2025 6-2-2 (hollow block slabs, pp. 6-14 and 6-15) does not say where one-way
/// ribs end and two-way ribs begin (its 5.0 m is the span above which a cross rib is asked, 6-2-2-2, a different rule). It stays the
/// default, and a hollow reading takes the engineer's own limit when he gives one ([`rib_rule_with`], the request's
/// `rib_two_way_above_m`).
pub const TWO_WAY_ABOVE_M: f64 = 5.00;

/// The share of its bounding box an outline must fill for the rule to describe
/// the bay: the check stays silent about an L-shaped, notched or skewed bay.
pub const RULE_FILL_SHARE: f64 = 0.90;

/// The rule's answer for one bay.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RibRule {
    /// The direction the bay's ribs should have: `HollowX`, `HollowY` or `HollowXY`.
    pub direction: SlabType,
    /// Both sides are equal on the centimetre, so `HollowX` and `HollowY` are equally
    /// right (the rule names `HollowX`).
    pub square: bool,
    /// The extent of the bay along X and along Y, in metres.
    pub x_m: f64,
    pub y_m: f64,
    /// The share of the bounding box the outline fills, 0 to 1.
    pub fill: f64,
}

impl RibRule {
    /// The smaller side of the bounding box, in metres.
    pub fn short_span_m(&self) -> f64 {
        self.x_m.min(self.y_m)
    }

    /// The larger side of the bounding box, in metres.
    pub fn long_span_m(&self) -> f64 {
        self.x_m.max(self.y_m)
    }

    /// Whether the outline fills enough of its box for the rule to describe it.
    pub fn describes_bay(&self) -> bool {
        self.fill >= RULE_FILL_SHARE - 1.0e-9
    }

    /// Whether a hollow slab stored with `stored` agrees with the rule. A solid or flat
    /// slab has no ribs, so the rule has nothing to say about it.
    pub fn accepts(&self, stored: SlabType) -> bool {
        match stored {
            SlabType::HollowXY => self.direction == SlabType::HollowXY,
            SlabType::HollowX | SlabType::HollowY => {
                self.direction == stored
                    || (self.square && self.direction != SlabType::HollowXY)
            }
            SlabType::Solid | SlabType::Flat => true,
        }
    }
}

/// A length in metres on the centimetre.
fn on_the_centimetre(metres: f64) -> f64 {
    (metres * 100.0).round()
}

/// The rule for the bay whose outline is `ring_m` (corners in metres, the closing
/// corner not repeated or repeated). `None` for an outline with fewer than three
/// corners, a corner that is not finite, or no extent.
pub fn rib_rule(ring_m: &[[f64; 2]]) -> Option<RibRule> {
    rib_rule_with(ring_m, TWO_WAY_ABOVE_M)
}

/// The rule for the bay whose outline is `ring_m` with the one-way limit the engineer sets: a short span of more than
/// `two_way_above_m` metres is two-way (on the centimetre, as [`rib_rule`] compares it). `rib_rule` is this with [`TWO_WAY_ABOVE_M`].
pub fn rib_rule_with(ring_m: &[[f64; 2]], two_way_above_m: f64) -> Option<RibRule> {
    if ring_m.len() < 3 || ring_m.iter().any(|p| !(p[0].is_finite() && p[1].is_finite())) {
        return None;
    }
    let (mut x0, mut x1, mut y0, mut y1) = (
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
    );
    for p in ring_m {
        x0 = x0.min(p[0]);
        x1 = x1.max(p[0]);
        y0 = y0.min(p[1]);
        y1 = y1.max(p[1]);
    }
    let (x_m, y_m) = (x1 - x0, y1 - y0);
    if !(x_m > 0.0 && y_m > 0.0) {
        return None;
    }
    // The shoelace area about the first corner, so large survey coordinates keep their digits.
    let origin = ring_m[0];
    let mut twice = 0.0;
    for pair in ring_m[1..].windows(2) {
        let (a, b) = (
            [pair[0][0] - origin[0], pair[0][1] - origin[1]],
            [pair[1][0] - origin[0], pair[1][1] - origin[1]],
        );
        twice += a[0] * b[1] - a[1] * b[0];
    }
    let fill = (twice.abs() * 0.5 / (x_m * y_m)).min(1.0);
    let (x_cm, y_cm) = (on_the_centimetre(x_m), on_the_centimetre(y_m));
    let square = x_cm == y_cm;
    let direction = if x_cm.min(y_cm) > on_the_centimetre(two_way_above_m) {
        SlabType::HollowXY
    } else if y_cm < x_cm {
        // The short side is along Y: the ribs run along it.
        SlabType::HollowY
    } else {
        // The short side is along X, or the bay is square: X-DIR.
        SlabType::HollowX
    };
    Some(RibRule {
        direction,
        square,
        x_m,
        y_m,
        fill,
    })
}

/// The ETABS name of a hollow direction, as the layer of a stored slab carries it.
pub fn direction_name(slab_type: SlabType) -> &'static str {
    match slab_type {
        SlabType::HollowX => "X-DIR",
        SlabType::HollowY => "Y-DIR",
        SlabType::HollowXY => "XY-DIR",
        SlabType::Solid | SlabType::Flat => "Solid",
    }
}

/// The hollow direction an ETABS slab name stands for (`X-DIR`, `Y-DIR`, `XY-DIR`);
/// `None` for a solid slab or any other name.
pub fn hollow_of_name(name: &str) -> Option<SlabType> {
    match name {
        "X-DIR" => Some(SlabType::HollowX),
        "Y-DIR" => Some(SlabType::HollowY),
        "XY-DIR" => Some(SlabType::HollowXY),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(w: f64, h: f64) -> Vec<[f64; 2]> {
        vec![[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]]
    }

    #[test]
    fn a_wide_bay_runs_its_ribs_along_the_short_side_y() {
        let rule = rib_rule(&rect(7.2, 4.0)).expect("a rule");
        assert_eq!(rule.direction, SlabType::HollowY);
        assert!(!rule.square);
        assert!((rule.short_span_m() - 4.0).abs() < 1e-12);
        assert!((rule.long_span_m() - 7.2).abs() < 1e-12);
        assert!((rule.fill - 1.0).abs() < 1e-12);
    }

    #[test]
    fn a_tall_bay_runs_its_ribs_along_the_short_side_x() {
        let rule = rib_rule(&rect(4.0, 7.2)).expect("a rule");
        assert_eq!(rule.direction, SlabType::HollowX);
        assert!(!rule.square);
    }

    #[test]
    fn five_metres_exactly_stays_one_way_and_a_centimetre_more_is_two_way() {
        for (side, direction) in [
            (5.0, SlabType::HollowX),
            (5.004, SlabType::HollowX),
            (5.01, SlabType::HollowXY),
            (6.0, SlabType::HollowXY),
        ] {
            let rule = rib_rule(&rect(side, side)).expect("a rule");
            assert_eq!(rule.direction, direction, "{side} x {side}");
        }
        // The short side decides, not the long one.
        let rule = rib_rule(&rect(9.0, 5.0)).expect("a rule");
        assert_eq!(rule.direction, SlabType::HollowY);
        let rule = rib_rule(&rect(9.0, 5.01)).expect("a rule");
        assert_eq!(rule.direction, SlabType::HollowXY);
    }

    #[test]
    fn the_one_way_limit_is_the_engineers_when_he_sets_one_and_five_metres_when_he_does_not() {
        assert_eq!(rib_rule_with(&rect(5.5, 5.5), 6.0).expect("a rule").direction, SlabType::HollowX, "5.5 m is one-way under a 6.0 m limit");
        assert_eq!(rib_rule_with(&rect(5.5, 5.5), 5.0).expect("a rule").direction, SlabType::HollowXY);
        assert_eq!(rib_rule(&rect(5.5, 5.5)), rib_rule_with(&rect(5.5, 5.5), TWO_WAY_ABOVE_M));
    }

    #[test]
    fn a_square_bay_accepts_either_one_way_direction_and_not_two_way() {
        let rule = rib_rule(&rect(6.0, 6.0 - 0.004)).expect("a rule");
        assert!(rule.square);
        // 6.00 > 5.00: two-way only.
        assert_eq!(rule.direction, SlabType::HollowXY);
        assert!(rule.accepts(SlabType::HollowXY));
        assert!(!rule.accepts(SlabType::HollowX));
        let rule = rib_rule(&rect(4.0, 4.0)).expect("a rule");
        assert!(rule.square);
        assert_eq!(rule.direction, SlabType::HollowX);
        assert!(rule.accepts(SlabType::HollowX));
        assert!(rule.accepts(SlabType::HollowY));
        assert!(!rule.accepts(SlabType::HollowXY));
    }

    #[test]
    fn a_rectangle_accepts_only_the_direction_it_names_and_leaves_solid_slabs_alone() {
        let rule = rib_rule(&rect(7.2, 4.0)).expect("a rule");
        assert!(rule.accepts(SlabType::HollowY));
        assert!(!rule.accepts(SlabType::HollowX));
        assert!(!rule.accepts(SlabType::HollowXY));
        assert!(rule.accepts(SlabType::Solid));
        assert!(rule.accepts(SlabType::Flat));
    }

    #[test]
    fn the_box_of_an_l_shape_gives_the_direction_and_a_low_fill() {
        // 8 x 6 box with the 4 x 3 corner cut away: 36 of 48 m2 = 75 %.
        let l = [
            [0.0, 0.0],
            [8.0, 0.0],
            [8.0, 3.0],
            [4.0, 3.0],
            [4.0, 6.0],
            [0.0, 6.0],
        ];
        let rule = rib_rule(&l).expect("a rule");
        assert!((rule.fill - 0.75).abs() < 1e-12, "{}", rule.fill);
        assert!(!rule.describes_bay());
        // The short side of the box is 6 m along Y, over 5 m: two-way.
        assert_eq!(rule.direction, SlabType::HollowXY);
    }

    #[test]
    fn a_rotated_bay_does_not_fill_its_box_and_so_is_not_described() {
        let angle = 5.0_f64.to_radians();
        let (s, c) = angle.sin_cos();
        let turned: Vec<[f64; 2]> = rect(7.2, 4.0)
            .into_iter()
            .map(|p| [p[0] * c - p[1] * s, p[0] * s + p[1] * c])
            .collect();
        let rule = rib_rule(&turned).expect("a rule");
        assert!(rule.fill < RULE_FILL_SHARE, "{}", rule.fill);
        assert!(!rule.describes_bay());
    }

    #[test]
    fn a_ring_without_extent_or_with_a_bad_corner_has_no_rule() {
        assert!(rib_rule(&[[0.0, 0.0], [1.0, 0.0]]).is_none());
        assert!(rib_rule(&[[0.0, 0.0], [4.0, 0.0], [8.0, 0.0]]).is_none());
        assert!(rib_rule(&[[0.0, 0.0], [4.0, f64::NAN], [4.0, 4.0]]).is_none());
    }

    #[test]
    fn the_closing_corner_may_be_repeated_and_the_winding_does_not_matter() {
        let mut ring = rect(7.2, 4.0);
        ring.push(ring[0]);
        let closed = rib_rule(&ring).expect("a rule");
        ring.reverse();
        let reversed = rib_rule(&ring).expect("a rule");
        assert_eq!(closed, reversed);
        assert!((closed.fill - 1.0).abs() < 1e-12);
    }

    #[test]
    fn names_round_trip() {
        for slab_type in [SlabType::HollowX, SlabType::HollowY, SlabType::HollowXY] {
            assert_eq!(hollow_of_name(direction_name(slab_type)), Some(slab_type));
        }
        assert_eq!(hollow_of_name("Solid 25"), None);
    }
}
