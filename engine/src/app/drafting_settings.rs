#[cfg(test)]
use crate::app::test_outcome::{reply_ok, succeeds};
use super::{Message, OpenCADStudio};
use crate::ui::window::drafting_settings::{DraftingSettingsState, DraftingSettingsTab};
use iced::Task;

/// The most additional polar angles POLARADDANG holds.
pub(crate) const MAX_POLAR_ADDITIONAL: usize = 10;

/// Parses POLARADDANG's form: angles in degrees separated by semicolons, each above
/// 0 and below 360, ten at most. Empty text means no additional angles.
pub(crate) fn parse_polar_additional(text: &str) -> Result<Vec<f64>, String> {
    let mut out = Vec::new();
    for part in text
        .split(';')
        .map(str::trim)
        .filter(|part| !part.is_empty())
    {
        let angle: f64 = part
            .parse()
            .map_err(|_| format!("\"{part}\" is not an angle in degrees"))?;
        if !(angle.is_finite() && angle > 0.0 && angle < 360.0) {
            return Err(format!("the angle {part} must be above 0 and below 360"));
        }
        out.push(angle);
    }
    if out.len() > MAX_POLAR_ADDITIONAL {
        return Err(format!(
            "at most {MAX_POLAR_ADDITIONAL} additional angles can be kept"
        ));
    }
    Ok(out)
}

/// POLARADDANG's form of a list of additional angles.
pub(crate) fn format_polar_additional(angles: &[f64]) -> String {
    angles
        .iter()
        .map(|angle| format!("{angle}"))
        .collect::<Vec<_>>()
        .join(";")
}

/// POLARMODE's bit code: 1 relative to the last segment, 4 additional angles on.
pub(crate) fn polar_mode_bits(app: &OpenCADStudio) -> i32 {
    i32::from(app.polar_relative) | (i32::from(app.polar_additional_on) << 2)
}

impl DraftingSettingsState {
    pub(crate) fn from_app(app: &OpenCADStudio) -> Self {
        let snap_x = app.snapper.snap_spacing_x;
        let snap_y = app.snapper.snap_spacing_y;
        // The dialog has no stored "equal" flag, so infer it: equal when
        // X and Y match. This keeps the checkbox checked for the common
        // case (including fresh defaults of 10/10).
        let snap_equal = (snap_x - snap_y).abs() < 1e-6;
        Self {
            active_tab: DraftingSettingsTab::SnapAndGrid,
            snap_on: app.snapper.grid_snap(),
            grid_on: app.show_grid,
            snap_x_input: crate::ui::window::drafting_settings::format_snap_spacing(snap_x),
            snap_y_input: crate::ui::window::drafting_settings::format_snap_spacing(snap_y),
            snap_equal,
            grid_x_input: crate::ui::window::drafting_settings::format_snap_spacing(
                app.grid_spacing_x,
            ),
            grid_y_input: crate::ui::window::drafting_settings::format_snap_spacing(
                app.grid_spacing_y,
            ),
            grid_major_input: format!("{}", app.grid_major_every),
            grid_adaptive: app.grid_adaptive,
            grid_beyond_limits: app.grid_beyond_limits,
            isometric: app.isometric_drafting,
            iso_plane: app.iso_plane,
            snap_angle_deg: app.snap_angle_deg,
            polar_on: app.polar_mode,
            ortho_on: app.ortho_mode,
            polar_increment_deg: app.polar_increment_deg,
            polar_relative_on: app.polar_relative,
            polar_additional_on: app.polar_additional_on,
            polar_additional_input: format_polar_additional(&app.polar_additional_deg),
            osnap_on: app.snapper.snap_enabled,
            otrack_on: app.snapper.otrack_enabled,
            snap_modes: app.snapper.enabled.clone(),
            osnap3d_on: app.snapper.snap3d_enabled,
            snap3d_modes: app.snapper.enabled3d.clone(),
            dyn_input_on: app.dyn_input,
            quick_props_on: app.quick_properties,
            selection_cycling_on: app.selection_cycling,
        }
    }
}

impl OpenCADStudio {
    /// Turn Dynamic Input on or off with DYNMODE in step: off keeps the mode
    /// negative (temporarily off), on restores it, or 3 when there was none.
    pub(in crate::app) fn set_dyn_input(&mut self, on: bool) {
        self.dyn_input = on;
        let mode = self.dyn_mode.abs();
        self.dyn_mode = match (on, mode) {
            (true, 0) => 3,
            (true, mode) => mode,
            (false, mode) => -mode,
        };
    }

    pub(super) fn drafting_settings_dirty(&self) -> bool {
        match (&self.drafting_settings_state, &self.drafting_settings_saved) {
            (Some(curr), Some(saved)) => curr.is_dirty(saved),
            (Some(_), None) => true,
            _ => false,
        }
    }

