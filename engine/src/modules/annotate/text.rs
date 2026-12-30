use codec::entities::{
    Text, TextHorizontalAlignment as HA, TextVerticalAlignment as VA,
};
use codec::tables::TextStyle;
use codec::types::Vector3;
use glam::DVec3;

use crate::command::{CadCommand, CmdOption, CmdResult, InputKind, WorkingPlane};
use crate::entities::text_support::resolve_text_style;
use crate::modules::{IconKind, ModuleEvent, ToolDef};
use crate::scene::creation_style::TextCreationDefaults;
use crate::scene::model::wire_model::WireModel;
use crate::scene::text::font_face::{Face, LFF_LINE_PITCH};
use crate::t;

pub const ICON: IconKind = IconKind::Svg(include_bytes!("../../../assets/icons/text.svg"));

pub fn tool() -> ToolDef {
    ToolDef {
        id: "TEXT",
        label: "Text",
        icon: ICON,
        event: ModuleEvent::Command("TEXT".to_string()),
    }
}

/// The drawing's last single-line text: the Text entity with the highest handle, which
/// is the one created last. Enter at TEXT's start point continues below it; the
/// continued line is built from it by `with_last_text`, never reused as the entity.
pub fn last_single_line_text(document: &codec::CadDocument) -> Option<Text> {
    document
        .entities()
        .filter_map(|entity| match entity {
            codec::EntityType::Text(text) => Some(text),
            _ => None,
        })
        .max_by_key(|text| text.common.handle)
        .cloned()
}

/// The line TEXT continues below `last` takes only its style, height, rotation,
/// width factor, oblique angle, justification and normal, plus its second alignment
/// point, which moves with the line for aligned and fit text. The continued line is
/// a new entity: it has no handle, owner, xdata, reactors or extension dictionary of
/// the text above, and its layer, colour, linetype, lineweight and transparency are
/// the creation properties in force, as for any new TEXT.
fn continued_line_from(last: &Text) -> Text {
    let mut line = Text::with_value("", last.insertion_point);
    line.alignment_point = last.alignment_point;
    line.height = last.height;
    line.rotation = last.rotation;
    line.width_factor = last.width_factor;
    line.oblique_angle = last.oblique_angle;
    line.style = last.style.clone();
    line.horizontal_alignment = last.horizontal_alignment;
    line.vertical_alignment = last.vertical_alignment;
    line.normal = last.normal;
    line
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Start,
    Justification,
    Style,
    Height,
    Rotation,
    SecondPoint,
}

pub struct TextCommand {
    step: Step,
    plane: WorkingPlane,
    first_point: Option<DVec3>,
    second_point: Option<DVec3>,
    horizontal: HA,
    vertical: VA,
    style_name: String,
    styles: Vec<TextStyle>,
    height: f64,
    rotation: f64,
    width_factor: f64,
    oblique_angle: f64,
    fixed_height: bool,
    annotative: bool,
    annotation_multiplier: f64,
    last_display_height: Option<f64>,
    last_entity: Option<Text>,
    /// The line step of the current style, in text heights; `Err` names a font whose metrics
    /// cannot be read, which Enter at the next line reports.
    line_pitch: Result<f32, String>,
}

/// The line step, in text heights, of the style `name` among `styles`: how far TEXT's next line sits
/// below. The style's font resolves as the drawing's text pipeline resolves it (from a document that
/// holds these styles). A stroke font without a metric takes [`LFF_LINE_PITCH`]; an SHX or TrueType
/// font takes its own line metrics, and `Err` when they cannot be read.
fn line_pitch_of_style(styles: &[TextStyle], name: &str) -> Result<f32, String> {
    let mut document = codec::CadDocument::new();
    for style in styles {
        let _ = document.text_styles.add(style.clone());
    }
    let font = resolve_text_style(name, &document).font_name;
    let face = Face::resolve(&font);
    let primary = match &face {
        Face::WithBig { primary, .. } => primary.as_ref(),
        other => other,
    };
    match primary {
        Face::Lff(_) => Ok(LFF_LINE_PITCH),
        _ => face
            .line_pitch()
            .ok_or_else(|| format!("TEXT: the line spacing of font {font} cannot be read")),
    }
}

