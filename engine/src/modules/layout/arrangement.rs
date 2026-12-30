// Viewport arrangements: MVIEW 2/3/4 and the VPORTS configurations. The
// windows are AutoCAD's. They were read from the viewports AutoCAD stores for
// each arrangement over a 200 x 100 window, and come out in the order AutoCAD
// creates them.

use glam::DVec2;

/// How the viewports of an arrangement sit in the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArrangeMode {
    /// Two viewports stacked, or three viewports in rows.
    Horizontal,
    /// Two viewports side by side, or three viewports in columns.
    Vertical,
    /// Three viewports: one across the top, two below.
    Above,
    /// Three viewports: one across the bottom, two above.
    Below,
    /// Three viewports: one down the left, two stacked on the right.
    Left,
    /// Three viewports: one down the right, two stacked on the left.
    Right,
    /// Four equal viewports, or the single viewport of a window.
    Equal,
}

/// An arrangement of `count` viewports (1 for a single window, 2, 3 or 4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Arrangement {
    pub count: u8,
    pub mode: ArrangeMode,
}

impl Arrangement {
    /// One viewport over the whole window (VPORTS Single).
    pub const SINGLE: Arrangement = Arrangement {
        count: 1,
        mode: ArrangeMode::Equal,
    };

    /// The arrangement MVIEW 2 or 3 takes from a typed answer (`H`, `V`, …),
    /// or its default for an empty answer. `None` when the answer does not
    /// belong to `count`.
    pub fn from_answer(count: u8, answer: &str) -> Option<Arrangement> {
        let word = answer.trim().to_ascii_uppercase();
        let mode = match (count, word.as_str()) {
            (2, "") => ArrangeMode::Vertical,
            (3, "") => ArrangeMode::Right,
            (2, "H" | "HORIZONTAL") => ArrangeMode::Horizontal,
            (2, "V" | "VERTICAL") => ArrangeMode::Vertical,
            (3, "H" | "HORIZONTAL") => ArrangeMode::Horizontal,
            (3, "V" | "VERTICAL") => ArrangeMode::Vertical,
            (3, "A" | "ABOVE") => ArrangeMode::Above,
            (3, "B" | "BELOW") => ArrangeMode::Below,
            (3, "L" | "LEFT") => ArrangeMode::Left,
            (3, "R" | "RIGHT") => ArrangeMode::Right,
            _ => return None,
        };
        Some(Arrangement { count, mode })
    }

    /// The configuration a VPORTS keyword names: `SIngle`, `2H`, `2V`, `3R`,
    /// `3L`, `3A`, `3B`, `3H`, `3V` or `4`.
    pub fn from_vports_keyword(keyword: &str) -> Option<Arrangement> {
        let word = keyword.trim().to_ascii_uppercase();
        let (count, mode) = match word.as_str() {
            "SI" | "SINGLE" | "1" => return Some(Self::SINGLE),
            "4" => (4, ArrangeMode::Equal),
            "2H" => (2, ArrangeMode::Horizontal),
            "2V" => (2, ArrangeMode::Vertical),
            "3R" => (3, ArrangeMode::Right),
            "3L" => (3, ArrangeMode::Left),
            "3A" => (3, ArrangeMode::Above),
            "3B" => (3, ArrangeMode::Below),
            "3H" => (3, ArrangeMode::Horizontal),
            "3V" => (3, ArrangeMode::Vertical),
            _ => return None,
        };
        Some(Arrangement { count, mode })
    }
}

/// One viewport of an arrangement: its centre and its size on the sheet.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Window {
    pub center: DVec2,
    pub width: f64,
    pub height: f64,
}