    pub(super) fn apply_drafting_settings(&mut self) -> bool {
        let Some(state) = &self.drafting_settings_state.clone() else {
            return true;
        };
        let polar_additional = match parse_polar_additional(&state.polar_additional_input) {
            Ok(angles) => angles,
            Err(message) => {
                self.command_line
                    .push_error(&format!("POLARADDANG: {message}."));
                return false;
            }
        };
        let x = crate::ui::window::drafting_settings::parse_snap_spacing(&state.snap_x_input);
        let y = crate::ui::window::drafting_settings::parse_snap_spacing(&state.snap_y_input);
        let (Some(sx), Some(sy)) = (x, y) else {
            self.command_line
                .push_error(crate::t!("Snap X and Y spacings must be positive numbers.").as_ref());
            return false;
        };
        // When locked, Y follows X so the two can never diverge.
        let sy = if state.snap_equal { sx } else { sy };
        if let Some(live) = &mut self.drafting_settings_state {
            if live.snap_equal {
                live.snap_y_input = live.snap_x_input.clone();
            }
        }
        let gx = crate::ui::window::drafting_settings::parse_snap_spacing(&state.grid_x_input);
        let gy = crate::ui::window::drafting_settings::parse_snap_spacing(&state.grid_y_input);
        let gm = crate::ui::window::drafting_settings::parse_grid_major(&state.grid_major_input);
        let (Some(gx), Some(gy), Some(gm)) = (gx, gy, gm) else {
            self.command_line.push_error(
                crate::t!("Grid X/Y spacings must be positive numbers and Major every 2-100.")
                    .as_ref(),
            );
            return false;
        };
        self.show_grid = state.grid_on;
        self.grid_spacing_x = gx;
        self.grid_spacing_y = gy;
        self.grid_major_every = gm;
        self.grid_adaptive = state.grid_adaptive;
        self.grid_beyond_limits = state.grid_beyond_limits;
        self.snapper.grid_snap_on = state.snap_on;
        self.snapper.snap_spacing_x = sx;
        self.snapper.snap_spacing_y = sy;
        self.isometric_drafting = state.isometric;
        self.iso_plane = state.iso_plane;
        self.snap_angle_deg = state.snap_angle_deg;
        self.polar_mode = state.polar_on;
        self.ortho_mode = state.ortho_on;
        self.polar_increment_deg = state.polar_increment_deg;
        self.polar_relative = state.polar_relative_on;
        self.polar_additional_on = state.polar_additional_on;
        self.polar_additional_deg = polar_additional;
        self.snapper.snap_enabled = state.osnap_on;
        self.snapper.otrack_enabled = state.otrack_on;
        self.snapper.enabled = state.snap_modes.clone();
        self.snapper.snap3d_enabled = state.osnap3d_on;
        self.snapper.enabled3d = state.snap3d_modes.clone();
        self.set_dyn_input(state.dyn_input_on);
        self.quick_properties = state.quick_props_on;
        self.selection_cycling = state.selection_cycling_on;
        self.sync_vport_display(self.active_tab);
        true
    }

    /// `ORTHO ON` or `ORTHO OFF`, the typed form of the mode the bare word and F8
    /// flip. It sends the same toggle message, and only when the mode differs.
    pub(in crate::app) fn ortho_command(&mut self, args: &str) -> Task<Message> {
        match args.trim().to_ascii_uppercase().as_str() {
            "ON" if !self.ortho_mode => self.update(Message::ToggleOrtho),
            "OFF" if self.ortho_mode => self.update(Message::ToggleOrtho),
            "ON" | "OFF" => Task::none(),
            _ => {
                self.command_line.push_error("ORTHO: enter ON or OFF.");
                Task::none()
            }
        }
    }