impl TextCommand {
    pub fn with_defaults(
        defaults: TextCreationDefaults,
        styles: Vec<TextStyle>,
        annotation_multiplier: f64,
    ) -> Self {
        let current_height = defaults.height;
        let mut command = Self {
            step: Step::Start,
            plane: WorkingPlane::default(),
            first_point: None,
            second_point: None,
            horizontal: HA::Left,
            vertical: VA::Baseline,
            style_name: defaults.style_name,
            styles,
            height: defaults.height,
            rotation: 0.0,
            width_factor: defaults.width_factor,
            oblique_angle: defaults.oblique_angle,
            fixed_height: false,
            annotative: false,
            annotation_multiplier: annotation_multiplier.max(1.0e-9),
            last_display_height: None,
            last_entity: None,
            line_pitch: Ok(LFF_LINE_PITCH),
        };
        let style = command.style_name.clone();
        command.select_style(&style);
        if !command.fixed_height {
            command.height = current_height;
        }
        command
    }

    /// The drawing's last single-line text (see `last_single_line_text`): Enter at the
    /// start point continues below it. Only what the continued line keeps is taken.
    pub fn with_last_text(mut self, last: Option<Text>) -> Self {
        self.last_entity = last.as_ref().map(continued_line_from);
        self
    }

    pub fn with_justification(mut self, horizontal: HA, vertical: VA) -> Self {
        self.horizontal = horizontal;
        self.vertical = vertical;
        self
    }

    fn select_style(&mut self, name: &str) -> bool {
        let Some(style) = self
            .styles
            .iter()
            .find(|style| style.name.eq_ignore_ascii_case(name))
            .cloned()
        else {
            return false;
        };
        self.style_name = style.name;
        self.line_pitch = line_pitch_of_style(&self.styles, &self.style_name);
        self.fixed_height = style.height > 1.0e-9;
        if self.fixed_height {
            self.height = style.height;
        } else if style.last_height > 1.0e-9 {
            self.height = style.last_height;
        }
        self.width_factor = style.width_factor.max(0.01);
        self.oblique_angle = style.oblique_angle.clamp(
            -85.0_f64.to_radians(),
            85.0_f64.to_radians(),
        );
        self.annotative = style.annotative;
        true
    }

    fn set_justification(&mut self, value: &str) -> bool {
        let normalized = value.trim().to_ascii_uppercase().replace([' ', '-'], "");
        let alignment = match normalized.as_str() {
            "L" | "LEFT" => (HA::Left, VA::Baseline),
            "C" | "CENTER" => (HA::Center, VA::Baseline),
            "R" | "RIGHT" => (HA::Right, VA::Baseline),
            "A" | "ALIGNED" | "ALIGN" => (HA::Aligned, VA::Baseline),
            "M" | "MIDDLE" => (HA::Middle, VA::Baseline),
            "F" | "FIT" => (HA::Fit, VA::Baseline),
            "TL" | "TOPLEFT" => (HA::Left, VA::Top),
            "TC" | "TOPCENTER" => (HA::Center, VA::Top),
            "TR" | "TOPRIGHT" => (HA::Right, VA::Top),
            "ML" | "MIDDLELEFT" => (HA::Left, VA::Middle),
            "MC" | "MIDDLECENTER" => (HA::Center, VA::Middle),
            "MR" | "MIDDLERIGHT" => (HA::Right, VA::Middle),
            "BL" | "BOTTOMLEFT" => (HA::Left, VA::Bottom),
            "BC" | "BOTTOMCENTER" => (HA::Center, VA::Bottom),
            "BR" | "BOTTOMRIGHT" => (HA::Right, VA::Bottom),
            _ => return false,
        };
        self.horizontal = alignment.0;
        self.vertical = alignment.1;
        true
    }