/// The windows of `arrangement` over the rectangle between the corners `a` and
/// `b` (in either order), in the order AutoCAD creates the viewports.
pub fn arrangement_windows(arrangement: Arrangement, a: DVec2, b: DVec2) -> Vec<Window> {
    let (x0, x1) = (a.x.min(b.x), a.x.max(b.x));
    let (y0, y1) = (a.y.min(b.y), a.y.max(b.y));
    let (w, h) = (x1 - x0, y1 - y0);
    let (mx, my) = (x0 + w / 2.0, y0 + h / 2.0);
    // Quarter and sixth positions across and up the window.
    let (q1, q3) = (x0 + w / 4.0, x0 + 3.0 * w / 4.0);
    let (r1, r3) = (y0 + h / 4.0, y0 + 3.0 * h / 4.0);
    let win = |cx: f64, cy: f64, cw: f64, ch: f64| Window {
        center: DVec2::new(cx, cy),
        width: cw,
        height: ch,
    };
    match (arrangement.count, arrangement.mode) {
        (1, _) => vec![win(mx, my, w, h)],
        (2, ArrangeMode::Horizontal) => vec![win(mx, r1, w, h / 2.0), win(mx, r3, w, h / 2.0)],
        (2, _) => vec![win(q1, my, w / 2.0, h), win(q3, my, w / 2.0, h)],
        (3, ArrangeMode::Above) => vec![
            win(q1, r1, w / 2.0, h / 2.0),
            win(q3, r1, w / 2.0, h / 2.0),
            win(mx, r3, w, h / 2.0),
        ],
        (3, ArrangeMode::Below) => vec![
            win(q3, r3, w / 2.0, h / 2.0),
            win(q1, r3, w / 2.0, h / 2.0),
            win(mx, r1, w, h / 2.0),
        ],
        (3, ArrangeMode::Horizontal) => vec![
            win(mx, y0 + h / 6.0, w, h / 3.0),
            win(mx, my, w, h / 3.0),
            win(mx, y0 + 5.0 * h / 6.0, w, h / 3.0),
        ],
        (3, ArrangeMode::Left) => vec![
            win(q3, r3, w / 2.0, h / 2.0),
            win(q3, r1, w / 2.0, h / 2.0),
            win(q1, my, w / 2.0, h),
        ],
        (3, ArrangeMode::Vertical) => vec![
            win(x0 + w / 6.0, my, w / 3.0, h),
            win(mx, my, w / 3.0, h),
            win(x0 + 5.0 * w / 6.0, my, w / 3.0, h),
        ],
        (3, _) => vec![
            win(q1, r3, w / 2.0, h / 2.0),
            win(q1, r1, w / 2.0, h / 2.0),
            win(q3, my, w / 2.0, h),
        ],
        (_, _) => vec![
            win(q3, r3, w / 2.0, h / 2.0),
            win(q1, r3, w / 2.0, h / 2.0),
            win(q1, r1, w / 2.0, h / 2.0),
            win(q3, r1, w / 2.0, h / 2.0),
        ],
    }
}

/// `arrangement_windows` with a gap of `spacing` paper units between neighbouring
/// viewports (VPORTS "Viewport Spacing"). A window side that lies inside the
/// overall window is shared with a neighbour, so each such side moves in by half
/// the spacing; the outer sides keep their place. Windows that come out with no
/// area (a spacing too large for the window) are returned as they are, for the
/// caller to refuse.
pub fn arrangement_windows_spaced(
    arrangement: Arrangement,
    a: DVec2,
    b: DVec2,
    spacing: f64,
) -> Vec<Window> {
    let windows = arrangement_windows(arrangement, a, b);
    if spacing <= 0.0 {
        return windows;
    }
    let (x0, x1) = (a.x.min(b.x), a.x.max(b.x));
    let (y0, y1) = (a.y.min(b.y), a.y.max(b.y));
    let half = spacing / 2.0;
    let eps = 1e-9;
    windows
        .into_iter()
        .map(|w| {
            let (mut left, mut right) = (w.center.x - w.width / 2.0, w.center.x + w.width / 2.0);
            let (mut bottom, mut top) = (w.center.y - w.height / 2.0, w.center.y + w.height / 2.0);
            if left > x0 + eps {
                left += half;
            }
            if right < x1 - eps {
                right -= half;
            }
            if bottom > y0 + eps {
                bottom += half;
            }
            if top < y1 - eps {
                top -= half;
            }
            Window {
                center: DVec2::new((left + right) / 2.0, (bottom + top) / 2.0),
                width: right - left,
                height: top - bottom,
            }
        })
        .collect()
}