    /// `GRID <args>` and `SNAP <args>`, the typed forms; the bare word still
    /// toggles, since F7 and F9 send it. `ON` / `OFF` show or enable the aid, a
    /// spacing (`x`, or `x,y` for each axis) sets it, and `ASPECT x y` sets both
    /// axes in one line (bare `ASPECT` asks for each in turn). The options AutoCAD
    /// lists that TYREX does not have yet are refused by name, not ignored.
    pub(in crate::app) fn spacing_aid_command(&mut self, aid: SpacingAid, args: &str) -> Task<Message> {
        let name = aid.name();
        let words: Vec<&str> = args.split_whitespace().collect();
        let option = words.first().map(|word| word.to_ascii_uppercase()).unwrap_or_default();
        let rest = &words[words.len().min(1)..];
        match option.as_str() {
            "ON" | "OFF" if rest.is_empty() => {
                let on = option == "ON";
                let current = match aid {
                    SpacingAid::Grid => self.show_grid,
                    SpacingAid::Snap => self.snapper.grid_snap(),
                };
                if current == on {
                    return Task::none();
                }
                // The same message the status-bar pill and the F-key send.
                return self.update(match aid {
                    SpacingAid::Grid => Message::ToggleGrid,
                    SpacingAid::Snap => Message::ToggleGridSnap,
                });
            }
            "ASPECT" if rest.is_empty() => {
                use crate::command::TwoValuePromptCommand;
                let command = match aid {
                    SpacingAid::Grid => TwoValuePromptCommand::new(
                        "GRID ASPECT",
                        "GRID  Aspect: grid spacing along X:",
                        "GRID  Aspect: grid spacing along Y:",
                    ),
                    SpacingAid::Snap => TwoValuePromptCommand::new(
                        "SNAP ASPECT",
                        "SNAP  Aspect: snap spacing along X:",
                        "SNAP  Aspect: snap spacing along Y:",
                    ),
                };
                let i = self.active_tab;
                self.command_line.push_info(&crate::command::CadCommand::prompt(&command));
                self.tabs[i].active_cmd = Some(Box::new(command));
                return Task::none();
            }
            "ASPECT" => {
                let spacings: Option<Vec<f64>> = rest.iter().map(|part| parse_spacing_value(part)).collect();
                match spacings.as_deref() {
                    Some([x, y]) => self.set_spacing(aid, *x, *y),
                    _ => self.command_line.push_error(&format!(
                        "{name}: ASPECT takes two positive spacings, X then Y."
                    )),
                }
            }
            _ if aid.lacks_option(&option) => {
                self.command_line
                    .push_error(&format!("{name}: {option} is not available yet."));
            }
            _ => match parse_spacing_pair(args) {
                Some((x, y)) => self.set_spacing(aid, x, y),
                None => self.command_line.push_error(&match aid {
                    SpacingAid::Grid => {
                        "GRID: enter ON, OFF, a spacing, X,Y or ASPECT X Y.".to_string()
                    }
                    SpacingAid::Snap => {
                        "SNAP: enter ON, OFF, a spacing, X,Y or ASPECT X Y.".to_string()
                    }
                }),
            },
        }
        Task::none()
    }

    /// The bare GRID or SNAP word: its spacing prompt. The dispatcher parks the
    /// running command, if any, as it does for a transparent prompt.
    pub(in crate::app) fn start_spacing_aid_prompt(&mut self, aid: SpacingAid) -> Task<Message> {
        let spacing = match aid {
            SpacingAid::Grid => self.grid_spacing_x,
            SpacingAid::Snap => self.snapper.snap_spacing_x,
        };
        let command = SpacingAidPrompt { aid, spacing };
        let i = self.active_tab;
        self.command_line.push_info(&crate::command::CadCommand::prompt(&command));
        self.tabs[i].active_cmd = Some(Box::new(command));
        Task::none()
    }

    /// The bare ORTHO word: its mode prompt, with the current mode as the default.
    pub(in crate::app) fn start_ortho_prompt(&mut self) -> Task<Message> {
        let command = OrthoPrompt { on: self.ortho_mode };
        let i = self.active_tab;
        self.command_line.push_info(&crate::command::CadCommand::prompt(&command));
        self.tabs[i].active_cmd = Some(Box::new(command));
        Task::none()
    }

    /// Store a typed spacing on the aid and refresh what reads it, as the
    /// Drafting Settings dialog does.
    fn set_spacing(&mut self, aid: SpacingAid, x: f64, y: f64) {
        let i = self.active_tab;
        match aid {
            SpacingAid::Grid => {
                self.grid_spacing_x = x;
                self.grid_spacing_y = y;
            }
            SpacingAid::Snap => {
                self.snapper.snap_spacing_x = x;
                self.snapper.snap_spacing_y = y;
            }
        }
        self.sync_vport_display(i);
        self.refresh_command_pointer();
        self.persist_settings_if_changed();
    }
}

/// The drafting aid a typed GRID or SNAP line sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SpacingAid {
    Grid,
    Snap,
}

impl SpacingAid {
    fn name(self) -> &'static str {
        match self {
            SpacingAid::Grid => "GRID",
            SpacingAid::Snap => "SNAP",
        }
    }

    /// Whether `option` (upper case) is an AutoCAD option of this aid that TYREX
    /// does not offer yet: GRID's Snap, Major, aDaptive, Limits and Follow, and
    /// SNAP's Legacy, Style and Type.
    fn lacks_option(self, option: &str) -> bool {
        match self {
            SpacingAid::Grid => matches!(option, "SNAP" | "MAJOR" | "ADAPTIVE" | "LIMITS" | "FOLLOW"),
            SpacingAid::Snap => matches!(option, "LEGACY" | "STYLE" | "TYPE"),
        }
    }
}