    /// The justification keyword when it is not the default Left.
    fn justification_label(&self) -> Option<&'static str> {
        Some(match (self.horizontal, self.vertical) {
            (HA::Left, VA::Baseline) => return None,
            (HA::Center, VA::Baseline) => "Center",
            (HA::Right, VA::Baseline) => "Right",
            (HA::Aligned, _) => "Aligned",
            (HA::Middle, _) => "Middle",
            (HA::Fit, _) => "Fit",
            (HA::Left, VA::Top) => "TL",
            (HA::Center, VA::Top) => "TC",
            (HA::Right, VA::Top) => "TR",
            (HA::Left, VA::Middle) => "ML",
            (HA::Center, VA::Middle) => "MC",
            (HA::Right, VA::Middle) => "MR",
            (HA::Left, VA::Bottom) => "BL",
            (HA::Center, VA::Bottom) => "BC",
            (HA::Right, VA::Bottom) => "BR",
        })
    }

    fn is_two_point(&self) -> bool {
        matches!(self.horizontal, HA::Aligned | HA::Fit)
    }

    fn after_first_point(&mut self) -> CmdResult {
        if self.is_two_point() {
            self.step = Step::SecondPoint;
        } else if self.fixed_height {
            self.step = Step::Rotation;
        } else {
            self.step = Step::Height;
        }
        CmdResult::NeedPoint
    }

    fn after_second_point(&mut self) -> CmdResult {
        if matches!(self.horizontal, HA::Fit) && !self.fixed_height {
            self.step = Step::Height;
            CmdResult::NeedPoint
        } else {
            self.open_editor()
        }
    }

    fn make_entity(&self) -> Option<Text> {
        let first = self.plane.to_local(self.first_point?);
        let mut text = Text::with_value("", Vector3::new(first.x, first.y, first.z))
            .with_height(self.height.max(1.0e-9));
        text.style = self.style_name.clone();
        text.width_factor = self.width_factor.max(0.01);
        text.oblique_angle = self.oblique_angle;
        text.rotation = self.rotation;
        text.horizontal_alignment = self.horizontal;
        text.vertical_alignment = self.vertical;
        text.alignment_point = if self.is_two_point() {
            let second = self.plane.to_local(self.second_point?);
            Some(Vector3::new(second.x, second.y, second.z))
        } else if matches!((self.horizontal, self.vertical), (HA::Left, VA::Baseline)) {
            None
        } else {
            Some(Vector3::new(first.x, first.y, first.z))
        };
        Some(text)
    }

    fn open_editor(&mut self) -> CmdResult {
        let Some(entity) = self.make_entity() else {
            return CmdResult::NeedPoint;
        };
        let pos = self.first_point.unwrap_or(DVec3::ZERO);
        self.last_display_height = None;
        self.last_entity = Some(entity.clone());
        CmdResult::SuspendForTextInput { pos, entity }
    }

    fn open_next_line(&mut self) -> CmdResult {
        let pitch = match &self.line_pitch {
            Ok(pitch) => *pitch,
            Err(message) => return CmdResult::ReportError(message.clone()),
        };
        let Some(mut entity) = self.last_entity.take() else {
            return CmdResult::Cancel;
        };
        let angle = if matches!(entity.horizontal_alignment, HA::Aligned | HA::Fit) {
            entity.alignment_point.map_or(entity.rotation, |point| {
                (point.y - entity.insertion_point.y)
                    .atan2(point.x - entity.insertion_point.x)
            })
        } else {
            entity.rotation
        };
        let fallback_height = entity.height.max(1.0e-9)
            * if self.annotative {
                self.annotation_multiplier
            } else {
                1.0
            };
        let spacing = self
            .last_display_height
            .take()
            .unwrap_or(fallback_height)
            .max(1.0e-9)
            * f64::from(pitch);
        let delta = Vector3::new(angle.sin() * spacing, -angle.cos() * spacing, 0.0);
        entity.insertion_point = entity.insertion_point + delta;
        if let Some(point) = entity.alignment_point.as_mut() {
            *point = *point + delta;
        }
        entity.value.clear();
        let local = DVec3::new(
            entity.insertion_point.x,
            entity.insertion_point.y,
            entity.insertion_point.z,
        );
        let pos = self.plane.to_world(local);
        self.last_entity = Some(entity.clone());
        CmdResult::SuspendForTextInput { pos, entity }
    }
}

