use super::dash_units::{ANGULAR_FORMAT_RANGE, LINEAR_FORMAT_RANGE, UNIT_PRECISION_RANGE};
use super::*;
use crate::modules::draw::modify::change::{apply_property_edit, chprop_colour, style_property_edit, NameTables};

/// A 0-or-1 flag of SETVAR: a value sets it, no value reads it (CD1-005).
fn setvar_flag(slot: &mut bool, name: &str, value: Option<&str>) -> Result<(String, bool), String> {
    match value {
        Some(text) => match text.trim().to_ascii_uppercase().as_str() {
            "1" | "ON" | "TRUE" => {
                *slot = true;
                Ok((format!("{name} = 1"), true))
            }
            "0" | "OFF" | "FALSE" => {
                *slot = false;
                Ok((format!("{name} = 0"), true))
            }
            _ => Err("SETVAR: 0 or 1 required.".into()),
        },
        None => Ok((format!("{name} = {}", *slot as i32), false)),
    }
}

/// A user integer of the drawing header (USERI1 to USERI5) (CD1-005).
fn setvar_user_int(slot: &mut i16, name: &str, value: Option<&str>) -> Result<(String, bool), String> {
    match value {
        Some(text) => match text.trim().parse::<i16>() {
            Ok(v) => {
                *slot = v;
                Ok((format!("{name} = {v}"), true))
            }
            Err(_) => Err("SETVAR: integer required.".into()),
        },
        None => Ok((format!("{name} = {slot}"), false)),
    }
}

/// A user real of the drawing header (USERR1 to USERR5) (CD1-005).
fn setvar_user_real(slot: &mut f64, name: &str, value: Option<&str>) -> Result<(String, bool), String> {
    match value {
        Some(text) => match text.trim().parse::<f64>() {
            Ok(v) if v.is_finite() => {
                *slot = v;
                Ok((format!("{name} = {v}"), true))
            }
            _ => Err("SETVAR: finite number required.".into()),
        },
        None => Ok((format!("{name} = {slot}"), false)),
    }
}

/// An integer SETVAR variable the snap engine keeps, within AutoCAD's range for it.
fn setvar_ranged_int(
    slot: &mut i32,
    name: &str,
    value: Option<&str>,
    range: std::ops::RangeInclusive<i32>,
) -> Result<(String, bool), String> {
    match value {
        Some(text) => match text.trim().parse::<i32>() {
            Ok(v) if range.contains(&v) => {
                *slot = v;
                Ok((format!("{name} = {v}"), true))
            }
            _ => Err(format!(
                "SETVAR: integer from {} to {} required.",
                range.start(),
                range.end()
            )),
        },
        None => Ok((format!("{name} = {slot}"), false)),
    }
}

/// A real SETVAR variable the snap engine keeps, within AutoCAD's range for it.
fn setvar_ranged_real(
    slot: &mut f64,
    name: &str,
    value: Option<&str>,
    range: std::ops::RangeInclusive<f64>,
) -> Result<(String, bool), String> {
    match value {
        Some(text) => match text.trim().parse::<f64>() {
            Ok(v) if v.is_finite() && range.contains(&v) => {
                *slot = v;
                Ok((format!("{name} = {v}"), true))
            }
            _ => Err(format!(
                "SETVAR: number from {} to {} required.",
                range.start(),
                range.end()
            )),
        },
        None => Ok((format!("{name} = {slot}"), false)),
    }
}

/// Two snap spacings, `x,y` or one value for both, each above zero (CD1-005).
fn parse_snap_unit(text: &str) -> Option<(f64, f64)> {
    crate::app::drafting_settings::parse_spacing_pair(text)
}

/// The variables SETVAR reads but does not set: a value for one is refused, and
/// a typed name for one shows its value (CD1-024).
fn setvar_read_only(name: &str) -> bool {
    matches!(name, "CMLSTYLE" | "CLAYER" | "CELTYPE" | "TEXTSTYLE")
        || crate::modules::draw::defaults::inquiry_variable_read_only(name)
}

/// AutoCAD's refusal for an integer variable given a value outside its range
/// (W20-C). The variable keeps its value.
fn requires_integer_between(range: std::ops::RangeInclusive<i64>) -> String {
    format!("Requires an integer between {} and {}.", range.start(), range.end())
}

/// An integer in `range`, or AutoCAD's refusal (W20-C).
fn parse_integer_between(text: &str, range: std::ops::RangeInclusive<i64>) -> Result<i64, String> {
    match text.trim().parse::<i64>() {
        Ok(value) if range.contains(&value) => Ok(value),
        _ => Err(requires_integer_between(range)),
    }
}

/// `0` or `1`, or AutoCAD's refusal for a 0-or-1 variable (W20-C).
fn parse_zero_or_one(text: &str) -> Result<i64, String> {
    match text.trim().parse::<i64>() {
        Ok(value @ (0 | 1)) => Ok(value),
        _ => Err("Requires 0 or 1 only.".into()),
    }
}

/// A 0-or-1 flag as `setvar_flag` reads it, with AutoCAD's refusal wording (W20-C).
fn setvar_flag_measured(slot: &mut bool, name: &str, value: Option<&str>) -> Result<(String, bool), String> {
    setvar_flag(slot, name, value).map_err(|_| "Requires 0 or 1 only.".to_string())
}

/// A lineweight AutoCAD keeps: a standard weight in hundredths of a millimetre,
/// or ByLayer, ByBlock and Default for the negative codes (W20-C). Any other
/// value is refused, as AutoCAD refuses 31.
fn is_standard_lineweight(value: i64) -> bool {
    match i16::try_from(value) {
        Ok(-3..=-1) => true,
        Ok(v @ 0..=211) => codec::types::LineWeight::Value(v).to_dwg_index() < 24,
        _ => false,
    }
}

/// Two finite numbers `x,y` for a point variable (W20-C).
fn parse_point_pair(text: &str) -> Option<(f64, f64)> {
    let mut parts = text.split(',').map(|part| part.trim().parse::<f64>());
    let x = parts.next()?.ok()?;
    let y = parts.next()?.ok()?;
    (parts.next().is_none() && x.is_finite() && y.is_finite()).then_some((x, y))
}

/// A SETVAR variable TYREX keeps in the drawing without acting on it yet (W20-C).
/// The value is stored with the drawing and read back, and the reply says that
/// TYREX does not apply it. `default` is the value an undefined drawing reads.
struct StoredVariable {
    name: &'static str,
    default: &'static str,
    check: fn(&str) -> Result<String, String>,
}

fn stored_integer(text: &str) -> Result<String, String> {
    text.trim()
        .parse::<i64>()
        .map(|value| value.to_string())
        .map_err(|_| "SETVAR: integer value required.".into())
}

fn stored_zero_or_one(text: &str) -> Result<String, String> {
    parse_zero_or_one(text).map(|value| value.to_string())
}

fn stored_text(text: &str) -> Result<String, String> {
    Ok(text.trim().to_string())
}

const STORED_VARIABLES: &[StoredVariable] = &[
    StoredVariable {
        name: "LWDEFAULT",
        default: "25",
        check: |text| match text.trim().parse::<i64>() {
            Ok(value) if is_standard_lineweight(value) => Ok(value.to_string()),
            _ => Err("Cannot set LWDEFAULT to that value.".into()),
        },
    },
    StoredVariable {
        name: "SURFTAB1",
        default: "6",
        check: |text| parse_integer_between(text, 2..=32766).map(|value| value.to_string()),
    },
    StoredVariable { name: "XLOADCTL", default: "2", check: stored_integer },
    StoredVariable { name: "XLOADPATH", default: "", check: stored_text },
    StoredVariable { name: "XREFNOTIFY", default: "1", check: stored_integer },
    StoredVariable { name: "LAYEREVAL", default: "0", check: stored_integer },
    StoredVariable { name: "LAYERNOTIFY", default: "0", check: stored_integer },
    StoredVariable { name: "BLOCKEDITLOCK", default: "0", check: stored_integer },
    StoredVariable { name: "MTJUST", default: "0", check: stored_integer },
    StoredVariable { name: "MTEXTFIXED", default: "0", check: stored_integer },
    StoredVariable { name: "TEXTEVAL", default: "0", check: stored_integer },
    StoredVariable { name: "UCSFOLLOW", default: "0", check: stored_zero_or_one },
];

/// The stored-only variable a name is, if it is one.
fn stored_variable(name: &str) -> Option<&'static StoredVariable> {
    STORED_VARIABLES.iter().find(|variable| variable.name == name)
}