/// One viewport of a named model viewport configuration, as the drawing's VPORT
/// table keeps it: the tile's corners in the graphics area (0 to 1) and the view
/// the tile shows.
#[derive(Clone, Debug, PartialEq)]
pub struct NamedTile {
    pub lower_left: DVec2,
    pub upper_right: DVec2,
    pub view_target: glam::DVec3,
    pub view_direction: glam::DVec3,
    pub view_height: f64,
}

/// A named model viewport configuration: its tiles, in VPORT table order.
#[derive(Clone, Debug, PartialEq)]
pub struct NamedConfig {
    pub name: String,
    pub tiles: Vec<NamedTile>,
}

/// The windows of a named configuration over the window between `a` and `b`:
/// each tile keeps its place and proportions in that window.
pub fn named_windows(config: &NamedConfig, a: DVec2, b: DVec2) -> Vec<Window> {
    let (x0, x1) = (a.x.min(b.x), a.x.max(b.x));
    let (y0, y1) = (a.y.min(b.y), a.y.max(b.y));
    let (w, h) = (x1 - x0, y1 - y0);
    config
        .tiles
        .iter()
        .map(|tile| {
            let left = x0 + tile.lower_left.x * w;
            let right = x0 + tile.upper_right.x * w;
            let bottom = y0 + tile.lower_left.y * h;
            let top = y0 + tile.upper_right.y * h;
            Window {
                center: DVec2::new((left + right) / 2.0, (bottom + top) / 2.0),
                width: right - left,
                height: top - bottom,
            }
        })
        .collect()
}