/// One spacing: a finite number above zero, at most 1e9, read in f64 so the
/// stored value is the typed value (0.1 is 0.1, not its f32 nearest).
pub(crate) fn parse_spacing_value(text: &str) -> Option<f64> {
    let value: f64 = text.trim().parse().ok()?;
    (value.is_finite() && value > 0.0 && value <= 1e9).then_some(value)
}

/// One spacing for both axes, or `x,y` for each (the SNAPUNIT form).
pub(crate) fn parse_spacing_pair(text: &str) -> Option<(f64, f64)> {
    let parts: Vec<&str> = text.split(',').collect();
    match parts.as_slice() {
        [one] => parse_spacing_value(one).map(|v| (v, v)),
        [x, y] => Some((parse_spacing_value(x)?, parse_spacing_value(y)?)),
        _ => None,
    }
}

/// The bare GRID or SNAP prompt. A typed spacing, ON, OFF or ASPECT goes back
/// through the typed form, so the prompt and `GRID <args>` act the same; an option
/// TYREX does not have yet is named and the prompt asks again. Enter keeps the
/// current spacing.
pub(crate) struct SpacingAidPrompt {
    aid: SpacingAid,
    spacing: f64,
}

impl crate::command::CadCommand for SpacingAidPrompt {
    fn name(&self) -> &'static str {
        self.aid.name()
    }

    fn prompt(&self) -> String {
        match self.aid {
            SpacingAid::Grid => format!(
                "Specify grid spacing(X) or [ON/OFF/Snap/Major/aDaptive/Limits/Follow/Aspect] <{:.4}>:",
                self.spacing
            ),
            SpacingAid::Snap => format!(
                "Specify snap spacing or [ON/OFF/Aspect/Legacy/Style/Type] <{:.4}>:",
                self.spacing
            ),
        }
    }

    fn options(&self) -> Vec<crate::command::CmdOption> {
        ["ON", "OFF", "ASPECT"]
            .into_iter()
            .map(|word| crate::command::CmdOption::new(word, word))
            .collect()
    }

    fn on_text_input(&mut self, text: &str) -> Option<crate::command::CmdResult> {
        use crate::command::CmdResult;
        let typed = text.trim();
        if typed.is_empty() {
            return Some(CmdResult::Finish);
        }
        let name = self.aid.name();
        let upper = typed.to_ascii_uppercase();
        let first = upper.split_whitespace().next().unwrap_or("");
        Some(if matches!(first, "ON" | "OFF" | "ASPECT") {
            CmdResult::Dispatch(format!("{name} {upper}"))
        } else if self.aid.lacks_option(first) {
            CmdResult::ReportError(format!("{name}: {first} is not available yet."))
        } else if parse_spacing_pair(typed).is_some() {
            CmdResult::Dispatch(format!("{name} {typed}"))
        } else {
            CmdResult::ReportError(format!(
                "{name}: enter ON, OFF, a spacing, X,Y or ASPECT X Y."
            ))
        })
    }

    fn on_point(&mut self, _pt: glam::DVec3) -> crate::command::CmdResult {
        // A spacing takes no point: a stray click is ignored and the prompt stays.
        crate::command::CmdResult::NeedPoint
    }

    fn on_enter(&mut self) -> crate::command::CmdResult {
        // Enter keeps the current spacing and ends the prompt.
        crate::command::CmdResult::Finish
    }
}

/// The bare ORTHO prompt. ON or OFF sets the mode through the typed form; Enter
/// keeps the current mode.
pub(crate) struct OrthoPrompt {
    on: bool,
}

impl crate::command::CadCommand for OrthoPrompt {
    fn name(&self) -> &'static str {
        "ORTHO"
    }

    fn prompt(&self) -> String {
        format!("Enter mode [ON/OFF] <{}>:", if self.on { "ON" } else { "OFF" })
    }

    fn options(&self) -> Vec<crate::command::CmdOption> {
        ["ON", "OFF"]
            .into_iter()
            .map(|word| crate::command::CmdOption::new(word, word))
            .collect()
    }

    fn on_text_input(&mut self, text: &str) -> Option<crate::command::CmdResult> {
        use crate::command::CmdResult;
        let upper = text.trim().to_ascii_uppercase();
        Some(match upper.as_str() {
            "" => CmdResult::Finish,
            "ON" | "OFF" => CmdResult::Dispatch(format!("ORTHO {upper}")),
            _ => CmdResult::ReportError("ORTHO: enter ON or OFF.".to_string()),
        })
    }

    fn on_point(&mut self, _pt: glam::DVec3) -> crate::command::CmdResult {
        // A mode takes no point: a stray click is ignored and the prompt stays.
        crate::command::CmdResult::NeedPoint
    }

    fn on_enter(&mut self) -> crate::command::CmdResult {
        // Enter keeps the current mode and ends the prompt.
        crate::command::CmdResult::Finish
    }
}