impl OpenCADStudio {
    pub(super) fn dispatch_styleprops(&mut self, cmd: &str, i: usize) -> Option<Task<Message>> {
        match cmd {
            // View / grid variables held by the app rather than the header,
            // typed bare or through SETVAR (#1524, #1618). LASTPOINT is kept per
            // drawing and read and written as a point in the current UCS (IN1-018).
            cmd if matches!(
                cmd.strip_prefix("SETVAR ").unwrap_or(cmd).split_whitespace().next(),
                Some("PERSPECTIVE" | "GRIDMODE" | "GRIDUNIT" | "LASTPOINT" | "SNAPBASE")
            ) =>
            {
                let mut words = cmd.strip_prefix("SETVAR ").unwrap_or(cmd).splitn(2, ' ');
                let name = words.next().unwrap_or_default().to_string();
                let value = words.next().map(str::trim).filter(|v| !v.is_empty());
                let current = match name.as_str() {
                    "PERSPECTIVE" => {
                        let persp = self.tabs[i].scene.camera.borrow().projection
                            == crate::scene::Projection::Perspective;
                        (persp as i32).to_string()
                    }
                    "GRIDMODE" => (self.show_grid as i32).to_string(),
                    "LASTPOINT" => {
                        let p = self.point_context(i).ucs.to_ucs(self.tabs[i].lastpoint);
                        format!("{:.4},{:.4},{:.4}", p.x, p.y, p.z)
                    }
                    // The snap base in the current UCS; the UCS origin until one is set.
                    "SNAPBASE" => match self.snapper.snap_base {
                        Some(world) => {
                            let p = self.point_context(i).ucs.to_ucs(world);
                            format!("{:.4},{:.4}", p.x, p.y)
                        }
                        None => "0.0000,0.0000".to_string(),
                    },
                    _ => format!("{},{}", self.grid_spacing_x, self.grid_spacing_y),
                };
                let Some(value) = value else {
                    self.command_line.push_output(&crate::tf!(
                        "Enter new value for {name} <{current}>:",
                        name = name,
                        current = current
                    ));
                    self.pending_setvar = Some(name);
                    return Some(Task::none());
                };
                match (name.as_str(), value) {
                    ("PERSPECTIVE", "0" | "1") => {
                        return Some(Task::done(Message::SetProjection(value == "0")));
                    }
                    ("GRIDMODE", "0" | "1") => {
                        if (value == "1") != self.show_grid {
                            return Some(Task::done(Message::ToggleGrid));
                        }
                    }
                    ("GRIDUNIT", _) => {
                        let positive = |v: &f64| v.is_finite() && *v > 0.0 && *v <= 1e9;
                        let mut parts = value.split(',').map(|p| p.trim().parse::<f64>());
                        let x = parts.next().and_then(Result::ok).filter(positive);
                        let y = match parts.next() {
                            Some(p) => p.ok().filter(positive),
                            None => x,
                        };
                        let (Some(x), Some(y)) = (x, y) else {
                            self.command_line.push_error(
                                crate::t!("Requires two positive values (x,y) or one for both.")
                                    .as_ref(),
                            );
                            return Some(Task::none());
                        };
                        self.grid_spacing_x = x;
                        self.grid_spacing_y = y;
                        self.sync_vport_display(i);
                        self.persist_settings_if_changed();
                    }
                    ("SNAPBASE", text) => {
                        // An absolute x,y or x,y,z in the current UCS: the snap grid starts
                        // at this point (snap.rs). Refused input leaves the base unchanged.
                        let parsed = crate::app::helpers::parse_coord(text)
                            .filter(|(_, kind)| *kind != crate::app::helpers::CoordKind::Relative)
                            .filter(|(point, _)| point.is_finite() && !text.contains('<'));
                        match parsed {
                            Some((point, _)) => {
                                let world = self.point_context(i).ucs.to_wcs(point);
                                self.snapper.snap_base = Some(world);
                                // The base is saved with the view it belongs to (its *Active VPORT).
                                self.tabs[i].scene.set_active_tile_snap_base(Some(world));
                                self.command_line
                                    .push_output(&format!("SNAPBASE = {:.4},{:.4}", point.x, point.y));
                            }
                            None => self.command_line.push_error(
                                "SETVAR: SNAPBASE needs an absolute point, as x,y or x,y,z.",
                            ),
                        }
                    }
                    ("LASTPOINT", text) => {
                        // An absolute x,y or x,y,z in the current UCS; `@` and polar
                        // forms are not points a variable can hold.
                        let parsed = crate::app::helpers::parse_coord(text)
                            .filter(|(_, kind)| *kind != crate::app::helpers::CoordKind::Relative)
                            .filter(|(point, _)| point.is_finite() && !text.contains('<'));
                        match parsed {
                            Some((point, _)) => {
                                let world = self.point_context(i).ucs.to_wcs(point);
                                self.tabs[i].set_lastpoint(world);
                                self.command_line.push_output(&format!(
                                    "LASTPOINT = {:.4},{:.4},{:.4}",
                                    point.x, point.y, point.z
                                ));
                            }
                            None => self.command_line.push_error(
                                "SETVAR: LASTPOINT needs an absolute point, as x,y or x,y,z.",
                            ),
                        }
                    }
                    _ => self
                        .command_line
                        .push_error(crate::t!("Requires 0 or 1").as_ref()),
                }
                return Some(Task::none());
            }
            // LINEWEIGHT <ByLayer|ByBlock|Default|mm> sets the current lineweight
            // (CELWEIGHT) for new objects; bare LINEWEIGHT reports it (V1-019).
            "LINEWEIGHT" | "LW" => {
                let current = self.tabs[i].scene.document.header.current_line_weight;
                let shown = match current {
                    -1 => "ByLayer".to_string(),
                    -2 => "ByBlock".to_string(),
                    -3 => "Default".to_string(),
                    value => format!("{:.2} mm", f64::from(value) / 100.0),
                };
                self.command_line
                    .push_output(&format!("Current lineweight: {shown}"));
                return Some(Task::none());
            }
            cmd if cmd.starts_with("LINEWEIGHT ") || cmd.starts_with("LW ") => {
                let arg = cmd.split_once(' ').map(|(_, rest)| rest.trim()).unwrap_or("");
                let value: Option<i16> = match arg.to_ascii_uppercase().as_str() {
                    "BYLAYER" => Some(-1),
                    "BYBLOCK" => Some(-2),
                    "DEFAULT" => Some(-3),
                    _ => arg
                        .parse::<f64>()
                        .ok()
                        .filter(|mm| mm.is_finite() && (0.0..=2.11).contains(mm))
                        .map(|mm| (mm * 100.0).round() as i16),
                };
                match value {
                    Some(value) => {
                        self.tabs[i].scene.document.header.current_line_weight = value;
                        self.tabs[i].dirty = true;
                        self.ribbon.active_lineweight = codec::types::LineWeight::from_value(value);
                        self.command_line
                            .push_output(&format!("Lineweight set to {arg}."));
                    }
                    None => self.command_line.push_error(
                        "Usage: LINEWEIGHT <ByLayer|ByBlock|Default|0 to 2.11 mm>",
                    ),
                }
                return Some(Task::none());
            }
            "CETRANSPARENCY" => return self.dispatch_styleprops("SETVAR CETRANSPARENCY", i),
            cmd if cmd.starts_with("CETRANSPARENCY ") => {
                return self.dispatch_styleprops(&format!("SETVAR {cmd}"), i);
            }
            "FRAMES0" => return self.dispatch_styleprops("SETVAR FRAME 0", i),
            "FRAMES1" => return self.dispatch_styleprops("SETVAR FRAME 1", i),
            "FRAMES2" => return self.dispatch_styleprops("SETVAR FRAME 2", i),
            // The mixed state is shown, never chosen.
            "FRAMES3" => return Some(Task::none()),
            "UOSNAP0" => return self.dispatch_styleprops("SETVAR UOSNAP 0", i),
            "UOSNAP1" => return self.dispatch_styleprops("SETVAR UOSNAP 1", i),
            // COLOR <ByLayer|ByBlock|1-255|name> — the colour applied to new
            // objects (CECOLOR). Bare COLOR reports the current value.
            "COLOR" | "COLOUR" | "CECOLOR" | "DDCOLOR" => {
                use crate::command::ValuePromptCommand;
                let c = ValuePromptCommand::new(
                    "COLOR",
                    "COLOR  new object colour  [ByLayer / ByBlock / 1-255 / red / yellow / green / cyan / blue / magenta / white]:",
                );
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            // BYLAYER is an immediate shortcut (sets ByLayer without prompting);
            // the `<name> <value>` forms and the bare-Enter getter route here too.
            cmd if cmd == "BYLAYER"
                || cmd.starts_with("COLOR ")
                || cmd.starts_with("COLOUR ")
                || cmd.starts_with("CECOLOR ")
                || cmd.starts_with("DDCOLOR ") =>
            {
                use codec::types::Color;
                let describe = |c: &Color| match c {
                    Color::ByLayer => "ByLayer".to_string(),
                    Color::ByBlock => "ByBlock".to_string(),
                    Color::Index(n) => crate::tf!("index {n}", n = n).into_owned(),
                    _ => "(custom)".to_string(),
                };
                let arg = if cmd == "BYLAYER" {
                    "BYLAYER".to_string()
                } else {
                    cmd.split_whitespace().nth(1).unwrap_or("").to_uppercase()
                };
                let color = match arg.as_str() {
                    "" => {
                        let c = self.tabs[i].scene.document.header.current_entity_color;
                        self.command_line
                            .push_output(crate::tf!("Current object colour: {}", describe(&c)).as_ref());
                        return Some(Task::none());
                    }
                    "BYLAYER" => Some(Color::ByLayer),
                    "BYBLOCK" => Some(Color::ByBlock),
                    "RED" => Some(Color::Index(1)),
                    "YELLOW" => Some(Color::Index(2)),
                    "GREEN" => Some(Color::Index(3)),
                    "CYAN" => Some(Color::Index(4)),
                    "BLUE" => Some(Color::Index(5)),
                    "MAGENTA" => Some(Color::Index(6)),
                    "WHITE" => Some(Color::Index(7)),
                    n => match chprop_colour(n) {
                        Some(colour) => Some(colour),
                        None => {
                            if let Ok(number) = n.parse::<i64>() {
                                self.command_line.push_error(
                                    crate::tf!(
                                        "COLOR: colour {number} is outside 1 to 255.",
                                        number = number
                                    )
                                    .as_ref(),
                                );
                                return Some(Task::none());
                            }
                            None
                        }
                    },
                };
                match color {
                    Some(c) => {
                        self.tabs[i].scene.document.header.current_entity_color = c;
                        self.ribbon.active_color = c;
                        self.tabs[i].dirty = true;
                        self.command_line
                            .push_output(crate::tf!("Object colour set to {}.", describe(&c)).as_ref());
                    }
                    None => {
                        self.command_line.push_error(
                            crate::t!("Usage: COLOR <ByLayer|ByBlock|1-255|red|yellow|green|cyan|blue|magenta|white>").as_ref(),
                        );
                    }
                }
            }

            // ── LINETYPE management ───────────────────────────────────────
            "LINETYPE" | "LT" => {
                use crate::command::KeywordCommand;
                // The SET name is typed in full, spaces kept; an unloaded name is
                // refused by name and the prompt stays up.
                let linetypes: Vec<String> = self.tabs[i]
                    .scene
                    .document
                    .line_types
                    .iter()
                    .map(|lt| lt.name.clone())
                    .collect();
                let c = KeywordCommand::new(
                    "LINETYPE",
                    "LINETYPE  [List / Set / Load]:",
                    vec![
                        ("List", "LIST", None),
                        ("Load", "LOAD", None),
                        ("Set", "SET", Some("LINETYPE SET  linetype name (ByLayer / ByBlock / …):")),
                    ],
                )
                .with_value_check(move |typed: &str| {
                    if typed.eq_ignore_ascii_case("BYLAYER") {
                        return Ok("ByLayer".to_string());
                    }
                    if typed.eq_ignore_ascii_case("BYBLOCK") {
                        return Ok("ByBlock".to_string());
                    }
                    linetypes
                        .iter()
                        .find(|name| name.eq_ignore_ascii_case(typed))
                        .cloned()
                        .ok_or_else(|| {
                            crate::tf!(
                                "LINETYPE: \"{name}\" is not loaded. Use LINETYPE LIST to see available linetypes.",
                                name = typed
                            )
                            .into_owned()
                        })
                });
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            cmd if cmd.starts_with("LINETYPE ") || cmd.starts_with("LT ") => {
                let raw_rest = cmd.split_once(' ').map(|(_, r)| r.trim()).unwrap_or("");
                let parts: Vec<&str> = raw_rest.split_whitespace().collect();
                let sub = parts.get(0).map(|s| s.to_uppercase()).unwrap_or_default();
                match sub.as_str() {
                    // Load the definitions of a `.lin` file (#1588).
                    "LOAD" | "L" => {
                        return Some(Task::perform(
                            crate::io::pick_linetype_file(),
                            Message::LinetypeLoaded,
                        ));
                    }
                    "" | "LIST" | "?" => {
                        let ltypes: Vec<String> = self.tabs[i]
                            .scene
                            .document
                            .line_types
                            .iter()
                            .map(|lt| format!("{} ({})", lt.name, lt.description))
                            .collect();
                        if ltypes.is_empty() {
                            self.command_line.push_output(crate::t!("No linetypes defined.").as_ref());
                        } else {
                            self.command_line
                                .push_output(crate::tf!("Linetypes: {}", ltypes.join(", ")).as_ref());
                        }
                    }
                    // Set the current linetype applied to newly drawn entities.
                    "SET" | "CURRENT" | "S" => {
                        // The name is the rest of the line, so a name with spaces is one name.
                        let name = raw_rest
                            .split_once(char::is_whitespace)
                            .map(|(_, rest)| rest.trim())
                            .unwrap_or("");
                        if name.is_empty() {
                            self.command_line
                                .push_info(crate::t!("Usage: LINETYPE SET <name | ByLayer | ByBlock>").as_ref());
                        } else {
                            let canon = if name.eq_ignore_ascii_case("BYLAYER") {
                                Some(("ByLayer".to_string(), codec::types::Handle::NULL))
                            } else if name.eq_ignore_ascii_case("BYBLOCK") {
                                Some(("ByBlock".to_string(), codec::types::Handle::NULL))
                            } else {
                                self.tabs[i]
                                    .scene
                                    .document
                                    .line_types
                                    .iter()
                                    .find(|lt| lt.name.eq_ignore_ascii_case(name))
                                    .map(|lt| (lt.name.clone(), lt.handle))
                            };
                            match canon {
                                Some((nm, handle)) => {
                                    let h = &mut self.tabs[i].scene.document.header;
                                    h.current_linetype_name = nm.clone();
                                    h.current_linetype_handle = handle;
                                    self.tabs[i].dirty = true;
                                    self.command_line.push_output(
                                        crate::tf!("Current linetype set to {nm}.", nm = nm)
                                            .as_ref(),
                                    );
                                }
                                None => {
                                    self.command_line.push_error(crate::tf!(
                                        "LINETYPE: \"{name}\" is not loaded. Use LINETYPE LIST to see available linetypes.", name = name
                                    ).as_ref());
                                }
                            }
                        }
                    }
                    _ => {
                        self.command_line
                            .push_info(crate::t!("Usage: LINETYPE LIST | SET <name>").as_ref());
                    }
                }
            }

            // ── PURGE unused definitions ──────────────────────────────────
            // Bare PURGE asks for the type, names and verification as -PURGE
            // does; a typed `PURGE <type> <names>` (also the command the prompts
            // dispatch) runs its purge directly.
            "PURGE" => {
                use crate::modules::manage::purge;
                let current = purge::Current::of(
                    &self.tabs[i].scene.document,
                    &self.tabs[i].active_layer,
                );
                let cmd = purge::PurgeCommand::new(purge::unused_by_kind(
                    &self.tabs[i].scene.document,
                    &current,
                ));
                // TYREX never purges nested items, and All leaves orphaned data alone
                // as AutoCAD does, so both options read Off.
                self.command_line
                    .push_info("Nested items = Off    Orphaned data = Off");
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }
            cmd if cmd.starts_with("PURGE ") => {
                use crate::modules::manage::purge;
                let rest = cmd["PURGE ".len()..].trim();
                let (code, names) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
                let Some(request) = purge::Request::parse(code, names) else {
                    self.command_line.push_error(
                        crate::tf!(
                            "PURGE: unknown type \"{code}\" — use All, Blocks, Dimstyles, LAyers, LTypes, MUltileaderstyles, Mlinestyles, textSTyles, Tablestyles, Regapps, Zero-length or Empty.", code = code
                        )
                        .as_ref(),
                    );
                    return Some(Task::none());
                };
                let current = purge::Current::of(
                    &self.tabs[i].scene.document,
                    &self.tabs[i].active_layer,
                );
                // The undo step is taken only when the purge will remove something.
                if purge::has_work(&self.tabs[i].scene.document, &request, &current) {
                    self.push_undo_snapshot(i, "PURGE");
                }
                let report = purge::apply(&mut self.tabs[i].scene, &request, &current);
                if report.changed() {
                    self.tabs[i].dirty = true;
                    // Rebuild the layer/style/linetype panel + ribbon caches so
                    // the removed definitions disappear from the UI immediately.
                    self.refresh_layer_panel();
                    self.command_line.push_output(&report.summary());
                } else if report.refused.is_empty() {
                    self.command_line
                        .push_output(crate::t!("PURGE: nothing to purge.").as_ref());
                }
                for name in &report.refused {
                    self.command_line.push_error(
                        crate::tf!("PURGE: \"{name}\" is in use or not found.", name = name)
                            .as_ref(),
                    );
                }
            }

            // ── CHPROP — change entity properties from command line ───────
            "CHPROP" => {
                use crate::command::SelectThenKeywordCommand;
                let has_sel = !self.tabs[i].scene.selected_entities().is_empty();
                let c = SelectThenKeywordCommand::new(
                    "CHPROP",
                    "CHPROP  property  [Layer / Color / Linetype / LtScale / Transparency]:",
                    vec![
                        ("Layer", "LAYER", Some("CHPROP  new layer name:")),
                        ("Color", "COLOR", Some("CHPROP  new colour (name / 1-255 / ByLayer):")),
                        ("Linetype", "LINETYPE", Some("CHPROP  new linetype name:")),
                        ("LtScale", "LTSCALE", Some("CHPROP  new linetype scale:")),
                        ("Transparency", "TRANSPARENCY", Some("CHPROP  transparency 0-90:")),
                    ],
                    has_sel,
                );
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            cmd if cmd.starts_with("CHPROP ") => {
                // Usage: CHPROP <property> <value>
                // Applies to currently selected entities.
                // Properties: LAYER, COLOR, LINETYPE, LTSCALE
                let parts: Vec<&str> = cmd.split_whitespace().collect();
                let prop = parts.get(1).map(|s| s.to_uppercase()).unwrap_or_default();
                let value = parts.get(2).map(|s| s.trim()).unwrap_or("").to_string();

                if prop.is_empty() {
                    self.command_line.push_info(
                        crate::t!("Usage: CHPROP <prop> <val>  (props: LAYER COLOR LINETYPE LTSCALE)").as_ref(),
                    );
                } else {
                    let mut handles: Vec<_> = self.tabs[i]
                        .scene
                        .selected_entities()
                        .into_iter()
                        .map(|(h, _)| h)
                        .collect();
                    if handles.is_empty() {
                        self.command_line
                            .push_error(crate::t!("CHPROP: no entities selected.").as_ref());
                    } else {
                        // The value is checked and written as CHANGE's Properties does
                        // (W20-C), so one property means one setter. Nothing changes, and
                        // no undo step is taken, unless the value is accepted. The value is
                        // checked before locked-layer objects are dropped, so an invalid
                        // value is refused whatever the layers hold.
                        let known = matches!(
                            prop.as_str(),
                            "LAYER" | "LINETYPE" | "LT" | "LTSCALE" | "COLOR" | "TRANSPARENCY"
                        );
                        if !known {
                            self.command_line.push_error(crate::tf!(
                                "CHPROP: unknown property '{}'. Use: LAYER COLOR LINETYPE LTSCALE TRANSPARENCY", prop
                            ).as_ref());
                        } else {
                            let tables = NameTables::of(&self.tabs[i].scene.document);
                            match style_property_edit(&tables, "CHPROP", &prop, &value) {
                                Err(message) => self.command_line.push_error(message.as_str()),
                                Ok(edit) => {
                                    // Locked objects are dropped here, and the skip is reported.
                                    self.retain_unlocked_targets(i, &mut handles);
                                    if !handles.is_empty() {
                                        let mut changed = 0usize;
                                        self.apply_property_op(
                                            i,
                                            "CHPROP",
                                            &handles,
                                            |app, handle| {
                                                if let Some(entity) = app.tabs[i]
                                                    .scene
                                                    .document
                                                    .get_entity_mut(handle)
                                                {
                                                    apply_property_edit(entity, &edit);
                                                    changed += 1;
                                                }
                                            },
                                        );
                                        // Colour / linetype / ltscale / transparency /
                                        // layer are baked into the cached wire geometry —
                                        // re-tessellate the changed entities so they
                                        // repaint immediately (issue #231 class).
                                        self.command_line.push_output(
                                            crate::tf!(
                                                "CHPROP: {} entity/entities updated.",
                                                changed
                                            )
                                            .as_ref(),
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // ── CHANGE — the change point, text or circle radius, or Properties (W20-C PA1-001) ──
            // The selection is gathered first when none is set; a set already
            // picked starts at the change point. Locked objects are left out.
            "CHANGE" => {
                use crate::command::{CadCommand, SelectionEntity};
                use crate::modules::draw::modify::change::ChangeCommand;
                let ortho = self.tabs[i].scene.document.header.ortho_mode;
                let mut c = ChangeCommand::new(
                    NameTables::of(&self.tabs[i].scene.document),
                    ortho,
                    self.tabs[i].lastpoint,
                );
                let mut handles: Vec<codec::Handle> = self.tabs[i]
                    .scene
                    .selected_entities()
                    .into_iter()
                    .map(|(h, _)| h)
                    .collect();
                self.retain_unlocked_targets(i, &mut handles);
                let entities: Vec<SelectionEntity> = handles
                    .iter()
                    .filter_map(|handle| {
                        self.tabs[i].scene.document.get_entity(*handle).cloned().map(|entity| SelectionEntity {
                            handle: *handle,
                            entity,
                            surface_area: None,
                        })
                    })
                    .collect();
                if !entities.is_empty() {
                    c.inject_selection_entities(entities);
                    c.begin_with_selection();
                }
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }

            // ── SETBYLAYER — clear color/linetype/lineweight overrides ────
            // Resets the selected entities' direct property overrides back to
            // ByLayer so they follow their layer again.
            "SETBYLAYERMODE" => {
                let command = crate::modules::draw::modify::setbylayer::ModeCommand;
                self.command_line.push_info(&command.prompt());
                self.tabs[i].active_cmd = Some(Box::new(command));
            }
            value if value.starts_with("SETBYLAYERMODE ") => {
                if let Ok(mode) = value.trim_start_matches("SETBYLAYERMODE ").trim().parse::<u8>() {
                    crate::modules::draw::modify::setbylayer::set_mode(mode);
                } else { self.command_line.push_error("SETBYLAYERMODE requires an integer from 0 to 255."); }
            }
            "SETBYLAYER" | "-SETBYLAYER" => {
                let command = crate::modules::draw::modify::setbylayer::SetByLayerCommand::new(
                    self.tabs[i].scene.selected.iter().copied().collect(),
                );
                self.command_line.push_info(&command.prompt());
                self.tabs[i].active_cmd = Some(Box::new(command));
            }
            cmd if cmd.starts_with("SETBYLAYER_APPLY ") => {
                let flags: Vec<_> = cmd.split_whitespace().skip(1).collect();
                if flags.len() != 2 || flags.iter().any(|flag| !matches!(*flag, "0" | "1")) {
                    return Some(Task::none());
                }
                let mask = crate::modules::draw::modify::setbylayer::mode();
                let change_byblock = flags[0] == "1";
                let include_blocks = flags[1] == "1";
                let mut handles: Vec<_> = self.tabs[i]
                    .scene
                    .selected_entities()
                    .into_iter()
                    .map(|(h, _)| h)
                    .collect();
                let nothing_selected = handles.is_empty();
                // Locked-layer objects, top level and inside blocks, are left out and counted once.
                let mut skipped = handles
                    .iter()
                    .filter(|handle| self.tabs[i].scene.is_layer_locked(**handle))
                    .count();
                handles.retain(|handle| !self.tabs[i].scene.is_layer_locked(*handle));
                if include_blocks {
                    let mut visited: std::collections::HashSet<_> = handles.iter().copied().collect();
                    let mut index = 0;
                    while index < handles.len() {
                        let children = match self.tabs[i].scene.document.get_entity(handles[index]) {
                            Some(codec::EntityType::Insert(insert)) => self.tabs[i].scene.document
                                .block_records.get(&insert.block_name)
                                .map(|block| block.entity_handles.clone()).unwrap_or_default(),
                            _ => Vec::new(),
                        };
                        for child in children {
                            if visited.insert(child) {
                                if self.tabs[i].scene.is_layer_locked(child) {
                                    skipped += 1;
                                } else {
                                    handles.push(child);
                                }
                            }
                        }
                        index += 1;
                    }
                }
                self.report_locked_layer_skips(skipped);
                if nothing_selected {
                    self.command_line
                        .push_error(crate::t!("SETBYLAYER: select entities first.").as_ref());
                } else if handles.is_empty() {
                    // Every selected object is on a locked layer; the skip is reported.
                } else {
                    let has_changes = handles.iter().any(|handle| {
                        self.tabs[i].scene.document.get_entity(*handle).is_some_and(|entity| {
                            let mut common = entity.common().clone();
                            crate::modules::draw::modify::setbylayer::apply_mask(
                                &mut common, mask, change_byblock,
                            )
                        })
                    });
                    if !has_changes {
                        self.command_line.push_output(
                            crate::t!("SETBYLAYER: no properties required changes.").as_ref(),
                        );
                        return Some(Task::none());
                    }
                    self.push_undo_snapshot(i, "SETBYLAYER");
                    let mut changed = Vec::new();
                    for handle in &handles {
                        if let Some(entity) = self.tabs[i].scene.document.get_entity_mut(*handle) {
                            if crate::modules::draw::modify::setbylayer::apply_mask(
                                entity.common_mut(), mask, change_byblock,
                            ) {
                                changed.push(*handle);
                            }
                        }
                    }
                    self.tabs[i].dirty = true;
                    let changes: Vec<_> = changed
                        .iter()
                        .copied()
                        .map(|handle| (handle, crate::scene::ChangeKind::Modified))
                        .collect();
                    self.tabs[i].scene.bump_entities(&changes);
                    self.refresh_properties();
                    self.command_line.push_output(crate::tf!(
                        "SETBYLAYER: reset {} entity/entities to ByLayer.",
                        changed.len()
                    ).as_ref());
                }
            }

            // OVERKILL gathers objects, exposes cleanup settings, then applies one undo group.
            "OVERKILL" | "-OVERKILL" => {
                let handles=self.tabs[i].scene.selected_entities().iter().map(|(h,_)|*h).collect();
                let command=crate::modules::draw::modify::overkill::OverkillCommand::new(handles);
                self.command_line.push_info(&command.prompt());
                self.tabs[i].active_cmd=Some(Box::new(command));
            }
            value if value.starts_with("OVERKILL_APPLY ") => {
                use crate::modules::draw::modify::overkill::{normalized,optimize};
                let values:Vec<_>=value.split_whitespace().skip(1).collect();
                if values.len()!=6 { return Some(self.finish_dispatch(cmd)); }
                let tolerance=values[0].parse::<f64>().unwrap_or(1e-6);
                let ignore=values[1].parse::<u16>().unwrap_or(0);
                let optimize_plines=values[2]=="1";
                let overlap=values[3]=="1";
                let end_to_end=values[4]=="1";
                let preserve_associative=values[5]=="1";
                let locked_selected=self.tabs[i].scene.selected_entities().iter()
                    .filter(|(h,_)|self.tabs[i].scene.is_layer_locked(*h)).count();
                self.report_locked_layer_skips(locked_selected);
                let mut candidates:Vec<_>=self.tabs[i].scene.selected_entities().into_iter()
                    .filter(|(h,e)|!self.tabs[i].scene.is_layer_locked(*h)
                        && (!preserve_associative||e.common().reactors.is_empty()))
                    .map(|(h,e)|(h,e.clone())).collect();
                candidates.sort_by_key(|(h,_)|h.value());
                let mut changed=std::collections::HashSet::new();
                if optimize_plines { for (h,e) in &mut candidates {
                    let before=e.clone(); optimize(e,tolerance); if *e!=before {changed.insert(*h);}
                } }
                let mut removed=std::collections::HashSet::new();
                // Each object's normalized form is made once and kept in step with its
                // geometry; a pair is compared only within its merge group, so pairs that
                // cannot merge are never tested.
                let mut keys:Vec<_>=candidates.iter().map(|(_,e)|normalized(e,ignore)).collect();
                let (group_of,members)=crate::modules::draw::modify::overkill::merge_groups(&keys);
                // Iterate to a fixed point: a bridge can join two previously disjoint intervals.
                loop {
                    let mut progress=false;
                    for a in 0..candidates.len() {
                        if removed.contains(&candidates[a].0) {continue;}
                        let group=&members[group_of[a]];
                        for &b in &group[group.partition_point(|&m|m<=a)..] {
                            if removed.contains(&candidates[b].0) {continue;}
                            #[cfg(test)]
                            crate::modules::draw::modify::overkill::PAIR_CHECKS.with(|count|count.set(count.get()+1));
                            let (left,right)=(&keys[a],&keys[b]);
                            if left==right {
                                removed.insert(candidates[b].0);progress=true;continue;
                            }
                            if overlap {
                                let contained = |circle: &codec::entities::Circle, arc: &codec::entities::Arc| {
                                    circle.common == arc.common && circle.thickness == arc.thickness
                                        && kernel::space::arc_union::circle_contains_arc(
                                            [circle.center.x,circle.center.y,circle.center.z],
                                            [circle.normal.x,circle.normal.y,circle.normal.z],circle.radius,
                                            kernel::space::arc_union::CircularArc { center:[arc.center.x,arc.center.y,arc.center.z],
                                                normal:[arc.normal.x,arc.normal.y,arc.normal.z],radius:arc.radius,start:arc.start_angle,end:arc.end_angle })
                                };
                                match (&left,&right) {
                                    (codec::EntityType::Circle(circle),codec::EntityType::Arc(arc)) if contained(circle,arc) => {
                                        removed.insert(candidates[b].0);progress=true;continue;
                                    }
                                    (codec::EntityType::Arc(arc),codec::EntityType::Circle(circle)) if contained(circle,arc) => {
                                        removed.insert(candidates[a].0);progress=true;break;
                                    }
                                    _ => {},
                                }
                            }
                            if let (codec::EntityType::Arc(l),codec::EntityType::Arc(r))=(&left,&right) {
                                use kernel::space::arc_union::{CircularArc,ArcUnionKind,circular_arc_union};
                                if l.common!=r.common || l.thickness!=r.thickness {continue;}
                                let arc=|v:&codec::entities::Arc|CircularArc{center:[v.center.x,v.center.y,v.center.z],normal:[v.normal.x,v.normal.y,v.normal.z],radius:v.radius,start:v.start_angle,end:v.end_angle};
                                let Some(union)=circular_arc_union(arc(l),arc(r),tolerance) else {continue;};
                                let allowed=match union.kind {ArcUnionKind::Duplicate=>true,ArcUnionKind::Overlap=>overlap,ArcUnionKind::EndToEnd=>end_to_end};
                                if !allowed {continue;}
                                if let codec::EntityType::Arc(source)=&candidates[a].1 {
                                    let replacement=if union.full_circle {
                                        let mut circle=codec::entities::Circle::new();
                                        circle.common=source.common.clone();circle.center=source.center.clone();circle.normal=source.normal.clone();circle.radius=source.radius;circle.thickness=source.thickness;
                                        codec::EntityType::Circle(circle)
                                    } else {
                                        let mut arc=source.clone();arc.start_angle=union.start;arc.end_angle=union.end;codec::EntityType::Arc(arc)
                                    };
                                    candidates[a].1=replacement;
                                    keys[a]=normalized(&candidates[a].1,ignore);
                                }
                                changed.insert(candidates[a].0);removed.insert(candidates[b].0);progress=true;
                                continue;
                            }
                            let (codec::EntityType::Line(l),codec::EntityType::Line(r))=(&left,&right)
                                else {continue;};
                            if l.common!=r.common||l.thickness!=r.thickness||l.normal!=r.normal {continue;}
                            let point=|p:codec::types::Vector3|[p.x,p.y,p.z];
                            let Some(union)=kernel::space::line_union(
                                [point(l.start),point(l.end)],[point(r.start),point(r.end)],tolerance)
                                else {continue;};
                            let allowed=match union.kind {
                                kernel::space::LineUnionKind::Duplicate=>true,
                                kernel::space::LineUnionKind::Overlap=>overlap,
                                kernel::space::LineUnionKind::EndToEnd=>end_to_end,
                            };
                            if !allowed {continue;}
                            if let codec::EntityType::Line(line)=&mut candidates[a].1 {
                                line.start=codec::types::Vector3::new(union.start[0],union.start[1],union.start[2]);
                                line.end=codec::types::Vector3::new(union.end[0],union.end[1],union.end[2]);
                            }
                            keys[a]=normalized(&candidates[a].1,ignore);
                            changed.insert(candidates[a].0);removed.insert(candidates[b].0);progress=true;
                        }
                    }
                    if !progress {break;}
                }
                if !changed.is_empty()||!removed.is_empty() {
                    self.push_undo_snapshot(i,"OVERKILL");
                    let updates:Vec<_>=candidates.into_iter().filter(|(h,_)|changed.contains(h)&&!removed.contains(h)).collect();
                    let updated_count = updates.len();
                    let mut changes = Vec::new();
                    for (handle, entity) in updates {
                        if let Some(target) = self.tabs[i].scene.document.get_entity_mut(handle) {
                            *target = entity;
                            changes.push((handle, crate::scene::ChangeKind::Modified));
                        }
                    }
                    self.tabs[i].scene.bump_entities(&changes);
                    let mut handles:Vec<_>=removed.iter().copied().collect();
                    handles.sort_by_key(|handle| handle.value());
                    self.tabs[i].scene.erase_entities(&handles);
                    self.tabs[i].dirty=true;self.refresh_properties();
                    self.command_line.push_output(&format!("OVERKILL: removed {} objects; updated {} objects.",removed.len(),updated_count));
                } else {
                    self.command_line.push_output("OVERKILL: no objects required changes.");
                }
            }
            // ── PICKADD / PICKDRAG — selection UX (#226, app settings) ───
            // Bare form reports; `<name> 0|1` sets and persists. Defaults keep
            // today's behaviour (PICKADD 1, PICKDRAG 0).
            "PICKADD" | "PICKDRAG" => {
                use crate::command::ValuePromptCommand;
                let (name, prompt) = if cmd == "PICKADD" {
                    ("PICKADD", "PICKADD  1 = click adds to selection (default), 0 = click replaces  <Enter reports>:")
                } else {
                    ("PICKDRAG", "PICKDRAG  0 = press-drag lassoes (default), 1 = press-drag draws a rectangle  <Enter reports>:")
                };
                let c = ValuePromptCommand::new(name, prompt);
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            cmd if cmd.starts_with("PICKADD ") || cmd.starts_with("PICKDRAG ") => {
                let is_add = cmd.starts_with("PICKADD");
                let arg = cmd.splitn(2, ' ').nth(1).unwrap_or("").trim();
                if arg.is_empty() {
                    let v = if is_add {
                        u8::from(self.pick_add)
                    } else {
                        u8::from(self.pick_drag_rect)
                    };
                    self.command_line.push_output(
                        crate::tf!(
                            "{} = {v}",
                            if is_add { "PICKADD" } else { "PICKDRAG" }; v = v
                        )
                        .as_ref(),
                    );
                } else {
                    match arg {
                        "0" | "1" => {
                            let on = arg == "1";
                            if is_add {
                                self.pick_add = on;
                                self.command_line.push_output(crate::tf!(
                                    "PICKADD = {} ({})",
                                    arg,
                                    if on {
                                        "click adds to selection"
                                    } else {
                                        "click replaces selection, Shift toggles"
                                    }
                                ).as_ref());
                            } else {
                                self.pick_drag_rect = on;
                                self.command_line.push_output(crate::tf!(
                                    "PICKDRAG = {} ({})",
                                    arg,
                                    if on {
                                        "press-drag draws a rectangle"
                                    } else {
                                        "press-drag lassoes"
                                    }
                                ).as_ref());
                            }
                            self.persist_settings_if_changed();
                        }
                        _ => self.command_line.push_error(crate::tf!(
                            "{}: expected 0 or 1.",
                            if is_add { "PICKADD" } else { "PICKDRAG" }
                        ).as_ref()),
                    }
                }
            }

            // ── COMMANDLINEFADETIME — command-line history fade time ───
            // How long history lines stay visible above the command window,
            // in ms (0–60000, default 3000). Bare form prompts for a value
            // (Enter reports current); 0 hides transient overlay lines.
            "COMMANDLINEFADETIME" => {
                use crate::command::ValuePromptCommand;
                let c = ValuePromptCommand::new(
                    "COMMANDLINEFADETIME",
                    "COMMANDLINEFADETIME  overlay fade time in ms (0-60000, 0 = hide)  <Enter reports>:",
                );
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }

            // ── SETVAR — read / write system variables ───────────────────
            // SETVAR <name>          → report the value
            // SETVAR <name> <value>  → set it
            // SETVAR ?               → list supported variables
            // Numeric / boolean variables are settable; current-layer/linetype/
            // style names are read-only here (use their own commands to change
            // them, which validate the name).
            // System variables typeable directly (e.g. `MIRRTEXT 1`) as well as
            // through SETVAR. (LTSCALE/PDMODE/PDSIZE have their own commands.)
            cmd if matches!(
                cmd.split_whitespace().next().unwrap_or(""),
                "MIRRTEXT"
                    | "ZOOMWHEEL"
                    | "ZOOMFACTOR"
                    | "SHORTCUTMENU"
                    | "SHORTCUTMENUDURATION"
                    | "CURSORSIZE"
                    | "PICKBOX"
                    | "ARRAYASSOCIATIVITY"
                    | "PICKFIRST"
                    | "PICKAUTO"
                    | "SELECTSIMILARMODE"
                    | "APERTURE"
                    | "OSNAPZ"
                    | "OSNAPCOORD"
                    | "AUTOSNAP"
                    | "TRACKPATH"
                    | "OSNAPANGLE"
                    | "POLARMODE"
                    | "POLARADDANG"
                    | "CURSORTYPE"
                    | "SNAPANG"
                    | "TEXTFILL"
                    | "CLIPROMPTLINES"
                    | "COMMANDLINEFADETIME"
                    | "ATTREQ"
                    | "ATTDIA"
                    | "DIMASSOC"
                    | "ANGBASE"
                    | "ANGDIR"
                    | "REGENMODE"
                    | "BLIPMODE"
                    | "SPLFRAME"
                    | "DELOBJ"
                    | "OFFSETGAPTYPE"
                    | "SOLIDHIST"
                    | "SHOWHIST"
                    | "PLINEGEN"
                    | "PSLTSCALE"
                    | "MSLTSCALE"
                    | "DISPSILH"
                    | "WORLDVIEW"
                    | "LIMCHECK"
                    | "DRAGMODE"
                    | "LUNITS"
                    | "LUPREC"
                    | "AUNITS"
                    | "AUPREC"
                    | "THICKNESS"
                    | "ELEVATION"
                    | "INSUNITS"
                    | "SPLINETYPE"
                    | "ISOLINES"
                    | "DIMASO"
                    | "DIMSHO"
                    | "QTEXTMODE"
                    | "PLIMCHECK"
                    | "VISRETAIN"
                    | "USRTIMER"
                    | "ATTMODE"
                    | "COORDS"
                    | "OSMODE"
                    | "PICKSTYLE"
                    | "SPLINESEGS"
                    | "SURFU"
                    | "SURFV"
                    | "SURFTYPE"
                    | "SHADEDGE"
                    | "MAXACTVP"
                    | "CMLJUST"
                    | "CMLSCALE"
                    | "CMLSTYLE"
                    | "TEXTQLTY"
                    | "SORTENTS"
                    | "FRAME"
                    | "IMAGEFRAME"
                    | "PDFFRAME"
                    | "DWFFRAME"
                    | "DGNFRAME"
                    | "PDFOSNAP"
                    | "DWFOSNAP"
                    | "DGNOSNAP"
                    | "UOSNAP"
                    | "FIELDDISPLAY"
                    | "PDFIMPORTMODE"
                    | "PDFIMPORTFILTER"
                    | "PDFIMPORTLAYERS"
                    | "PDFIMPORTIMAGEPATH"
                    | "XDWGFADECTL"
                    | "POINTCLOUDCLIPFRAME"
                    | "POINTCLOUDDENSITY"
                    | "POINTCLOUDPOINTSIZE"
                    | "POINTCLOUDLOCK"
                    | "POINTCLOUDAUTOUPDATE"
                    | "POINTCLOUDBOUNDARY"
                    | "POINTCLOUDRTDENSITY"
                    | "POINTCLOUDLOD"
                    | "POINTCLOUDPOINTMAX"
                    | "POINTCLOUDVISRETAIN"
                    | "POINTCLOUDSHADING"
                    | "POINTCLOUDCACHESIZE"
                    | "POINTCLOUD2DVSDISPLAY"
                    | "POINTCLOUDLIGHTING"
                    | "POINTCLOUDLIGHTSOURCE"
                    | "POINTCLOUDPOINTMAXLEGACY"
                    | "XCLIPFRAME"
                    | "WIPEOUTFRAME"
                    | "HALOGAP"
                    | "TRACEWID"
                    | "SKETCHINC"
                    | "SKPOLY"
                    | "SKTOLERANCE"
                    | "DONUTID"
                    | "DONUTOD"
                    | "CENTEREXE"
                    | "CENTERLAYER"
                    | "CENTERLTYPE"
                    | "CENTERLTSCALE"
                    | "CENTERLTYPEFILE"
                    | "CENTERCROSSSIZE"
                    | "CENTERCROSSGAP"
                    | "CENTERMARKEXE"
                    | "DIMCONTINUEMODE"
                    | "COLORTHEME"
                    | "SELECTIONAREA"
                    | "SELECTIONAREAOPACITY"
                    | "SELECTIONEFFECT"
                    | "SELECTIONEFFECTCOLOR"
                    | "WINDOWSAREACOLOR"
                    | "WINDOWAREACOLOR"
                    | "CROSSINGAREACOLOR"
                    | "SELECTIONPREVIEW"
                    | "GRIPSIZE"
                    | "GRIPCOLOR"
                    | "GRIPHOT"
                    | "GRIPHOVER"
                    | "GRIPOBJLIMIT"
                    | "GROUPDISPLAYMODE"
                    | "CONSTRAINTSOLVEMODE"
                    | "CONSTRAINTINFER"
                    | "CONSTRAINTBARDISPLAY"
                    | "CONSTRAINTBARMODE"
                    | "CONSTRAINTNAMEFORMAT"
                    | "DYNCONSTRAINTDISPLAY"
                    | "CCONSTRAINTFORM"
                    | "DYNMODE"
            ) =>
            {
                return self.dispatch_styleprops(&format!("SETVAR {cmd}"), i);
            }

            "SETVAR" => {
                use crate::command::TwoValuePromptCommand;
                let c = TwoValuePromptCommand::new(
                    "SETVAR",
                    "SETVAR  variable name:",
                    "SETVAR  new value (blank to read):",
                );
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            // `SETVAR_WORD NAME` is a variable name typed alone at the Command
            // prompt (CD1-024): the same reads and checks as `SETVAR NAME`, but
            // a name that is no variable returns None, so the caller reports it
            // as an unknown command.
            cmd if cmd.starts_with("SETVAR ") || cmd.starts_with("SETVAR_WORD ") => {
                let word_mode = cmd.starts_with("SETVAR_WORD ");
                let rest = cmd
                    .strip_prefix("SETVAR_WORD")
                    .or_else(|| cmd.strip_prefix("SETVAR"))
                    .unwrap_or("")
                    .trim();
                let mut it = rest.splitn(2, char::is_whitespace);
                let name = it.next().unwrap_or("").to_uppercase();
                let value = it.next().map(|s| s.trim().to_string());
                if name.is_empty() || name == "?" {
                    self.command_line.push_info(&super::plotvars::setvar_listing());
                    self.command_line.push_info(&super::fontvars::setvar_listing());
                    self.command_line.push_info(&super::blockvars::setvar_listing());
                    self.command_line.push_info(
                        crate::t!("SETVAR: CETRANSPARENCY LTSCALE CELTSCALE PDMODE PDSIZE TEXTSIZE ORTHOMODE FILLMODE MIRRTEXT FRAME IMAGEFRAME PDFFRAME WIPEOUTFRAME XCLIPFRAME POINTCLOUDCLIPFRAME ZOOMWHEEL ZOOMFACTOR SHORTCUTMENU SHORTCUTMENUDURATION CURSORSIZE PICKBOX PICKFIRST SELECTSIMILARMODE CURSORTYPE SNAPANG TEXTFILL CLIPROMPTLINES COMMANDLINEFADETIME ATTREQ ATTDIA DIMASSOC DIMCONTINUEMODE CONSTRAINTSOLVEMODE CONSTRAINTINFER CONSTRAINTBARDISPLAY CONSTRAINTBARMODE CONSTRAINTNAMEFORMAT DYNCONSTRAINTDISPLAY DYNMODE ANGBASE ANGDIR SKETCHINC SKPOLY SKTOLERANCE FILLETRAD CHAMFERA CHAMFERB CHAMFERC CHAMFERD DONUTID DONUTOD CENTEREXE CENTERLAYER CENTERLTYPE CENTERLTSCALE CENTERLTYPEFILE CENTERCROSSSIZE CENTERCROSSGAP CENTERMARKEXE COLORTHEME SELECTIONAREA SELECTIONAREAOPACITY SELECTIONEFFECT SELECTIONEFFECTCOLOR WINDOWSAREACOLOR CROSSINGAREACOLOR SELECTIONPREVIEW GRIPSIZE GRIPCOLOR GRIPHOT GRIPHOVER GRIPOBJLIMIT ANNOAUTOSCALE SELECTIONANNODISPLAY CELWEIGHT | CLAYER CELTYPE TEXTSTYLE (read-only)").as_ref(),
                    );
                } else {
                    // Point cloud settings, kept with the drawing.
                    if let Some(setting) = crate::scene::model::point_cloud::setting(&name) {
                        let document = &self.tabs[i].scene.document;
                        let current = crate::scene::model::point_cloud::setting_value(document, setting);
                        match value.as_deref().map(|value| setting.check(value)) {
                            Some(Ok(new)) => {
                                if new != current {
                                    crate::io::set_drawing_variable(
                                        &mut self.tabs[i].scene.document,
                                        setting.name,
                                        &new.to_string(),
                                    );
                                    self.tabs[i].scene.bump_geometry();
                                    self.tabs[i].dirty = true;
                                }
                            }
                            // Refused: say why, and ask again unless the value ends it.
                            Some(Err(refusal)) => {
                                for line in &refusal.lines {
                                    self.command_line.push_error(line);
                                }
                                if refusal.ask_again {
                                    self.command_line.push_output(&format!("Enter new value for {name} <{current}>:"));
                                    self.pending_setvar = Some(name.clone());
                                }
                            }
                            None => {
                                self.command_line.push_output(&format!("Enter new value for {name} <{current}>:"));
                                self.pending_setvar = Some(name.clone());
                            }
                        }
                        return Some(self.finish_dispatch(cmd));
                    }
                    // Variables kept with the drawing that TYREX does not act on yet (W20-C):
                    // stored, read back, and the reply says so.
                    if let Some(stored) = stored_variable(&name) {
                        match value.as_deref() {
                            None => {
                                let current = self.tabs[i]
                                    .scene
                                    .document
                                    .drawing_variable(&name)
                                    .unwrap_or(stored.default)
                                    .to_string();
                                self.command_line
                                    .push_output(&format!("Enter new value for {name} <{current}>:"));
                                self.pending_setvar = Some(name.clone());
                            }
                            Some(text) => match (stored.check)(text) {
                                Ok(new) => {
                                    if self.tabs[i].scene.document.drawing_variable(&name) != Some(new.as_str()) {
                                        crate::io::set_drawing_variable(
                                            &mut self.tabs[i].scene.document,
                                            &name,
                                            &new,
                                        );
                                        self.tabs[i].dirty = true;
                                    }
                                    self.command_line.push_output(&format!(
                                        "{name} = {new}  (stored; TYREX does not apply it yet)"
                                    ));
                                }
                                Err(message) => self.command_line.push_error(&message),
                            },
                        }
                        return Some(self.finish_dispatch(cmd));
                    }
                    if name == "CANNOSCALE" {
                        // The same change as the CANNOSCALE command, so an automatic
                        // add of the new scale (ANNOAUTOSCALE) applies here too.
                        return match value.as_deref().filter(|v| !v.is_empty()) {
                            Some(scale) => Some(self.dispatch_command(&format!("CANNOSCALE {scale}"))),
                            None => {
                                let current = self.tabs[i]
                                    .scene
                                    .document
                                    .header
                                    .current_annotation_scale
                                    .clone();
                                self.command_line
                                    .push_output(&format!("Enter new value for {name} <\"{current}\">:"));
                                self.pending_setvar = Some(name.clone());
                                Some(Task::none())
                            }
                        };
                    }
                    if name == "ANNOAUTOSCALE" || name == "SELECTIONANNODISPLAY" {
                        // Both are kept with the application's settings, as AutoCAD
                        // keeps them outside the drawing (see plan/autocad probes S0-S5).
                        if name == "ANNOAUTOSCALE" {
                            let current = self.annotation_auto_scale;
                            match value.as_deref().filter(|v| !v.is_empty()) {
                                Some(text) => match text.parse::<i8>() {
                                    Ok(mode @ -4..=4) => {
                                        if mode != current {
                                            self.annotation_auto_scale = mode;
                                            self.persist_settings_if_changed();
                                        }
                                    }
                                    _ => self.command_line.push_error(
                                        crate::t!("ANNOAUTOSCALE: enter an integer from -4 through 4.").as_ref(),
                                    ),
                                },
                                None => {
                                    self.command_line.push_output(&format!("Enter new value for {name} <{current}>:"));
                                    self.pending_setvar = Some(name.clone());
                                }
                            }
                        } else {
                            let current = u8::from(self.selection_anno_display);
                            match value.as_deref().filter(|v| !v.is_empty()) {
                                Some("0") => {
                                    if self.selection_anno_display {
                                        self.selection_anno_display = false;
                                        self.sync_selection_anno_display();
                                        self.persist_settings_if_changed();
                                    }
                                }
                                Some("1") => {
                                    if !self.selection_anno_display {
                                        self.selection_anno_display = true;
                                        self.sync_selection_anno_display();
                                        self.persist_settings_if_changed();
                                    }
                                }
                                Some(_) => self.command_line.push_error(
                                    crate::t!("SELECTIONANNODISPLAY: enter 0 or 1.").as_ref(),
                                ),
                                None => {
                                    self.command_line.push_output(&format!("Enter new value for {name} <{current}>:"));
                                    self.pending_setvar = Some(name.clone());
                                }
                            }
                        }
                        return Some(self.finish_dispatch(cmd));
                    }
                    if name == "XDWGFADECTL" {
                        let current = crate::scene::cache::block_cache::xref_fade_ctl();
                        if let Some(value) = &value {
                            match value.parse::<i32>().ok().filter(|v| (-90..=90).contains(v)) {
                                Some(fade) => self.set_xref_fade(fade),
                                None => self.command_line.push_error("Requires an integer between -90 and 90."),
                            }
                        } else {
                            self.command_line.push_output(&format!("Enter new value for XDWGFADECTL <{current}>:"));
                            self.pending_setvar = Some(name.clone());
                        }
                        return Some(self.finish_dispatch(cmd));
                    }
                    if name == "CETRANSPARENCY" {
                        let current = self.tabs[i].scene.document.current_entity_transparency();
                        if let Some(value) = &value {
                            match crate::scene::creation_style::parse_current_transparency(value) {
                                Some(transparency) => {
                                    if current != transparency {
                                        self.push_undo_snapshot(i, &name);
                                        if !self.tabs[i].scene.document.set_current_entity_transparency(transparency) {
                                            self.discard_last_undo_entry(i);
                                            self.command_line.push_error("CETRANSPARENCY: drawing variable dictionary is invalid.");
                                            return Some(self.finish_dispatch(cmd));
                                        }
                                        self.tabs[i].dirty = true;
                                        self.refresh_properties();
                                    }
                                    self.command_line.push_output(&format!("CETRANSPARENCY = {}", crate::scene::creation_style::current_transparency_label(transparency)));
                                }
                                None => self.command_line.push_error("CETRANSPARENCY: expected ByLayer (-1), ByBlock (-2), or an integer from 0 to 90."),
                            }
                        } else {
                            self.command_line.push_output(&format!("Enter new value for CETRANSPARENCY <{}>:", crate::scene::creation_style::current_transparency_label(current)));
                            self.pending_setvar = Some(name.clone());
                        }
                        return Some(self.finish_dispatch(cmd));
                    }
                    // Snapping to the geometry inside underlays (one switch for
                    // PDF underlays and underlays in general).
                    // The PDF Import Settings' options as bits.
                    if matches!(name.as_str(), "PDFIMPORTMODE" | "PDFIMPORTFILTER" | "PDFIMPORTLAYERS") {
                        use crate::modules::insert::pdf_import::{import_settings, set_import_settings, ImportLayers};
                        let mut settings = import_settings();
                        let (current, max) = match name.as_str() {
                            "PDFIMPORTMODE" => (settings.mode(), 31),
                            "PDFIMPORTFILTER" => (settings.filter(), 15),
                            _ => (settings.layers_value(), 2),
                        };
                        if let Some(value) = &value {
                            match value.parse::<i16>().ok().filter(|v| (0..=max).contains(v)) {
                                Some(v) => {
                                    match name.as_str() {
                                        "PDFIMPORTMODE" => settings.set_mode(v),
                                        "PDFIMPORTFILTER" => settings.set_filter(v),
                                        _ => {
                                            settings.layers = [ImportLayers::Pdf, ImportLayers::Object, ImportLayers::Current][v as usize]
                                        }
                                    }
                                    set_import_settings(settings);
                                }
                                None => self.command_line.push_error(&format!("Requires an integer between 0 and {max}.")),
                            }
                        } else {
                            self.command_line.push_output(&format!("Enter new value for {name} <{current}>:"));
                            self.pending_setvar = Some(name.clone());
                        }
                        return Some(self.finish_dispatch(cmd));
                    }
                    // A folder name; "." clears it.
                    if name == "PDFIMPORTIMAGEPATH" {
                        use crate::modules::insert::pdf_import::{image_path, set_image_path};
                        match &value {
                            Some(value) => {
                                let value = value.trim().trim_matches('"');
                                set_image_path(if value == "." { String::new() } else { value.to_string() });
                            }
                            None => {
                                self.command_line.push_output(&format!(
                                    "Enter new value for PDFIMPORTIMAGEPATH, or . for none <\"{}\">:",
                                    image_path()
                                ));
                                self.pending_setvar = Some(name.clone());
                            }
                        }
                        return Some(self.finish_dispatch(cmd));
                    }
                    if name == "FIELDDISPLAY" {
                        let current = i16::from(crate::entities::field::display());
                        match value.as_deref().map(|v| v.trim().parse::<i16>().ok().filter(|v| (0..=1).contains(v))) {
                            Some(Some(mode)) => {
                                if current != mode {
                                    crate::entities::field::set_display(mode == 1);
                                    // A profile setting: redraw the fields of every open drawing.
                                    for tab in &mut self.tabs {
                                        let changes: Vec<_> = tab
                                            .scene
                                            .document
                                            .entities()
                                            .filter(|e| crate::entities::field::hosts_field(&tab.scene.document, e))
                                            .map(|e| (e.common().handle, crate::scene::ChangeKind::Modified))
                                            .collect();
                                        if !changes.is_empty() {
                                            tab.scene.bump_entities(&changes);
                                        }
                                    }
                                    self.save_config();
                                }
                            }
                            Some(None) => {
                                self.command_line.push_error(crate::t!("Requires 0 or 1 only.").as_ref());
                                self.command_line.push_output(&format!("Enter new value for FIELDDISPLAY <{current}>:"));
                                self.pending_setvar = Some(name.clone());
                            }
                            None => {
                                self.command_line.push_output(&format!("Enter new value for FIELDDISPLAY <{current}>:"));
                                self.pending_setvar = Some(name.clone());
                            }
                        }
                        return Some(self.finish_dispatch(cmd));
                    }
                    if matches!(name.as_str(), "PDFOSNAP" | "DWFOSNAP" | "DGNOSNAP" | "UOSNAP") {
                        use crate::scene::model::pdf_vector as pv;
                        use codec::entities::UnderlayType;
                        // UOSNAP sets every kind and reads 2 while they differ.
                        let kind = match name.as_str() {
                            "PDFOSNAP" => Some(UnderlayType::Pdf),
                            "DWFOSNAP" => Some(UnderlayType::Dwf),
                            "DGNOSNAP" => Some(UnderlayType::Dgn),
                            _ => None,
                        };
                        let current = kind.map_or_else(pv::uosnap, |kind| i16::from(pv::underlay_osnap(kind)));
                        if let Some(value) = &value {
                            match value.parse::<i16>().ok().filter(|value| (0..=1).contains(value)) {
                                Some(mode) => {
                                    if current != mode {
                                        match kind {
                                            Some(kind) => pv::set_underlay_osnap(kind, mode == 1),
                                            None => pv::set_uosnap(mode == 1),
                                        }
                                        self.tabs[i].scene.reseed_underlays();
                                        self.sync_underlay_tab();
                                    }
                                }
                                None => self.command_line.push_error("Requires 0 or 1 only"),
                            }
                        } else {
                            self.command_line.push_output(&format!("Enter new value for {name} <{current}>:"));
                            self.pending_setvar = Some(name.clone());
                        }
                        return Some(self.finish_dispatch(cmd));
                    }
                    if matches!(name.as_str(), "SHOWHIST" | "SOLIDHIST") {
                        let current = if name == "SHOWHIST" {
                            self.tabs[i].scene.document.header.show_solid_history.clamp(0, 2)
                        } else {
                            i16::from(self.tabs[i].scene.document.header.record_solid_history)
                        };
                        if let Some(value) = &value {
                            let maximum = if name == "SHOWHIST" { 2 } else { 1 };
                            match value.parse::<i16>().ok().filter(|value| (0..=maximum).contains(value)) {
                                Some(mode) => {
                                    if current != mode {
                                        self.push_undo_snapshot(i, &name);
                                        if name == "SHOWHIST" {
                                            self.tabs[i].scene.document.header.show_solid_history = mode;
                                            self.tabs[i].scene.bump_geometry();
                                        } else {
                                            self.tabs[i].scene.document.header.record_solid_history = mode != 0;
                                        }
                                        self.tabs[i].dirty = true;
                                        self.refresh_properties();
                                    }
                                    self.command_line.push_output(&crate::tf!(
                                        "{name} = {mode}",
                                        name = name,
                                        mode = mode
                                    ));
                                }
                                None => self.command_line.push_error(&crate::tf!(
                                    "{name}: expected an integer from 0 to {maximum}.",
                                    name = name,
                                    maximum = maximum
                                )),
                            }
                        } else {
                            self.command_line.push_output(&crate::tf!(
                                "Enter new value for {name} <{current}>:",
                                name = name,
                                current = current
                            ));
                            self.pending_setvar = Some(name.clone());
                        }
                        return Some(self.finish_dispatch(cmd));
                    }
                    let frame_kind = crate::scene::frame::kind_for_name(&name);
                    if name == "FRAME" || frame_kind.is_some() {
                        let current = frame_kind.map_or_else(
                            || crate::scene::frame::master_mode(&self.tabs[i].scene.document),
                            |kind| crate::scene::frame::mode(&self.tabs[i].scene.document, kind),
                        );
                        match &value {
                            Some(value) => match value.parse::<i16>() {
                                Ok(mode @ 0..=2) => {
                                    if current != mode {
                                        let changed_kinds: Vec<_> = frame_kind.map_or_else(
                                            || {
                                                crate::scene::frame::ALL_KINDS
                                                    .into_iter()
                                                    .filter(|kind| {
                                                        crate::scene::frame::mode(
                                                            &self.tabs[i].scene.document,
                                                            *kind,
                                                        ) != mode
                                                    })
                                                    .collect()
                                            },
                                            |kind| vec![kind],
                                        );
                                        self.push_undo_snapshot(i, &name);
                                        if let Some(kind) = frame_kind {
                                            crate::scene::frame::set_mode(
                                                &mut self.tabs[i].scene.document,
                                                kind,
                                                mode,
                                            );
                                        } else {
                                            crate::scene::frame::set_master_mode(
                                                &mut self.tabs[i].scene.document,
                                                mode,
                                            );
                                        }
                                        let changes: Vec<_> = self.tabs[i]
                                            .scene
                                            .document
                                            .entities()
                                            .filter_map(|entity| {
                                                changed_kinds
                                                    .iter()
                                                    .any(|kind| {
                                                        crate::scene::frame::affected(entity, *kind)
                                                    })
                                                    .then_some((
                                                        entity.common().handle,
                                                        crate::scene::ChangeKind::Modified,
                                                    ))
                                            })
                                            .collect();
                                        if !changes.is_empty() {
                                            self.tabs[i].scene.bump_entities(&changes);
                                        }
                                        self.tabs[i].dirty = true;
                                        // IMAGEFRAME also lands in the profile.
                                        self.save_config();
                                    }
                                    self.command_line
                                        .push_output(crate::t!("Regenerating model.").as_ref());
                                }
                                // Out of range: say so and ask again.
                                _ => {
                                    self.command_line.push_error(
                                        crate::t!("Requires an integer between 0 and 2.").as_ref(),
                                    );
                                    self.command_line.push_output(
                                        crate::tf!(
                                            "Enter new value for {name} <{current}>:",
                                            name = name,
                                            current = current
                                        )
                                        .as_ref(),
                                    );
                                    self.pending_setvar = Some(name.clone());
                                }
                            },
                            None => {
                                self.command_line.push_output(
                                    crate::tf!(
                                        "Enter new value for {name} <{current}>:",
                                        name = name,
                                        current = current
                                    )
                                    .as_ref(),
                                );
                                self.pending_setvar = Some(name.clone());
                            }
                        }
                        return Some(self.finish_dispatch(cmd));
                    }
                    if matches!(
                        name.as_str(),
                        "CENTEREXE"
                            | "CENTERLAYER"
                            | "CENTERLTYPE"
                            | "CENTERLTSCALE"
                            | "CENTERLTYPEFILE"
                            | "CENTERCROSSSIZE"
                            | "CENTERCROSSGAP"
                            | "CENTERMARKEXE"
                    ) {
                        let settings = self.tabs[i].scene.centerline_settings();
                        let current = match name.as_str() {
                            "CENTEREXE" => settings.extension.to_string(),
                            "CENTERLAYER" => settings.layer,
                            "CENTERLTYPE" => settings.linetype,
                            "CENTERLTSCALE" => settings.linetype_scale.to_string(),
                            "CENTERLTYPEFILE" => settings.linetype_file,
                            "CENTERCROSSSIZE" => settings.cross_size,
                            "CENTERCROSSGAP" => settings.cross_gap,
                            "CENTERMARKEXE" => i16::from(settings.mark_extensions).to_string(),
                            _ => unreachable!(),
                        };
                        if let Some(value) = &value {
                            match self.tabs[i].scene.set_centerline_setting(&name, value) {
                                Ok(message) => {
                                    self.tabs[i].dirty = true;
                                    self.command_line.push_output(&message);
                                }
                                Err(error) => self.command_line.push_error(&error),
                            }
                        } else {
                            self.command_line.push_output(
                                crate::tf!(
                                    "Enter new value for {name} <{current}>:",
                                    name = name,
                                    current = current
                                )
                                .as_ref(),
                            );
                            self.pending_setvar = Some(name.clone());
                        }
                        return Some(self.finish_dispatch(cmd));
                    }
                    if name == "DIMCONTINUEMODE" {
                        let current = self.dimension_continue_mode;
                        if let Some(value) = &value {
                            match value.parse::<i16>() {
                                Ok(mode @ 0..=1) => {
                                    self.dimension_continue_mode = mode;
                                    self.persist_settings_if_changed();
                                    self.command_line.push_output(&crate::tf!(
                                        "DIMCONTINUEMODE = {mode}",
                                        mode = mode
                                    ));
                                }
                                _ => self.command_line.push_error(
                                    crate::t!("SETVAR: DIMCONTINUEMODE requires 0 or 1.").as_ref(),
                                ),
                            }
                        } else {
                            self.command_line.push_output(
                                crate::tf!(
                                    "Enter new value for {name} <{current}>:",
                                    name = name,
                                    current = current
                                )
                                .as_ref(),
                            );
                            self.pending_setvar = Some(name.clone());
                        }
                        return Some(self.finish_dispatch(cmd));
                    }
                    if matches!(
                        name.as_str(),
                        "CONSTRAINTSOLVEMODE"
                            | "CONSTRAINTINFER"
                            | "CONSTRAINTBARDISPLAY"
                            | "CONSTRAINTBARMODE"
                            | "CONSTRAINTNAMEFORMAT"
                            | "DYNCONSTRAINTDISPLAY"
                            | "CCONSTRAINTFORM"
                    ) {
                        let current = match name.as_str() {
                            "CONSTRAINTSOLVEMODE" => i16::from(self.constraint_solve_mode),
                            "CONSTRAINTINFER" => i16::from(self.constraint_infer),
                            "CONSTRAINTBARDISPLAY" => self.constraint_bar_display,
                            "CONSTRAINTBARMODE" => self.constraint_bar_mode,
                            "CONSTRAINTNAMEFORMAT" => {
                                i16::from(self.tabs[i].scene.constraint_name_format)
                            }
                            "DYNCONSTRAINTDISPLAY" => {
                                i16::from(self.tabs[i].scene.dynamic_constraint_display)
                            }
                            "CCONSTRAINTFORM" => i16::from(self.constraint_form_annotational),
                            _ => unreachable!(),
                        };
                        let maximum = match name.as_str() {
                            "CONSTRAINTBARDISPLAY" => 3,
                            "CONSTRAINTBARMODE" => 4095,
                            "CONSTRAINTNAMEFORMAT" => 2,
                            _ => 1,
                        };
                        if let Some(value) = &value {
                            match value
                                .parse::<i16>()
                                .ok()
                                .filter(|value| (0..=maximum).contains(value))
                            {
                                Some(mode) => {
                                    match name.as_str() {
                                        "CONSTRAINTSOLVEMODE" => {
                                            self.constraint_solve_mode = mode != 0
                                        }
                                        "CONSTRAINTINFER" => self.constraint_infer = mode != 0,
                                        "CONSTRAINTBARDISPLAY" => {
                                            self.constraint_bar_display = mode
                                        }
                                        "CONSTRAINTBARMODE" => self.constraint_bar_mode = mode,
                                        "CONSTRAINTNAMEFORMAT" => {
                                            self.tabs[i].scene.constraint_name_format = mode as u8;
                                            self.tabs[i].scene.refresh_dynamic_dimension_texts();
                                            self.tabs[i].dirty = true;
                                        }
                                        "DYNCONSTRAINTDISPLAY" => {
                                            self.tabs[i].scene.dynamic_constraint_display =
                                                mode != 0;
                                            self.tabs[i].scene.refresh_hidden_dynamic_dimensions();
                                        }
                                        // The form new dimensional constraints take
                                        // (0 dynamic, 1 annotational), as DCFORM sets.
                                        "CCONSTRAINTFORM" => {
                                            self.constraint_form_annotational = mode != 0
                                        }
                                        _ => unreachable!(),
                                    }
                                    self.persist_settings_if_changed();
                                    self.command_line.push_output(&crate::tf!(
                                        "{name} = {mode}",
                                        name = name,
                                        mode = mode
                                    ));
                                }
                                None => self.command_line.push_error(&crate::tf!(
                                    "{name}: expected an integer from 0 to {maximum}.",
                                    name = name,
                                    maximum = maximum
                                )),
                            }
                        } else {
                            self.command_line.push_output(
                                crate::tf!(
                                    "Enter new value for {name} <{current}>:",
                                    name = name,
                                    current = current
                                )
                                .as_ref(),
                            );
                            self.pending_setvar = Some(name.clone());
                        }
                        return Some(self.finish_dispatch(cmd));
                    }
                    if matches!(name.as_str(), "DONUTID" | "DONUTOD") {
                        let current = if name == "DONUTID" {
                            crate::modules::draw::defaults::get_donut_inner_diameter()
                        } else {
                            crate::modules::draw::defaults::get_donut_outer_diameter()
                        };
                        if let Some(value) = &value {
                            let parsed = value
                                .trim()
                                .replace(',', ".")
                                .parse::<f64>()
                                .ok()
                                .filter(|number| number.is_finite());
                            let valid = parsed.filter(|number| {
                                if name == "DONUTID" {
                                    *number >= 0.0
                                } else {
                                    *number > 0.0
                                }
                            });
                            if let Some(number) = valid {
                                if name == "DONUTID" {
                                    crate::modules::draw::defaults::set_donut_inner_diameter(number);
                                } else {
                                    crate::modules::draw::defaults::set_donut_outer_diameter(number);
                                }
                                self.command_line.push_output(&crate::tf!(
                                    "{name} = {number}",
                                    name = name,
                                    number = number
                                ));
                            } else {
                                self.command_line.push_error(crate::t!(if name == "DONUTID" {
                                    "SETVAR: DONUTID requires a finite value greater than or equal to zero."
                                } else {
                                    "SETVAR: DONUTOD requires a finite value greater than zero."
                                }).as_ref());
                            }
                        } else {
                            self.command_line.push_output(
                                crate::tf!(
                                    "Enter new value for {name} <{current}>:",
                                    name = name,
                                    current = current
                                )
                                .as_ref(),
                            );
                            self.pending_setvar = Some(name.clone());
                        }
                        return Some(self.finish_dispatch(cmd));
                    }
                    // Parse a boolean given as 0/1 or ON/OFF.
                    let parse_bool = |s: &str| match s.to_uppercase().as_str() {
                        "1" | "ON" | "TRUE" => Some(true),
                        "0" | "OFF" | "FALSE" => Some(false),
                        _ => None,
                    };
                    let current_delete_objects = self.delete_objects;
                    let requested_delete_objects = (name == "DELOBJ")
                        .then(|| value.as_deref()?.parse::<i16>().ok())
                        .flatten()
                        .filter(|value| (0..=3).contains(value));
                    let current_offset_gap_type = self.offset_gap_type;
                    let requested_offset_gap_type = (name == "OFFSETGAPTYPE")
                        .then(|| value.as_deref()?.parse::<i16>().ok())
                        .flatten()
                        .filter(|value| (0..=2).contains(value));
                    let mut unknown_name = false;
                    let outcome: Result<(String, bool), String> = {
                        let h = &mut self.tabs[i].scene.document.header;
                        match name.as_str() {
                            // The standalone LTSCALE and CELTSCALE commands
                            // require a positive value; reaching the same
                            // variable through SETVAR used to accept zero or a
                            // negative one, which degenerates every dash
                            // pattern in the drawing.
                            "LTSCALE" => match &value {
                                Some(v) => v
                                    .parse::<f64>()
                                    .ok()
                                    .filter(|x| x.is_finite() && *x > 0.0)
                                    .map(|x| {
                                        h.linetype_scale = x;
                                        (format!("LTSCALE = {x}"), true)
                                    })
                                    .ok_or_else(|| {
                                        "SETVAR: positive numeric value required.".into()
                                    }),
                                None => Ok((format!("LTSCALE = {}", h.linetype_scale), false)),
                            },
                            // Hundredths of a millimetre, or ByLayer (-1), ByBlock (-2), Default (-3).
                            // Only AutoCAD's standard weights are kept (W20-C).
                            "CELWEIGHT" => match &value {
                                Some(v) => v
                                    .trim()
                                    .parse::<i64>()
                                    .ok()
                                    .filter(|x| is_standard_lineweight(*x))
                                    .map(|x| {
                                        h.current_line_weight = x as i16;
                                        (format!("CELWEIGHT = {x}"), true)
                                    })
                                    .ok_or_else(|| "Cannot set CELWEIGHT to that value.".into()),
                                None => Ok((
                                    format!("CELWEIGHT = {}", h.current_line_weight),
                                    false,
                                )),
                            },
                            "CELTSCALE" => match &value {
                                Some(v) => v
                                    .parse::<f64>()
                                    .ok()
                                    .filter(|x| x.is_finite() && *x > 0.0)
                                    .map(|x| {
                                        h.current_entity_linetype_scale = x;
                                        (format!("CELTSCALE = {x}"), true)
                                    })
                                    .ok_or_else(|| {
                                        "SETVAR: positive numeric value required.".into()
                                    }),
                                None => Ok((
                                    format!("CELTSCALE = {}", h.current_entity_linetype_scale),
                                    false,
                                )),
                            },
                            "PDSIZE" => match &value {
                                Some(v) => v
                                    .parse::<f64>()
                                    .ok()
                                    .filter(|x| x.is_finite())
                                    .map(|x| {
                                        h.point_display_size = x;
                                        (format!("PDSIZE = {x}"), true)
                                    })
                                    .ok_or_else(|| "SETVAR: finite numeric value required.".into()),
                                None => Ok((format!("PDSIZE = {}", h.point_display_size), false)),
                            },
                            // A text height is a finite, positive length: an
                            // infinite or zero height would be baked into every
                            // new text object.
                            "TEXTSIZE" => match &value {
                                Some(v) => v
                                    .parse::<f64>()
                                    .ok()
                                    .filter(|x| x.is_finite() && *x > 0.0)
                                    .map(|x| {
                                        h.text_height = x;
                                        (format!("TEXTSIZE = {x}"), true)
                                    })
                                    .ok_or_else(|| {
                                        "SETVAR: positive numeric value required.".into()
                                    }),
                                None => Ok((format!("TEXTSIZE = {}", h.text_height), false)),
                            },
                            "PDMODE" => match &value {
                                Some(v) => v
                                    .parse::<i16>()
                                    .map(|x| {
                                        h.point_display_mode = x;
                                        (format!("PDMODE = {x}"), true)
                                    })
                                    .map_err(|_| "SETVAR: integer value required.".into()),
                                None => Ok((format!("PDMODE = {}", h.point_display_mode), false)),
                            },
                            "ORTHOMODE" => match &value {
                                Some(v) => parse_bool(v)
                                    .map(|b| {
                                        h.ortho_mode = b;
                                        (format!("ORTHOMODE = {}", b as i32), true)
                                    })
                                    .ok_or_else(|| "SETVAR: 0 or 1 required.".into()),
                                None => Ok((format!("ORTHOMODE = {}", h.ortho_mode as i32), false)),
                            },
                            "FILLMODE" => match &value {
                                Some(v) => parse_bool(v)
                                    .map(|b| {
                                        h.fill_mode = b;
                                        (format!("FILLMODE = {}", b as i32), true)
                                    })
                                    .ok_or_else(|| "SETVAR: 0 or 1 required.".into()),
                                None => Ok((format!("FILLMODE = {}", h.fill_mode as i32), false)),
                            },
                            "MIRRTEXT" => match &value {
                                Some(v) => parse_bool(v)
                                    .map(|b| {
                                        h.mirror_text = b;
                                        (format!("MIRRTEXT = {}", b as i32), true)
                                    })
                                    .ok_or_else(|| "SETVAR: 0 or 1 required.".into()),
                                None => Ok((format!("MIRRTEXT = {}", h.mirror_text as i32), false)),
                            },
                            // Profile flags and the profile EXPERT level (AutoCAD keeps
                            // them with the user). Stored and reported; none changes
                            // what TYREX does yet.
                            "FILEDIA" => setvar_flag_measured(&mut self.profile_variables.filedia, "FILEDIA", value.as_deref()),
                            "CMDECHO" => setvar_flag(&mut self.profile_variables.cmdecho, "CMDECHO", value.as_deref()),
                            "CMDDIA" => setvar_flag_measured(&mut self.profile_variables.cmddia, "CMDDIA", value.as_deref()),
                            "EXPERT" => match &value {
                                Some(v) => match v.trim().parse::<i16>() {
                                    Ok(level) if (0..=5).contains(&level) => {
                                        self.profile_variables.expert = level;
                                        Ok((format!("EXPERT = {level}"), true))
                                    }
                                    _ => Err("SETVAR: integer from 0 to 5 required.".into()),
                                },
                                None => Ok((format!("EXPERT = {}", self.profile_variables.expert), false)),
                            },
                            // Snap settings of the snapper: the grid snap toggle and the snap spacing.
                            "SNAPMODE" => setvar_flag(&mut self.snapper.grid_snap_on, "SNAPMODE", value.as_deref()),
                            "SNAPUNIT" => match &value {
                                Some(text) => match parse_snap_unit(text) {
                                    Some((x, y)) => {
                                        self.snapper.snap_spacing_x = x;
                                        self.snapper.snap_spacing_y = y;
                                        Ok((format!("SNAPUNIT = {x:.4},{y:.4}"), true))
                                    }
                                    None => Err("SETVAR: two positive numbers required, as x,y.".into()),
                                },
                                None => Ok((
                                    format!(
                                        "SNAPUNIT = {:.4},{:.4}",
                                        self.snapper.snap_spacing_x, self.snapper.snap_spacing_y
                                    ),
                                    false,
                                )),
                            },
                            // The PLINE default width and the OFFSET default distance (W20-C). A
                            // negative width is refused; a negative offset distance is kept.
                            "PLINEWID" => match &value {
                                Some(v) => match v.trim().parse::<f64>() {
                                    Ok(width) if width.is_finite() && width >= 0.0 => {
                                        crate::modules::draw::defaults::set_pline_width(width);
                                        Ok((format!("PLINEWID = {width}"), true))
                                    }
                                    _ => Err("Cannot set PLINEWID to that value.".into()),
                                },
                                None => Ok((
                                    format!("PLINEWID = {}", crate::modules::draw::defaults::get_pline_width()),
                                    false,
                                )),
                            },
                            "OFFSETDIST" => match &value {
                                Some(v) => match crate::modules::draw::defaults::parse_offset_dist(v) {
                                    Ok(distance) => {
                                        crate::modules::draw::defaults::set_offset_dist(distance);
                                        Ok((format!("OFFSETDIST = {distance}"), true))
                                    }
                                    Err(error) => Err(error.into()),
                                },
                                None => Ok((
                                    format!("OFFSETDIST = {}", crate::modules::draw::defaults::get_offset_dist()),
                                    false,
                                )),
                            },
                            "DISTANCE" | "AREA" | "PERIMETER" => match &value {
                                Some(_) => Err(format!("SETVAR: {name} is read-only.")),
                                None => Ok((format!("{name} = {}",
                                    crate::modules::draw::defaults::inquiry_variable(&name)
                                        .unwrap_or_default()), false)),
                            },
                            // The drawing's units type, kept in the header (W20-C).
                            "MEASUREMENT" => match &value {
                                Some(v) => parse_zero_or_one(v).map(|x| {
                                    let changed = i64::from(h.measurement) != x;
                                    h.measurement = x as i16;
                                    (format!("MEASUREMENT = {x}"), changed)
                                }),
                                None => Ok((format!("MEASUREMENT = {}", h.measurement), false)),
                            },
                            // The lower-left model-space limit, as an x,y point (W20-C).
                            "LIMMIN" => match &value {
                                Some(v) => match parse_point_pair(v) {
                                    Some((x, y)) => {
                                        h.model_space_limits_min = codec::types::Vector2::new(x, y);
                                        Ok((format!("LIMMIN = {x:.4},{y:.4}"), true))
                                    }
                                    None => Err("SETVAR: LIMMIN needs a point, as x,y.".into()),
                                },
                                None => {
                                    let min = h.model_space_limits_min;
                                    Ok((format!("LIMMIN = {:.4},{:.4}", min.x, min.y), false))
                                }
                            },
                            // The five user integers and reals live in the drawing header.
                            "USERI1" => setvar_user_int(&mut h.user_int1, "USERI1", value.as_deref()),
                            "USERI2" => setvar_user_int(&mut h.user_int2, "USERI2", value.as_deref()),
                            "USERI3" => setvar_user_int(&mut h.user_int3, "USERI3", value.as_deref()),
                            "USERI4" => setvar_user_int(&mut h.user_int4, "USERI4", value.as_deref()),
                            "USERI5" => setvar_user_int(&mut h.user_int5, "USERI5", value.as_deref()),
                            "USERR1" => setvar_user_real(&mut h.user_real1, "USERR1", value.as_deref()),
                            "USERR2" => setvar_user_real(&mut h.user_real2, "USERR2", value.as_deref()),
                            "USERR3" => setvar_user_real(&mut h.user_real3, "USERR3", value.as_deref()),
                            "USERR4" => setvar_user_real(&mut h.user_real4, "USERR4", value.as_deref()),
                            "USERR5" => setvar_user_real(&mut h.user_real5, "USERR5", value.as_deref()),
                            "DYNMODE" => match &value {
                                Some(v) => match v.parse::<i16>() {
                                    Ok(mode) if (-3..=3).contains(&mode) => {
                                        self.dyn_mode = mode;
                                        self.dyn_input = mode > 0;
                                        Ok((format!("DYNMODE = {mode}"), true))
                                    }
                                    _ => Err("SETVAR: integer from -3 to 3 required.".into()),
                                },
                                None => Ok((format!("DYNMODE = {}", self.dyn_mode), false)),
                            },
                            "ZOOMWHEEL" => match &value {
                                Some(v) => match parse_bool(v) {
                                    Some(reversed) => {
                                        self.zoom_wheel_reversed = reversed;
                                        Ok((
                                            format!("ZOOMWHEEL = {}", reversed as i32),
                                            true,
                                        ))
                                    }
                                    None => Err("SETVAR: 0 or 1 required.".into()),
                                },
                                None => Ok((
                                    format!(
                                        "ZOOMWHEEL = {}",
                                        self.zoom_wheel_reversed as i32
                                    ),
                                    false,
                                )),
                            },
                            // The system variable keeps its own range. The
                            // Options window reaches further
                            // (`settings::ZOOM_FACTOR_MAX`) and may have
                            // stored a value above this, which a bare
                            // `SETVAR ZOOMFACTOR` still reports; only setting
                            // one is held to the range of the variable.
                            "ZOOMFACTOR" => match &value {
                                Some(v) => match v.parse::<i32>() {
                                    Ok(factor)
                                        if (crate::app::settings::ZOOM_FACTOR_MIN
                                            ..=crate::app::settings::ZOOM_FACTOR_MAX)
                                            .contains(&factor) =>
                                    {
                                        self.zoom_factor = factor;
                                        Ok((format!("ZOOMFACTOR = {factor}"), true))
                                    }
                                    _ => Err("SETVAR: integer from 3 to 500 required.".into()),
                                },
                                None => {
                                    Ok((format!("ZOOMFACTOR = {}", self.zoom_factor), false))
                                }
                            },
                            // Bit code of commercial solutions: 0 = no shortcut menus (right-click
                            // is Enter), 16 = time-sensitive; everything else is the
                            // regular shortcut menu. Reported as the defaults of commercial solutions
                            // (11 = default+edit+command menus, +16 when
                            // time-sensitive).
                            "SHORTCUTMENU" => {
                                use crate::app::settings::RightClickMode;
                                let code = |mode: RightClickMode| match mode {
                                    RightClickMode::EnterFirst => 0,
                                    RightClickMode::ShortcutMenu => 11,
                                    RightClickMode::TimeSensitive => 27,
                                };
                                match &value {
                                    Some(v) => match v.parse::<i32>() {
                                        Ok(bits) if (0..=31).contains(&bits) => {
                                            self.right_click_mode = if bits == 0 {
                                                RightClickMode::EnterFirst
                                            } else if bits & 16 != 0 {
                                                RightClickMode::TimeSensitive
                                            } else {
                                                RightClickMode::ShortcutMenu
                                            };
                                            Ok((format!("SHORTCUTMENU = {}", code(self.right_click_mode)), true))
                                        }
                                        _ => Err("SETVAR: integer from 0 to 31 required.".into()),
                                    },
                                    None => Ok((
                                        format!("SHORTCUTMENU = {}", code(self.right_click_mode)),
                                        false,
                                    )),
                                }
                            }
                            "SHORTCUTMENUDURATION" => match &value {
                                Some(v) => match v.parse::<i32>() {
                                    Ok(ms) if (100..=1000).contains(&ms) => {
                                        self.right_click_hold_ms = ms;
                                        Ok((format!("SHORTCUTMENUDURATION = {ms}"), true))
                                    }
                                    _ => Err("SETVAR: integer from 100 to 1000 required.".into()),
                                },
                                None => Ok((
                                    format!("SHORTCUTMENUDURATION = {}", self.right_click_hold_ms),
                                    false,
                                )),
                            },
                            "CURSORSIZE" => match &value {
                                Some(v) => match v.parse::<i32>() {
                                    Ok(size) if (1..=100).contains(&size) => {
                                        self.cursor_size = size;
                                        Ok((format!("CURSORSIZE = {size}"), true))
                                    }
                                    _ => Err("SETVAR: integer from 1 to 100 required.".into()),
                                },
                                None => Ok((format!("CURSORSIZE = {}", self.cursor_size), false)),
                            },
                            "PICKBOX" => match &value {
                                Some(v) => match v.parse::<i32>() {
                                    Ok(size) if (0..=50).contains(&size) => {
                                        self.pick_box = size;
                                        Ok((format!("PICKBOX = {size}"), true))
                                    }
                                    _ => Err("SETVAR: integer from 0 to 50 required.".into()),
                                },
                                None => Ok((format!("PICKBOX = {}", self.pick_box), false)),
                            },
                            "ARRAYASSOCIATIVITY" => match &value {
                                Some(v) => match v.trim() {
                                    "0" | "1" => {
                                        let on = v.trim() == "1";
                                        crate::modules::draw::defaults::set_array_associative(on);
                                        Ok((format!("ARRAYASSOCIATIVITY = {}", u8::from(on)), true))
                                    }
                                    _ => Err("SETVAR: 0 or 1 required.".into()),
                                },
                                None => Ok((
                                    format!(
                                        "ARRAYASSOCIATIVITY = {}",
                                        u8::from(crate::modules::draw::defaults::get_array_associative())
                                    ),
                                    false,
                                )),
                            },
                            "PICKFIRST" => match &value {
                                Some(v) => match v.trim() {
                                    "0" | "1" => {
                                        self.pick_first = v.trim() == "1";
                                        Ok((format!("PICKFIRST = {}", u8::from(self.pick_first)), true))
                                    }
                                    _ => Err("SETVAR: 0 or 1 required.".into()),
                                },
                                None => Ok((format!("PICKFIRST = {}", u8::from(self.pick_first)), false)),
                            },
                            "PICKAUTO" => match &value {
                                Some(v) => match v.trim() {
                                    "0" | "1" => {
                                        // The live flag drives the pick, and the profile keeps it for the person.
                                        self.pick_auto = v.trim() == "1";
                                        self.profile_variables.pickauto = self.pick_auto;
                                        Ok((format!("PICKAUTO = {}", u8::from(self.pick_auto)), true))
                                    }
                                    _ => Err("SETVAR: 0 or 1 required.".into()),
                                },
                                None => Ok((format!("PICKAUTO = {}", u8::from(self.pick_auto)), false)),
                            },
                            "SELECTSIMILARMODE" => match &value {
                                Some(v) => match v.parse::<u32>() {
                                    Ok(mode) if mode <= 255 => {
                                        self.selectsimilar_mode = mode;
                                        Ok((format!("SELECTSIMILARMODE = {mode}"), true))
                                    }
                                    _ => Err("SETVAR: integer from 0 to 255 required.".into()),
                                },
                                None => Ok((format!("SELECTSIMILARMODE = {}", self.selectsimilar_mode), false)),
                            },
                            "APERTURE" => match &value {
                                Some(v) => match v.parse::<i32>() {
                                    Ok(size) if (1..=50).contains(&size) => {
                                        self.snapper.osnap_radius_px = size as f32;
                                        Ok((format!("APERTURE = {size}"), true))
                                    }
                                    _ => Err("SETVAR: integer from 1 to 50 required.".into()),
                                },
                                None => Ok((
                                    format!("APERTURE = {}", self.snapper.osnap_radius_px as i32),
                                    false,
                                )),
                            },
                            // Object-snap variables the snap engine does not act on yet:
                            // kept for the session with AutoCAD's range and default, so
                            // a template or script that sets them reads them back.
                            "OSNAPZ" => setvar_ranged_int(&mut self.snapper.osnap_z, "OSNAPZ", value.as_deref(), 0..=1),
                            "OSNAPCOORD" => setvar_ranged_int(&mut self.snapper.osnap_coord, "OSNAPCOORD", value.as_deref(), 0..=2),
                            "AUTOSNAP" => match &value {
                                Some(v) => parse_integer_between(v, 0..=63).map(|x| {
                                    self.snapper.autosnap = x as i32;
                                    (format!("AUTOSNAP = {x}"), true)
                                }),
                                None => Ok((format!("AUTOSNAP = {}", self.snapper.autosnap), false)),
                            },
                            "TRACKPATH" => setvar_ranged_int(&mut self.snapper.track_path, "TRACKPATH", value.as_deref(), 0..=1),
                            "OSNAPANGLE" => setvar_ranged_real(&mut self.snapper.osnap_angle_deg, "OSNAPANGLE", value.as_deref(), 0.0..=360.0),
                            "POLARMODE" => match &value {
                                Some(v) => match v.parse::<i32>() {
                                    Ok(bits) if (0..=15).contains(&bits) && bits & !5 == 0 => {
                                        self.polar_relative = bits & 1 != 0;
                                        self.polar_additional_on = bits & 4 != 0;
                                        Ok((format!("POLARMODE = {bits}"), true))
                                    }
                                    Ok(bits) if (0..=15).contains(&bits) => Err(
                                        "SETVAR: POLARMODE bits 2 and 8 are not supported yet; use 0, 1, 4 or 5."
                                            .into(),
                                    ),
                                    _ => Err("SETVAR: integer from 0 to 15 required.".into()),
                                },
                                None => Ok((
                                    format!("POLARMODE = {}", crate::app::drafting_settings::polar_mode_bits(self)),
                                    false,
                                )),
                            },
                            "POLARADDANG" => match &value {
                                Some(v) => match crate::app::drafting_settings::parse_polar_additional(v) {
                                    Ok(angles) => {
                                        self.polar_additional_deg = angles;
                                        Ok((
                                            format!(
                                                "POLARADDANG = {}",
                                                crate::app::drafting_settings::format_polar_additional(
                                                    &self.polar_additional_deg
                                                )
                                            ),
                                            true,
                                        ))
                                    }
                                    Err(message) => Err(format!("SETVAR: {message}.").into()),
                                },
                                None => Ok((
                                    format!(
                                        "POLARADDANG = {}",
                                        crate::app::drafting_settings::format_polar_additional(
                                            &self.polar_additional_deg
                                        )
                                    ),
                                    false,
                                )),
                            },
                            "CURSORTYPE" => match &value {
                                Some(v) => match v.as_str() {
                                    "0" => {
                                        self.cursor_type = crate::app::settings::CursorType::Crosshair;
                                        Ok(("CURSORTYPE = 0".to_string(), true))
                                    }
                                    "1" => {
                                        self.cursor_type = crate::app::settings::CursorType::Pointer;
                                        Ok(("CURSORTYPE = 1".to_string(), true))
                                    }
                                    _ => Err("SETVAR: 0 or 1 required.".into()),
                                },
                                None => Ok((
                                    format!(
                                        "CURSORTYPE = {}",
                                        i32::from(self.cursor_type == crate::app::settings::CursorType::Pointer)
                                    ),
                                    false,
                                )),
                            },
                            "COLORTHEME" => match &value {
                                Some(v) => match v.as_str() {
                                    "0" => {
                                        if self.ui_theme.name == "Custom" {
                                            self.saved_custom_palette = Some(self.ui_theme.palette);
                                        }
                                        self.ui_theme.name = iced::Theme::Dark.to_string();
                                        self.ui_theme.palette =
                                            crate::app::config::UiThemePalette::from_iced(iced::Theme::Dark.seed());
                                        self.theme_color_inputs = self.ui_theme.palette.hex_values();
                                        self.active_theme = iced::Theme::Dark;
                                        self.sync_model_space_theme(true);
                                        Ok(("COLORTHEME = 0 (Dark)".to_string(), true))
                                    }
                                    "1" => {
                                        if self.ui_theme.name == "Custom" {
                                            self.saved_custom_palette = Some(self.ui_theme.palette);
                                        }
                                        self.ui_theme.name = iced::Theme::Light.to_string();
                                        self.ui_theme.palette =
                                            crate::app::config::UiThemePalette::from_iced(iced::Theme::Light.seed());
                                        self.theme_color_inputs = self.ui_theme.palette.hex_values();
                                        self.active_theme = iced::Theme::Light;
                                        self.sync_model_space_theme(true);
                                        Ok(("COLORTHEME = 1 (Light)".to_string(), true))
                                    }
                                    _ => Err("SETVAR: 0 (Dark) or 1 (Light) required.".into()),
                                },
                                None => {
                                    let bg = self.ui_theme.palette.background;
                                    let lum = 0.299 * (bg[0] as f32) + 0.587 * (bg[1] as f32) + 0.114 * (bg[2] as f32);
                                    let code = if lum > 128.0 { 1 } else { 0 };
                                    Ok((format!("COLORTHEME = {code} ({})", self.ui_theme.name), false))
                                }
                            },
                            "LAYOUTCREATEVIEWPORT" => match &value {
                                Some(v) => match v.trim() {
                                    "0" => {
                                        self.layout_create_viewport = false;
                                        Ok(("LAYOUTCREATEVIEWPORT = 0".to_string(), true))
                                    }
                                    "1" => {
                                        self.layout_create_viewport = true;
                                        Ok(("LAYOUTCREATEVIEWPORT = 1".to_string(), true))
                                    }
                                    _ => Err("SETVAR: 0 or 1 required.".into()),
                                },
                                None => Ok((format!("LAYOUTCREATEVIEWPORT = {}", if self.layout_create_viewport { 1 } else { 0 }), false)),
                            },
                            "VPROTATEASSOC" => match &value {
                                Some(v) => match v.trim() {
                                    "0" => {
                                        self.vp_rotate_assoc = false;
                                        Ok(("VPROTATEASSOC = 0".to_string(), true))
                                    }
                                    "1" => {
                                        self.vp_rotate_assoc = true;
                                        Ok(("VPROTATEASSOC = 1".to_string(), true))
                                    }
                                    _ => Err("SETVAR: 0 or 1 required.".into()),
                                },
                                None => Ok((format!("VPROTATEASSOC = {}", if self.vp_rotate_assoc { 1 } else { 0 }), false)),
                            },
                            "SELECTIONAREA" => match &value {
                                Some(v) => match v.as_str() {
                                    "0" => {
                                        self.model_space.selection_area = false;
                                        self.sync_model_space_theme(false);
                                        Ok(("SELECTIONAREA = 0".to_string(), true))
                                    }
                                    "1" => {
                                        self.model_space.selection_area = true;
                                        self.sync_model_space_theme(false);
                                        Ok(("SELECTIONAREA = 1".to_string(), true))
                                    }
                                    _ => Err("SETVAR: 0 or 1 required.".into()),
                                },
                                None => Ok((format!("SELECTIONAREA = {}", if self.model_space.selection_area { 1 } else { 0 }), false)),
                            },
                            "SELECTIONAREAOPACITY" => match &value {
                                Some(v) => match v.parse::<u8>() {
                                    Ok(op) if op <= 100 => {
                                        self.model_space.selection_opacity = op;
                                        self.sync_model_space_theme(false);
                                        Ok((format!("SELECTIONAREAOPACITY = {op}"), true))
                                    }
                                    _ => Err("SETVAR: integer from 0 to 100 required.".into()),
                                },
                                None => Ok((format!("SELECTIONAREAOPACITY = {}", self.model_space.selection_opacity), false)),
                            },
                            "SELECTIONEFFECT" => match &value {
                                Some(v) => match v.as_str() {
                                    "0" => {
                                        self.model_space.selection_effect = false;
                                        self.sync_model_space_theme(false);
                                        Ok(("SELECTIONEFFECT = 0".to_string(), true))
                                    }
                                    "1" => {
                                        self.model_space.selection_effect = true;
                                        self.sync_model_space_theme(false);
                                        Ok(("SELECTIONEFFECT = 1".to_string(), true))
                                    }
                                    _ => Err("SETVAR: 0 or 1 required.".into()),
                                },
                                None => Ok((format!("SELECTIONEFFECT = {}", if self.model_space.selection_effect { 1 } else { 0 }), false)),
                            },
                            "SELECTIONEFFECTCOLOR" => match &value {
                                Some(v) => match v.parse::<u8>() {
                                    Ok(color) => {
                                        self.model_space.selection_highlight_color = color;
                                        self.sync_model_space_theme(false);
                                        Ok((format!("SELECTIONEFFECTCOLOR = {color}"), true))
                                    }
                                    _ => Err("SETVAR: integer from 0 (Theme) to 255 required.".into()),
                                },
                                None => Ok((format!("SELECTIONEFFECTCOLOR = {}", self.model_space.selection_highlight_color), false)),
                            },
                            "WINDOWSAREACOLOR" | "WINDOWAREACOLOR" => match &value {
                                Some(v) => match v.parse::<u8>() {
                                    Ok(color) => {
                                        self.model_space.selection_window_color = color;
                                        self.sync_model_space_theme(false);
                                        Ok((format!("WINDOWSAREACOLOR = {color}"), true))
                                    }
                                    _ => Err("SETVAR: integer from 0 (Theme) to 255 required.".into()),
                                },
                                None => Ok((format!("WINDOWSAREACOLOR = {}", self.model_space.selection_window_color), false)),
                            },
                            "CROSSINGAREACOLOR" => match &value {
                                Some(v) => match v.parse::<u8>() {
                                    Ok(color) => {
                                        self.model_space.selection_crossing_color = color;
                                        self.sync_model_space_theme(false);
                                        Ok((format!("CROSSINGAREACOLOR = {color}"), true))
                                    }
                                    _ => Err("SETVAR: integer from 0 (Theme) to 255 required.".into()),
                                },
                                None => Ok((format!("CROSSINGAREACOLOR = {}", self.model_space.selection_crossing_color), false)),
                            },
                            "SELECTIONPREVIEW" => match &value {
                                Some(v) => match v.parse::<u8>() {
                                    Ok(mode @ 0..=3) => {
                                        self.model_space.selection_preview = mode;
                                        Ok((format!("SELECTIONPREVIEW = {mode}"), true))
                                    }
                                    _ => Err("SETVAR: integer from 0 to 3 required.".into()),
                                },
                                None => Ok((format!("SELECTIONPREVIEW = {}", self.model_space.selection_preview), false)),
                            },
                            "GRIPSIZE" => match &value {
                                Some(v) => match v.parse::<u8>() {
                                    Ok(size @ 1..=25) => {
                                        self.model_space.grip_size = size;
                                        self.sync_model_space_theme(false);
                                        Ok((format!("GRIPSIZE = {size}"), true))
                                    }
                                    _ => Err("SETVAR: integer from 1 to 25 required.".into()),
                                },
                                None => Ok((format!("GRIPSIZE = {}", self.model_space.grip_size), false)),
                            },
                            "GROUPDISPLAYMODE" => match &value {
                                Some(v) => match v.parse::<i32>() {
                                    Ok(mode @ 0..=2) => {
                                        self.group_display_mode = mode;
                                        self.refresh_selected_grips();
                                        Ok((format!("GROUPDISPLAYMODE = {mode}"), true))
                                    }
                                    _ => Err("Requires an integer between 0 and 2.".into()),
                                },
                                None => Ok((
                                    format!("GROUPDISPLAYMODE = {}", self.group_display_mode),
                                    false,
                                )),
                            },
                            "GRIPOBJLIMIT" => match &value {
                                Some(v) => match v.parse::<i32>() {
                                    Ok(limit @ 0..=32767) => {
                                        self.grip_object_limit = limit;
                                        Ok((format!("GRIPOBJLIMIT = {limit}"), true))
                                    }
                                    _ => Err(
                                        "SETVAR: integer from 0 to 32767 required (0 = no limit)."
                                            .into(),
                                    ),
                                },
                                None => Ok((
                                    format!("GRIPOBJLIMIT = {}", self.grip_object_limit),
                                    false,
                                )),
                            },
                            "GRIPCOLOR" => match &value {
                                Some(v) => match v.parse::<u8>() {
                                    Ok(color) => {
                                        self.model_space.grip_color = color;
                                        self.sync_model_space_theme(false);
                                        Ok((format!("GRIPCOLOR = {color}"), true))
                                    }
                                    _ => Err("SETVAR: integer from 0 (Theme) to 255 required.".into()),
                                },
                                None => Ok((format!("GRIPCOLOR = {}", self.model_space.grip_color), false)),
                            },
                            "GRIPHOT" => match &value {
                                Some(v) => match v.parse::<u8>() {
                                    Ok(color) => {
                                        self.model_space.grip_hot = color;
                                        self.sync_model_space_theme(false);
                                        Ok((format!("GRIPHOT = {color}"), true))
                                    }
                                    _ => Err("SETVAR: integer from 0 (Theme) to 255 required.".into()),
                                },
                                None => Ok((format!("GRIPHOT = {}", self.model_space.grip_hot), false)),
                            },
                            "GRIPHOVER" => match &value {
                                Some(v) => match v.parse::<u8>() {
                                    Ok(color) => {
                                        self.model_space.grip_hover = color;
                                        self.sync_model_space_theme(false);
                                        Ok((format!("GRIPHOVER = {color}"), true))
                                    }
                                    _ => Err("SETVAR: integer from 0 (Theme) to 255 required.".into()),
                                },
                                None => Ok((format!("GRIPHOVER = {}", self.model_space.grip_hover), false)),
                            },
                            // Typed and shown in the drawing's angular units (AUNITS);
                            // the snap grid itself works in degrees.
                            "SNAPANG" => {
                                crate::entities::common::set_unit_context(
                                    crate::entities::common::UnitContext::from_header(
                                        &self.tabs[i].scene.document.header,
                                    ),
                                );
                                let shown = |degrees: f32| {
                                    crate::entities::common::format_angle((degrees as f64).to_radians())
                                };
                                match &value {
                                    Some(v) => match crate::entities::common::parse_angle(v) {
                                        Some(angle) if angle.is_finite() => {
                                            self.snap_angle_deg =
                                                (angle.to_degrees() as f32).rem_euclid(360.0);
                                            Ok((format!("SNAPANG = {}", shown(self.snap_angle_deg)), true))
                                        }
                                        _ => Err("SETVAR: finite numeric value required.".into()),
                                    },
                                    None => Ok((format!("SNAPANG = {}", shown(self.snap_angle_deg)), false)),
                                }
                            }
                            // Global (not stored in the drawing): fill vs. hollow
                            // TrueType text. The active tab re-tessellates below.
                            "TEXTFILL" => match &value {
                                Some(v) => parse_bool(v)
                                    .map(|b| {
                                        crate::scene::text::sdf_atlas::set_textfill(b);
                                        (format!("TEXTFILL = {}", b as i32), true)
                                    })
                                    .ok_or_else(|| "SETVAR: 0 or 1 required.".into()),
                                None => Ok((
                                    format!(
                                        "TEXTFILL = {}",
                                        crate::scene::text::sdf_atlas::textfill() as i32
                                    ),
                                    false,
                                )),
                            },
                            "CLIPROMPTLINES" => match &value {
                                Some(v) => match v.parse::<i32>() {
                                    Ok(n) if (0..=50).contains(&n) => {
                                        self.cliprompt_lines = n;
                                        self.command_line.set_cliprompt_lines(n as u8);
                                        Ok((format!("CLIPROMPTLINES = {n}"), true))
                                    }
                                    _ => Err("SETVAR: integer from 0 to 50 required.".into()),
                                },
                                None => Ok((
                                    format!("CLIPROMPTLINES = {}", self.cliprompt_lines),
                                    false,
                                )),
                            },
                            "COMMANDLINEFADETIME" => match &value {
                                Some(v) => match v.parse::<i32>() {
                                    Ok(n) if (0..=60000).contains(&n) => {
                                        self.commandline_fade_ms = n;
                                        self.command_line.set_commandline_fade_ms(n as u32);
                                        Ok((format!("COMMANDLINEFADETIME = {n}"), true))
                                    }
                                    _ => Err("SETVAR: integer from 0 to 60000 required.".into()),
                                },
                                None => Ok((
                                    format!("COMMANDLINEFADETIME = {}", self.commandline_fade_ms),
                                    false,
                                )),
                            },
                            "ATTREQ" => match &value {
                                Some(v) => parse_bool(v)
                                    .map(|b| {
                                        h.attribute_request = b;
                                        (format!("ATTREQ = {}", b as i32), true)
                                    })
                                    .ok_or_else(|| "SETVAR: 0 or 1 required.".into()),
                                None => {
                                    Ok((format!("ATTREQ = {}", h.attribute_request as i32), false))
                                }
                            },
                            "ATTDIA" => match &value {
                                Some(v) => parse_bool(v)
                                    .map(|b| {
                                        h.attribute_dialog = b;
                                        (format!("ATTDIA = {}", b as i32), true)
                                    })
                                    .ok_or_else(|| "SETVAR: 0 or 1 required.".into()),
                                None => {
                                    Ok((format!("ATTDIA = {}", h.attribute_dialog as i32), false))
                                }
                            },
                            "DIMASSOC" => match &value {
                                Some(v) => v
                                    .parse::<i16>()
                                    .map(|x| {
                                        h.dimension_associativity = x;
                                        (format!("DIMASSOC = {x}"), true)
                                    })
                                    .map_err(|_| "SETVAR: integer value required.".into()),
                                None => {
                                    Ok((format!("DIMASSOC = {}", h.dimension_associativity), false))
                                }
                            },
                            // ANGBASE is typed and shown in the drawing's angular
                            // units (AUNITS); it is stored in radians.
                            "ANGBASE" => {
                                crate::entities::common::set_unit_context(
                                    crate::entities::common::UnitContext::from_header(h),
                                );
                                match &value {
                                    Some(v) => crate::entities::common::parse_angle(v)
                                        .map(|x| {
                                            h.angle_base = x;
                                            (
                                                format!(
                                                    "ANGBASE = {}",
                                                    crate::entities::common::format_angle(x)
                                                ),
                                                true,
                                            )
                                        })
                                        .ok_or_else(|| "SETVAR: angle value required.".into()),
                                    None => Ok((
                                        format!(
                                            "ANGBASE = {}",
                                            crate::entities::common::format_angle(h.angle_base)
                                        ),
                                        false,
                                    )),
                                }
                            }
                            "ANGDIR" => match &value {
                                Some(v) => v
                                    .parse::<i16>()
                                    .map(|x| {
                                        h.angle_direction = x;
                                        (format!("ANGDIR = {x}"), true)
                                    })
                                    .map_err(|_| "SETVAR: integer value required.".into()),
                                None => Ok((format!("ANGDIR = {}", h.angle_direction), false)),
                            },
                            "REGENMODE" => match &value {
                                Some(v) => parse_bool(v)
                                    .map(|b| {
                                        h.regen_mode = b;
                                        (format!("REGENMODE = {}", b as i32), true)
                                    })
                                    .ok_or_else(|| "SETVAR: 0 or 1 required.".into()),
                                None => Ok((format!("REGENMODE = {}", h.regen_mode as i32), false)),
                            },
                            "BLIPMODE" => match &value {
                                Some(v) => parse_bool(v)
                                    .map(|b| {
                                        h.blip_mode = b;
                                        (format!("BLIPMODE = {}", b as i32), true)
                                    })
                                    .ok_or_else(|| "SETVAR: 0 or 1 required.".into()),
                                None => Ok((format!("BLIPMODE = {}", h.blip_mode as i32), false)),
                            },
                            "SPLFRAME" => match &value {
                                Some(v) => parse_bool(v)
                                    .map(|b| {
                                        h.spline_frame = b;
                                        (format!("SPLFRAME = {}", b as i32), true)
                                    })
                                    .ok_or_else(|| "SETVAR: 0 or 1 required.".into()),
                                None => {
                                    Ok((format!("SPLFRAME = {}", h.spline_frame as i32), false))
                                }
                            },
                            "DELOBJ" => match &value {
                                Some(v) => v
                                    .parse::<i16>()
                                    .ok()
                                    .filter(|value| (0..=3).contains(value))
                                    .map(|value| {
                                        (format!("DELOBJ = {value}"), true)
                                    })
                                    .ok_or_else(|| "SETVAR: integer from 0 to 3 required.".into()),
                                None => Ok((
                                    format!("DELOBJ = {current_delete_objects}"),
                                    false,
                                )),
                            },
                            "OFFSETGAPTYPE" => match &value {
                                Some(v) => v
                                    .parse::<i16>()
                                    .ok()
                                    .filter(|value| (0..=2).contains(value))
                                    .map(|value| (format!("OFFSETGAPTYPE = {value}"), true))
                                    .ok_or_else(|| "SETVAR: integer from 0 to 2 required.".into()),
                                None => Ok((
                                    format!("OFFSETGAPTYPE = {current_offset_gap_type}"),
                                    false,
                                )),
                            },
                            "PLINEGEN" => match &value {
                                Some(v) => parse_bool(v)
                                    .map(|b| {
                                        h.polyline_linetype_generation = b;
                                        (format!("PLINEGEN = {}", b as i32), true)
                                    })
                                    .ok_or_else(|| "SETVAR: 0 or 1 required.".into()),
                                None => Ok((
                                    format!("PLINEGEN = {}", h.polyline_linetype_generation as i32),
                                    false,
                                )),
                            },
                            "PSLTSCALE" => match &value {
                                Some(v) => parse_bool(v)
                                    .map(|b| {
                                        h.paper_space_linetype_scaling = b;
                                        (format!("PSLTSCALE = {}", b as i32), true)
                                    })
                                    .ok_or_else(|| "SETVAR: 0 or 1 required.".into()),
                                None => Ok((
                                    format!(
                                        "PSLTSCALE = {}",
                                        h.paper_space_linetype_scaling as i32
                                    ),
                                    false,
                                )),
                            },
                            // MSLTSCALE is 0 or 1 only, as AutoCAD answers it. The
                            // value lives in the variable dictionary; the changed
                            // branch below writes it there.
                            "MSLTSCALE" => match &value {
                                Some(v) => match v.trim() {
                                    "0" | "1" => {
                                        let on = v.trim() == "1";
                                        h.model_space_linetype_scaling = on;
                                        Ok((format!("MSLTSCALE = {}", on as i32), true))
                                    }
                                    _ => Err("Requires 0 or 1 only.".into()),
                                },
                                None => Ok((
                                    format!(
                                        "MSLTSCALE = {}",
                                        h.model_space_linetype_scaling as i32
                                    ),
                                    false,
                                )),
                            },
                            "DISPSILH" => match &value {
                                Some(v) => parse_bool(v)
                                    .map(|b| {
                                        h.display_silhouette = b;
                                        (format!("DISPSILH = {}", b as i32), true)
                                    })
                                    .ok_or_else(|| "SETVAR: 0 or 1 required.".into()),
                                None => Ok((
                                    format!("DISPSILH = {}", h.display_silhouette as i32),
                                    false,
                                )),
                            },
                            "WORLDVIEW" => match &value {
                                Some(v) => parse_bool(v)
                                    .map(|b| {
                                        h.world_view = b;
                                        (format!("WORLDVIEW = {}", b as i32), true)
                                    })
                                    .ok_or_else(|| "SETVAR: 0 or 1 required.".into()),
                                None => Ok((format!("WORLDVIEW = {}", h.world_view as i32), false)),
                            },
                            "LIMCHECK" => match &value {
                                Some(v) => parse_bool(v)
                                    .map(|b| {
                                        h.limit_check = b;
                                        (format!("LIMCHECK = {}", b as i32), true)
                                    })
                                    .ok_or_else(|| "SETVAR: 0 or 1 required.".into()),
                                None => Ok((format!("LIMCHECK = {}", h.limit_check as i32), false)),
                            },
                            "DRAGMODE" => match &value {
                                Some(v) => v
                                    .parse::<i16>()
                                    .map(|x| {
                                        h.drag_mode = x;
                                        (format!("DRAGMODE = {x}"), true)
                                    })
                                    .map_err(|_| "SETVAR: integer value required.".into()),
                                None => Ok((format!("DRAGMODE = {}", h.drag_mode), false)),
                            },
                            // The unit variables take only the values UNITS SET
                            // takes; an out-of-range value is refused, not clamped.
                            "LUNITS" => match &value {
                                Some(v) => v
                                    .parse::<i16>()
                                    .map_err(|_| "SETVAR: integer value required.".to_string())
                                    .and_then(|x| {
                                        if LINEAR_FORMAT_RANGE.contains(&x) {
                                            h.linear_unit_format = x;
                                            Ok((format!("LUNITS = {x}"), true))
                                        } else {
                                            Err("SETVAR: value out of range (LUNITS takes 1 to 5).".to_string())
                                        }
                                    }),
                                None => Ok((format!("LUNITS = {}", h.linear_unit_format), false)),
                            },
                            "LUPREC" => match &value {
                                Some(v) => v
                                    .parse::<i16>()
                                    .map_err(|_| "SETVAR: integer value required.".to_string())
                                    .and_then(|x| {
                                        if UNIT_PRECISION_RANGE.contains(&x) {
                                            h.linear_unit_precision = x;
                                            Ok((format!("LUPREC = {x}"), true))
                                        } else {
                                            Err("SETVAR: value out of range (LUPREC takes 0 to 8).".to_string())
                                        }
                                    }),
                                None => {
                                    Ok((format!("LUPREC = {}", h.linear_unit_precision), false))
                                }
                            },
                            "AUNITS" => match &value {
                                Some(v) => v
                                    .parse::<i16>()
                                    .map_err(|_| "SETVAR: integer value required.".to_string())
                                    .and_then(|x| {
                                        if ANGULAR_FORMAT_RANGE.contains(&x) {
                                            h.angular_unit_format = x;
                                            Ok((format!("AUNITS = {x}"), true))
                                        } else {
                                            Err("SETVAR: value out of range (AUNITS takes 0 to 4).".to_string())
                                        }
                                    }),
                                None => Ok((format!("AUNITS = {}", h.angular_unit_format), false)),
                            },
                            "AUPREC" => match &value {
                                Some(v) => v
                                    .parse::<i16>()
                                    .map_err(|_| "SETVAR: integer value required.".to_string())
                                    .and_then(|x| {
                                        if UNIT_PRECISION_RANGE.contains(&x) {
                                            h.angular_unit_precision = x;
                                            Ok((format!("AUPREC = {x}"), true))
                                        } else {
                                            Err("SETVAR: value out of range (AUPREC takes 0 to 8).".to_string())
                                        }
                                    }),
                                None => {
                                    Ok((format!("AUPREC = {}", h.angular_unit_precision), false))
                                }
                            },
                            // Any finite length: a negative thickness or elevation is legal.
                            "THICKNESS" => match &value {
                                Some(v) => v
                                    .parse::<f64>()
                                    .ok()
                                    .filter(|x| x.is_finite())
                                    .map(|x| {
                                        h.thickness = x;
                                        (format!("THICKNESS = {x}"), true)
                                    })
                                    .ok_or_else(|| "SETVAR: finite numeric value required.".into()),
                                None => Ok((format!("THICKNESS = {}", h.thickness), false)),
                            },
                            "ELEVATION" => match &value {
                                Some(v) => v
                                    .parse::<f64>()
                                    .ok()
                                    .filter(|x| x.is_finite())
                                    .map(|x| {
                                        h.elevation = x;
                                        (format!("ELEVATION = {x}"), true)
                                    })
                                    .ok_or_else(|| "SETVAR: finite numeric value required.".into()),
                                None => Ok((format!("ELEVATION = {}", h.elevation), false)),
                            },
                            "INSUNITS" => match &value {
                                Some(v) => v
                                    .parse::<i16>()
                                    .map(|x| {
                                        h.insertion_units = x;
                                        (format!("INSUNITS = {x}"), true)
                                    })
                                    .map_err(|_| "SETVAR: integer value required.".into()),
                                None => Ok((format!("INSUNITS = {}", h.insertion_units), false)),
                            },
                            "SPLINETYPE" => match &value {
                                Some(v) => v
                                    .parse::<i16>()
                                    .map(|x| {
                                        h.spline_type = x;
                                        (format!("SPLINETYPE = {x}"), true)
                                    })
                                    .map_err(|_| "SETVAR: integer value required.".into()),
                                None => Ok((format!("SPLINETYPE = {}", h.spline_type), false)),
                            },
                            "ISOLINES" => match &value {
                                Some(v) => v
                                    .parse::<i16>()
                                    .map(|x| {
                                        // Stored values stay inside the range
                                        // the Options slider can ask for; the
                                        // consumption sites clamp again for
                                        // file-sourced headers.
                                        let x = x.clamp(
                                            0,
                                            crate::entities::solid3d::MAX_HEADER_ISOLINES,
                                        );
                                        h.isolines = x;
                                        (format!("ISOLINES = {x}"), true)
                                    })
                                    .map_err(|_| "SETVAR: integer value required.".into()),
                                None => Ok((format!("ISOLINES = {}", h.isolines), false)),
                            },
                            "DIMASO" => match &value {
                                Some(v) => parse_bool(v)
                                    .map(|b| {
                                        h.associate_dimensions = b;
                                        (format!("DIMASO = {}", b as i32), true)
                                    })
                                    .ok_or_else(|| "SETVAR: 0 or 1 required.".into()),
                                None => Ok((
                                    format!("DIMASO = {}", h.associate_dimensions as i32),
                                    false,
                                )),
                            },
                            "DIMSHO" => match &value {
                                Some(v) => parse_bool(v)
                                    .map(|b| {
                                        h.update_dimensions_while_dragging = b;
                                        (format!("DIMSHO = {}", b as i32), true)
                                    })
                                    .ok_or_else(|| "SETVAR: 0 or 1 required.".into()),
                                None => Ok((
                                    format!(
                                        "DIMSHO = {}",
                                        h.update_dimensions_while_dragging as i32
                                    ),
                                    false,
                                )),
                            },
                            "QTEXTMODE" => match &value {
                                Some(v) => parse_bool(v)
                                    .map(|b| {
                                        h.quick_text_mode = b;
                                        (format!("QTEXTMODE = {}", b as i32), true)
                                    })
                                    .ok_or_else(|| "SETVAR: 0 or 1 required.".into()),
                                None => {
                                    Ok((format!("QTEXTMODE = {}", h.quick_text_mode as i32), false))
                                }
                            },
                            "PLIMCHECK" => match &value {
                                Some(v) => parse_bool(v)
                                    .map(|b| {
                                        h.paper_space_limit_check = b;
                                        (format!("PLIMCHECK = {}", b as i32), true)
                                    })
                                    .ok_or_else(|| "SETVAR: 0 or 1 required.".into()),
                                None => Ok((
                                    format!("PLIMCHECK = {}", h.paper_space_limit_check as i32),
                                    false,
                                )),
                            },
                            "VISRETAIN" => match &value {
                                Some(v) => parse_bool(v)
                                    .map(|b| {
                                        h.retain_xref_visibility = b;
                                        (format!("VISRETAIN = {}", b as i32), true)
                                    })
                                    .ok_or_else(|| "SETVAR: 0 or 1 required.".into()),
                                None => Ok((
                                    format!("VISRETAIN = {}", h.retain_xref_visibility as i32),
                                    false,
                                )),
                            },
                            "USRTIMER" => match &value {
                                Some(v) => parse_bool(v)
                                    .map(|b| {
                                        h.user_timer = b;
                                        (format!("USRTIMER = {}", b as i32), true)
                                    })
                                    .ok_or_else(|| "SETVAR: 0 or 1 required.".into()),
                                None => Ok((format!("USRTIMER = {}", h.user_timer as i32), false)),
                            },
                            "ATTMODE" => match &value {
                                Some(v) => v
                                    .parse::<i16>()
                                    .map(|x| {
                                        h.attribute_visibility = x;
                                        (format!("ATTMODE = {x}"), true)
                                    })
                                    .map_err(|_| "SETVAR: integer value required.".into()),
                                None => {
                                    Ok((format!("ATTMODE = {}", h.attribute_visibility), false))
                                }
                            },
                            "COORDS" => match &value {
                                Some(v) => v
                                    .parse::<i16>()
                                    .map(|x| {
                                        h.coords_mode = x;
                                        (format!("COORDS = {x}"), true)
                                    })
                                    .map_err(|_| "SETVAR: integer value required.".into()),
                                None => Ok((format!("COORDS = {}", h.coords_mode), false)),
                            },
                            "OSMODE" => match &value {
                                Some(v) => v
                                    .parse::<i32>()
                                    .map(|x| {
                                        h.object_snap_mode = x;
                                        (format!("OSMODE = {x}"), true)
                                    })
                                    .map_err(|_| "SETVAR: integer value required.".into()),
                                None => Ok((format!("OSMODE = {}", h.object_snap_mode), false)),
                            },
                            // 0 none, 1 group selection, 2 associative hatch, 3 both.
                            "PICKSTYLE" => match &value {
                                Some(v) => match v.parse::<i16>() {
                                    Ok(x @ 0..=3) => {
                                        h.pick_style = x;
                                        Ok((format!("PICKSTYLE = {x}"), true))
                                    }
                                    _ => Err("Requires an integer between 0 and 3.".into()),
                                },
                                None => Ok((format!("PICKSTYLE = {}", h.pick_style), false)),
                            },
                            "SPLINESEGS" => match &value {
                                Some(v) => v
                                    .parse::<i16>()
                                    .map(|x| {
                                        h.spline_segments = x;
                                        (format!("SPLINESEGS = {x}"), true)
                                    })
                                    .map_err(|_| "SETVAR: integer value required.".into()),
                                None => Ok((format!("SPLINESEGS = {}", h.spline_segments), false)),
                            },
                            "SURFU" => match &value {
                                Some(v) => match v.parse::<i16>() {
                                    Ok(x @ 0..=200) => {
                                        h.surface_u_density = x;
                                        Ok((format!("SURFU = {x}"), true))
                                    }
                                    Ok(_) => Err("SETVAR: value must be between 0 and 200.".into()),
                                    Err(_) => Err("SETVAR: integer value required.".into()),
                                },
                                None => Ok((format!("SURFU = {}", h.surface_u_density), false)),
                            },
                            "SURFV" => match &value {
                                Some(v) => match v.parse::<i16>() {
                                    Ok(x @ 0..=200) => {
                                        h.surface_v_density = x;
                                        Ok((format!("SURFV = {x}"), true))
                                    }
                                    Ok(_) => Err("SETVAR: value must be between 0 and 200.".into()),
                                    Err(_) => Err("SETVAR: integer value required.".into()),
                                },
                                None => Ok((format!("SURFV = {}", h.surface_v_density), false)),
                            },
                            "SURFTYPE" => match &value {
                                Some(v) => match v.parse::<i16>() {
                                    Ok(x @ (5 | 6 | 8)) => {
                                        h.surface_type = x;
                                        Ok((format!("SURFTYPE = {x}"), true))
                                    }
                                    Ok(_) => Err("SETVAR: value must be 5, 6, or 8.".into()),
                                    Err(_) => Err("SETVAR: integer value required.".into()),
                                },
                                None => Ok((format!("SURFTYPE = {}", h.surface_type), false)),
                            },
                            "SHADEDGE" => match &value {
                                Some(v) => v
                                    .parse::<i16>()
                                    .map(|x| {
                                        h.shade_edge = x;
                                        (format!("SHADEDGE = {x}"), true)
                                    })
                                    .map_err(|_| "SETVAR: integer value required.".into()),
                                None => Ok((format!("SHADEDGE = {}", h.shade_edge), false)),
                            },
                            "MAXACTVP" => match &value {
                                Some(v) => parse_integer_between(v, 2..=256).map(|x| {
                                    h.max_active_viewports = x as i16;
                                    (format!("MAXACTVP = {x}"), true)
                                }),
                                None => {
                                    Ok((format!("MAXACTVP = {}", h.max_active_viewports), false))
                                }
                            },
                            "CMLJUST" => match &value {
                                Some(v) => match v.parse::<i16>() {
                                    Ok(x @ 0..=2) => {
                                        h.multiline_justification = x;
                                        Ok((format!("CMLJUST = {x}"), true))
                                    }
                                    _ => Err("SETVAR: integer value from 0 to 2 required.".into()),
                                },
                                None => {
                                    Ok((format!("CMLJUST = {}", h.multiline_justification), false))
                                }
                            },
                            "CMLSCALE" => match &value {
                                Some(v) => match v.parse::<f64>() {
                                    Ok(x) if x.is_finite() => {
                                        let changed = h.multiline_scale != x;
                                        h.multiline_scale = x;
                                        Ok((format!("CMLSCALE = {x}"), changed))
                                    }
                                    _ => Err("SETVAR: finite numeric value required.".into()),
                                },
                                None => Ok((format!("CMLSCALE = {}", h.multiline_scale), false)),
                            },
                            "CMLSTYLE" => match &value {
                                Some(_) => Err(
                                    "SETVAR: CMLSTYLE is read-only here — use the MLSTYLE command."
                                        .into(),
                                ),
                                None => Ok((format!("CMLSTYLE = {}", h.multiline_style), false)),
                            },
                            "TEXTQLTY" => match &value {
                                Some(v) => parse_integer_between(v, 0..=100).map(|x| {
                                    h.text_quality = x as i16;
                                    (format!("TEXTQLTY = {x}"), true)
                                }),
                                None => Ok((format!("TEXTQLTY = {}", h.text_quality), false)),
                            },
                            "SORTENTS" => match &value {
                                Some(v) => parse_integer_between(v, 0..=127).map(|x| {
                                    h.sort_entities = x as i16;
                                    (format!("SORTENTS = {x}"), true)
                                }),
                                None => Ok((format!("SORTENTS = {}", h.sort_entities), false)),
                            },
                            "HALOGAP" => match &value {
                                Some(v) => v
                                    .parse::<i16>()
                                    .map(|x| {
                                        h.halo_gap = x;
                                        (format!("HALOGAP = {x}"), true)
                                    })
                                    .map_err(|_| "SETVAR: integer value required.".into()),
                                None => Ok((format!("HALOGAP = {}", h.halo_gap), false)),
                            },
                            "TRACEWID" => match &value {
                                Some(v) => v
                                    .parse::<f64>()
                                    .map(|x| {
                                        h.trace_width = x;
                                        (format!("TRACEWID = {x}"), true)
                                    })
                                    .map_err(|_| "SETVAR: numeric value required.".into()),
                                None => Ok((format!("TRACEWID = {}", h.trace_width), false)),
                            },
                            "SKETCHINC" => match &value {
                                Some(v) => match v.parse::<f64>() {
                                    Ok(x) if x.is_finite() && x > 0.0 => {
                                        let changed = h.sketch_increment != x;
                                        h.sketch_increment = x;
                                        Ok((format!("SKETCHINC = {x}"), changed))
                                    }
                                    _ => Err("SETVAR: positive numeric value required.".into()),
                                },
                                None => Ok((format!("SKETCHINC = {}", h.sketch_increment), false)),
                            },
                            "SKPOLY" => match &value {
                                Some(v) => match v.parse::<i16>() {
                                    Ok(x @ 0..=2) => {
                                        let changed = h.sketch_type != x;
                                        h.sketch_type = x;
                                        Ok((format!("SKPOLY = {x}"), changed))
                                    }
                                    _ => Err("SETVAR: integer value from 0 to 2 required.".into()),
                                },
                                None => Ok((format!("SKPOLY = {}", h.sketch_type), false)),
                            },
                            "SKTOLERANCE" => match &value {
                                Some(v) => match v.parse::<f64>() {
                                    Ok(x) if x.is_finite() && (0.0..=1.0).contains(&x) => {
                                        let changed = h.sketch_tolerance != x;
                                        h.sketch_tolerance = x;
                                        Ok((format!("SKTOLERANCE = {x}"), changed))
                                    }
                                    _ => Err("SETVAR: numeric value from 0 to 1 required.".into()),
                                },
                                None => Ok((
                                    format!("SKTOLERANCE = {}", h.sketch_tolerance),
                                    false,
                                )),
                            },
                            // FILLET and CHAMFER sizes, kept in the drawing.
                            "FILLETRAD" | "CHAMFERA" | "CHAMFERB" | "CHAMFERC" => {
                                let field = match name.as_str() {
                                    "FILLETRAD" => &mut h.fillet_radius,
                                    "CHAMFERA" => &mut h.chamfer_distance_a,
                                    "CHAMFERB" => &mut h.chamfer_distance_b,
                                    _ => &mut h.chamfer_length,
                                };
                                match &value {
                                    Some(v) => match v.parse::<f64>() {
                                        Ok(x) if x.is_finite() && x >= 0.0 => {
                                            let changed = *field != x;
                                            *field = x;
                                            Ok((format!("{name} = {x}"), changed))
                                        }
                                        _ => Err(crate::tf!("SETVAR: {name} needs a number from 0 up.", name = name).into_owned().into()),
                                    },
                                    None => Ok((format!("{name} = {}", *field), false)),
                                }
                            }
                            // CHAMFERD is an angle: typed and shown in the drawing's angle units.
                            "CHAMFERD" => {
                                crate::entities::common::set_unit_context(
                                    crate::entities::common::UnitContext::from_header(h),
                                );
                                match &value {
                                    Some(v) => crate::entities::common::parse_angle(v)
                                        .filter(|x| x.is_finite())
                                        .map(|x| {
                                            let changed = h.chamfer_angle != x;
                                            h.chamfer_angle = x;
                                            (
                                                format!(
                                                    "CHAMFERD = {}",
                                                    crate::entities::common::format_angle(x)
                                                ),
                                                changed,
                                            )
                                        })
                                        .ok_or_else(|| "SETVAR: angle value required.".into()),
                                    None => Ok((
                                        format!(
                                            "CHAMFERD = {}",
                                            crate::entities::common::format_angle(h.chamfer_angle)
                                        ),
                                        false,
                                    )),
                                }
                            }
                            "CLAYER" => match &value {
                                Some(_) => Err(
                                    "SETVAR: CLAYER is read-only here — use the CLAYER command."
                                        .into(),
                                ),
                                None => Ok((format!("CLAYER = {}", h.current_layer_name), false)),
                            },
                            "CELTYPE" => match &value {
                                Some(_) => {
                                    Err("SETVAR: CELTYPE is read-only here — use LINETYPE SET."
                                        .into())
                                }
                                None => {
                                    Ok((format!("CELTYPE = {}", h.current_linetype_name), false))
                                }
                            },
                            "TEXTSTYLE" => match &value {
                                Some(_) => Err(
                                    "SETVAR: TEXTSTYLE is read-only here — use the STYLE command."
                                        .into(),
                                ),
                                None => Ok((
                                    format!("TEXTSTYLE = {}", h.current_text_style_name),
                                    false,
                                )),
                            },
                            // The dimension variables act on the current dimension style.
                            _ => match self.setvar_dim_variable(i, &name, value.as_deref()) {
                                Some(outcome) => outcome,
                                None => {
                                    unknown_name = true;
                                    Err(crate::tf!("SETVAR: unknown variable \"{name}\".", name = name).into_owned())
                                }
                            },
                        }
                    };
                    // A word typed alone that names no variable is not SETVAR's to
                    // answer: the caller reports it as an unknown command.
                    if word_mode && unknown_name {
                        return None;
                    }
                    // A word typed alone asks for the variable's value, showing the
                    // current one as SETVAR reads it (CD1-024). A read-only variable
                    // shows its value instead of asking for one.
                    if word_mode && value.is_none() {
                        if let Ok((reading, _)) = &outcome {
                            if !setvar_read_only(&name) {
                                let current = reading
                                    .split_once(" = ")
                                    .map_or(reading.as_str(), |(_, v)| v);
                                self.command_line.push_output(&crate::tf!(
                                    "Enter new value for {name} <{current}>:",
                                    name = name,
                                    current = current
                                ));
                                self.pending_setvar = Some(name.clone());
                                return Some(self.finish_dispatch(cmd));
                            }
                        }
                    }
                    match outcome {
                        Ok((msg, changed)) => {
                            if let Some(value) = requested_delete_objects {
                                self.delete_objects = value;
                            }
                            if let Some(value) = requested_offset_gap_type {
                                self.offset_gap_type = value;
                            }
                            if name == "MSLTSCALE" && changed {
                                let doc = &mut self.tabs[i].scene.document;
                                let on = doc.header.model_space_linetype_scaling;
                                crate::io::set_drawing_variable(
                                    doc,
                                    "MSLTSCALE",
                                    if on { "1" } else { "0" },
                                );
                            }
                            if changed {
                                if matches!(
                                    name.as_str(),
                                    "ZOOMWHEEL"
                                        | "ZOOMFACTOR"
                                        | "SHORTCUTMENU"
                                        | "SHORTCUTMENUDURATION"
                                        | "CURSORSIZE"
                                        | "PICKBOX"
                                        | "PICKFIRST"
                                        | "PICKAUTO"
                                        | "ARRAYASSOCIATIVITY"
                                        | "APERTURE"
                                        | "POLARMODE"
                                        | "POLARADDANG"
                                        | "CURSORTYPE"
                                        | "SNAPANG"
                                        | "CLIPROMPTLINES"
                                        | "COMMANDLINEFADETIME"
                                        | "COLORTHEME"
                                        | "SELECTIONAREA"
                                        | "SELECTIONAREAOPACITY"
                                        | "SELECTIONEFFECT"
                                        | "SELECTIONEFFECTCOLOR"
                                        | "WINDOWSAREACOLOR"
                                        | "WINDOWAREACOLOR"
                                        | "CROSSINGAREACOLOR"
                                        | "SELECTIONPREVIEW"
                                        | "GRIPSIZE"
                                        | "GRIPCOLOR"
                                        | "GRIPHOT"
                                        | "GRIPHOVER"
                                        | "GRIPOBJLIMIT"
                                        | "GROUPDISPLAYMODE"
                                        | "DELOBJ"
                                        // The snap spacing is kept in the user settings too. The
                                        // object-snap variables the engine holds for the session
                                        // are not part of the drawing either.
                                        | "SNAPUNIT"
                                        | "OSNAPZ"
                                        | "OSNAPCOORD"
                                        | "AUTOSNAP"
                                        | "TRACKPATH"
                                        | "OSNAPANGLE"
                                        | "OFFSETGAPTYPE"
                                        // App-level, not part of the drawing:
                                        // it lives in a process global and is
                                        // snapshotted into the settings file.
                                        // Without this it marked the drawing
                                        // modified instead of persisting.
                                        | "TEXTFILL"
                                        | "DYNMODE"
                                        // Profile settings (AutoCAD keeps them with the user,
                                        // not the drawing): the new-layout viewport and the
                                        // view turn with a rotated viewport.
                                        | "LAYOUTCREATEVIEWPORT"
                                        | "VPROTATEASSOC"
                                        | "FILEDIA"
                                        | "CMDECHO"
                                        | "EXPERT"
                                        | "CMDDIA"
                                ) {
                                    self.persist_settings_if_changed();
                                } else {
                                    self.tabs[i].dirty = true;
                                }
                                if name == "FILLMODE" {
                                    self.tabs[i].scene.bump_geometry();
                                }
                                if matches!(name.as_str(), "PSLTSCALE" | "PLIMCHECK") {
                                    self.tabs[i].scene.persist_current_layout_state();
                                }
                                self.command_line.push_output(&msg);
                            } else if value.is_some()
                                || crate::modules::draw::defaults::inquiry_variable_read_only(&name)
                            {
                                // A typed value equal to the current one changes nothing
                                // and asks nothing: echo the setting and leave no prompt
                                // waiting for the next line.
                                self.command_line.push_output(&msg);
                            } else {
                                // Queried with no value (`changed == false`):
                                // prompt for a new value on the next line instead
                                // of only echoing the current one. Enter keeps it.
                                let current = msg.split('=').nth(1).map(str::trim).unwrap_or("");
                                self.command_line.push_output(
                                    crate::tf!(
                                        "Enter new value for {name} <{current}>:",
                                        name = name,
                                        current = current
                                    )
                                    .as_ref(),
                                );
                                self.pending_setvar = Some(name.clone());
                            }
                        }
                        Err(e) => self.command_line.push_error(&e),
                    }
                    // TEXTFILL reset the glyph atlas; re-tessellate so text picks
                    // up the re-baked filled / hollow tiles.
                    if name == "TEXTFILL" {
                        self.invalidate_text_everywhere();
                    }
                    // LTSCALE scales the dash pattern baked into every wire, and
                    // PDMODE / PDSIZE decide the point glyph built at tessellation
                    // time. Their own commands invalidate for exactly that reason;
                    // reaching the same variable through SETVAR has to do it too,
                    // or the drawing keeps rendering the old value until some
                    // unrelated edit happens to rebuild it.
                    if name == "LTSCALE" {
                        self.tabs[i].scene.bump_geometry();
                    }
                    if name == "PDMODE" || name == "PDSIZE" {
                        self.tabs[i].scene.invalidate_point_dependencies();
                    }
                    if matches!(name.as_str(), "LUNITS" | "LUPREC" | "AUNITS" | "AUPREC") {
                        crate::entities::common::set_unit_context(
                            crate::entities::common::UnitContext::from_header(
                                &self.tabs[i].scene.document.header,
                            ),
                        );
                    }
                    // ORTHOMODE / OSMODE set the header directly; mirror them into
                    // the live Ortho / running OSNAP so the constraint + status
                    // bar follow and the save-time stamp doesn't revert them.
                    if name == "ORTHOMODE" {
                        self.ortho_mode = self.tabs[i].scene.document.header.ortho_mode;
                        if self.ortho_mode {
                            self.polar_mode = false;
                        }
                    }
                    if name == "OSMODE" {
                        let (modes, en) = crate::app::settings::snaps_from_osmode(
                            self.tabs[i].scene.document.header.object_snap_mode,
                        );
                        self.snapper.enabled = modes.into_iter().collect();
                        self.snapper.snap_enabled = en;
                        // The OSNAP set is app-level (no modern-DWG file slot).
                        self.persist_settings_if_changed();
                    }
                    // Drafting settings change what the running command's pointer
                    // resolves to and how its typed values read: resolve it once.
                    if matches!(
                        name.as_str(),
                        "ANGBASE"
                            | "ANGDIR"
                            | "LUNITS"
                            | "LUPREC"
                            | "AUNITS"
                            | "AUPREC"
                            | "ORTHOMODE"
                            | "OSMODE"
                            | "SNAPUNIT"
                    ) {
                        self.refresh_command_pointer();
                    }
                }
            }

            // ── FINDNONPURGEABLE — list named objects still in use ───────
            // Reports the layers, linetypes, text styles and blocks that are
            // referenced by objects, and therefore cannot be purged — so it is
            // clear why PURGE leaves them behind. Read-only.
            "FINDNONPURGEABLE" => {
                use rustc_hash::FxHashSet;
                let mut layers: FxHashSet<String> = FxHashSet::default();
                let mut linetypes: FxHashSet<String> = FxHashSet::default();
                let mut styles: FxHashSet<String> = FxHashSet::default();
                let mut blocks: FxHashSet<String> = FxHashSet::default();
                {
                    let doc = &self.tabs[i].scene.document;
                    for e in doc.entities() {
                        let l = &e.common().layer;
                        if !l.is_empty() {
                            layers.insert(l.clone());
                        }
                        let lt = &e.common().linetype;
                        if !lt.is_empty() && lt != "ByLayer" && lt != "ByBlock" {
                            linetypes.insert(lt.clone());
                        }
                        match e {
                            codec::EntityType::Text(t) if !t.style.is_empty() => {
                                styles.insert(t.style.clone());
                            }
                            codec::EntityType::MText(t) if !t.style.is_empty() => {
                                styles.insert(t.style.clone());
                            }
                            codec::EntityType::Insert(ins) => {
                                blocks.insert(ins.block_name.clone());
                            }
                            _ => {}
                        }
                    }
                }
                let fmt = |set: FxHashSet<String>| -> String {
                    if set.is_empty() {
                        "(none)".to_string()
                    } else {
                        let mut v: Vec<_> = set.into_iter().collect();
                        v.sort();
                        v.join(", ")
                    }
                };
                self.command_line
                    .push_output(crate::t!("FINDNONPURGEABLE: named objects in use (not purgeable):").as_ref());
                self.command_line
                    .push_output(crate::tf!("  Layers: {}", fmt(layers)).as_ref());
                self.command_line
                    .push_output(crate::tf!("  Linetypes: {}", fmt(linetypes)).as_ref());
                self.command_line
                    .push_output(crate::tf!("  Text styles: {}", fmt(styles)).as_ref());
                self.command_line
                    .push_output(crate::tf!("  Blocks: {}", fmt(blocks)).as_ref());
            }

            // ── AUDIT — asks whether to fix, then checks and reports (audit.rs) ─
            "AUDIT" => return Some(self.start_audit_prompt(i)),
            cmd if cmd.starts_with("AUDIT ") => {
                return Some(self.audit_inline(i, &cmd["AUDIT ".len()..]));
            }

            // ── RENAME table entries ──────────────────────────────────────
            // Bare RENAME prompts step by step (type → old → new); the argument
            // form below both handles a fully-typed line and is the target the
            // stepped front-end dispatches to.
            "RENAME" => {
                use crate::command::RenameCommand;
                // The names each type holds now, so a misspelled old name is
                // refused at its prompt and a taken new name too.
                let doc = &self.tabs[i].scene.document;
                let names = vec![
                    ("LAYER", doc.layers.iter().map(|e| e.name.clone()).collect()),
                    ("BLOCK", self.tabs[i].scene.custom_block_names()),
                    ("STYLE", doc.text_styles.iter().map(|e| e.name.clone()).collect()),
                    ("DIMSTYLE", doc.dim_styles.iter().map(|e| e.name.clone()).collect()),
                    ("LINETYPE", doc.line_types.iter().map(|e| e.name.clone()).collect()),
                    ("UCS", doc.ucss.iter().map(|e| e.name.clone()).collect()),
                    ("VIEW", doc.views.iter().map(|e| e.name.clone()).collect()),
                ];
                let c = RenameCommand::new(names);
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            cmd if cmd.starts_with("RENAME ") => {
                // Usage: RENAME <type> <old_name> <new_name>
                // Types: LAYER BLOCK STYLE DIMSTYLE LINETYPE UCS VIEW
                // A name with spaces is quoted: RENAME LAYER "Wall Hatch" "Wall Annex".
                let parts = crate::command::split_quoted_words(cmd).unwrap_or_default();
                let type_str = parts.get(1).map(|s| s.to_uppercase()).unwrap_or_default();
                let old_name = parts.get(2).map(|s| s.trim()).unwrap_or("").to_string();
                let new_name = parts.get(3).map(|s| s.trim()).unwrap_or("").to_string();

                if type_str.is_empty() || old_name.is_empty() || new_name.is_empty() {
                    self.command_line.push_info(
                        crate::t!("Usage: RENAME <type> <old> <new>  (types: LAYER BLOCK STYLE DIMSTYLE LINETYPE UCS VIEW)").as_ref()
                    );
                } else {
                    // Snapshot BEFORE mutating (undo must restore the old
                    // name); dropped again if nothing was renamed.
                    self.push_undo_snapshot(i, "RENAME");
                    let known = matches!(
                        type_str.as_str(),
                        "LAYER"
                            | "BLOCK"
                            | "STYLE"
                            | "TEXTSTYLE"
                            | "DIMSTYLE"
                            | "LINETYPE"
                            | "LT"
                            | "UCS"
                            | "VIEW"
                    );
                    let ok = if type_str == "BLOCK" {
                        // Re-keys the record, syncs the Block marker and every
                        // INSERT reference; refuses anonymous/xref sources and
                        // invalid/taken names.
                        self.tabs[i].scene.rename_block(&old_name, &new_name)
                    } else if type_str == "LAYER" {
                        self.tabs[i].rename_layer(&old_name, &new_name)
                    } else if known {
                        rename_symbol(
                            &mut self.tabs[i].scene.document,
                            &type_str,
                            &old_name,
                            &new_name,
                        )
                    } else {
                        false
                    };
                    if ok {
                        if type_str != "LAYER" {
                            self.tabs[i].scene.bump_geometry_no_blocks();
                        }
                        if type_str == "UCS" {
                            self.tabs[i].scene.bump_ucs_epoch();
                            if let Some(active) = self.tabs[i].active_ucs.as_mut() {
                                if active.name.eq_ignore_ascii_case(&old_name) {
                                    active.name = new_name.clone();
                                    self.tabs[i].persist_active_ucs();
                                }
                            }
                        }
                        self.tabs[i].dirty = true;
                        if type_str == "LAYER" {
                            self.refresh_layer_panel();
                        }
                        self.command_line
                            .push_output(crate::tf!("RENAME: '{}' → '{}'.", old_name, new_name).as_ref());
                    } else {
                        self.discard_last_undo_entry(i);
                        if !known {
                            self.command_line.push_error(crate::tf!("RENAME: unknown type '{}'. Use LAYER BLOCK STYLE DIMSTYLE LINETYPE UCS VIEW", type_str).as_ref());
                        } else if type_str == "BLOCK" {
                            self.command_line.push_error(crate::tf!(
                                "RENAME: could not rename block '{}' — missing/anonymous/xref, or '{}' is invalid or taken.",
                                old_name, new_name
                            ).as_ref());
                        } else {
                            self.command_line.push_error(crate::tf!(
                                "RENAME: could not rename '{}' in {} — not found or protected, or '{}' is invalid or taken.",
                                old_name, type_str, new_name
                            ).as_ref());
                        }
                    }
                }
            }

            // ── System variable getters/setters ──────────────────────────────────
            // CLAYER [name]    — get or set current layer
            // TEXTSTYLE [name] — already handled above under STYLE SET
            // DIMSTYLE [name]  — get or set active dim style
            // LTSCALE [val]    — global linetype scale
            "CLAYER" => {
                use crate::command::ValuePromptCommand;
                // A layer name is typed in full, spaces kept; an unknown one is
                // refused by name and the prompt stays up.
                let layers: Vec<String> = self.tabs[i]
                    .scene
                    .document
                    .layers
                    .iter()
                    .map(|layer| layer.name.clone())
                    .collect();
                let c = ValuePromptCommand::new("CLAYER", "CLAYER  new current layer name:")
                    .with_name_check(move |typed: &str| {
                        layers
                            .iter()
                            .find(|name| name.eq_ignore_ascii_case(typed))
                            .cloned()
                            .ok_or_else(|| {
                                crate::tf!("CLAYER: layer '{}' not found.", typed).into_owned()
                            })
                    });
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            cmd if cmd.starts_with("CLAYER ") => {
                let name_arg = cmd.trim_start_matches("CLAYER").trim();
                if name_arg.is_empty() {
                    let cur = &self.tabs[i].scene.document.header.current_layer_name;
                    self.command_line
                        .push_output(crate::tf!("CLAYER = \"{cur}\"", cur = cur).as_ref());
                } else {
                    if self.set_current_layer_name(i, name_arg).is_ok() {
                        self.command_line.push_output(
                            crate::tf!("CLAYER set to \"{name_arg}\"", name_arg = name_arg)
                                .as_ref(),
                        );
                    } else {
                        self.command_line
                            .push_error(crate::tf!("CLAYER: layer '{}' not found.", name_arg).as_ref());
                    }
                }
            }
            "CDIMSTY" | "DIMCURRENT" => {
                use crate::command::ValuePromptCommand;
                let c = ValuePromptCommand::new(
                    "CDIMSTY",
                    "CDIMSTY  new current dimension style name:",
                )
                .with_free_text();
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            cmd if cmd.starts_with("CDIMSTY ") || cmd.starts_with("DIMCURRENT ") => {
                let name_arg = cmd.split_whitespace().skip(1).collect::<Vec<_>>().join(" ");
                if name_arg.is_empty() {
                    let cur = &self.tabs[i].scene.document.header.current_dimstyle_name;
                    self.command_line
                        .push_output(crate::tf!("CDIMSTY = \"{cur}\"", cur = cur).as_ref());
                } else {
                    if self.tabs[i].scene.document.dim_styles.contains(&name_arg) {
                        self.tabs[i].scene.document.header.current_dimstyle_name = name_arg.clone();
                        self.tabs[i].dirty = true;
                        self.command_line.push_output(
                            crate::tf!(
                                "Active dim style set to \"{name_arg}\"",
                                name_arg = name_arg
                            )
                            .as_ref(),
                        );
                    } else {
                        self.command_line
                            .push_error(crate::tf!("CDIMSTY: dim style '{}' not found.", name_arg).as_ref());
                    }
                }
            }
            "LTSCALE" => {
                use crate::command::ValuePromptCommand;

                let current = self.tabs[i].scene.document.header.linetype_scale;

                self.command_line
                    .push_output(crate::tf!("LTSCALE = {current:.4}", current = current).as_ref());

                let c = ValuePromptCommand::new(
                    "LTSCALE",
                    "LTSCALE  new global line-type scale:",
                );

                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            cmd if cmd.starts_with("LTSCALE ") => {
                let val_str = cmd.trim_start_matches("LTSCALE").trim();
                if val_str.is_empty() {
                    let v = self.tabs[i].scene.document.header.linetype_scale;
                    self.command_line
                        .push_output(crate::tf!("LTSCALE = {v:.4}", v = v).as_ref());
                } else if let Ok(v) = val_str.parse::<f64>() {
                    if v > 0.0 {
                        self.push_undo_snapshot(i, "LTSCALE");
                        self.tabs[i].scene.document.header.linetype_scale = v;
                        // LTSCALE affects the cached linetype geometry of the whole drawing.
                        self.tabs[i].scene.bump_geometry();
                        self.tabs[i].dirty = true;
                        self.command_line
                            .push_output(crate::tf!("LTSCALE set to {v:.4}", v = v).as_ref());
                    } else {
                        self.command_line
                            .push_error(crate::t!("LTSCALE: value must be positive.").as_ref());
                    }
                } else {
                    self.command_line.push_error(crate::t!("Usage: LTSCALE [value]").as_ref());
                }
            }
            "PDMODE" => {
                use crate::command::ValuePromptCommand;
                let c = ValuePromptCommand::new(
                    "PDMODE",
                    "PDMODE  new value [0=dot 1=none 2=+ 3=x 4=tick; +32 circle +64 square]:",
                );
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            cmd if cmd.starts_with("PDMODE ") => {
                let val_str = cmd.trim_start_matches("PDMODE").trim();
                if val_str.is_empty() {
                    let v = self.tabs[i].scene.document.header.point_display_mode;
                    self.command_line
                        .push_output(crate::tf!("PDMODE = {v}", v = v).as_ref());
                } else if let Ok(v) = val_str.parse::<i16>() {
                    self.push_undo_snapshot(i, "PDMODE");
                    self.tabs[i].scene.document.header.point_display_mode = v;
                    // Point glyphs are built at tessellation time — rebuild them.
                    self.tabs[i].scene.invalidate_point_dependencies();
                    self.tabs[i].dirty = true;
                    self.command_line
                        .push_output(crate::tf!("PDMODE set to {v}", v = v).as_ref());
                } else {
                    self.command_line.push_error(
                        crate::t!("Usage: PDMODE [value]  (0=dot 1=none 2=+ 3=x 4=tick; +32 circle, +64 square)").as_ref(),
                    );
                }
            }
            cmd if cmd.starts_with("TEXTEDITMODE ") => {
                let val_str = cmd.trim_start_matches("TEXTEDITMODE").trim().to_lowercase();
                if val_str.is_empty() {
                    let v = if self.texteditmode { 1 } else { 0 };
                    self.command_line
                        .push_output(crate::tf!("TEXTEDITMODE = {v}", v = v).as_ref());
                } else if let Some(v) =
                    crate::modules::annotate::textedit::parse_texteditmode(&val_str)
                {
                    self.texteditmode = v;
                    let n = if v { 1 } else { 0 };
                    self.command_line
                        .push_output(crate::tf!("TEXTEDITMODE set to {n}", n = n).as_ref());
                } else {
                    self.command_line
                        .push_error(crate::t!("Requires 0 OR 1 OR MULTIPLE OR SINGLE").as_ref());
                }
            }
            "ISAVEBAK" => {
                use crate::command::ValuePromptCommand;
                let c =
                    ValuePromptCommand::new("ISAVEBAK", "ISAVEBAK  write a .bak on save?  [1 / 0]:");
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            cmd if cmd.starts_with("ISAVEBAK ") => {
                match cmd.trim_start_matches("ISAVEBAK").trim() {
                    "" => {
                        let v = if self.backup_on_save { 1 } else { 0 };
                        self.command_line
                            .push_output(crate::tf!("ISAVEBAK = {v}", v = v).as_ref());
                    }
                    "0" => {
                        self.backup_on_save = false;
                        self.persist_settings_if_changed();
                        self.command_line.push_output(crate::t!("ISAVEBAK set to 0").as_ref());
                    }
                    "1" => {
                        self.backup_on_save = true;
                        self.persist_settings_if_changed();
                        self.command_line.push_output(crate::t!("ISAVEBAK set to 1").as_ref());
                    }
                    _ => self.command_line.push_error(crate::t!("Requires 0 or 1").as_ref()),
                }
            }
            "FILEASSOC" => {
                use crate::command::ValuePromptCommand;
                let c = ValuePromptCommand::new(
                    "FILEASSOC",
                    "FILEASSOC  register as a .dwg/.dxf handler?  [1 / 0]:",
                );
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            cmd if cmd.starts_with("FILEASSOC ") => {
                match cmd.trim_start_matches("FILEASSOC").trim() {
                    "" => {
                        let v = if self.file_assoc_enabled { 1 } else { 0 };
                        self.command_line
                            .push_output(crate::tf!("FILEASSOC = {v}", v = v).as_ref());
                    }
                    "1" => {
                        self.file_assoc_enabled = true;
                        self.persist_settings_if_changed();
                        match crate::io::file_association::register_as_handler() {
                            Ok(()) => self.command_line.push_output(
                                crate::t!("FILEASSOC set to 1 — registered as a .dwg/.dxf/.bak handler").as_ref(),
                            ),
                            Err(e) => self.command_line.push_error(
                                crate::tf!("FILEASSOC: registration failed: {e}", e = e).as_ref(),
                            ),
                        }
                    }
                    "0" => {
                        self.file_assoc_enabled = false;
                        self.persist_settings_if_changed();
                        match crate::io::file_association::unregister_handler() {
                            Ok(()) => self.command_line.push_output(
                                crate::t!("FILEASSOC set to 0 — unregistered as a file handler")
                                    .as_ref(),
                            ),
                            Err(e) => self.command_line.push_error(
                                crate::tf!("FILEASSOC: unregister failed: {e}", e = e).as_ref(),
                            ),
                        }
                    }
                    _ => self.command_line.push_error(crate::t!("Requires 0 or 1").as_ref()),
                }
            }
            cmd if cmd == "SCRIPTCOMMANDS" || cmd.starts_with("SCRIPTCOMMANDS ") => {
                // A user setting, deliberately outside the script's reach: it is refused by
                // the script command runner, so only the command line can change it.
                let arg = cmd.trim_start_matches("SCRIPTCOMMANDS").trim();
                match arg {
                    "" => {}
                    "1" | "ON" | "YES" => self.script_commands = true,
                    "0" | "OFF" | "NO" => self.script_commands = false,
                    _ => {
                        self.command_line.push_error(
                            crate::t!("SCRIPTCOMMANDS takes 1 (scripts may run commands) or 0 (they may not)")
                                .as_ref(),
                        );
                        return Some(Task::none());
                    }
                }
                if !arg.is_empty() {
                    self.persist_settings_if_changed();
                }
                let state = if self.script_commands { 1 } else { 0 };
                self.command_line
                    .push_output(crate::tf!("SCRIPTCOMMANDS = {state}", state = state).as_ref());
            }
            "SAVETIME" => {
                use crate::command::ValuePromptCommand;
                // The system-variable form AutoCAD uses, with the current value.
                let current = self.savetime_min;
                let c = ValuePromptCommand::with_prompt(
                    "SAVETIME",
                    crate::tf!(
                        "Enter new value for SAVETIME <{current}>:",
                        current = current
                    )
                    .into_owned(),
                );
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            cmd if cmd.starts_with("SAVETIME ") => {
                let arg = cmd.trim_start_matches("SAVETIME").trim();
                if arg.is_empty() {
                    self.command_line
                        .push_output(crate::tf!("SAVETIME = {}", self.savetime_min).as_ref());
                    return Some(Task::none());
                }
                match arg.parse::<i32>() {
                    Ok(v) if v >= 0 => {
                        self.savetime_min = v;
                        self.persist_settings_if_changed();
                        let msg = if v == 0 {
                            "SAVETIME set to 0 (autosave off)".to_string()
                        } else {
                            crate::tf!("SAVETIME set to {v} minute(s)", v = v).into_owned()
                        };
                        self.command_line.push_output(&msg);
                    }
                    _ => self
                        .command_line
                        .push_error(crate::t!("Requires a non-negative number of minutes (0 = off)").as_ref()),
                }
            }
            "PDSIZE" => {
                use crate::command::ValuePromptCommand;
                let c = ValuePromptCommand::new(
                    "PDSIZE",
                    "PDSIZE  new point size (0 = 5% of viewport, >0 = absolute, <0 = viewport percentage):",
                );
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            cmd if cmd.starts_with("PDSIZE ") => {
                let val_str = cmd.trim_start_matches("PDSIZE").trim();
                if val_str.is_empty() {
                    let v = self.tabs[i].scene.document.header.point_display_size;
                    self.command_line
                        .push_output(crate::tf!("PDSIZE = {v:.4}", v = v).as_ref());
                } else if let Ok(v) = val_str.parse::<f64>() {
                    self.push_undo_snapshot(i, "PDSIZE");
                    self.tabs[i].scene.document.header.point_display_size = v;
                    self.tabs[i].scene.invalidate_point_dependencies();
                    self.tabs[i].dirty = true;
                    self.command_line
                        .push_output(crate::tf!("PDSIZE set to {v:.4}", v = v).as_ref());
                } else {
                    self.command_line.push_error(
                        crate::t!("Usage: PDSIZE [value]  (>0 absolute size, <0 percent of viewport, 0 default)").as_ref(),
                    );
                }
            }
            cmd if cmd == "DDPTYPE" || cmd == "PTYPE" => {
                // The dialog shows the magnitude; the sign (relative/absolute)
                // is driven by the radio buttons. A positive PDSIZE is absolute;
                // zero or negative is relative.
                let pdsize = self.tabs[i].scene.document.header.point_display_size;
                self.point_size_relative = pdsize <= 0.0;
                self.point_size_buf = format!("{}", pdsize.abs());
                self.active_modal = Some(super::super::ModalKind::PointStyle);
            }
            "LWDISPLAY" => {
                use crate::command::ValuePromptCommand;
                let c =
                    ValuePromptCommand::new("LWDISPLAY", "LWDISPLAY  show lineweights?  [ON / OFF]:");
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            cmd if cmd.starts_with("LWDISPLAY ") => {
                let val_str = cmd.trim_start_matches("LWDISPLAY").trim();
                let parsed: Result<Option<bool>, ()> = match val_str.to_ascii_uppercase().as_str() {
                    "" => Ok(None),
                    "ON" | "1" | "TRUE" => Ok(Some(true)),
                    "OFF" | "0" | "FALSE" => Ok(Some(false)),
                    _ => Err(()),
                };
                match parsed {
                    Err(_) => self.command_line.push_error(crate::t!("Usage: LWDISPLAY [ON|OFF]").as_ref()),
                    Ok(Some(v)) => {
                        self.push_undo_snapshot(i, "LWDISPLAY");
                        self.tabs[i].scene.document.header.lineweight_display = v;
                        // No retessellate — the wire shader honours the flag via uniforms.
                        self.tabs[i].dirty = true;
                        self.command_line
                            .push_output(crate::tf!("LWDISPLAY {}", if v { "ON" } else { "OFF" }).as_ref());
                    }
                    Ok(None) => {
                        let v = self.tabs[i].scene.document.header.lineweight_display;
                        self.command_line
                            .push_output(crate::tf!("LWDISPLAY = {}", if v { "ON" } else { "OFF" }).as_ref());
                    }
                }
            }
            "CELTSCALE" => {
                use crate::command::ValuePromptCommand;
                let c = ValuePromptCommand::new(
                    "CELTSCALE",
                    "CELTSCALE  new current-object line-type scale:",
                );
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            cmd if cmd.starts_with("CELTSCALE ") => {
                let val_str = cmd.trim_start_matches("CELTSCALE").trim();
                if val_str.is_empty() {
                    let v = self.tabs[i]
                        .scene
                        .document
                        .header
                        .current_entity_linetype_scale;
                    self.command_line
                        .push_output(crate::tf!("CELTSCALE = {v:.4}", v = v).as_ref());
                } else if let Ok(v) = val_str.parse::<f64>() {
                    if v > 0.0 {
                        self.tabs[i]
                            .scene
                            .document
                            .header
                            .current_entity_linetype_scale = v;
                        self.tabs[i].dirty = true;
                        self.command_line
                            .push_output(crate::tf!("CELTSCALE set to {v:.4}", v = v).as_ref());
                    } else {
                        self.command_line
                            .push_error(crate::t!("CELTSCALE: value must be positive.").as_ref());
                    }
                } else {
                    self.command_line.push_error(crate::t!("Usage: CELTSCALE [value]").as_ref());
                }
            }

            // ── SCALETEXT — rescale selected Text/MText entities ─────────────────
            // Usage: SCALETEXT <factor>   e.g. SCALETEXT 2
            //        SCALETEXT H <height>  set absolute height
            "SCALETEXT" => {
                use crate::command::SelectThenValueCommand;
                let has_sel = !self.tabs[i].scene.selected_entities().is_empty();
                let c = SelectThenValueCommand::new(
                    "SCALETEXT",
                    "SCALETEXT  scale factor (or 'H <height>' for an absolute height):",
                    has_sel,
                );
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            cmd if cmd.starts_with("SCALETEXT ") => {
                let rest = cmd.trim_start_matches("SCALETEXT").trim();
                let parts: Vec<&str> = rest.split_whitespace().collect();
                let targets = self.selected_edit_targets(i, |entity| {
                    matches!(
                        entity,
                        codec::EntityType::Text(_) | codec::EntityType::MText(_)
                    )
                });
                if targets.is_none() {
                    self.command_line.push_error(
                        crate::t!("SCALETEXT: select Text/MText entities first.").as_ref(),
                    );
                } else if targets.as_ref().is_some_and(|handles| handles.is_empty()) {
                    // Every selected text is on a locked layer; the skip is reported.
                } else {
                    let selected_handles = targets.unwrap_or_default();
                    let (use_absolute, value) = match (
                        parts.first().map(|s| s.to_uppercase()).as_deref(),
                        parts.get(1),
                    ) {
                        (Some("H"), Some(v)) => (true, v.parse::<f64>().ok()),
                        (Some(v), None) => (false, v.parse::<f64>().ok()),
                        _ => (false, None),
                    };
                    if let Some(val) = value {
                        if val <= 0.0 {
                            self.command_line
                                .push_error(crate::t!("SCALETEXT: value must be positive.").as_ref());
                        } else {
                            self.push_undo_snapshot(i, "SCALETEXT");
                            let mut count = 0usize;
                            for sh in &selected_handles {
                                for entity in self.tabs[i].scene.document.entities_mut() {
                                    if entity.common().handle != *sh {
                                        continue;
                                    }
                                    match entity {
                                        codec::EntityType::Text(t) => {
                                            t.height =
                                                if use_absolute { val } else { t.height * val };
                                            count += 1;
                                        }
                                        codec::EntityType::MText(t) => {
                                            t.height =
                                                if use_absolute { val } else { t.height * val };
                                            count += 1;
                                        }
                                        _ => {}
                                    }
                                    break;
                                }
                            }
                            if count > 0 {
                                self.tabs[i].dirty = true;
                                self.command_line.push_output(
                                    crate::tf!(
                                        "SCALETEXT: scaled {count} text entity(ies).",
                                        count = count
                                    )
                                    .as_ref(),
                                );
                            } else {
                                self.command_line
                                    .push_error(crate::t!("SCALETEXT: no Text/MText in selection.").as_ref());
                            }
                        }
                    } else {
                        self.command_line
                            .push_info(crate::t!("Usage: SCALETEXT <factor>  or  SCALETEXT H <height>").as_ref());
                    }
                }
            }

            _ => return None,
        }
        Some(self.finish_dispatch(cmd))
    }
}

/// Sets `name` to `new` when it names `old` (case-insensitively).
fn retarget_name(name: &mut String, old: &str, new: &str) {
    if name.eq_ignore_ascii_case(old) {
        *name = new.to_string();
    }
}

/// Points every text style name a table holds at `new`: its base style, row,
/// column and cell styles, cell contents and the legacy name list.
fn retarget_table_text_style(table: &mut codec::entities::Table, old: &str, new: &str) {
    if let Some(style) = table.base_style.as_mut() {
        retarget_name(&mut style.text_style_name, old, new);
    }
    for column in table.columns.iter_mut() {
        if let Some(style) = column.style.as_mut() {
            retarget_name(&mut style.text_style_name, old, new);
        }
    }
    for row in table.rows.iter_mut() {
        if let Some(style) = row.style.as_mut() {
            retarget_name(&mut style.text_style_name, old, new);
        }
        for cell in row.cells.iter_mut() {
            if let Some(style) = cell.style.as_mut() {
                retarget_name(&mut style.text_style_name, old, new);
            }
            for content in cell.contents.iter_mut() {
                retarget_name(&mut content.text_style_name, old, new);
            }
        }
    }
    if let Some(legacy) = table.legacy_style_override.as_mut() {
        for name in legacy.text_style_names.iter_mut() {
            retarget_name(name, old, new);
        }
    }
}

/// RENAME for the remaining name-keyed symbol tables.
fn rename_symbol(doc: &mut codec::CadDocument, ty: &str, old: &str, new: &str) -> bool {
    use codec::{EntityType, Table, TableEntry};

    fn rekey<T: TableEntry>(table: &mut Table<T>, old: &str, new: &str) -> bool {
        if !crate::scene::valid_block_name(new) {
            return false;
        }
        table.rename(old, new.to_string()).is_ok()
    }

    match ty {
        "STYLE" | "TEXTSTYLE" => {
            if !rekey(&mut doc.text_styles, old, new) {
                return false;
            }
            for e in doc.entities_mut() {
                match e {
                    EntityType::Text(t) if t.style.eq_ignore_ascii_case(old) => {
                        t.style = new.to_string();
                    }
                    EntityType::MText(m) if m.style.eq_ignore_ascii_case(old) => {
                        m.style = new.to_string();
                    }
                    EntityType::AttributeDefinition(a)
                        if a.text_style.eq_ignore_ascii_case(old) =>
                    {
                        a.text_style = new.to_string();
                    }
                    EntityType::Insert(ins) => {
                        for a in &mut ins.attributes {
                            if a.text_style.eq_ignore_ascii_case(old) {
                                a.text_style = new.to_string();
                            }
                        }
                    }
                    EntityType::Table(table) => retarget_table_text_style(table, old, new),
                    _ => {}
                }
            }
            // Dimension styles and table styles name their text style too; a
            // multileader names its text style by handle, which the rename keeps.
            for dim in doc.dim_styles.iter_mut() {
                retarget_name(&mut dim.dimtxsty, old, new);
            }
            for object in doc.objects.values_mut() {
                if let codec::objects::ObjectType::TableStyle(style) = object {
                    for row in [&mut style.data_row_style, &mut style.header_row_style, &mut style.title_row_style] {
                        retarget_name(&mut row.text_style_name, old, new);
                    }
                }
            }
            if doc.header.current_text_style_name.eq_ignore_ascii_case(old) {
                doc.header.current_text_style_name = new.to_string();
            }
            true
        }
        "DIMSTYLE" => {
            if !rekey(&mut doc.dim_styles, old, new) {
                return false;
            }
            for e in doc.entities_mut() {
                match e {
                    EntityType::Dimension(d)
                        if d.base().style_name.eq_ignore_ascii_case(old) =>
                    {
                        d.base_mut().style_name = new.to_string();
                    }
                    EntityType::Leader(l) if l.dimension_style.eq_ignore_ascii_case(old) => {
                        l.dimension_style = new.to_string();
                    }
                    EntityType::Tolerance(t)
                        if t.dimension_style_name.eq_ignore_ascii_case(old) =>
                    {
                        t.dimension_style_name = new.to_string();
                    }
                    _ => {}
                }
            }
            if doc.header.current_dimstyle_name.eq_ignore_ascii_case(old) {
                doc.header.current_dimstyle_name = new.to_string();
            }
            true
        }
        "LINETYPE" | "LT" => {
            // The three built-ins are fixed names every drawing relies on.
            if ["BYLAYER", "BYBLOCK", "CONTINUOUS"]
                .contains(&old.to_uppercase().as_str())
            {
                return false;
            }
            if !rekey(&mut doc.line_types, old, new) {
                return false;
            }
            for e in doc.entities_mut() {
                if e.common().linetype.eq_ignore_ascii_case(old) {
                    e.common_mut().linetype = new.to_string();
                }
            }
            for l in doc.layers.iter_mut() {
                if l.line_type.eq_ignore_ascii_case(old) {
                    l.line_type = new.to_string();
                }
            }
            // A multiline style names the linetype of each of its elements.
            for object in doc.objects.values_mut() {
                if let codec::objects::ObjectType::MLineStyle(style) = object {
                    for element in style.elements.iter_mut() {
                        retarget_name(&mut element.linetype, old, new);
                    }
                }
            }
            if doc.header.current_linetype_name.eq_ignore_ascii_case(old) {
                doc.header.current_linetype_name = new.to_string();
            }
            true
        }
        "UCS" => {
            if !rekey(&mut doc.ucss, old, new) {
                return false;
            }
            if doc.header.model_space_ucs_name.eq_ignore_ascii_case(old) {
                doc.header.model_space_ucs_name = new.to_string();
            }
            true
        }
        "VIEW" => rekey(&mut doc.views, old, new),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use crate::app::test_outcome::{refused, succeeds};
    use crate::app::OpenCADStudio;

    fn fresh_app() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app
    }

    fn history(app: &OpenCADStudio) -> String {
        app.command_line.history_plain_text()
    }

    /// The dimension variables act on the current dimension style and take one undo
    /// step per change; a query changes nothing (CD1-005).
    #[test]
    fn setvar_dim_variables_set_the_current_style_in_one_undo_step() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let style_name = app.tabs[i].scene.document.header.current_dimstyle_name.clone();
        let undo_before = app.tabs[i].history.undo_stack.len();

        succeeds(&mut app, |a| a.run_command_line("SETVAR DIMSCALE 2"));
        let style = app.tabs[i].scene.document.dim_styles.get(&style_name).expect("current style");
        assert_eq!(style.dimscale, 2.0);
        assert!(history(&app).contains("DIMSCALE = 2.0000"), "{}", history(&app));
        assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before + 1, "one undo step");

        succeeds(&mut app, |a| a.run_command_line("SETVAR DIMTAD 1"));
        succeeds(&mut app, |a| a.run_command_line("SETVAR DIMALT 1"));
        let style = app.tabs[i].scene.document.dim_styles.get(&style_name).expect("current style");
        assert_eq!(style.dimtad, 1);
        assert!(style.dimalt);

        let undo_after = app.tabs[i].history.undo_stack.len();
        succeeds(&mut app, |a| a.run_command_line("SETVAR DIMSCALE"));
        assert!(history(&app).contains("DIMSCALE = 2.0000"), "{}", history(&app));
        assert_eq!(app.tabs[i].history.undo_stack.len(), undo_after, "a query is not an edit");
    }

    /// A dimension value outside what the variable takes is refused with the range,
    /// and leaves the style and the undo history alone (CD1-005).
    #[test]
    fn setvar_dim_variables_refuse_values_out_of_range_and_change_nothing() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let style_name = app.tabs[i].scene.document.header.current_dimstyle_name.clone();
        let scale_before = app.tabs[i].scene.document.dim_styles.get(&style_name).expect("style").dimscale;
        let undo_before = app.tabs[i].history.undo_stack.len();

        // DIMSCALE 0 is valid (CD1-025); a negative scale is not.
        refused(&mut app, "SETVAR: a number of zero or more is required.", |a| a.run_command_line("SETVAR DIMSCALE -1"));
        assert!(history(&app).contains("SETVAR: a number of zero or more is required."), "{}", history(&app));
        refused(&mut app, "SETVAR: integer from 0 to 8 required.", |a| a.run_command_line("SETVAR DIMDEC 9"));
        assert!(history(&app).contains("SETVAR: integer from 0 to 8 required."), "{}", history(&app));
        refused(&mut app, "SETVAR: 0 or 1 required.", |a| a.run_command_line("SETVAR DIMALT 2"));
        assert!(history(&app).contains("SETVAR: 0 or 1 required."), "{}", history(&app));

        let style = app.tabs[i].scene.document.dim_styles.get(&style_name).expect("style");
        assert_eq!(style.dimscale, scale_before, "the refused scale is not stored");
        assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before, "no undo step for a refusal");
    }

    /// The profile variables read back what was set, and the settings keep them
    /// (CD1-005). TYREX does not change its behaviour with them yet.
    #[test]
    fn setvar_profile_variables_read_back_and_are_kept_in_the_settings() {
        let mut app = fresh_app();

        succeeds(&mut app, |a| a.run_command_line("SETVAR FILEDIA 0"));
        assert!(history(&app).contains("FILEDIA = 0"), "{}", history(&app));
        assert!(!app.profile_variables.filedia);
        succeeds(&mut app, |a| a.run_command_line("SETVAR FILEDIA"));
        assert!(history(&app).contains("FILEDIA = 0"), "{}", history(&app));

        succeeds(&mut app, |a| a.run_command_line("SETVAR EXPERT 3"));
        assert_eq!(app.profile_variables.expert, 3);
        refused(&mut app, "SETVAR: integer from 0 to 5 required.", |a| a.run_command_line("SETVAR EXPERT 7"));
        assert!(history(&app).contains("SETVAR: integer from 0 to 5 required."), "{}", history(&app));
        assert_eq!(app.profile_variables.expert, 3);

        refused(&mut app, "SETVAR: 0 or 1 required.", |a| a.run_command_line("SETVAR CMDECHO 2"));
        assert!(history(&app).contains("SETVAR: 0 or 1 required."), "{}", history(&app));
        assert!(app.profile_variables.cmdecho, "a refused value is not stored");
        assert!(app.current_settings().profile_variables.expert == 3, "the settings carry the value");
    }

    /// SNAPMODE, SNAPUNIT and the drawing's user variables read back. SNAPBASE is
    /// refused, since the snap base is not kept yet (CD1-005).
    #[test]
    fn setvar_snap_and_user_variables_read_back() {
        let mut app = fresh_app();
        let i = app.active_tab;

        succeeds(&mut app, |a| a.run_command_line("SETVAR SNAPMODE 1"));
        assert!(app.snapper.grid_snap_on);
        assert!(history(&app).contains("SNAPMODE = 1"), "{}", history(&app));

        succeeds(&mut app, |a| a.run_command_line("SETVAR SNAPUNIT 0.5,2"));
        assert_eq!((app.snapper.snap_spacing_x, app.snapper.snap_spacing_y), (0.5, 2.0));
        assert!(history(&app).contains("SNAPUNIT = 0.5000,2.0000"), "{}", history(&app));
        refused(&mut app, "SETVAR: two positive numbers required, as x,y.", |a| a.run_command_line("SETVAR SNAPUNIT 0"));
        assert!(history(&app).contains("two positive numbers required"), "{}", history(&app));
        assert_eq!(app.snapper.snap_spacing_x, 0.5, "a refused spacing is not stored");

        succeeds(&mut app, |a| a.run_command_line("SETVAR SNAPBASE 1,1"));
        assert!(history(&app).contains("SNAPBASE = 1.0000,1.0000"), "{}", history(&app));
        assert_eq!(app.snapper.snap_base, Some(glam::DVec3::new(1.0, 1.0, 0.0)));

        succeeds(&mut app, |a| a.run_command_line("SETVAR USERI1 42"));
        assert_eq!(app.tabs[i].scene.document.header.user_int1, 42);
        assert!(history(&app).contains("USERI1 = 42"), "{}", history(&app));
        succeeds(&mut app, |a| a.run_command_line("SETVAR USERR2 2.5"));
        assert_eq!(app.tabs[i].scene.document.header.user_real2, 2.5);
        assert!(history(&app).contains("USERR2 = 2.5"), "{}", history(&app));
    }

    /// `SETVAR ZOOMFACTOR` is the system variable, so it keeps the range
    /// the variable has — the Options window is where a wheel faster than
    /// that is set, and a value set there is still what the variable
    /// reports.
    #[test]
    fn setvar_zoomfactor_keeps_the_range_of_the_system_variable() {
        let mut app = fresh_app();

        succeeds(&mut app, |a| a.run_command_line("SETVAR ZOOMFACTOR 500"));
        assert_eq!(app.zoom_factor, 500);

        refused(&mut app, "SETVAR: integer from 3 to 500 required.", |a| a.run_command_line("SETVAR ZOOMFACTOR 501"));
        assert_eq!(app.zoom_factor, 500, "501 is not a value the variable takes");

        refused(&mut app, "SETVAR: integer from 3 to 500 required.", |a| a.run_command_line("SETVAR ZOOMFACTOR 2"));
        assert_eq!(app.zoom_factor, 500, "and neither is 2");

        // What the Options field reached is still reported here.
        let _ = app.update(crate::app::Message::ZoomFactorInputChanged("250".into()));
        assert_eq!(app.zoom_factor, 250);
        succeeds(&mut app, |a| a.run_command_line("SETVAR ZOOMFACTOR 60"));
        assert_eq!(app.zoom_factor, 60);
    }

    /// `SETVAR ISOLINES` stored any parseable `i16` verbatim. The header
    /// value is the per-face isolate count handed to the tessellation
    /// kernel (which loops `0..count`), so `ISOLINES 32767` made every
    /// rebuild and per-cursor preview allocate without bound. The stored
    /// value must stay inside the range the app's own UI can ask for
    /// (the Options slider is 0..=64).
    #[test]
    fn setvar_isolines_stays_within_the_renderable_range() {
        let mut app = fresh_app();
        let i = app.active_tab;

        succeeds(&mut app, |a| a.run_command_line("SETVAR ISOLINES 32767"));
        assert_eq!(app.tabs[i].scene.document.header.isolines, 64);

        succeeds(&mut app, |a| a.run_command_line("SETVAR ISOLINES 8"));
        assert_eq!(app.tabs[i].scene.document.header.isolines, 8);

        succeeds(&mut app, |a| a.run_command_line("SETVAR ISOLINES -3"));
        assert_eq!(app.tabs[i].scene.document.header.isolines, 0);
    }

    /// `SETVAR LUPREC` / `AUPREC` stored any parseable `i16` verbatim. The
    /// units dialog only ever offers 0-8 places, and the formatters read the
    /// header on every properties/annotation call, so an unclamped value
    /// (positive or negative) fed unbounded strings into those hot paths.
    /// The value is refused, and the variable keeps its value (CD1-004): it is
    /// not clamped to the nearest limit.
    #[test]
    fn setvar_precision_stays_within_the_range_the_units_dialog_offers() {
        let mut app = fresh_app();
        let i = app.active_tab;

        succeeds(&mut app, |a| a.run_command_line("SETVAR LUPREC 5"));
        refused(&mut app, "SETVAR: value out of range (LUPREC takes 0 to 8).", |a| a.run_command_line("SETVAR LUPREC 30000"));
        assert_eq!(app.tabs[i].scene.document.header.linear_unit_precision, 5);
        assert!(history(&app).contains("value out of range"));

        let angular = app.tabs[i].scene.document.header.angular_unit_precision;
        refused(&mut app, "SETVAR: value out of range (AUPREC takes 0 to 8).", |a| a.run_command_line("SETVAR AUPREC 30000"));
        assert_eq!(app.tabs[i].scene.document.header.angular_unit_precision, angular);

        refused(&mut app, "SETVAR: value out of range (LUPREC takes 0 to 8).", |a| a.run_command_line("SETVAR LUPREC -3"));
        assert_eq!(app.tabs[i].scene.document.header.linear_unit_precision, 5);

        succeeds(&mut app, |a| a.run_command_line("SETVAR LUPREC 8"));
        assert_eq!(app.tabs[i].scene.document.header.linear_unit_precision, 8);
    }

    /// `SETVAR LUNITS` / `AUNITS` took any `i16`, so a units code AutoCAD does
    /// not define was stored and reported as set. They take the same ranges
    /// `UNITS SET` takes: LUNITS 1-5, AUNITS 0-4 (CD1-004).
    #[test]
    fn setvar_unit_formats_refuse_codes_outside_the_units_range() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let linear = app.tabs[i].scene.document.header.linear_unit_format;
        let angular = app.tabs[i].scene.document.header.angular_unit_format;

        refused(&mut app, "SETVAR: value out of range (LUNITS takes 1 to 5).", |a| a.run_command_line("SETVAR LUNITS 9"));
        assert_eq!(app.tabs[i].scene.document.header.linear_unit_format, linear);
        assert!(history(&app).contains("LUNITS takes 1 to 5"));

        refused(&mut app, "SETVAR: value out of range (AUNITS takes 0 to 4).", |a| a.run_command_line("SETVAR AUNITS 5"));
        assert_eq!(app.tabs[i].scene.document.header.angular_unit_format, angular);
        assert!(history(&app).contains("AUNITS takes 0 to 4"));

        succeeds(&mut app, |a| a.run_command_line("SETVAR LUNITS 4"));
        assert_eq!(app.tabs[i].scene.document.header.linear_unit_format, 4);
        succeeds(&mut app, |a| a.run_command_line("SETVAR AUNITS 0"));
        assert_eq!(app.tabs[i].scene.document.header.angular_unit_format, 0);
    }

    /// `SETVAR TEXTSIZE` took `inf`, `NaN` and negative heights: every new
    /// text then took that height, or silently fell back to the style's
    /// (CD1-003). The variable keeps its value when refused.
    #[test]
    fn setvar_textsize_refuses_a_non_finite_or_non_positive_height() {
        let mut app = fresh_app();
        let i = app.active_tab;
        succeeds(&mut app, |a| a.run_command_line("SETVAR TEXTSIZE 3.5"));
        assert_eq!(app.tabs[i].scene.document.header.text_height, 3.5);

        for bad in ["inf", "NaN", "-2", "0"] {
            refused(&mut app, "SETVAR: positive numeric value required.", |a| {
                a.run_command_line(&format!("SETVAR TEXTSIZE {bad}"))
            });
            assert_eq!(
                app.tabs[i].scene.document.header.text_height, 3.5,
                "TEXTSIZE {bad} must be refused"
            );
        }
        assert!(history(&app).contains("SETVAR: positive numeric value required."));
    }

    /// THICKNESS, ELEVATION and PDSIZE take any finite number (a negative
    /// thickness or elevation is legal), and refuse `inf` and `NaN`.
    #[test]
    fn setvar_lengths_refuse_non_finite_values_and_keep_negatives() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let elevation = app.tabs[i].scene.document.header.elevation;
        let pdsize = app.tabs[i].scene.document.header.point_display_size;

        succeeds(&mut app, |a| a.run_command_line("SETVAR THICKNESS -2"));
        assert_eq!(app.tabs[i].scene.document.header.thickness, -2.0);
        refused(&mut app, "SETVAR: finite numeric value required.", |a| a.run_command_line("SETVAR ELEVATION inf"));
        refused(&mut app, "SETVAR: finite numeric value required.", |a| a.run_command_line("SETVAR THICKNESS NaN"));
        refused(&mut app, "SETVAR: finite numeric value required.", |a| a.run_command_line("SETVAR PDSIZE inf"));
        assert_eq!(app.tabs[i].scene.document.header.elevation, elevation);
        assert_eq!(app.tabs[i].scene.document.header.thickness, -2.0);
        assert_eq!(app.tabs[i].scene.document.header.point_display_size, pdsize);
    }

    /// PURGE removed the layer, text style and linetype the drawing is working
    /// in, because nothing drew on them yet. LAYDEL already refuses the current
    /// layer; PURGE must keep the current layer, text style and linetype the
    /// header names, whether or not an object uses them.
    #[test]
    fn purge_keeps_the_current_layer_text_style_and_linetype() {
        use codec::tables::{Layer, LineType, TextStyle};
        let mut app = fresh_app();
        let i = app.active_tab;
        {
            let doc = &mut app.tabs[i].scene.document;
            let mut layer = Layer::new("CURLAYER");
            layer.handle = doc.allocate_handle();
            doc.layers.add(layer).expect("layer added");
            doc.text_styles.add(TextStyle::new("CURSTYLE")).expect("style added");
            doc.line_types.add(LineType::new("CURLT")).expect("linetype added");
            doc.header.current_text_style_name = "CURSTYLE".into();
            doc.header.current_linetype_name = "CURLT".into();
        }
        app.set_current_layer_name(i, "CURLAYER").expect("layer is current");

        succeeds(&mut app, |a| a.run_command_line("PURGE ALL"));

        let doc = &app.tabs[i].scene.document;
        assert!(doc.layers.contains("CURLAYER"), "the current layer survives PURGE");
        assert!(doc.text_styles.contains("CURSTYLE"), "the current text style survives PURGE");
        assert!(doc.line_types.contains("CURLT"), "the current linetype survives PURGE");
    }

    #[test]
    fn selection_commands_gather_instead_of_using_the_whole_drawing() {
        for command in ["SETBYLAYER", "OVERKILL"] {
            let mut app = fresh_app();
            succeeds(&mut app, |a| a.run_command_line(command));
            assert!(
                app.tabs[app.active_tab]
                    .active_cmd
                    .as_ref()
                    .is_some_and(|active| active.is_selection_gathering()),
                "{command} should gather an explicit selection"
            );
        }
    }

    #[test]
    fn test_cad_selection_and_model_space_sysvars() {
        let mut app = fresh_app();

        // SELECTIONAREA toggle
        succeeds(&mut app, |a| a.run_command_line("SETVAR SELECTIONAREA 0"));
        assert!(!app.model_space.selection_area);
        succeeds(&mut app, |a| a.run_command_line("SELECTIONAREA 1"));
        assert!(app.model_space.selection_area);

        // SELECTIONAREAOPACITY
        succeeds(&mut app, |a| a.run_command_line("SETVAR SELECTIONAREAOPACITY 45"));
        assert_eq!(app.model_space.selection_opacity, 45);
        succeeds(&mut app, |a| a.run_command_line("SELECTIONAREAOPACITY 80"));
        assert_eq!(app.model_space.selection_opacity, 80);

        // SELECTIONEFFECT
        succeeds(&mut app, |a| a.run_command_line("SETVAR SELECTIONEFFECT 0"));
        assert!(!app.model_space.selection_effect);
        assert!(!app.tabs[app.active_tab].scene.selection_effect);
        succeeds(&mut app, |a| a.run_command_line("SELECTIONEFFECT 1"));
        assert!(app.model_space.selection_effect);
        assert!(app.tabs[app.active_tab].scene.selection_effect);

        // SELECTIONEFFECTCOLOR
        succeeds(&mut app, |a| a.run_command_line("SETVAR SELECTIONEFFECTCOLOR 4"));
        assert_eq!(app.model_space.selection_highlight_color, 4);
        assert_eq!(
            app.tabs[app.active_tab].scene.selection_color,
            app.model_space.resolve_selection_color()
        );

        // WINDOWSAREACOLOR & CROSSINGAREACOLOR
        succeeds(&mut app, |a| a.run_command_line("SETVAR WINDOWSAREACOLOR 5"));
        assert_eq!(app.model_space.selection_window_color, 5);
        succeeds(&mut app, |a| a.run_command_line("WINDOWSAREACOLOR 1"));
        assert_eq!(app.model_space.selection_window_color, 1);

        succeeds(&mut app, |a| a.run_command_line("SETVAR CROSSINGAREACOLOR 3"));
        assert_eq!(app.model_space.selection_crossing_color, 3);
        succeeds(&mut app, |a| a.run_command_line("CROSSINGAREACOLOR 2"));
        assert_eq!(app.model_space.selection_crossing_color, 2);

        // SELECTIONPREVIEW
        succeeds(&mut app, |a| a.run_command_line("SETVAR SELECTIONPREVIEW 2"));
        assert_eq!(app.model_space.selection_preview, 2);

        succeeds(&mut app, |a| a.run_command_line("SETVAR GRIPOBJLIMIT 0"));
        assert_eq!(app.grip_object_limit, 0);
        succeeds(&mut app, |a| a.run_command_line("GRIPOBJLIMIT 32767"));
        assert_eq!(app.grip_object_limit, 32767);
        refused(&mut app, "SETVAR: integer from 0 to 32767 required (0 = no limit).", |a| a.run_command_line("GRIPOBJLIMIT 32768"));
        assert_eq!(app.grip_object_limit, 32767);
    }

    #[test]
    fn test_background_command_modes() {
        let mut app = fresh_app();
        let i = app.active_tab;

        // BACKGROUND CLASSIC
        succeeds(&mut app, |a| a.run_command_line("BACKGROUND CLASSIC"));
        assert_eq!(app.model_space.mode, crate::app::config::ModelSpaceMode::ClassicDark);
        assert_eq!(
            app.tabs[i].scene.bg_color,
            [33.0 / 255.0, 40.0 / 255.0, 48.0 / 255.0, 1.0]
        );

        // BACKGROUND RGB custom
        succeeds(&mut app, |a| a.run_command_line("BACKGROUND 50 60 70"));
        assert_eq!(app.model_space.mode, crate::app::config::ModelSpaceMode::Custom);
        assert_eq!(app.model_space.custom_bg, Some([50, 60, 70]));
        assert!((app.tabs[i].scene.bg_color[0] - 50.0 / 255.0).abs() < 1e-4);
        assert!((app.tabs[i].scene.bg_color[1] - 60.0 / 255.0).abs() < 1e-4);
        assert!((app.tabs[i].scene.bg_color[2] - 70.0 / 255.0).abs() < 1e-4);

        // BACKGROUND DEFAULT restores MatchTheme
        succeeds(&mut app, |a| a.run_command_line("BACKGROUND DEFAULT"));
        assert_eq!(app.model_space.mode, crate::app::config::ModelSpaceMode::MatchTheme);
        assert_eq!(app.model_space.custom_bg, None);

        // BACKGROUND DESK
        succeeds(&mut app, |a| a.run_command_line("BACKGROUND DESK 80 85 90"));
        assert_eq!(app.model_space.custom_desk_bg, Some([80, 85, 90]));
        succeeds(&mut app, |a| a.run_command_line("BACKGROUND DESK DEFAULT"));
        assert_eq!(app.model_space.custom_desk_bg, None);
    }

    #[test]
    fn test_reviewer_feedback_fixes() {
        let mut app = fresh_app();

        // An empty background restores MatchTheme.
        let _ = app.update(crate::app::Message::ModelSpaceBgChanged("".to_string()));
        assert_eq!(app.model_space.mode, crate::app::config::ModelSpaceMode::MatchTheme);
        assert_eq!(app.model_space.custom_bg, None);

        // Display and selection defaults are restored separately.
        app.model_space.mode = crate::app::config::ModelSpaceMode::Custom;
        app.model_space.custom_bg = Some([10, 20, 30]);
        app.model_space.selection_opacity = 99;
        let _ = app.update(crate::app::Message::RestoreModelSpaceDisplayDefaults);
        assert_eq!(app.model_space.mode, crate::app::config::ModelSpaceMode::MatchTheme);
        assert_eq!(app.model_space.selection_opacity, 99, "Selection visual must not be wiped by display restore");

        let _ = app.update(crate::app::Message::RestoreSelectionVisualDefaults);
        assert_eq!(app.model_space.selection_opacity, 25, "Selection restore resets selection visual defaults");
    }

    #[test]
    fn test_grip_and_desk_surround_sysvars() {
        let mut app = fresh_app();

        // 1. Desk surround background message
        let _ = app.update(crate::app::Message::DeskSpaceBgChanged("#1a2b3c".to_string()));
        assert_eq!(app.model_space.custom_desk_bg, Some([0x1a, 0x2b, 0x3c]));
        assert_eq!(app.desk_bg_input, "#1a2b3c");
        let _ = app.update(crate::app::Message::DeskSpaceBgChanged("".to_string()));
        assert_eq!(app.model_space.custom_desk_bg, None);

        // 2. GRIPSIZE, GRIPCOLOR, GRIPHOT, GRIPHOVER via command line & SETVAR
        succeeds(&mut app, |a| a.run_command_line("GRIPSIZE 8"));
        assert_eq!(app.model_space.grip_size, 8);
        succeeds(&mut app, |a| a.run_command_line("GRIPCOLOR 4"));
        assert_eq!(app.model_space.grip_color, 4);
        succeeds(&mut app, |a| a.run_command_line("GRIPHOT 1"));
        assert_eq!(app.model_space.grip_hot, 1);
        succeeds(&mut app, |a| a.run_command_line("GRIPHOVER 2"));
        assert_eq!(app.model_space.grip_hover, 2);

        // Direct messages
        let _ = app.update(crate::app::Message::GripSizeChanged(12));
        assert_eq!(app.model_space.grip_size, 12);
        let _ = app.update(crate::app::Message::GripColorChanged(5));
        assert_eq!(app.model_space.grip_color, 5);

        // Restore defaults resets grips
        let _ = app.update(crate::app::Message::RestoreSelectionVisualDefaults);
        assert_eq!(app.model_space.grip_size, 5);
        assert_eq!(app.model_space.grip_color, 0);
        assert_eq!(app.model_space.grip_hot, 0);
        assert_eq!(app.model_space.grip_hover, 0);
    }

    #[test]
    fn bare_commandlinefadetime_stays_active_until_value_or_cancel() {
        let mut app = fresh_app();
        succeeds(&mut app, |a| a.run_command_line("COMMANDLINEFADETIME"));
        // Like RECTANGLE and PICKADD: bare form installs an active command
        // whose pinned prompt stays until a value, Enter, or Esc.
        assert!(
            app.tabs[app.active_tab].active_cmd.is_some(),
            "bare COMMANDLINEFADETIME must stay active"
        );
        // A value sets the variable and ends the command.
        succeeds(&mut app, |a| a.run_command_line("COMMANDLINEFADETIME 5000"));
        assert_eq!(app.commandline_fade_ms, 5000);
        assert_eq!(app.command_line.commandline_fade_ms(), 5000);
        assert!(app.tabs[app.active_tab].active_cmd.is_none());
        // Bare again, then Esc cancels without changing the value.
        succeeds(&mut app, |a| a.run_command_line("COMMANDLINEFADETIME"));
        assert!(app.tabs[app.active_tab].active_cmd.is_some());
        let _ = app.update(crate::app::Message::CommandEscape);
        assert!(app.tabs[app.active_tab].active_cmd.is_none());
        assert_eq!(app.commandline_fade_ms, 5000);
    }

    #[test]
    fn delobj_accepts_values_zero_through_three() {
        let mut app = fresh_app();

        for value in 0..=3 {
            succeeds(&mut app, |a| a.run_command_line(&format!("SETVAR DELOBJ {value}")));
            assert_eq!(app.delete_objects, value);
        }

        refused(&mut app, "SETVAR: integer from 0 to 3 required.", |a| a.run_command_line("SETVAR DELOBJ 4"));
        assert_eq!(app.delete_objects, 3);
    }

    #[test]
    fn dynmode_direct_and_setvar_toggles_dynamic_input() {
        let mut app = fresh_app();
        assert!(app.dyn_input);
        assert_eq!(app.dyn_mode, 3);

        // Turn off via direct command: DYNMODE 0
        succeeds(&mut app, |a| a.run_command_line("DYNMODE 0"));
        assert!(!app.dyn_input);
        assert_eq!(app.dyn_mode, 0);

        // Turn on via direct command: DYNMODE 3
        succeeds(&mut app, |a| a.run_command_line("DYNMODE 3"));
        assert!(app.dyn_input);
        assert_eq!(app.dyn_mode, 3);

        // Turn off via SETVAR: SETVAR DYNMODE 0
        succeeds(&mut app, |a| a.run_command_line("SETVAR DYNMODE 0"));
        assert!(!app.dyn_input);
        assert_eq!(app.dyn_mode, 0);

        // Turn on via SETVAR: SETVAR DYNMODE 1 (pointer input only)
        succeeds(&mut app, |a| a.run_command_line("SETVAR DYNMODE 1"));
        assert!(app.dyn_input);
        assert_eq!(app.dyn_mode, 1);

        // Out of range rejected
        refused(&mut app, "SETVAR: integer from -3 to 3 required.", |a| a.run_command_line("DYNMODE 5"));
        assert_eq!(app.dyn_mode, 1);
        assert!(app.dyn_input);

        refused(&mut app, "SETVAR: integer from -3 to 3 required.", |a| a.run_command_line("DYNMODE -5"));
        assert_eq!(app.dyn_mode, 1);
        assert!(app.dyn_input);

        // F12 turns it off temporarily (negative) and restores the mode.
        let _ = app.update(crate::app::Message::ToggleDynInput);
        assert!(!app.dyn_input);
        assert_eq!(app.dyn_mode, -1);

        let _ = app.update(crate::app::Message::ToggleDynInput);
        assert!(app.dyn_input);
        assert_eq!(app.dyn_mode, 1);
    }

    /// The object-snap variables AutoCAD has but the engine does not act on yet are
    /// registered with AutoCAD's defaults, read and written through SETVAR, and
    /// refused outside their range (SN1-009).
    #[test]
    fn sn_osnap_variables_are_registered_with_autocad_defaults_and_ranges() {
        let mut app = fresh_app();
        for (name, default) in [
            ("OSNAPZ", "0"),
            ("OSNAPCOORD", "2"),
            ("AUTOSNAP", "55"),
            ("TRACKPATH", "0"),
            ("OSNAPANGLE", "0"),
        ] {
            succeeds(&mut app, |a| a.run_command_line(&format!("SETVAR {name}")));
            assert!(
                history(&app).contains(&format!("Enter new value for {name} <{default}>:")),
                "{name} default: {}",
                history(&app)
            );
        }

        succeeds(&mut app, |a| a.run_command_line("SETVAR OSNAPZ 1"));
        succeeds(&mut app, |a| a.run_command_line("SETVAR OSNAPCOORD 0"));
        succeeds(&mut app, |a| a.run_command_line("SETVAR AUTOSNAP 63"));
        succeeds(&mut app, |a| a.run_command_line("SETVAR TRACKPATH 1"));
        succeeds(&mut app, |a| a.run_command_line("SETVAR OSNAPANGLE 45.5"));
        assert_eq!(app.snapper.osnap_z, 1);
        assert_eq!(app.snapper.osnap_coord, 0);
        assert_eq!(app.snapper.autosnap, 63);
        assert_eq!(app.snapper.track_path, 1);
        assert_eq!(app.snapper.osnap_angle_deg, 45.5);
        succeeds(&mut app, |a| a.run_command_line("OSNAPZ"));
        assert!(history(&app).contains("Enter new value for OSNAPZ <1>:"), "{}", history(&app));

        refused(&mut app, "SETVAR: integer from 0 to 1 required.", |a| a.run_command_line("SETVAR OSNAPZ 2"));
        refused(&mut app, "SETVAR: integer from 0 to 2 required.", |a| a.run_command_line("SETVAR OSNAPCOORD 3"));
        refused(&mut app, "Requires an integer between 0 and 63.", |a| a.run_command_line("SETVAR AUTOSNAP 64"));
        refused(&mut app, "SETVAR: integer from 0 to 1 required.", |a| a.run_command_line("SETVAR TRACKPATH -1"));
        refused(&mut app, "SETVAR: number from 0 to 360 required.", |a| a.run_command_line("SETVAR OSNAPANGLE 360.5"));
        assert_eq!(app.snapper.osnap_z, 1, "OSNAPZ 2 must be refused");
        assert_eq!(app.snapper.osnap_coord, 0, "OSNAPCOORD 3 must be refused");
        assert_eq!(app.snapper.autosnap, 63, "AUTOSNAP 64 must be refused");
        assert_eq!(app.snapper.track_path, 1, "TRACKPATH -1 must be refused");
        assert_eq!(app.snapper.osnap_angle_deg, 45.5, "OSNAPANGLE 360.5 must be refused");
        assert!(history(&app).contains("SETVAR: integer from 0 to 1 required."), "{}", history(&app));
    }
}

#[cfg(test)]
mod scale_validation_tests {
    use crate::app::test_outcome::refused;
    use crate::app::OpenCADStudio;

    /// A linetype scale of zero or less degenerates every dash pattern in the
    /// drawing, which is why the standalone commands reject it. Reaching the
    /// same variable through SETVAR used to accept it, so which door you came
    /// through decided whether the drawing could be broken.
    #[test]
    fn both_doors_to_ltscale_refuse_a_non_positive_value() {
        for name in ["LTSCALE", "CELTSCALE"] {
            for entry in [format!("{name} -5"), format!("SETVAR {name} -5")] {
                let mut app = OpenCADStudio::new_for_test();
                app.automation_op(r#"{"op":"new"}"#);
                let i = app.active_tab;
                let before = if name == "LTSCALE" {
                    app.tabs[i].scene.document.header.linetype_scale
                } else {
                    app.tabs[i].scene.document.header.current_entity_linetype_scale
                };
                let expected = if entry.starts_with("SETVAR") {
                    "SETVAR: positive numeric value required.".to_string()
                } else {
                    format!("{name}: value must be positive.")
                };
                refused(&mut app, &expected, |a| a.run_command_line(&entry));
                let after = if name == "LTSCALE" {
                    app.tabs[i].scene.document.header.linetype_scale
                } else {
                    app.tabs[i].scene.document.header.current_entity_linetype_scale
                };
                assert_eq!(before, after, "{entry} must be refused");
            }
        }
    }
}

impl OpenCADStudio {
    /// XDWGFADECTL: store it, show it on the ribbon and redraw every tab's
    /// referenced drawings.
    pub(in crate::app) fn set_xref_fade(&mut self, fade: i32) {
        crate::scene::cache::block_cache::set_xref_fade_ctl(fade);
        self.ribbon.xref_fade = crate::scene::cache::block_cache::xref_fade_ctl();
        for tab in &mut self.tabs {
            if !tab.is_start {
                tab.scene.recolor_meshes();
                tab.scene.bump_geometry();
            }
        }
    }
}

#[cfg(test)]
mod purge_flow_tests {
    use crate::app::test_outcome::{reply_ok, succeeds};
    use crate::app::OpenCADStudio;
    use codec::entities::{Line, Text};
    use codec::tables::{DimStyle, Layer, LineType};
    use codec::types::Vector3;
    use codec::EntityType;

    fn fresh_app() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        app
    }

    fn prompt(app: &OpenCADStudio) -> Option<String> {
        app.tabs[app.active_tab].active_cmd.as_ref().map(|c| c.prompt())
    }

    fn history(app: &OpenCADStudio) -> String {
        app.command_line.history_plain_text()
    }

    fn add_layer(app: &mut OpenCADStudio, name: &str) {
        let doc = &mut app.tabs[app.active_tab].scene.document;
        let mut layer = Layer::new(name);
        layer.handle = doc.allocate_handle();
        doc.layers.add(layer).expect("layer added");
    }

    fn add_line(app: &mut OpenCADStudio, from: f64, to: f64, layer: &str, linetype: &str) {
        let mut line = Line::from_points(
            Vector3::new(from, 0.0, 0.0),
            Vector3::new(to, 0.0, 0.0),
        );
        line.common.layer = layer.to_string();
        line.common.linetype = linetype.to_string();
        let i = app.active_tab;
        app.tabs[i].scene.add_entity(EntityType::Line(line));
    }

    fn add_line_on(app: &mut OpenCADStudio, from: f64, to: f64, y: f64, layer: &str) -> codec::Handle {
        let mut line = Line::from_points(Vector3::new(from, y, 0.0), Vector3::new(to, y, 0.0));
        line.common.layer = layer.to_string();
        let i = app.active_tab;
        app.tabs[i].scene.add_entity(EntityType::Line(line))
    }

    /// OVERKILL_APPLY through the app on 3,000 coincident lines on one layer and
    /// 3,000 distinct lines, each on a layer of its own. One copy of the
    /// duplicates stays, the distinct lines are untouched, and the cleanup is one
    /// undo step. Only objects that share a merge group are paired, so the pair
    /// checks stay at the duplicate count, and each object is normalized once.
    #[test]
    fn overkill_apply_pairs_only_within_a_layer_and_is_one_undo_step() {
        use crate::modules::draw::modify::overkill::{NORMALIZED_COPIES, PAIR_CHECKS};
        const COUNT: usize = 3_000;
        let mut app = fresh_app();
        let i = app.active_tab;
        add_layer(&mut app, "DUPS");
        let mut handles: Vec<codec::Handle> = (0..COUNT)
            .map(|_| add_line_on(&mut app, 0.0, 1.0, 0.0, "DUPS"))
            .collect();
        let mut distinct = Vec::with_capacity(COUNT);
        for k in 0..COUNT {
            let layer = format!("D{k}");
            add_layer(&mut app, &layer);
            distinct.push((add_line_on(&mut app, 0.0, 1.0, 10.0 + k as f64, &layer), 10.0 + k as f64));
        }
        handles.extend(distinct.iter().map(|(h, _)| *h));
        app.tabs[i].scene.replace_selection(handles.iter().copied().collect());
        let undo_before = app.tabs[i].history.undo_stack.len();
        PAIR_CHECKS.with(|count| count.set(0));
        NORMALIZED_COPIES.with(|count| count.set(0));

        succeeds(&mut app, |a| a.dispatch_command("OVERKILL_APPLY 1e-6 0 0 1 1 1"));
        app.finish_all_pending_history();

        let pairs = PAIR_CHECKS.with(|count| count.get());
        let copies = NORMALIZED_COPIES.with(|count| count.get());
        let doc = &app.tabs[i].scene.document;
        let kept = handles[..COUNT].iter().filter(|h| doc.get_entity(**h).is_some()).count();
        assert_eq!(kept, 1, "one copy of the coincident lines stays");
        for (handle, y) in &distinct {
            match doc.get_entity(*handle) {
                Some(EntityType::Line(line)) => {
                    assert_eq!((line.start.y, line.end.y), (*y, *y), "distinct line {y} is unchanged");
                }
                _ => panic!("distinct line at y={y} was removed"),
            }
        }
        assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before + 1, "one undo step");
        assert!(pairs <= 3 * COUNT, "{pairs} pair checks for {} objects", 2 * COUNT);
        assert!(copies <= 2 * (2 * COUNT), "{copies} normalized copies for {} objects", 2 * COUNT);
    }

    /// Bucketing keeps the real matches: an overlap on one layer still merges, and
    /// a duplicate on another layer is not merged with it.
    #[test]
    fn overkill_apply_still_merges_overlaps_within_a_layer_only() {
        let mut app = fresh_app();
        add_layer(&mut app, "A");
        add_layer(&mut app, "B");
        let first = add_line_on(&mut app, 0.0, 2.0, 0.0, "A");
        let overlap = add_line_on(&mut app, 1.0, 3.0, 0.0, "A");
        let other_layer = add_line_on(&mut app, 0.0, 2.0, 0.0, "B");
        app.tabs[app.active_tab].scene.replace_selection([first, overlap, other_layer].into_iter().collect());

        succeeds(&mut app, |a| a.dispatch_command("OVERKILL_APPLY 1e-6 0 0 1 1 1"));

        let doc = &app.tabs[app.active_tab].scene.document;
        assert!(doc.get_entity(overlap).is_none(), "the overlapping line on the same layer is merged away");
        match doc.get_entity(first) {
            Some(EntityType::Line(line)) => {
                let (lo, hi) = (line.start.x.min(line.end.x), line.start.x.max(line.end.x));
                assert_eq!((lo, hi), (0.0, 3.0), "the kept line spans the union");
            }
            _ => panic!("the kept line is missing"),
        }
        assert!(doc.get_entity(other_layer).is_some(), "a line on another layer is not merged");
    }

    /// The type, names and verification prompts run in order, and an unused
    /// layer goes while the one with an object on it stays.
    #[test]
    fn purge_asks_for_the_type_then_the_names_then_verifies_them() {
        let mut app = fresh_app();
        let i = app.active_tab;
        add_layer(&mut app, "LAY1");
        add_layer(&mut app, "LAY2");
        add_line(&mut app, 0.0, 10.0, "LAY2", "ByLayer");

        succeeds(&mut app, |a| a.run_command_line("PURGE"));
        assert_eq!(
            prompt(&app).as_deref(),
            Some("PURGE  Enter type of unused objects to purge [Blocks/Dimstyles/Groups/LAyers/LTypes/MUltileaderstyles/Mlinestyles/textSTyles/Tablestyles/Regapps/Zero-length geometry/Empty text objects/Orphaned data/All] <All>:")
        );
        let _ = app.feed_active_cmd("LA");
        assert_eq!(prompt(&app).as_deref(), Some("PURGE  Enter name(s) to purge <*>:"));
        let _ = app.feed_active_cmd("*");
        assert_eq!(
            prompt(&app).as_deref(),
            Some("PURGE  Verify each name to be purged? [Yes/No] <Y>:")
        );
        let _ = app.feed_active_cmd("N");
        assert!(app.tabs[i].active_cmd.is_none(), "PURGE ends after the purge");
        let doc = &app.tabs[i].scene.document;
        assert!(!doc.layers.contains("LAY1"), "the unused layer goes");
        assert!(doc.layers.contains("LAY2"), "the layer with an object on it stays");
        assert!(history(&app).contains("1 layer(s)"), "{}", history(&app));
    }

    /// The PURGE header states the nested-items and orphaned-data values TYREX uses,
    /// and it is printed before the type prompt.
    #[test]
    fn purge_prints_the_nested_and_orphaned_header_before_the_type_prompt() {
        let mut app = fresh_app();
        succeeds(&mut app, |a| a.run_command_line("PURGE"));
        let text = history(&app);
        let header = text.find("Nested items = Off    Orphaned data = Off");
        let prompt_at = text.find("Enter type of unused objects");
        match (header, prompt_at) {
            (Some(h), Some(p)) => assert!(h < p, "header must come first: {text}"),
            _ => panic!("header or type prompt missing: {text}"),
        }
    }

    /// Named purge: the unused layer goes and the one in use is refused by name.
    #[test]
    fn purge_named_layers_removes_the_unused_one_and_names_the_one_in_use() {
        let mut app = fresh_app();
        let i = app.active_tab;
        add_layer(&mut app, "LAY1");
        add_layer(&mut app, "LAY2");
        add_line(&mut app, 0.0, 10.0, "LAY2", "ByLayer");

        succeeds(&mut app, |a| a.run_command_line("PURGE"));
        let _ = app.feed_active_cmd("LA");
        let _ = app.feed_active_cmd("LAY1,LAY2");
        let _ = app.feed_active_cmd("N");
        let doc = &app.tabs[i].scene.document;
        assert!(!doc.layers.contains("LAY1"));
        assert!(doc.layers.contains("LAY2"));
        assert!(
            history(&app).contains("PURGE: \"LAY2\" is in use or not found."),
            "the layer in use is named: {}",
            history(&app)
        );
    }

    /// Verifying each name: the answer for each name decides whether it goes.
    #[test]
    fn verifying_each_name_purges_only_the_names_answered_yes() {
        let mut app = fresh_app();
        let i = app.active_tab;
        add_layer(&mut app, "LAY1");
        add_layer(&mut app, "LAY2");

        succeeds(&mut app, |a| a.run_command_line("PURGE"));
        let _ = app.feed_active_cmd("LA");
        let _ = app.feed_active_cmd("*");
        let _ = app.feed_active_cmd("Y");
        assert_eq!(prompt(&app).as_deref(), Some("PURGE  Purge \"LAY1\"? [Yes/No] <Y>:"));
        let _ = app.feed_active_cmd("N");
        assert_eq!(prompt(&app).as_deref(), Some("PURGE  Purge \"LAY2\"? [Yes/No] <Y>:"));
        let _ = app.feed_active_cmd("");
        assert!(app.tabs[i].active_cmd.is_none());
        let doc = &app.tabs[i].scene.document;
        assert!(doc.layers.contains("LAY1"), "the name answered No stays");
        assert!(!doc.layers.contains("LAY2"), "the name answered Enter (Yes) goes");
    }

    /// Linetypes and dimension styles, as their own categories: the unused ones
    /// go, and the one an entity or the header uses is kept.
    #[test]
    fn unused_linetypes_and_dimstyles_go_and_used_ones_stay() {
        let mut app = fresh_app();
        let i = app.active_tab;
        {
            let doc = &mut app.tabs[i].scene.document;
            doc.line_types.add(LineType::new("UNUSEDLT")).expect("linetype added");
            doc.line_types.add(LineType::new("USEDLT")).expect("linetype added");
            doc.dim_styles.add(DimStyle::new("MYDIM")).expect("dimstyle added");
            doc.dim_styles.add(DimStyle::new("CURDIM")).expect("dimstyle added");
            doc.header.current_dimstyle_name = "CURDIM".into();
        }
        add_line(&mut app, 0.0, 10.0, "0", "USEDLT");

        succeeds(&mut app, |a| a.run_command_line("PURGE"));
        let _ = app.feed_active_cmd("LT");
        let _ = app.feed_active_cmd("*");
        let _ = app.feed_active_cmd("N");
        {
            let doc = &app.tabs[i].scene.document;
            assert!(!doc.line_types.contains("UNUSEDLT"), "the unused linetype goes");
            assert!(doc.line_types.contains("USEDLT"), "the linetype an entity uses stays");
        }

        succeeds(&mut app, |a| a.run_command_line("PURGE"));
        let _ = app.feed_active_cmd("D");
        let _ = app.feed_active_cmd("*");
        let _ = app.feed_active_cmd("N");
        let doc = &app.tabs[i].scene.document;
        assert!(!doc.dim_styles.contains("MYDIM"), "the unused dimension style goes");
        assert!(doc.dim_styles.contains("CURDIM"), "the current dimension style stays");
    }

    /// -PURGE Z removes the zero-length line and keeps the real line.
    #[test]
    fn purge_z_removes_a_zero_length_line_and_keeps_a_real_one() {
        let mut app = fresh_app();
        let i = app.active_tab;
        add_line(&mut app, 20.0, 20.0, "0", "ByLayer");
        add_line(&mut app, 0.0, 10.0, "0", "ByLayer");
        let before = app.tabs[i].scene.document.entity_count();

        succeeds(&mut app, |a| a.run_command_line("PURGE"));
        let _ = app.feed_active_cmd("Z");
        assert!(app.tabs[i].active_cmd.is_none(), "zero-length geometry needs no names");
        assert_eq!(app.tabs[i].scene.document.entity_count(), before - 1);
        let kept: Vec<f64> = app.tabs[i]
            .scene
            .document
            .entities()
            .filter_map(|e| match e {
                EntityType::Line(l) => Some(l.end.x),
                _ => None,
            })
            .collect();
        assert_eq!(kept, vec![10.0], "only the 0-10 line is left");
        assert!(history(&app).contains("1 zero-length object(s)"), "{}", history(&app));
    }

    #[test]
    fn purge_e_removes_an_empty_text_object_and_keeps_text_with_words() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let empty = Text { value: String::new(), ..Text::default() };
        let words = Text { value: "Hi".to_string(), ..Text::default() };
        app.tabs[i].scene.add_entity(EntityType::Text(empty));
        app.tabs[i].scene.add_entity(EntityType::Text(words));

        succeeds(&mut app, |a| a.run_command_line("PURGE"));
        let _ = app.feed_active_cmd("E");
        let texts: Vec<String> = app.tabs[i]
            .scene
            .document
            .entities()
            .filter_map(|e| match e {
                EntityType::Text(t) => Some(t.value.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(texts, vec!["Hi".to_string()]);
    }

    /// An unknown type is named and the prompt stays up for another answer.
    #[test]
    fn an_unknown_purge_type_is_named_and_the_prompt_stays() {
        let mut app = fresh_app();
        let i = app.active_tab;
        succeeds(&mut app, |a| a.run_command_line("PURGE"));
        let _ = app.feed_active_cmd("QQ");
        assert!(history(&app).contains("PURGE: \"QQ\" is not a type of unused object."));
        assert!(app.tabs[i].active_cmd.is_some());
        succeeds(&mut app, |a| a.feed_command(crate::command::StepInput::Escape));
        assert!(app.tabs[i].active_cmd.is_none());
    }

    /// Runs a named PURGE through its prompts as a typed `-PURGE` does: the
    /// type, the names, and No to the verification. A one-line `PURGE LA *`
    /// would feed its words to those prompts and stop at the Verify step.
    fn purge_named_through_prompts(app: &mut OpenCADStudio, code: &str, names: &str) {
        succeeds(app, |a| a.run_command_line("PURGE"));
        let _ = app.feed_active_cmd(code);
        let _ = app.feed_active_cmd(names);
        let _ = app.feed_active_cmd("N");
    }

    /// A dimension style a leader or a tolerance names is in use, as AutoCAD keeps it.
    #[test]
    fn purge_keeps_a_dimension_style_a_leader_or_tolerance_names() {
        use codec::entities::{Leader, Tolerance};
        let mut app = fresh_app();
        let i = app.active_tab;
        let doc = &mut app.tabs[i].scene.document;
        doc.dim_styles.add(DimStyle::new("LEADSTY")).expect("dimstyle added");
        doc.dim_styles.add(DimStyle::new("TOLSTY")).expect("dimstyle added");
        doc.dim_styles.add(DimStyle::new("LOOSESTY")).expect("dimstyle added");
        let mut leader = Leader::default();
        leader.dimension_style = "LEADSTY".into();
        app.tabs[i].scene.add_entity(EntityType::Leader(leader));
        let mut tolerance = Tolerance::default();
        tolerance.dimension_style_name = "TOLSTY".into();
        app.tabs[i].scene.add_entity(EntityType::Tolerance(tolerance));

        purge_named_through_prompts(&mut app, "D", "*");
        let doc = &app.tabs[i].scene.document;
        assert!(doc.dim_styles.contains("LEADSTY"), "the leader's style stays");
        assert!(doc.dim_styles.contains("TOLSTY"), "the tolerance's style stays");
        assert!(!doc.dim_styles.contains("LOOSESTY"), "the unused style goes");
    }

    /// A linetype a multiline style element or a multileader names is in use.
    #[test]
    fn purge_keeps_a_linetype_a_multiline_style_or_multileader_names() {
        use codec::entities::MultiLeader;
        use codec::objects::{MLineStyle, MLineStyleElement, ObjectType};
        let mut app = fresh_app();
        let i = app.active_tab;
        let doc = &mut app.tabs[i].scene.document;
        for name in ["MLDASH", "ELEMDASH", "LOOSELT"] {
            let mut linetype = LineType::new(name);
            linetype.handle = doc.allocate_handle();
            doc.line_types.add(linetype).expect("linetype added");
        }
        let mlstyle_handle = doc.allocate_handle();
        let mut mlstyle = MLineStyle::new("MLSTY");
        mlstyle.handle = mlstyle_handle;
        let mut element = MLineStyleElement::new(0.0);
        element.linetype = "ELEMDASH".into();
        mlstyle.elements.push(element);
        doc.objects.insert(mlstyle_handle, ObjectType::MLineStyle(mlstyle));
        let mldash = doc.line_types.get("MLDASH").expect("linetype").handle;
        let mut leader = MultiLeader::default();
        leader.line_type_handle = Some(mldash);
        app.tabs[i].scene.add_entity(EntityType::MultiLeader(Box::new(leader)));

        purge_named_through_prompts(&mut app, "LT", "*");
        let doc = &app.tabs[i].scene.document;
        assert!(doc.line_types.contains("ELEMDASH"), "the multiline style element's linetype stays");
        assert!(doc.line_types.contains("MLDASH"), "the multileader's linetype stays");
        assert!(!doc.line_types.contains("LOOSELT"), "the unused linetype goes");
    }

    /// A text style a table cell names is in use; the unused one goes.
    #[test]
    fn purge_keeps_a_text_style_a_table_cell_names() {
        use codec::entities::Table;
        use codec::tables::TextStyle;
        let mut app = fresh_app();
        let i = app.active_tab;
        let doc = &mut app.tabs[i].scene.document;
        doc.text_styles.add(TextStyle::new("CELLSTY")).expect("text style added");
        doc.text_styles.add(TextStyle::new("LOOSESTY")).expect("text style added");
        let mut table = Table::new(Vector3::ZERO, 1, 1);
        table.set_cell_text(0, 0, "Qty");
        if let Some(cell) = table.cell_mut(0, 0) {
            for content in cell.contents.iter_mut() {
                content.text_style_name = "CELLSTY".into();
            }
        }
        app.tabs[i].scene.add_entity(EntityType::Table(Box::new(table)));

        purge_named_through_prompts(&mut app, "ST", "*");
        let doc = &app.tabs[i].scene.document;
        assert!(doc.text_styles.contains("CELLSTY"), "the table cell's style stays");
        assert!(!doc.text_styles.contains("LOOSESTY"), "the unused style goes");
    }

    /// A layer a viewport freezes is in use; its freeze stays with the viewport.
    #[test]
    fn purge_keeps_a_layer_a_viewport_freezes() {
        use codec::entities::Viewport;
        let mut app = fresh_app();
        let i = app.active_tab;
        add_layer(&mut app, "FROZEN");
        add_layer(&mut app, "LOOSE");
        let frozen = app.tabs[i].scene.document.layers.get("FROZEN").expect("layer").handle;
        let mut viewport = Viewport::default();
        viewport.frozen_layers = vec![frozen];
        app.tabs[i].scene.add_entity(EntityType::Viewport(viewport));

        purge_named_through_prompts(&mut app, "LA", "*");
        let doc = &app.tabs[i].scene.document;
        assert!(doc.layers.contains("FROZEN"), "the viewport's frozen layer stays");
        assert!(!doc.layers.contains("LOOSE"), "the unused layer goes");
        let kept: Vec<_> = doc
            .entities()
            .filter_map(|e| match e {
                EntityType::Viewport(v) => Some(v.frozen_layers.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(kept, vec![vec![frozen]], "the viewport keeps its freeze list");
    }

    /// PURGE Z removes a zero-radius arc and a polyline whose vertices coincide,
    /// and keeps the real arc.
    #[test]
    fn purge_z_removes_zero_length_polylines_and_arcs() {
        use codec::entities::{Arc, Polyline2D, Vertex2D};
        let mut app = fresh_app();
        let i = app.active_tab;
        let mut polyline = Polyline2D::default();
        for _ in 0..2 {
            polyline.vertices.push(Vertex2D::new(Vector3::new(4.0, 4.0, 0.0)));
        }
        app.tabs[i].scene.add_entity(EntityType::Polyline2D(polyline));
        let mut zero_arc = Arc::default();
        zero_arc.radius = 0.0;
        app.tabs[i].scene.add_entity(EntityType::Arc(zero_arc));
        let mut real = Arc::default();
        real.radius = 5.0;
        real.end_angle = std::f64::consts::FRAC_PI_2;
        app.tabs[i].scene.add_entity(EntityType::Arc(real));

        succeeds(&mut app, |a| a.run_command_line("PURGE Z"));
        let doc = &app.tabs[i].scene.document;
        assert!(doc.entities().all(|e| !matches!(e, EntityType::Polyline2D(_))), "the coincident polyline goes");
        let arcs: Vec<f64> = doc
            .entities()
            .filter_map(|e| match e {
                EntityType::Arc(a) => Some(a.radius),
                _ => None,
            })
            .collect();
        assert_eq!(arcs, vec![5.0], "only the real arc is left");
        assert!(history(&app).contains("2 zero-length object(s)"), "{}", history(&app));
    }

    /// A zero-length line that is selected leaves the selection when PURGE erases it.
    #[test]
    fn purge_z_takes_a_selected_zero_length_line_out_of_the_selection() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let mut line = Line::from_points(Vector3::new(7.0, 0.0, 0.0), Vector3::new(7.0, 0.0, 0.0));
        line.common.layer = "0".to_string();
        let handle = app.tabs[i].scene.add_entity(EntityType::Line(line));
        app.tabs[i].scene.selected.insert(handle);
        assert!(app.tabs[i].scene.selected.contains(&handle));

        succeeds(&mut app, |a| a.run_command_line("PURGE Z"));
        assert!(app.tabs[i].scene.document.get_entity(handle).is_none(), "the line is erased");
        assert!(!app.tabs[i].scene.selected.contains(&handle), "the erased line leaves the selection");
    }
}

#[cfg(test)]
mod msltscale_tests {
    use crate::app::test_outcome::{refused, reply_ok, succeeds};
    use crate::app::OpenCADStudio;

    fn fresh_app() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app
    }

    fn msltscale_entry(app: &OpenCADStudio) -> Option<String> {
        crate::io::drawing_variable(&app.tabs[app.active_tab].scene.document, "MSLTSCALE")
    }

    fn mirror(app: &OpenCADStudio) -> bool {
        app.tabs[app.active_tab].scene.document.header.model_space_linetype_scaling
    }

    /// AutoCAD's default is on (`Enter new value for MSLTSCALE <1>:`), and a
    /// drawing that never set it has no variable-dictionary entry.
    #[test]
    fn a_new_drawing_scales_model_space_linetypes_by_default() {
        let app = fresh_app();
        assert!(mirror(&app));
        assert_eq!(msltscale_entry(&app), None);
    }

    /// SETVAR MSLTSCALE and the typed command set the header mirror and the
    /// AcDbVariableDictionary entry AutoCAD writes ("0" or "1"), and mark the drawing modified.
    #[test]
    fn msltscale_sets_the_mirror_and_the_variable_dictionary() {
        let mut app = fresh_app();
        let i = app.active_tab;
        succeeds(&mut app, |a| a.run_command_line("MSLTSCALE 0"));
        assert!(!mirror(&app));
        assert_eq!(msltscale_entry(&app).as_deref(), Some("0"));
        assert!(app.tabs[i].dirty);
        assert!(app.command_line.history_plain_text().contains("MSLTSCALE = 0"));

        succeeds(&mut app, |a| a.run_command_line("SETVAR MSLTSCALE 1"));
        assert!(mirror(&app));
        assert_eq!(msltscale_entry(&app).as_deref(), Some("1"));
    }

    /// AutoCAD answers any other value with `Requires 0 or 1 only.`, and the
    /// drawing keeps its setting.
    #[test]
    fn msltscale_refuses_values_other_than_0_or_1() {
        let mut app = fresh_app();
        succeeds(&mut app, |a| a.run_command_line("MSLTSCALE 0"));
        refused(&mut app, "Requires 0 or 1 only.", |a| a.run_command_line("MSLTSCALE 2"));
        refused(&mut app, "Requires 0 or 1 only.", |a| a.run_command_line("SETVAR MSLTSCALE PSLTSCALE"));
        assert!(!mirror(&app));
        assert_eq!(msltscale_entry(&app).as_deref(), Some("0"));
        assert!(app
            .command_line
            .history_plain_text()
            .contains("Requires 0 or 1 only."));
    }

    /// A bare MSLTSCALE reports the value and waits for a new one, as AutoCAD does.
    #[test]
    fn bare_msltscale_prompts_with_the_current_value() {
        let mut app = fresh_app();
        succeeds(&mut app, |a| a.run_command_line("MSLTSCALE"));
        assert!(app
            .command_line
            .history_plain_text()
            .contains("Enter new value for MSLTSCALE <1>:"));
    }

    /// The setting is stored as a variable-dictionary entry, so it reads back
    /// from DXF and DWG, and a file without the entry opens with the default.
    #[test]
    fn msltscale_round_trips_through_dxf_and_dwg() {
        let mut app = fresh_app();
        let i = app.active_tab;
        succeeds(&mut app, |a| a.run_command_line("MSLTSCALE 0"));

        let dxf = codec::DxfWriter::new(&app.tabs[i].scene.document)
            .write_to_vec()
            .expect("write DXF");
        assert!(String::from_utf8_lossy(&dxf).contains("MSLTSCALE"));
        let mut read = codec::DxfReader::from_reader(std::io::Cursor::new(dxf))
            .expect("open DXF")
            .read()
            .expect("read DXF");
        assert_eq!(crate::io::drawing_variable(&read, "MSLTSCALE").as_deref(), Some("0"));
        crate::io::adopt_model_space_linetype_scaling(&mut read);
        assert!(!read.header.model_space_linetype_scaling);

        let dwg = codec::DwgWriter::write_to_vec(&app.tabs[i].scene.document).expect("write DWG");
        let mut read = codec::DwgReader::from_stream(std::io::Cursor::new(dwg))
            .read()
            .expect("read DWG");
        assert_eq!(crate::io::drawing_variable(&read, "MSLTSCALE").as_deref(), Some("0"));
        crate::io::adopt_model_space_linetype_scaling(&mut read);
        assert!(!read.header.model_space_linetype_scaling);

        // A drawing with no entry reads back as AutoCAD's default, on.
        let fresh = fresh_app();
        let bytes = codec::DxfWriter::new(&fresh.tabs[fresh.active_tab].scene.document)
            .write_to_vec()
            .expect("write DXF");
        let mut read = codec::DxfReader::from_reader(std::io::Cursor::new(bytes))
            .expect("open DXF")
            .read()
            .expect("read DXF");
        read.header.model_space_linetype_scaling = false;
        crate::io::adopt_model_space_linetype_scaling(&mut read);
        assert!(read.header.model_space_linetype_scaling);
    }

    /// LINEWEIGHT sets the current lineweight the next object takes, and
    /// CELWEIGHT reads and sets that same header value (V1-019).
    #[test]
    fn lineweight_command_sets_the_current_lineweight_and_celweight_is_settable() {
        let mut app = crate::app::OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        let i = app.active_tab;

        reply_ok(&app.automation_op(r#"{"op":"run","cmd":"LINEWEIGHT 0.35"}"#));
        assert_eq!(app.tabs[i].scene.document.header.current_line_weight, 35);
        assert_eq!(
            app.ribbon.active_lineweight,
            codec::types::LineWeight::from_value(35)
        );

        reply_ok(&app.automation_op(r#"{"op":"run","cmd":"SETVAR CELWEIGHT 50"}"#));
        assert_eq!(app.tabs[i].scene.document.header.current_line_weight, 50);
    }
}

#[cfg(test)]
mod sysvar_word_and_dim_range_tests {
    use crate::app::test_outcome::{refused, reply_ok, succeeds};
    use crate::app::{Message, OpenCADStudio};
    use crate::command::StepInput;
    use codec::entities::{Circle, Line};
    use codec::tables::DimStyle;
    use codec::types::Vector3;
    use codec::EntityType;
    use glam::DVec3;

    fn fresh_app() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        app
    }

    fn history(app: &OpenCADStudio) -> String {
        app.command_line.history_plain_text()
    }

    fn last_line(app: &OpenCADStudio) -> String {
        history(app).lines().last().unwrap_or_default().to_string()
    }

    /// Types one line at the command line, as the user does.
    fn submit_line(app: &mut OpenCADStudio, line: &str) {
        let _ = app.update(Message::CommandInput(line.to_string()));
        let _ = app.update(Message::CommandSubmit);
    }

    fn current_style(app: &OpenCADStudio) -> DimStyle {
        let doc = &app.tabs[app.active_tab].scene.document;
        doc.dim_styles
            .get(&doc.header.current_dimstyle_name)
            .cloned()
            .expect("the current dimension style")
    }

    /// CD1-024: a variable name typed alone asks for its value, showing the
    /// current one, and a value typed next sets it as SETVAR does.
    #[test]
    fn a_dimension_variable_typed_alone_asks_then_sets_the_current_style() {
        let mut app = fresh_app();
        submit_line(&mut app, "DIMSCALE");
        let current = current_style(&app).dimscale;
        assert_eq!(last_line(&app), format!("Enter new value for DIMSCALE <{current:.4}>:"));
        submit_line(&mut app, "2");
        assert_eq!(current_style(&app).dimscale, 2.0, "the value typed at the prompt is stored");
        assert!(app.pending_setvar.is_none(), "the prompt is answered");
    }

    #[test]
    fn a_header_variable_typed_alone_sets_the_drawing_value() {
        let mut app = fresh_app();
        let i = app.active_tab;
        submit_line(&mut app, "FILLETRAD");
        assert!(last_line(&app).starts_with("Enter new value for FILLETRAD <"), "{}", last_line(&app));
        submit_line(&mut app, "5");
        assert_eq!(app.tabs[i].scene.document.header.fillet_radius, 5.0);
    }

    /// Enter at the prompt keeps the value.
    #[test]
    fn enter_at_the_variable_prompt_keeps_the_value() {
        let mut app = fresh_app();
        let i = app.active_tab;
        app.tabs[i].scene.document.header.fillet_radius = 3.0;
        submit_line(&mut app, "FILLETRAD");
        submit_line(&mut app, "");
        assert_eq!(app.tabs[i].scene.document.header.fillet_radius, 3.0);
        assert!(app.pending_setvar.is_none());
    }

    /// A word that is neither a command nor a variable is still an unknown command.
    #[test]
    fn an_unknown_word_still_gives_unknown_command() {
        let mut app = fresh_app();
        submit_line(&mut app, "ZZQWERTYX");
        assert!(
            history(&app).contains("Unknown command \"ZZQWERTYX\".  Press F1 for help."),
            "{}",
            history(&app)
        );
        assert!(app.pending_setvar.is_none());
    }

    /// CD1-025: the length variables take the values AutoCAD 2027 takes.
    #[test]
    fn dimension_lengths_take_the_negative_values_autocad_takes() {
        let mut app = fresh_app();
        for line in [
            "SETVAR DIMCEN -2.5",
            "SETVAR DIMFXL -1",
            "SETVAR DIMGAP -1",
            "SETVAR DIMTM -1",
            "SETVAR DIMTP -1",
            "SETVAR DIMTVP -1",
            "SETVAR DIMLFAC -1",
        ] {
            succeeds(&mut app, |a| a.run_command_line(line));
            assert!(!history(&app).contains("SETVAR:"), "{line}: {}", history(&app));
        }
        let style = current_style(&app);
        assert_eq!(style.dimcen, -2.5);
        assert_eq!(style.dimfxl, -1.0);
        assert_eq!(style.dimgap, -1.0);
        assert_eq!(style.dimtvp, -1.0);
        assert_eq!(style.dimlfac, -1.0);
    }

    /// Zero is refused for the factors and text height that AutoCAD refuses it for,
    /// and a refused value changes nothing.
    #[test]
    fn dimension_lengths_refuse_zero_where_autocad_refuses_it() {
        let mut app = fresh_app();
        let before = current_style(&app);
        refused(&mut app, "SETVAR: a positive number is required.", |a| a.run_command_line("SETVAR DIMALTF 0"));
        assert!(history(&app).contains("SETVAR: a positive number is required."), "{}", history(&app));
        refused(&mut app, "SETVAR: a positive number is required.", |a| a.run_command_line("SETVAR DIMTFAC 0"));
        assert!(history(&app).contains("SETVAR: a positive number is required."), "{}", history(&app));
        refused(&mut app, "SETVAR: a positive number is required.", |a| a.run_command_line("SETVAR DIMTXT 0"));
        assert!(history(&app).contains("SETVAR: a positive number is required."), "{}", history(&app));
        refused(&mut app, "SETVAR: a non-zero number is required.", |a| a.run_command_line("SETVAR DIMLFAC 0"));
        assert!(history(&app).contains("SETVAR: a non-zero number is required."), "{}", history(&app));
        let style = current_style(&app);
        assert_eq!((style.dimaltf, style.dimtfac, style.dimtxt), (before.dimaltf, before.dimtfac, before.dimtxt));
        assert_eq!(style.dimlfac, before.dimlfac);
    }

    #[test]
    fn dimension_lengths_accept_zero_where_autocad_accepts_it() {
        let mut app = fresh_app();
        for line in [
            "SETVAR DIMSCALE 0",
            "SETVAR DIMASZ 0",
            "SETVAR DIMRND 0",
            "SETVAR DIMTSZ 0",
            "SETVAR DIMEXO 0",
            "SETVAR DIMDLE 0",
        ] {
            succeeds(&mut app, |a| a.run_command_line(line));
            assert!(!history(&app).contains("SETVAR:"), "{line}: {}", history(&app));
        }
        let style = current_style(&app);
        assert_eq!((style.dimscale, style.dimasz, style.dimrnd), (0.0, 0.0, 0.0));
    }

    /// DIMJOGANG is an angle in radians: 1 is accepted, 0 and 100 are refused.
    #[test]
    fn dimjogang_takes_five_to_ninety_degrees_in_radians() {
        let mut app = fresh_app();
        succeeds(&mut app, |a| a.run_command_line("SETVAR DIMJOGANG 1"));
        assert!(!history(&app).contains("SETVAR:"), "{}", history(&app));
        assert_eq!(current_style(&app).dimjogang, 1.0);
        refused(&mut app, "SETVAR: DIMJOGANG must be from 5 to 90 degrees (in radians, 0.0873 to 1.5708).", |a| a.run_command_line("SETVAR DIMJOGANG 0"));
        assert!(history(&app).contains("DIMJOGANG must be from 5 to 90 degrees"), "{}", history(&app));
        refused(&mut app, "SETVAR: DIMJOGANG must be from 5 to 90 degrees (in radians, 0.0873 to 1.5708).", |a| a.run_command_line("SETVAR DIMJOGANG 100"));
        assert_eq!(current_style(&app).dimjogang, 1.0, "a refused angle changes nothing");
    }

    /// `SETVAR DIMCEN -2.5` then DIMCENTER on a circle draws the centre cross.
    #[test]
    fn a_negative_dimcen_set_through_setvar_draws_the_centre_lines() {
        let mut app = fresh_app();
        let i = app.active_tab;
        succeeds(&mut app, |a| a.run_command_line("SETVAR DIMCEN -2.5"));
        let mut circle = Circle::new();
        circle.center = Vector3::new(0.0, 0.0, 0.0);
        circle.radius = 10.0;
        let handle = app.tabs[i].scene.add_entity(EntityType::Circle(circle));
        let lines_before = app.tabs[i]
            .scene
            .document
            .entities()
            .filter(|e| matches!(e, EntityType::Line(_)))
            .count();

        succeeds(&mut app, |a| a.dispatch_command("DIMCENTER"));
        succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(handle, DVec3::new(10.0, 0.0, 0.0))));

        let lengths: Vec<f64> = app.tabs[i]
            .scene
            .document
            .entities()
            .filter_map(|e| match e {
                EntityType::Line(Line { start, end, .. }) => Some(
                    ((end.x - start.x).powi(2) + (end.y - start.y).powi(2) + (end.z - start.z).powi(2))
                        .sqrt(),
                ),
                _ => None,
            })
            .collect();
        // The cross (two lines of half-length 2.5) plus four centre lines from
        // 5.0 out to radius 10 + 2.5, each 7.5 long.
        assert_eq!(lengths.len() - lines_before, 6, "the cross and four centre lines: {lengths:?}");
        let near = |target: f64| lengths.iter().filter(|len| (*len - target).abs() < 1e-9).count();
        assert_eq!(near(5.0), 2, "the centre cross is two lines of length 5: {lengths:?}");
        assert_eq!(near(7.5), 4, "four centre lines of length 7.5: {lengths:?}");
    }
}

#[cfg(test)]
mod chprop_purge_repair_tests {
    use crate::app::test_outcome::{refused, succeeds};
    use crate::app::OpenCADStudio;
    use codec::entities::Line;
    use codec::types::{Color, Vector3};
    use codec::{EntityType, Handle};

    fn fresh_app() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app
    }

    fn history(app: &OpenCADStudio) -> String {
        app.command_line.history_plain_text()
    }

    /// A line on layer 0 that is selected, so CHPROP has an object to change.
    fn selected_line(app: &mut OpenCADStudio) -> Handle {
        let i = app.active_tab;
        let line = Line::from_points(Vector3::new(0.0, 0.0, 0.0), Vector3::new(10.0, 0.0, 0.0));
        let handle = app.tabs[i].scene.add_entity(EntityType::Line(line));
        app.tabs[i].scene.selected.insert(handle);
        handle
    }

    /// The packed DXF transparency of an object, as the file stores it.
    fn transparency_of(app: &OpenCADStudio, handle: Handle) -> i32 {
        let entity = app.tabs[app.active_tab].scene.document.get_entity(handle).expect("the line");
        entity.common().transparency.to_dxf_value()
    }

    /// CHPROP TRANSPARENCY 50 stores the AutoCAD packed value 0x0200007F, and a
    /// value outside 0 to 90 is refused with the object's transparency unchanged
    /// (Q1-023).
    #[test]
    fn chprop_transparency_stores_the_autocad_value_and_refuses_out_of_range() {
        let mut app = fresh_app();
        let handle = selected_line(&mut app);

        succeeds(&mut app, |a| a.run_command_line("CHPROP TRANSPARENCY 50"));
        assert_eq!(transparency_of(&app, handle), 0x0200007F, "{}", history(&app));

        for bad in ["91", "-1"] {
            let before = transparency_of(&app, handle);
            refused(&mut app, &format!("invalid value '{bad}' for TRANSPARENCY"), |a| {
                a.run_command_line(&format!("CHPROP TRANSPARENCY {bad}"))
            });
            assert!(
                history(&app).contains(&format!("invalid value '{bad}' for TRANSPARENCY")),
                "{}",
                history(&app)
            );
            assert_eq!(transparency_of(&app, handle), before, "a refused {bad} changes nothing");
        }
    }

    /// The layer name an object is on.
    fn layer_of(app: &OpenCADStudio, handle: Handle) -> String {
        let entity = app.tabs[app.active_tab].scene.document.get_entity(handle).expect("the line");
        entity.common().layer.clone()
    }

    /// The linetype name an object carries and the handle of its linetype.
    fn linetype_of(app: &OpenCADStudio, handle: Handle) -> (String, Option<Handle>) {
        let entity = app.tabs[app.active_tab].scene.document.get_entity(handle).expect("the line");
        let common = entity.common();
        (common.linetype.clone(), common.linetype_handle)
    }

    /// CHPROP LAYER names a layer the drawing does not define: it is refused by
    /// name and the object stays on its layer (Q1-024).
    #[test]
    fn chprop_layer_refuses_an_undefined_layer_and_leaves_the_object() {
        let mut app = fresh_app();
        let handle = selected_line(&mut app);
        let before = layer_of(&app, handle);

        refused(&mut app, "CHPROP: layer \"NOSUCHLAYER\" is not defined.", |a| a.run_command_line("CHPROP LAYER NOSUCHLAYER"));
        assert!(
            history(&app).contains("CHPROP: layer \"NOSUCHLAYER\" is not defined."),
            "{}",
            history(&app)
        );
        assert_eq!(layer_of(&app, handle), before, "the object keeps its layer");
    }

    /// CHPROP LINETYPE with a linetype the drawing has sets both its name and its
    /// linetype handle (Q1-024).
    #[test]
    fn chprop_linetype_sets_the_linetype_name_and_handle() {
        use codec::tables::LineType;
        let mut app = fresh_app();
        let i = app.active_tab;
        let handle = selected_line(&mut app);
        // A name the new drawing does not already define, so the test adds it.
        let linetype_handle = {
            let doc = &mut app.tabs[i].scene.document;
            let mut linetype = LineType::new("W4QTESTLT");
            linetype.handle = doc.allocate_handle();
            let linetype_handle = linetype.handle;
            doc.line_types.add(linetype).expect("linetype added");
            linetype_handle
        };

        succeeds(&mut app, |a| a.run_command_line("CHPROP LINETYPE W4QTESTLT"));
        let (name, linetype) = linetype_of(&app, handle);
        assert_eq!(name, "W4QTESTLT", "{}", history(&app));
        assert_eq!(linetype, Some(linetype_handle), "the linetype handle is set");
    }

    /// PURGE Z removes a spline whose points coincide and a 3D polyline whose
    /// vertices coincide, and keeps a spline and a 3D polyline that have length
    /// (Q1-019).
    #[test]
    fn purge_z_removes_a_zero_length_spline_and_3d_polyline_and_keeps_real_ones() {
        use codec::entities::{Polyline3D, Spline, Vertex3DPolyline};
        let mut app = fresh_app();
        let i = app.active_tab;

        let mut zero_spline = Spline::default();
        zero_spline.degree = 3;
        zero_spline.control_points = vec![Vector3::new(4.0, 4.0, 0.0); 3];
        app.tabs[i].scene.add_entity(EntityType::Spline(zero_spline));

        let mut zero_polyline = Polyline3D::new();
        for _ in 0..2 {
            zero_polyline.vertices.push(Vertex3DPolyline::new(Vector3::new(4.0, 4.0, 0.0)));
        }
        app.tabs[i].scene.add_entity(EntityType::Polyline3D(zero_polyline));

        let mut real_spline = Spline::default();
        real_spline.degree = 3;
        real_spline.control_points = vec![
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(5.0, 0.0, 1.0),
            Vector3::new(10.0, 0.0, 0.0),
        ];
        app.tabs[i].scene.add_entity(EntityType::Spline(real_spline));

        let mut real_polyline = Polyline3D::new();
        real_polyline.vertices.push(Vertex3DPolyline::new(Vector3::new(0.0, 0.0, 0.0)));
        real_polyline.vertices.push(Vertex3DPolyline::new(Vector3::new(0.0, 10.0, 2.0)));
        app.tabs[i].scene.add_entity(EntityType::Polyline3D(real_polyline));

        succeeds(&mut app, |a| a.run_command_line("PURGE Z"));
        let doc = &app.tabs[i].scene.document;
        let splines = doc.entities().filter(|e| matches!(e, EntityType::Spline(_))).count();
        let polylines = doc.entities().filter(|e| matches!(e, EntityType::Polyline3D(_))).count();
        assert_eq!(splines, 1, "only the spline with length is left: {}", history(&app));
        assert_eq!(polylines, 1, "only the 3D polyline with length is left: {}", history(&app));
        assert!(history(&app).contains("2 zero-length object(s)"), "{}", history(&app));
    }

    /// The ACI colour index of an object, or `None` for ByLayer and ByBlock.
    fn index_of(app: &OpenCADStudio, handle: Handle) -> Option<u8> {
        let entity = app.tabs[app.active_tab].scene.document.get_entity(handle).expect("the line");
        match entity.common().color {
            Color::Index(index) => Some(index),
            _ => None,
        }
    }

    /// The linetype scale of an object.
    fn scale_of(app: &OpenCADStudio, handle: Handle) -> f64 {
        let entity = app.tabs[app.active_tab].scene.document.get_entity(handle).expect("the line");
        entity.common().linetype_scale
    }

    /// CHPROP COLOR takes 1 to 255 or a colour name. An index outside that range
    /// is refused by name, and the object keeps its colour (Q1-025).
    #[test]
    fn chprop_color_refuses_an_index_outside_1_to_255_and_keeps_the_colour() {
        let mut app = fresh_app();
        let handle = selected_line(&mut app);
        succeeds(&mut app, |a| a.run_command_line("CHPROP COLOR 7"));
        assert_eq!(index_of(&app, handle), Some(7), "{}", history(&app));

        for bad in ["300", "0", "-3"] {
            let before = index_of(&app, handle);
            refused(&mut app, &format!("invalid value '{bad}' for COLOR"), |a| {
                a.run_command_line(&format!("CHPROP COLOR {bad}"))
            });
            assert!(
                history(&app).contains(&format!("invalid value '{bad}' for COLOR")),
                "{}",
                history(&app)
            );
            assert_eq!(index_of(&app, handle), before, "a refused {bad} changes nothing");
        }
    }

    /// CHPROP LTSCALE takes a finite, positive scale. NaN, infinities, zero and
    /// negatives are refused, and the object keeps its scale (Q1-025).
    #[test]
    fn chprop_ltscale_refuses_non_finite_and_non_positive_scales() {
        let mut app = fresh_app();
        let handle = selected_line(&mut app);
        succeeds(&mut app, |a| a.run_command_line("CHPROP LTSCALE 2"));
        assert_eq!(scale_of(&app, handle), 2.0, "{}", history(&app));

        for bad in ["nan", "inf", "-inf", "0", "-2"] {
            let before = scale_of(&app, handle);
            refused(&mut app, &format!("invalid value '{bad}' for LTSCALE"), |a| {
                a.run_command_line(&format!("CHPROP LTSCALE {bad}"))
            });
            assert!(
                history(&app).contains(&format!("invalid value '{bad}' for LTSCALE")),
                "{}",
                history(&app)
            );
            assert_eq!(scale_of(&app, handle), before, "a refused {bad} changes nothing");
        }
    }

    /// The COLOR command takes 1 to 255 or a colour name. An index outside that
    /// range is refused by name instead of wrapping to another colour (Q1-025).
    #[test]
    fn the_color_command_refuses_an_index_outside_1_to_255_instead_of_wrapping() {
        let mut app = fresh_app();
        let current = |app: &OpenCADStudio| match app.tabs[app.active_tab].scene.document.header.current_entity_color {
            Color::Index(index) => Some(index),
            _ => None,
        };
        succeeds(&mut app, |a| a.run_command_line("COLOR 5"));
        assert_eq!(current(&app), Some(5), "{}", history(&app));

        for bad in ["300", "-3"] {
            refused(&mut app, &format!("COLOR: colour {bad} is outside 1 to 255"), |a| {
                a.run_command_line(&format!("COLOR {bad}"))
            });
            assert!(
                history(&app).contains(&format!("COLOR: colour {bad} is outside 1 to 255")),
                "{}",
                history(&app)
            );
            assert_eq!(current(&app), Some(5), "a refused {bad} changes nothing");
        }
    }
}

#[cfg(test)]
mod rename_symbol_tests {
    use crate::app::test_outcome::succeeds;
    use crate::app::OpenCADStudio;
    use codec::entities::Line;
    use codec::objects::{MLineStyle, MLineStyleElement, ObjectType};
    use codec::tables::{DimStyle, LineType, TextStyle};
    use codec::types::Vector3;
    use codec::EntityType;

    fn fresh_app() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app
    }

    /// RENAME STYLE moves the dimension styles that name the text style with it
    /// (Q1-026). AutoCAD 2027 renames the Standard text style too, so RENAME does.
    #[test]
    fn rename_style_follows_dimension_styles_including_standard() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let doc = &mut app.tabs[i].scene.document;
        doc.text_styles.add(TextStyle::new("Heading")).expect("style added");
        let mut dim = DimStyle::new("MYDIM");
        dim.dimtxsty = "Heading".to_string();
        doc.dim_styles.add(dim).expect("dimstyle added");
        let mut standard_dim = DimStyle::new("STDDIM");
        standard_dim.dimtxsty = "Standard".to_string();
        doc.dim_styles.add(standard_dim).expect("dimstyle added");

        succeeds(&mut app, |a| a.run_command_line("RENAME STYLE Heading Titles"));
        let doc = &app.tabs[i].scene.document;
        assert!(doc.text_styles.contains("Titles") && !doc.text_styles.contains("Heading"));
        assert_eq!(doc.dim_styles.get("MYDIM").expect("dimstyle").dimtxsty, "Titles");

        succeeds(&mut app, |a| a.run_command_line("RENAME STYLE Standard MYSTD"));
        let doc = &app.tabs[i].scene.document;
        assert!(doc.text_styles.contains("MYSTD") && !doc.text_styles.contains("Standard"));
        assert_eq!(doc.dim_styles.get("STDDIM").expect("dimstyle").dimtxsty, "MYSTD");
        assert_eq!(doc.header.current_text_style_name, "MYSTD");
    }

    /// RENAME LINETYPE renames the linetype a multiline style element and an
    /// entity name (Q1-027). An MLINE takes its element linetypes from its style,
    /// so the style is the place the name is kept.
    #[test]
    fn rename_linetype_follows_multiline_style_elements_and_entities() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let doc = &mut app.tabs[i].scene.document;
        let mut linetype = LineType::new("OLDLT");
        linetype.handle = doc.allocate_handle();
        doc.line_types.add(linetype).expect("linetype added");
        let style_handle = doc.allocate_handle();
        let mut style = MLineStyle::new("MLSTY");
        style.handle = style_handle;
        let mut element = MLineStyleElement::new(0.0);
        element.linetype = "OLDLT".into();
        style.elements.push(element);
        doc.objects.insert(style_handle, ObjectType::MLineStyle(style));
        let mut line = Line::from_points(Vector3::new(0.0, 0.0, 0.0), Vector3::new(1.0, 0.0, 0.0));
        line.common.linetype = "OLDLT".into();
        app.tabs[i].scene.add_entity(EntityType::Line(line));

        succeeds(&mut app, |a| a.run_command_line("RENAME LINETYPE OLDLT NEWLT"));
        let doc = &app.tabs[i].scene.document;
        assert!(doc.line_types.contains("NEWLT") && !doc.line_types.contains("OLDLT"));
        let Some(ObjectType::MLineStyle(style)) = doc.objects.get(&style_handle) else {
            panic!("the multiline style stays");
        };
        assert_eq!(style.elements[0].linetype, "NEWLT", "the element's linetype follows");
        assert!(doc.entities().any(|e| e.common().linetype == "NEWLT"), "the entity's linetype follows");
    }
}

#[cfg(test)]
#[path = "../update/w20c_setvar_tests.rs"]
mod w20c_setvar_tests;

#[cfg(test)]
#[path = "../update/w20c_change_tests.rs"]
mod w20c_change_tests;