impl CadCommand for TextCommand {
    fn set_working_plane(&mut self, plane: WorkingPlane) {
        self.plane = plane;
    }

    fn name(&self) -> &'static str {
        "TEXT"
    }

    fn prompt(&self) -> String {
        match self.step {
            Step::Start => format!(
                "{}{}\n{}",
                crate::tf!(
                    "TEXT  Current style: {}, Height: {}, Annotative: {}",
                    self.style_name,
                    self.height,
                    if self.annotative { t!("Yes") } else { t!("No") }
                ),
                // A justification remembered from the last TEXT is shown, as
                // AutoCAD shows it in the header.
                self.justification_label()
                    .map(|name| format!(", {}", crate::tf!("Justify: {}", name)))
                    .unwrap_or_default(),
                t!("TEXT  Specify start point or [Justify/Style]:")
            ),
            Step::Justification => t!(
                "TEXT  Enter justification [Left/Center/Right/Aligned/Middle/Fit/TL/TC/TR/ML/MC/MR/BL/BC/BR]:"
            )
            .into_owned(),
            Step::Style => crate::tf!("TEXT  Enter style name <{}>:", self.style_name).into_owned(),
            Step::Height if self.annotative => {
                crate::tf!("TEXT  Specify paper text height <{}>:", self.height).into_owned()
            }
            Step::Height => crate::tf!("TEXT  Specify height <{}>:", self.height).into_owned(),
            Step::Rotation => crate::tf!(
                "TEXT  Specify rotation angle <{}>:",
                self.rotation.to_degrees()
            )
            .into_owned(),
            Step::SecondPoint => t!("TEXT  Specify second endpoint:").into_owned(),
        }
    }

    fn options(&self) -> Vec<CmdOption> {
        match self.step {
            Step::Start => vec![
                CmdOption::new(t!("Justify").as_ref(), "J"),
                CmdOption::new(t!("Style").as_ref(), "ST"),
            ],
            Step::Justification => [
                ("Left", "L"), ("Center", "C"), ("Right", "R"),
                ("Aligned", "A"), ("Middle", "M"), ("Fit", "F"),
                ("TL", "TL"), ("TC", "TC"), ("TR", "TR"),
                ("ML", "ML"), ("MC", "MC"), ("MR", "MR"),
                ("BL", "BL"), ("BC", "BC"), ("BR", "BR"),
            ]
            .into_iter()
            .map(|(label, keyword)| CmdOption::new(label, keyword))
            .collect(),
            Step::Style => self
                .styles
                .iter()
                .map(|style| CmdOption::new(&style.name, &style.name))
                .collect(),
            _ => Vec::new(),
        }
    }

    fn input_kind(&self) -> InputKind {
        match self.step {
            // A style name is typed in full, so a name with spaces is one name.
            Step::Style => InputKind::FreeText,
            Step::Justification | Step::Height | Step::Rotation => InputKind::SingleToken,
            Step::Start | Step::SecondPoint => InputKind::Point,
        }
    }

    fn wants_text_input(&self) -> bool {
        matches!(
            self.step,
            Step::Justification | Step::Style | Step::Height | Step::Rotation
        )
    }

    fn point_step_accepts_keywords(&self) -> bool {
        matches!(self.step, Step::Start)
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let token = text.trim();
        let upper = token.to_ascii_uppercase();
        match self.step {
            Step::Start => match upper.as_str() {
                "J" | "JUSTIFY" | "JUSTIFICATION" => self.step = Step::Justification,
                "S" | "ST" | "STYLE" => self.step = Step::Style,
                _ => return None,
            },
            Step::Justification => {
                if !self.set_justification(token) {
                    return None;
                }
                self.step = Step::Start;
            }
            Step::Style => {
                if !self.select_style(token) {
                    return Some(CmdResult::ReportError(
                        crate::tf!("TEXT: text style '{}' not found.", token).into_owned(),
                    ));
                }
                self.step = Step::Start;
            }
            Step::Height => {
                // Text that is not a length is left to the point reader: the
                // height step also takes a picked or typed second point.
                let value = crate::entities::common::parse_typed_length(token)?;
                if value <= 1.0e-9 {
                    return Some(CmdResult::ReportError(
                        t!("Text height must be greater than zero.").into_owned(),
                    ));
                }
                self.height = value;
                if self.is_two_point() {
                    return Some(self.open_editor());
                }
                self.step = Step::Rotation;
            }
            Step::Rotation => {
                // A direction in the drawing's ANGBASE and ANGDIR convention, the
                // same one the Properties palette shows.
                self.rotation = crate::entities::common::parse_typed_direction(token)?;
                return Some(self.open_editor());
            }
            Step::SecondPoint => return None,
        }
        Some(CmdResult::NeedPoint)
    }

    fn on_point(&mut self, point: DVec3) -> CmdResult {
        match self.step {
            Step::Start => {
                self.first_point = Some(point);
                self.second_point = None;
                self.after_first_point()
            }
            Step::Height => {
                let Some(first) = self.first_point else {
                    return CmdResult::NeedPoint;
                };
                let value = self
                    .plane
                    .vector_to_local(point - first)
                    .truncate()
                    .length();
                if value <= 1.0e-9 {
                    return CmdResult::ReportError(
                        t!("Text height must be greater than zero.").into_owned(),
                    );
                }
                self.height = value;
                if self.is_two_point() {
                    self.open_editor()
                } else {
                    self.step = Step::Rotation;
                    CmdResult::NeedPoint
                }
            }
            Step::Rotation => {
                let Some(first) = self.first_point else {
                    return CmdResult::NeedPoint;
                };
                let Some(angle) = self.plane.angle(first, point) else {
                    return CmdResult::NeedPoint;
                };
                self.rotation = angle;
                self.open_editor()
            }
            Step::SecondPoint => {
                let Some(first) = self.first_point else {
                    return CmdResult::NeedPoint;
                };
                if self
                    .plane
                    .vector_to_local(point - first)
                    .truncate()
                    .length()
                    <= 1.0e-9
                {
                    return CmdResult::NeedPoint;
                }
                self.second_point = Some(point);
                self.after_second_point()
            }
            Step::Justification | Step::Style => CmdResult::NeedPoint,
        }
    }

    fn on_enter(&mut self) -> CmdResult {
        match self.step {
            // Enter at the start point continues below the last TEXT, as AutoCAD does.
            Step::Start => {
                if self.last_entity.is_some() {
                    self.open_next_line()
                } else {
                    CmdResult::Cancel
                }
            }
            Step::Justification | Step::Style => {
                self.step = Step::Start;
                CmdResult::NeedPoint
            }
            Step::Height => {
                if self.is_two_point() {
                    self.open_editor()
                } else {
                    self.step = Step::Rotation;
                    CmdResult::NeedPoint
                }
            }
            Step::Rotation => self.open_editor(),
            Step::SecondPoint => CmdResult::NeedPoint,
        }
    }

    fn on_editor_closed(&mut self, committed: bool) -> CmdResult {
        if committed {
            self.open_next_line()
        } else {
            CmdResult::Cancel
        }
    }

    fn on_editor_display_height(&mut self, height: f64) {
        if height.is_finite() && height > 1.0e-9 {
            self.last_display_height = Some(height);
        }
    }

    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }

    fn on_mouse_move(&mut self, point: DVec3) -> Option<WireModel> {
        if !matches!(self.step, Step::Height | Step::Rotation) {
            return None;
        }
        let first = self.first_point?;
        if !first.is_finite() || !point.is_finite() {
            return None;
        }
        Some(WireModel::solid_f64(
            "rubber_band".into(),
            vec![first.to_array(), point.to_array()],
            WireModel::PREVIEW,
            false,
        ))
    }
}