#[cfg(test)]
mod tests {
    use crate::app::test_outcome::{refused};
    use super::*;

    #[test]
    fn test_drafting_settings_tab_switching_not_dirty() {
        let state1 = DraftingSettingsState {
            active_tab: DraftingSettingsTab::SnapAndGrid,
            snap_on: false,
            grid_on: true,
            snap_x_input: "10".to_string(),
            snap_y_input: "10".to_string(),
            snap_equal: true,
            grid_x_input: "10".to_string(),
            grid_y_input: "10".to_string(),
            grid_major_input: "5".to_string(),
            grid_adaptive: true,
            grid_beyond_limits: true,
            isometric: false,
            iso_plane: crate::app::settings::IsoPlane::Left,
            snap_angle_deg: 0.0,
            polar_on: false,
            ortho_on: false,
            polar_increment_deg: 15.0,
            polar_relative_on: false,
            polar_additional_on: false,
            polar_additional_input: String::new(),
            osnap_on: true,
            otrack_on: false,
            snap_modes: rustc_hash::FxHashSet::default(),
            osnap3d_on: false,
            snap3d_modes: rustc_hash::FxHashSet::default(),
            dyn_input_on: false,
            quick_props_on: false,
            selection_cycling_on: false,
        };
        let mut state2 = state1.clone();
        assert!(!state2.is_dirty(&state1));

        // Switching tabs should NOT mark it dirty
        state2.active_tab = DraftingSettingsTab::ObjectSnap;
        assert!(!state2.is_dirty(&state1));

        // Toggling a setting should mark it dirty
        state2.grid_on = false;
        assert!(state2.is_dirty(&state1));
    }

    #[test]
    fn test_drafting_settings_dirty_toggles() {
        let base = DraftingSettingsState {
            active_tab: DraftingSettingsTab::SnapAndGrid,
            snap_on: false,
            grid_on: true,
            snap_x_input: "10".to_string(),
            snap_y_input: "10".to_string(),
            snap_equal: true,
            grid_x_input: "10".to_string(),
            grid_y_input: "10".to_string(),
            grid_major_input: "5".to_string(),
            grid_adaptive: true,
            grid_beyond_limits: true,
            isometric: false,
            iso_plane: crate::app::settings::IsoPlane::Left,
            snap_angle_deg: 0.0,
            polar_on: false,
            ortho_on: false,
            polar_increment_deg: 15.0,
            polar_relative_on: false,
            polar_additional_on: false,
            polar_additional_input: String::new(),
            osnap_on: true,
            otrack_on: false,
            snap_modes: rustc_hash::FxHashSet::default(),
            osnap3d_on: false,
            snap3d_modes: rustc_hash::FxHashSet::default(),
            dyn_input_on: false,
            quick_props_on: false,
            selection_cycling_on: false,
        };

        let mut modded = base.clone();
        modded.snap_on = true;
        assert!(modded.is_dirty(&base));

        let mut modded = base.clone();
        modded.isometric = true;
        assert!(modded.is_dirty(&base));

        let mut modded = base.clone();
        modded.iso_plane = crate::app::settings::IsoPlane::Top;
        assert!(modded.is_dirty(&base));

        let mut modded = base.clone();
        modded.snap_angle_deg = 45.0;
        assert!(modded.is_dirty(&base));

        let mut modded = base.clone();
        modded.polar_on = true;
        assert!(modded.is_dirty(&base));

        let mut modded = base.clone();
        modded.ortho_on = true;
        assert!(modded.is_dirty(&base));

        let mut modded = base.clone();
        modded.polar_increment_deg = 30.0;
        assert!(modded.is_dirty(&base));

        let mut modded = base.clone();
        modded.osnap_on = false;
        assert!(modded.is_dirty(&base));

        let mut modded = base.clone();
        modded.otrack_on = true;
        assert!(modded.is_dirty(&base));

        let mut modded = base.clone();
        modded.snap_modes.insert(crate::snap::SnapType::Endpoint);
        assert!(modded.is_dirty(&base));

        let mut modded = base.clone();
        modded.osnap3d_on = true;
        assert!(modded.is_dirty(&base));

        let mut modded = base.clone();
        modded.snap3d_modes.insert(crate::snap::SnapType::Vertex);
        assert!(modded.is_dirty(&base));

        let mut modded = base.clone();
        modded.dyn_input_on = true;
        assert!(modded.is_dirty(&base));

        let mut modded = base.clone();
        modded.quick_props_on = true;
        assert!(modded.is_dirty(&base));

        let mut modded = base.clone();
        modded.selection_cycling_on = true;
        assert!(modded.is_dirty(&base));

        let mut modded = base.clone();
        modded.snap_x_input = "5".to_string();
        assert!(modded.is_dirty(&base));

        let mut modded = base.clone();
        modded.snap_y_input = "5".to_string();
        assert!(modded.is_dirty(&base));

        let mut modded = base.clone();
        modded.snap_equal = false;
        assert!(modded.is_dirty(&base));

        let mut modded = base.clone();
        modded.grid_x_input = "5".to_string();
        assert!(modded.is_dirty(&base));

        let mut modded = base.clone();
        modded.grid_y_input = "5".to_string();
        assert!(modded.is_dirty(&base));

        let mut modded = base.clone();
        modded.grid_major_input = "10".to_string();
        assert!(modded.is_dirty(&base));

        let mut modded = base.clone();
        modded.grid_adaptive = false;
        assert!(modded.is_dirty(&base));

        let mut modded = base.clone();
        modded.grid_beyond_limits = false;
        assert!(modded.is_dirty(&base));
    }