/// The named model viewport configurations of a drawing: the VPORT table records
/// that share a name, grouped in table order. `*Active` (the current tiles) is not
/// a named configuration.
pub fn named_configurations<'a>(
    vports: impl Iterator<Item = &'a codec::tables::VPort>,
) -> Vec<NamedConfig> {
    let mut configs: Vec<NamedConfig> = Vec::new();
    for vport in vports {
        if vport.name.starts_with('*') {
            continue;
        }
        let tile = NamedTile {
            lower_left: DVec2::new(vport.lower_left.x, vport.lower_left.y),
            upper_right: DVec2::new(vport.upper_right.x, vport.upper_right.y),
            view_target: glam::DVec3::new(
                vport.view_target.x,
                vport.view_target.y,
                vport.view_target.z,
            ),
            view_direction: glam::DVec3::new(
                vport.view_direction.x,
                vport.view_direction.y,
                vport.view_direction.z,
            ),
            view_height: vport.view_height,
        };
        match configs
            .iter_mut()
            .find(|config| config.name.eq_ignore_ascii_case(&vport.name))
        {
            Some(config) => config.tiles.push(tile),
            None => configs.push(NamedConfig {
                name: vport.name.clone(),
                tiles: vec![tile],
            }),
        }
    }
    configs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn centers(arrangement: Arrangement) -> Vec<(f64, f64, f64, f64)> {
        arrangement_windows(arrangement, DVec2::ZERO, DVec2::new(200.0, 100.0))
            .into_iter()
            .map(|w| (w.center.x, w.center.y, w.width, w.height))
            .collect()
    }

    fn arr(count: u8, mode: ArrangeMode) -> Arrangement {
        Arrangement { count, mode }
    }

    // The stored AutoCAD geometry for a 200 x 100 window, in creation order.
    #[test]
    fn two_viewports_match_autocad() {
        assert_eq!(
            centers(arr(2, ArrangeMode::Horizontal)),
            vec![(100.0, 25.0, 200.0, 50.0), (100.0, 75.0, 200.0, 50.0)]
        );
        assert_eq!(
            centers(arr(2, ArrangeMode::Vertical)),
            vec![(50.0, 50.0, 100.0, 100.0), (150.0, 50.0, 100.0, 100.0)]
        );
    }

    #[test]
    fn three_viewports_match_autocad() {
        assert_eq!(
            centers(arr(3, ArrangeMode::Above)),
            vec![
                (50.0, 25.0, 100.0, 50.0),
                (150.0, 25.0, 100.0, 50.0),
                (100.0, 75.0, 200.0, 50.0)
            ]
        );
        assert_eq!(
            centers(arr(3, ArrangeMode::Below)),
            vec![
                (150.0, 75.0, 100.0, 50.0),
                (50.0, 75.0, 100.0, 50.0),
                (100.0, 25.0, 200.0, 50.0)
            ]
        );
        assert_eq!(
            centers(arr(3, ArrangeMode::Horizontal)),
            vec![
                (100.0, 100.0 / 6.0, 200.0, 100.0 / 3.0),
                (100.0, 50.0, 200.0, 100.0 / 3.0),
                (100.0, 500.0 / 6.0, 200.0, 100.0 / 3.0)
            ]
        );
        assert_eq!(
            centers(arr(3, ArrangeMode::Left)),
            vec![
                (150.0, 75.0, 100.0, 50.0),
                (150.0, 25.0, 100.0, 50.0),
                (50.0, 50.0, 100.0, 100.0)
            ]
        );
        assert_eq!(
            centers(arr(3, ArrangeMode::Vertical)),
            vec![
                (200.0 / 6.0, 50.0, 200.0 / 3.0, 100.0),
                (100.0, 50.0, 200.0 / 3.0, 100.0),
                (1000.0 / 6.0, 50.0, 200.0 / 3.0, 100.0)
            ]
        );
        assert_eq!(
            centers(arr(3, ArrangeMode::Right)),
            vec![
                (50.0, 75.0, 100.0, 50.0),
                (50.0, 25.0, 100.0, 50.0),
                (150.0, 50.0, 100.0, 100.0)
            ]
        );
    }

    #[test]
    fn four_viewports_match_autocad() {
        assert_eq!(
            centers(arr(4, ArrangeMode::Equal)),
            vec![
                (150.0, 75.0, 100.0, 50.0),
                (50.0, 75.0, 100.0, 50.0),
                (50.0, 25.0, 100.0, 50.0),
                (150.0, 25.0, 100.0, 50.0)
            ]
        );
    }

    #[test]
    fn single_fills_the_window_and_corners_may_come_in_either_order() {
        let single =
            arrangement_windows(Arrangement::SINGLE, DVec2::new(200.0, 100.0), DVec2::ZERO);
        assert_eq!(single.len(), 1);
        assert_eq!((single[0].center.x, single[0].center.y), (100.0, 50.0));
        assert_eq!((single[0].width, single[0].height), (200.0, 100.0));
    }

    #[test]
    fn answers_belong_to_their_arrangement() {
        assert_eq!(
            Arrangement::from_answer(2, ""),
            Some(arr(2, ArrangeMode::Vertical))
        );
        assert_eq!(
            Arrangement::from_answer(3, ""),
            Some(arr(3, ArrangeMode::Right))
        );
        assert_eq!(
            Arrangement::from_answer(2, "h"),
            Some(arr(2, ArrangeMode::Horizontal))
        );
        assert_eq!(
            Arrangement::from_answer(3, "Above"),
            Some(arr(3, ArrangeMode::Above))
        );
        assert_eq!(
            Arrangement::from_answer(2, "Above"),
            None,
            "two viewports are not above"
        );
        assert_eq!(Arrangement::from_answer(2, "L"), None);
    }

    #[test]
    fn spacing_moves_only_the_sides_that_neighbours_share() {
        let spaced = arrangement_windows_spaced(
            arr(2, ArrangeMode::Vertical),
            DVec2::ZERO,
            DVec2::new(200.0, 100.0),
            10.0,
        );
        // The left window keeps its outer side at 0 and gives up 5 at the shared side.
        assert_eq!(
            spaced
                .iter()
                .map(|w| (w.center.x, w.center.y, w.width, w.height))
                .collect::<Vec<_>>(),
            vec![(47.5, 50.0, 95.0, 100.0), (152.5, 50.0, 95.0, 100.0)]
        );
    }

    #[test]
    fn spacing_between_stacked_and_three_windows_follows_the_shared_sides() {
        let stacked = arrangement_windows_spaced(
            arr(2, ArrangeMode::Horizontal),
            DVec2::ZERO,
            DVec2::new(200.0, 100.0),
            10.0,
        );
        assert_eq!(
            stacked
                .iter()
                .map(|w| (w.center.x, w.center.y, w.width, w.height))
                .collect::<Vec<_>>(),
            vec![(100.0, 22.5, 200.0, 45.0), (100.0, 77.5, 200.0, 45.0)]
        );
        // Three above: the two upper windows give up half the spacing at the
        // shared edge with the lower one, and at the shared vertical edge.
        let above = arrangement_windows_spaced(
            arr(3, ArrangeMode::Above),
            DVec2::ZERO,
            DVec2::new(200.0, 100.0),
            10.0,
        );
        assert_eq!(
            above.iter().map(|w| (w.center.x, w.center.y, w.width, w.height)).collect::<Vec<_>>(),
            vec![
                (47.5, 22.5, 95.0, 45.0),
                (152.5, 22.5, 95.0, 45.0),
                (100.0, 77.5, 200.0, 45.0)
            ]
        );
    }

    #[test]
    fn zero_spacing_is_the_plain_arrangement() {
        let plain = arrangement_windows(arr(4, ArrangeMode::Equal), DVec2::ZERO, DVec2::new(200.0, 100.0));
        let spaced = arrangement_windows_spaced(
            arr(4, ArrangeMode::Equal),
            DVec2::ZERO,
            DVec2::new(200.0, 100.0),
            0.0,
        );
        assert_eq!(plain, spaced);
    }

    #[test]
    fn a_named_configurations_tiles_keep_their_place_in_the_window() {
        let config = NamedConfig {
            name: "T".to_string(),
            tiles: vec![
                NamedTile {
                    lower_left: DVec2::new(0.0, 0.0),
                    upper_right: DVec2::new(0.5, 1.0),
                    view_target: glam::DVec3::ZERO,
                    view_direction: glam::DVec3::Z,
                    view_height: 1.0,
                },
                NamedTile {
                    lower_left: DVec2::new(0.5, 0.0),
                    upper_right: DVec2::new(1.0, 1.0),
                    view_target: glam::DVec3::ZERO,
                    view_direction: glam::DVec3::Z,
                    view_height: 1.0,
                },
            ],
        };
        let windows = named_windows(&config, DVec2::new(0.0, 0.0), DVec2::new(200.0, 100.0));
        assert_eq!(
            windows
                .iter()
                .map(|w| (w.center.x, w.center.y, w.width, w.height))
                .collect::<Vec<_>>(),
            vec![(50.0, 50.0, 100.0, 100.0), (150.0, 50.0, 100.0, 100.0)]
        );
    }

    #[test]
    fn named_configurations_group_the_tiles_of_one_name_and_skip_the_active_configuration() {
        let mut active = codec::tables::VPort::new("*Active");
        active.lower_left = codec::types::Vector2::new(0.0, 0.0);
        active.upper_right = codec::types::Vector2::new(1.0, 1.0);
        let mut left = codec::tables::VPort::new("Pair");
        left.upper_right = codec::types::Vector2::new(0.5, 1.0);
        let mut right = codec::tables::VPort::new("Pair");
        right.lower_left = codec::types::Vector2::new(0.5, 0.0);
        right.upper_right = codec::types::Vector2::new(1.0, 1.0);
        let single = codec::tables::VPort::new("Solo");
        let configs = named_configurations([&active, &left, &single, &right].into_iter());
        let names: Vec<&str> = configs.iter().map(|config| config.name.as_str()).collect();
        assert_eq!(names, vec!["Pair", "Solo"]);
        assert_eq!(configs[0].tiles.len(), 2);
        assert_eq!(configs[1].tiles.len(), 1);
    }

    #[test]
    fn vports_keywords_name_the_standard_configurations() {
        assert_eq!(
            Arrangement::from_vports_keyword("SINGLE"),
            Some(Arrangement::SINGLE)
        );
        assert_eq!(
            Arrangement::from_vports_keyword("2h"),
            Some(arr(2, ArrangeMode::Horizontal))
        );
        assert_eq!(
            Arrangement::from_vports_keyword("3R"),
            Some(arr(3, ArrangeMode::Right))
        );
        assert_eq!(
            Arrangement::from_vports_keyword("4"),
            Some(arr(4, ArrangeMode::Equal))
        );
        assert_eq!(Arrangement::from_vports_keyword("5"), None);
    }
}