#[cfg(test)]
mod continue_tests {
    use super::*;
    use crate::scene::creation_style::TextCreationDefaults;

    fn command(last: Option<Text>) -> TextCommand {
        TextCommand::with_defaults(
            TextCreationDefaults {
                style_name: "Standard".into(),
                height: 2.5,
                width_factor: 1.0,
                oblique_angle: 0.0,
            },
            Vec::new(),
            1.0,
        )
        .with_last_text(last)
    }

    // Enter at the start point places the next text one line below the last TEXT,
    // as AutoCAD does, instead of cancelling the command.
    #[test]
    fn enter_at_the_start_point_continues_below_the_last_text() {
        let last = Text::with_value("A", Vector3::new(10.0, 20.0, 0.0)).with_height(2.5);
        let mut cmd = command(Some(last));
        match cmd.on_enter() {
            CmdResult::SuspendForTextInput { pos, entity } => {
                assert!((pos.x - 10.0).abs() < 1e-9, "the same column: {pos:?}");
                assert!(pos.y < 20.0 - 1.0, "placed below the last text: {pos:?}");
                assert!(entity.value.is_empty(), "the editor opens empty");
            }
            _ => panic!("Enter should open the editor below the last text"),
        }
    }

    // The continued line is a new entity: it takes no handle, layer or other identity
    // from the text above, only the style, height, rotation and justification.
    #[test]
    fn the_continued_line_takes_no_identity_from_the_text_above() {
        let mut last = Text::with_value("A", Vector3::new(10.0, 20.0, 0.0)).with_height(2.5);
        last.common.handle = codec::types::Handle::new(77);
        last.common.layer = "A".to_string();
        last.style = "Night".to_string();
        last.rotation = 0.5;
        let mut cmd = command(Some(last));
        let CmdResult::SuspendForTextInput { entity, .. } = cmd.on_enter() else {
            panic!("Enter should open the editor below the last text");
        };
        assert!(
            entity.common.handle.is_null(),
            "no handle from the text above"
        );
        assert_eq!(
            entity.common.layer, "0",
            "the creation layer, not the text above's"
        );
        assert_eq!(entity.style, "Night");
        assert!((entity.rotation - 0.5).abs() < 1e-12);
        assert!((entity.height - 2.5).abs() < 1e-12);
    }