    #[test]
    fn test_parse_snap_spacing() {
        use crate::ui::window::drafting_settings::{
            format_snap_spacing, parse_grid_major, parse_snap_spacing,
        };
        assert_eq!(parse_snap_spacing("10"), Some(10.0));
        assert_eq!(parse_snap_spacing(" 2.5 "), Some(2.5));
        assert_eq!(parse_snap_spacing("0"), None);
        assert_eq!(parse_snap_spacing("-1"), None);
        assert_eq!(parse_snap_spacing("abc"), None);
        assert_eq!(parse_snap_spacing(""), None);
        assert_eq!(format_snap_spacing(10.0), "10");
        assert_eq!(parse_grid_major("5"), Some(5));
        assert_eq!(parse_grid_major("1"), None);
        assert_eq!(parse_grid_major("101"), None);
        assert_eq!(parse_grid_major("abc"), None);
    }

    #[test]
    fn polar_additional_angles_parse_as_semicolon_list() {
        assert_eq!(parse_polar_additional("19;38").unwrap(), vec![19.0, 38.0]);
        assert_eq!(
            parse_polar_additional(" 19 ; 38 ;").unwrap(),
            vec![19.0, 38.0]
        );
        assert!(parse_polar_additional("").unwrap().is_empty());
        assert!(
            parse_polar_additional("0").is_err(),
            "0 is not an angle to track"
        );
        assert!(parse_polar_additional("360").is_err());
        assert!(parse_polar_additional("abc").is_err());
        let eleven = vec!["5"; 11].join(";");
        assert!(
            parse_polar_additional(&eleven).is_err(),
            "at most ten angles"
        );
        assert_eq!(format_polar_additional(&[19.0, 38.5]), "19;38.5");
    }

    #[test]
    fn drafting_polar_additional_angles_apply_to_the_app() {
        let mut app = crate::app::OpenCADStudio::new_for_test();
        let mut state = DraftingSettingsState::from_app(&app);
        state.polar_additional_on = true;
        state.polar_relative_on = true;
        state.polar_additional_input = "19;38".into();
        app.drafting_settings_state = Some(state);
        assert!(app.apply_drafting_settings());
        assert_eq!(app.polar_additional_deg, vec![19.0, 38.0]);
        assert!(app.polar_additional_on && app.polar_relative);
        assert_eq!(crate::app::drafting_settings::polar_mode_bits(&app), 5);

        let mut bad = DraftingSettingsState::from_app(&app);
        bad.polar_additional_input = "400".into();
        app.drafting_settings_state = Some(bad);
        assert!(
            !app.apply_drafting_settings(),
            "an angle of 400 must not apply"
        );
        assert_eq!(app.polar_additional_deg, vec![19.0, 38.0]);
    }

    /// A new drawing, so the drafting commands are not refused for want of one.
    fn fresh_drawing() -> crate::app::OpenCADStudio {
        let mut app = crate::app::OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        app
    }

    /// Runs one command line that must be refused, with `expected` in its message.
    fn run_refused(app: &mut crate::app::OpenCADStudio, cmd: &str, expected: &str) {
        refused(app, expected, |a| a.run_command_line(cmd));
    }

