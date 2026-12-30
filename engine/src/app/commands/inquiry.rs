#[cfg(test)]
use crate::app::test_outcome::reply_ok;
use super::*;

#[cfg(test)]
mod dimbreak_source_tests {
    use super::OpenCADStudio;
    use crate::app::test_outcome::succeeds;
    use crate::command::StepInput;
    use codec::entities::{Arc, Circle, Dimension, DimensionLinear, Line};
    use codec::objects::{BreakPointReference, DataObjectData, ObjectType};
    use codec::types::Vector3;
    use codec::{EntityType, Handle};
    use glam::DVec3;

    fn fixture(scale: f64, measurement: i16, break_size: Option<f64>) -> (OpenCADStudio, Handle) {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let scene = &mut app.tabs[app.active_tab].scene;
        scene.document.header.measurement = measurement;
        let style = scene
            .document
            .dim_styles
            .get_mut("Standard")
            .expect("style");
        style.dimscale = scale;
        style.break_size = break_size;
        // A 1000-unit dimension leaves the crossings near x=100 clear of its
        // text at x=500; its extension origins are 20 units below the line.
        let mut dim = DimensionLinear::new(
            Vector3::new(512345.678, 3456769.123, 0.0),
            Vector3::new(513345.678, 3456769.123, 0.0),
        );
        dim.definition_point = Vector3::new(512345.678, 3456789.123, 0.0);
        dim.base.definition_point = dim.definition_point;
        let handle = scene.add_entity(EntityType::Dimension(Dimension::Linear(dim)));
        (app, handle)
    }

    fn start(app: &mut OpenCADStudio, dimension: Handle) {
        succeeds(app, |a| a.run_command_line("DIMBREAK"));
        succeeds(app, |a| {
            a.feed_command(StepInput::EntityPick(
                dimension,
                DVec3::new(512445.678, 3456789.123, 0.0),
            ))
        });
    }

    fn automatic(app: &mut OpenCADStudio, dimension: Handle) {
        start(app, dimension);
        succeeds(app, |a| a.feed_command(StepInput::Enter));
    }

    fn references(app: &OpenCADStudio, dimension: Handle) -> Vec<BreakPointReference> {
        app.tabs[app.active_tab]
            .scene
            .document
            .objects
            .values()
            .find_map(|object| {
                let ObjectType::DataObject(object) = object else {
                    return None;
                };
                let DataObjectData::BreakData(data) = &object.data else {
                    return None;
                };
                (data.dimension_reference == dimension).then(|| data.point_references.clone())
            })
            .unwrap_or_default()
    }

    fn assert_gap(reference: &BreakPointReference, center: DVec3, length: f64) {
        let point = |v: Vector3| DVec3::new(v.x, v.y, v.z);
        let first = point(reference.first_point);
        let second = point(reference.second_point);
        assert!(((first + second) * 0.5).distance(center) <= 1e-6);
        assert!((first.distance(second) - length).abs() <= 1e-6);
    }

    #[test]
    fn dimbreak_auto_intersects_source_arcs_and_circles_at_survey_coordinates() {
        for scale in [1.0, 50.0] {
            for circle in [false, true] {
                let (mut app, dimension) = fixture(scale, 1, Some(0.125));
                // r=5, line 3 above centre: sqrt(5²-3²)=4. The quarter
                // arc has the +4 crossing; the circle also has the -4 one.
                let center = Vector3::new(512445.678, 3456786.123, 0.0);
                let crossing = if circle {
                    EntityType::Circle(Circle::from_center_radius(center, 5.0))
                } else {
                    EntityType::Arc(Arc::from_center_radius_angles(
                        center,
                        5.0,
                        0.0,
                        std::f64::consts::FRAC_PI_2,
                    ))
                };
                let i = app.active_tab;
                app.tabs[i].scene.add_entity(crossing);
                automatic(&mut app, dimension);
                let mut breaks = references(&app, dimension);
                breaks.sort_by(|a, b| a.first_point.x.total_cmp(&b.first_point.x));
                assert_eq!(breaks.len(), if circle { 2 } else { 1 });
                if circle {
                    assert_gap(
                        &breaks[0],
                        DVec3::new(512441.678, 3456789.123, 0.0),
                        0.125 * scale,
                    );
                }
                assert_gap(
                    breaks.last().expect("crossing"),
                    DVec3::new(512449.678, 3456789.123, 0.0),
                    0.125 * scale,
                );
            }
        }
    }

    fn crossing_line(app: &mut OpenCADStudio) -> Handle {
        let i = app.active_tab;
        app.tabs[i]
            .scene
            .add_entity(EntityType::Line(Line::from_points(
                Vector3::new(512445.678, 3456784.123, 0.0),
                Vector3::new(512445.678, 3456794.123, 0.0),
            )))
    }

    #[test]
    fn dimbreak_missing_style_size_uses_measurement_and_scale() {
        for (measurement, size) in [(1, 3.75), (0, 0.125)] {
            for scale in [1.0, 50.0] {
                let (mut app, dimension) = fixture(scale, measurement, None);
                crossing_line(&mut app);
                automatic(&mut app, dimension);
                let breaks = references(&app, dimension);
                assert_eq!(breaks.len(), 1);
                assert_gap(
                    &breaks[0],
                    DVec3::new(512445.678, 3456789.123, 0.0),
                    size * scale,
                );
            }
        }
    }

    #[test]
    fn dimbreak_object_line_uses_exact_crossing_and_style_size() {
        for scale in [1.0, 50.0] {
            let (mut app, dimension) = fixture(scale, 1, Some(0.125));
            let line = crossing_line(&mut app);
            start(&mut app, dimension);
            succeeds(&mut app, |a| {
                a.feed_command(StepInput::EntityPick(
                    line,
                    DVec3::new(512445.678, 3456789.123, 0.0),
                ))
            });
            let breaks = references(&app, dimension);
            assert_eq!(breaks.len(), 1);
            assert_gap(
                &breaks[0],
                DVec3::new(512445.678, 3456789.123, 0.0),
                0.125 * scale,
            );
        }
    }

    #[test]
    fn dimbreak_auto_does_not_intersect_2000_far_away_lines() {
        let (mut app, dimension) = fixture(1.0, 1, Some(0.125));
        crossing_line(&mut app);
        let i = app.active_tab;
        for index in 0..2000 {
            // x starts 2000 beyond the dimension's 1000-unit extent.
            let x = 515345.678 + index as f64;
            app.tabs[i]
                .scene
                .add_entity(EntityType::Line(Line::from_points(
                    Vector3::new(x, 3456784.123, 0.0),
                    Vector3::new(x, 3456794.123, 0.0),
                )));
        }
        let before =
            crate::entities::dimension::DIMBREAK_CANDIDATES_TESTED.with(std::cell::Cell::get);
        automatic(&mut app, dimension);
        let after =
            crate::entities::dimension::DIMBREAK_CANDIDATES_TESTED.with(std::cell::Cell::get);
        assert_eq!(after - before, 1);
        assert_eq!(references(&app, dimension).len(), 1);
    }

    #[test]
    fn dimbreak_move_and_rotate_transform_references_and_undo_restores_them() {
        for command in ["MOVE 0,0 10,20", "ROTATE 512345.678,3456789.123 90"] {
            let (mut app, dimension) = fixture(1.0, 1, Some(0.125));
            crossing_line(&mut app);
            automatic(&mut app, dimension);
            let before = references(&app, dimension);
            assert_eq!(before.len(), 1);
            let i = app.active_tab;
            app.tabs[i].scene.select_entities(&[dimension]);
            succeeds(&mut app, |a| a.run_command_line(command));
            let after = references(&app, dimension);
            assert_eq!(after.len(), 1);
            // MOVE adds (10,20). A 90° rotation about the dimension origin
            // takes its crossing offset (100,0) to (0,100).
            let center = if command.starts_with("MOVE") {
                DVec3::new(512455.678, 3456809.123, 0.0)
            } else {
                DVec3::new(512345.678, 3456889.123, 0.0)
            };
            assert_gap(&after[0], center, 0.125);
            app.undo_steps(1);
            assert_eq!(references(&app, dimension), before);
        }
    }

    #[test]
    fn dimbreak_scale_mirror_and_redo_carry_break_references() {
        for command in [
            "SCALE 512345.678,3456789.123 50",
            "MIRROR 512345.678,3456789.123 512345.678,3456790.123 Y",
        ] {
            let (mut app, dimension) = fixture(1.0, 1, Some(0.125));
            crossing_line(&mut app);
            automatic(&mut app, dimension);
            let before = references(&app, dimension);
            let i = app.active_tab;
            app.tabs[i].scene.select_entities(&[dimension]);
            succeeds(&mut app, |a| a.run_command_line(command));
            let after = references(&app, dimension);
            assert_eq!(after.len(), 1);
            // SCALE: (100,0)*50=(5000,0), gap=.125*50=6.25.
            // MIRROR in the vertical line through the origin: (100,0)->(-100,0).
            let (center, length) = if command.starts_with("SCALE") {
                (DVec3::new(517345.678, 3456789.123, 0.0), 6.25)
            } else {
                (DVec3::new(512245.678, 3456789.123, 0.0), 0.125)
            };
            assert_gap(&after[0], center, length);
            app.undo_steps(1);
            assert_eq!(references(&app, dimension), before);
            app.redo_steps(1);
            assert_eq!(references(&app, dimension), after);
        }
    }

    #[test]
    fn dimbreak_crosses_a_line_in_an_insert() {
        use codec::entities::Insert;
        use codec::tables::BlockRecord;
        let (mut app, dimension) = fixture(1.0, 1, Some(0.125));
        let i = app.active_tab;
        let scene = &mut app.tabs[i].scene;
        let mut block = BlockRecord::new("DIMBREAK_CROSSING");
        block.handle = scene.document.allocate_handle();
        let owner = block.handle;
        scene.document.block_records.add(block).expect("block");
        let mut line = Line::from_points(
            Vector3::new(100.0, -5.0, 0.0),
            Vector3::new(100.0, 5.0, 0.0),
        );
        line.common.owner_handle = owner;
        scene
            .document
            .add_entity(EntityType::Line(line))
            .expect("member");
        scene.add_entity(EntityType::Insert(Insert::new(
            "DIMBREAK_CROSSING",
            Vector3::new(512345.678, 3456789.123, 0.0),
        )));
        automatic(&mut app, dimension);
        let breaks = references(&app, dimension);
        assert_eq!(breaks.len(), 1);
        assert_gap(&breaks[0], DVec3::new(512445.678, 3456789.123, 0.0), 0.125);
    }

    #[test]
    fn dimbreak_ignores_insert_contents_clipped_away() {
        use codec::entities::Insert;
        use codec::tables::BlockRecord;
        let (mut app, dimension) = fixture(1.0, 1, Some(0.125));
        let i = app.active_tab;
        let scene = &mut app.tabs[i].scene;
        let mut block = BlockRecord::new("DIMBREAK_CLIPPED");
        block.handle = scene.document.allocate_handle();
        let owner = block.handle;
        scene.document.block_records.add(block).expect("block");
        for x in [100.0, 300.0] {
            let mut line =
                Line::from_points(Vector3::new(x, -5.0, 0.0), Vector3::new(x, 5.0, 0.0));
            line.common.owner_handle = owner;
            scene
                .document
                .add_entity(EntityType::Line(line))
                .expect("member");
        }
        let insert = scene.add_entity(EntityType::Insert(Insert::new(
            "DIMBREAK_CLIPPED",
            Vector3::new(512345.678, 3456789.123, 0.0),
        )));
        // The clip keeps the line at x=100 and cuts the one at x=300 away.
        let (low, high) = ([512395.678, 3456769.123], [512495.678, 3456809.123]);
        let boundary = [low, [high[0], low[1]], high, [low[0], high[1]]];
        assert!(crate::scene::pick::xclip::set_insert_clip(
            &mut scene.document,
            insert,
            &boundary,
            false,
            (low, high),
        ));
        automatic(&mut app, dimension);
        let breaks = references(&app, dimension);
        assert_eq!(breaks.len(), 1);
        assert_gap(&breaks[0], DVec3::new(512445.678, 3456789.123, 0.0), 0.125);
    }

    #[test]
    fn dimbreak_breaks_at_the_plan_view_of_a_sloped_line_and_ignores_a_vertical_one() {
        let (mut app, dimension) = fixture(1.0, 1, Some(0.125));
        let i = app.active_tab;
        // Sloped: its plan view crosses the dimension line at x=+105.
        app.tabs[i].scene.add_entity(EntityType::Line(Line::from_points(
            Vector3::new(512450.678, 3456779.123, 0.0),
            Vector3::new(512450.678, 3456799.123, 40.0),
        )));
        // Vertical: a point in plan on the dimension line; it crosses nothing.
        app.tabs[i].scene.add_entity(EntityType::Line(Line::from_points(
            Vector3::new(512545.678, 3456789.123, 0.0),
            Vector3::new(512545.678, 3456789.123, 25.0),
        )));
        automatic(&mut app, dimension);
        let breaks = references(&app, dimension);
        assert_eq!(breaks.len(), 1);
        assert_gap(&breaks[0], DVec3::new(512450.678, 3456789.123, 0.0), 0.125);
        let messages = app.command_line.history_plain_text();
        assert!(!messages.contains("skipped"), "{messages}");
    }

    #[test]
    fn dimbreak_invalid_style_break_size_uses_the_default() {
        let (mut app, dimension) = fixture(1.0, 1, Some(-1.0));
        crossing_line(&mut app);
        automatic(&mut app, dimension);
        let breaks = references(&app, dimension);
        assert_eq!(breaks.len(), 1);
        assert!((breaks[0].first_point.x - breaks[0].second_point.x).abs() - 3.75 <= 1e-9);
        assert!((breaks[0].first_point.x - breaks[0].second_point.x).abs() - 3.75 >= -1e-9);
    }

    #[test]
    fn dimbreak_crosses_source_bulges_and_splines() {
        use codec::entities::{LwPolyline, LwVertex, Spline};
        use codec::types::Vector2;
        for spline in [false, true] {
            let (mut app, dimension) = fixture(1.0, 1, Some(0.125));
            let crossing = if spline {
                let mut spline = Spline::new();
                spline.degree = 2;
                spline.knots = vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0];
                // Quadratic Bezier: x=90+20t, y=-5+20t² relative to
                // the dimension origin. Its crossing is t=.5 -> (100,0).
                spline.control_points = vec![
                    Vector3::new(512435.678, 3456784.123, 0.0),
                    Vector3::new(512445.678, 3456784.123, 0.0),
                    Vector3::new(512455.678, 3456804.123, 0.0),
                ];
                EntityType::Spline(spline)
            } else {
                let mut polyline = LwPolyline::new();
                // Bulge 1 is a CCW semicircle from left to right, below
                // the centre. r=5, line 3 below centre -> x offsets +/-4.
                polyline.vertices = vec![
                    LwVertex::with_bulge(Vector2::new(512440.678, 3456792.123), 1.0),
                    LwVertex::new(Vector2::new(512450.678, 3456792.123)),
                ];
                EntityType::LwPolyline(polyline)
            };
            let i = app.active_tab;
            app.tabs[i].scene.add_entity(crossing);
            automatic(&mut app, dimension);
            let mut breaks = references(&app, dimension);
            breaks.sort_by(|a, b| a.first_point.x.total_cmp(&b.first_point.x));
            if spline {
                assert_eq!(breaks.len(), 1);
                assert_gap(&breaks[0], DVec3::new(512445.678, 3456789.123, 0.0), 0.125);
            } else {
                assert_eq!(breaks.len(), 2);
                assert_gap(&breaks[0], DVec3::new(512441.678, 3456789.123, 0.0), 0.125);
                assert_gap(&breaks[1], DVec3::new(512449.678, 3456789.123, 0.0), 0.125);
            }
        }
    }

    #[test]
    fn dimbreak_crosses_a_projected_3d_polyline() {
        use codec::entities::Polyline3D;
        let (mut app, dimension) = fixture(1.0, 1, Some(0.125));
        let i = app.active_tab;
        // The midpoint is at z=5; projection onto the dimension's XY
        // plane puts the break at z=0 and retains the exact x and y.
        app.tabs[i]
            .scene
            .add_entity(EntityType::Polyline3D(Polyline3D::from_points(vec![
                Vector3::new(512445.678, 3456784.123, 0.0),
                Vector3::new(512445.678, 3456794.123, 10.0),
            ])));
        automatic(&mut app, dimension);
        let breaks = references(&app, dimension);
        assert_eq!(breaks.len(), 1);
        assert_gap(&breaks[0], DVec3::new(512445.678, 3456789.123, 0.0), 0.125);
    }

    #[test]
    fn dimbreak_reports_an_unsupported_crossing_type() {
        use codec::entities::Helix;
        let (mut app, dimension) = fixture(1.0, 1, Some(0.125));
        let i = app.active_tab;
        let helix = app.tabs[i]
            .scene
            .add_entity(EntityType::Helix(Box::new(Helix::new())));
        start(&mut app, dimension);
        succeeds(&mut app, |a| {
            a.feed_command(StepInput::EntityPick(helix, DVec3::ZERO))
        });
        assert!(references(&app, dimension).is_empty());
        let messages = app.command_line.history_plain_text();
        assert!(
            messages.contains("DIMBREAK: 1 crossing objects skipped (unsupported type: HELIX)."),
            "{messages}"
        );
    }

    #[test]
    fn dimbreak_three_dimensions_share_one_dimension_pass_index() {
        let (mut app, dimension) = fixture(1.0, 1, Some(0.125));
        crossing_line(&mut app);
        let i = app.active_tab;
        let source = app.tabs[i]
            .scene
            .document
            .get_entity(dimension)
            .cloned()
            .expect("dimension");
        let mut dimensions = vec![dimension];
        for _ in 0..2 {
            let mut copy = source.clone();
            copy.common_mut().handle = Handle::NULL;
            dimensions.push(app.tabs[i].scene.add_entity(copy));
        }
        // Prepare the resident scene before measuring this command's pass.
        let _ = app.tabs[i].scene.hit_test_wires();
        succeeds(&mut app, |a| a.run_command_line("DIMBREAK"));
        succeeds(&mut app, |a| a.feed_active_cmd("M"));
        for handle in &dimensions {
            succeeds(&mut app, |a| {
                a.feed_command(StepInput::EntityPick(*handle, DVec3::ZERO))
            });
        }
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        let before = crate::entities::dimension::PASS_INDEX_BUILDS.with(std::cell::Cell::get);
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        let after = crate::entities::dimension::PASS_INDEX_BUILDS.with(std::cell::Cell::get);
        assert_eq!(after - before, 1);
        for handle in dimensions {
            assert_eq!(references(&app, handle).len(), 1);
        }
    }
}

/// A block definition as a block editor records it; see `capture_block_definition`.
type BlockDefinitionState = (
    Vec<codec::EntityType>,
    Vec<std::sync::Arc<codec::EntityType>>,
    Vec<(codec::Handle, Vec<codec::entities::AttributeEntity>)>,
);

impl OpenCADStudio {
    /// Align every selected object or complete group by one edge or center.
    fn align_selected_bounds(&mut self, i: usize, command: &str) {
        use crate::command::EntityTransform;
        use kernel::space::BoundsAlignment;
        use glam::DVec3;

        let (alignment, label) = match command {
            "ALIGNLEFT" => (BoundsAlignment::Left, "Align Left"),
            "ALIGNHCENTER" => (BoundsAlignment::HorizontalCenter, "Align Horizontal Centers"),
            "ALIGNRIGHT" => (BoundsAlignment::Right, "Align Right"),
            "ALIGNTOP" => (BoundsAlignment::Top, "Align Top"),
            "ALIGNVCENTER" => (BoundsAlignment::VerticalCenter, "Align Vertical Centers"),
            "ALIGNBOTTOM" => (BoundsAlignment::Bottom, "Align Bottom"),
            _ => return,
        };

        let mut handles: Vec<_> = self.tabs[i].scene.selected_handles_in_order();
        let skipped = self.retain_unlocked_targets(i, &mut handles);
        if handles.len() < 2 {
            // A locked skip has already been reported, and says why nothing moved.
            if skipped == 0 {
                self.command_line
                    .push_info(crate::t!("Select objects").as_ref());
            }
            return;
        }

        let bounds: Vec<_> = self.tabs[i]
            .scene
            .selected_object_units(&handles)
            .into_iter()
            .filter_map(|unit| {
                let mut min_x = f64::INFINITY;
                let mut min_y = f64::INFINITY;
                let mut max_x = f64::NEG_INFINITY;
                let mut max_y = f64::NEG_INFINITY;
                for handle in &unit {
                    let entity = self.tabs[i].scene.document.get_entity(*handle)?;
                    let bb = entity.as_entity().bounding_box();
                    min_x = min_x.min(bb.min.x);
                    min_y = min_y.min(bb.min.y);
                    max_x = max_x.max(bb.max.x);
                    max_y = max_y.max(bb.max.y);
                }
                let bounds = [min_x, min_y, max_x, max_y];
                bounds
                    .iter()
                    .all(|value| value.is_finite())
                    .then_some((unit, bounds))
            })
            .collect();
        if bounds.len() < 2 {
            return;
        }

        let extents: Vec<_> = bounds.iter().map(|(_, bounds)| *bounds).collect();
        let offsets = kernel::space::align_aabbs_2d(&extents, alignment)
            .expect("validated at least two finite bounds");
        let pending = self.begin_undo(i, label, handles.len(), true);
        for ((unit, _), [dx, dy]) in bounds.iter().zip(offsets) {
            self.tabs[i]
                .scene
                .transform_entities(unit, &EntityTransform::Translate(DVec3::new(dx, dy, 0.0)));
        }
        self.tabs[i].dirty = true;
        self.refresh_properties();
        if let Some(pending) = pending {
            self.commit_undo_delta(i, pending);
        }
        self.command_line.push_output(
            crate::tf!("{command}: aligned {} object(s).", bounds.len(); command = command)
                .as_ref(),
        );
    }

    /// Whether the close command `cmd` fits the REFEDIT session of tab `i`: ARRAYCLOSE
    /// closes an array source edit, REFCLOSE every other edit.
    fn refedit_close_matches(&self, i: usize, cmd: &str) -> bool {
        let array_session = self.tabs[i]
            .refedit_session
            .as_ref()
            .is_some_and(|session| session.array_insert.is_some());
        if cmd.starts_with("ARRAYCLOSE") {
            array_session
        } else {
            !array_session
        }
    }

    /// Opens a REFEDIT session on the block `block_name`, placed in the drawing by
    /// `forward` and brought back by `inverse`, for ARRAYEDIT's Source: every copy of
    /// the block's objects is in the working set, and ARRAYCLOSE writes them back.
    /// `array` names the array whose source is edited and whether the array's undo
    /// group is open for the session. Returns false, changing nothing, when the block
    /// cannot be edited.
    pub(crate) fn begin_refedit_session(
        &mut self,
        i: usize,
        block_name: &str,
        forward: codec::types::Transform,
        inverse: codec::types::Transform,
        array: Option<(codec::Handle, bool)>,
    ) -> bool {
        use codec::EntityType;

        let Some(record) = self.tabs[i].scene.document.block_records.get(block_name) else {
            self.command_line
                .push_error(crate::tf!("REFEDIT: block \"{}\" not found.", block_name).as_ref());
            return false;
        };
        let br_handle = record.handle;
        let members: Vec<(codec::Handle, EntityType)> = record
            .entity_handles
            .iter()
            .filter_map(|h| {
                let entity = self.tabs[i].scene.document.get_entity(*h)?;
                (!matches!(
                    entity,
                    EntityType::Block(_) | EntityType::BlockEnd(_) | EntityType::AttributeDefinition(_)
                ))
                .then(|| (*h, entity.clone()))
            })
            .collect();
        if members.is_empty() {
            self.command_line
                .push_error(crate::t!("REFEDIT: block is empty.").as_ref());
            return false;
        }
        // An array source has no reference INSERT: the working set is every copy.
        self.open_refedit_session(
            i,
            block_name,
            br_handle,
            members,
            forward,
            inverse,
            codec::Handle::NULL,
            true,
            array,
        );
        if array.is_some() {
            self.command_line
                .push_info(crate::t!("Enter ARRAYCLOSE to exit array editing state.").as_ref());
            self.tabs[i].active_cmd = None;
        } else {
            self.refedit_announce(i);
        }
        true
    }

    pub(super) fn dispatch_inquiry(&mut self, cmd: &str, i: usize) -> Option<Task<Message>> {
        match cmd {
            "3DORBIT" => {
                self.tabs[i].orbit_mode = true;
                self.clear_navigation_hover(i);
            }

            // ── Selection utilities ───────────────────────────────────────
            "SELECTALL" => {
                let count = self.tabs[i].scene.select_all_visible();
                self.command_line
                    .push_output(crate::tf!("SELECTALL: {} object(s) selected.", count).as_ref());
                self.refresh_properties();
            }

            "DESELECT" | "DESELALL" => {
                self.tabs[i].scene.deselect_all();
                self.command_line.push_output(crate::t!("Deselected.").as_ref());
                self.refresh_properties();
            }

            // SELECTSIMILAR asks for the objects to match (Select objects, SEttings).
            // Enter runs it again with them selected, and the objects matching them
            // on SELECTSIMILARMODE's properties join the set (AutoCAD prints nothing).
            "SELECTSIMILAR" | "SELSIM" => {
                if self.tabs[i].scene.selected.is_empty() {
                    use crate::modules::draw::select::SelectObjectsCommand;
                    let cmd = SelectObjectsCommand::similar_objects("SELECTSIMILAR");
                    self.command_line.push_info(&cmd.prompt());
                    self.tabs[i].active_cmd = Some(Box::new(cmd));
                } else {
                    self.tabs[i].scene.select_similar(self.selectsimilar_mode);
                    self.refresh_properties();
                }
            }

            // ADDSELECTED — draw a new object of the same type as the selected
            // one, inheriting its general properties. (#239)
            "ADDSELECTED" => {
                return Some(self.cmd_add_selected(i));
            }

            // QSELECT builds a selection set by object type / property; FILTER is
            // the same criteria-based selection.
            "QSELECT" | "FILTER" => {
                return Some(Task::done(Message::QSelectOpen));
            }

            // CAL / QUICKCALC <expression> — evaluate an arithmetic expression
            //   (+ - * /, parentheses, unary minus, decimals).
            "CAL" | "QUICKCALC" | "QC" => {
                use crate::command::ValuePromptCommand;
                let c = ValuePromptCommand::new("CAL", "CAL  expression  (e.g. (2+3)*4):");
                self.command_line.push_info(&c.prompt());
                self.tabs[self.active_tab].active_cmd = Some(Box::new(c));
            }
            cmd if cmd.starts_with("CAL ")
                || cmd.starts_with("QUICKCALC ")
                || cmd.starts_with("QC ") =>
            {
                let expr = cmd.splitn(2, char::is_whitespace).nth(1).unwrap_or("").trim();
                if expr.is_empty() {
                    self.command_line
                        .push_info(crate::t!("Usage: CAL <expression>   e.g. CAL (2+3)*4").as_ref());
                } else {
                    match arith_eval(expr) {
                        Ok(v) => self
                            .command_line
                            .push_output(crate::tf!("= {}", cal_result_text(v)).as_ref()),
                        Err(e) => self
                            .command_line
                            .push_error(crate::tf!("CAL: {e}", e = e).as_ref()),
                    }
                }
            }

            // ── LIST — entity info ────────────────────────────────────────
            "LIST" => {
                let selected: Vec<_> = self.tabs[i].scene.selected_entities();
                if selected.is_empty() {
                    // As AutoCAD: ask for the objects; Enter ends the set and
                    // LIST runs on it through the relaunch below.
                    let cmd = crate::modules::draw::select::SelectObjectsCommand::plain("LIST", "LIST");
                    self.command_line.push_info(&cmd.prompt());
                    self.tabs[i].active_cmd = Some(Box::new(cmd));
                } else {
                    let index = ListIndex::new(&self.tabs[i].scene.document);
                    let dropped_before = self.command_line.lines_left_out();
                    for (handle, _) in &selected {
                        if let Some(entity) = self.tabs[i].scene.document.get_entity(*handle) {
                            let block =
                                list_entity_output(&self.tabs[i].scene.document, &index, entity);
                            self.command_line.push_output(&block);
                        }
                    }
                    push_left_out_notice(&mut self.command_line, "LIST", dropped_before);
                }
            }

            // SELHANDLES — report the current selection for diagnostics: the
            // active space (Model / which paper layout), a per-type and
            // per-block breakdown, and the raw comma-separated hex handle list
            // (so what renders on screen can be compared against the file).
            "SELHANDLES" | "SELH" => {
                let scene = &self.tabs[i].scene;
                let selected = scene.selected_entities();
                if selected.is_empty() {
                    self.command_line
                        .push_error(crate::t!("SELHANDLES: no entities selected. Select entities first.").as_ref());
                } else {
                    use std::collections::BTreeMap;
                    let space = if scene.current_layout == "Model" {
                        crate::t!("Model space").into_owned()
                    } else {
                        crate::tf!("Paper space '{}'", scene.current_layout).into_owned()
                    };
                    let mut handles: Vec<u64> = Vec::with_capacity(selected.len());
                    let mut type_counts: BTreeMap<&'static str, usize> = BTreeMap::new();
                    let mut block_counts: BTreeMap<String, usize> = BTreeMap::new();
                    for (h, e) in &selected {
                        handles.push(h.value());
                        *type_counts
                            .entry(crate::entities::names::dxf_name(e))
                            .or_default() += 1;
                        if let codec::EntityType::Insert(ins) = e {
                            *block_counts
                                .entry(scene.document.display_block_name(ins))
                                .or_default() += 1;
                        }
                    }
                    handles.sort_unstable();
                    let types: Vec<String> =
                        type_counts.iter().map(|(t, n)| format!("{t}×{n}")).collect();
                    let list: Vec<String> = handles.iter().map(|h| format!("{:X}", h)).collect();
                    let mut msg = crate::tf!(
                        "SELHANDLES: {} selected in {}\n  Types: {}",
                        handles.len(),
                        space,
                        types.join(", ")
                    ).into_owned();
                    if !block_counts.is_empty() {
                        let blocks: Vec<String> =
                            block_counts.iter().map(|(b, n)| format!("{b}×{n}")).collect();
                        msg.push_str(&crate::tf!("\n  Blocks: {}", blocks.join(", ")).into_owned());
                    }
                    msg.push_str(&crate::tf!("\n  Handles: {}", list.join(",")).into_owned());
                    self.command_line.push_output(&msg);
                }
            }

            // DBLIST — list data for every entity in the drawing (LIST over the
            // whole database rather than the current selection).
            "DBLIST" => {
                // Format every entity first so the immutable document borrow is
                // released before writing to the command line.
                let index = ListIndex::new(&self.tabs[i].scene.document);
                let lines: Vec<String> = self.tabs[i]
                    .scene
                    .document
                    .entities()
                    .map(|entity| list_entity_output(&self.tabs[i].scene.document, &index, entity))
                    .collect();
                if lines.is_empty() {
                    self.command_line
                        .push_info(crate::t!("DBLIST: drawing has no entities.").as_ref());
                } else {
                    let count = lines.len();
                    let dropped_before = self.command_line.lines_left_out();
                    for l in lines {
                        self.command_line.push_output(&l);
                    }
                    self.command_line.push_output(
                        crate::tf!("DBLIST: {count} objects.", count = count).as_ref(),
                    );
                    push_left_out_notice(&mut self.command_line, "DBLIST", dropped_before);
                }
            }

            // ── Break / Join ─────────────────────────────────────────────────
            "JOIN" => {
                use crate::modules::draw::modify::join::JoinCommand;
                // Pickfirst: with objects already selected, join them right
                // away instead of asking for a selection again.
                let selected: Vec<codec::Handle> =
                    self.tabs[i].scene.selected.iter().copied().collect();
                if selected.len() >= 2 {
                    let task =
                        self.apply_cmd_result(crate::command::CmdResult::JoinEntities(selected));
                    return Some(task);
                }
                let mut cmd = JoinCommand::new();
                if let Some(handle) = selected.first() {
                    if let Some(entity) = self.tabs[i].scene.document.get_entity(*handle).cloned() { cmd = cmd.with_source(*handle, entity); }
                }
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            "BREAK" => {
                use crate::modules::draw::modify::break_cmd::BreakInteractiveCommand;
                // One preselected object is the target: BREAK goes straight to
                // the first break point. Two or more ask for one object as before.
                let selected = self.tabs[i].scene.selected_entities();
                // A locked-layer object is refused and BREAK asks for an object.
                let mut refused = None;
                let cmd = match selected.as_slice() {
                    [(handle, _)] if self.tabs[i].scene.is_layer_locked(*handle) => {
                        refused = Some(*handle);
                        BreakInteractiveCommand::new()
                    }
                    [(handle, entity)] => {
                        match BreakInteractiveCommand::new().with_preselection(*handle, entity) {
                            Ok(cmd) => cmd,
                            Err(message) => {
                                self.command_line.push_error(&message);
                                BreakInteractiveCommand::new()
                            }
                        }
                    }
                    _ => BreakInteractiveCommand::new(),
                };
                if let Some(handle) = refused {
                    self.reject_locked_edit(i, handle);
                }
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            "BREAKATPOINT" => {
                use crate::modules::draw::modify::break_cmd::BreakAtPointCommand;
                let cmd = BreakAtPointCommand::new();
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            "PEDIT" => {
                use crate::modules::draw::modify::pedit::{PeditCommand, PeditTarget};
                let info: rustc_hash::FxHashMap<_, _> = self.tabs[i]
                    .scene
                    .document
                    .entities()
                    .filter_map(|e| {
                        let h = e.common().handle.value();
                        match e {
                            codec::EntityType::LwPolyline(_)
                            | codec::EntityType::Polyline2D(_)
                            | codec::EntityType::Polyline3D(_) => Some((
                                h,
                                PeditTarget {
                                    is_poly: true,
                                    convertible: false,
                                    mesh_size: None,
                                    mesh_closed: None,
                                },
                            )),
                            codec::EntityType::Line(_) | codec::EntityType::Arc(_) => {
                                Some((
                                    h,
                                    PeditTarget {
                                        is_poly: false,
                                        convertible: true,
                                        mesh_size: None,
                                        mesh_closed: None,
                                    },
                                ))
                            }
                            // A spline is offered for conversion to its
                            // control polygon (DECURVE), when it lies in a plane.
                            codec::EntityType::Spline(spline)
                                if crate::modules::draw::modify::spline_ops::spline_plane(spline)
                                    .is_some() =>
                            {
                                Some((
                                    h,
                                    PeditTarget {
                                        is_poly: false,
                                        convertible: true,
                                        mesh_size: None,
                                        mesh_closed: None,
                                    },
                                ))
                            }
                            codec::EntityType::PolygonMesh(mesh) => Some((
                                h,
                                PeditTarget {
                                    is_poly: true,
                                    convertible: false,
                                    mesh_size: Some((
                                        mesh.m_vertex_count.max(0) as usize,
                                        mesh.n_vertex_count.max(0) as usize,
                                    )),
                                    mesh_closed: Some((mesh.is_closed_m(), mesh.is_closed_n())),
                                },
                            )),
                            _ => None,
                        }
                    })
                    .collect();
                // Pickfirst: an already-selected polyline (or line/arc, via
                // the convert prompt) skips the select step.
                let preselected: Vec<codec::Handle> =
                    self.tabs[i].scene.selected.iter().copied().collect();
                let sources: Vec<_> = preselected
                    .iter()
                    .filter(|handle| info.contains_key(&handle.value()))
                    .filter_map(|handle| self.tabs[i].scene.document.get_entity(*handle))
                    .cloned()
                    .collect();
                let header = &self.tabs[i].scene.document.header;
                let cmd_obj = PeditCommand::new(
                    info,
                    header.surface_type,
                    header.surface_u_density,
                    header.surface_v_density,
                )
                .with_entities(sources)
                .with_spline_settings(header.spline_type, header.spline_segments)
                .with_preselection(&preselected);
                self.command_line.push_info(&cmd_obj.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd_obj));
            }

            "MLEDIT" => {
                use crate::modules::draw::modify::mledit::{
                    MlineEditCommand, MlineEditTarget,
                };
                let document = &self.tabs[i].scene.document;
                let is_beam = |entity: &codec::EntityType| {
                    matches!(entity, codec::EntityType::MLine(_))
                        && matches!(
                            crate::structural::record::StructRecord::from_xdata(
                                &entity.common().extended_data
                            ),
                            Ok(Some(crate::structural::record::StructRecord::Object(
                                crate::structural::record::StructKind::Beam { .. }
                            )))
                        )
                };
                // A TYREX beam's lines are cut at column and beam faces by the
                // structure, and recut when they change; MLEDIT leaves them.
                let beams = document.entities().any(is_beam);
                let targets = document
                    .entities()
                    .filter_map(|entity| {
                        let codec::EntityType::MLine(mline) = entity else {
                            return None;
                        };
                        if is_beam(entity) {
                            return None;
                        }
                        let style = crate::entities::mline::resolved_mline_style(mline, document)
                            .cloned()
                            .unwrap_or_else(codec::objects::MLineStyle::standard);
                        Some((
                            entity.common().handle.value(),
                            MlineEditTarget {
                                entity: mline.clone(),
                                style,
                            },
                        ))
                    })
                    .collect();
                let command = MlineEditCommand::new(targets);
                if beams {
                    self.command_line.push_info(&crate::t!(
                        "Beams are cut at column and beam faces by the structure; MLEDIT does not edit them."
                    ));
                }
                self.command_line.push_info(&command.prompt());
                self.tabs[i].active_cmd = Some(Box::new(command));
            }

            "SPLINEDIT" => {
                use crate::modules::draw::modify::splinedit::SplineditCommand;
                let mut cmd_obj = SplineditCommand::new().with_delete_source(self.delete_objects != 0);
                let selected: Vec<_> = self.tabs[i].scene.selected.iter().copied().collect();
                if let [handle] = selected.as_slice() {
                    if let Some(entity @ codec::EntityType::Spline(_)) =
                        self.tabs[i].scene.document.get_entity(*handle).cloned()
                    {
                        if self.reject_locked_edit(i, *handle) { return Some(Task::none()); }
                        cmd_obj.inject_picked_entity(entity);
                        cmd_obj.on_entity_pick(*handle, glam::DVec3::ZERO);
                    }
                }
                self.command_line.push_info(&cmd_obj.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd_obj));
            }

            // Bare ATTEDIT (and the ATE alias) open the classic Edit Attributes
            // dialog; EATTEDIT opens the enhanced attribute editor. If a single
            // block with attributes is already selected the dialog opens on that
            // block; otherwise the pick command runs and the dialog opens once a
            // block is chosen (see `command_driver`).
            "ATTEDIT" => {
                self.open_attedit_dialog(false);
            }
            "EATTEDIT" => {
                self.open_attedit_dialog(true);
            }

            // ── REFEDIT — in-place block editing ─────────────────────────────
            "REFEDIT" => {
                use crate::modules::draw::modify::refedit::RefEditPickCommand;
                // If a session is already active, tell the user.
                if self.tabs[i].refedit_session.is_some() {
                    self.command_line
                        .push_error(crate::t!("REFEDIT: a session is already active. Use REFCLOSE first.").as_ref());
                } else {
                    // Check if a single INSERT is already selected.
                    let selected: Vec<_> =
                        self.tabs[i].scene.selected_entities().into_iter().collect();
                    if selected.len() == 1 {
                        if let Some(codec::EntityType::Insert(_)) =
                            selected.first().map(|(_, e)| e)
                        {
                            let handle = selected[0].0;
                            // The reference is chosen: the nesting level is asked next.
                            let pt = match self.tabs[i].scene.document.get_entity(handle) {
                                Some(codec::EntityType::Insert(ins)) => glam::DVec3::new(
                                    ins.insert_point.x,
                                    ins.insert_point.y,
                                    ins.insert_point.z,
                                ),
                                _ => glam::DVec3::ZERO,
                            };
                            // The dispatch's task is returned, not dropped: it carries the
                            // command line's focus for the nesting prompt.
                            return Some(self.dispatch_command(&format!(
                                "REFEDIT_REFERENCE:{}",
                                crate::modules::draw::modify::refedit::encode_pick(handle, pt)
                            )));
                        }
                    }
                    let cmd_obj = RefEditPickCommand::new();
                    self.command_line.push_info(&cmd_obj.prompt());
                    self.tabs[i].active_cmd = Some(Box::new(cmd_obj));
                }
            }

            "BEDIT" => {
                use crate::modules::draw::modify::block_edit::BlockEditPickCommand;
                if self.tabs[i].refedit_session.is_some() {
                    self.command_line
                        .push_error(crate::t!("BEDIT: finish the active REFEDIT (REFCLOSE) first.").as_ref());
                } else {
                    // Jump straight to begin when a single INSERT is preselected.
                    let selected: Vec<_> =
                        self.tabs[i].scene.selected_entities().into_iter().collect();
                    if selected.len() == 1 {
                        if let Some(codec::EntityType::Insert(_)) =
                            selected.first().map(|(_, e)| e)
                        {
                            let handle = selected[0].0;
                            // The dispatch's task is returned, not dropped: when this block
                            // already has an editor open, the task switches to that editor.
                            return Some(
                                self.dispatch_command(&format!("BEDIT_BEGIN:{}", handle.value())),
                            );
                        }
                    }
                    let cmd_obj = BlockEditPickCommand::new();
                    self.command_line.push_info(&cmd_obj.prompt());
                    self.tabs[i].active_cmd = Some(Box::new(cmd_obj));
                }
            }

            cmd if cmd.starts_with("BEDIT_BEGIN:") => {
                use crate::modules::draw::modify::block_edit::BlockEditSession;
                use codec::Handle;

                let handle_u64: u64 = cmd["BEDIT_BEGIN:".len()..].parse().unwrap_or(0);
                let insert_handle = Handle::new(handle_u64);
                if self.reject_locked_edit(i, insert_handle) {
                    return Some(Task::none());
                }

                let block_name = match self.tabs[i].scene.document.get_entity(insert_handle) {
                    Some(codec::EntityType::Insert(ins)) => ins.block_name.clone(),
                    _ => {
                        self.command_line
                            .push_error(crate::t!("BEDIT: selected object is not a block reference.").as_ref());
                        return Some(Task::none());
                    }
                };

                // Resolve the block record; reject external references (xrefs).
                let (br_handle, is_xref) = match self.tabs[i]
                    .scene
                    .document
                    .block_records
                    .get(&block_name)
                {
                    Some(br) => (br.handle, br.flags.is_xref),
                    None => {
                        self.command_line.push_error(crate::tf!(
                            "BEDIT: block \"{}\" not found.",
                            block_name
                        ).as_ref());
                        return Some(Task::none());
                    }
                };
                if is_xref {
                    self.command_line
                        .push_error(crate::t!("BEDIT: cannot edit an external reference (xref).").as_ref());
                    return Some(Task::none());
                }
                if self.tabs[i]
                    .block_edits
                    .iter()
                    .any(|session| session.br_handle == br_handle)
                {
                    self.tabs[i].active_cmd = None;
                    return Some(Task::done(Message::BlockEditSwitch(
                        block_name.clone(),
                    )));
                }

                // Snapshot the complete block definition so Discard can restore
                // structural markers, ATTDEFs and geometry with exact handles.
                let (snapshot, dependent_snapshot, reference_attributes) =
                    self.capture_block_definition(i, &block_name, br_handle);

                self.push_undo_snapshot(i, "BEDIT");

                // Capture the camera before the editor reframes it, so leaving
                // the block editor returns the view exactly where it was (#425).
                let current_camera = self.tabs[i].scene.camera.borrow().clone();
                let current_ucs = self.tabs[i].active_ucs.clone();
                let (return_layout, return_block, return_camera) =
                    if let Some(parent_index) = self.tabs[i].active_block_edit {
                        let parent = &mut self.tabs[i].block_edits[parent_index];
                        parent.editor_camera = current_camera.clone();
                        parent.editor_ucs = current_ucs;
                        (
                            parent.return_layout.clone(),
                            Some(parent.block_name.clone()),
                            parent.return_camera.clone(),
                        )
                    } else {
                        self.tabs[i].scene.sync_camera_to_document();
                        (
                            self.tabs[i].scene.current_layout.clone(),
                            None,
                            current_camera.clone(),
                        )
                    };
                // A block editor renders in model style; switch to Model first so
                // the paper-space code paths stay off, then scope to the block.
                if self.tabs[i].scene.current_layout != "Model" {
                    self.tabs[i].scene.set_current_layout("Model".to_string());
                }
                self.tabs[i].scene.block_edit_block = Some(br_handle);
                // A block this version authors continues from its saved draft; any other
                // dynamic block stays refused for authoring (see `author_target`).
                let loaded = crate::app::dynamic_author::load_draft(&self.tabs[i].scene.document, br_handle)
                    .ok()
                    .flatten()
                    .unwrap_or_default();
                self.tabs[i].block_edits.push(BlockEditSession {
                    block_name: block_name.clone(),
                    br_handle,
                    return_layout,
                    return_block,
                    snapshot,
                    dependent_snapshot,
                    reference_attributes,
                    return_camera,
                    editor_camera: current_camera,
                    editor_ucs: None,
                    dynamic: loaded.clone(),
                    dynamic_saved: loaded,
                });
                self.tabs[i].active_block_edit = Some(self.tabs[i].block_edits.len() - 1);
                self.refresh_block_overlay(i, None);
                // Every BEDIT tab owns an isolated local UCS. Never inherit or
                // overwrite the drawing's model-space UCS.
                self.tabs[i].refresh_active_ucs();

                self.tabs[i].scene.deselect_all();
                // The first click of a double-click selects the model-space
                // INSERT and populates the cached grip overlay. Clearing only
                // Scene::selected leaves that INSERT's grips active inside the
                // block editor, where dragging one moves the outer reference
                // instead of block-local geometry (#517).
                self.tabs[i].active_grip = None;
                self.grip_hover = None;
                self.grip_popup = None;
                self.visibility_popup = None;
                // Entering BEDIT changes which block is assembled, not the
                // cached geometry of that block's entities.
                self.tabs[i].scene.bump_geometry_no_blocks();
                // Frame the camera on the block's own geometry (block-local, near
                // origin) — fit_all() goes through current_layout_block_handle so
                // it already scopes to the edited block. Without this the view
                // stays wherever model/paper space was. (#261)
                self.tabs[i].scene.fit_all();
                let editor_camera = self.tabs[i].scene.camera.borrow().clone();
                if let Some(session) = self.tabs[i].active_block_edit_session_mut() {
                    session.editor_camera = editor_camera;
                }
                self.tabs[i].last_synced_camera_gen = self.tabs[i].scene.camera_generation;
                self.refresh_properties();
                self.tabs[i].active_cmd = None;
                self.tabs[i].dirty = true;
                self.command_line.push_info(crate::tf!(
                    "BEDIT: Editing block \"{}\". Use Save Block or Discard to finish.",
                    block_name
                ).as_ref());
            }

            "BEDIT_SAVE" => {
                // Save Block writes the authored dynamic objects before leaving.
                if let Some(index) = self.tabs[i]
                    .active_block_edit
                    .filter(|index| *index < self.tabs[i].block_edits.len())
                {
                    if let Err(message) = self.author_save_block(i, index) {
                        self.command_line.push_error(message.as_ref());
                        return Some(Task::none());
                    }
                }
                let session = match self.tabs[i].active_block_edit.take() {
                    Some(index) if index < self.tabs[i].block_edits.len() => {
                        self.tabs[i].block_edits.remove(index)
                    }
                    None => {
                        self.command_line
                            .push_error(crate::t!("BEDIT_SAVE: no block editor is open.").as_ref());
                        return Some(Task::none());
                    }
                    Some(_) => {
                        self.command_line
                            .push_error(crate::t!("BEDIT_SAVE: invalid block editor state.").as_ref());
                        return Some(Task::none());
                    }
                };
                // Edits are live on the block record — just leave the block space.
                self.restore_after_block_edit_close(
                    i,
                    session.return_block.as_deref(),
                    &session.return_layout,
                    &session.return_camera,
                );
                self.tabs[i].dirty = true;
                self.command_line.push_output(crate::tf!(
                    "BEDIT: Block \"{}\" saved. All references updated.",
                    session.block_name
                ).as_ref());
            }

            "BEDIT_DISCARD" => {
                let session = match self.tabs[i].active_block_edit.take() {
                    Some(index) if index < self.tabs[i].block_edits.len() => {
                        self.tabs[i].block_edits.remove(index)
                    }
                    None => {
                        self.command_line
                            .push_error(crate::t!("BEDIT_DISCARD: no block editor is open.").as_ref());
                        return Some(Task::none());
                    }
                    Some(_) => {
                        self.command_line
                            .push_error(crate::t!("BEDIT_DISCARD: invalid block editor state.").as_ref());
                        return Some(Task::none());
                    }
                };
                // Restore the block definition to its on-entry snapshot: remove the
                // block's current entities, then re-add the snapshot ones (mirrors
                // the REFCLOSE_SAVE write-back).
                let old_handles: Vec<_> = match self.tabs[i]
                    .scene
                    .document
                    .block_records
                    .get(&session.block_name)
                {
                    Some(br) => br.entity_handles.clone(),
                    None => vec![],
                };
                for h in &old_handles {
                    self.tabs[i].scene.document.remove_entity(*h);
                }
                if let Some(br) = self.tabs[i]
                    .scene
                    .document
                    .block_records
                    .get_mut(&session.block_name)
                {
                    br.entity_handles.clear();
                }
                let block_name = session.block_name.clone();
                let return_block = session.return_block.clone();
                let return_layout = session.return_layout.clone();
                let return_camera = session.return_camera.clone();
                for mut entity in session.snapshot {
                    // Preserve the original handle so ATTDEF references and
                    // other handle-based relationships survive Discard.
                    entity.common_mut().owner_handle = session.br_handle;
                    let _ = self.tabs[i].scene.document.add_entity(entity);
                }
                for (handle, attributes) in session.reference_attributes {
                    if let Some(codec::EntityType::Insert(reference)) =
                        self.tabs[i].scene.document.get_entity_mut(handle)
                    {
                        reference.attributes = attributes;
                    }
                }
                for entity in session.dependent_snapshot {
                    let handle = entity.common().handle;
                    let _ = self.tabs[i]
                        .scene
                        .document
                        .replace_entity_arc(handle, entity);
                }
                self.restore_after_block_edit_close(
                    i,
                    return_block.as_deref(),
                    &return_layout,
                    &return_camera,
                );
                self.tabs[i].dirty = true;
                self.command_line.push_output(crate::tf!(
                    "BEDIT: Block \"{}\" edit discarded.",
                    block_name
                ).as_ref());
            }

            "BPARAMETER" | "BACTION" | "BVSTATE" | "BVHIDE" | "BVSHOW" | "BSAVEAS" => {
                use crate::modules::draw::modify::block_author::{BlockAuthorCommand, Flow};
                let Some(index) = self.tabs[i]
                    .active_block_edit
                    .filter(|index| *index < self.tabs[i].block_edits.len())
                else {
                    self.command_line
                        .push_error(&format!("{cmd}: open a block with BEDIT first."));
                    return Some(Task::none());
                };
                // The parameters BACTION can pick: name, kind and the two points each runs between.
                use crate::modules::draw::modify::block_author::{ParameterKind, ParameterPick};
                let dv = |v: codec::types::Vector3| glam::DVec3::new(v.x, v.y, v.z);
                let draft = &self.tabs[i].block_edits[index].dynamic;
                let names: Vec<ParameterPick> = draft
                    .linear
                    .iter()
                    .map(|p| ParameterPick {
                        name: p.name.clone(),
                        kind: ParameterKind::Linear,
                        base: dv(p.base),
                        end: dv(p.end),
                    })
                    .chain(draft.flips.iter().map(|p| ParameterPick {
                        name: p.name.clone(),
                        kind: ParameterKind::Flip,
                        base: dv(p.base),
                        end: dv(p.end),
                    }))
                    .chain(draft.rotations.iter().map(|p| ParameterPick {
                        name: p.name.clone(),
                        kind: ParameterKind::Rotation,
                        base: dv(p.base),
                        end: dv(p.angle_point),
                    }))
                    .chain(draft.points.iter().map(|p| ParameterPick {
                        name: p.name.clone(),
                        kind: ParameterKind::Point,
                        base: dv(p.location),
                        end: dv(p.location),
                    }))
                    .chain(draft.lookups.iter().map(|p| ParameterPick {
                        name: p.name.clone(),
                        kind: ParameterKind::Lookup,
                        base: dv(p.location),
                        end: dv(p.location),
                    }))
                    .chain(draft.xy.iter().map(|p| ParameterPick {
                        name: p.parameter.parameter.element.name.clone(),
                        kind: ParameterKind::XY,
                        base: dv(p.parameter.definition_base_point),
                        end: dv(p.parameter.definition_end_point),
                    }))
                    .chain(draft.polar.iter().map(|p| ParameterPick {
                        name: p.parameter.parameter.element.name.clone(),
                        kind: ParameterKind::Polar,
                        base: dv(p.parameter.definition_base_point),
                        end: dv(p.parameter.definition_end_point),
                    }))
                    .chain(draft.alignments.iter().map(|p| ParameterPick {
                        name: p.parameter.parameter.element.name.clone(),
                        kind: ParameterKind::Alignment,
                        base: dv(p.parameter.definition_base_point),
                        end: dv(p.parameter.definition_end_point),
                    }))
                    .chain(draft.base_points.iter().map(|p| ParameterPick {
                        name: p.parameter.parameter.element.name.clone(),
                        kind: ParameterKind::BasePoint,
                        base: dv(p.parameter.definition_point),
                        end: dv(p.parameter.definition_point),
                    }))
                    .collect();
                let lookup_inputs = draft.lookup_inputs();
                let flow = match cmd {
                    "BPARAMETER" => Flow::Parameter,
                    "BACTION" => Flow::Action,
                    "BVSTATE" => Flow::States,
                    "BVHIDE" => Flow::Visibility { visible: false },
                    "BVSHOW" => Flow::Visibility { visible: true },
                    _ => Flow::SaveAs,
                };
                if flow == Flow::Action && names.is_empty() {
                    self.command_line
                        .push_error("BACTION: this block has no parameter yet.");
                    return Some(Task::none());
                }
                if flow == Flow::States {
                    // AutoCAD names the current state before its option prompt.
                    let current = self.tabs[i].block_edits[index]
                        .dynamic
                        .visibility
                        .as_ref()
                        .and_then(|vis| vis.states.get(vis.current).map(|s| s.name.clone()));
                    let Some(name) = current else {
                        self.command_line
                            .push_error("-BVSTATE: this block has no visibility state yet.");
                        return Some(Task::none());
                    };
                    self.command_line
                        .push_info(&format!("Current visibility state: {name}"));
                }
                let command =
                    BlockAuthorCommand::new(flow, names).with_lookup_inputs(lookup_inputs);
                self.command_line.push_info(&command.prompt());
                self.tabs[i].active_cmd = Some(Box::new(command));
            }

            cmd if cmd.starts_with("BAUTHOR") && cmd["BAUTHOR".len()..].trim_start().starts_with('{') => {
                use crate::modules::draw::modify::block_author::{AuthorRequest, BlockAuthorCommand};
                match serde_json::from_str::<AuthorRequest>(cmd["BAUTHOR".len()..].trim()) {
                    Ok(request) => {
                        let retry = if self.continuing_command {
                            BlockAuthorCommand::retry(&request)
                        } else {
                            None
                        };
                        match self.apply_author_request(i, request) {
                            Ok(message) => self.command_line.push_output(&message),
                            Err(message) => {
                                self.command_line.push_error(&message);
                                if let Some(command) = retry {
                                    self.command_line.push_info(&command.prompt());
                                    self.tabs[i].active_cmd = Some(Box::new(command));
                                }
                            }
                        }
                    }
                    Err(error) => self.command_line.push_error(&format!("BAUTHOR: {error}")),
                }
            }

            "BSAVE" => {
                let Some(index) = self.tabs[i]
                    .active_block_edit
                    .filter(|index| *index < self.tabs[i].block_edits.len())
                else {
                    self.command_line
                        .push_error(crate::t!("BSAVE: no block editor is open.").as_ref());
                    return Some(Task::none());
                };
                let (block_name, br_handle) = {
                    let session = &self.tabs[i].block_edits[index];
                    (session.block_name.clone(), session.br_handle)
                };
                // The editor stays open. Saving writes the authored dynamic objects
                // and makes the current definition the state Discard returns to.
                if let Err(message) = self.author_save_block(i, index) {
                    self.command_line.push_error(message.as_ref());
                    return Some(Task::none());
                }
                let (snapshot, dependent_snapshot, reference_attributes) =
                    self.capture_block_definition(i, &block_name, br_handle);
                let session = &mut self.tabs[i].block_edits[index];
                session.snapshot = snapshot;
                session.dependent_snapshot = dependent_snapshot;
                session.reference_attributes = reference_attributes;
                self.tabs[i].dirty = true;
                self.command_line.push_output(
                    crate::tf!("BSAVE: Block \"{}\" saved.", block_name).as_ref(),
                );
            }

            "BTESTBLOCK" => match self.open_block_test(i) {
                Ok(_) => self.command_line.push_output(
                    "BTESTBLOCK: test block opened; BCLOSE returns to the Block Editor.",
                ),
                Err(message) => self.command_line.push_error(&message),
            },

            "BCLOSE" if self.tabs[i].block_test.is_some() => {
                let message = self.close_block_test(i);
                self.command_line.push_output(&message);
            }

            "BCLOSE" => {
                let Some(index) = self.tabs[i]
                    .active_block_edit
                    .filter(|index| *index < self.tabs[i].block_edits.len())
                else {
                    self.command_line
                        .push_error(crate::t!("BCLOSE: no block editor is open.").as_ref());
                    return Some(Task::none());
                };
                let block_name = self.tabs[i].block_edits[index].block_name.clone();
                if self.block_edit_has_unsaved_changes(i, index) {
                    // Unsaved edits: AutoCAD asks Save, Discard or Cancel. The choice is
                    // the Block Editor close dialog; Esc and Cancel keep the editor open.
                    self.active_modal = Some(crate::app::ModalKind::BlockEditClose);
                    return Some(Task::none());
                }
                let session = self.tabs[i].block_edits.remove(index);
                self.tabs[i].active_block_edit = None;
                self.restore_after_block_edit_close(
                    i,
                    session.return_block.as_deref(),
                    &session.return_layout,
                    &session.return_camera,
                );
                self.command_line
                    .push_output(crate::tf!("BCLOSE: Block \"{}\" closed.", block_name).as_ref());
            }

            // The reference is picked: it is checked, then the nesting level is asked.
            cmd if cmd.starts_with("REFEDIT_REFERENCE:") => {
                use crate::modules::draw::modify::refedit::{decode_pick, RefEditNestingCommand};
                let Some((reference, pt, _)) = decode_pick(&cmd["REFEDIT_REFERENCE:".len()..])
                else {
                    return Some(Task::none());
                };
                match self.refedit_reference_check(i, reference) {
                    Ok(()) => {
                        let cmd_obj = RefEditNestingCommand {
                            reference,
                            pt,
                            level: 0,
                        };
                        self.command_line.push_info(&cmd_obj.prompt());
                        self.tabs[i].active_cmd = Some(Box::new(cmd_obj));
                    }
                    Err(message) => {
                        if !message.is_empty() {
                            self.command_line.push_error(&message);
                        }
                        self.refedit_ask_reference(i);
                    }
                }
            }
            "REFEDIT_NOT_FOUND" => {
                self.command_line
                    .push_error(crate::t!("Reference not found.").as_ref());
                self.refedit_ask_reference(i);
            }
            // Next steps to the next nested reference under the pick; with none left,
            // Next accepts the level it is on.
            cmd if cmd.starts_with("REFEDIT_NEXT:") => {
                use crate::modules::draw::modify::refedit::{
                    decode_pick, encode_pick, reference_chain, RefEditNestingCommand,
                };
                let Some((reference, pt, level)) = decode_pick(&cmd["REFEDIT_NEXT:".len()..])
                else {
                    return Some(Task::none());
                };
                let level = level.unwrap_or(0);
                let chain = reference_chain(&self.tabs[i].scene, reference, pt);
                if level + 1 < chain.len() {
                    let cmd_obj = RefEditNestingCommand {
                        reference,
                        pt,
                        level: level + 1,
                    };
                    self.command_line.push_info(&cmd_obj.prompt());
                    self.tabs[i].active_cmd = Some(Box::new(cmd_obj));
                } else {
                    // Ignoring the task is correct: it is the command line focus, which the
                    // dispatch below returns again for the command this opens.
                    let _ = self.dispatch_command(&format!(
                        "REFEDIT_OPEN:{}:{level}",
                        encode_pick(reference, pt)
                    ));
                }
            }
            // Ok: the level is open; the selection method is asked next.
            cmd if cmd.starts_with("REFEDIT_OPEN:") => {
                use crate::modules::draw::modify::refedit::{decode_pick, RefEditMethodCommand};
                let Some((reference, pt, level)) = decode_pick(&cmd["REFEDIT_OPEN:".len()..])
                else {
                    return Some(Task::none());
                };
                match self.refedit_begin_session(i, reference, pt, level.unwrap_or(0), false) {
                    Ok(()) => {
                        let cmd_obj = RefEditMethodCommand;
                        self.command_line.push_info(&cmd_obj.prompt());
                        self.tabs[i].active_cmd = Some(Box::new(cmd_obj));
                    }
                    Err(message) => {
                        if !message.is_empty() {
                            self.command_line.push_error(&message);
                        }
                    }
                }
            }
            cmd if cmd.starts_with("REFEDIT_METHOD ") => {
                if cmd["REFEDIT_METHOD ".len()..].trim() == "ALL" {
                    if let Some(session) = self.tabs[i].refedit_session.as_mut() {
                        session.outside.clear();
                    }
                    self.refedit_sync(i);
                    self.refedit_ask_attdefs(i);
                } else {
                    self.refedit_ask_nested(i);
                }
            }
            cmd if cmd.starts_with("REFEDIT_NESTED_PICK ") => {
                if let Ok(value) = cmd["REFEDIT_NESTED_PICK ".len()..].trim().parse::<u64>() {
                    self.refedit_nested_pick(i, codec::Handle::new(value));
                }
                self.refedit_ask_nested(i);
            }
            "REFEDIT_NESTED_DONE" => {
                self.refedit_nested_done(i);
                self.refedit_ask_attdefs(i);
            }
            cmd if cmd.starts_with("REFEDIT_ATTDEFS ") => {
                let yes = cmd["REFEDIT_ATTDEFS ".len()..].trim() == "YES";
                self.refedit_finish_setup(i, yes);
            }
            // REFEDIT_BEGIN:<handle> edits the whole block at once, with no prompts (double-click and scripts).
            cmd if cmd.starts_with("REFEDIT_BEGIN:") => {
                let Ok(value) = cmd["REFEDIT_BEGIN:".len()..].trim().parse::<u64>() else {
                    return Some(Task::none());
                };
                let reference = codec::Handle::new(value);
                match self.refedit_begin_session(i, reference, glam::DVec3::ZERO, 0, true) {
                    Ok(()) => {
                        self.refedit_finish_setup(i, false);
                    }
                    Err(message) => {
                        if !message.is_empty() {
                            self.command_line.push_error(&message);
                        }
                    }
                }
            }

            "REFSET" => {
                use crate::modules::draw::modify::refedit::RefSetModeCommand;
                if self.tabs[i].refedit_session.is_none() {
                    self.command_line
                        .push_error(crate::t!("REFSET: no REFEDIT session active.").as_ref());
                } else {
                    self.command_line.push_info(
                        crate::t!(
                            "Transfer objects between the RefEdit working set and host drawing..."
                        )
                        .as_ref(),
                    );
                    let cmd_obj = RefSetModeCommand;
                    self.command_line.push_info(&cmd_obj.prompt());
                    self.tabs[i].active_cmd = Some(Box::new(cmd_obj));
                }
            }
            cmd if cmd.starts_with("REFSET_MODE ") => {
                let add = cmd["REFSET_MODE ".len()..].trim() != "REMOVE";
                self.refset_ask_objects(i, add);
            }
            cmd if cmd.starts_with("REFSET_PICK ") => {
                let mut parts = cmd["REFSET_PICK ".len()..].split_whitespace();
                let add = parts.next() != Some("REMOVE");
                if let Some(value) = parts.next().and_then(|text| text.parse::<u64>().ok()) {
                    self.refset_pick(i, add, codec::Handle::new(value));
                }
                self.refset_ask_objects(i, add);
            }

            // REFCLOSE closes a block edit and ARRAYCLOSE an array source edit; each
            // refuses the other's session.
            "REFCLOSE" | "REFCLOSE_SAVE" | "REFCLOSE_DISCARD" | "ARRAYCLOSE"
            | "ARRAYCLOSE_SAVE" | "ARRAYCLOSE_DISCARD"
                if !self.refedit_close_matches(i, cmd) =>
            {
                let message = if cmd.starts_with("ARRAYCLOSE") {
                    crate::t!("ARRAYCLOSE: no array source is being edited.")
                } else {
                    crate::t!("REFCLOSE: the array source is closed with ARRAYCLOSE.")
                };
                self.command_line.push_error(message.as_ref());
            }

            "ARRAYCLOSE" => {
                use crate::modules::draw::modify::array_edit::ArrayCloseCommand;

                let cmd_obj = ArrayCloseCommand::new();
                self.command_line.push_info(&cmd_obj.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd_obj));
            }

            "REFCLOSE" => {
                if self.tabs[i].refedit_session.is_some() {
                    use crate::modules::draw::modify::refedit::RefCloseCommand;
                    let cmd_obj = RefCloseCommand::new();
                    self.command_line.push_info(&cmd_obj.prompt());
                    self.tabs[i].active_cmd = Some(Box::new(cmd_obj));
                } else {
                    self.command_line
                        .push_error(crate::t!("REFCLOSE: no REFEDIT session active.").as_ref());
                }
            }

            "REFCLOSE_SAVE" | "ARRAYCLOSE_SAVE" => {
                self.refedit_save_session(i);
            }

            "REFCLOSE_DISCARD" | "ARRAYCLOSE_DISCARD" => {
                self.refedit_discard_session(i);
            }

            "ALIGN" => {
                use crate::modules::draw::modify::align::AlignCommand;

                let selected: Vec<codec::Handle> =
                    self.tabs[i].scene.selected.iter().copied().collect();

                let cmd = AlignCommand::with_selection(selected);

                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            "ALIGNLEFT" | "ALIGNHCENTER" | "ALIGNRIGHT" | "ALIGNTOP" | "ALIGNVCENTER"
            | "ALIGNBOTTOM" => {
                self.align_selected_bounds(i, cmd);
            }

            "LENGTHEN" => {
                use crate::modules::draw::modify::lengthen::LengthenCommand;
                let cmd = LengthenCommand::new();
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            "DIVIDE" => {
                use crate::modules::draw::inquiry::divide::DivideCommand;
                let cmd = DivideCommand::new().with_blocks(self.tabs[i].scene.custom_block_names());
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            "MEASURE" => {
                use crate::modules::draw::inquiry::divide::MeasureCommand;
                let cmd = MeasureCommand::new().with_blocks(self.tabs[i].scene.custom_block_names());
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            // ── Inquiry ──────────────────────────────────────────────────────
            "DIST" => {
                use crate::modules::draw::inquiry::dist::DistCommand;
                let cmd = DistCommand::new();
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            "ID" => {
                use crate::modules::draw::inquiry::id::IdCommand;
                let cmd = IdCommand::new();
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            "AREA" => {
                use crate::modules::draw::inquiry::area::AreaCommand;
                let cmd = AreaCommand::new();
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            // ── MASSPROP — mass properties of the selected regions and solids ─
            // A region reports its area, perimeter, bounds, centroid, moments about
            // the centroid and principal axes, from its exact boundary. A solid
            // reports its volume and inertia where the kernel computes them exactly.
            // Anything else is named and skipped, never silently.
            "MASSPROP" => {
                let selected = self.tabs[i].scene.selected_entities();
                if selected.is_empty() {
                    self.command_line
                        .push_error(crate::t!("MASSPROP: no entities selected. Select entities first.").as_ref());
                } else {
                    let mut reported = 0usize;
                    let mut skipped = 0usize;
                    let mut report: Vec<String> = Vec::new();
                    for (handle, _) in &selected {
                        let Some(entity) = self.tabs[i].scene.document.get_entity(*handle) else {
                            skipped += 1;
                            continue;
                        };
                        match entity {
                            codec::EntityType::Region(region) => {
                                match crate::modules::draw::inquiry::mass_props::region_mass(region) {
                                    Some(mass) => {
                                        reported += 1;
                                        report.extend(region_mass_lines(&mass));
                                    }
                                    None => report.push(
                                        crate::t!("MASSPROP: this region's boundary cannot be read exactly, so it is not reported.")
                                            .into_owned(),
                                    ),
                                }
                            }
                            codec::EntityType::Solid3D(_) => {
                                match self.tabs[i]
                                    .scene
                                    .solid_models
                                    .get(handle)
                                    .and_then(kernel::brep::analytic_mass_properties)
                                {
                                    Some(props) => {
                                        reported += 1;
                                        report.extend(solid_mass_lines(&props));
                                    }
                                    None => report.push(
                                        crate::t!("MASSPROP: this solid's mass properties are not computed exactly yet, so it is not reported.")
                                            .into_owned(),
                                    ),
                                }
                            }
                            _ => skipped += 1,
                        }
                    }
                    if reported == 0 && skipped > 0 {
                        self.command_line
                            .push_error(crate::t!("No solids or regions selected.").as_ref());
                    }
                    for line in &report {
                        self.command_line.push_output(line);
                    }
                    if reported > 0 && skipped > 0 {
                        let message = if skipped == 1 {
                            crate::t!("MASSPROP: 1 object is not a region or solid and was skipped.").into_owned()
                        } else {
                            crate::tf!("MASSPROP: {skipped} objects are not regions or solids and were skipped.", skipped = skipped)
                                .into_owned()
                        };
                        self.command_line.push_info(&message);
                    }
                }
            }

            // ── FLATTEN — move selected (or all) entities to Z=0 ─────────────
            "FLATTEN" => {
                let scene = &self.tabs[i].scene;
                let handles =
                    crate::modules::draw::modify::flatten::collect_flatten_handles(scene);
                if handles.is_empty() {
                    self.command_line.push_error(crate::t!("FLATTEN: no entities.").as_ref());
                } else {
                    let candidate_count = handles.len();
                    let updates = crate::modules::draw::modify::flatten::plan_flatten(
                        &self.tabs[i].scene,
                        &handles,
                    );
                    let moved = if updates.is_empty() {
                        0
                    } else {
                        self.push_undo_snapshot(i, "FLATTEN");
                        let moved = crate::modules::draw::modify::flatten::apply_flatten_updates(
                            &mut self.tabs[i].scene,
                            updates,
                        );
                        if moved == 0 {
                            self.discard_last_undo_entry(i);
                        }
                        moved
                    };
                    if moved > 0 {
                        self.tabs[i].dirty = true;
                        self.refresh_properties();
                    }
                    self.command_line.push_output(crate::tf!(
                        "FLATTEN: {} entity(ies) moved to Z=0; {} unchanged or unsupported.",
                        moved,
                        candidate_count.saturating_sub(moved)
                    ).as_ref());
                }
            }

            // ── QSELECT — quick-select entities by property ───────────────────
            // QSELECT TYPE <type>          — select all entities of given type
            // QSELECT LAYER <name>         — select all entities on layer
            // QSELECT COLOR <n>            — select all entities with color index n
            // QSELECT LINETYPE <name>      — select all entities with linetype
            cmd if cmd == "QSELECT" || cmd.starts_with("QSELECT ") => {
                let rest = cmd.split_once(' ').map(|(_, r)| r.trim()).unwrap_or("");
                let parts: Vec<&str> = rest.splitn(2, ' ').collect();
                let prop = parts.first().map(|s| s.to_uppercase()).unwrap_or_default();
                let val = parts.get(1).map(|s| s.trim()).unwrap_or("").to_uppercase();

                let matched: Vec<codec::Handle> = self.tabs[i]
                    .scene
                    .document
                    .entities()
                    .filter(|e| {
                        let c = e.common();
                        match prop.as_str() {
                            "TYPE" => crate::entities::names::dxf_name(e).to_uppercase() == val,
                            "LAYER" => c.layer.to_uppercase() == val,
                            "COLOR" => c
                                .color
                                .index()
                                .map(|n| n.to_string() == val)
                                .unwrap_or(val == "BYLAYER"),
                            "LINETYPE" => c.linetype.to_uppercase() == val,
                            _ => false,
                        }
                    })
                    .map(|e| e.common().handle)
                    .collect();

                if prop.is_empty() {
                    self.command_line
                        .push_info(crate::t!("Usage: QSELECT TYPE|LAYER|COLOR|LINETYPE <value>").as_ref());
                } else if matched.is_empty() {
                    self.command_line
                        .push_output(crate::t!("QSELECT: no matching entities.").as_ref());
                } else {
                    self.tabs[i].scene.deselect_all();
                    for h in &matched {
                        self.tabs[i].scene.select_entity(*h, false);
                    }
                    self.command_line
                        .push_output(crate::tf!("QSELECT: {} entity(ies) selected.", matched.len()).as_ref());
                    self.refresh_properties();
                }
            }

            "DATAEXTRACTION" | "EATTEXT" => {
                self.open_data_extraction();
            }
            // ATTEXT (template extraction) is not supported here. DATAEXTRACTION does the
            // extraction, so ATTEXT says so and opens nothing (PA2-019).
            "ATTEXT" => {
                self.command_line.push_output(
                    crate::t!("ATTEXT: template extraction is not supported; use DATAEXTRACTION")
                        .as_ref(),
                );
            }

            // ── Find / Replace ────────────────────────────────────────────────
            // FIND <search>              — list all Text/MText/Dimension containing <search>
            // FIND <search> REPLACE <rep> — replace first occurrence (case-insensitive)
            // FINDALL <search> REPLACE <rep> — replace all occurrences
            // SPELL: check the spelling of the drawing's text in the Spelling dialog.
            "SPELL" => {
                self.open_spell_check();
            }

            "FIND" => {
                return Some(Task::done(Message::FindReplaceOpen));
            }
            "FINDALL" => {
                use crate::command::ValuePromptCommand;
                let c = ValuePromptCommand::new(
                    "FINDALL",
                    "FINDALL  text to find  (add REPLACE <text> by typing):",
                )
                .with_free_text();
                self.command_line.push_info(&c.prompt());
                self.tabs[self.active_tab].active_cmd = Some(Box::new(c));
            }
            cmd if cmd.starts_with("FIND ") || cmd.starts_with("FINDALL ") => {
                let all_mode = cmd.starts_with("FINDALL");
                let rest = cmd.split_once(' ').map(|(_, r)| r.trim()).unwrap_or("");

                // Split at " REPLACE " keyword (case-insensitive). ASCII case
                // mapping keeps byte offsets valid for slicing `rest`.
                let (search, replacement) = if let Some(pos) = rest.to_ascii_uppercase().find(" REPLACE ")
                {
                    (&rest[..pos], Some(rest[pos + 9..].trim()))
                } else {
                    (rest, None)
                };

                if search.is_empty() {
                    self.command_line.push_error(crate::t!("FIND: specify search text.").as_ref());
                } else {
                    // The same engine as the Find and Replace dialog, with its
                    // defaults: case-insensitive substring, whole drawing.
                    let handles = self.find_text_handles(i, search);
                    if let Some(rep) = replacement {
                        // Replace mode: FIND changes the first object, FINDALL
                        // every object; each object's occurrences all change.
                        let targets: Vec<codec::Handle> = if all_mode {
                            handles.clone()
                        } else {
                            handles.iter().copied().take(1).collect()
                        };
                        let matcher = crate::app::control::text_ops::TextMatcher::new(
                            search.to_string(),
                            false,
                            false,
                            false,
                        );
                        let filter = crate::app::control::text_ops::TextFilter {
                            scope: "all".to_string(),
                            handles: Some(targets.clone()),
                            ..Default::default()
                        };
                        let replaced = if targets.is_empty() {
                            Ok(serde_json::json!({ "replaced": 0 }))
                        } else {
                            self.apply_text_replace(
                                i,
                                &[(matcher, rep.to_string())],
                                &filter,
                                true,
                                false,
                                true,
                                "FIND/REPLACE",
                            )
                        };
                        // The replace core reports a replacement itself.
                        if replaced.ok().and_then(|r| r["replaced"].as_u64()).unwrap_or(0) == 0 {
                            self.command_line
                                .push_output(crate::tf!("FIND: \"{}\" not found.", search).as_ref());
                        }
                    } else {
                        // List mode
                        if handles.is_empty() {
                            self.command_line
                                .push_output(crate::tf!("FIND: \"{}\" not found.", search).as_ref());
                        } else {
                            for h in &handles {
                                if let Some(e) = self.tabs[i].scene.document.get_entity(*h) {
                                    use crate::entities::traits::EntityTypeOps;
                                    let txt = e.text_content().unwrap_or_default();
                                    self.command_line.push_output(crate::tf!(
                                        "  Handle {:X}: \"{}\"",
                                        h.value(),
                                        txt
                                    ).as_ref());
                                }
                            }
                            self.command_line.push_output(crate::tf!(
                                "FIND: {} match(es) for \"{}\".",
                                handles.len(),
                                search
                            ).as_ref());
                        }
                    }
                }
            }
            _ => return None,
        }
        Some(self.finish_dispatch(cmd))
    }

    /// The block definition as a block editor keeps it: the members on entry or
    /// at the last save, the dependent anonymous dimension blocks, and the inline
    /// attribute values of every reference. Discard restores exactly this state.
    pub(crate) fn capture_block_definition(
        &self,
        i: usize,
        block_name: &str,
        br_handle: codec::Handle,
    ) -> BlockDefinitionState {
        let doc = &self.tabs[i].scene.document;
        let members = match doc.block_records.get(block_name) {
            Some(br) => br
                .entity_handles
                .iter()
                .filter_map(|h| doc.get_entity(*h).cloned())
                .collect(),
            None => Vec::new(),
        };
        let dependents = self.tabs[i]
            .scene
            .block_definition_dependent_handles(br_handle)
            .into_iter()
            .filter_map(|handle| doc.get_entity_arc(handle))
            .collect();
        let attributes = doc
            .entities()
            .filter_map(|entity| match entity {
                codec::EntityType::Insert(reference)
                    if reference.block_name.eq_ignore_ascii_case(block_name)
                        && !reference.attributes.is_empty() =>
                {
                    Some((reference.common.handle, reference.attributes.clone()))
                }
                _ => None,
            })
            .collect();
        (members, dependents, attributes)
    }

    /// True when the open block definition differs from its saved state, so
    /// BCLOSE would lose edits that BSAVE has not kept.
    fn block_edit_has_unsaved_changes(&self, i: usize, index: usize) -> bool {
        let session = &self.tabs[i].block_edits[index];
        let (members, dependents, _) =
            self.capture_block_definition(i, &session.block_name, session.br_handle);
        members != session.snapshot
            || session.dynamic != session.dynamic_saved
            || dependents.len() != session.dependent_snapshot.len()
            || dependents
                .iter()
                .zip(&session.dependent_snapshot)
                .any(|(now, saved)| **now != **saved)
    }

    fn restore_after_block_edit_close(
        &mut self,
        i: usize,
        return_block: Option<&str>,
        return_layout: &str,
        return_camera: &crate::scene::view::camera::Camera,
    ) {
        self.tabs[i].scene.block_edit_block = None;
        self.tabs[i].scene.deselect_all();
        self.tabs[i].active_grip = None;
        self.grip_hover = None;
        self.grip_popup = None;
        self.visibility_popup = None;

        let parent_index = return_block.and_then(|parent_name| {
            self.tabs[i]
                .block_edits
                .iter()
                .position(|candidate| candidate.block_name == parent_name)
        });
        if let Some(parent_index) = parent_index {
            let (br_handle, editor_camera) = {
                let parent = &self.tabs[i].block_edits[parent_index];
                (parent.br_handle, parent.editor_camera.clone())
            };
            self.tabs[i].scene.set_current_layout("Model".to_string());
            self.tabs[i].scene.block_edit_block = Some(br_handle);
            self.tabs[i].active_block_edit = Some(parent_index);
            *self.tabs[i].scene.camera.borrow_mut() = editor_camera;
        } else {
            let return_layout = if self.tabs[i]
                .scene
                .layout_names()
                .iter()
                .any(|name| name == return_layout)
            {
                return_layout.to_string()
            } else {
                "Model".to_string()
            };
            self.tabs[i].active_block_edit = None;
            self.tabs[i].scene.set_current_layout(return_layout);
            *self.tabs[i].scene.camera.borrow_mut() = return_camera.clone();
        }

        self.tabs[i].scene.camera_generation += 1;
        self.tabs[i].last_synced_camera_gen = self.tabs[i].scene.camera_generation;
        self.tabs[i].scene.rebuild_derived_caches();
        self.tabs[i].refresh_active_ucs();
        self.refresh_properties();
        self.adopt_view_display(i);
        self.sync_dyn_fields();
        self.refresh_block_overlay(i, None);
    }

    /// ADDSELECTED — start the draw command that creates the same kind of
    /// object as the currently-selected one, adopting its general properties
    /// (layer, colour, linetype, lineweight, linetype scale) as the current
    /// defaults so the new object is drawn to match. Issue #239.
    pub(super) fn cmd_add_selected(&mut self, i: usize) -> Task<Message> {
        // Use the first selected object as the template.
        let Some(handle) = self.tabs[i].scene.selected.iter().next().copied() else {
            self.command_line.push_info(
                crate::t!("ADDSELECTED: select an object first, then run ADDSELECTED to draw a new one like it.").as_ref(),
            );
            return Task::none();
        };
        // Pull the template's type + general properties into owned values, then
        // drop the borrow so the document can be mutated below.
        let info = self.tabs[i].scene.document.get_entity(handle).map(|e| {
            let c = e.common();
            (
                add_selected_verb(e),
                crate::entities::names::dxf_name(e).to_string(),
                c.layer.clone(),
                c.color,
                c.transparency,
                c.linetype.clone(),
                c.linetype_scale,
                c.line_weight,
                // A dimension template also carries its dimension style, adopted
                // as the current DIMSTYLE so the cloned dimension matches (#239).
                match e {
                    codec::EntityType::Dimension(d) => Some(d.base().style_name.clone()),
                    _ => None,
                },
            )
        });
        let Some((verb, kind, layer, color, transparency, linetype, lt_scale, lw, template_dimstyle)) = info
        else {
            self.command_line
                .push_error(crate::t!("ADDSELECTED: selected object not found.").as_ref());
            return Task::none();
        };
        let Some(verb) = verb else {
            self.command_line.push_error(
                crate::tf!(
                    "ADDSELECTED: creating a new {kind} is not supported.",
                    kind = kind
                )
                .as_ref(),
            );
            return Task::none();
        };

        // Clear the selection so adopting the properties as defaults doesn't
        // rewrite the template, and so the draw starts on a clean slate.
        self.tabs[i].scene.deselect_all();

        // Snapshot the current drawing defaults so the override below reverts
        // once the launched draw command ends — ADDSELECTED must adopt the
        // template's properties for the new object without permanently changing
        // CLAYER / CECOLOR / CELTYPE / CELWEIGHT (issue #239).
        let restore = crate::app::AddSelectedRestore {
            layer_name: self.tabs[i].scene.document.header.current_layer_name.clone(),
            layer_handle: self.tabs[i].scene.document.header.current_layer_handle,
            color: self.tabs[i].scene.document.header.current_entity_color,
            transparency: self.tabs[i].scene.document.current_entity_transparency(),
            linetype_name: self.tabs[i].scene.document.header.current_linetype_name.clone(),
            linetype_handle: self.tabs[i].scene.document.header.current_linetype_handle,
            line_weight: self.tabs[i].scene.document.header.current_line_weight,
            lt_scale: self.tabs[i].scene.document.header.current_entity_linetype_scale,
            dimstyle_name: self.tabs[i].scene.document.header.current_dimstyle_name.clone(),
            dimstyle_handle: self.tabs[i].scene.document.header.current_dimstyle_handle,
            tab_active_layer: self.tabs[i].active_layer.clone(),
            tab_layers_current: self.tabs[i].layers.current_layer.clone(),
            ribbon_layer: self.ribbon.active_layer.clone(),
            ribbon_color: self.ribbon.active_color,
            ribbon_linetype: self.ribbon.active_linetype.clone(),
            ribbon_lineweight: self.ribbon.active_lineweight,
        };
        self.add_selected_restore = Some(restore);
        if !self.tabs[i].scene.document.set_current_entity_transparency(transparency) {
            self.add_selected_restore = None;
            self.command_line.push_error("ADDSELECTED: template transparency cannot be adopted.");
            return Task::none();
        }

        // Adopt the template's general properties as the current defaults. The
        // entity-creation path stamps new objects from the tab's active layer
        // and the ribbon's active colour / linetype / lineweight, mirrored into
        // the header so they persist (CLAYER / CECOLOR / CELTYPE / CELWEIGHT /
        // CELTSCALE).
        let layer_handle = self.tabs[i]
            .scene
            .document
            .layers
            .get(&layer)
            .map(|l| l.handle)
            .unwrap_or(codec::types::Handle::NULL);
        let lt_handle = self.tabs[i]
            .scene
            .document
            .line_types
            .iter()
            .find(|x| x.name.eq_ignore_ascii_case(&linetype))
            .map(|x| x.handle)
            .unwrap_or(codec::types::Handle::NULL);
        {
            let header = &mut self.tabs[i].scene.document.header;
            header.current_layer_name = layer.clone();
            header.current_layer_handle = layer_handle;
            header.current_entity_color = color;
            header.current_linetype_name = linetype.clone();
            header.current_linetype_handle = lt_handle;
            header.current_line_weight = lw.value();
            header.current_entity_linetype_scale = lt_scale;
        }
        // A dimension template also sets the current DIMSTYLE so the cloned
        // dimension inherits the template's dimension style (#239).
        if let Some(ds) = &template_dimstyle {
            let ds_handle = self.tabs[i]
                .scene
                .document
                .dim_styles
                .iter()
                .find(|s| s.name.eq_ignore_ascii_case(ds))
                .map(|s| s.handle)
                .unwrap_or(codec::types::Handle::NULL);
            let header = &mut self.tabs[i].scene.document.header;
            header.current_dimstyle_name = ds.clone();
            header.current_dimstyle_handle = ds_handle;
        }
        self.tabs[i].active_layer = layer.clone();
        self.tabs[i].layers.current_layer = layer.clone();
        self.tabs[i].dirty = true;
        self.ribbon.active_layer = layer.clone();
        self.ribbon.active_color = color;
        self.ribbon.active_linetype = linetype;
        self.ribbon.active_lineweight = lw;
        self.refresh_properties();

        self.command_line.push_output(
            crate::tf!(
                "Add Selected: drawing a new {kind} on layer \"{layer}\".",
                kind = kind,
                layer = layer
            )
            .as_ref(),
        );
        // Launch the matching draw command (installs its interactive step).
        self.dispatch_command(verb)
    }

    /// Restore the drawing defaults ADDSELECTED overrode, once the draw command
    /// it launched ends (commit / cancel / interrupt). No-op unless an
    /// ADDSELECTED override is pending. Issue #239.
    pub(crate) fn restore_add_selected_defaults(&mut self) {
        let Some(r) = self.add_selected_restore.take() else {
            return;
        };
        let i = self.active_tab;
        {
            let h = &mut self.tabs[i].scene.document.header;
            h.current_layer_name = r.layer_name;
            h.current_layer_handle = r.layer_handle;
            h.current_entity_color = r.color;
            h.current_linetype_name = r.linetype_name;
            h.current_linetype_handle = r.linetype_handle;
            h.current_line_weight = r.line_weight;
            h.current_entity_linetype_scale = r.lt_scale;
            h.current_dimstyle_name = r.dimstyle_name;
            h.current_dimstyle_handle = r.dimstyle_handle;
        }
        if !self.tabs[i].scene.document.set_current_entity_transparency(r.transparency) {
            self.command_line.push_error("ADDSELECTED: current transparency could not be restored.");
        }
        self.tabs[i].active_layer = r.tab_active_layer;
        self.tabs[i].layers.current_layer = r.tab_layers_current;
        self.ribbon.active_layer = r.ribbon_layer;
        self.ribbon.active_color = r.ribbon_color;
        self.ribbon.active_linetype = r.ribbon_linetype;
        self.ribbon.active_lineweight = r.ribbon_lineweight;
        self.refresh_properties();
    }
}

/// Map a template entity to the draw-command verb that creates the same kind of
/// object, or `None` when there is no interactive creator for it. Used by
/// ADDSELECTED (issue #239).
fn add_selected_verb(entity: &codec::EntityType) -> Option<&'static str> {
    use codec::EntityType;
    Some(match entity {
        EntityType::Point(_) => "POINT",
        EntityType::Line(_) => "LINE",
        EntityType::Circle(_) => "CIRCLE",
        EntityType::Arc(_) => "ARC",
        EntityType::Ellipse(_) => "ELLIPSE",
        EntityType::LwPolyline(_)
        | EntityType::Polyline(_)
        | EntityType::Polyline2D(_)
        | EntityType::Polyline3D(_) => "PLINE",
        EntityType::Text(_) => "TEXT",
        EntityType::MText(_) => "MTEXT",
        EntityType::Spline(_) => "SPLINE",
        EntityType::Hatch(_) => "HATCH",
        EntityType::Solid(_) => "SOLID",
        EntityType::Ray(_) => "RAY",
        EntityType::XLine(_) => "XLINE",
        // Dimensions launch the matching dimension command by their stored type
        // (issue #239). Angular 2-line and 3-point both use DIMANGULAR.
        EntityType::Dimension(d) => {
            use codec::entities::DimensionType;
            match d.base().dimension_type {
                DimensionType::Linear => "DIMLINEAR",
                DimensionType::Aligned => "DIMALIGNED",
                DimensionType::Angular | DimensionType::Angular3Point => "DIMANGULAR",
                DimensionType::Diameter => "DIMDIAMETER",
                DimensionType::Radius => "DIMRADIUS",
                DimensionType::Ordinate => "DIMORDINATE",
                DimensionType::ArcLength => "DIMARC",
                DimensionType::LargeRadial => "DIMJOGGED",
            }
        }
        _ => return None,
    })
}

/// The lines LIST writes under an entity's header. The common types follow
/// AutoCAD's order and labels: lengths use LUNITS and LUPREC, angles AUNITS and
/// AUPREC, areas LUPREC. Every line is localized.
fn entity_list_details(document: &codec::CadDocument, index: &ListIndex, entity: &codec::EntityType) -> Vec<String> {
    use crate::entities::common::{format_angle, format_area, format_direction, format_length};
    use crate::modules::draw::inquiry::area::{AreaCommand, AreaMeasurement};
    let measured = AreaCommand::entity_measurement(entity);
    let refused = || crate::t!("not measurable").into_owned();
    match entity {
        codec::EntityType::Line(l) => {
            let (dx, dy, dz) = (l.end.x - l.start.x, l.end.y - l.start.y, l.end.z - l.start.z);
            let length = (dx * dx + dy * dy + dz * dz).sqrt();
            vec![
                crate::tf!("from point, {}", list_xyz(l.start.x, l.start.y, l.start.z)).into_owned(),
                crate::tf!("to point, {}", list_xyz(l.end.x, l.end.y, l.end.z)).into_owned(),
                crate::tf!(
                    "Length = {}, Angle in XY Plane = {}",
                    format_length(length),
                    format_direction(dy.atan2(dx))
                )
                .into_owned(),
                crate::tf!(
                    "Delta X = {}, Delta Y = {}, Delta Z = {}",
                    format_length(dx),
                    format_length(dy),
                    format_length(dz)
                )
                .into_owned(),
            ]
        }
        codec::EntityType::Circle(c) => {
            let mut lines = vec![
                crate::tf!("center point, {}", list_xyz(c.center.x, c.center.y, c.center.z)).into_owned(),
                crate::tf!("radius {}", format_length(c.radius)).into_owned(),
            ];
            match measured {
                Some(AreaMeasurement { area, perimeter: Some(circumference) }) => {
                    lines.push(crate::tf!("circumference {}", format_length(circumference)).into_owned());
                    lines.push(crate::tf!("area {}", format_area(area)).into_owned());
                }
                _ => lines.push(refused()),
            }
            lines
        }
        // Arc endpoints are directions: they follow ANGBASE and ANGDIR.
        codec::EntityType::Arc(a) => {
            let mut lines = vec![
                crate::tf!("center point, {}", list_xyz(a.center.x, a.center.y, a.center.z)).into_owned(),
                crate::tf!("radius {}", format_length(a.radius)).into_owned(),
                crate::tf!("start angle {}", format_direction(a.start_angle)).into_owned(),
                crate::tf!("end angle {}", format_direction(a.end_angle)).into_owned(),
            ];
            match measured.and_then(|m| m.perimeter) {
                Some(length) => lines.push(crate::tf!("length {}", format_length(length)).into_owned()),
                None => lines.push(refused()),
            }
            lines
        }
        codec::EntityType::Text(t) => vec![
            crate::tf!("Style = \"{}\"", t.style).into_owned(),
            crate::tf!(
                "start point, {}",
                list_xyz(t.insertion_point.x, t.insertion_point.y, t.insertion_point.z)
            )
            .into_owned(),
            crate::tf!("height {}", format_length(t.height)).into_owned(),
            crate::tf!("text {}", t.value).into_owned(),
            crate::tf!("rotation angle {}", format_angle(t.rotation)).into_owned(),
        ],
        // The area is the one the hatch's island style leaves filled, the same
        // figure the properties palette shows.
        // AutoCAD's order: pattern, annotative, scale and angle, associativity,
        // area, then the pattern origin. The area follows the island style.
        codec::EntityType::Hatch(h) => {
            let mut lines = Vec::new();
            if h.gradient_color.enabled {
                lines.push(crate::tf!("Hatch pattern {}", "GRADIENT").into_owned());
            } else if h.is_solid {
                lines.push(crate::tf!("Hatch pattern {}", "SOLID").into_owned());
            } else {
                lines.push(crate::tf!("Hatch pattern {}", h.pattern.name).into_owned());
            }
            // TYREX hatches are never annotative.
            lines.push(crate::tf!("Annotative: {}", crate::t!("No")).into_owned());
            if !h.gradient_color.enabled && !h.is_solid {
                lines.push(crate::tf!("Hatch scale {}", list_number(h.pattern_scale)).into_owned());
                lines.push(crate::tf!("Hatch angle {}", format_angle(h.pattern_angle)).into_owned());
            }
            lines.push(if h.is_associative {
                crate::t!("Associative").into_owned()
            } else {
                crate::t!("Not associative").into_owned()
            });
            let area = match crate::entities::hatch::boundary_area_checked(h) {
                Ok(area) => format_area(area),
                Err(limit) => crate::scene::chord_limit_message("Area", &limit),
            };
            lines.push(format!("{} {}", crate::t!("Area"), area));
            let origin = h.pattern_origin();
            lines.push(crate::tf!("Origin {}", list_xyz(origin.x, origin.y, 0.0)).into_owned());
            lines
        }
        codec::EntityType::Insert(ins) => match index.array(document, ins.common.handle) {
            Some(record) => array_details(&record),
            None => insert_details(document, ins),
        },
        // A region's area and perimeter come from its boundary loops (the region's
        // own measurement, which the properties palette shows too).
        codec::EntityType::Region(region) => {
            let (area, perimeter) = crate::entities::solid3d::region_area_perimeter(region);
            let mut lines = vec![
                crate::tf!("Area: {}", format_area(area)).into_owned(),
                crate::tf!("Perimeter: {}", format_length(perimeter)).into_owned(),
            ];
            let (min, max) = crate::scene::convert::tess::entity_bounds(entity);
            lines.push(crate::tf!("Bounding Box: Lower Bound {}", list_xyz(min[0], min[1], min[2])).into_owned());
            lines.push(crate::tf!("Upper Bound {}", list_xyz(max[0], max[1], max[2])).into_owned());
            lines
        }
        codec::EntityType::Wipeout(w) => {
            let boundary = crate::entities::raster_image::wipeout_boundary(w);
            let mut lines = vec![crate::tf!("Number of boundary points: {}", boundary.len()).into_owned()];
            lines.extend(boundary.iter().map(|p| crate::tf!("at point, {}", list_xyz(p[0], p[1], p[2])).into_owned()));
            lines
        }
        codec::EntityType::Spline(s) => spline_details(s, measured.and_then(|m| m.perimeter)),
        codec::EntityType::MText(t) => mtext_details(t),
        codec::EntityType::Dimension(d) => dimension_details(document, d),
        codec::EntityType::Leader(l) => leader_details(l),
        codec::EntityType::MultiLeader(m) => multileader_details(document, m),
        codec::EntityType::Point(p) => vec![crate::tf!(
            "at point, {}",
            list_xyz(p.location.x, p.location.y, p.location.z)
        )
        .into_owned()],
        // SOLID and TRACE share one shape: the corners as AutoCAD names them.
        codec::EntityType::Solid(s) => {
            let (a, b, c, d) = (s.first_corner, s.second_corner, s.third_corner, s.fourth_corner);
            vec![
                crate::tf!("from point, {}", list_xyz(a.x, a.y, a.z)).into_owned(),
                crate::tf!("and point, {}", list_xyz(b.x, b.y, b.z)).into_owned(),
                crate::tf!("to point, {}", list_xyz(c.x, c.y, c.z)).into_owned(),
                crate::tf!("and point, {}", list_xyz(d.x, d.y, d.z)).into_owned(),
            ]
        }
        codec::EntityType::Face3D(f) => {
            let (a, b, c, d) = (f.first_corner, f.second_corner, f.third_corner, f.fourth_corner);
            vec![
                crate::tf!("first point, {}", list_xyz(a.x, a.y, a.z)).into_owned(),
                crate::tf!("second point, {}", list_xyz(b.x, b.y, b.z)).into_owned(),
                crate::tf!("third point, {}", list_xyz(c.x, c.y, c.z)).into_owned(),
                crate::tf!("fourth point, {}", list_xyz(d.x, d.y, d.z)).into_owned(),
            ]
        }
        codec::EntityType::AttributeDefinition(d) => attribute_definition_details(document, d),
        codec::EntityType::MLine(m) => {
            use codec::entities::MLineJustification;
            let justification = match m.justification {
                MLineJustification::Top => "Top",
                MLineJustification::Zero => "Zero",
                MLineJustification::Bottom => "Bottom",
            };
            let mut lines = vec![crate::tf!(
                "Justification = {}, Scale = {}, Style = {}",
                justification,
                format!("{:.2}", m.scale_factor),
                m.style_name
            )
            .into_owned()];
            for (k, v) in m.vertices.iter().enumerate() {
                let p = v.position;
                lines.push(crate::tf!("Vertex {}: {}", k, list_xyz(p.x, p.y, p.z)).into_owned());
            }
            lines
        }
        // A 3D polyline lists its curve kind, its length (its perimeter when closed) and its vertices.
        codec::EntityType::Polyline3D(p) => polyline_vertex_details(
            p.is_closed(),
            measured.and_then(|m| m.perimeter),
            p.vertices.iter().map(|v| v.position),
        ),
        // A legacy POLYLINE (a 3D polyline made by the plugin API) lists the same way.
        codec::EntityType::Polyline(p) => polyline_vertex_details(
            p.is_closed(),
            measured.and_then(|m| m.perimeter),
            p.vertices.iter().map(|v| v.location),
        ),
        codec::EntityType::Helix(h) => helix_details(h),
        // The types AutoCAD 2027 cannot be probed for here list their own placement
        // fields. Any other type lists its bounding box, which AutoCAD also lists for
        // solids and regions.
        codec::EntityType::Tolerance(t) => {
            use crate::entities::common::format_length;
            let p = t.insertion_point;
            vec![
                crate::tf!("text {}", t.text).into_owned(),
                crate::tf!("start point, {}", list_xyz(p.x, p.y, p.z)).into_owned(),
                crate::tf!("height {}", format_length(t.text_height)).into_owned(),
                crate::tf!("dimension style: \"{}\"", t.dimension_style_name).into_owned(),
            ]
        }
        codec::EntityType::Viewport(v) => {
            use crate::entities::common::format_length;
            let c = v.center;
            vec![
                crate::tf!("center point, {}", list_xyz(c.x, c.y, c.z)).into_owned(),
                crate::tf!("Width: {}", format_length(v.width)).into_owned(),
                crate::tf!("Height: {}", format_length(v.height)).into_owned(),
            ]
        }
        codec::EntityType::RasterImage(r) => {
            use crate::entities::common::format_length;
            let p = r.insertion_point;
            vec![
                crate::tf!("start point, {}", list_xyz(p.x, p.y, p.z)).into_owned(),
                crate::tf!("Size: {} x {}", format_length(r.size.x), format_length(r.size.y)).into_owned(),
            ]
        }
        codec::EntityType::Underlay(u) => {
            let p = u.insertion_point;
            vec![
                crate::tf!("start point, {}", list_xyz(p.x, p.y, p.z)).into_owned(),
                crate::tf!("X scale factor: {}", list_number(u.x_scale)).into_owned(),
                crate::tf!("Y scale factor: {}", list_number(u.y_scale)).into_owned(),
            ]
        }
        codec::EntityType::Table(t) => {
            let p = t.insertion_point;
            let mut lines = vec![crate::tf!("start point, {}", list_xyz(p.x, p.y, p.z)).into_owned()];
            lines.extend(bounding_box_lines(entity));
            lines
        }
        codec::EntityType::XLine(x) => construction_line_details(x.base_point, x.direction),
        codec::EntityType::Ray(r) => construction_line_details(r.base_point, r.direction),
        // The minor axis is the normal crossed with the major axis, scaled by the
        // radius ratio (the DXF convention). A full ellipse lists its area and
        // circumference; an arc lists its length, end points and parameter angles.
        codec::EntityType::Ellipse(e) => {
            let major = e.major_axis;
            let n = e.normal;
            let ratio = e.minor_axis_ratio;
            let minor = codec::types::Vector3::new(
                (n.y * major.z - n.z * major.y) * ratio,
                (n.z * major.x - n.x * major.z) * ratio,
                (n.x * major.y - n.y * major.x) * ratio,
            );
            let mut lines = Vec::new();
            if e.is_full() {
                match measured {
                    Some(AreaMeasurement { area, perimeter: Some(circumference) }) => {
                        lines.push(crate::tf!("Area: {}", format_area(area)).into_owned());
                        lines.push(crate::tf!("Circumference: {}", format_length(circumference)).into_owned());
                    }
                    _ => lines.push(refused()),
                }
            } else {
                match measured.and_then(|m| m.perimeter) {
                    Some(length) => lines.push(crate::tf!("Length: {}", format_length(length)).into_owned()),
                    None => lines.push(refused()),
                }
            }
            let c = e.center;
            lines.push(crate::tf!("Center: {}", list_xyz(c.x, c.y, c.z)).into_owned());
            lines.push(crate::tf!("Major Axis: {}", list_xyz(major.x, major.y, major.z)).into_owned());
            lines.push(crate::tf!("Minor Axis: {}", list_xyz(minor.x, minor.y, minor.z)).into_owned());
            if !e.is_full() {
                let point_at = |t: f64| {
                    let (cos, sin) = (t.cos(), t.sin());
                    [
                        c.x + major.x * cos + minor.x * sin,
                        c.y + major.y * cos + minor.y * sin,
                        c.z + major.z * cos + minor.z * sin,
                    ]
                };
                let [sx, sy, sz] = point_at(e.start_parameter);
                let [ex, ey, ez] = point_at(e.end_parameter);
                lines.push(crate::tf!("Start Point: {}", list_xyz(sx, sy, sz)).into_owned());
                lines.push(crate::tf!("End Point: {}", list_xyz(ex, ey, ez)).into_owned());
                lines.push(crate::tf!("Start Angle: {}", format_angle(e.start_parameter)).into_owned());
                lines.push(crate::tf!("End Angle: {}", format_angle(e.end_parameter)).into_owned());
            }
            lines.push(crate::tf!("Radius Ratio: {}", list_number(ratio)).into_owned());
            lines
        }
        _ => bounding_box_lines(entity),
    }
}

/// A line, ray or xline as AutoCAD lists it: its base point, its unit direction
/// and the angle that direction makes in the XY plane.
fn construction_line_details(base: codec::types::Vector3, direction: codec::types::Vector3) -> Vec<String> {
    use crate::entities::common::format_direction;
    let length = (direction.x * direction.x + direction.y * direction.y + direction.z * direction.z).sqrt();
    let (ux, uy, uz) = if length > 1e-12 {
        (direction.x / length, direction.y / length, direction.z / length)
    } else {
        (0.0, 0.0, 0.0)
    };
    vec![
        crate::tf!("base point, {}", list_xyz(base.x, base.y, base.z)).into_owned(),
        crate::tf!("unit direction, {}", list_xyz(ux, uy, uz)).into_owned(),
        crate::tf!("angle in XY plane = {}", format_direction(uy.atan2(ux))).into_owned(),
    ]
}

/// A spline as AutoCAD lists it: its length, order and properties, the parametric
/// range of its knots, its control points and, for a fit-point spline, its fit
/// points and tolerance.
fn spline_details(s: &codec::entities::Spline, length: Option<f64>) -> Vec<String> {
    use crate::entities::common::format_length;
    let mut lines = vec![match length {
        Some(length) => crate::tf!("Length: {}", format_length(length)).into_owned(),
        None => crate::t!("not measurable").into_owned(),
    }];
    lines.push(crate::tf!("Order: {}", s.degree.saturating_add(1)).into_owned());
    let planar = if s.flags.planar { "Planar" } else { "Non-Planar" };
    let rational = if s.flags.rational { "Rational" } else { "Non-Rational" };
    let periodic = if s.flags.periodic { "Periodic" } else { "Non-Periodic" };
    lines.push(crate::tf!("Properties: {}", format!("{planar}, {rational}, {periodic}")).into_owned());
    // The curve runs from the knot at its degree to the knot that mirrors it.
    let degree = usize::try_from(s.degree.max(0)).unwrap_or(0);
    if s.knots.len() >= 2 * (degree + 1) {
        let (start, end) = (s.knots[degree], s.knots[s.knots.len() - degree - 1]);
        lines.push(
            crate::tf!("Parametric Range: Start {} End {}", list_number(start), list_number(end)).into_owned(),
        );
    }
    lines.push(crate::tf!("Number of control points: {}", s.control_points.len()).into_owned());
    for (k, p) in s.control_points.iter().enumerate() {
        let xyz = list_xyz(p.x, p.y, p.z);
        lines.push(if k == 0 { crate::tf!("Control Points: {}", xyz).into_owned() } else { xyz });
    }
    if !s.fit_points.is_empty() {
        lines.push(crate::tf!("Number of fit points: {}", s.fit_points.len()).into_owned());
        lines.push(crate::t!("User Data: Fit Points").into_owned());
        lines.extend(s.fit_points.iter().map(|p| list_xyz(p.x, p.y, p.z)));
    }
    lines.push(crate::tf!("Fit point tolerance: {}", format!("{:.4E}", s.fit_tolerance)).into_owned());
    lines
}

/// MTEXT as AutoCAD lists it. The line spacing distance is the layout rule the
/// text is drawn with: 1.6667 times the height, times the spacing factor.
fn mtext_details(t: &codec::entities::MText) -> Vec<String> {
    use crate::entities::common::{format_angle, format_length};
    use codec::entities::{AttachmentPoint, DrawingDirection, LineSpacingStyle};
    let distance = t.height * 1.666_666_666_666_667 * t.line_spacing_factor;
    let spacing = match t.line_spacing_style {
        LineSpacingStyle::AtLeast => crate::tf!(
            "Line spacing: Multiple ({}x = {})",
            t.line_spacing_factor,
            format_length(distance)
        )
        .into_owned(),
        LineSpacingStyle::Exactly => {
            crate::tf!("Line spacing: Exact ({})", format_length(distance)).into_owned()
        }
    };
    let attachment = match t.attachment_point {
        AttachmentPoint::TopLeft => "TopLeft",
        AttachmentPoint::TopCenter => "TopCenter",
        AttachmentPoint::TopRight => "TopRight",
        AttachmentPoint::MiddleLeft => "MiddleLeft",
        AttachmentPoint::MiddleCenter => "MiddleCenter",
        AttachmentPoint::MiddleRight => "MiddleRight",
        AttachmentPoint::BottomLeft => "BottomLeft",
        AttachmentPoint::BottomCenter => "BottomCenter",
        AttachmentPoint::BottomRight => "BottomRight",
    };
    let flow = match t.drawing_direction {
        DrawingDirection::LeftToRight => "LtoR",
        DrawingDirection::TopToBottom => "TtoB",
        DrawingDirection::ByStyle => "ByStyle",
    };
    let (p, n) = (t.insertion_point, t.normal);
    vec![
        crate::tf!("Style = \"{}\"", t.style).into_owned(),
        crate::tf!("Annotative: {}", if t.is_annotative { crate::t!("Yes") } else { crate::t!("No") }).into_owned(),
        crate::tf!("Location: {}", list_xyz(p.x, p.y, p.z)).into_owned(),
        crate::tf!("Width: {}", format_length(t.rectangle_width)).into_owned(),
        crate::tf!("Normal: {}", list_xyz(n.x, n.y, n.z)).into_owned(),
        crate::tf!("Rotation: {}", format_angle(t.rotation)).into_owned(),
        crate::tf!("Text height: {}", format_length(t.height)).into_owned(),
        spacing,
        crate::tf!("Attachment: {}", attachment).into_owned(),
        crate::tf!("Flow direction: {}", flow).into_owned(),
        crate::tf!("Contents: {}", t.value).into_owned(),
    ]
}

/// A dimension as AutoCAD lists it: whether it is associative, its type, the
/// defining points the probed types have, its text position and text, and its
/// style. The measured value comes last, after AutoCAD's own lines: AutoCAD's LIST
/// does not print it, and TYREX adds it as a useful extra. Angular, ordinate,
/// arc-length and jogged dimensions list the common lines only.
fn dimension_details(document: &codec::CadDocument, dimension: &codec::entities::Dimension) -> Vec<String> {
    use codec::entities::Dimension;
    use std::f64::consts::{FRAC_PI_2, PI};
    use crate::entities::common::{format_angle, format_length};
    let base = dimension.base();
    let associative =
        crate::scene::dimension_assoc::dimension_is_associative(document, base.common.handle);
    let angular = matches!(dimension, Dimension::Angular2Ln(_) | Dimension::Angular3Pt(_));
    let value = crate::entities::dimension::document_displayed_measurement(document, dimension);
    let measurement = if angular {
        format_angle(value)
    } else {
        format_length(value)
    };
    let kind = match dimension {
        Dimension::Linear(l) => {
            let turn = l.rotation.rem_euclid(PI);
            if turn < 1e-9 || PI - turn < 1e-9 {
                "horizontal"
            } else if (turn - FRAC_PI_2).abs() < 1e-9 {
                "vertical"
            } else {
                "rotated"
            }
        }
        Dimension::Aligned(_) => "aligned",
        Dimension::Radius(_) => "radial",
        Dimension::Diameter(_) => "diameter",
        Dimension::Angular2Ln(_) | Dimension::Angular3Pt(_) => "angular",
        Dimension::Ordinate(_) => "ordinate",
        Dimension::Arc(_) => "arc length",
        Dimension::LargeRadial(_) => "jogged radial",
    };
    let xyz = |p: codec::types::Vector3| list_xyz(p.x, p.y, p.z);
    let mut lines = vec![
        crate::tf!("associative: {}", if associative { "yes" } else { "no" }).into_owned(),
        crate::tf!("type: {}", kind).into_owned(),
    ];
    match dimension {
        Dimension::Linear(d) => {
            lines.push(crate::tf!("1st extension  defining point: {}", xyz(d.first_point)).into_owned());
            lines.push(crate::tf!("2nd extension  defining point: {}", xyz(d.second_point)).into_owned());
            lines.push(crate::tf!("dimension line defining point: {}", xyz(d.definition_point)).into_owned());
        }
        Dimension::Aligned(d) => {
            lines.push(crate::tf!("1st extension  defining point: {}", xyz(d.first_point)).into_owned());
            lines.push(crate::tf!("2nd extension  defining point: {}", xyz(d.second_point)).into_owned());
            lines.push(crate::tf!("dimension line defining point: {}", xyz(d.definition_point)).into_owned());
        }
        Dimension::Radius(d) => {
            lines.push(crate::tf!("center defining point: {}", xyz(d.angle_vertex)).into_owned());
            lines.push(crate::tf!("defining point: {}", xyz(d.definition_point)).into_owned());
        }
        Dimension::Diameter(d) => {
            lines.push(crate::tf!("defining point: {}", xyz(d.angle_vertex)).into_owned());
            lines.push(crate::tf!("defining point: {}", xyz(d.definition_point)).into_owned());
        }
        _ => {}
    }
    let text = base.text_middle_point;
    lines.push(if base.text_user_positioned {
        crate::tf!("user specified text position: {}", xyz(text)).into_owned()
    } else {
        crate::tf!("default text position: {}", xyz(text)).into_owned()
    });
    lines.push(match base.user_text.as_deref().filter(|s| !s.is_empty()) {
        Some(modifier) => crate::tf!("dimension text modifier: {}", modifier).into_owned(),
        None => crate::t!("default text").into_owned(),
    });
    lines.push(crate::tf!("dimension style: \"{}\"", base.style_name).into_owned());
    // TYREX dimensions carry no annotative scale.
    lines.push(crate::tf!("Annotative: {}", crate::t!("No")).into_owned());
    // The measured value, after AutoCAD's own lines.
    lines.push(crate::tf!("measurement: {}", measurement).into_owned());
    lines
}

/// A leader as AutoCAD lists it: its normal and horizontal direction, its
/// vertices, hook line, arrow and path type, the text it is attached to and its
/// style. A TYREX leader is never associative and never annotative.
fn leader_details(l: &codec::entities::Leader) -> Vec<String> {
    use codec::entities::LeaderPathType;
    let on_off = |on: bool| if on { "On" } else { "Off" };
    let (n, h) = (l.normal, l.horizontal_direction);
    let mut lines = vec![
        crate::tf!("associative: {}", "no").into_owned(),
        crate::tf!("Normal: {}", list_xyz(n.x, n.y, n.z)).into_owned(),
        crate::tf!("Horizontal direction: {}", list_xyz(h.x, h.y, h.z)).into_owned(),
    ];
    lines.extend(l.vertices.iter().map(|v| crate::tf!("Vertex: {}", list_xyz(v.x, v.y, v.z)).into_owned()));
    lines.push(crate::tf!("Hook Line: {}", on_off(l.hookline_enabled)).into_owned());
    lines.push(crate::tf!("Arrow: {}", on_off(l.arrow_enabled)).into_owned());
    let path = match l.path_type {
        LeaderPathType::StraightLine => "Straight",
        LeaderPathType::Spline => "Spline",
    };
    lines.push(crate::tf!("Path type: {}", path).into_owned());
    if l.annotation_handle.value() != 0 {
        lines.push(
            crate::tf!("Associated to: MTEXT Handle = {}", format!("{:X}", l.annotation_handle.value())).into_owned(),
        );
    }
    lines.push(crate::tf!("dimension style: \"{}\"", l.dimension_style).into_owned());
    lines.push(crate::tf!("Annotative: {}", crate::t!("No")).into_owned());
    lines
}

/// A multileader as AutoCAD lists it: its leader and content types, landing, the
/// vertices of each leader, and its style, found by its handle.
fn multileader_details(document: &codec::CadDocument, m: &codec::entities::MultiLeader) -> Vec<String> {
    use codec::entities::{LeaderContentType, MultiLeaderPathType};
    use codec::objects::ObjectType;
    let leader_type = match m.path_type {
        MultiLeaderPathType::StraightLineSegments => "StraightLeader",
        MultiLeaderPathType::Spline => "SplineLeader",
        MultiLeaderPathType::Invisible => "Invisible",
    };
    let content = match m.content_type {
        LeaderContentType::None => "NoneContent",
        LeaderContentType::Block => "BlockContent",
        LeaderContentType::MText => "MTextContent",
        LeaderContentType::Tolerance => "ToleranceContent",
    };
    let mut lines = vec![
        crate::tf!("Leader Type: {}", leader_type).into_owned(),
        crate::tf!("Content Type: {}", content).into_owned(),
        crate::tf!("Landing: {}", if m.enable_landing { "ON" } else { "OFF" }).into_owned(),
    ];
    for root in &m.context.leader_roots {
        lines.push(crate::tf!("Leader Number: {}", root.leader_index).into_owned());
        for line in &root.lines {
            lines.extend(
                line.points.iter().map(|p| crate::tf!("Vertex: {}", list_xyz(p.x, p.y, p.z)).into_owned()),
            );
        }
    }
    let style = m
        .style_handle
        .and_then(|handle| match document.objects.get(&handle) {
            Some(ObjectType::MultiLeaderStyle(style)) => Some(style.name.clone()),
            _ => None,
        })
        .unwrap_or_else(|| document.header.current_mleader_style_name.clone());
    lines.push(crate::tf!("Multileader style: {}", style).into_owned());
    lines.push(crate::tf!("Annotative: {}", crate::t!("No")).into_owned());
    lines
}

/// A block reference as AutoCAD lists it: its block name, insertion point, scales
/// and rotation, the drawing's insertion units, and whether it scales uniformly
/// and may be exploded. TYREX keeps no per-block units, so the unit conversion is
/// 1 (the block takes the drawing's units). The scale and explode flags are the
/// block definition's own; a reference to a block the drawing does not define
/// reads as a plain insert (uniform scale No, explodable Yes).
pub(crate) fn insert_details(document: &codec::CadDocument, ins: &codec::entities::Insert) -> Vec<String> {
    use crate::entities::common::format_angle;
    let definition = document.block_records.get(&ins.block_name);
    let scale_uniformly = definition.is_some_and(|record| record.scale_uniformly);
    let explodable = definition.is_none_or(|record| record.explodable);
    let p = ins.insert_point;
    vec![
        crate::tf!("Block Name: \"{}\"", document.display_block_name(ins)).into_owned(),
        crate::tf!("at point, {}", list_xyz(p.x, p.y, p.z)).into_owned(),
        crate::tf!("X scale factor: {}", list_number(ins.x_scale())).into_owned(),
        crate::tf!("Y scale factor: {}", list_number(ins.y_scale())).into_owned(),
        crate::tf!("rotation angle: {}", format_angle(ins.rotation)).into_owned(),
        crate::tf!("Z scale factor: {}", list_number(ins.z_scale())).into_owned(),
        crate::tf!(
            "InsUnits: {}",
            crate::app::properties::insunits_name(document.header.insertion_units)
        )
        .into_owned(),
        crate::tf!("Unit conversion: {}", list_number(1.0)).into_owned(),
        crate::tf!("Scale uniformly: {}", if scale_uniformly { crate::t!("Yes") } else { crate::t!("No") }).into_owned(),
        crate::tf!("Allow exploding: {}", if explodable { crate::t!("Yes") } else { crate::t!("No") }).into_owned(),
    ]
}

/// An attribute (ATTRIB) inside a block reference, as AutoCAD lists it: its style
/// and typeface, insertion point, height, value, tag, rotation, width factor,
/// obliquing angle, flags and text generation.
fn attribute_details(document: &codec::CadDocument, a: &codec::entities::AttributeEntity) -> Vec<String> {
    use crate::entities::common::{format_angle, format_length};
    let p = a.insertion_point;
    vec![
        crate::tf!("Style = \"{}\"", a.text_style).into_owned(),
        crate::tf!("Annotative: {}", crate::t!("No")).into_owned(),
        crate::tf!("Typeface = {}", style_typeface(document, &a.text_style)).into_owned(),
        crate::tf!("start point, {}", list_xyz(p.x, p.y, p.z)).into_owned(),
        crate::tf!("height {}", format_length(a.height)).into_owned(),
        crate::tf!("value {}", a.value).into_owned(),
        crate::tf!("tag {}", a.tag).into_owned(),
        crate::tf!("rotation angle {}", format_angle(a.rotation)).into_owned(),
        crate::tf!("width scale factor {}", list_number(a.width_factor)).into_owned(),
        crate::tf!("obliquing angle {}", format_angle(a.oblique_angle)).into_owned(),
        crate::tf!("flags {}", attribute_flags_text(a.flags)).into_owned(),
        crate::tf!("generation {}", attribute_generation_text(a.text_generation_flags)).into_owned(),
    ]
}

/// An attribute definition (ATTDEF) as AutoCAD lists it: the same fields as an
/// attribute, with its default value and prompt in place of its value.
fn attribute_definition_details(
    document: &codec::CadDocument,
    d: &codec::entities::AttributeDefinition,
) -> Vec<String> {
    use crate::entities::common::{format_angle, format_length};
    let p = d.insertion_point;
    vec![
        crate::tf!("Style = \"{}\"", d.text_style).into_owned(),
        crate::tf!("Annotative: {}", crate::t!("No")).into_owned(),
        crate::tf!("Typeface = {}", style_typeface(document, &d.text_style)).into_owned(),
        crate::tf!("start point, {}", list_xyz(p.x, p.y, p.z)).into_owned(),
        crate::tf!("height {}", format_length(d.height)).into_owned(),
        crate::tf!("default {}", d.default_value).into_owned(),
        crate::tf!("prompt {}", d.prompt).into_owned(),
        crate::tf!("tag {}", d.tag).into_owned(),
        crate::tf!("rotation angle {}", format_angle(d.rotation)).into_owned(),
        crate::tf!("width scale factor {}", list_number(d.width_factor)).into_owned(),
        crate::tf!("obliquing angle {}", format_angle(d.oblique_angle)).into_owned(),
        crate::tf!("flags {}", attribute_flags_text(d.flags)).into_owned(),
        crate::tf!("generation {}", attribute_generation_text(d.text_generation_flags)).into_owned(),
    ]
}

/// The font file of a text style, which AutoCAD shows as the typeface.
fn style_typeface(document: &codec::CadDocument, style: &str) -> String {
    document
        .text_styles
        .get(style)
        .map(|style| style.font_file.clone())
        .unwrap_or_default()
}

/// An attribute's flags as AutoCAD names them: normal when none is set.
fn attribute_flags_text(flags: codec::entities::AttributeFlags) -> String {
    let mut names: Vec<&str> = Vec::new();
    if flags.invisible {
        names.push("invisible");
    }
    if flags.constant {
        names.push("constant");
    }
    if flags.verify {
        names.push("verify");
    }
    if flags.preset {
        names.push("preset");
    }
    if names.is_empty() {
        "normal".to_string()
    } else {
        names.join(", ")
    }
}

/// An attribute's text generation: bit 2 mirrors it backward, bit 4 turns it upside down.
fn attribute_generation_text(generation: i16) -> &'static str {
    match (generation & 2 != 0, generation & 4 != 0) {
        (false, false) => "normal",
        (true, false) => "backward",
        (false, true) => "upside down",
        (true, true) => "backward, upside down",
    }
}

/// The lower and upper corners of an entity's bounding box, when it has a finite one.
/// A polyline's LIST lines: open or closed space, its length (its perimeter when
/// closed) when it can be measured, and each vertex.
fn polyline_vertex_details(
    closed: bool,
    perimeter_or_length: Option<f64>,
    vertices: impl Iterator<Item = codec::types::Vector3>,
) -> Vec<String> {
    use crate::entities::common::format_length;
    let mut lines = vec![if closed {
        crate::t!("Closed space").into_owned()
    } else {
        crate::t!("Open space").into_owned()
    }];
    match perimeter_or_length {
        Some(length) if closed => lines.push(crate::tf!("perimeter {}", format_length(length)).into_owned()),
        Some(length) => lines.push(crate::tf!("length {}", format_length(length)).into_owned()),
        None => lines.push(crate::t!("not measurable").into_owned()),
    }
    lines.extend(vertices.map(|q| crate::tf!("at point, {}", list_xyz(q.x, q.y, q.z)).into_owned()));
    lines
}

fn bounding_box_lines(entity: &codec::EntityType) -> Vec<String> {
    let (min, max) = crate::scene::convert::tess::entity_bounds(entity);
    if !min.iter().chain(max.iter()).all(|v| v.is_finite()) {
        return Vec::new();
    }
    vec![
        crate::tf!("Bounding Box: Lower Bound {}", list_xyz(min[0], min[1], min[2])).into_owned(),
        crate::tf!("Upper Bound {}", list_xyz(max[0], max[1], max[2])).into_owned(),
    ]
}

/// A helix as AutoCAD lists it: its position, length, radii, turns, step and axis.
/// A TYREX helix has one radius, so its top radius is its base radius. Its length
/// is the turns times the length of one turn: a circle of the radius rising one step.
fn helix_details(h: &codec::entities::Helix) -> Vec<String> {
    use crate::entities::common::format_length;
    let (radius, step, turns) = (h.radius, h.turn_height, h.turns);
    let circumference = 2.0 * std::f64::consts::PI * radius;
    let length = turns * (circumference * circumference + step * step).sqrt();
    let (base, axis) = (h.axis_base_point, h.axis_vector);
    vec![
        crate::tf!("Position: {}", list_xyz(base.x, base.y, base.z)).into_owned(),
        crate::tf!("Length: {}", format_length(length)).into_owned(),
        crate::tf!("Base radius: {}", format_length(radius)).into_owned(),
        crate::tf!("Top radius: {}", format_length(radius)).into_owned(),
        crate::tf!("Turns: {}", list_number(turns)).into_owned(),
        crate::tf!("Step Dist: {}", format_length(step)).into_owned(),
        crate::tf!("Axis: {}", list_xyz(axis.x, axis.y, axis.z)).into_owned(),
    ]
}

/// The space a LIST block names: model space, or a paper-space layout by name.
enum ListSpace {
    Model,
    Paper(String),
}

/// What a LIST or DBLIST reads from the whole drawing, read once per command
/// rather than once per object: the array dependencies, the model-space block
/// and the layout names by paper-space block.
struct ListIndex {
    arrays: crate::scene::array_assoc::ArrayIndex,
    model_space: Option<codec::Handle>,
    layout_names: std::collections::HashMap<codec::Handle, String>,
}

impl ListIndex {
    fn new(document: &codec::CadDocument) -> Self {
        use codec::objects::ObjectType;
        let mut layout_names = std::collections::HashMap::new();
        for object in document.objects.values() {
            if let ObjectType::Layout(layout) = object {
                layout_names.entry(layout.block_record).or_insert_with(|| layout.name.clone());
            }
        }
        Self {
            arrays: crate::scene::array_assoc::ArrayIndex::new(document),
            model_space: document.block_records.get("*Model_Space").map(|record| record.handle),
            layout_names,
        }
    }

    /// The space an entity is in. An entity owned by a layout's paper-space block
    /// is paper space; any other owner, including none, is model space.
    fn space(&self, owner: codec::Handle) -> ListSpace {
        if owner.is_null() || self.model_space == Some(owner) {
            return ListSpace::Model;
        }
        self.layout_names.get(&owner).cloned().map_or(ListSpace::Model, ListSpace::Paper)
    }

    /// The array a model-space INSERT is, if it is one.
    fn array(&self, document: &codec::CadDocument, insert: codec::Handle) -> Option<crate::scene::array_assoc::ArrayRecord> {
        crate::scene::array_assoc::read_associative_array_indexed(document, &self.arrays, insert)
    }

    /// LIST's name for an entity; an associative array is an ARRAY, not a block
    /// reference, as AutoCAD lists it.
    fn type_name(&self, document: &codec::CadDocument, entity: &codec::EntityType) -> &'static str {
        if let codec::EntityType::Insert(ins) = entity {
            if self.array(document, ins.common.handle).is_some() {
                return "ARRAY";
            }
        }
        list_type_name(entity)
    }
}

/// Says how many lines of a listing the command history has already dropped,
/// so the listing never looks complete when it is not.
fn push_left_out_notice(command_line: &mut crate::ui::command_line::CommandLine, command: &str, dropped_before: usize) {
    let left_out = command_line.lines_left_out().saturating_sub(dropped_before);
    if left_out > 0 {
        let limit = crate::ui::command_line::MAX_HISTORY;
        command_line.push_info(
            crate::tf!(
                "{command}: {left_out} lines of this listing are not in the command history, which keeps {limit} lines.", command = command, left_out = left_out, limit = limit
            )
            .as_ref(),
        );
    }
}

/// The first line of a LIST block: the type name at column 18, then the layer.
/// The layer sits at column 28, or two spaces after a longer type name.
fn list_head_line(type_name: &str, layer: &str) -> String {
    let layer_column = (18 + type_name.len() + 2).max(28);
    format!(
        "{:18}{type_name}{:pad$}{}",
        "",
        "",
        crate::tf!("Layer: \"{}\"", layer).into_owned(),
        pad = layer_column - 18 - type_name.len()
    )
}

/// The space line (and, for paper space, the layout line) of a LIST block.
fn list_space_lines(space: &ListSpace) -> Vec<String> {
    match space {
        ListSpace::Model => vec![format!("{:28}{}", "", crate::tf!("Space: {}", "Model space").into_owned())],
        ListSpace::Paper(layout) => vec![
            format!("{:28}{}", "", crate::tf!("Space: {}", "Paper space").into_owned()),
            format!("{:27}{}", "", crate::tf!("Layout: {}", layout).into_owned()),
        ],
    }
}

/// An index colour's name, for the colours AutoCAD names.
fn color_index_name(index: u8) -> Option<&'static str> {
    match index {
        1 => Some("red"),
        2 => Some("yellow"),
        3 => Some("green"),
        4 => Some("cyan"),
        5 => Some("blue"),
        6 => Some("magenta"),
        7 => Some("white"),
        _ => None,
    }
}

/// A colour as the LIST block shows it.
fn list_color_text(color: &codec::types::Color) -> String {
    use codec::types::Color;
    match color {
        Color::ByLayer => "BYLAYER".to_string(),
        Color::ByBlock => "BYBLOCK".to_string(),
        Color::None => "NONE".to_string(),
        Color::Index(index) => match color_index_name(*index) {
            Some(name) => format!("{index} ({name})"),
            None => index.to_string(),
        },
        Color::Rgb { r, g, b } => format!("RGB {r},{g},{b}"),
    }
}

/// A linetype as the LIST block shows it: an empty or ByLayer linetype is BYLAYER.
fn list_linetype_text(linetype: &str) -> String {
    if linetype.is_empty() || linetype.eq_ignore_ascii_case("ByLayer") {
        "BYLAYER".to_string()
    } else if linetype.eq_ignore_ascii_case("ByBlock") {
        "BYBLOCK".to_string()
    } else {
        linetype.to_string()
    }
}

/// A line weight in millimetres, as the LIST block shows it.
fn list_lineweight_text(weight: &codec::types::LineWeight) -> String {
    use codec::types::LineWeight;
    match weight.millimeters() {
        Some(mm) => format!("{mm:.2} mm"),
        None => match weight {
            LineWeight::ByBlock => "BYBLOCK".to_string(),
            LineWeight::Default => "DEFAULT".to_string(),
            _ => "BYLAYER".to_string(),
        },
    }
}

/// A transparency as the LIST block shows it: a percentage of transparency.
fn list_transparency_text(transparency: &codec::types::Transparency) -> String {
    use codec::types::Transparency;
    match transparency {
        Transparency::ByBlock => "BYBLOCK".to_string(),
        Transparency::ByLayer => "BYLAYER".to_string(),
        Transparency::Explicit(_) => format!("{:.0}", transparency.as_percent() * 100.0),
    }
}

/// One entity's LIST block, laid out as AutoCAD lays it out: the type name and
/// layer, the space (and layout), the colour and linetype when either is not
/// ByLayer, the lineweight and transparency when they are not ByLayer, the handle,
/// then the detail lines.
fn list_block(
    type_name: &str,
    common: &codec::entities::EntityCommon,
    space: &ListSpace,
    details: &[String],
) -> String {
    let rows: Vec<String> = details
        .iter()
        .map(|detail| format!("    {detail}"))
        .collect();
    list_block_rows(type_name, common, space, &rows, Some(common.handle))
}

/// `list_block` with its detail rows already laid out, for the rows AutoCAD sets at
/// their own columns, such as a polyline's. `handle` is the handle line, when the
/// object's handle is known.
fn list_block_rows(
    type_name: &str,
    common: &codec::entities::EntityCommon,
    space: &ListSpace,
    rows: &[String],
    handle: Option<codec::Handle>,
) -> String {
    let mut lines = vec![list_head_line(type_name, &common.layer)];
    lines.extend(list_space_lines(space));
    let linetype = list_linetype_text(&common.linetype);
    if !matches!(common.color, codec::types::Color::ByLayer) || linetype != "BYLAYER" {
        lines.push(format!(
            "{:19}{}",
            "",
            crate::tf!("Color: {}    Linetype: \"{}\"", list_color_text(&common.color), linetype).into_owned()
        ));
    }
    if !matches!(common.line_weight, codec::types::LineWeight::ByLayer) {
        lines.push(format!(
            "{:19}{}",
            "",
            crate::tf!("LineWeight: {}", list_lineweight_text(&common.line_weight)).into_owned()
        ));
    }
    if !matches!(common.transparency, codec::types::Transparency::ByLayer) {
        lines.push(format!(
            "{:19}{}",
            "",
            crate::tf!("Transparency: {}", list_transparency_text(&common.transparency)).into_owned()
        ));
    }
    if let Some(handle) = handle {
        lines.push(format!(
            "{:19}{}",
            "",
            crate::tf!("Handle = {:x}", handle.value()).into_owned()
        ));
    }
    let mut block = lines.join("\n");
    for row in rows {
        block.push('\n');
        block.push_str(row);
    }
    block
}

/// One polyline detail row as AutoCAD sets it: the label right-aligned at column 18
/// and the value at column 28. A row without a value is only its label.
fn polyline_row(label: &str, value: &str) -> String {
    if value.is_empty() {
        format!("{label:>18}")
    } else if value.chars().count() >= 10 {
        format!("{label:>18} {value}")
    } else {
        format!("{label:>18}{value:>10}")
    }
}

/// The LIST output of one entity, as AutoCAD writes it: its block, then for a
/// polyline its vertices and END SEQUENCE, then a block reference's attributes.
/// LIST and DBLIST both write entities through here, so they lay them out alike.
fn list_entity_output(
    document: &codec::CadDocument,
    index: &ListIndex,
    entity: &codec::EntityType,
) -> String {
    match entity {
        codec::EntityType::LwPolyline(_) => list_lwpolyline_output(document, index, entity),
        codec::EntityType::Polyline2D(p) => list_heavy_polyline_output(document, index, entity, p),
        _ => {
            let details = entity_list_details(document, index, entity);
            let space = index.space(entity.common().owner_handle);
            let mut block = list_block(
                index.type_name(document, entity),
                entity.common(),
                &space,
                &details,
            );
            for extra in attribute_list_blocks(document, index, entity) {
                block.push('\n');
                block.push_str(&extra);
            }
            block
        }
    }
}

/// A light LWPOLYLINE as AutoCAD lists it: whether it is open, its constant width,
/// its area and length (the area of a closed one, its perimeter), then a blank line
/// and each vertex as an "at point" row.
fn list_lwpolyline_output(
    document: &codec::CadDocument,
    index: &ListIndex,
    entity: &codec::EntityType,
) -> String {
    use crate::entities::common::{format_area, format_length};
    use crate::modules::draw::inquiry::area::{AreaCommand, AreaMeasurement};
    let codec::EntityType::LwPolyline(p) = entity else {
        return String::new();
    };
    let measured = AreaCommand::entity_measurement(entity);
    let mut rows = vec![polyline_row(
        if p.is_closed { "Closed" } else { "Open" },
        "",
    )];
    rows.push(polyline_row(
        "Constant width",
        &format_length(p.constant_width),
    ));
    match measured {
        Some(AreaMeasurement {
            area,
            perimeter: Some(length),
        }) => {
            rows.push(polyline_row("area", &format_area(area)));
            rows.push(if p.is_closed {
                polyline_row("perimeter", &format_length(length))
            } else {
                polyline_row("length", &format_length(length))
            });
        }
        _ => rows.push(polyline_row(crate::t!("not measurable").as_ref(), "")),
    }
    rows.push(String::new());
    rows.extend(p.vertices.iter().map(|v| {
        format!(
            "{:>18}  X={:>9}  Y={:>9}  Z={:>9}",
            "at point",
            format_length(v.location.x),
            format_length(v.location.y),
            format_length(p.elevation)
        )
    }));
    let space = index.space(p.common.owner_handle);
    list_block_rows(
        index.type_name(document, entity),
        &p.common,
        &space,
        &rows,
        Some(p.common.handle),
    )
}

/// A heavy 2D POLYLINE as AutoCAD lists it: its block (curve kind, widths, area and
/// length), then each VERTEX as its own block, then the END SEQUENCE. A vertex's
/// control or fit kind and, for an arc that starts there, its bulge, centre, radius
/// and angles follow its widths (counter-clockwise: a negative bulge runs from its
/// second end to its first). Each VERTEX and the END SEQUENCE carry the handle the
/// model keeps for them, as AutoCAD lists it.
fn list_heavy_polyline_output(
    document: &codec::CadDocument,
    index: &ListIndex,
    entity: &codec::EntityType,
    p: &codec::entities::Polyline2D,
) -> String {
    use crate::entities::common::{format_area, format_direction, format_length};
    use crate::modules::draw::inquiry::area::{AreaCommand, AreaMeasurement};
    use codec::entities::polyline::VertexFlags;
    let measured = AreaCommand::entity_measurement(entity);
    let closed = p.flags.is_closed();
    let kind = match (closed, p.flags.is_spline_fit()) {
        (false, false) => crate::t!("Open").into_owned(),
        (true, false) => crate::t!("Closed").into_owned(),
        (false, true) => crate::t!("Open spline").into_owned(),
        (true, true) => crate::t!("Closed spline").into_owned(),
    };
    let mut rows = vec![polyline_row(&kind, "")];
    rows.push(polyline_row(
        "starting width",
        &format_length(p.start_width),
    ));
    rows.push(polyline_row("ending width", &format_length(p.end_width)));
    match measured {
        Some(AreaMeasurement {
            area,
            perimeter: Some(length),
        }) => {
            rows.push(polyline_row("area", &format_area(area)));
            rows.push(if closed {
                polyline_row("perimeter", &format_length(length))
            } else {
                polyline_row("length", &format_length(length))
            });
        }
        _ => rows.push(polyline_row(crate::t!("not measurable").as_ref(), "")),
    }
    let space = index.space(p.common.owner_handle);
    let mut out = list_block_rows(
        index.type_name(document, entity),
        &p.common,
        &space,
        &rows,
        Some(p.common.handle),
    );

    // Each vertex is its own object on the polyline's layer, in the polyline's space.
    let mut vertex_common = codec::entities::EntityCommon::new();
    vertex_common.layer = p.common.layer.clone();
    let count = p.vertices.len();
    for (index_of, vertex) in p.vertices.iter().enumerate() {
        let mut vrows = vec![format!(
            "{:>25} X={:>9}  Y={:>9}  Z={:>9}",
            "at point,",
            format_length(vertex.location.x),
            format_length(vertex.location.y),
            format_length(p.elevation)
        )];
        vrows.push(polyline_row(
            "starting width",
            &format_length(vertex.start_width),
        ));
        vrows.push(polyline_row(
            "ending width",
            &format_length(vertex.end_width),
        ));
        let flags = vertex.flags.bits();
        if flags & VertexFlags::SPLINE_CONTROL.bits() != 0 {
            vrows.push(format!(
                "{:>18}",
                crate::t!("(Spline control point)").as_ref()
            ));
        } else if flags & VertexFlags::SPLINE_VERTEX.bits() != 0 {
            vrows.push(format!(
                "{:>18}",
                crate::t!("(Inserted by spline fitting)").as_ref()
            ));
        } else if flags & VertexFlags::EXTRA_VERTEX.bits() != 0 {
            vrows.push(format!(
                "{:>18}",
                crate::t!("(Inserted by curve fitting)").as_ref()
            ));
        }
        // The arc that starts here runs to the next vertex (the first one after the
        // last, for a closed polyline).
        let next = if index_of + 1 < count {
            Some(index_of + 1)
        } else if closed {
            Some(0)
        } else {
            None
        };
        if let (true, Some(next)) = (vertex.bulge != 0.0, next) {
            let to = &p.vertices[next].location;
            let from = [vertex.location.x, vertex.location.y];
            if let Some(arc) =
                crate::entities::common::BulgeArc::from_bulge(from, [to.x, to.y], vertex.bulge)
            {
                let (start, end) = if vertex.bulge > 0.0 {
                    (arc.start_angle, arc.end_angle)
                } else {
                    (arc.end_angle, arc.start_angle)
                };
                vrows.push(polyline_row("bulge", &list_number(vertex.bulge)));
                vrows.push(polyline_row(
                    "center",
                    &list_xyz(arc.center[0], arc.center[1], p.elevation),
                ));
                vrows.push(polyline_row("radius", &format_length(arc.radius)));
                vrows.push(polyline_row("start angle", &format_direction(start)));
                vrows.push(polyline_row("end angle", &format_direction(end)));
            }
        }
        out.push_str("\n\n");
        out.push_str(&list_block_rows(
            "VERTEX",
            &vertex_common,
            &space,
            &vrows,
            (!vertex.handle.is_null()).then_some(vertex.handle),
        ));
    }
    out.push_str("\n\n");
    let seqend = p.seqend_handle.filter(|handle| !handle.is_null());
    out.push_str(&end_sequence_block(&p.common.layer, seqend, &space));
    out
}

/// The END SEQUENCE block that closes a block reference's attributes.
fn end_sequence_block(layer: &str, handle: Option<codec::Handle>, space: &ListSpace) -> String {
    let mut lines = vec![list_head_line("END SEQUENCE", layer)];
    lines.extend(list_space_lines(space));
    if let Some(handle) = handle {
        lines.push(format!("{:19}{}", "", crate::tf!("Handle = {:x}", handle.value()).into_owned()));
    }
    lines.join("\n")
}

/// The blocks LIST writes after a block reference that has attributes: each
/// attribute as its own object, then AutoCAD's END SEQUENCE line.
fn attribute_list_blocks(document: &codec::CadDocument, index: &ListIndex, entity: &codec::EntityType) -> Vec<String> {
    let codec::EntityType::Insert(ins) = entity else {
        return Vec::new();
    };
    if ins.attributes.is_empty() {
        return Vec::new();
    }
    let space = index.space(ins.common.owner_handle);
    let mut blocks: Vec<String> = ins
        .attributes
        .iter()
        .map(|attribute| list_block("ATTRIBUTE", &attribute.common, &space, &attribute_details(document, attribute)))
        .collect();
    blocks.push(end_sequence_block(&ins.common.layer, ins.seqend_handle, &space));
    blocks
}

/// LIST's coordinate triple, each coordinate at LUPREC places.
/// The name LIST and DBLIST head an entity with: AutoCAD's, which for a heavy
/// 2D polyline is POLYLINE.
/// One LIST line of an array: the label right-aligned as AutoCAD sets them.
fn array_list_row(label: &str, value: &str) -> String {
    format!("{:>26} {}", format!("{label}:"), value)
}

/// LIST's lines for an associative array: its type, base point, counts and
/// spacings, as AutoCAD lists them for the same array.
fn array_details(record: &crate::scene::array_assoc::ArrayRecord) -> Vec<String> {
    use crate::entities::common::format_length;
    use crate::scene::array_assoc::ArrayParams;
    let yes_no = |on: bool| if on { "Yes" } else { "No" };
    let mut lines = Vec::new();
    match &record.params {
        ArrayParams::Rectangular {
            columns,
            rows,
            levels,
            column_spacing,
            row_spacing,
            row_elevation,
            level_spacing,
            angle,
        } => {
            lines.push(array_list_row("Array type", "Rectangular"));
            lines.push(array_list_row(
                "Base point",
                &list_xyz(record.base.x, record.base.y, record.base.z),
            ));
            lines.push(array_list_row("Number of columns", &columns.to_string()));
            lines.push(array_list_row("Column spacing", &format_length(*column_spacing)));
            lines.push(array_list_row("Number of rows", &rows.to_string()));
            lines.push(array_list_row("Row spacing", &format_length(*row_spacing)));
            lines.push(array_list_row("Row elevation increment", &format_length(*row_elevation)));
            lines.push(array_list_row("Number of levels", &levels.to_string()));
            lines.push(array_list_row("Level spacing", &format_length(*level_spacing)));
            let axes = (angle.to_degrees() + 90.0).rem_euclid(360.0);
            lines.push(array_list_row("Included axis angle", &format!("{axes:.0}")));
        }
        ArrayParams::Polar {
            items,
            fill_angle,
            rows,
            row_spacing,
            row_elevation,
            levels,
            level_spacing,
            rotate_items,
            axis,
            ..
        } => {
            let centre = record.anchor;
            // The radius is the distance from the axis of rotation.
            let offset = record.base - centre;
            let radius = (offset - *axis * offset.dot(*axis)).length();
            lines.push(array_list_row("Array type", "Polar"));
            lines.push(array_list_row(
                "Base point",
                &list_xyz(record.base.x, record.base.y, record.base.z),
            ));
            lines.push(array_list_row(
                "Center point",
                &list_xyz(centre.x, centre.y, centre.z),
            ));
            lines.push(array_list_row("Radius", &format_length(radius)));
            lines.push(array_list_row(
                "Direction",
                if *fill_angle >= 0.0 { "CCW" } else { "CW" },
            ));
            lines.push(array_list_row("Number of items", &items.to_string()));
            let between = crate::scene::array_assoc::polar_angle_between(*items, *fill_angle);
            lines.push(array_list_row("Angle between items", &format!("{:.0}", between.to_degrees())));
            lines.push(array_list_row("Fill angle", &format!("{:.0}", fill_angle.to_degrees())));
            lines.push(array_list_row("Number of rows", &rows.to_string()));
            lines.push(array_list_row("Row spacing", &format_length(*row_spacing)));
            lines.push(array_list_row("Row elevation increment", &format_length(*row_elevation)));
            lines.push(array_list_row("Number of levels", &levels.to_string()));
            lines.push(array_list_row("Level spacing", &format_length(*level_spacing)));
            lines.push(array_list_row("Rotate objects", yes_no(*rotate_items)));
        }
        ArrayParams::Path {
            items,
            item_spacing,
            rows,
            row_spacing,
            row_elevation,
            levels,
            level_spacing,
            align_items,
            divide,
            maintain_z,
            tangent: _,
            path: _,
        } => {
            lines.push(array_list_row("Array type", "Path"));
            lines.push(array_list_row(
                "Z direction",
                if *maintain_z { "Maintained" } else { "Path" },
            ));
            lines.push(array_list_row("Method", if *divide { "Divide" } else { "Measure" }));
            lines.push(array_list_row(
                "Base point",
                &list_xyz(record.base.x, record.base.y, record.base.z),
            ));
            lines.push(array_list_row("Number of items", &items.to_string()));
            lines.push(array_list_row("Item spacing", &format_length(*item_spacing)));
            lines.push(array_list_row("Start offset", &format_length(0.0)));
            lines.push(array_list_row("End offset", &format_length(0.0)));
            lines.push(array_list_row("Number of rows", &rows.to_string()));
            lines.push(array_list_row("Row spacing", &format_length(*row_spacing)));
            lines.push(array_list_row("Row elevation increment", &format_length(*row_elevation)));
            lines.push(array_list_row("Number of levels", &levels.to_string()));
            lines.push(array_list_row("Level spacing", &format_length(*level_spacing)));
            lines.push(array_list_row("Align items", yes_no(*align_items)));
        }
    }
    lines
}

fn list_type_name(entity: &codec::EntityType) -> &'static str {
    match entity {
        codec::EntityType::Polyline2D(_) => "POLYLINE",
        // A TRACE is stored as a solid with its own type code; AutoCAD names it TRACE.
        codec::EntityType::Solid(s) if s.is_trace => "TRACE",
        // AutoCAD's own name for a block reference.
        codec::EntityType::Insert(_) => "BLOCK REFERENCE",
        codec::EntityType::Face3D(_) => "3D FACE",
        codec::EntityType::AttributeDefinition(_) => "ATTRIBUTE DEFINITION",
        // A 3D polyline is a POLYLINE to AutoCAD's LIST, as a heavy 2D one is.
        codec::EntityType::Polyline3D(_) => "POLYLINE",
        _ => crate::entities::names::dxf_name(entity),
    }
}

fn list_xyz(x: f64, y: f64, z: f64) -> String {
    use crate::entities::common::format_length;
    format!("X={} Y={} Z={}", format_length(x), format_length(y), format_length(z))
}

/// A dimensionless number, such as a hatch scale, at LUPREC places.
fn list_number(value: f64) -> String {
    let places = crate::entities::common::unit_context().luprec.clamp(0, 15) as usize;
    format!("{value:.places$}")
}

/// A moment or product of inertia at LUPREC places, without a negative zero.
fn moment_text(value: f64) -> String {
    crate::entities::common::without_negative_zero(list_number(value))
}

/// MASSPROP's report of one region in AutoCAD's layout: the area, perimeter, the
/// bounds and centroid, the moments and product of inertia about the drawing's
/// axes through the origin, the radii of gyration, and the principal moments about
/// the centroid with their directions. Numbers are at LUPREC places.
fn region_mass_lines(mass: &crate::modules::draw::inquiry::mass_props::RegionMass) -> Vec<String> {
    let [[min_x, min_y], [max_x, max_y]] = mass.bounds;
    let [centroid_x, centroid_y] = mass.centroid;
    let [moment_x, moment_y] = mass.moments_of_inertia();
    let [radius_x, radius_y] = mass.radii_of_gyration();
    let mut lines = vec![
        "----------------   REGIONS   ----------------".to_string(),
        format!("{:<25}{}", "Area:", moment_text(mass.area)),
        format!("{:<25}{}", "Perimeter:", moment_text(mass.perimeter)),
        format!("{:<22}X: {}  --  {}", "Bounding box:", moment_text(min_x), moment_text(max_x)),
        format!("{:<22}Y: {}  --  {}", "", moment_text(min_y), moment_text(max_y)),
        format!("{:<22}X: {}", "Centroid:", moment_text(centroid_x)),
        format!("{:<22}Y: {}", "", moment_text(centroid_y)),
        format!("{:<22}X: {}", "Moments of inertia:", moment_text(moment_x)),
        format!("{:<22}Y: {}", "", moment_text(moment_y)),
        format!("{:<21}XY: {}", "Product of inertia:", moment_text(mass.product_of_inertia())),
        format!("{:<22}X: {}", "Radii of gyration:", moment_text(radius_x)),
        format!("{:<22}Y: {}", "", moment_text(radius_y)),
        "Principal moments and X-Y directions about centroid:".to_string(),
    ];
    for (label, (moment, direction)) in ["I", "J"].into_iter().zip(mass.principal_moments()) {
        lines.push(format!(
            "{:<22}{label}: {} along [{} {}]",
            "",
            moment_text(moment),
            moment_text(direction[0]),
            moment_text(direction[1])
        ));
    }
    lines
}

/// MASSPROP's report of one solid whose inertia the kernel computes exactly.
fn solid_mass_lines(props: &kernel::brep::MassProperties) -> Vec<String> {
    use crate::entities::common::{format_length};
    let c = props.centroid;
    let mut lines = vec![
        crate::t!("Solid").into_owned(),
        format!("  {} {}", crate::t!("Volume:"), moment_text(props.volume)),
        format!("  {} {}", crate::t!("Centroid:"), list_xyz(c[0], c[1], c[2])),
        format!(
            "  {} X={} Y={} Z={}",
            crate::t!("Moments of inertia:"),
            moment_text(props.moment_of_inertia[0]),
            moment_text(props.moment_of_inertia[1]),
            moment_text(props.moment_of_inertia[2])
        ),
        format!(
            "  {} XY={} YZ={} ZX={}",
            crate::t!("Product of inertia:"),
            moment_text(props.product_of_inertia[0]),
            moment_text(props.product_of_inertia[1]),
            moment_text(props.product_of_inertia[2])
        ),
        format!(
            "  {} X={} Y={} Z={}",
            crate::t!("Radii of gyration:"),
            format_length(props.radii_of_gyration[0]),
            format_length(props.radii_of_gyration[1]),
            format_length(props.radii_of_gyration[2])
        ),
        format!("  {}", crate::t!("Principal moments and X-Y-Z directions about centroid:")),
    ];
    for axis in 0..3 {
        let d = &props.principal_directions[axis * 3..axis * 3 + 3];
        lines.push(format!(
            "    {}={} along [{} {} {}]",
            ["I", "J", "K"][axis],
            moment_text(props.principal_moments[axis]),
            moment_text(d[0]),
            moment_text(d[1]),
            moment_text(d[2])
        ));
    }
    lines
}

/// The detail lines of a listing, each on its own line under the header.


// ── CAL — arithmetic expression evaluator ──────────────────────────────────
// A small recursive-descent parser: + - * / ^, parentheses, signs, decimal and
// power-of-ten numbers, pi and e, and the one-argument functions in
// `apply_function`. Self-contained (no external dependency).
fn arith_eval(expr: &str) -> Result<f64, String> {
    let mut p = ArithParser {
        chars: expr.chars().filter(|c| !c.is_whitespace()).collect(),
        pos: 0,
    };
    let v = p.expr()?;
    if p.pos != p.chars.len() {
        return Err(crate::tf!("unexpected '{}'", p.chars[p.pos]).into_owned());
    }
    if !v.is_finite() {
        return Err(crate::t!("the result is not a finite number").into_owned());
    }
    Ok(v)
}

impl OpenCADStudio {
    /// Open the attribute editor. If a single block with attributes is already
    /// selected it opens directly on that block; otherwise it starts the
    /// block-pick command and opens once a block is chosen (see
    /// `command_driver`). `enhanced` selects EATTEDIT's enhanced editor; false
    /// is ATTEDIT's classic Edit Attributes dialog. ATTMAN / BATTMAN use the
    /// classic one.
    pub(in crate::app) fn open_attedit_dialog(&mut self, enhanced: bool) {
        let i = self.active_tab;
        let selected_attr_insert = {
            let sel = self.tabs[i].scene.selected_entities();
            if sel.len() == 1 {
                let (h, e) = sel[0];
                match e {
                    codec::EntityType::Insert(ins) if !ins.attributes.is_empty() => Some(h),
                    _ => None,
                }
            } else {
                None
            }
        };
        if let Some(handle) = selected_attr_insert {
            self.open_attribute_editor(handle, !enhanced);
        } else {
            self.start_attedit_pick(enhanced);
        }
    }

    /// Start the block-pick command that ATTEDIT / EATTEDIT (and the editor's
    /// Select block button) use. The picked block reopens the editor in the
    /// mode this pick was started in.
    pub(in crate::app) fn start_attedit_pick(&mut self, enhanced: bool) {
        use crate::modules::draw::modify::attedit::AtteditCommand;
        let i = self.active_tab;
        let cmd_obj = if enhanced {
            AtteditCommand::new_enhanced()
        } else {
            AtteditCommand::new()
        };
        self.command_line.push_info(&cmd_obj.prompt());
        self.tabs[i].active_cmd = Some(Box::new(cmd_obj));
    }
}

struct ArithParser {
    chars: Vec<char>,
    pos: usize,
}

impl ArithParser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    // expr = term (('+' | '-') term)*
    fn expr(&mut self) -> Result<f64, String> {
        let mut v = self.term()?;
        while let Some(op) = self.peek() {
            if op == '+' || op == '-' {
                self.pos += 1;
                let rhs = self.term()?;
                v = if op == '+' { v + rhs } else { v - rhs };
            } else {
                break;
            }
        }
        Ok(v)
    }

    // term = unary (('*' | '/') unary)*
    fn term(&mut self) -> Result<f64, String> {
        let mut v = self.unary()?;
        while let Some(op) = self.peek() {
            if op == '*' || op == '/' {
                self.pos += 1;
                let rhs = self.unary()?;
                if op == '/' {
                    if rhs == 0.0 {
                        return Err(crate::t!("division by zero").into_owned());
                    }
                    v /= rhs;
                } else {
                    v *= rhs;
                }
            } else {
                break;
            }
        }
        Ok(v)
    }

    // unary = ('+' | '-') unary | power — a sign binds looser than a power, so -2^2 is -4.
    fn unary(&mut self) -> Result<f64, String> {
        match self.peek() {
            Some('+') => {
                self.pos += 1;
                self.unary()
            }
            Some('-') => {
                self.pos += 1;
                Ok(-self.unary()?)
            }
            _ => self.power(),
        }
    }

    // power = primary ('^' unary)? — right-associative: 2^3^2 is 2^9.
    fn power(&mut self) -> Result<f64, String> {
        let base = self.primary()?;
        if self.peek() == Some('^') {
            self.pos += 1;
            let exponent = self.unary()?;
            return Ok(base.powf(exponent));
        }
        Ok(base)
    }

    // primary = number | name | name '(' expr ')' | '(' expr ')'
    fn primary(&mut self) -> Result<f64, String> {
        match self.peek() {
            Some('(') => {
                self.pos += 1;
                let v = self.expr()?;
                if self.peek() != Some(')') {
                    return Err(crate::t!("missing ')'").into_owned());
                }
                self.pos += 1;
                Ok(v)
            }
            Some(c) if c.is_ascii_digit() || c == '.' => self.number(),
            Some(c) if c.is_ascii_alphabetic() => self.name(),
            Some(c) => Err(crate::tf!("unexpected '{c}'", c = c).into_owned()),
            None => Err(crate::t!("unexpected end of expression").into_owned()),
        }
    }

    // A constant (pi, e) or a function applied to one parenthesised argument.
    fn name(&mut self) -> Result<f64, String> {
        let start = self.pos;
        while self.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
            self.pos += 1;
        }
        let name: String = self.chars[start..self.pos].iter().collect::<String>().to_ascii_lowercase();
        if self.peek() != Some('(') {
            return match name.as_str() {
                "pi" => Ok(std::f64::consts::PI),
                "e" => Ok(std::f64::consts::E),
                _ => Err(crate::tf!("unknown name '{name}'", name = name).into_owned()),
            };
        }
        self.pos += 1;
        let x = self.expr()?;
        if self.peek() != Some(')') {
            return Err(crate::t!("missing ')'").into_owned());
        }
        self.pos += 1;
        apply_function(&name, x)
    }

    fn number(&mut self) -> Result<f64, String> {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if c.is_ascii_digit() || c == '.' {
                self.pos += 1;
            } else {
                break;
            }
        }
        // A power of ten: 1e3, 2.5E-2. An 'e' not followed by digits is left for the caller.
        if matches!(self.peek(), Some('e' | 'E')) {
            let mut look = self.pos + 1;
            if matches!(self.chars.get(look), Some('+' | '-')) {
                look += 1;
            }
            if self.chars.get(look).is_some_and(|c| c.is_ascii_digit()) {
                self.pos = look;
                while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                    self.pos += 1;
                }
            }
        }
        let s: String = self.chars[start..self.pos].iter().collect();
        s.parse::<f64>()
            .map_err(|_| crate::tf!("bad number '{s}'", s = s).into_owned())
    }
}

/// The one-argument functions CAL knows. Trigonometry takes and returns
/// degrees, as QuickCalc does.
fn apply_function(name: &str, x: f64) -> Result<f64, String> {
    Ok(match name {
        "sqrt" if x < 0.0 => return Err(crate::t!("sqrt of a negative number").into_owned()),
        "sqrt" => x.sqrt(),
        "sin" => x.to_radians().sin(),
        "cos" => x.to_radians().cos(),
        "tan" => x.to_radians().tan(),
        "asin" if !(-1.0..=1.0).contains(&x) => {
            return Err(crate::t!("asin needs a value from -1 to 1").into_owned())
        }
        "asin" => x.asin().to_degrees(),
        "acos" if !(-1.0..=1.0).contains(&x) => {
            return Err(crate::t!("acos needs a value from -1 to 1").into_owned())
        }
        "acos" => x.acos().to_degrees(),
        "atan" => x.atan().to_degrees(),
        "ln" if x <= 0.0 => return Err(crate::t!("ln needs a positive number").into_owned()),
        "ln" => x.ln(),
        "log" if x <= 0.0 => return Err(crate::t!("log needs a positive number").into_owned()),
        "log" => x.log10(),
        "exp" => x.exp(),
        "abs" => x.abs(),
        "round" => x.round(),
        "trunc" => x.trunc(),
        other => return Err(crate::tf!("unknown function '{other}'", other = other).into_owned()),
    })
}

/// A CAL result at up to six decimal places, without trailing zeros.
fn cal_result_text(value: f64) -> String {
    let text = format!("{value:.6}");
    let trimmed = text.trim_end_matches('0').trim_end_matches('.');
    if trimmed == "-0" {
        "0".to_string()
    } else {
        trimmed.to_string()
    }
}

/// The REFEDIT and REFSET steps, called from the dispatch arms above. The
/// prompts' state travels in the dispatch strings; the session lives on the tab.
impl OpenCADStudio {
    /// Checks a picked reference before its nesting level is asked: it must be an
    /// INSERT of a block that is not an xref, on an unlocked layer, and no session
    /// may be open. `Err` with an empty message means the refusal was already reported.
    fn refedit_reference_check(
        &mut self,
        i: usize,
        reference: codec::Handle,
    ) -> Result<(), String> {
        if self.tabs[i].refedit_session.is_some() {
            return Err(
                crate::t!("REFEDIT: a session is already active. Use REFCLOSE first.").to_string(),
            );
        }
        let block_name = match self.tabs[i].scene.document.get_entity(reference) {
            Some(codec::EntityType::Insert(insert)) => insert.block_name.clone(),
            _ => return Err(crate::t!("REFEDIT: selected object is not an INSERT.").to_string()),
        };
        if self.reject_locked_edit(i, reference) {
            return Err(String::new());
        }
        self.refedit_block_check(i, &block_name)
    }

    /// The named block must exist, and must be a block of this drawing rather than an xref.
    fn refedit_block_check(&self, i: usize, block_name: &str) -> Result<(), String> {
        let Some(record) = self.tabs[i].scene.document.block_records.get(block_name) else {
            return Err(crate::tf!("REFEDIT: block \"{}\" not found.", block_name).to_string());
        };
        let flags = &record.flags;
        if flags.is_xref_unloaded {
            return Err(
                crate::tf!(
                    "REFEDIT: {block_name} is unloaded; reload it first.",
                    block_name = block_name
                )
                .to_string(),
            );
        }
        if flags.is_xref_overlay || flags.is_external {
            return Err(crate::t!(
                "REFEDIT: in-place editing of an overlay or external reference is not supported yet."
            )
            .to_string());
        }
        // An attached xref is edited as itself and saved to its own file. Content the
        // xref holds (named with the xref's prefix) is not editable yet.
        if !flags.is_xref && block_name.contains('|') {
            return Err(
                crate::t!("REFEDIT: an object inside an xref is not editable yet.").to_string(),
            );
        }
        Ok(())
    }

    /// Opens the working session on the reference's block, or on the block of the nested
    /// reference `level` steps down the chain under `pt`. `select_all` puts every copy in the
    /// working set; otherwise the selection method decides. Everything the session changes
    /// is one undo step, which Save closes and Discard undoes.
    fn refedit_begin_session(
        &mut self,
        i: usize,
        reference: codec::Handle,
        pt: glam::DVec3,
        level: usize,
        select_all: bool,
    ) -> Result<(), String> {
        use crate::modules::draw::modify::refedit::level_transform;
        use codec::{EntityType, Handle};

        self.refedit_reference_check(i, reference)?;
        let chain = if level == 0 {
            vec![reference]
        } else {
            crate::modules::draw::modify::refedit::reference_chain(
                &self.tabs[i].scene,
                reference,
                pt,
            )
        };
        let Some(path) = chain.get(..=level).map(<[Handle]>::to_vec) else {
            return Err(crate::t!("REFEDIT: nesting level is out of range.").to_string());
        };
        let target = path[level];
        let (forward, block_name) = {
            let document = &self.tabs[i].scene.document;
            let Some(forward) = level_transform(document, &path) else {
                return Err(crate::t!("REFEDIT: selected object is not an INSERT.").to_string());
            };
            let block_name = match document.get_entity(target) {
                Some(EntityType::Insert(insert)) => insert.block_name.clone(),
                _ => {
                    return Err(crate::t!("REFEDIT: selected object is not an INSERT.").to_string())
                }
            };
            (forward, block_name)
        };
        let Some(inverse) = crate::modules::draw::modify::refedit::invert_placement(&forward)
        else {
            return Err(crate::t!("REFEDIT: the reference has no inverse placement.").to_string());
        };
        self.refedit_block_check(i, &block_name)?;
        let (br_handle, members): (Handle, Vec<(Handle, EntityType)>) = {
            let document = &self.tabs[i].scene.document;
            let Some(record) = document.block_records.get(&block_name) else {
                return Err(crate::tf!("REFEDIT: block \"{}\" not found.", block_name).to_string());
            };
            let members = record
                .entity_handles
                .iter()
                .filter_map(|h| {
                    let entity = document.get_entity(*h)?;
                    (!matches!(
                        entity,
                        EntityType::Block(_)
                            | EntityType::BlockEnd(_)
                            | EntityType::AttributeDefinition(_)
                    ))
                    .then(|| (*h, entity.clone()))
                })
                .collect::<Vec<_>>();
            (record.handle, members)
        };
        if members.is_empty() {
            return Err(crate::t!("REFEDIT: block is empty.").to_string());
        }

        self.open_refedit_session(
            i,
            &block_name,
            br_handle,
            members,
            forward,
            inverse,
            reference,
            select_all,
            None,
        );
        Ok(())
    }

    /// Starts the session on `block_name` (record `br_handle`, its `members`) placed by
    /// `forward` and brought back by `inverse`: each member is copied into the drawing.
    /// `select_all` puts every copy in the working set; otherwise the copies start
    /// outside it. `reference` is the INSERT that stands for the content outside the
    /// set (NULL for an array source). Everything the session changes is one undo step,
    /// which Save closes and Discard undoes.
    fn open_refedit_session(
        &mut self,
        i: usize,
        block_name: &str,
        br_handle: codec::Handle,
        members: Vec<(codec::Handle, codec::EntityType)>,
        forward: codec::types::Transform,
        inverse: codec::types::Transform,
        reference: codec::Handle,
        select_all: bool,
        array: Option<(codec::Handle, bool)>,
    ) {
        use crate::modules::draw::modify::refedit::{Membership, RefEditSession};
        use codec::Handle;
        use std::collections::{HashMap, HashSet};

        // Everything from here on is part of the session (one undo step). An array's
        // undo group, already open, carries on to the session.
        let owns_undo_group = !self.undo_group_open(i);
        self.begin_undo_group(i);
        let history_start = self.tabs[i].history.undo_stack.len();
        self.push_undo_snapshot(i, "REFEDIT");
        let handle_watermark = self.tabs[i]
            .scene
            .document
            .next_handle()
            .max(self.tabs[i].scene.document.header.handle_seed);

        let mut temp_handles = Vec::new();
        let mut origins = HashMap::new();
        let mut outside = HashSet::new();
        for (origin, mut entity) in members {
            entity.as_entity_mut().apply_transform(&forward);
            entity.common_mut().handle = Handle::NULL;
            entity.common_mut().owner_handle = Handle::NULL;
            let copy = self.tabs[i].scene.add_entity(entity);
            temp_handles.push(copy);
            origins.insert(copy, origin);
            if !select_all {
                outside.insert(copy);
            }
        }
        self.tabs[i].refedit_session = Some(RefEditSession {
            block_name: block_name.to_string(),
            br_handle,
            temp_handles,
            origins,
            outside,
            removed: HashSet::new(),
            added: HashSet::new(),
            reference,
            forward,
            inverse,
            handle_watermark,
            history_start,
            owns_undo_group,
            array_insert: array.map(|(insert, _)| insert),
            array_group: array.is_some_and(|(_, group)| group),
        });
        self.tabs[i].dirty = true;
        self.refedit_sync(i);
        self.tabs[i].scene.deselect_all();
        let selected: Vec<Handle> = match self.tabs[i].refedit_session.as_ref() {
            Some(session) => session
                .temp_handles
                .iter()
                .copied()
                .filter(|h| session.membership(*h) == Membership::InSet)
                .collect(),
            None => Vec::new(),
        };
        for handle in selected {
            self.tabs[i].scene.select_entity(handle, false);
        }
    }

    /// Brings the scene's fade and locks in line with the working set.
    fn refedit_sync(&mut self, i: usize) {
        let (keep, locked) = match self.tabs[i].refedit_session.as_ref() {
            Some(session) => {
                let space = self.tabs[i].scene.current_layout_block_handle_pub();
                let working = session.working_objects(&self.tabs[i].scene.document, space);
                (
                    working
                        .in_set
                        .into_iter()
                        .collect::<rustc_hash::FxHashSet<_>>(),
                    session.locked_handles(),
                )
            }
            None => return,
        };
        self.tabs[i].scene.set_refedit_keep(Some(keep));
        self.tabs[i].scene.set_refedit_locked(locked);
    }

    fn refedit_ask_reference(&mut self, i: usize) {
        let cmd_obj = crate::modules::draw::modify::refedit::RefEditPickCommand::new();
        self.command_line.push_info(&cmd_obj.prompt());
        self.tabs[i].active_cmd = Some(Box::new(cmd_obj));
    }

    fn refedit_ask_nested(&mut self, i: usize) {
        let cmd_obj = crate::modules::draw::modify::refedit::RefEditNestedCommand;
        self.command_line.push_info(&cmd_obj.prompt());
        self.tabs[i].active_cmd = Some(Box::new(cmd_obj));
    }

    fn refedit_ask_attdefs(&mut self, i: usize) {
        let cmd_obj = crate::modules::draw::modify::refedit::RefEditAttdefCommand;
        self.command_line.push_info(&cmd_obj.prompt());
        self.tabs[i].active_cmd = Some(Box::new(cmd_obj));
    }

    fn refset_ask_objects(&mut self, i: usize, add: bool) {
        let cmd_obj = crate::modules::draw::modify::refedit::RefSetSelectCommand { add };
        self.command_line.push_info(&cmd_obj.prompt());
        self.tabs[i].active_cmd = Some(Box::new(cmd_obj));
    }

    /// A pick on reference content outside the working set, or on the reference itself.
    fn refedit_locked_message(&mut self) {
        self.command_line
            .push_info(crate::t!("** 1 selected object is on a locked layer.").as_ref());
    }

    /// Nested selection: a picked block copy outside the working set joins it.
    fn refedit_nested_pick(&mut self, i: usize, handle: codec::Handle) {
        let (is_reference, is_outside_copy, is_copy) = match self.tabs[i].refedit_session.as_ref() {
            Some(session) => (
                handle == session.reference,
                session.outside.contains(&handle),
                session.is_copy(handle),
            ),
            None => return,
        };
        if is_reference {
            self.refedit_locked_message();
        } else if is_outside_copy {
            if let Some(session) = self.tabs[i].refedit_session.as_mut() {
                session.outside.remove(&handle);
            }
            self.command_line
                .push_info(crate::t!("1 entity added").as_ref());
            self.refedit_sync(i);
        } else if !is_copy {
            self.command_line.push_error(
                crate::t!("REFEDIT: the object is not part of the reference.").as_ref(),
            );
        }
    }

    /// Nested selection ended: the count of working-set copies is reported.
    fn refedit_nested_done(&mut self, i: usize) {
        use crate::modules::draw::modify::refedit::Membership;
        let count = match self.tabs[i].refedit_session.as_ref() {
            Some(session) => session
                .temp_handles
                .iter()
                .filter(|h| session.membership(**h) == Membership::InSet)
                .count(),
            None => 0,
        };
        let text = if count == 1 {
            crate::t!("1 item selected").to_string()
        } else {
            crate::tf!("{count} items selected", count = count).to_string()
        };
        self.command_line.push_info(&text);
    }

    /// Attribute definitions Yes: the block's attribute definitions are copied into the working set.
    fn refedit_add_attdefs(&mut self, i: usize) {
        use codec::{EntityType, Handle};
        let (block_name, forward) = match self.tabs[i].refedit_session.as_ref() {
            Some(session) => (session.block_name.clone(), session.forward.clone()),
            None => return,
        };
        let members: Vec<(Handle, EntityType)> = {
            let document = &self.tabs[i].scene.document;
            match document.block_records.get(&block_name) {
                Some(record) => record
                    .entity_handles
                    .iter()
                    .filter_map(|h| {
                        let entity = document.get_entity(*h)?;
                        matches!(entity, EntityType::AttributeDefinition(_))
                            .then(|| (*h, entity.clone()))
                    })
                    .collect(),
                None => Vec::new(),
            }
        };
        for (origin, mut entity) in members {
            entity.as_entity_mut().apply_transform(&forward);
            entity.common_mut().handle = Handle::NULL;
            entity.common_mut().owner_handle = Handle::NULL;
            let copy = self.tabs[i].scene.add_entity(entity);
            if let Some(session) = self.tabs[i].refedit_session.as_mut() {
                session.temp_handles.push(copy);
                session.origins.insert(copy, origin);
            }
        }
        self.refedit_sync(i);
    }

    /// The setup prompts are answered: the session is ready to edit.
    fn refedit_finish_setup(&mut self, i: usize, attdefs: bool) {
        if attdefs {
            self.refedit_add_attdefs(i);
        }
        self.refedit_announce(i);
        self.tabs[i].active_cmd = None;
    }

    fn refedit_announce(&mut self, i: usize) {
        let Some(name) = self.tabs[i]
            .refedit_session
            .as_ref()
            .map(|session| session.block_name.clone())
        else {
            return;
        };
        self.command_line.push_info(
            crate::tf!(
                "REFEDIT: Editing block \"{}\". Run REFCLOSE to save, REFCLOSE_DISCARD to cancel.",
                name
            )
            .as_ref(),
        );
    }

    /// REFSET: one picked object, Add or Remove, as AutoCAD reports it.
    fn refset_pick(&mut self, i: usize, add: bool, handle: codec::Handle) {
        use crate::modules::draw::modify::refedit::Membership;
        let (membership, is_copy, watermark) = match self.tabs[i].refedit_session.as_ref() {
            Some(session) => (
                session.membership(handle),
                session.is_copy(handle),
                session.handle_watermark,
            ),
            None => return,
        };
        self.command_line.push_info(crate::t!("1 found").as_ref());
        match (membership, add) {
            (Membership::Outside, _) => self.refedit_locked_message(),
            (Membership::InSet, true) => {}
            (Membership::Host, true) => {
                if let Some(session) = self.tabs[i].refedit_session.as_mut() {
                    session.removed.remove(&handle);
                    // A host object from before the session joins through `added`; a copy
                    // or an object drawn during the session needs nothing more.
                    if !is_copy && handle.value() < watermark {
                        session.added.insert(handle);
                    }
                }
                self.refedit_sync(i);
            }
            (Membership::InSet, false) => {
                if let Some(session) = self.tabs[i].refedit_session.as_mut() {
                    session.added.remove(&handle);
                    session.removed.insert(handle);
                }
                self.refedit_sync(i);
            }
            (Membership::Host, false) => self
                .command_line
                .push_error(crate::t!("REFSET: the object is not in the working set.").as_ref()),
        }
    }

    /// REFCLOSE Save: the working set is folded back into the block, in the block's
    /// coordinates. Copies outside the set are dropped, and the block's other content
    /// is left as it was. Every reference shows the block's new content.
    fn refedit_save_session(&mut self, i: usize) {
        if self.refedit_session_is_xref(i) {
            self.refedit_save_xref(i);
            return;
        }
        use codec::{EntityType, Handle};
        let Some(session) = self.tabs[i].refedit_session.take() else {
            self.command_line
                .push_error(crate::t!("REFCLOSE: no REFEDIT session active.").as_ref());
            return;
        };
        self.push_undo_snapshot(i, "REFCLOSE");
        self.tabs[i].scene.set_refedit_keep(None);
        self.tabs[i]
            .scene
            .set_refedit_locked(rustc_hash::FxHashSet::default());

        let space = self.tabs[i].scene.current_layout_block_handle_pub();
        let working = session.working_objects(&self.tabs[i].scene.document, space);
        // Block entities the working set replaces (their copies came back, or they left).
        // A copy erased during the session takes its block entity with it.
        let erased_copies = session
            .temp_handles
            .iter()
            .filter(|h| self.tabs[i].scene.document.get_entity(**h).is_none());
        let replaced: Vec<Handle> = working
            .in_set
            .iter()
            .chain(working.leaving.iter())
            .chain(erased_copies)
            .filter_map(|h| session.origins.get(h).copied())
            .collect();
        // The working set, as the block holds it from now on.
        let new_entities: Vec<EntityType> = working
            .in_set
            .iter()
            .filter_map(|h| self.tabs[i].scene.document.get_entity(*h).cloned())
            .map(|mut entity| {
                crate::modules::draw::modify::refedit::apply_insert_inverse_transform(
                    &mut entity,
                    &session,
                );
                let mut entity =
                    crate::modules::draw::modify::explode::normalize_entity_for_block(entity);
                entity.common_mut().handle = Handle::NULL;
                entity.common_mut().owner_handle = session.br_handle;
                entity
            })
            .collect();

        let mut erase = working.in_set.clone();
        erase.extend(working.outside.iter().copied());
        self.tabs[i].scene.erase_entities(&erase);
        for handle in &replaced {
            self.tabs[i].scene.document.remove_entity(*handle);
        }
        if let Some(record) = self.tabs[i]
            .scene
            .document
            .block_records
            .get_mut(&session.block_name)
        {
            record.entity_handles.retain(|h| !replaced.contains(h));
        }
        for entity in new_entities {
            let _ = self.tabs[i].scene.document.add_entity(entity);
        }

        let block = session.block_name.clone();
        let instances = self.tabs[i]
            .scene
            .document
            .entities()
            .filter(
                |entity| matches!(entity, EntityType::Insert(insert) if insert.block_name == block),
            )
            .count();
        if session.array_insert.is_some() {
            self.command_line.push_output(
                crate::t!("ARRAYCLOSE: Source of the array saved; all items updated.").as_ref(),
            );
        } else {
            self.command_line
                .push_output(crate::t!("Regenerating model.").as_ref());
            self.command_line.push_output(
                crate::tf!("{instances} block instances updated", instances = instances).as_ref(),
            );
            self.command_line
                .push_output(crate::tf!("{block} redefined.", block = block).as_ref());
        }
        self.tabs[i].dirty = true;
        self.tabs[i].scene.rebuild_derived_caches();
        if session.owns_undo_group || session.array_group {
            self.end_undo_group(i);
        }
    }

    /// REFCLOSE Discard: the session's changes are undone back to where it began,
    /// including changes to host objects REFSET Add took in.
    fn refedit_discard_session(&mut self, i: usize) {
        let Some(session) = self.tabs[i].refedit_session.take() else {
            self.command_line
                .push_error(crate::t!("REFCLOSE: no REFEDIT session active.").as_ref());
            return;
        };
        self.tabs[i].scene.set_refedit_keep(None);
        self.tabs[i]
            .scene
            .set_refedit_locked(rustc_hash::FxHashSet::default());
        self.tabs[i].scene.deselect_all();
        // The copies and the objects drawn in the session leave the drawing whether
        // or not the undo stack holds their creation: a line drawn in the session is
        // added to the scene without an undo unit, so undo alone would keep it. Host
        // objects REFSET Add took in were created before the session and are put back
        // by the undo below.
        let space = self.tabs[i].scene.current_layout_block_handle_pub();
        let working = session.working_objects(&self.tabs[i].scene.document, space);
        let created: Vec<codec::Handle> = working
            .in_set
            .iter()
            .chain(working.outside.iter())
            .copied()
            .filter(|handle| handle.value() >= session.handle_watermark)
            .collect();
        self.tabs[i].scene.erase_entities(&created);
        let floor = if session.owns_undo_group {
            self.tabs[i]
                .history
                .group_open
                .take()
                .unwrap_or(session.history_start)
        } else {
            session.history_start
        };
        let redo_before = self.tabs[i].history.redo_stack.len();
        let _ = self.undo_units(i, usize::MAX, floor);
        self.tabs[i].history.redo_stack.truncate(redo_before);
        if session.array_insert.is_some() {
            self.command_line
                .push_output(crate::t!("ARRAYCLOSE: Changes discarded.").as_ref());
        } else {
            self.command_line
                .push_output(crate::t!("REFCLOSE: Changes discarded.").as_ref());
        }
        if session.array_group {
            self.end_undo_group(i);
        }
    }
}

#[cfg(test)]
mod align_selected_bounds_tests {
    use super::*;
    use codec::entities::{EntityType, Line};
    use codec::types::Vector3;

    fn add_line(app: &mut OpenCADStudio, x1: f64, y1: f64, x2: f64, y2: f64) -> codec::Handle {
        app.tabs[app.active_tab]
            .scene
            .add_entity(EntityType::Line(Line::from_points(
                Vector3::new(x1, y1, 0.0),
                Vector3::new(x2, y2, 0.0),
            )))
    }

    fn line_start_x(app: &OpenCADStudio, handle: codec::Handle) -> f64 {
        match app.tabs[app.active_tab].scene.document.get_entity(handle) {
            Some(EntityType::Line(l)) => l.start.x.min(l.end.x),
            other => panic!("expected a Line, got {other:?}"),
        }
    }

    fn line_max_y(app: &OpenCADStudio, handle: codec::Handle) -> f64 {
        match app.tabs[app.active_tab].scene.document.get_entity(handle) {
            Some(EntityType::Line(l)) => l.start.y.max(l.end.y),
            other => panic!("expected a Line, got {other:?}"),
        }
    }

    /// A single selected object has no "other object" to align to — refuse
    /// with an informational message rather than silently moving nothing
    /// (or panicking on the empty-bounds case).
    #[test]
    fn refuses_with_fewer_than_two_selected_objects() {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        let a = add_line(&mut app, 0.0, 0.0, 2.0, 1.0);
        app.tabs[app.active_tab].scene.select_entities(&[a]);
        let i = app.active_tab;

        app.dispatch_inquiry("ALIGNLEFT", i);
        assert_eq!(line_start_x(&app, a), 0.0, "the lone object must not move");
    }

    /// ALIGNLEFT moves every selected object's left edge to the leftmost
    /// edge already present in the selection; ALIGNTOP does the same for
    /// the topmost edge. Both are undoable as one step.
    #[test]
    fn aligns_left_and_top_edges_and_is_undoable() {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        let left = add_line(&mut app, 0.0, 0.0, 1.0, 1.0); // leftmost & topmost already
        let right = add_line(&mut app, 5.0, -3.0, 8.0, -2.0); // further right and lower
        app.tabs[app.active_tab].scene.select_entities(&[left, right]);
        let i = app.active_tab;

        app.dispatch_inquiry("ALIGNLEFT", i);
        assert_eq!(line_start_x(&app, left), 0.0, "the already-leftmost object must not move");
        assert_eq!(line_start_x(&app, right), 0.0, "the other object's left edge should meet it");

        app.dispatch_inquiry("ALIGNTOP", i);
        assert_eq!(line_max_y(&app, left), 1.0, "the already-topmost object must not move");
        assert_eq!(line_max_y(&app, right), 1.0, "the other object's top edge should meet it");

        app.undo_steps(1); // undo ALIGNTOP
        assert_eq!(line_max_y(&app, right), -2.0, "undo should restore the pre-ALIGNTOP position");
        app.undo_steps(1); // undo ALIGNLEFT
        assert_eq!(line_start_x(&app, right), 5.0, "undo should restore the original geometry");
    }

    /// A complete, fully-selected group (`Scene::selected_object_units`)
    /// moves as one rigid unit instead of each member line sliding to meet
    /// the *other* members of its own group.
    #[test]
    fn a_complete_group_aligns_as_one_rigid_unit() {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        let a = add_line(&mut app, 5.0, 0.0, 6.0, 1.0);
        let b = add_line(&mut app, 7.0, 0.0, 8.0, 1.0);
        let other = add_line(&mut app, 0.0, 0.0, 1.0, 1.0);
        app.tabs[app.active_tab].scene.create_group("pair".to_string(), vec![a, b]).expect("group");
        app.tabs[app.active_tab].scene.select_entities(&[a, b, other]);
        let i = app.active_tab;

        app.dispatch_inquiry("ALIGNLEFT", i);
        // The group's own left edge (a's, at x=5) moves to meet `other`'s
        // left edge (x=0): a shifts by -5, and b — sharing the same
        // transform — must shift by exactly the same amount, not collapse
        // onto `a`.
        assert_eq!(line_start_x(&app, a), 0.0);
        assert_eq!(line_start_x(&app, b), 2.0, "b must keep its offset from a, not collapse onto it");
    }
}

#[cfg(test)]
mod find_replace_command_tests {
    use super::*;

    /// Unicode case mapping can change a string's byte length (`ı` uppercases
    /// to `I`), so the REPLACE keyword split must not slice with offsets
    /// taken from a case-mapped copy.
    #[test]
    fn find_replace_accepts_search_text_whose_case_mapping_changes_length() {
        for cmd in ["FIND ı REPLACE x", "FINDALL ﬁ REPLACE fi", "FIND ŉ replace n"] {
            let mut app = OpenCADStudio::new_for_test();
            let i = app.active_tab;
            let _ = app.dispatch_inquiry(cmd, i);
        }
    }

    #[test]
    fn dist_command_respects_drawing_units_precision() {
        let mut app = OpenCADStudio::new_for_test();
        let i = app.active_tab;
        // Simulate changing linear precision to 0 via UNITS dialog apply
        app.drawing_units = Some(crate::ui::window::drawing_units::State {
            linear_format: 2,
            linear_precision: 0,
            angular_format: 0,
            angular_precision: 0,
            clockwise: false,
            base_angle: "0".into(),
            insertion_units: 4,
        });
        let _ = app.update(Message::DrawingUnitsApply);

        // Run DIST command
        let _ = app.dispatch_inquiry("DIST", i);
        assert!(app.tabs[i].active_cmd.is_some());

        // First point
        let _ = app.tabs[i].active_cmd.as_mut().unwrap().on_point(glam::DVec3::new(0.0, 0.0, 0.0));
        // Second point
        let res = app.tabs[i].active_cmd.as_mut().unwrap().on_point(glam::DVec3::new(10.0, 0.0, 0.0));
        match res {
            crate::command::CmdResult::Measurement(msg) => {
                assert!(msg.contains("Distance = 10"), "Expected 'Distance = 10', got: {msg}");
                assert!(msg.contains("Delta X = 10"), "Expected 'Delta X = 10', got: {msg}");
                assert!(msg.contains("Delta Y = 0"), "Expected 'Delta Y = 0', got: {msg}");
                assert!(msg.contains("Delta Z = 0"), "Expected 'Delta Z = 0', got: {msg}");
            }
            _ => panic!("Expected CmdResult::Measurement"),
        }
    }
}

#[cfg(test)]
mod break_preselection_tests {
    use crate::app::test_outcome::{refused, succeeds};
    use crate::app::OpenCADStudio;
    use codec::entities::Line;
    use codec::types::Vector3;
    use codec::EntityType;

    fn fresh_app() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app
    }

    fn add_line(app: &mut OpenCADStudio, x: f64) -> codec::Handle {
        let i = app.active_tab;
        let line = Line::from_points(Vector3::new(x, 0.0, 0.0), Vector3::new(x + 10.0, 0.0, 0.0));
        app.tabs[i].scene.add_entity(EntityType::Line(line))
    }

    fn prompt(app: &OpenCADStudio) -> Option<String> {
        app.tabs[app.active_tab].active_cmd.as_ref().map(|c| c.prompt())
    }

    #[test]
    fn one_preselected_object_goes_straight_to_the_first_break_point() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let line = add_line(&mut app, 0.0);
        app.tabs[i].scene.replace_selection([line].into_iter().collect());
        succeeds(&mut app, |a| a.run_command_line("BREAK"));
        assert_eq!(prompt(&app).as_deref(), Some("BREAK  Specify first break point:"));
    }

    #[test]
    fn two_preselected_objects_still_ask_for_one_object() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let first = add_line(&mut app, 0.0);
        let second = add_line(&mut app, 20.0);
        app.tabs[i].scene.replace_selection([first, second].into_iter().collect());
        succeeds(&mut app, |a| a.run_command_line("BREAK"));
        assert_eq!(prompt(&app).as_deref(), Some("BREAK  Select object:"));
    }

    #[test]
    fn a_preselected_object_break_cannot_take_is_named_and_asked_for_again() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let point = app.tabs[i].scene.add_entity(EntityType::Point(Default::default()));
        app.tabs[i].scene.replace_selection([point].into_iter().collect());
        refused(&mut app, "BREAK: Point objects cannot be broken; select a line, arc, circle, ellipse, spline or polyline.", |a| a.run_command_line("BREAK"));
        let log = app.command_line.history_plain_text();
        assert!(log.contains("Point"), "the refusal names the type: {log}");
        assert_eq!(prompt(&app).as_deref(), Some("BREAK  Select object:"));
    }
}

#[cfg(test)]
mod measure_divide_refusal_tests {
    use crate::app::test_outcome::{refused, succeeds};
    use crate::app::OpenCADStudio;
    use crate::command::StepInput;
    use codec::entities::Line;
    use codec::types::Vector3;
    use codec::{EntityType, Handle};
    use glam::DVec3;

    /// A fresh drawing holding one line of `length`, picked by `verb` through
    /// the same step the pointer takes.
    fn picked_line(verb: &str, length: f64) -> (OpenCADStudio, Handle) {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        let line = Line::from_points(Vector3::new(0.0, 0.0, 0.0), Vector3::new(length, 0.0, 0.0));
        let handle = app.tabs[i].scene.add_entity(EntityType::Line(line));
        succeeds(&mut app, |a| a.run_command_line(verb));
        succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(handle, DVec3::new(length / 2.0, 0.0, 0.0))));
        (app, handle)
    }

    #[test]
    fn divide_over_the_marker_limit_places_nothing_and_names_the_limit() {
        let (mut app, _) = picked_line("DIVIDE", 10.0);
        let i = app.active_tab;
        let before = app.tabs[i].scene.document.entity_count();
        refused(&mut app, "DIVIDE: 40000 segments exceeds the limit of 32767 markers.", |a| a.feed_command(StepInput::Text("40000".to_string())));
        assert_eq!(app.tabs[i].scene.document.entity_count(), before, "no marker is inserted");
        assert!(app.tabs[i].active_cmd.is_some(), "the count prompt stays up");
        let log = app.command_line.history_plain_text();
        assert!(log.contains("32767") && log.contains("40000"), "the refusal names the cap: {log}");
    }

    #[test]
    fn measure_segment_longer_than_the_object_places_nothing_and_says_so() {
        let (mut app, _) = picked_line("MEASURE", 10.0);
        let i = app.active_tab;
        let before = app.tabs[i].scene.document.entity_count();
        refused(&mut app, "MEASURE: a segment length of 20 is longer than the object (10.0000).", |a| a.feed_command(StepInput::Text("20".to_string())));
        assert_eq!(app.tabs[i].scene.document.entity_count(), before, "no marker is inserted");
        assert!(app.tabs[i].active_cmd.is_some(), "the length prompt stays up");
        let log = app.command_line.history_plain_text();
        assert!(!log.contains("0 markers"), "a refusal is not reported as zero markers: {log}");
    }

    #[test]
    fn measure_over_the_marker_limit_places_nothing_and_names_the_limit() {
        let (mut app, _) = picked_line("MEASURE", 100000.0);
        let i = app.active_tab;
        let before = app.tabs[i].scene.document.entity_count();
        refused(&mut app, "MEASURE: a segment length of 1 would place 100000 markers; the limit is 32767.", |a| a.feed_command(StepInput::Text("1".to_string())));
        assert_eq!(app.tabs[i].scene.document.entity_count(), before, "no marker is inserted");
        let log = app.command_line.history_plain_text();
        assert!(log.contains("32767") && log.contains("100000"), "the refusal names the cap: {log}");
    }
}

#[cfg(test)]
mod list_format_tests {
    use crate::app::test_outcome::{reply_ok, succeeds};
    use crate::app::OpenCADStudio;
    use crate::command::StepInput;
    use crate::entities::common::{set_unit_context, UnitContext};
    use codec::entities::{
        Arc, BoundaryEdge, BoundaryPath, Circle, Hatch, HatchStyleType, Line, LineEdge,
        LwPolyline, LwVertex, Text,
    };
    use codec::types::{Vector2, Vector3};
    use codec::EntityType;

    /// Decimal length units, the given LUPREC, and the given angle units and precision.
    fn units(luprec: i16, aunits: i16, auprec: i16) {
        set_unit_context(UnitContext {
            lunits: 2,
            luprec,
            aunits,
            auprec,
            angbase: 0.0,
            angdir_cw: false,
        });
    }

    fn fresh_app() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        app
    }

    fn prompt(app: &OpenCADStudio) -> Option<String> {
        app.tabs[app.active_tab].active_cmd.as_ref().map(|c| c.prompt())
    }

    /// Adds `entity`, selects it and runs LIST; returns the command-line log.
    fn list_log(app: &mut OpenCADStudio, entity: EntityType) -> String {
        let i = app.active_tab;
        let handle = app.tabs[i].scene.add_entity(entity);
        app.tabs[i].scene.select_entities(&[handle]);
        succeeds(app, |a| a.run_command_line("LIST"));
        app.command_line.history_plain_text()
    }

    /// Checks a LIST block's head as AutoCAD lays it out (probe-verified columns):
    /// the type name at column 18, the layer at column 28 or two spaces after a longer
    /// name, the space at column 28, and the handle at column 19.
    fn assert_header(log: &str, name: &str) {
        let layer_column = (18 + name.len() + 2).max(28);
        let head = format!(
            "{:18}{name}{:pad$}Layer: \"0\"",
            "",
            "",
            pad = layer_column - 18 - name.len()
        );
        assert!(log.contains(&head), "no head {head:?} in: {log}");
        let space = format!("{:28}Space: Model space", "");
        assert!(log.contains(&space), "no space line {space:?} in: {log}");
        assert!(log.contains(&format!("{:19}Handle = ", "")), "no handle line in: {log}");
    }

    /// A fresh drawing holding `entity` as its last object, listed through the
    /// keys a user presses: LIST, the last-object keyword, then Enter.
    fn list_token_by_token(entity: EntityType) -> String {
        let mut app = fresh_app();
        let i = app.active_tab;
        app.tabs[i].scene.add_entity(entity);
        succeeds(&mut app, |a| a.run_command_line("LIST"));
        let _ = app.feed_active_cmd("L");
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        app.command_line.history_plain_text()
    }

    fn rectangle_loop(x0: f64, y0: f64, x1: f64, y1: f64) -> BoundaryPath {
        let corners = [
            Vector2::new(x0, y0),
            Vector2::new(x1, y0),
            Vector2::new(x1, y1),
            Vector2::new(x0, y1),
        ];
        let mut path = BoundaryPath::new();
        for k in 0..4 {
            path.edges.push(BoundaryEdge::Line(LineEdge {
                start: corners[k],
                end: corners[(k + 1) % 4],
            }));
        }
        path
    }

    /// A hatch of a 100 x 60 rectangle, with an optional 20 x 20 island at its centre.
    fn hatch_of(pattern: &str, island: bool) -> Hatch {
        let mut hatch = Hatch::new();
        hatch.pattern = codec::entities::HatchPattern::new(pattern);
        hatch.is_solid = false;
        hatch.is_associative = true;
        hatch.pattern_scale = 2.0;
        hatch.pattern_angle = 45f64.to_radians();
        hatch.paths.push(rectangle_loop(0.0, 0.0, 100.0, 60.0));
        if island {
            hatch.paths.push(rectangle_loop(40.0, 20.0, 60.0, 40.0));
        }
        hatch
    }

    fn closed_rectangle() -> LwPolyline {
        let mut polyline = LwPolyline::new();
        for (x, y) in [(0.0, 0.0), (100.0, 0.0), (100.0, 60.0), (0.0, 60.0)] {
            polyline.vertices.push(LwVertex::new(Vector2::new(x, y)));
        }
        polyline.is_closed = true;
        polyline
    }

    fn open_polyline() -> LwPolyline {
        let mut polyline = LwPolyline::new();
        for (x, y) in [(200.0, 0.0), (230.0, 0.0), (230.0, 40.0)] {
            polyline.vertices.push(LwVertex::new(Vector2::new(x, y)));
        }
        polyline
    }

    #[test]
    fn list_with_nothing_selected_asks_for_objects() {
        units(4, 0, 4);
        let mut app = fresh_app();
        succeeds(&mut app, |a| a.run_command_line("LIST"));
        assert_eq!(prompt(&app).as_deref(), Some("LIST  Select objects:"));
        let log = app.command_line.history_plain_text();
        assert!(!log.contains("no entities selected"), "nothing is refused: {log}");
    }

    /// LIST, the last-object keyword, Enter: the set is listed with AutoCAD's
    /// figures for a circle of radius 50 at LUPREC 4.
    #[test]
    fn list_takes_the_selection_then_lists_it_on_enter() {
        units(4, 0, 4);
        let mut app = fresh_app();
        let i = app.active_tab;
        let mut circle = Circle::default();
        circle.radius = 50.0;
        app.tabs[i].scene.add_entity(EntityType::Circle(circle));
        succeeds(&mut app, |a| a.run_command_line("LIST"));
        let _ = app.feed_active_cmd("L");
        // AutoCAD: the count goes to the history, the prompt stays plain.
        assert_eq!(prompt(&app).as_deref(), Some("LIST  Select objects:"));
        assert!(app.command_line.history_plain_text().contains("1 found"));
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        assert!(app.tabs[i].active_cmd.is_none(), "LIST ends once it has listed");
        let log = app.command_line.history_plain_text();
        assert!(log.contains("radius 50.0000"), "{log}");
        assert!(log.contains("circumference 314.1593"), "{log}");
        assert!(log.contains("area 7853.9816"), "{log}");
    }

    #[test]
    fn list_enter_with_nothing_selected_ends_without_a_listing() {
        units(4, 0, 4);
        let mut app = fresh_app();
        let i = app.active_tab;
        succeeds(&mut app, |a| a.run_command_line("LIST"));
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        assert!(app.tabs[i].active_cmd.is_none());
        assert!(!app.command_line.history_plain_text().contains("Handle = "));
    }

    #[test]
    fn list_token_by_token_lists_a_circle_with_the_area_and_circumference() {
        units(4, 0, 4);
        let mut circle = Circle::default();
        circle.radius = 50.0;
        let log = list_token_by_token(EntityType::Circle(circle));
        assert!(log.contains("area 7853.9816"), "{log}");
        assert!(log.contains("circumference 314.1593"), "{log}");
    }

    #[test]
    fn list_writes_lengths_at_the_drawing_precision_and_angles_in_its_units() {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        set_unit_context(UnitContext {
            lunits: 2,
            luprec: 2,
            aunits: 1,
            auprec: 0,
            angbase: 0.0,
            angdir_cw: false,
        });

        let line = Line::from_points(Vector3::new(0.0, 0.0, 0.0), Vector3::new(3.0, 4.0, 0.0));
        let log = list_log(&mut app, EntityType::Line(line));
        assert!(log.contains("Length = 5.00,"), "the length follows LUPREC: {log}");
        assert!(!log.contains("5.0000"), "no fixed four places: {log}");

        let mut arc = Arc::default();
        arc.radius = 5.0;
        arc.start_angle = std::f64::consts::FRAC_PI_2;
        arc.end_angle = std::f64::consts::PI;
        let log = list_log(&mut app, EntityType::Arc(arc));
        assert!(log.contains("radius 5.00"), "the radius follows LUPREC: {log}");
        assert!(log.contains("start angle 90d0'0\""), "the start angle follows AUNITS: {log}");
        assert!(log.contains("end angle 180d0'0\""), "the end angle follows AUNITS: {log}");
        assert!(!log.contains('°'), "no hard-coded degree mark: {log}");
    }

    /// The line's figures as AutoCAD prints them: 3-4-5 with its angle in the XY plane.
    #[test]
    fn list_line_gives_length_angle_in_xy_plane_and_deltas() {
        units(4, 0, 4);
        let mut app = fresh_app();
        let line = Line::from_points(Vector3::new(0.0, 0.0, 0.0), Vector3::new(3.0, 4.0, 0.0));
        let log = list_log(&mut app, EntityType::Line(line));
        assert!(log.contains("Length = 5.0000, Angle in XY Plane = 53.1301"), "{log}");
        assert!(log.contains("Delta X = 3.0000, Delta Y = 4.0000, Delta Z = 0.0000"), "{log}");
    }

    /// A closed polyline gives its area and perimeter; an open one gives its
    /// length, and AutoCAD's area for it closes the chord (600 for this path).
    #[test]
    fn list_polylines_give_area_and_perimeter_or_length_as_autocad() {
        units(4, 0, 4);
        let mut app = fresh_app();
        let log = list_log(&mut app, EntityType::LwPolyline(closed_rectangle()));
        assert!(log.contains("Closed"), "{log}");
        assert!(log.contains("area 6000.0000"), "{log}");
        assert!(log.contains("perimeter  320.0000"), "{log}");
        assert!(
            log.contains("at point  X= 100.0000  Y=  60.0000  Z=   0.0000"),
            "every vertex is listed: {log}"
        );

        let mut app = fresh_app();
        let log = list_log(&mut app, EntityType::LwPolyline(open_polyline()));
        assert!(log.contains("Open"), "{log}");
        assert!(log.contains("area  600.0000"), "{log}");
        assert!(log.contains("length   70.0000"), "{log}");
        assert!(!log.contains("perimeter"), "an open polyline has no perimeter: {log}");

        units(2, 0, 2);
        let mut app = fresh_app();
        let log = list_log(&mut app, EntityType::LwPolyline(open_polyline()));
        assert!(log.contains("area    600.00\n"), "LUPREC 2: {log}");
        assert!(log.contains("length     70.00"), "LUPREC 2: {log}");
        assert!(!log.contains("0000"), "no four-place figure at LUPREC 2: {log}");
    }

    /// Checks that the `expected` lines appear in `log` one after another, unbroken.
    fn assert_block(log: &str, expected: &[String]) {
        let block = expected.join("\n");
        assert!(
            log.contains(&block),
            "expected this block:\n{block}\nin:\n{log}"
        );
    }

    /// AutoCAD's sample (kn1-048-list.log): an open LWPOLYLINE 0,20 10,20 10,25.
    fn sample_lwpolyline() -> LwPolyline {
        let mut polyline = LwPolyline::new();
        for (x, y) in [(0.0, 20.0), (10.0, 20.0), (10.0, 25.0)] {
            polyline.vertices.push(LwVertex::new(Vector2::new(x, y)));
        }
        polyline
    }

    /// The block AutoCAD's LIST writes for `sample_lwpolyline`, with `handle` as its handle.
    fn sample_lwpolyline_block(handle: codec::Handle) -> Vec<String> {
        let mut block: Vec<String> = vec![
            r#"                  LWPOLYLINE  Layer: "0""#.to_string(),
            "                            Space: Model space".to_string(),
            format!("{:19}Handle = {:x}", "", handle.value()),
        ];
        block.extend(
            [
                "              Open",
                "    Constant width    0.0000",
                "              area   25.0000",
                "            length   15.0000",
                "",
                "          at point  X=   0.0000  Y=  20.0000  Z=   0.0000",
                "          at point  X=  10.0000  Y=  20.0000  Z=   0.0000",
                "          at point  X=  10.0000  Y=  25.0000  Z=   0.0000",
            ]
            .map(String::from),
        );
        block
    }

    /// LIST of the sample LWPOLYLINE gives AutoCAD's block: the open heading, the
    /// constant width, area and length, a blank line, then one "at point" row per vertex.
    #[test]
    fn list_lwpolyline_lays_out_its_rows_as_autocad() {
        units(4, 0, 4);
        let mut app = fresh_app();
        let i = app.active_tab;
        let handle = app.tabs[i]
            .scene
            .add_entity(EntityType::LwPolyline(sample_lwpolyline()));
        app.tabs[i].scene.select_entities(&[handle]);
        succeeds(&mut app, |a| a.run_command_line("LIST"));
        assert_block(
            &app.command_line.history_plain_text(),
            &sample_lwpolyline_block(handle),
        );
    }

    /// DBLIST writes the same LWPOLYLINE block as LIST: the two entry points share one layout.
    #[test]
    fn dblist_lays_out_a_polyline_as_list_does() {
        units(4, 0, 4);
        let mut app = fresh_app();
        let i = app.active_tab;
        let handle = app.tabs[i]
            .scene
            .add_entity(EntityType::LwPolyline(sample_lwpolyline()));
        succeeds(&mut app, |a| a.run_command_line("DBLIST"));
        assert_block(
            &app.command_line.history_plain_text(),
            &sample_lwpolyline_block(handle),
        );
    }

    /// AutoCAD's LIST of the open heavy POLYLINE 0,0 10,0 10,5 (kn1-048-list.log), column for
    /// column: the POLYLINE with handle 25a, its VERTEX records 25c, 25d and 25e, then the END
    /// SEQUENCE 25b.
    const KN1_048_HEAVY_BLOCK: &str = r#"                  POLYLINE  Layer: "0"
                            Space: Model space
                   Handle = 25a
              Open
    starting width    0.0000
      ending width    0.0000
              area   25.0000
            length   15.0000

                  VERTEX    Layer: "0"
                            Space: Model space
                   Handle = 25c
                at point, X=   0.0000  Y=   0.0000  Z=   0.0000
    starting width    0.0000
      ending width    0.0000

                  VERTEX    Layer: "0"
                            Space: Model space
                   Handle = 25d
                at point, X=  10.0000  Y=   0.0000  Z=   0.0000
    starting width    0.0000
      ending width    0.0000

                  VERTEX    Layer: "0"
                            Space: Model space
                   Handle = 25e
                at point, X=  10.0000  Y=   5.0000  Z=   0.0000
    starting width    0.0000
      ending width    0.0000

                  END SEQUENCE  Layer: "0"
                            Space: Model space
                   Handle = 25b"#;

    /// The sample heavy polyline with the handles AutoCAD gives it in kn1-048-list.log.
    fn kn1_048_heavy_polyline() -> codec::entities::Polyline2D {
        let mut polyline = codec::entities::Polyline2D::new();
        polyline.common.handle = codec::Handle::new(0x25a);
        for (x, y, handle) in [(0.0, 0.0, 0x25c), (10.0, 0.0, 0x25d), (10.0, 5.0, 0x25e)] {
            let mut vertex = codec::entities::polyline::Vertex2D::new(Vector3::new(x, y, 0.0));
            vertex.handle = codec::Handle::new(handle);
            polyline.vertices.push(vertex);
        }
        polyline.seqend_handle = Some(codec::Handle::new(0x25b));
        polyline
    }

    fn kn1_048_heavy_lines() -> Vec<String> {
        KN1_048_HEAVY_BLOCK.lines().map(str::to_string).collect()
    }

    #[test]
    fn list_heavy_polyline_lays_out_its_vertices_and_end_sequence_as_autocad() {
        units(4, 0, 4);
        let mut app = fresh_app();
        let i = app.active_tab;
        let handle = app.tabs[i]
            .scene
            .add_entity(EntityType::Polyline2D(kn1_048_heavy_polyline()));
        assert_eq!(
            handle.value(),
            0x25a,
            "the drawing keeps the POLYLINE's handle"
        );
        app.tabs[i].scene.select_entities(&[handle]);
        succeeds(&mut app, |a| a.run_command_line("LIST"));
        assert_block(
            &app.command_line.history_plain_text(),
            &kn1_048_heavy_lines(),
        );
    }

    /// DBLIST writes the same heavy POLYLINE block as LIST, handle lines included.
    #[test]
    fn dblist_lays_out_a_heavy_polyline_as_list_does() {
        units(4, 0, 4);
        let mut app = fresh_app();
        let i = app.active_tab;
        app.tabs[i]
            .scene
            .add_entity(EntityType::Polyline2D(kn1_048_heavy_polyline()));
        succeeds(&mut app, |a| a.run_command_line("DBLIST"));
        assert_block(&app.command_line.history_plain_text(), &kn1_048_heavy_lines());
    }

    #[test]
    fn list_arc_gives_radius_angles_and_length() {
        units(4, 0, 4);
        let mut app = fresh_app();
        let mut arc = Arc::default();
        arc.radius = 50.0;
        arc.start_angle = 30f64.to_radians();
        arc.end_angle = 120f64.to_radians();
        let log = list_log(&mut app, EntityType::Arc(arc));
        assert!(log.contains("radius 50.0000"), "{log}");
        assert!(log.contains("start angle 30.0000"), "{log}");
        assert!(log.contains("end angle 120.0000"), "{log}");
        assert!(log.contains("length 78.5398"), "a quarter-sweep of radius 50: {log}");
    }

    #[test]
    fn list_text_gives_style_start_height_value_and_rotation() {
        units(4, 0, 4);
        let mut app = fresh_app();
        let text = Text {
            value: "Hello".to_string(),
            height: 5.0,
            style: "Standard".to_string(),
            ..Text::default()
        };
        let log = list_log(&mut app, EntityType::Text(text));
        assert!(log.contains("Style = \"Standard\""), "{log}");
        assert!(log.contains("start point, X=0.0000 Y=0.0000 Z=0.0000"), "{log}");
        assert!(log.contains("height 5.0000"), "{log}");
        assert!(log.contains("text Hello"), "{log}");
        assert!(log.contains("rotation angle 0.0000"), "{log}");
    }

    /// AutoCAD's probe: a line with colour 1, linetype DASHED, lineweight 0.50 and
    /// transparency 50 lists Color and Linetype, LineWeight, Transparency, then the handle.
    #[test]
    fn list_block_shows_colour_linetype_lineweight_and_transparency_when_not_bylayer() {
        use codec::types::{Color, LineWeight, Transparency};
        units(4, 0, 4);
        let mut app = fresh_app();
        let mut line = Line::from_points(Vector3::new(0.0, 0.0, 0.0), Vector3::new(10.0, 0.0, 0.0));
        line.common.color = Color::Index(1);
        line.common.linetype = "DASHED".to_string();
        line.common.line_weight = LineWeight::Value(50);
        line.common.transparency = Transparency::from_percent(0.5);
        let log = list_log(&mut app, EntityType::Line(line));
        assert_header(&log, "LINE");
        let order = [
            "Color: 1 (red)    Linetype: \"DASHED\"",
            "LineWeight: 0.50 mm",
            "Transparency: 50",
            "Handle = ",
        ];
        let positions: Vec<usize> = order
            .iter()
            .map(|part| log.find(part).unwrap_or_else(|| panic!("missing {part:?}: {log}")))
            .collect();
        assert!(positions.windows(2).all(|pair| pair[0] < pair[1]), "AutoCAD's order: {log}");
    }

    /// A line on its layer, in its colour and linetype, lists none of those lines.
    #[test]
    fn list_block_leaves_out_the_properties_that_are_bylayer() {
        units(4, 0, 4);
        let mut app = fresh_app();
        let line = Line::from_points(Vector3::new(0.0, 0.0, 0.0), Vector3::new(10.0, 0.0, 0.0));
        let log = list_log(&mut app, EntityType::Line(line));
        assert_header(&log, "LINE");
        assert!(!log.contains("Color:") && !log.contains("LineWeight:") && !log.contains("Transparency:"), "{log}");
    }

    /// An entity drawn in a paper-space layout is listed in paper space, with its layout.
    #[test]
    fn list_block_names_paper_space_and_its_layout() {
        units(4, 0, 4);
        let mut app = fresh_app();
        let i = app.active_tab;
        app.tabs[i].scene.current_layout = "Layout1".to_string();
        let line = Line::from_points(Vector3::new(0.0, 0.0, 0.0), Vector3::new(10.0, 0.0, 0.0));
        let handle = app.tabs[i].scene.add_entity(EntityType::Line(line));
        app.tabs[i].scene.select_entities(&[handle]);
        succeeds(&mut app, |a| a.run_command_line("LIST"));
        let log = app.command_line.history_plain_text();
        assert!(log.contains(&format!("{:18}LINE{:6}Layer: \"0\"", "", "")), "{log}");
        assert!(log.contains(&format!("{:28}Space: Paper space", "")), "{log}");
        assert!(log.contains(&format!("{:27}Layout: Layout1", "")), "{log}");
        assert!(!log.contains("Space: Model space"), "{log}");
    }

    /// AutoCAD's probe (LUPREC 4, AUPREC 4): POINT 10.5,20,3 is "at point".
    #[test]
    fn list_point_gives_its_location() {
        units(4, 0, 4);
        let mut app = fresh_app();
        let point = codec::entities::Point::at(Vector3::new(10.5, 20.0, 3.0));
        let log = list_log(&mut app, EntityType::Point(point));
        assert_header(&log, "POINT");
        assert!(log.contains("at point, X=10.5000 Y=20.0000 Z=3.0000"), "{log}");
    }

    /// AutoCAD's probe: SOLID 0,0 20,0 0,20 20,20 lists from, and, to, and.
    #[test]
    fn list_solid_gives_its_four_corners_in_autocad_order() {
        units(4, 0, 4);
        let mut app = fresh_app();
        let solid = codec::entities::Solid::new(
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(20.0, 0.0, 0.0),
            Vector3::new(0.0, 20.0, 0.0),
            Vector3::new(20.0, 20.0, 0.0),
        );
        let log = list_log(&mut app, EntityType::Solid(solid));
        assert_header(&log, "SOLID");
        assert!(log.contains("from point, X=0.0000 Y=0.0000 Z=0.0000"), "{log}");
        assert!(log.contains("and point, X=20.0000 Y=0.0000 Z=0.0000"), "{log}");
        assert!(log.contains("to point, X=0.0000 Y=20.0000 Z=0.0000"), "{log}");
        assert!(log.contains("and point, X=20.0000 Y=20.0000 Z=0.0000"), "{log}");
    }

    /// A TRACE is a solid with its own type code: AutoCAD names it TRACE and
    /// lists the same four corners. (AutoCAD 2027 cannot draw a TRACE in a probe.)
    #[test]
    fn list_trace_is_named_trace_with_the_solid_corners() {
        units(4, 0, 4);
        let mut app = fresh_app();
        let mut trace = codec::entities::Solid::new(
            Vector3::new(0.0, 40.0, 0.0),
            Vector3::new(20.0, 40.0, 0.0),
            Vector3::new(0.0, 60.0, 0.0),
            Vector3::new(20.0, 60.0, 0.0),
        );
        trace.is_trace = true;
        let log = list_log(&mut app, EntityType::Solid(trace));
        assert_header(&log, "TRACE");
        assert!(log.contains("from point, X=0.0000 Y=40.0000 Z=0.0000"), "{log}");
        assert!(log.contains("to point, X=0.0000 Y=60.0000 Z=0.0000"), "{log}");
    }

    /// AutoCAD's probe: XLINE through 0,0 and 10,10 lists its base point, unit
    /// direction and the angle in the XY plane.
    #[test]
    fn list_xline_gives_base_unit_direction_and_angle() {
        units(4, 0, 4);
        let mut app = fresh_app();
        let xline = codec::entities::XLine::from_points(
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(10.0, 10.0, 0.0),
        );
        let log = list_log(&mut app, EntityType::XLine(xline));
        assert!(log.contains("base point, X=0.0000 Y=0.0000 Z=0.0000"), "{log}");
        assert!(log.contains("unit direction, X=0.7071 Y=0.7071 Z=0.0000"), "{log}");
        assert!(log.contains("angle in XY plane = 45.0000"), "{log}");
    }

    /// AutoCAD's probe: RAY from 0,0 through 10,0 lists angle 0.0000.
    #[test]
    fn list_ray_gives_base_unit_direction_and_angle() {
        units(4, 0, 4);
        let mut app = fresh_app();
        let ray = codec::entities::Ray::new(Vector3::new(0.0, 0.0, 0.0), Vector3::new(10.0, 0.0, 0.0));
        let log = list_log(&mut app, EntityType::Ray(ray));
        assert!(log.contains("base point, X=0.0000 Y=0.0000 Z=0.0000"), "{log}");
        assert!(log.contains("unit direction, X=1.0000 Y=0.0000 Z=0.0000"), "{log}");
        assert!(log.contains("angle in XY plane = 0.0000"), "{log}");
    }

    /// AutoCAD's probe: a full ellipse, centre 50,100, major axis (-50,0), ratio
    /// 0.6, gives area 4712.3890, circumference 255.2700, the minor axis
    /// (0,-30) and radius ratio 0.6000.
    #[test]
    fn list_full_ellipse_gives_area_circumference_axes_and_ratio() {
        units(4, 0, 4);
        let mut app = fresh_app();
        let ellipse = codec::entities::Ellipse::from_center_axes(
            Vector3::new(50.0, 100.0, 0.0),
            Vector3::new(-50.0, 0.0, 0.0),
            0.6,
        );
        let log = list_log(&mut app, EntityType::Ellipse(ellipse));
        assert!(log.contains("Area: 4712.3890"), "{log}");
        assert!(log.contains("Circumference: 255.2700"), "{log}");
        assert!(log.contains("Center: X=50.0000 Y=100.0000 Z=0.0000"), "{log}");
        assert!(log.contains("Major Axis: X=-50.0000 Y=0.0000 Z=0.0000"), "{log}");
        assert!(log.contains("Minor Axis: X=0.0000 Y=-30.0000 Z=0.0000"), "{log}");
        assert!(log.contains("Radius Ratio: 0.6000"), "{log}");
        assert!(!log.contains("Start Point"), "a full ellipse has no end points: {log}");
    }

    /// AutoCAD's probe: the quarter arc of that ellipse centred at 350,100, from
    /// parameter 0 to 90 degrees, lists length 63.8175, its end points and angles.
    #[test]
    fn list_elliptical_arc_gives_length_end_points_and_parameter_angles() {
        units(4, 0, 4);
        let mut app = fresh_app();
        let mut ellipse = codec::entities::Ellipse::from_center_axes(
            Vector3::new(350.0, 100.0, 0.0),
            Vector3::new(-50.0, 0.0, 0.0),
            0.6,
        );
        ellipse.start_parameter = 0.0;
        ellipse.end_parameter = std::f64::consts::FRAC_PI_2;
        let log = list_log(&mut app, EntityType::Ellipse(ellipse));
        assert!(log.contains("Length: 63.8175"), "{log}");
        assert!(log.contains("Start Point: X=300.0000 Y=100.0000 Z=0.0000"), "{log}");
        assert!(log.contains("End Point: X=350.0000 Y=70.0000 Z=0.0000"), "{log}");
        assert!(log.contains("Start Angle: 0.0000"), "{log}");
        assert!(log.contains("End Angle: 90.0000"), "{log}");
        assert!(!log.contains("Area:"), "an arc has no area line: {log}");
    }

    /// A fit-point spline lists its order, properties, knot range, control points
    /// and fit points with the tolerance, as AutoCAD does for SPLINE 0,200 30,240 60,200 90,240.
    #[test]
    fn list_spline_gives_order_range_control_and_fit_points() {
        units(4, 0, 4);
        let mut app = fresh_app();
        let mut spline = codec::entities::Spline::from_fit_points(vec![
            Vector3::new(0.0, 200.0, 0.0),
            Vector3::new(30.0, 240.0, 0.0),
            Vector3::new(60.0, 200.0, 0.0),
            Vector3::new(90.0, 240.0, 0.0),
        ]);
        spline.flags.planar = true;
        spline.degree = 3;
        spline.knots = vec![0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0];
        spline.control_points = vec![
            Vector3::new(0.0, 200.0, 0.0),
            Vector3::new(30.0, 240.0, 0.0),
            Vector3::new(60.0, 200.0, 0.0),
            Vector3::new(90.0, 240.0, 0.0),
        ];
        let log = list_log(&mut app, EntityType::Spline(spline));
        assert_header(&log, "SPLINE");
        assert!(log.contains("Order: 4"), "{log}");
        assert!(log.contains("Properties: Planar, Non-Rational, Non-Periodic"), "{log}");
        assert!(log.contains("Parametric Range: Start 0.0000 End 1.0000"), "{log}");
        assert!(log.contains("Number of control points: 4"), "{log}");
        assert!(log.contains("Control Points: X=0.0000 Y=200.0000 Z=0.0000"), "{log}");
        assert!(log.contains("Number of fit points: 4"), "{log}");
        assert!(log.contains("User Data: Fit Points"), "{log}");
        assert!(log.contains("Fit point tolerance: "), "{log}");
    }

    /// MTEXT 20,110 (top left) width 100 height 10, "Hello\PWorld": AutoCAD's probe lists
    /// location, width, normal, rotation, height, line spacing 16.6667, attachment, flow and contents.
    #[test]
    fn list_mtext_gives_location_width_height_spacing_and_contents() {
        use codec::entities::{AttachmentPoint, DrawingDirection, LineSpacingStyle, MText};
        units(4, 0, 4);
        let mut app = fresh_app();
        let mut text = MText::new();
        text.value = "Hello\\PWorld".to_string();
        text.insertion_point = Vector3::new(20.0, 110.0, 0.0);
        text.height = 10.0;
        text.rectangle_width = 100.0;
        text.normal = Vector3::new(0.0, 0.0, 1.0);
        text.line_spacing_factor = 1.0;
        text.line_spacing_style = LineSpacingStyle::AtLeast;
        text.attachment_point = AttachmentPoint::TopLeft;
        text.drawing_direction = DrawingDirection::ByStyle;
        text.style = "Standard".to_string();
        let log = list_log(&mut app, EntityType::MText(text));
        assert_header(&log, "MTEXT");
        assert!(log.contains("Style = \"Standard\""), "{log}");
        assert!(log.contains("Location: X=20.0000 Y=110.0000 Z=0.0000"), "{log}");
        assert!(log.contains("Width: 100.0000"), "{log}");
        assert!(log.contains("Normal: X=0.0000 Y=0.0000 Z=1.0000"), "{log}");
        assert!(log.contains("Rotation: 0.0000"), "{log}");
        assert!(log.contains("Text height: 10.0000"), "{log}");
        assert!(log.contains("Line spacing: Multiple (1x = 16.6667)"), "{log}");
        assert!(log.contains("Attachment: TopLeft"), "{log}");
        assert!(log.contains("Flow direction: ByStyle"), "{log}");
        assert!(log.contains("Contents: Hello\\PWorld"), "{log}");
    }

    /// LIST gives the value the text and Properties report: the measured length
    /// with DIMLFAC applied (AutoCAD writes that value to DXF group 42).
    #[test]
    fn list_linear_dimension_reports_the_dimlfac_applied_measurement() {
        use codec::entities::{Dimension, DimensionLinear};
        use codec::tables::DimStyle;
        units(4, 0, 4);
        let mut app = fresh_app();
        let i = app.active_tab;
        let mut style = DimStyle::new("Scaled");
        style.dimlfac = 2.5;
        app.tabs[i].scene.document.dim_styles.add(style).unwrap();
        let mut linear =
            DimensionLinear::new(Vector3::new(0.0, 0.0, 0.0), Vector3::new(10.0, 0.0, 0.0));
        linear.definition_point = Vector3::new(5.0, 20.0, 0.0);
        linear.base.style_name = "Scaled".to_string();
        let log = list_log(&mut app, EntityType::Dimension(Dimension::Linear(linear)));
        assert!(log.contains("measurement: 25.0000"), "{log}");
    }

    /// A linear dimension 0,0 to 100,0 with its line at 0,20, as AutoCAD lists it
    /// (type horizontal, default text position at 50,20, default text).
    #[test]
    fn list_linear_dimension_gives_type_points_text_position_and_style() {
        use codec::entities::{Dimension, DimensionLinear};
        units(4, 0, 4);
        let mut app = fresh_app();
        let mut linear = DimensionLinear::new(Vector3::new(0.0, 0.0, 0.0), Vector3::new(100.0, 0.0, 0.0));
        linear.definition_point = Vector3::new(100.0, 20.0, 0.0);
        linear.base.actual_measurement = 100.0;
        linear.base.text_middle_point = Vector3::new(50.0, 20.0, 0.0);
        linear.base.style_name = "Standard".to_string();
        let log = list_log(&mut app, EntityType::Dimension(Dimension::Linear(linear)));
        assert!(log.contains("type: horizontal"), "{log}");
        assert!(log.contains("measurement: 100.0000"), "{log}");
        assert!(log.find("measurement: ").unwrap_or(0) > log.find("dimension style: ").unwrap_or(usize::MAX), "the measurement comes after AutoCAD's lines: {log}");
        assert!(log.contains("1st extension  defining point: X=0.0000 Y=0.0000 Z=0.0000"), "{log}");
        assert!(log.contains("2nd extension  defining point: X=100.0000 Y=0.0000 Z=0.0000"), "{log}");
        assert!(log.contains("dimension line defining point: X=100.0000 Y=20.0000 Z=0.0000"), "{log}");
        assert!(log.contains("default text position: X=50.0000 Y=20.0000 Z=0.0000"), "{log}");
        assert!(log.contains("\n    default text\n"), "{log}");
        assert!(log.contains("dimension style: \"Standard\""), "{log}");
    }

    /// A dimension text typed over the measurement is listed as the modifier.
    #[test]
    fn list_dimension_with_typed_text_names_the_modifier() {
        use codec::entities::{Dimension, DimensionLinear};
        units(4, 0, 4);
        let mut app = fresh_app();
        let mut linear = DimensionLinear::new(Vector3::new(0.0, 0.0, 0.0), Vector3::new(100.0, 0.0, 0.0));
        linear.base.actual_measurement = 100.0;
        linear.base.style_name = "Standard".to_string();
        linear.base.user_text = Some("Span".to_string());
        let log = list_log(&mut app, EntityType::Dimension(Dimension::Linear(linear)));
        assert!(log.contains("dimension text modifier: Span"), "{log}");
        assert!(!log.contains("default text\n"), "{log}");
    }

    /// A radius dimension of a circle R50 at 200,0, with its text placed by the user,
    /// lists its centre, its point on the arc and the user text position.
    #[test]
    fn list_radius_dimension_gives_centre_arc_point_and_user_text_position() {
        use codec::entities::{Dimension, DimensionRadius};
        units(4, 0, 4);
        let mut app = fresh_app();
        let mut radius = DimensionRadius::new(Vector3::new(200.0, 0.0, 0.0), Vector3::new(250.0, 0.0, 0.0));
        radius.base.text_middle_point = Vector3::new(260.0, 20.0, 0.0);
        radius.base.text_user_positioned = true;
        radius.base.style_name = "Standard".to_string();
        let log = list_log(&mut app, EntityType::Dimension(Dimension::Radius(radius)));
        assert!(log.contains("type: radial"), "{log}");
        assert!(log.contains("measurement: 50.0000"), "{log}");
        assert!(log.contains("center defining point: X=200.0000 Y=0.0000 Z=0.0000"), "{log}");
        assert!(log.contains("defining point: X=250.0000 Y=0.0000 Z=0.0000"), "{log}");
        assert!(log.contains("user specified text position: X=260.0000 Y=20.0000 Z=0.0000"), "{log}");
    }

    /// A diameter of a circle R50 at 200,0 (chord 150,0 to 250,0) lists both defining points.
    #[test]
    fn list_diameter_dimension_gives_both_defining_points() {
        use codec::entities::{Dimension, DimensionDiameter};
        units(4, 0, 4);
        let mut app = fresh_app();
        let mut diameter = DimensionDiameter::new(Vector3::new(150.0, 0.0, 0.0), Vector3::new(250.0, 0.0, 0.0));
        diameter.base.style_name = "Standard".to_string();
        let log = list_log(&mut app, EntityType::Dimension(Dimension::Diameter(diameter)));
        assert!(log.contains("type: diameter"), "{log}");
        assert!(log.contains("measurement: 100.0000"), "{log}");
        assert!(log.contains("defining point: X=150.0000 Y=0.0000 Z=0.0000"), "{log}");
        assert!(log.contains("defining point: X=250.0000 Y=0.0000 Z=0.0000"), "{log}");
    }

    /// An aligned dimension is listed with its three defining points and type aligned.
    #[test]
    fn list_aligned_dimension_gives_type_and_three_defining_points() {
        use codec::entities::{Dimension, DimensionAligned};
        units(4, 0, 4);
        let mut app = fresh_app();
        let mut aligned = DimensionAligned::new(Vector3::new(0.0, 0.0, 0.0), Vector3::new(60.0, 0.0, 0.0));
        aligned.definition_point = Vector3::new(60.0, 20.0, 0.0);
        aligned.base.actual_measurement = 60.0;
        aligned.base.style_name = "Standard".to_string();
        let log = list_log(&mut app, EntityType::Dimension(Dimension::Aligned(aligned)));
        assert!(log.contains("type: aligned"), "{log}");
        assert!(log.contains("1st extension  defining point: X=0.0000 Y=0.0000 Z=0.0000"), "{log}");
        assert!(log.contains("2nd extension  defining point: X=60.0000 Y=0.0000 Z=0.0000"), "{log}");
        assert!(log.contains("dimension line defining point: X=60.0000 Y=20.0000 Z=0.0000"), "{log}");
    }

    /// A leader from 0,300 through 30,330 to 50,330: vertices, arrow on, hook line off, straight path.
    #[test]
    fn list_leader_gives_vertices_arrow_hookline_and_path() {
        use codec::entities::Leader;
        units(4, 0, 4);
        let mut app = fresh_app();
        let mut leader = Leader::new();
        leader.vertices = vec![
            Vector3::new(0.0, 300.0, 0.0),
            Vector3::new(30.0, 330.0, 0.0),
            Vector3::new(50.0, 330.0, 0.0),
        ];
        leader.arrow_enabled = true;
        leader.hookline_enabled = false;
        leader.dimension_style = "Standard".to_string();
        let log = list_log(&mut app, EntityType::Leader(leader));
        assert_header(&log, "LEADER");
        assert!(log.contains("Vertex: X=0.0000 Y=300.0000 Z=0.0000"), "{log}");
        assert!(log.contains("Vertex: X=50.0000 Y=330.0000 Z=0.0000"), "{log}");
        assert!(log.contains("Hook Line: Off"), "{log}");
        assert!(log.contains("Arrow: On"), "{log}");
        assert!(log.contains("Path type: Straight"), "{log}");
        assert!(log.contains("dimension style: \"Standard\""), "{log}");
    }

    /// A straight multileader with one leader from 0,500 to 30,530, landing on, MText content.
    #[test]
    fn list_multileader_gives_leader_type_content_landing_vertices_and_style() {
        use codec::entities::{LeaderContentType, LeaderLine, LeaderRoot, MultiLeader, MultiLeaderPathType};
        units(4, 0, 4);
        let mut app = fresh_app();
        let mut line = LeaderLine::new(0);
        line.points = vec![Vector3::new(0.0, 500.0, 0.0), Vector3::new(30.0, 530.0, 0.0)];
        let mut root = LeaderRoot::new(0);
        root.lines.push(line);
        let mut multileader = MultiLeader::default();
        multileader.context.leader_roots.push(root);
        multileader.path_type = MultiLeaderPathType::StraightLineSegments;
        multileader.content_type = LeaderContentType::MText;
        multileader.enable_landing = true;
        let log = list_log(&mut app, EntityType::MultiLeader(Box::new(multileader)));
        assert_header(&log, "MULTILEADER");
        assert!(log.contains("Leader Type: StraightLeader"), "{log}");
        assert!(log.contains("Content Type: MTextContent"), "{log}");
        assert!(log.contains("Landing: ON"), "{log}");
        assert!(log.contains("Leader Number: 0"), "{log}");
        assert!(log.contains("Vertex: X=30.0000 Y=530.0000 Z=0.0000"), "{log}");
        assert!(log.contains("Multileader style: Standard"), "{log}");
    }

    /// A block reference is listed as AutoCAD lists it, then each attribute as its own
    /// object and the END SEQUENCE line.
    #[test]
    fn list_block_reference_gives_its_fields_then_its_attributes() {
        use codec::entities::{AttributeEntity, Insert};
        units(4, 0, 4);
        let mut app = fresh_app();
        let mut insert = Insert::new("BLKT", Vector3::new(200.0, 0.0, 0.0));
        let mut attribute = AttributeEntity::new("TAG".to_string(), "I".to_string());
        attribute.insertion_point = Vector3::new(220.0, 20.0, 0.0);
        attribute.height = 10.0;
        attribute.text_style = "Standard".to_string();
        insert.attributes.push(attribute);
        let log = list_log(&mut app, EntityType::Insert(insert));
        assert_header(&log, "BLOCK REFERENCE");
        assert!(log.contains("Block Name: \"BLKT\""), "{log}");
        assert!(log.contains("at point, X=200.0000 Y=0.0000 Z=0.0000"), "{log}");
        assert!(log.contains("X scale factor: 1.0000"), "{log}");
        assert!(log.contains("Y scale factor: 1.0000"), "{log}");
        assert!(log.contains("rotation angle: 0.0000"), "{log}");
        assert!(log.contains("Unit conversion: 1.0000"), "{log}");
        assert_header(&log, "ATTRIBUTE");
        assert!(log.contains("Style = \"Standard\""), "{log}");
        assert!(log.contains("start point, X=220.0000 Y=20.0000 Z=0.0000"), "{log}");
        assert!(log.contains("height 10.0000"), "{log}");
        assert!(log.contains("value I"), "{log}");
        assert!(log.contains("tag TAG"), "{log}");
        assert!(log.contains("rotation angle 0.0000"), "{log}");
        assert!(log.contains("width scale factor 1.0000"), "{log}");
        assert!(log.contains("obliquing angle 0.0000"), "{log}");
        assert!(log.contains("flags normal"), "{log}");
        assert!(log.contains("generation normal"), "{log}");
        assert_header(&log, "END SEQUENCE");
        let block = log.find("BLOCK REFERENCE").unwrap();
        let attrib = log.find("ATTRIBUTE").unwrap();
        assert!(block < attrib, "the block reference comes first: {log}");
    }

    /// A 50 x 30 rectangle made into a region lists its area, perimeter and bounding box.
    #[test]
    fn list_region_gives_area_perimeter_and_bounding_box() {
        units(4, 0, 4);
        let mut app = fresh_app();
        let i = app.active_tab;
        let mut rectangle = LwPolyline::new();
        for (x, y) in [(400.0, 0.0), (450.0, 0.0), (450.0, 30.0), (400.0, 30.0)] {
            rectangle.vertices.push(LwVertex::new(Vector2::new(x, y)));
        }
        rectangle.is_closed = true;
        let handle = app.tabs[i].scene.add_entity(EntityType::LwPolyline(rectangle));
        app.tabs[i].scene.select_entities(&[handle]);
        succeeds(&mut app, |a| a.dispatch_command("REGION"));
        let region: Vec<_> = app.tabs[i]
            .scene
            .document
            .entities()
            .filter(|e| matches!(e, EntityType::Region(_)))
            .map(|e| e.common().handle)
            .collect();
        assert_eq!(region.len(), 1, "the rectangle became one region");
        app.tabs[i].scene.select_entities(&region);
        succeeds(&mut app, |a| a.run_command_line("LIST"));
        let log = app.command_line.history_plain_text();
        assert_header(&log, "REGION");
        assert!(log.contains("Area: 1500.0000"), "{log}");
        assert!(log.contains("Perimeter: 160.0000"), "{log}");
        assert!(log.contains("Lower Bound X=400.0000 Y=0.0000 Z=0.0000"), "{log}");
        assert!(log.contains("Upper Bound X=450.0000 Y=30.0000 Z=0.0000"), "{log}");
    }

    /// A polygonal wipeout 500,0 to 550,30 lists its four boundary points in order.
    #[test]
    fn list_wipeout_gives_its_boundary_points() {
        use codec::entities::{Wipeout, WipeoutClipType};
        units(4, 0, 4);
        let mut app = fresh_app();
        let mut wipeout = Wipeout::new();
        wipeout.insertion_point = Vector3::new(500.0, 0.0, 0.0);
        wipeout.u_vector = Vector3::new(1.0, 0.0, 0.0);
        wipeout.v_vector = Vector3::new(0.0, 1.0, 0.0);
        wipeout.size = Vector2::new(50.0, 30.0);
        wipeout.clipping_enabled = true;
        wipeout.clip_type = WipeoutClipType::Polygonal;
        wipeout.clip_boundary_vertices = vec![
            Vector2::new(-25.0, 15.0),
            Vector2::new(25.0, 15.0),
            Vector2::new(25.0, -15.0),
            Vector2::new(-25.0, -15.0),
        ];
        let log = list_log(&mut app, EntityType::Wipeout(wipeout));
        assert_header(&log, "WIPEOUT");
        assert!(log.contains("Number of boundary points: 4"), "{log}");
        assert!(log.contains("at point, X=500.0000 Y=0.0000 Z=0.0000"), "{log}");
        assert!(log.contains("at point, X=550.0000 Y=0.0000 Z=0.0000"), "{log}");
        assert!(log.contains("at point, X=550.0000 Y=30.0000 Z=0.0000"), "{log}");
        assert!(log.contains("at point, X=500.0000 Y=30.0000 Z=0.0000"), "{log}");
    }

    /// AutoCAD's probe: 3DFACE 0,0,0 10,0,0 10,10,5 0,10,5 lists its four corners.
    #[test]
    fn list_3dface_gives_its_four_corners() {
        use codec::entities::Face3D;
        units(4, 0, 4);
        let mut app = fresh_app();
        let face = Face3D::new(
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(10.0, 0.0, 0.0),
            Vector3::new(10.0, 10.0, 5.0),
            Vector3::new(0.0, 10.0, 5.0),
        );
        let log = list_log(&mut app, EntityType::Face3D(face));
        assert_header(&log, "3D FACE");
        assert!(log.contains("first point, X=0.0000 Y=0.0000 Z=0.0000"), "{log}");
        assert!(log.contains("second point, X=10.0000 Y=0.0000 Z=0.0000"), "{log}");
        assert!(log.contains("third point, X=10.0000 Y=10.0000 Z=5.0000"), "{log}");
        assert!(log.contains("fourth point, X=0.0000 Y=10.0000 Z=5.0000"), "{log}");
    }

    /// AutoCAD's probe: an ATTDEF TAG2, prompt PROMPT, default VAL at 20,40 height 10
    /// lists its style, typeface, start point, height, default, prompt, tag and flags.
    #[test]
    fn list_attribute_definition_gives_default_prompt_and_tag() {
        use codec::entities::AttributeDefinition;
        units(4, 0, 4);
        let mut app = fresh_app();
        let mut definition = AttributeDefinition::new(
            "TAG2".to_string(),
            "PROMPT".to_string(),
            "VAL".to_string(),
        );
        definition.insertion_point = Vector3::new(20.0, 40.0, 0.0);
        definition.height = 10.0;
        definition.text_style = "Standard".to_string();
        let log = list_log(&mut app, EntityType::AttributeDefinition(definition));
        assert_header(&log, "ATTRIBUTE DEFINITION");
        assert!(log.contains("Style = \"Standard\""), "{log}");
        assert!(log.contains("start point, X=20.0000 Y=40.0000 Z=0.0000"), "{log}");
        assert!(log.contains("height 10.0000"), "{log}");
        assert!(log.contains("default VAL"), "{log}");
        assert!(log.contains("prompt PROMPT"), "{log}");
        assert!(log.contains("tag TAG2"), "{log}");
        assert!(log.contains("flags normal"), "{log}");
        assert!(log.contains("generation normal"), "{log}");
        assert!(!log.contains("value "), "a definition has a default, not a value: {log}");
    }

    /// AutoCAD's probe: MLINE 0,100 50,100 lists its justification, scale, style and vertices.
    #[test]
    fn list_mline_gives_justification_scale_style_and_vertices() {
        use codec::entities::{MLine, MLineJustification, MLineVertex};
        units(4, 0, 4);
        let mut app = fresh_app();
        let mut mline = MLine::new();
        mline.justification = MLineJustification::Top;
        mline.scale_factor = 1.0;
        mline.style_name = "STANDARD".to_string();
        mline.vertices = vec![
            MLineVertex::new(Vector3::new(0.0, 100.0, 0.0)),
            MLineVertex::new(Vector3::new(50.0, 100.0, 0.0)),
        ];
        let log = list_log(&mut app, EntityType::MLine(mline));
        assert_header(&log, "MLINE");
        assert!(log.contains("Justification = Top, Scale = 1.00, Style = STANDARD"), "{log}");
        assert!(log.contains("Vertex 0: X=0.0000 Y=100.0000 Z=0.0000"), "{log}");
        assert!(log.contains("Vertex 1: X=50.0000 Y=100.0000 Z=0.0000"), "{log}");
    }

    /// AutoCAD's probe: a 3D polyline 0,0,0 10,0,0 20,0,0 (a line) is open, 20 long, with its vertices.
    #[test]
    fn list_3d_polyline_gives_open_space_length_and_vertices() {
        use codec::entities::{Polyline3D, Vertex3DPolyline};
        units(4, 0, 4);
        let mut app = fresh_app();
        let mut polyline = Polyline3D::new();
        polyline.vertices = [0.0, 10.0, 20.0]
            .into_iter()
            .map(|x| Vertex3DPolyline::new(Vector3::new(x, 0.0, 0.0)))
            .collect();
        let log = list_log(&mut app, EntityType::Polyline3D(polyline));
        assert_header(&log, "POLYLINE");
        assert!(log.contains("Open space"), "{log}");
        assert!(log.contains("length 20.0000"), "{log}");
        assert!(log.contains("at point, X=0.0000 Y=0.0000 Z=0.0000"), "{log}");
        assert!(log.contains("at point, X=20.0000 Y=0.0000 Z=0.0000"), "{log}");
    }

    /// AutoCAD's probe: HELIX base 0,0,0, radius 10, height 30 in 3 turns lists its
    /// position, length 190.8680, radii, turns, step 10 and axis 0,0,1.
    #[test]
    fn list_helix_gives_position_length_radii_turns_step_and_axis() {
        use codec::entities::Helix;
        units(4, 0, 4);
        let mut app = fresh_app();
        let mut helix = Helix::new();
        helix.axis_base_point = Vector3::new(0.0, 0.0, 0.0);
        helix.axis_vector = Vector3::new(0.0, 0.0, 1.0);
        helix.radius = 10.0;
        helix.turns = 3.0;
        helix.turn_height = 10.0;
        let log = list_log(&mut app, EntityType::Helix(Box::new(helix)));
        assert_header(&log, "HELIX");
        assert!(log.contains("Position: X=0.0000 Y=0.0000 Z=0.0000"), "{log}");
        assert!(log.contains("Length: 190.8680"), "{log}");
        assert!(log.contains("Base radius: 10.0000"), "{log}");
        assert!(log.contains("Top radius: 10.0000"), "{log}");
        assert!(log.contains("Turns: 3.0000"), "{log}");
        assert!(log.contains("Step Dist: 10.0000"), "{log}");
        assert!(log.contains("Axis: X=0.0000 Y=0.0000 Z=1.0000"), "{log}");
    }

    /// A tolerance frame lists its text, start point, height and dimension style.
    #[test]
    fn list_tolerance_gives_text_start_point_height_and_style() {
        use codec::entities::Tolerance;
        units(4, 0, 4);
        let mut app = fresh_app();
        let mut tolerance = Tolerance::new();
        tolerance.insertion_point = Vector3::new(10.0, 20.0, 0.0);
        tolerance.text = "{\\Fgdt;p}%%v0.5".to_string();
        tolerance.text_height = 2.5;
        tolerance.dimension_style_name = "Standard".to_string();
        let log = list_log(&mut app, EntityType::Tolerance(tolerance));
        assert_header(&log, "TOLERANCE");
        assert!(log.contains("start point, X=10.0000 Y=20.0000 Z=0.0000"), "{log}");
        assert!(log.contains("height 2.5000"), "{log}");
        assert!(log.contains("dimension style: \"Standard\""), "{log}");
    }

    /// A raster image lists its start point and its size in pixels.
    #[test]
    fn list_raster_image_gives_start_point_and_size() {
        use codec::entities::RasterImage;
        units(4, 0, 4);
        let mut app = fresh_app();
        let image = RasterImage::new("plan.png", Vector3::new(30.0, 40.0, 0.0), 640.0, 480.0);
        let log = list_log(&mut app, EntityType::RasterImage(image));
        assert_header(&log, "RASTERIMAGE");
        assert!(log.contains("start point, X=30.0000 Y=40.0000 Z=0.0000"), "{log}");
        assert!(log.contains("Size: 640.0000 x 480.0000"), "{log}");
    }

    /// A PDF underlay lists its start point and its scale factors.
    #[test]
    fn list_underlay_gives_start_point_and_scale_factors() {
        use codec::entities::{Underlay, UnderlayType};
        units(4, 0, 4);
        let mut app = fresh_app();
        let mut underlay = Underlay::new(UnderlayType::Pdf);
        underlay.insertion_point = Vector3::new(5.0, 6.0, 0.0);
        underlay.x_scale = 2.0;
        underlay.y_scale = 2.0;
        let log = list_log(&mut app, EntityType::Underlay(underlay));
        assert_header(&log, "UNDERLAY");
        assert!(log.contains("start point, X=5.0000 Y=6.0000 Z=0.0000"), "{log}");
        assert!(log.contains("X scale factor: 2.0000"), "{log}");
        assert!(log.contains("Y scale factor: 2.0000"), "{log}");
    }

    /// A table lists its start point and the bounding box of its grid, whose lower
    /// corner is at the start point's x.
    #[test]
    fn list_table_gives_start_point_and_its_bounding_box() {
        use codec::entities::Table;
        units(4, 0, 4);
        let mut app = fresh_app();
        let mut table = Table::default();
        table.insertion_point = Vector3::new(12.0, 14.0, 0.0);
        let log = list_log(&mut app, EntityType::Table(Box::new(table)));
        assert_header(&log, "TABLE");
        assert!(log.contains("start point, X=12.0000 Y=14.0000 Z=0.0000"), "{log}");
        assert!(log.contains("Bounding Box: Lower Bound X=12.0000"), "{log}");
        assert!(log.contains("Upper Bound X="), "{log}");
    }

    /// A paper-space viewport lists its centre, width and height.
    #[test]
    fn list_viewport_gives_centre_width_and_height() {
        use codec::entities::Viewport;
        units(4, 0, 4);
        let mut app = fresh_app();
        let mut viewport = Viewport::new();
        viewport.center = Vector3::new(100.0, 75.0, 0.0);
        viewport.width = 200.0;
        viewport.height = 150.0;
        let log = list_log(&mut app, EntityType::Viewport(viewport));
        assert_header(&log, "VIEWPORT");
        assert!(log.contains("center point, X=100.0000 Y=75.0000 Z=0.0000"), "{log}");
        assert!(log.contains("Width: 200.0000"), "{log}");
        assert!(log.contains("Height: 150.0000"), "{log}");
    }

    #[test]
    fn list_hatch_gives_pattern_scale_angle_associativity_and_area() {
        units(4, 0, 4);
        let mut app = fresh_app();
        let log = list_log(&mut app, EntityType::Hatch(hatch_of("ANSI31", false)));
        assert!(log.contains("Hatch pattern ANSI31"), "{log}");
        assert!(log.contains("Hatch scale 2.0000"), "{log}");
        assert!(log.contains("Hatch angle 45.0000"), "{log}");
        assert!(log.contains("Associative"), "{log}");
        assert!(log.contains("Area 6000.0000"), "{log}");
        assert!(log.contains("Annotative: No"), "{log}");
        assert!(log.contains("Origin X=0.0000 Y=0.0000 Z=0.0000"), "{log}");
    }

    #[test]
    fn list_hatch_says_when_it_is_not_associative() {
        units(4, 0, 4);
        let mut app = fresh_app();
        let mut hatch = hatch_of("ANSI31", false);
        hatch.is_associative = false;
        let log = list_log(&mut app, EntityType::Hatch(hatch));
        assert!(log.contains("Not associative"), "{log}");
    }

    #[test]
    fn list_solid_hatch_has_no_scale_or_angle() {
        units(4, 0, 4);
        let mut app = fresh_app();
        let mut hatch = hatch_of("SOLID", false);
        hatch.is_solid = true;
        let log = list_log(&mut app, EntityType::Hatch(hatch));
        assert!(log.contains("Hatch pattern SOLID"), "{log}");
        assert!(!log.contains("Hatch scale") && !log.contains("Hatch angle"), "{log}");
    }

    /// The area LIST gives a hatch is the one its island style leaves filled:
    /// Outer keeps the island empty, Ignore fills across it.
    #[test]
    fn list_hatch_area_follows_its_island_style() {
        units(4, 0, 4);
        let mut app = fresh_app();
        let mut outer = hatch_of("ANSI31", true);
        outer.style = HatchStyleType::Outer;
        let log = list_log(&mut app, EntityType::Hatch(outer));
        assert!(log.contains("Area 5600.0000"), "Outer leaves the 20 x 20 island empty: {log}");

        let mut ignore = hatch_of("ANSI31", true);
        ignore.style = HatchStyleType::Ignore;
        let log = list_log(&mut app, EntityType::Hatch(ignore));
        assert!(log.contains("Area 6000.0000"), "Ignore fills across the island: {log}");
    }

    /// The number that follows `prefix` on the first output line that starts with it.
    fn number_after(log: &str, prefix: &str) -> f64 {
        let line = log
            .lines()
            .map(str::trim)
            .find(|line| line.starts_with(prefix))
            .unwrap_or_else(|| panic!("LIST has no `{prefix}` line in:\n{log}"));
        let value = line[prefix.len()..].split_whitespace().next().unwrap_or("").trim_end_matches('°');
        crate::entities::common::parse_f64(value).unwrap_or_else(|| panic!("`{line}` is not a number"))
    }

    /// The coordinator's frame as a lightweight polyline, drawn in the open drawing.
    fn coordinator_frame(app: &mut OpenCADStudio, closed: bool) -> codec::Handle {
        let mut frame = codec::LwPolyline::new();
        frame.is_closed = closed;
        frame.vertices = [(300.0, 200.0), (400.0, 200.0), (420.0, 280.0), (340.0, 320.0), (270.0, 260.0)]
            .iter()
            .map(|&(x, y)| codec::entities::LwVertex::new(codec::types::Vector2::new(x, y)))
            .collect();
        let i = app.active_tab;
        app.tabs[i].scene.add_entity(codec::EntityType::LwPolyline(frame))
    }

    /// PEDIT then LIST typed token by token on the frame with `option`, then LIST
    /// on the polyline: the output the command line holds afterwards.
    fn pedit_then_list(option: &str, closed: bool) -> String {
        let mut app = fresh_app();
        let i = app.active_tab;
        let handle = coordinator_frame(&mut app, closed);
        app.tabs[i].scene.select_entities(&[handle]);
        succeeds(&mut app, |a| a.run_command_line("PEDIT"));
        let _ = app.feed_active_cmd(option);
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        app.tabs[i].scene.deselect_all();
        succeeds(&mut app, |a| a.run_command_line("LIST"));
        let _ = app.feed_active_cmd("L");
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        app.command_line.history_plain_text()
    }

    #[test]
    fn pedit_start_clones_only_the_edited_polyline_among_ten_thousand_lines() {
        use crate::modules::draw::modify::pedit::take_start_entity_clones;
        let mut app = fresh_app();
        let i = app.active_tab;
        for x in 0..10000 {
            app.tabs[i].scene.add_entity(EntityType::Line(Line::from_points(
                Vector3::new(x as f64, 0.0, 0.0), Vector3::new(x as f64, 10.0, 0.0),
            )));
        }
        let handle = coordinator_frame(&mut app, false);
        app.tabs[i].scene.select_entities(&[handle]);
        take_start_entity_clones();
        succeeds(&mut app, |a| a.run_command_line("PEDIT"));
        assert_eq!(take_start_entity_clones(), 1, "only the edit target is cloned");
        succeeds(&mut app, |a| a.feed_active_cmd("C"));
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        succeeds(&mut app, |a| a.run_command_line("U"));
        assert!(matches!(app.tabs[i].scene.document.get_entity(handle), Some(EntityType::LwPolyline(p)) if !p.is_closed));
    }

    #[test]
    fn pedit_closes_a_3d_polyline_through_the_command_path() {
        use codec::entities::{Polyline3D, Vertex3DPolyline};
        let mut app = fresh_app();
        let i = app.active_tab;
        let mut polyline = Polyline3D::new();
        polyline.vertices = [Vector3::ZERO, Vector3::new(10.0, 0.0, 5.0), Vector3::new(10.0, 10.0, 10.0)]
            .into_iter().map(Vertex3DPolyline::new).collect();
        let handle = app.tabs[i].scene.add_entity(EntityType::Polyline3D(polyline));
        app.tabs[i].scene.select_entities(&[handle]);
        succeeds(&mut app, |a| a.run_command_line("PEDIT"));
        succeeds(&mut app, |a| a.feed_active_cmd("C"));
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        assert!(matches!(app.tabs[i].scene.document.get_entity(handle), Some(EntityType::Polyline3D(p)) if p.is_closed()));
    }

    fn fuzz_join_arc(kind: &str, fuzz: &str, other: [(f64, f64); 2]) -> codec::LwPolyline {
        let mut app = fresh_app();
        let i = app.active_tab;
        // A positive semicircle (0,0) -> (2,0) has bulge tan(pi/4)=1,
        // centre (1,0), radius 1. Its next quarter ends at (1,1).
        let mut arc = LwPolyline::new();
        arc.vertices = vec![LwVertex::with_bulge(Vector2::new(0.0, 0.0), 1.0), LwVertex::new(Vector2::new(2.0, 0.0))];
        let arc = app.tabs[i].scene.add_entity(EntityType::LwPolyline(arc));
        let mut line = LwPolyline::new();
        line.vertices = other.into_iter().map(|(x, y)| LwVertex::new(Vector2::new(x, y))).collect();
        let line = app.tabs[i].scene.add_entity(EntityType::LwPolyline(line));
        succeeds(&mut app, |a| a.run_command_line("PEDIT"));
        succeeds(&mut app, |a| a.feed_active_cmd("M"));
        succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(vec![arc, line])));
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        for token in ["J", "J", kind, fuzz] {
            succeeds(&mut app, |a| a.feed_active_cmd(token));
        }
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        assert!(app.tabs[i].scene.document.get_entity(line).is_none(), "the second path was joined");
        let Some(EntityType::LwPolyline(joined)) = app.tabs[i].scene.document.get_entity(arc) else { panic!("joined polyline"); };
        joined.clone()
    }

    #[test]
    fn pedit_fuzz_join_add_keeps_a_bulged_terminal_bit_exact() {
        // The selected coordinate scale is 3: connector limit 3*0.5=1.5,
        // so the one-unit gap receives a straight connector.
        let joined = fuzz_join_arc("A", "0.5", [(3.0, 0.0), (3.0, 2.0)]);
        assert_eq!(joined.vertices[0].bulge.to_bits(), 1.0f64.to_bits());
    }

    #[test]
    fn pedit_fuzz_join_refuses_trimming_past_the_fixed_arc_end() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let mut source = LwPolyline::new();
        // The terminal quarter circle (1,0)->(0,1) has centre (0,0),
        // radius 1 and bulge tan(pi/8)=sqrt(2)-1. The long prefix keeps
        // the other exposed terminal out of the three-unit fuzz distance.
        source.vertices = vec![
            LwVertex::new(Vector2::new(-10.0, 0.0)),
            LwVertex::with_bulge(Vector2::new(1.0, 0.0), std::f64::consts::SQRT_2 - 1.0),
            LwVertex::new(Vector2::new(0.0, 1.0)),
        ];
        let source = app.tabs[i].scene.add_entity(EntityType::LwPolyline(source));
        let mut other = LwPolyline::new();
        other.vertices = vec![LwVertex::new(Vector2::new(0.6, -2.0)), LwVertex::new(Vector2::new(0.6, -3.0))];
        let other = app.tabs[i].scene.add_entity(EntityType::LwPolyline(other));
        let before = [source, other].map(|handle| app.tabs[i].scene.document.get_entity(handle).cloned());
        let undo_before = app.tabs[i].history.undo_stack.len();
        succeeds(&mut app, |a| a.run_command_line("PEDIT"));
        succeeds(&mut app, |a| a.feed_active_cmd("M"));
        succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(vec![source, other])));
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        for token in ["J", "J", "E", "3"] {
            succeeds(&mut app, |a| a.feed_active_cmd(token));
        }
        // x=3/5 meets the circle at y=+/-4/5. The nearer joint is below
        // the fixed arc start: wrapping that trim would create a major arc.
        assert_eq!([source, other].map(|handle| app.tabs[i].scene.document.get_entity(handle).cloned()), before);
        assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before);
        assert!(app.command_line.history_plain_text().contains("PEDIT: 2 object(s) cannot be joined."));
    }

    #[test]
    fn pedit_fuzz_join_extend_preserves_the_terminal_circle() {
        // The vertical terminal x=1 from y=3 to y=2 extends to (1,1).
        // Its distance to the joint is 1; the arc end moves sqrt(2) < 2.
        let joined = fuzz_join_arc("E", "2", [(1.0, 2.0), (1.0, 3.0)]);
        let a = &joined.vertices[0];
        let b = &joined.vertices[1];
        let arc = kernel::geom2d::BulgeArc::from_bulge([a.location.x, a.location.y], [b.location.x, b.location.y], a.bulge).unwrap();
        assert!((arc.center[0] - 1.0).abs() <= 1e-9);
        assert!(arc.center[1].abs() <= 1e-9);
        assert!((arc.radius - 1.0).abs() <= 1e-9);
    }

    /// LIST of a spline-fit POLYLINE, typed token by token, lists AutoCAD's
    /// fields: the open-spline heading, the drawn curve's length and area
    /// (AutoCAD: 292.23095862 and 9381.73828125), then 22 vertices, five of them
    /// spline control points and seventeen inserted by spline fitting.
    #[test]
    fn list_of_a_spline_fit_polyline_gives_autocad_fields_token_by_token() {
        let log = pedit_then_list("S", false);
        assert!(log.lines().any(|line| line.trim() == "Open spline"), "{log}");
        assert!((number_after(&log, "length ") - 292.23095862).abs() <= 1e-3, "{log}");
        assert!((number_after(&log, "area ") - 9381.73828125).abs() <= 1e-3, "{log}");
        assert_eq!(log.matches("at point,").count(), 22, "{log}");
        assert_eq!(log.matches("(Spline control point)").count(), 5, "{log}");
        assert_eq!(log.matches("(Inserted by spline fitting)").count(), 17, "{log}");
        assert!(!log.contains("bulge "), "a spline-fit vertex has no arc fields: {log}");
    }

    /// LIST of a curve-fit POLYLINE: the POLYLINE heading and the curve kind,
    /// AutoCAD's length and area (391.32831083 and 16443.85251542), the fit
    /// points, and each arc's bulge, centre, radius and angles (AutoCAD: first
    /// arc bulge 0.18657453, centre 350.34210529 / 255.37631582, radius
    /// 74.83891981, end angle 270, start angle 228 to the whole degree).
    #[test]
    fn list_of_a_curve_fit_polyline_gives_autocad_fields_token_by_token() {
        let log = pedit_then_list("F", false);
        assert_header(&log, "POLYLINE");
        assert!(log.lines().any(|line| line.trim() == "Open"), "{log}");
        assert!((number_after(&log, "length ") - 391.32831083).abs() <= 1e-3, "{log}");
        assert!((number_after(&log, "area ") - 16443.85251542).abs() <= 1e-3, "{log}");
        assert_eq!(log.matches("(Inserted by curve fitting)").count(), 4, "{log}");
        assert_eq!(log.matches("bulge ").count(), 8, "{log}");
        assert!((number_after(&log, "bulge ") - 0.18657453).abs() <= 1e-4, "{log}");
        assert!((number_after(&log, "radius ") - 74.83891981).abs() <= 1e-3, "{log}");
        assert!((number_after(&log, "end angle ") - 270.0).abs() <= 1e-3, "{log}");
        assert_eq!(number_after(&log, "start angle ").round() as i64, 228, "{log}");
        let centre = log
            .lines()
            .map(str::trim)
            .find(|line| line.starts_with("center "))
            .expect("the first arc's centre");
        assert!(centre.starts_with("center X=350.3421 Y=255.3763"), "{centre}");
    }

    /// LIST of a closed spline-fit POLYLINE gives the closed heading and the
    /// perimeter of the drawn curve (AutoCAD: 353.05771296) in place of a length.
    #[test]
    fn list_of_a_closed_spline_fit_polyline_gives_its_perimeter() {
        let log = pedit_then_list("S", true);
        assert!(log.lines().any(|line| line.trim() == "Closed spline"), "{log}");
        assert!((number_after(&log, "perimeter ") - 353.05771296).abs() <= 1e-3, "{log}");
        assert!(!log.contains("\n    length "), "{log}");
    }

    /// A negative bulge is a clockwise arc, and AutoCAD lists it counter-clockwise
    /// from its second end: the arc from (100,0) to (100,100) with bulge -0.5 has
    /// centre (137.5, 50) and radius 62.5, and runs from angle 126.8699 to 233.1301 (whole degrees at AUPREC 0).
    #[test]
    fn list_of_a_negative_bulge_arc_runs_counter_clockwise_as_autocad() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let mut polyline = codec::entities::Polyline2D::new();
        polyline.flags = codec::entities::polyline::PolylineFlags::from_bits(2);
        polyline.vertices = [((100.0, 0.0), -0.5), ((100.0, 100.0), 0.0)]
            .iter()
            .map(|&((x, y), bulge)| {
                let mut vertex = codec::entities::polyline::Vertex2D::new(codec::types::Vector3::new(x, y, 0.0));
                vertex.bulge = bulge;
                vertex
            })
            .collect();
        app.tabs[i].scene.add_entity(codec::EntityType::Polyline2D(polyline));
        succeeds(&mut app, |a| a.run_command_line("LIST"));
        let _ = app.feed_active_cmd("L");
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        let log = app.command_line.history_plain_text();
        assert!(
            log.lines().any(|line| line.trim().starts_with("center X=137.5000 Y=50.0000")),
            "{log}"
        );
        assert!((number_after(&log, "radius ") - 62.5).abs() <= 1e-3, "{log}");
        // AUPREC 0 (the default): whole degrees, as AutoCAD prints them.
        assert_eq!(number_after(&log, "start angle ").round() as i64, 127, "{log}");
        assert_eq!(number_after(&log, "end angle ").round() as i64, 233, "{log}");
    }
}

#[cfg(test)]
mod measuregeom_flow_tests {
    use crate::app::test_outcome::{refused, reply_ok, succeeds};
    use crate::app::OpenCADStudio;
    use crate::command::StepInput;
    use codec::entities::{Circle, Line};
    use codec::types::Vector3;
    use codec::EntityType;
    use glam::DVec3;

    /// A fresh drawing with decimal lengths at LUPREC 4 and decimal degrees at
    /// AUPREC 4, set in its header so every step reads the same units.
    fn fresh_app() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        let header = &mut app.tabs[app.active_tab].scene.document.header;
        header.linear_unit_format = 2;
        header.linear_unit_precision = 4;
        header.angular_unit_format = 0;
        header.angular_unit_precision = 4;
        app
    }

    fn prompt(app: &OpenCADStudio) -> Option<String> {
        app.tabs[app.active_tab].active_cmd.as_ref().map(|c| c.prompt())
    }

    fn history(app: &OpenCADStudio) -> String {
        app.command_line.history_plain_text()
    }

    fn add_circle(app: &mut OpenCADStudio, x: f64, y: f64, radius: f64) -> codec::Handle {
        let mut circle = Circle::default();
        circle.center = Vector3::new(x, y, 0.0);
        circle.radius = radius;
        app.tabs[app.active_tab].scene.add_entity(EntityType::Circle(circle))
    }

    const OPTIONS: &str = "MEASUREGEOM  Enter an option [Distance/Radius/Angle/ARea/Volume/Quick/Mode/eXit] <";
    const AREA_FIRST: &str =
        "MEASUREGEOM  Specify first corner point or [Object/Add area/Subtract area/eXit] <Object>:";

    /// After a distance the option prompt comes back, offering Distance; Enter
    /// repeats it and eXit ends the command.
    #[test]
    fn a_distance_hands_the_option_prompt_back_and_enter_repeats_distance() {
        let mut app = fresh_app();
        let i = app.active_tab;
        succeeds(&mut app, |a| a.run_command_line("MEASUREGEOM"));
        assert_eq!(prompt(&app).as_deref(), Some("MEASUREGEOM  Enter an option [Distance/Radius/Angle/ARea/Volume/Quick/Mode/eXit] <Distance>:"));
        let _ = app.feed_active_cmd("D");
        let _ = app.feed_active_cmd("0,0");
        let _ = app.feed_active_cmd("3,4");
        let log = history(&app);
        assert!(log.contains("Distance = 5.0000,  Angle in XY Plane = 53.1301"), "{log}");
        assert!(log.contains("Angle from XY Plane = 0.0000"), "{log}");
        assert!(log.contains("Delta Y = 4.0000"), "{log}");
        assert!(prompt(&app).is_some_and(|p| p.starts_with(OPTIONS) && p.ends_with("<Distance>:")));

        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        assert_eq!(prompt(&app).as_deref(), Some("MEASUREGEOM  Specify first point:"));
        succeeds(&mut app, |a| a.feed_command(StepInput::Escape));
        assert!(app.tabs[i].active_cmd.is_none(), "Escape ends the command");
    }

    /// The option prompt takes eXit, which ends the command.
    #[test]
    fn exit_at_the_option_prompt_ends_the_measure() {
        let mut app = fresh_app();
        let i = app.active_tab;
        succeeds(&mut app, |a| a.run_command_line("MEASUREGEOM"));
        let _ = app.feed_active_cmd("X");
        assert!(app.tabs[i].active_cmd.is_none());
    }

    #[test]
    fn a_radius_pick_reports_and_offers_radius_next() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let circle = add_circle(&mut app, 0.0, 0.0, 15.0);
        succeeds(&mut app, |a| a.run_command_line("MEASUREGEOM"));
        let _ = app.feed_active_cmd("R");
        succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(circle, DVec3::new(15.0, 0.0, 0.0))));
        assert!(history(&app).contains("Radius = 15.0000,  Diameter = 30.0000"));
        assert!(prompt(&app).is_some_and(|p| p.starts_with(OPTIONS) && p.ends_with("<Radius>:")));
        let _ = app.feed_active_cmd("X");
        assert!(app.tabs[i].active_cmd.is_none());
    }

    /// ARea Object on a circle of radius 15: the area and circumference of
    /// AutoCAD's reference, then the option prompt offering ARea.
    #[test]
    fn area_object_gives_area_and_circumference_then_offers_area_again() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let circle = add_circle(&mut app, 150.0, 30.0, 15.0);
        succeeds(&mut app, |a| a.run_command_line("MEASUREGEOM"));
        let _ = app.feed_active_cmd("AR");
        assert_eq!(prompt(&app).as_deref(), Some(AREA_FIRST));
        let _ = app.feed_active_cmd("O");
        assert_eq!(prompt(&app).as_deref(), Some("MEASUREGEOM  Select objects:"));
        succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(circle, DVec3::new(165.0, 30.0, 0.0))));
        let log = history(&app);
        assert!(log.contains("Area = 706.8583,  Circumference = 94.2478"), "{log}");
        assert!(prompt(&app).is_some_and(|p| p.starts_with(OPTIONS) && p.ends_with("<ARea>:")));
        let _ = app.feed_active_cmd("X");
        assert!(app.tabs[i].active_cmd.is_none());
    }

    /// The rectangle 100 x 60 added, the circle of radius 15 subtracted: the
    /// running totals of AutoCAD's reference, 6000 and then 5293.1417.
    #[test]
    fn add_then_subtract_keep_a_running_total_as_autocad() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let circle = add_circle(&mut app, 150.0, 30.0, 15.0);
        succeeds(&mut app, |a| a.run_command_line("MEASUREGEOM"));
        let _ = app.feed_active_cmd("AR");
        let _ = app.feed_active_cmd("A");
        for corner in ["0,0", "100,0", "100,60", "0,60"] {
            let _ = app.feed_active_cmd(corner);
        }
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        let log = history(&app);
        assert!(log.contains("Area = 6000.0000,  Perimeter = 320.0000"), "{log}");
        assert!(log.contains("Total area = 6000.0000"), "{log}");
        assert_eq!(
            prompt(&app).as_deref(),
            Some("MEASUREGEOM  Specify first corner point or [Object/Subtract area/eXit]:"),
            "the ADD run stays at its corner prompt"
        );

        let _ = app.feed_active_cmd("S");
        assert_eq!(
            prompt(&app).as_deref(),
            Some("MEASUREGEOM  Specify first corner point or [Object/Add area/eXit]:")
        );
        let _ = app.feed_active_cmd("O");
        succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(circle, DVec3::new(165.0, 30.0, 0.0))));
        let log = history(&app);
        assert!(log.contains("Area = 706.8583,  Circumference = 94.2478"), "{log}");
        assert!(log.contains("Total area = 5293.1417"), "{log}");
        assert_eq!(
            prompt(&app).as_deref(),
            Some("MEASUREGEOM  Specify first corner point or [Object/Add area/eXit]:")
        );
        let _ = app.feed_active_cmd("X");
        assert!(prompt(&app).is_some_and(|p| p.starts_with(OPTIONS) && p.ends_with("<ARea>:")));
        assert!(app.tabs[i].active_cmd.is_some(), "eXit from ARea returns to the options");
    }

    /// A line encloses nothing: the object is refused by name and asked again.
    #[test]
    fn an_object_with_no_area_is_refused_and_asked_for_again() {
        let mut app = fresh_app();
        let line = app.tabs[app.active_tab]
            .scene
            .add_entity(EntityType::Line(Line::from_points(
                Vector3::new(0.0, 0.0, 0.0),
                Vector3::new(10.0, 0.0, 0.0),
            )));
        succeeds(&mut app, |a| a.run_command_line("MEASUREGEOM"));
        let _ = app.feed_active_cmd("AR");
        let _ = app.feed_active_cmd("O");
        refused(&mut app, "MEASUREGEOM: the selected object has no area.", |a| a.feed_command(StepInput::EntityPick(line, DVec3::new(5.0, 0.0, 0.0))));
        assert!(history(&app).contains("MEASUREGEOM: the selected object has no area."));
        assert_eq!(prompt(&app).as_deref(), Some("MEASUREGEOM  Select objects:"));
    }

    /// Quick is not built: it is refused by name and the
    /// option prompt stays up.
    #[test]
    fn quick_is_refused_by_name_and_mode_asks_the_quick_default_question() {
        let mut app = fresh_app();
        succeeds(&mut app, |a| a.run_command_line("MEASUREGEOM"));
        for (token, name) in [("Q", "Quick")] {
            let _ = app.feed_active_cmd(token);
            assert!(
                history(&app).contains(&format!("MEASUREGEOM: {name} is not available yet.")),
                "{name} is named"
            );
            assert!(prompt(&app).is_some_and(|p| p.starts_with(OPTIONS)));
        }
        let _ = app.feed_active_cmd("M");
        assert_eq!(
            prompt(&app).as_deref(),
            Some("MEASUREGEOM  Always default to quick measure behavior? [Yes/No] <No>:")
        );
        let _ = app.feed_active_cmd("N");
        assert!(prompt(&app).is_some_and(|p| p.starts_with(OPTIONS)));
    }

    #[test]
    fn escape_ends_a_measure_at_any_prompt() {
        let mut app = fresh_app();
        let i = app.active_tab;
        succeeds(&mut app, |a| a.run_command_line("MEASUREGEOM"));
        let _ = app.feed_active_cmd("AR");
        succeeds(&mut app, |a| a.feed_command(StepInput::Escape));
        assert!(app.tabs[i].active_cmd.is_none());
    }

    /// The ribbon's Radius entry starts at its object prompt, with no option
    /// step in front of it.
    #[test]
    fn the_radius_ribbon_entry_starts_at_its_object_prompt() {
        let mut app = fresh_app();
        succeeds(&mut app, |a| a.run_command_line("MEASUREGEOM_RADIUS"));
        assert_eq!(prompt(&app).as_deref(), Some("MEASUREGEOM  Select arc or circle:"));
    }
}

#[cfg(test)]
mod w13q_inquiry_tests {
    use crate::app::test_outcome::{refused, reply_ok, succeeds};
    use crate::app::{Message, OpenCADStudio};
    use crate::entities::common::{set_unit_context, UnitContext};
    use codec::entities::{Insert, Line, LwPolyline, LwVertex, Polyline, Text};
    use codec::tables::BlockRecord;
    use codec::types::{Vector2, Vector3};
    use codec::EntityType;

    fn units(luprec: i16) {
        set_unit_context(UnitContext {
            lunits: 2,
            luprec,
            aunits: 0,
            auprec: 4,
            angbase: 0.0,
            angdir_cw: false,
        });
    }

    fn fresh_app() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        app
    }

    fn history(app: &OpenCADStudio) -> String {
        app.command_line.history_plain_text()
    }

    /// The history text written after `before` was taken.
    fn added_since(app: &OpenCADStudio, before: &str) -> String {
        history(app).get(before.len()..).unwrap_or_default().to_string()
    }

    /// Q1-028: a base angle that is not a finite number keeps the drawing's own
    /// value and the command line says why.
    #[test]
    fn drawing_units_apply_keeps_the_base_angle_when_it_is_not_finite() {
        let mut app = fresh_app();
        let i = app.active_tab;
        app.tabs[i].scene.document.header.angle_base = 0.25;
        for text in ["inf", "NaN", "-inf"] {
            app.drawing_units = Some(crate::ui::window::drawing_units::State {
                linear_format: 2,
                linear_precision: 4,
                angular_format: 0,
                angular_precision: 4,
                clockwise: false,
                base_angle: text.into(),
                insertion_units: 0,
            });
            let _ = app.update(Message::DrawingUnitsApply);
            let base = app.tabs[i].scene.document.header.angle_base;
            assert_eq!(base, 0.25, "base angle {text} must keep the drawing's value");
        }
        assert!(history(&app).contains("not a finite number"), "{}", history(&app));
    }

    /// Q1-030: CAL takes powers, the trigonometric, logarithmic and rounding
    /// functions and the constants, and prints up to six decimal places.
    #[test]
    fn cal_takes_powers_functions_and_constants_and_prints_six_decimals() {
        units(4);
        let cases = [
            ("2^10", "= 1024"),
            ("2^3^2", "= 512"),
            ("-2^2", "= -4"),
            ("sqrt(16)+pi", "= 7.141593"),
            ("sin(30)", "= 0.5"),
            ("cos(60)", "= 0.5"),
            ("tan(45)", "= 1"),
            ("asin(0.5)", "= 30"),
            ("acos(0.5)", "= 60"),
            ("atan(1)", "= 45"),
            ("ln(exp(1))", "= 1"),
            ("log(1000)", "= 3"),
            ("abs(-3)", "= 3"),
            ("round(2.5)", "= 3"),
            ("trunc(-2.7)", "= -2"),
            ("0.1+0.2", "= 0.3"),
            ("e", "= 2.718282"),
            ("1e3", "= 1000"),
            ("2*pi", "= 6.283185"),
        ];
        for (expr, want) in cases {
            let mut app = fresh_app();
            succeeds(&mut app, |a| a.run_command_line(&format!("CAL {expr}")));
            let text = history(&app);
            assert!(text.trim_end().ends_with(want), "CAL {expr} should print {want}: {text}");
        }
    }

    /// Q1-030: what CAL cannot evaluate is refused by name and prints no number.
    #[test]
    fn cal_refuses_what_it_cannot_evaluate_with_a_message() {
        units(4);
        let cases = [
            ("1/0", "division by zero"),
            ("sqrt(-1)", "sqrt"),
            ("asin(2)", "asin"),
            ("ln(0)", "ln"),
            ("log(-5)", "log"),
            ("(1+2", "missing ')'"),
            ("2+", "unexpected end"),
            ("foo(2)", "foo"),
            ("10^400", "not a finite"),
        ];
        for (expr, why) in cases {
            let mut app = fresh_app();
            app.command_line.last_error = None;
            refused(&mut app, why, |a| a.run_command_line(&format!("CAL {expr}")));
            let text = history(&app);
            assert!(app.command_line.last_error.is_some(), "CAL {expr} should be an error: {text}");
            assert!(text.contains(why), "CAL {expr} should name {why}: {text}");
            assert!(!text.contains("NaN") && !text.contains("inf"), "CAL {expr}: {text}");
        }
    }

    /// Q1-004: a legacy POLYLINE lists as an open space with its length and vertices.
    #[test]
    fn list_legacy_polyline_gives_open_space_length_and_vertices() {
        units(4);
        let mut app = fresh_app();
        let i = app.active_tab;
        let polyline = Polyline::from_points(vec![
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(10.0, 0.0, 0.0),
            Vector3::new(20.0, 0.0, 0.0),
        ]);
        let handle = app.tabs[i].scene.add_entity(EntityType::Polyline(polyline));
        app.tabs[i].scene.select_entities(&[handle]);
        succeeds(&mut app, |a| a.run_command_line("LIST"));
        let text = history(&app);
        assert!(text.contains("Open space"), "{text}");
        assert!(text.contains("length 20.0000"), "{text}");
        assert!(text.contains("at point, X=0.0000 Y=0.0000 Z=0.0000"), "{text}");
        assert!(text.contains("at point, X=20.0000 Y=0.0000 Z=0.0000"), "{text}");
        assert!(!text.contains("not measurable"), "{text}");
    }

    /// Q1-007: LIST of a block reference reports the definition's own flags.
    #[test]
    fn list_block_reference_reports_the_definitions_scale_and_explode_flags() {
        units(4);
        let mut app = fresh_app();
        let i = app.active_tab;
        let mut record = BlockRecord::new("FLAGS");
        record.handle = app.tabs[i].scene.document.allocate_handle();
        record.explodable = false;
        record.scale_uniformly = true;
        app.tabs[i].scene.document.block_records.add(record).unwrap();
        let handle = app.tabs[i]
            .scene
            .add_entity(EntityType::Insert(Insert::new("FLAGS", Vector3::new(0.0, 0.0, 0.0))));
        app.tabs[i].scene.select_entities(&[handle]);
        succeeds(&mut app, |a| a.run_command_line("LIST"));
        let text = history(&app);
        assert!(text.contains("Scale uniformly: Yes"), "{text}");
        assert!(text.contains("Allow exploding: No"), "{text}");
    }

    /// Q1-005: a short DBLIST keeps its first object in the history and names no
    /// lines as left out.
    #[test]
    fn dblist_of_a_short_drawing_keeps_its_first_object() {
        units(4);
        let mut app = fresh_app();
        let i = app.active_tab;
        let first = app.tabs[i].scene.add_entity(EntityType::Line(Line::from_points(
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(1.0, 0.0, 0.0),
        )));
        for x in 1..100 {
            let x = f64::from(x);
            app.tabs[i].scene.add_entity(EntityType::Line(Line::from_points(
                Vector3::new(x, 0.0, 0.0),
                Vector3::new(x + 1.0, 0.0, 0.0),
            )));
        }
        succeeds(&mut app, |a| a.run_command_line("DBLIST"));
        let text = history(&app);
        assert!(text.contains(&format!("Handle = {:x}", first.value())), "{text}");
        assert!(text.contains("DBLIST: 100 objects."), "{text}");
        assert!(!text.contains("left out"), "{text}");
    }

    /// Adds a 50 x 30 rectangle at (400,0) and makes it a region.
    fn region_50_by_30(app: &mut OpenCADStudio) -> codec::Handle {
        let i = app.active_tab;
        let mut rectangle = LwPolyline::new();
        for (x, y) in [(400.0, 0.0), (450.0, 0.0), (450.0, 30.0), (400.0, 30.0)] {
            rectangle.vertices.push(LwVertex::new(Vector2::new(x, y)));
        }
        rectangle.is_closed = true;
        let handle = app.tabs[i].scene.add_entity(EntityType::LwPolyline(rectangle));
        app.tabs[i].scene.select_entities(&[handle]);
        succeeds(app, |a| a.dispatch_command("REGION"));
        app.tabs[i]
            .scene
            .document
            .entities()
            .filter(|e| matches!(e, EntityType::Region(_)))
            .map(|e| e.common().handle)
            .next()
            .expect("the rectangle became a region")
    }

    /// Q1-001 and Q1-002: MASSPROP reports a region's measures in the drawing's
    /// precision and names the object it cannot measure.
    #[test]
    fn massprop_reports_a_region_in_the_drawing_precision_and_names_what_it_skips() {
        let mut app = fresh_app();
        let i = app.active_tab;
        // The drawing's own LUPREC is what the report uses.
        app.tabs[i].scene.document.header.linear_unit_precision = 2;
        units(2);
        let region = region_50_by_30(&mut app);
        let text = Text {
            value: "Hello".to_string(),
            height: 5.0,
            style: "Standard".to_string(),
            ..Text::default()
        };
        let text_handle = app.tabs[i].scene.add_entity(EntityType::Text(text));
        app.tabs[i].scene.select_entities(&[region, text_handle]);
        let before = history(&app);
        succeeds(&mut app, |a| a.run_command_line("MASSPROP"));
        let out = added_since(&app, &before);
        assert!(out.lines().any(|l| l.starts_with("Area:") && l.ends_with("1500.00")), "{out}");
        assert!(out.lines().any(|l| l.starts_with("Perimeter:") && l.ends_with("160.00")), "{out}");
        assert!(out.contains("X: 400.00  --  450.00") && out.contains("Y: 0.00  --  30.00"), "{out}");
        assert!(out.contains("X: 425.00") && out.contains("Y: 15.00"), "{out}");
        assert!(out.contains("X: 450000.00") && out.contains("Y: 271250000.00"), "{out}");
        assert!(out.contains("XY: -9562500.00"), "{out}");
        assert!(out.contains(&format!("X: {:.2}", 300f64.sqrt())), "{out}");
        assert!(out.contains(&format!("Y: {:.2}", (271_250_000.0f64 / 1500.0).sqrt())), "{out}");
        assert!(out.contains("I: 112500.00 along [1.00 0.00]"), "{out}");
        assert!(out.contains("J: 312500.00 along [0.00 1.00]"), "{out}");
        assert!(out.contains("1 object is not a region or solid"), "{out}");
    }

    /// The MASSPROP example region: the rectangle (20, 10)-(30, 15) with a radius-1
    /// disc at (23, 12) taken out, made from its loops as REGION makes one.
    fn example_region(app: &mut OpenCADStudio) -> codec::Handle {
        use kernel::geom2d::{Circle as CurveCircle, Curve, Line};
        let corners = [[20.0, 10.0], [30.0, 10.0], [30.0, 15.0], [20.0, 15.0]];
        let rectangle: Vec<Curve> = (0..4)
            .map(|k| Curve::Line(Line { start: corners[k], end: corners[(k + 1) % 4] }))
            .collect();
        let disc = vec![Curve::Circle(CurveCircle { centre: [23.0, 12.0], radius: 1.0 })];
        let region = crate::scene::model::presspull_model::region_from_loops(
            &[rectangle, disc],
            crate::command::WorkingPlane::default(),
        )
        .expect("the example region is made");
        let i = app.active_tab;
        app.tabs[i].scene.add_entity(region)
    }

    /// Q1-001 and Q1-002: the MASSPROP example, a rectangle with a disc taken out,
    /// prints AutoCAD's report line for line at LUPREC 4.
    #[test]
    fn massprop_of_the_example_region_prints_autocads_report() {
        units(4);
        let mut app = fresh_app();
        let i = app.active_tab;
        app.tabs[i].scene.document.header.linear_unit_precision = 4;
        let region = example_region(&mut app);
        app.tabs[i].scene.select_entities(&[region]);
        succeeds(&mut app, |a| a.run_command_line("MASSPROP"));
        let out = history(&app);
        let report: Vec<&str> = out.lines().skip_while(|line| !line.starts_with("----")).collect();
        let expected = [
            "----------------   REGIONS   ----------------",
            "Area:                    46.8584",
            "Perimeter:               36.2832",
            "Bounding box:         X: 20.0000  --  30.0000",
            "                      Y: 10.0000  --  15.0000",
            "Centroid:             X: 25.1341",
            "                      Y: 12.5335",
            "Moments of inertia:   X: 7463.4919",
            "                      Y: 30003.9788",
            "Product of inertia:  XY: -14757.9204",
            "Radii of gyration:    X: 12.6205",
            "                      Y: 25.3044",
            "Principal moments and X-Y directions about centroid:",
            "                      I: 102.5058 along [0.9999 -0.0112]",
            "                      J: 402.5099 along [0.0112 0.9999]",
        ];
        assert_eq!(report, expected, "{out}");
    }

    /// MASSPROP with nothing it can measure says so, and never prints a silent empty result.
    #[test]
    fn massprop_with_only_text_says_there_is_nothing_to_measure() {
        units(2);
        let mut app = fresh_app();
        let i = app.active_tab;
        let text = Text {
            value: "Hello".to_string(),
            height: 5.0,
            style: "Standard".to_string(),
            ..Text::default()
        };
        let text_handle = app.tabs[i].scene.add_entity(EntityType::Text(text));
        app.tabs[i].scene.select_entities(&[text_handle]);
        refused(&mut app, "No solids or regions selected.", |a| a.run_command_line("MASSPROP"));
        let out = history(&app);
        assert!(out.contains("No solids or regions selected."), "{out}");
    }

    /// PA2-019: ATTEXT names DATAEXTRACTION and opens nothing; DATAEXTRACTION still
    /// opens its wizard.
    #[test]
    fn attext_names_datextraction_and_opens_nothing() {
        let mut app = fresh_app();
        let i = app.active_tab;
        app.tabs[i]
            .scene
            .add_entity(EntityType::Line(codec::entities::Line::new()));
        succeeds(&mut app, |a| a.run_command_line("ATTEXT"));
        let out = history(&app);
        assert!(
            out.contains("ATTEXT: template extraction is not supported; use DATAEXTRACTION"),
            "{out}"
        );
        assert_eq!(app.active_modal, None, "ATTEXT opens no dialog");
        assert!(
            app.data_extraction.objects.is_empty(),
            "ATTEXT starts no extraction"
        );
    }

    #[test]
    fn datextraction_still_opens_its_wizard() {
        let mut app = fresh_app();
        let i = app.active_tab;
        app.tabs[i]
            .scene
            .add_entity(EntityType::Line(codec::entities::Line::new()));
        succeeds(&mut app, |a| a.run_command_line("DATAEXTRACTION"));
        assert_eq!(
            app.active_modal,
            Some(crate::app::ModalKind::DataExtraction)
        );
        assert!(
            !app.data_extraction.objects.is_empty(),
            "the wizard lists the objects"
        );
    }
}

#[cfg(test)]
mod refedit_working_set_tests {
    use crate::app::test_outcome::{refused, succeeds};
    use super::OpenCADStudio;
    use crate::command::StepInput;
    use crate::modules::draw::modify::refedit::{encode_pick, Membership};
    use crate::scene::pick::grip::GripEdit;
    use codec::entities::{AttributeEntity, Circle, Insert, Line};
    use codec::tables::BlockRecord;
    use codec::types::{Color, Vector3};
    use codec::{EntityType, Handle};
    use glam::DVec3;

    const BLOCK: &str = "RB";
    const ATT: &str = "ATT";

    fn fresh_app() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app
    }

    fn messages(app: &OpenCADStudio) -> String {
        app.command_line.history_plain_text()
    }

    /// Types `text` at the active prompt and submits it, as the command line does.
    fn answer(app: &mut OpenCADStudio, text: &str) {
        let _ = app.update(crate::app::Message::CommandInput(text.to_string()));
        let _ = app.update(crate::app::Message::CommandSubmit);
    }

    fn prompt(app: &OpenCADStudio) -> String {
        app.tabs[app.active_tab]
            .active_cmd
            .as_ref()
            .map(|command| command.prompt())
            .unwrap_or_default()
    }

    fn add_member(app: &mut OpenCADStudio, definition: Handle, mut entity: EntityType) {
        let i = app.active_tab;
        entity.common_mut().owner_handle = definition;
        app.tabs[i].scene.document.add_entity(entity).unwrap();
    }

    /// A block of a circle (centre 0,0, radius 5) and a line (0,0 to 10,0), with a
    /// reference to it at each x in `refs`.
    fn fixture(refs: &[f64]) -> (OpenCADStudio, Vec<Handle>) {
        let mut app = fresh_app();
        let i = app.active_tab;
        let definition = app.tabs[i].scene.document.allocate_handle();
        let mut record = BlockRecord::new(BLOCK);
        record.handle = definition;
        app.tabs[i]
            .scene
            .document
            .block_records
            .add(record)
            .unwrap();
        add_member(
            &mut app,
            definition,
            EntityType::Circle(Circle::from_center_radius(Vector3::ZERO, 5.0)),
        );
        let mut line = Line::new();
        line.start = Vector3::new(0.0, 0.0, 0.0);
        line.end = Vector3::new(10.0, 0.0, 0.0);
        add_member(&mut app, definition, EntityType::Line(line));
        let mut handles = Vec::new();
        for x in refs {
            let insert = Insert::new(BLOCK, Vector3::new(*x, 0.0, 0.0));
            handles.push(
                app.tabs[i]
                    .scene
                    .document
                    .add_entity(EntityType::Insert(insert))
                    .unwrap(),
            );
        }
        (app, handles)
    }

    /// A line in the host drawing, drawn before any session.
    fn host_line(app: &mut OpenCADStudio, from: f64, to: f64) -> Handle {
        let i = app.active_tab;
        let mut line = Line::new();
        line.start = Vector3::new(from, 0.0, 0.0);
        line.end = Vector3::new(to, 0.0, 0.0);
        app.tabs[i]
            .scene
            .document
            .add_entity(EntityType::Line(line))
            .unwrap()
    }

    fn session(app: &OpenCADStudio) -> &crate::modules::draw::modify::refedit::RefEditSession {
        app.tabs[app.active_tab]
            .refedit_session
            .as_ref()
            .expect("a REFEDIT session is open")
    }

    fn membership(app: &OpenCADStudio, handle: Handle) -> Membership {
        session(app).membership(handle)
    }

    /// The session's copy of the block's circle (`circle`) or of its line.
    fn copy_of_kind(app: &OpenCADStudio, circle: bool) -> Handle {
        let i = app.active_tab;
        session(app)
            .temp_handles
            .iter()
            .copied()
            .find(|h| {
                matches!(
                    app.tabs[i].scene.document.get_entity(*h),
                    Some(EntityType::Circle(_))
                ) == circle
            })
            .expect("a copy of that kind")
    }

    fn block_line_end(app: &OpenCADStudio) -> Vector3 {
        let doc = &app.tabs[app.active_tab].scene.document;
        let record = doc.block_records.get(BLOCK).expect("the block is defined");
        record
            .entity_handles
            .iter()
            .find_map(|h| match doc.get_entity(*h) {
                Some(EntityType::Line(line)) => Some(line.end),
                _ => None,
            })
            .expect("the block keeps its line")
    }

    fn instances(app: &OpenCADStudio) -> usize {
        app.tabs[app.active_tab]
            .scene
            .document
            .entities()
            .filter(
                |entity| matches!(entity, EntityType::Insert(insert) if insert.block_name == BLOCK),
            )
            .count()
    }

    fn start_y(app: &OpenCADStudio, handle: Handle) -> f64 {
        match app.tabs[app.active_tab].scene.document.get_entity(handle) {
            Some(EntityType::Line(line)) => line.start.y,
            other => panic!("expected a line, got {other:?}"),
        }
    }

    /// REFEDIT on `reference`, picked at `pt`, with the nesting level answered Ok.
    fn pick_and_open(app: &mut OpenCADStudio, reference: Handle, pt: DVec3) {
        succeeds(app, |a| a.dispatch_command(&format!("REFEDIT_REFERENCE:{}", encode_pick(reference, pt))));
        answer(app, "OK");
    }

    /// A Nested session on the reference at x=20, with the circle in the set and the line outside.
    fn nested_circle_session() -> (OpenCADStudio, Vec<Handle>, Handle, Handle) {
        let (mut app, refs) = fixture(&[0.0, 20.0]);
        pick_and_open(&mut app, refs[1], DVec3::new(25.0, 0.0, 0.0));
        answer(&mut app, "N");
        let circle = copy_of_kind(&app, true);
        let line = copy_of_kind(&app, false);
        succeeds(&mut app, |a| a.dispatch_command(&format!("REFEDIT_NESTED_PICK {}", circle.value())));
        succeeds(&mut app, |a| a.dispatch_command("REFEDIT_NESTED_DONE"));
        succeeds(&mut app, |a| a.dispatch_command("REFEDIT_ATTDEFS NO"));
        (app, refs, circle, line)
    }

    /// Whether a task carries work (a message or a widget operation), as opposed to
    /// being `Task::none()`.
    fn has_work(task: iced::Task<crate::app::Message>) -> bool {
        iced_runtime::task::into_stream(task).is_some()
    }

    /// REFEDIT on one selected INSERT starts the nesting prompt at once, and the task
    /// that gives the command line focus for that prompt is returned, not dropped.
    #[test]
    fn refedit_on_a_selected_insert_returns_the_task_that_focuses_the_nesting_prompt() {
        let (mut app, refs) = fixture(&[0.0]);
        let i = app.active_tab;
        app.tabs[i].scene.select_entities(&[refs[0]]);
        let task = app.run_command_line("REFEDIT");
        assert!(
            prompt(&app).starts_with("Select nesting level"),
            "REFEDIT on the selected insert asks the nesting level, got {:?}",
            prompt(&app)
        );
        assert!(
            has_work(task),
            "the nesting prompt's focus task is returned, not dropped"
        );
    }

    #[test]
    fn nested_selection_puts_only_the_picked_object_in_the_set() {
        let (app, refs, circle, line) = nested_circle_session();
        let i = app.active_tab;
        assert!(
            messages(&app).contains("1 entity added"),
            "{}",
            messages(&app)
        );
        assert!(
            messages(&app).contains("1 item selected"),
            "{}",
            messages(&app)
        );
        assert_eq!(membership(&app, circle), Membership::InSet);
        assert_eq!(membership(&app, line), Membership::Outside);
        assert!(
            !app.tabs[i].scene.is_layer_locked(circle),
            "the picked copy is editable"
        );
        assert!(
            app.tabs[i].scene.is_layer_locked(line),
            "the copy outside the set is locked"
        );
        assert!(
            app.tabs[i].scene.is_layer_locked(refs[1]),
            "the reference stands for the rest"
        );
        assert!(
            !app.tabs[i].scene.is_layer_locked(refs[0]),
            "other references are not locked"
        );
    }

    #[test]
    fn a_non_set_object_is_refused_with_the_message() {
        let (mut app, refs, _circle, line) = nested_circle_session();
        let i = app.active_tab;

        succeeds(&mut app, |a| a.dispatch_command("REFSET"));
        answer(&mut app, "A");
        succeeds(&mut app, |a| a.dispatch_command(&format!("REFSET_PICK ADD {}", line.value())));
        assert!(
            messages(&app).contains("** 1 selected object is on a locked layer."),
            "{}",
            messages(&app)
        );
        assert_eq!(
            membership(&app, line),
            Membership::Outside,
            "the object stays out of the set"
        );

        // An edit of the locked object is refused with the same message.
        assert!(app.reject_locked_edit(i, line));
        // Picking the reference (its content outside the set) is refused too.
        succeeds(&mut app, |a| a.dispatch_command(&format!("REFEDIT_NESTED_PICK {}", refs[1].value())));
        assert_eq!(
            messages(&app)
                .matches("** 1 selected object is on a locked layer.")
                .count(),
            3,
            "{}",
            messages(&app)
        );
        assert_eq!(membership(&app, refs[1]), Membership::Outside);
    }

    #[test]
    fn refset_add_and_remove_move_objects_between_the_set_and_the_host() {
        let (mut app, refs) = fixture(&[0.0, 20.0]);
        let i = app.active_tab;
        let host = host_line(&mut app, 50.0, 60.0);
        succeeds(&mut app, |a| a.dispatch_command(&format!("REFEDIT_BEGIN:{}", refs[1].value())));
        let circle = copy_of_kind(&app, true);
        assert_eq!(membership(&app, circle), Membership::InSet);

        // Remove the copy: it leaves the block and stays where it is in the host.
        succeeds(&mut app, |a| a.dispatch_command("REFSET"));
        answer(&mut app, "R");
        succeeds(&mut app, |a| a.dispatch_command(&format!("REFSET_PICK REMOVE {}", circle.value())));
        assert_eq!(membership(&app, circle), Membership::Host);
        assert!(!app.tabs[i].scene.is_layer_locked(circle));

        // Add it back.
        succeeds(&mut app, |a| a.dispatch_command("REFSET"));
        answer(&mut app, "A");
        succeeds(&mut app, |a| a.dispatch_command(&format!("REFSET_PICK ADD {}", circle.value())));
        assert_eq!(membership(&app, circle), Membership::InSet);

        // A host object joins the set on Add and leaves it on Remove.
        succeeds(&mut app, |a| a.dispatch_command("REFSET"));
        answer(&mut app, "A");
        succeeds(&mut app, |a| a.dispatch_command(&format!("REFSET_PICK ADD {}", host.value())));
        assert_eq!(membership(&app, host), Membership::InSet);
        assert!(app.tabs[i]
            .scene
            .refedit_keep
            .as_ref()
            .unwrap()
            .contains(&host));
        succeeds(&mut app, |a| a.dispatch_command("REFSET"));
        answer(&mut app, "R");
        succeeds(&mut app, |a| a.dispatch_command(&format!("REFSET_PICK REMOVE {}", host.value())));
        assert_eq!(membership(&app, host), Membership::Host);
        assert!(!app.tabs[i]
            .scene
            .refedit_keep
            .as_ref()
            .unwrap()
            .contains(&host));
        assert!(messages(&app).contains("1 found"), "{}", messages(&app));
    }

    #[test]
    fn refclose_save_changes_both_references_and_prints_the_three_lines() {
        let (mut app, refs) = fixture(&[0.0, 20.0]);
        let i = app.active_tab;
        succeeds(&mut app, |a| a.dispatch_command(&format!("REFEDIT_BEGIN:{}", refs[1].value())));
        let line = copy_of_kind(&app, false);
        let mut edited = app.tabs[i]
            .scene
            .document
            .get_entity(line)
            .cloned()
            .expect("the copy");
        if let EntityType::Line(l) = &mut edited {
            // World (29,4) on the reference at x=20 is (9,4) in the block.
            l.end = Vector3::new(29.0, 4.0, 0.0);
        }
        assert!(app.tabs[i].scene.update_entity(edited));

        succeeds(&mut app, |a| a.run_command_line("REFCLOSE"));
        answer(&mut app, "S");

        let text = messages(&app);
        assert!(text.contains("Regenerating model."), "{text}");
        assert!(text.contains("2 block instances updated"), "{text}");
        assert!(text.contains("RB redefined."), "{text}");
        assert!(
            app.tabs[i].refedit_session.is_none(),
            "Save closes the session"
        );
        assert_eq!(
            block_line_end(&app),
            Vector3::new(9.0, 4.0, 0.0),
            "the block holds the edit"
        );
        assert_eq!(instances(&app), 2, "both references are of the block");
    }

    #[test]
    fn refclose_discard_restores_everything() {
        let (mut app, refs) = fixture(&[0.0, 20.0]);
        let i = app.active_tab;
        let host = host_line(&mut app, 50.0, 60.0);
        let undo_before = app.tabs[i].history.undo_stack.len();

        succeeds(&mut app, |a| a.dispatch_command(&format!("REFEDIT_BEGIN:{}", refs[1].value())));
        succeeds(&mut app, |a| a.dispatch_command("REFSET"));
        answer(&mut app, "A");
        succeeds(&mut app, |a| a.dispatch_command(&format!("REFSET_PICK ADD {}", host.value())));
        // A recorded edit to the host object inside the session.
        app.tabs[i].scene.select_entities(&[host]);
        succeeds(&mut app, |a| a.run_command_line("MOVE"));
        succeeds(&mut app, |a| a.feed_command(StepInput::Text("D".to_string())));
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(0.0, 5.0, 0.0))));
        assert_eq!(start_y(&app, host), 5.0, "the edit is in the session");

        succeeds(&mut app, |a| a.run_command_line("REFCLOSE"));
        answer(&mut app, "D");

        assert!(app.tabs[i].refedit_session.is_none());
        assert_eq!(
            start_y(&app, host),
            0.0,
            "the host object is back where it was"
        );
        assert_eq!(
            block_line_end(&app),
            Vector3::new(10.0, 0.0, 0.0),
            "the block is unchanged"
        );
        assert_eq!(instances(&app), 2);
        assert_eq!(
            app.tabs[i].history.undo_stack.len(),
            undo_before,
            "the discarded session leaves no undo step"
        );
        assert!(!app.tabs[i].scene.is_layer_locked(refs[1]));
    }

    #[test]
    fn the_whole_session_is_one_undo_step() {
        let (mut app, refs) = fixture(&[0.0, 20.0]);
        let i = app.active_tab;
        let undo_before = app.tabs[i].history.undo_stack.len();
        succeeds(&mut app, |a| a.dispatch_command(&format!("REFEDIT_BEGIN:{}", refs[1].value())));
        let line = copy_of_kind(&app, false);
        let mut edited = app.tabs[i]
            .scene
            .document
            .get_entity(line)
            .cloned()
            .expect("the copy");
        if let EntityType::Line(l) = &mut edited {
            l.end = Vector3::new(29.0, 4.0, 0.0);
        }
        assert!(app.tabs[i].scene.update_entity(edited));
        succeeds(&mut app, |a| a.run_command_line("REFCLOSE"));
        answer(&mut app, "S");
        assert_eq!(
            app.tabs[i].history.undo_stack.len(),
            undo_before + 1,
            "the session is one undo step"
        );

        app.undo_steps(1);
        assert_eq!(
            block_line_end(&app),
            Vector3::new(10.0, 0.0, 0.0),
            "one UNDO restores the block"
        );
        assert_eq!(instances(&app), 2);
    }

    #[test]
    fn an_unloaded_xref_reference_is_refused_with_a_clear_message() {
        let (mut app, refs) = fixture(&[20.0]);
        let i = app.active_tab;
        {
            let flags = &mut app.tabs[i]
                .scene
                .document
                .block_records
                .get_mut(BLOCK)
                .expect("the block is defined")
                .flags;
            flags.is_xref = true;
            flags.is_xref_unloaded = true;
        }
        refused(
            &mut app,
            "REFEDIT: RB is unloaded; reload it first.",
            |a| {
                a.dispatch_command(&format!(
                    "REFEDIT_REFERENCE:{}",
                    encode_pick(refs[0], DVec3::new(25.0, 0.0, 0.0))
                ))
            },
        );
        assert!(
            messages(&app).contains("REFEDIT: RB is unloaded; reload it first."),
            "{}",
            messages(&app)
        );
        assert!(app.tabs[i].refedit_session.is_none(), "no session opens");
        assert_eq!(prompt(&app), "Select reference:", "the pick is asked again");
    }

    #[test]
    fn next_steps_to_the_nested_reference_under_the_pick_and_ok_picks_it() {
        let mut app = fresh_app();
        let i = app.active_tab;
        // SUB: a line from (0,0) to (3,0).
        let sub = app.tabs[i].scene.document.allocate_handle();
        let mut sub_record = BlockRecord::new("SUB");
        sub_record.handle = sub;
        app.tabs[i]
            .scene
            .document
            .block_records
            .add(sub_record)
            .unwrap();
        let mut sub_line = Line::new();
        sub_line.start = Vector3::new(0.0, 0.0, 0.0);
        sub_line.end = Vector3::new(3.0, 0.0, 0.0);
        add_member(&mut app, sub, EntityType::Line(sub_line));
        // RB: a line from (0,0) to (10,0), and an insert of SUB at (2,2).
        let definition = app.tabs[i].scene.document.allocate_handle();
        let mut record = BlockRecord::new(BLOCK);
        record.handle = definition;
        app.tabs[i]
            .scene
            .document
            .block_records
            .add(record)
            .unwrap();
        let mut line = Line::new();
        line.start = Vector3::new(0.0, 0.0, 0.0);
        line.end = Vector3::new(10.0, 0.0, 0.0);
        add_member(&mut app, definition, EntityType::Line(line));
        add_member(
            &mut app,
            definition,
            EntityType::Insert(Insert::new("SUB", Vector3::new(2.0, 2.0, 0.0))),
        );
        let reference = app.tabs[i]
            .scene
            .document
            .add_entity(EntityType::Insert(Insert::new(
                BLOCK,
                Vector3::new(20.0, 0.0, 0.0),
            )))
            .unwrap();

        // The pick is on SUB's line, inside the nested reference.
        succeeds(&mut app, |a| {
            a.dispatch_command(&format!(
                "REFEDIT_REFERENCE:{}",
                encode_pick(reference, DVec3::new(23.0, 2.0, 0.0))
            ))
        });
        answer(&mut app, "N");
        assert!(
            prompt(&app).starts_with("Select nesting level"),
            "Next steps down and the prompt is asked again"
        );
        answer(&mut app, "OK");
        answer(&mut app, "ALL");
        answer(&mut app, "NO");

        let session = session(&app);
        assert_eq!(
            session.block_name, "SUB",
            "the nested block is the one edited"
        );
        assert_eq!(
            session.reference, reference,
            "the outer reference is the locked one"
        );
        assert_eq!(session.temp_handles.len(), 1, "SUB has one entity");
    }

    const VP: (f32, f32) = (800.0, 600.0);

    /// The outside-objects scene that the routes below act on.
    struct OutsideScene {
        app: OpenCADStudio,
        /// A host drawing line, away from the reference.
        host_line: Handle,
        /// The block's line, copied into the session and outside its set.
        line: Handle,
        /// The block's attributed INSERT, copied into the session and outside its set.
        insert: Handle,
    }

    /// The first vertex of the model wire of `handle`: a point on its outline,
    /// where a click picks the object.
    fn outline_point(app: &OpenCADStudio, handle: Handle) -> DVec3 {
        let name = handle.value().to_string();
        let wires = app.tabs[app.active_tab].scene.hit_test_wires();
        let wire = wires
            .iter()
            .map(|view| view.wire().into_owned())
            .find(|wire| wire.name == name)
            .expect("the object has a model wire");
        let p = wire.points[0];
        DVec3::new(p[0] as f64, p[1] as f64, p[2] as f64)
    }

    fn copy_of_type(app: &OpenCADStudio, is: impl Fn(&EntityType) -> bool) -> Handle {
        let i = app.active_tab;
        session(app)
            .temp_handles
            .iter()
            .copied()
            .find(|h| app.tabs[i].scene.document.get_entity(*h).is_some_and(&is))
            .expect("a copy of that kind")
    }

    /// Start and end of a line, as plain numbers for comparison.
    fn line_ends(app: &OpenCADStudio, handle: Handle) -> (f64, f64, f64, f64) {
        match app.tabs[app.active_tab].scene.document.get_entity(handle) {
            Some(EntityType::Line(line)) => (line.start.x, line.start.y, line.end.x, line.end.y),
            other => panic!("expected a line, got {other:?}"),
        }
    }

    /// The model view a click can land on: the tests' viewport size, the drawing
    /// in view, and the snaps off.
    fn prepare_view(app: &mut OpenCADStudio) {
        let i = app.active_tab;
        app.tabs[i].scene.selection.borrow_mut().view.vp_size = VP;
        succeeds(app, |a| a.run_command_line("ZOOM EXTENTS"));
        app.snapper.snap_enabled = false;
        app.snapper.grid_snap_on = false;
        app.snapper.otrack_enabled = false;
        app.ortho_mode = false;
        app.polar_mode = false;
    }

    /// The canvas point that projects onto `world` in the model view.
    fn canvas_point(app: &OpenCADStudio, world: DVec3) -> iced::Point {
        let i = app.active_tab;
        let tile = app.tabs[i].scene.active_model_tile_bounds(VP.0, VP.1);
        let frame = iced::Rectangle {
            x: 0.0,
            y: 0.0,
            width: tile.width,
            height: tile.height,
        };
        let local = app.tabs[i]
            .scene
            .camera
            .borrow()
            .project(world, frame)
            .expect("the point is in front of the eye");
        iced::Point::new(tile.x + local.x, tile.y + local.y)
    }

    /// One click at `p`: the pointer moves there, then the button is pressed and released.
    fn click(app: &mut OpenCADStudio, p: iced::Point) {
        let _ = app.update(crate::app::Message::ViewportMove(p));
        let _ = app.update(crate::app::Message::ViewportLeftPress);
        let _ = app.update(crate::app::Message::ViewportLeftRelease);
    }

    /// A click on the model point `world`.
    fn click_world(app: &mut OpenCADStudio, world: DVec3) {
        let p = canvas_point(app, world);
        click(app, p);
    }

    /// A block of a circle, a line and an attributed INSERT, referenced at x=0 and
    /// x=20, edited in a nested session that puts only the circle into the working
    /// set. The block's line and INSERT are outside the set; the host drawing keeps
    /// a line at x=50.
    fn outside_scene() -> OutsideScene {
        let (mut app, refs) = fixture(&[0.0, 20.0]);
        let i = app.active_tab;
        let definition = app.tabs[i]
            .scene
            .document
            .block_records
            .get(BLOCK)
            .expect("the block is defined")
            .handle;
        // Block ATT is a line; BLOCK holds an INSERT of it with one attribute.
        let att = app.tabs[i].scene.document.allocate_handle();
        let mut record = BlockRecord::new(ATT);
        record.handle = att;
        app.tabs[i]
            .scene
            .document
            .block_records
            .add(record)
            .unwrap();
        let mut att_line = Line::new();
        att_line.start = Vector3::new(0.0, 0.0, 0.0);
        att_line.end = Vector3::new(4.0, 0.0, 0.0);
        add_member(&mut app, att, EntityType::Line(att_line));
        let mut attribute = AttributeEntity::new("TAG".to_string(), "OLD".to_string());
        attribute.insertion_point = Vector3::new(3.0, -7.0, 0.0);
        attribute.height = 1.0;
        let mut nested = Insert::new(ATT, Vector3::new(3.0, -7.0, 0.0));
        nested.attributes.push(attribute);
        add_member(&mut app, definition, EntityType::Insert(nested));
        let host = host_line(&mut app, 50.0, 60.0);
        prepare_view(&mut app);
        pick_and_open(&mut app, refs[1], DVec3::new(25.0, 0.0, 0.0));
        answer(&mut app, "N");
        let circle = copy_of_type(&app, |e| matches!(e, EntityType::Circle(_)));
        succeeds(&mut app, |a| a.dispatch_command(&format!("REFEDIT_NESTED_PICK {}", circle.value())));
        succeeds(&mut app, |a| a.dispatch_command("REFEDIT_NESTED_DONE"));
        succeeds(&mut app, |a| a.dispatch_command("REFEDIT_ATTDEFS NO"));
        let line = copy_of_type(&app, |e| matches!(e, EntityType::Line(_)));
        let insert = copy_of_type(&app, |e| matches!(e, EntityType::Insert(_)));
        OutsideScene {
            app,
            host_line: host,
            line,
            insert,
        }
    }

    /// Double-click route: a double-click on an attributed INSERT outside the
    /// working set is refused with the edit message, and opens no attribute,
    /// text or array editor. The hit must resolve to the INSERT for the message
    /// to appear, so the message also shows the double-click reached it.
    #[test]
    fn a_double_click_on_an_outside_insert_is_refused_and_opens_no_editor() {
        let mut s = outside_scene();
        let at = outline_point(&s.app, s.insert);
        click_world(&mut s.app, at);
        click_world(&mut s.app, at);
        assert!(
            messages(&s.app).contains("** 1 selected object is on a locked layer."),
            "{}",
            messages(&s.app)
        );
        assert_eq!(s.app.active_modal, None, "no attribute editor opens");
        assert!(s.app.text_inline.is_none(), "no inline text editor opens");
    }

    /// Grip route: an outside object shows no grips, as a LAYLOCK object shows
    /// none, and a grip drag that starts on it is dropped without an edit.
    #[test]
    fn an_outside_object_shows_no_grips_and_a_grip_drag_on_it_is_dropped() {
        let mut s = outside_scene();
        let i = s.app.active_tab;
        click_world(&mut s.app, DVec3::new(55.0, 0.0, 0.0));
        assert!(
            !s.app.tabs[i].selected_grip_handles.is_empty(),
            "control: a selected host line shows its grips"
        );

        click_world(&mut s.app, DVec3::new(28.0, 0.0, 0.0));
        assert!(
            s.app.tabs[i]
                .scene
                .selected_entities()
                .iter()
                .any(|(handle, _)| *handle == s.line),
            "the outside line is the selection"
        );
        assert!(
            !s.app.tabs[i].selected_grip_handles.contains(&s.line),
            "an outside object shows no grips"
        );

        let before = line_ends(&s.app, s.line);
        let undo = s.app.tabs[i].history.undo_stack.len();
        s.app.tabs[i].active_grip = Some(GripEdit::single(
            s.line,
            0,
            false,
            DVec3::new(20.0, 0.0, 0.0),
        ));
        let _ = s.app.update(crate::app::Message::ViewportMove(canvas_point(
            &s.app,
            DVec3::new(30.0, 3.0, 0.0),
        )));
        assert!(
            s.app.tabs[i].active_grip.is_none(),
            "a grip drag on an outside object is dropped"
        );
        assert_eq!(
            line_ends(&s.app, s.line),
            before,
            "the outside line does not move"
        );
        assert_eq!(
            s.app.tabs[i].history.undo_stack.len(),
            undo,
            "no edit is recorded"
        );
    }

    /// Properties route: a colour edit on an outside object is refused and
    /// reported as on a locked layer. The control applies the same edit to a
    /// host line.
    #[test]
    fn a_properties_edit_on_an_outside_object_is_refused_as_on_a_locked_layer() {
        let mut s = outside_scene();
        let host_colour = |app: &OpenCADStudio, h: Handle| {
            app.tabs[app.active_tab]
                .scene
                .document
                .get_entity(h)
                .expect("the entity")
                .common()
                .color
        };

        click_world(&mut s.app, DVec3::new(55.0, 0.0, 0.0));
        s.app.refresh_properties();
        let _ = s
            .app
            .update(crate::app::Message::PropColorChanged(Color::Index(9)));
        assert_eq!(
            host_colour(&s.app, s.host_line),
            Color::Index(9),
            "control: the host line takes the edit"
        );

        click_world(&mut s.app, DVec3::new(28.0, 0.0, 0.0));
        s.app.refresh_properties();
        let before = host_colour(&s.app, s.line);
        let _ = s
            .app
            .update(crate::app::Message::PropColorChanged(Color::Index(3)));
        assert_eq!(
            host_colour(&s.app, s.line),
            before,
            "the outside line keeps its colour"
        );
        assert!(
            messages(&s.app).contains("1 was on a locked layer."),
            "{}",
            messages(&s.app)
        );
    }

    /// The tag value of the reference INSERT, read back from the document.
    fn attribute_value(app: &OpenCADStudio, insert: Handle) -> String {
        match app.tabs[app.active_tab].scene.document.get_entity(insert) {
            Some(EntityType::Insert(insert)) => insert.attributes[0].get_value().to_string(),
            _ => panic!("expected the INSERT at the test handle"),
        }
    }

    /// Attribute editor route: an editor opened on an INSERT before REFEDIT starts
    /// cannot commit to it once REFEDIT has made it reference content outside the
    /// working set. The control shows that the editor commits to an ordinary INSERT.
    #[test]
    fn an_attribute_editor_opened_before_refedit_cannot_commit_to_the_reference() {
        use crate::app::Message;
        let (mut app, refs) = fixture(&[0.0]);
        let i = app.active_tab;
        let reference = refs[0];
        let mut attribute =
            codec::entities::AttributeEntity::new("TAG".to_string(), "OLD".to_string());
        attribute.insertion_point = Vector3::new(0.0, 0.0, 0.0);
        attribute.height = 1.0;
        if let Some(EntityType::Insert(insert)) =
            app.tabs[i].scene.document.get_entity_mut(reference)
        {
            insert.attributes.push(attribute);
        }

        let _ = app.update(Message::AttrEditorOpen(reference));
        let _ = app.update(Message::AttrEditorInput {
            idx: 0,
            value: "NEW".into(),
        });
        let _ = app.update(Message::AttrEditorOk);
        assert_eq!(
            attribute_value(&app, reference),
            "NEW",
            "control: the editor commits to an ordinary INSERT"
        );

        let _ = app.update(Message::AttrEditorOpen(reference));
        succeeds(&mut app, |a| a.dispatch_command(&format!("REFEDIT_BEGIN:{}", reference.value())));
        assert!(
            app.tabs[i].refedit_session.is_some(),
            "the REFEDIT session is open"
        );
        assert_eq!(
            app.attr_editor_handle,
            Some(reference),
            "the editor is still open on the reference"
        );
        let _ = app.update(Message::AttrEditorInput {
            idx: 0,
            value: "LATER".into(),
        });
        let _ = app.update(Message::AttrEditorOk);
        assert_eq!(
            attribute_value(&app, reference),
            "NEW",
            "the reference INSERT keeps its value"
        );
        assert!(
            messages(&app).contains("** 1 selected object is on a locked layer."),
            "{}",
            messages(&app)
        );
    }

    /// DIMBREAK route: Remove does not reach a dimension outside the working set.
    /// The dimension is broken on the host through the command first, then copied
    /// into the block, so the copy carries a break that Remove would take out.
    #[test]
    fn dimbreak_leaves_a_dimension_outside_the_working_set_alone() {
        use codec::entities::{Dimension, DimensionLinear};
        let (mut app, refs) = fixture(&[0.0, 20.0]);
        let i = app.active_tab;

        let mut dim =
            DimensionLinear::new(Vector3::new(0.0, 4.0, 0.0), Vector3::new(10.0, 4.0, 0.0));
        dim.definition_point = Vector3::new(0.0, 9.0, 0.0);
        dim.base.text_middle_point = Vector3::new(5.0, 9.0, 0.0);
        let host = app.tabs[i]
            .scene
            .add_entity(EntityType::Dimension(Dimension::Linear(dim)));
        succeeds(&mut app, |a| a.run_command_line("DIMBREAK"));
        succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(host, DVec3::new(5.0, 9.0, 0.0))));
        answer(&mut app, "M");
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(4.0, 4.0, 0.0))));
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(6.0, 4.0, 0.0))));
        let broken = app.tabs[i]
            .scene
            .document
            .get_entity(host)
            .cloned()
            .expect("the host dimension");

        let definition = app.tabs[i]
            .scene
            .document
            .block_records
            .get(BLOCK)
            .expect("the block is defined")
            .handle;
        let mut member = broken;
        member.common_mut().handle = Handle::NULL;
        member.common_mut().owner_handle = definition;
        app.tabs[i].scene.document.add_entity(member).unwrap();

        pick_and_open(&mut app, refs[1], DVec3::new(25.0, 0.0, 0.0));
        answer(&mut app, "N");
        let circle = copy_of_type(&app, |e| matches!(e, EntityType::Circle(_)));
        succeeds(&mut app, |a| a.dispatch_command(&format!("REFEDIT_NESTED_PICK {}", circle.value())));
        succeeds(&mut app, |a| a.dispatch_command("REFEDIT_NESTED_DONE"));
        succeeds(&mut app, |a| a.dispatch_command("REFEDIT_ATTDEFS NO"));
        let copy = copy_of_type(&app, |e| matches!(e, EntityType::Dimension(_)));
        assert_eq!(membership(&app, copy), Membership::Outside);

        succeeds(&mut app, |a| a.run_command_line("DIMBREAK"));
        succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(copy, DVec3::new(25.0, 9.0, 0.0))));
        answer(&mut app, "R");
        assert!(
            messages(&app).contains("DIMBREAK: no editable dimensions were selected."),
            "the outside dimension is filtered out of Remove: {}",
            messages(&app)
        );
    }
}