    // With no TEXT in the drawing there is no line to continue, so Enter cancels.
    #[test]
    fn enter_at_the_start_point_without_a_text_cancels() {
        let mut cmd = command(None);
        assert!(matches!(cmd.on_enter(), CmdResult::Cancel));
    }
}

#[cfg(test)]
mod line_pitch_tests {
    use super::*;

    /// An SHX font with `above` as its cap and, when given, `shape_ten` as its line feed shape, in
    /// its own temp folder; the folder lives as long as the returned guard.
    fn shapes_font(
        name: &str,
        above: u8,
        shape_ten: Option<&[u8]>,
    ) -> (crate::test_temp::TempPath, String) {
        let mut shapes: Vec<(u16, Vec<u8>)> = vec![(0, vec![0, above, 0])];
        if let Some(spec) = shape_ten {
            let mut blob = vec![0u8];
            blob.extend_from_slice(spec);
            shapes.push((10, blob));
        }
        let mut bytes = b"AutoCAD-86 shapes 1.0\r\n\x1a".to_vec();
        let last = shapes.last().map_or(0, |(num, _)| *num);
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&last.to_le_bytes());
        bytes.extend_from_slice(&(shapes.len() as u16).to_le_bytes());
        for (num, blob) in &shapes {
            bytes.extend_from_slice(&num.to_le_bytes());
            bytes.extend_from_slice(&(blob.len() as u16).to_le_bytes());
        }
        for (_, blob) in &shapes {
            bytes.extend_from_slice(blob);
        }
        let dir = crate::test_temp::TempPath::new(&format!("ocs_text_line_pitch-{name}"));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        (dir, path.to_string_lossy().into_owned())
    }

    fn style(name: &str, font_file: &str) -> TextStyle {
        let mut style = TextStyle::new(name);
        style.font_file = font_file.into();
        style
    }

    #[test]
    fn a_stroke_font_without_a_metric_steps_by_the_five_thirds_rule() {
        let pitch = line_pitch_of_style(&[style("Standard", "")], "Standard");
        assert_eq!(pitch, Ok(LFF_LINE_PITCH));
    }

    #[test]
    fn a_truetype_font_steps_by_its_line_metrics_over_the_height_of_h() {
        // Arial: ascender 1854, descender -434 and line gap 67 over the 1466 units of H, so 8.032060
        // at height 5.
        let pitch = line_pitch_of_style(&[style("Arial", "")], "Arial").expect("Arial has metrics");
        assert!((f64::from(pitch) * 5.0 - 8.032060).abs() < 1e-5, "{pitch}");
    }

    #[test]
    fn an_shx_font_steps_by_its_line_feed_over_its_cap() {
        // Above 6 with a line feed of 10: 10 / 6 of the height, so 8.333333 at height 5.
        let (_folder, path) = shapes_font("pitch-six.shx", 6, Some(&[0x02, 0xAC, 0x00]));
        let pitch = line_pitch_of_style(&[style("LF6", &path)], "LF6").expect("the line feed reads");
        assert!((f64::from(pitch) * 5.0 - 8.333333).abs() < 1e-5, "{pitch}");
    }

    #[test]
    fn an_shx_font_without_a_line_feed_reports_instead_of_guessing() {
        let (_folder, path) = shapes_font("pitch-no-feed.shx", 6, None);
        let message = line_pitch_of_style(&[style("NOFEED", &path)], "NOFEED")
            .expect_err("no line feed is reported");
        assert!(message.contains("cannot be read"), "{message}");
    }
}