    /// Runs one command line and returns the command-line text it appended.
    fn run_capture(app: &mut crate::app::OpenCADStudio, cmd: &str) -> String {
        let start = app.command_line.history.len();
        succeeds(app, |a| a.run_command_line(cmd));
        app.command_line.history[start..]
            .iter()
            .map(|e| e.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn pa1_ortho_on_and_off_set_the_mode_without_an_unknown_command() {
        let mut app = fresh_drawing();
        app.ortho_mode = false;
        let text = run_capture(&mut app, "ORTHO ON");
        assert!(app.ortho_mode, "ORTHO ON did not set the mode");
        assert!(!text.contains("Unknown command"), "{text}");
        // ON when it is already on changes nothing: no second toggle.
        let _ = run_capture(&mut app, "ORTHO ON");
        assert!(app.ortho_mode);
        let _ = run_capture(&mut app, "ORTHO OFF");
        assert!(!app.ortho_mode, "ORTHO OFF did not clear the mode");
        run_refused(&mut app, "ORTHO MAYBE", "ORTHO: enter ON or OFF.");
        assert!(!app.ortho_mode);
        assert!(app.command_line.last_error.is_some(), "a bad ORTHO argument must say so");
    }

    #[test]
    fn pa1_grid_and_snap_on_off_set_the_state_without_an_unknown_command() {
        let mut app = fresh_drawing();
        app.show_grid = true;
        app.snapper.grid_snap_on = false;
        let text = run_capture(&mut app, "GRID OFF");
        assert!(!app.show_grid, "GRID OFF did not hide the grid");
        assert!(!text.contains("Unknown command"), "{text}");
        let _ = run_capture(&mut app, "GRID ON");
        assert!(app.show_grid);
        let text = run_capture(&mut app, "SNAP ON");
        assert!(app.snapper.grid_snap(), "SNAP ON did not enable snap");
        assert!(!text.contains("Unknown command"), "{text}");
        let _ = run_capture(&mut app, "SNAP OFF");
        assert!(!app.snapper.grid_snap(), "SNAP OFF did not disable snap");
    }

    #[test]
    fn pa1_snap_and_grid_take_their_spacing_on_the_command_line() {
        let mut app = fresh_drawing();
        let _ = run_capture(&mut app, "SNAP 0.5");
        assert_eq!((app.snapper.snap_spacing_x, app.snapper.snap_spacing_y), (0.5, 0.5));
        let _ = run_capture(&mut app, "GRID 12.5");
        assert_eq!((app.grid_spacing_x, app.grid_spacing_y), (12.5, 12.5));
        let _ = run_capture(&mut app, "SNAP 0.25,0.5");
        assert_eq!((app.snapper.snap_spacing_x, app.snapper.snap_spacing_y), (0.25, 0.5));
        let _ = run_capture(&mut app, "SNAP ASPECT 0.1 0.2");
        assert_eq!((app.snapper.snap_spacing_x, app.snapper.snap_spacing_y), (0.1, 0.2));
        let _ = run_capture(&mut app, "GRID ASPECT 2 3");
        assert_eq!((app.grid_spacing_x, app.grid_spacing_y), (2.0, 3.0));
        // A refused spacing is not stored.
        run_refused(&mut app, "SNAP 0", "SNAP: enter ON, OFF, a spacing, X,Y or ASPECT X Y.");
        run_refused(&mut app, "GRID ASPECT 4", "GRID: ASPECT takes two positive spacings, X then Y.");
        assert_eq!((app.snapper.snap_spacing_x, app.snapper.snap_spacing_y), (0.1, 0.2));
        assert_eq!((app.grid_spacing_x, app.grid_spacing_y), (2.0, 3.0));
        assert!(app.command_line.last_error.is_some());
    }

    #[test]
    fn pa1_options_not_yet_offered_are_refused_by_name_not_ignored() {
        let mut app = fresh_drawing();
        let before = (app.snapper.snap_spacing_x, app.grid_spacing_x);
        for (cmd, option) in [
            ("GRID MAJOR", "MAJOR"),
            ("GRID ADAPTIVE", "ADAPTIVE"),
            ("GRID LIMITS", "LIMITS"),
            ("GRID FOLLOW", "FOLLOW"),
            ("SNAP LEGACY", "LEGACY"),
            ("SNAP STYLE", "STYLE"),
            ("SNAP TYPE", "TYPE"),
        ] {
            run_refused(&mut app, cmd, &format!("{option} is not available yet"));
            let error = app.command_line.last_error.clone().unwrap_or_default();
            assert!(
                error.contains(option) && error.contains("not available yet"),
                "{cmd} gave {error:?}"
            );
        }
        assert_eq!((app.snapper.snap_spacing_x, app.grid_spacing_x), before);
    }

    #[test]
    fn pa1_snap_aspect_without_values_starts_the_two_value_prompt() {
        let mut app = fresh_drawing();
        let i = app.active_tab;
        let _ = run_capture(&mut app, "SNAP ASPECT");
        assert!(app.tabs[i].active_cmd.is_some(), "SNAP ASPECT asked for nothing");
    }

    /// Types one line at the active prompt, as the command line submits it.
    fn type_at_prompt(app: &mut crate::app::OpenCADStudio, text: &str) {
        let task = app.update(crate::app::Message::CommandInput(text.into()));
        app.drive_headless_task(task).unwrap();
        let task = app.update(crate::app::Message::CommandSubmit);
        app.drive_headless_task(task).unwrap();
    }

    fn prompt_text(app: &crate::app::OpenCADStudio) -> Option<String> {
        app.tabs[app.active_tab].active_cmd.as_ref().map(|c| c.prompt())
    }

    #[test]
    fn bare_grid_asks_for_its_spacing_and_keeps_the_grid() {
        let mut app = fresh_drawing();
        app.show_grid = true;
        app.grid_spacing_x = 0.5;
        app.grid_spacing_y = 0.5;
        succeeds(&mut app, |a| a.run_command_line("GRID"));
        assert!(app.show_grid, "bare GRID toggled the grid off");
        assert_eq!(
            prompt_text(&app).as_deref(),
            Some("Specify grid spacing(X) or [ON/OFF/Snap/Major/aDaptive/Limits/Follow/Aspect] <0.5000>:")
        );
    }

    #[test]
    fn enter_at_the_grid_prompt_keeps_the_spacing_and_ends() {
        let mut app = fresh_drawing();
        app.show_grid = true;
        app.grid_spacing_x = 0.5;
        app.grid_spacing_y = 0.5;
        succeeds(&mut app, |a| a.run_command_line("GRID"));
        let _ = app.update(crate::app::Message::CommandFinalize);
        assert!(app.tabs[app.active_tab].active_cmd.is_none(), "Enter left the prompt up");
        assert!(app.show_grid);
        assert_eq!((app.grid_spacing_x, app.grid_spacing_y), (0.5, 0.5));
    }

    #[test]
    fn a_typed_grid_spacing_at_the_prompt_sets_it_and_ends() {
        let mut app = fresh_drawing();
        succeeds(&mut app, |a| a.run_command_line("GRID"));
        type_at_prompt(&mut app, "0.25");
        assert_eq!(app.grid_spacing_x, 0.25);
        assert!(app.tabs[app.active_tab].active_cmd.is_none());
    }

    #[test]
    fn an_option_not_yet_offered_is_named_and_the_prompt_asks_again() {
        let mut app = fresh_drawing();
        succeeds(&mut app, |a| a.run_command_line("GRID"));
        let before = prompt_text(&app);
        type_at_prompt(&mut app, "Snap");
        assert!(
            app.command_line
                .history
                .iter()
                .any(|e| e.text.contains("GRID: SNAP is not available yet.")),
            "the refused option was not named"
        );
        assert_eq!(prompt_text(&app), before, "the prompt went away");
    }

    #[test]
    fn bare_snap_asks_for_its_spacing_and_f9_still_toggles() {
        let mut app = fresh_drawing();
        app.snapper.snap_spacing_x = 0.5;
        app.snapper.snap_spacing_y = 0.5;
        let on = app.snapper.grid_snap();
        succeeds(&mut app, |a| a.run_command_line("SNAP"));
        assert_eq!(app.snapper.grid_snap(), on, "bare SNAP toggled grid snap");
        assert_eq!(
            prompt_text(&app).as_deref(),
            Some("Specify snap spacing or [ON/OFF/Aspect/Legacy/Style/Type] <0.5000>:")
        );
        let _ = app.update(crate::app::Message::CommandFinalize);
        let _ = app.update(crate::app::Message::ShortcutPressed("F9".into()));
        assert_eq!(app.snapper.grid_snap(), !on, "F9 did not toggle grid snap");
    }

    #[test]
    fn bare_ortho_asks_for_its_mode_and_f8_still_toggles() {
        let mut app = fresh_drawing();
        app.ortho_mode = false;
        succeeds(&mut app, |a| a.run_command_line("ORTHO"));
        assert!(!app.ortho_mode, "bare ORTHO toggled the mode");
        assert_eq!(prompt_text(&app).as_deref(), Some("Enter mode [ON/OFF] <OFF>:"));
        type_at_prompt(&mut app, "ON");
        assert!(app.ortho_mode, "ON at the prompt did not set the mode");
        let _ = app.update(crate::app::Message::ShortcutPressed("F8".into()));
        assert!(!app.ortho_mode, "F8 did not toggle the mode");
    }

    #[test]
    fn the_grid_prompt_over_a_running_line_hands_the_line_back() {
        let mut app = fresh_drawing();
        let i = app.active_tab;
        succeeds(&mut app, |a| a.run_command_line("LINE"));
        assert_eq!(app.tabs[i].active_cmd.as_ref().map(|c| c.name()), Some("LINE"));
        succeeds(&mut app, |a| a.run_command_line("GRID"));
        assert_eq!(app.tabs[i].active_cmd.as_ref().map(|c| c.name()), Some("GRID"));
        let _ = app.update(crate::app::Message::CommandFinalize);
        assert_eq!(
            app.tabs[i].active_cmd.as_ref().map(|c| c.name()),
            Some("LINE"),
            "the LINE was not handed back"
        );
    }
}