#[cfg(test)]
mod height_input_tests {
    use super::*;
    use crate::scene::creation_style::TextCreationDefaults;

    fn command() -> TextCommand {
        TextCommand::with_defaults(
            TextCreationDefaults {
                style_name: "Standard".into(),
                height: 2.5,
                width_factor: 1.0,
                oblique_angle: 0.0,
            },
            Vec::new(),
            1.0,
        )
    }

    /// The height is a length: feet and inches are read, and a zero or
    /// negative height is refused with its own message at the height prompt.
    #[test]
    fn typed_height_is_a_length_and_refusals_name_the_problem() {
        let mut cmd = command();
        cmd.on_point(DVec3::ZERO);
        assert!(matches!(cmd.step, Step::Height));
        for text in ["0", "-2"] {
            let Some(CmdResult::ReportError(message)) = cmd.on_text_input(text) else {
                panic!("{text} must be refused with a message");
            };
            assert!(message.contains("greater than zero"), "{text}: {message}");
            assert!(matches!(cmd.step, Step::Height));
        }
        assert!(matches!(cmd.on_text_input("1'-0\""), Some(CmdResult::NeedPoint)));
        assert!((cmd.height - 12.0).abs() < 1e-9, "{}", cmd.height);
        assert!(matches!(cmd.step, Step::Rotation));
    }

    /// A height picked on the first point is refused, not silently re-asked.
    #[test]
    fn a_picked_height_on_the_first_point_is_refused_with_a_message() {
        let mut cmd = command();
        cmd.on_point(DVec3::ZERO);
        let res = cmd.on_point(DVec3::ZERO);
        assert!(
            matches!(res, CmdResult::ReportError(ref message) if message.contains("greater than zero")),
            "a zero picked height must be refused with a message"
        );
        assert!(matches!(cmd.step, Step::Height));
    }

    /// The rotation prompt reads a direction under ANGBASE.
    #[test]
    fn typed_rotation_is_a_direction_under_angbase() {
        use crate::entities::common::{set_unit_context, unit_context};
        let original = unit_context();
        let mut ctx = original;
        ctx.angbase = std::f64::consts::FRAC_PI_2;
        set_unit_context(ctx);
        let mut cmd = command();
        cmd.on_point(DVec3::ZERO);
        assert!(matches!(cmd.on_text_input("2.5"), Some(CmdResult::NeedPoint)));
        assert!(matches!(cmd.step, Step::Rotation));
        let _ = cmd.on_text_input("0");
        set_unit_context(original);
        assert!((cmd.rotation - std::f64::consts::FRAC_PI_2).abs() < 1e-12, "{}", cmd.rotation);
    }
}

inventory::submit!(crate::command::CommandRegistration { names: &["TEXT"] });
