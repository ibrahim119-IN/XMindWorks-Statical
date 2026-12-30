// TIME and STATUS — the drawing's times and counts (Q1-008, PA1-003, PA1-004).
//
// The header keeps its dates as Julian days (fractions of a day from noon,
// 4713 BC), in the local time the drawing was made in. These functions turn
// them into the text the report prints. TIME's prompt sets the user elapsed
// timer in the header (USRTIMER and TDUSRTIMER). Values the drawing does not
// have are left out of the report rather than printed as zero, and what this
// build does not track says so on its last line.

use crate::command::{CadCommand, CmdResult, InputKind};
use crate::entities::field::utc_offset_days;
use crate::snap::SnapType;
use glam::DVec3;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The Julian date of 1970-01-01 00:00, the Unix epoch.
const UNIX_EPOCH_JULIAN: f64 = 2_440_587.5;

const SECONDS_PER_DAY: f64 = 86_400.0;
const MS_PER_DAY: f64 = 86_400_000.0;

/// The TIME prompt. Its capitals are the shortest form of each option.
const TIME_PROMPT: &str = "Enter option [Display/ON/OFF/Reset]:";
const NO_MODIFICATIONS: &str = "<no modifications yet>";

const WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// The TIME options that change the user elapsed timer in the header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimerChange {
    On,
    Off,
    Reset,
}

/// An answer at the TIME prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeOption {
    Display,
    Timer(TimerChange),
}

impl TimeOption {
    /// The option a typed word names: `D` or `Display`, `ON`, `OFF`, `R` or `Reset`.
    pub fn from_word(word: &str) -> Option<Self> {
        Some(match word.trim().to_ascii_uppercase().as_str() {
            "D" | "DISPLAY" => Self::Display,
            "ON" => Self::Timer(TimerChange::On),
            "OFF" => Self::Timer(TimerChange::Off),
            "R" | "RESET" => Self::Timer(TimerChange::Reset),
            _ => return None,
        })
    }

    /// The keyword the prompt sends back to the command line for this option.
    fn keyword(self) -> &'static str {
        match self {
            Self::Display => "DISPLAY",
            Self::Timer(TimerChange::On) => "ON",
            Self::Timer(TimerChange::Off) => "OFF",
            Self::Timer(TimerChange::Reset) => "RESET",
        }
    }
}

/// What STATUS reads from the app's drafting state, beside the drawing itself.
pub struct StatusInputs {
    /// The drawing's file name, or `Drawing1.dwg` when it has none.
    pub name: String,
    /// The current layout's name, `Model` on the model tab.
    pub layout: String,
    /// Paper space is current: a paper layout with no viewport active.
    pub paper_space: bool,
    pub grid_on: bool,
    pub ortho_on: bool,
    pub snap_on: bool,
    pub snap_spacing: (f64, f64),
    pub grid_spacing: (f64, f64),
    /// The object snap modes that are on, by their names.
    pub object_snaps: Vec<String>,
}

/// What TIME reads besides the drawing's header.
pub struct TimeClock {
    /// The current time as a local Julian date.
    pub now: f64,
    /// Time since the drawing was opened, saved or reset in this session.
    pub session: Duration,
    /// The drawing has changes the next autosave will save.
    pub modified: bool,
    /// The autosave interval in minutes (SAVETIME); 0 turns autosave off.
    pub savetime_min: i32,
    /// Time since the app started, the clock the autosave interval runs on.
    pub since_launch: Duration,
}

/// `Thursday, October 15, 2026  8:49:14:000 AM` for a local Julian date, or `None`
/// when the drawing has no such date (zero, negative or not finite).
pub fn date_text(julian: f64) -> Option<String> {
    if !julian.is_finite() || julian <= 0.0 {
        return None;
    }
    let total_ms = ((julian - UNIX_EPOCH_JULIAN) * MS_PER_DAY).round() as i64;
    let days = total_ms.div_euclid(86_400_000);
    let in_day = total_ms.rem_euclid(86_400_000);
    let (year, month, day) = civil_from_days(days);
    let weekday = WEEKDAYS[(days + 4).rem_euclid(7) as usize];
    let month_name = MONTHS[(month - 1) as usize];
    let hour24 = in_day / 3_600_000;
    let hour12 = if hour24 % 12 == 0 { 12 } else { hour24 % 12 };
    let meridiem = if hour24 < 12 { "AM" } else { "PM" };
    let minute = in_day / 60_000 % 60;
    let second = in_day / 1000 % 60;
    let millis = in_day % 1000;
    Some(format!(
        "{weekday}, {month_name} {day}, {year}  {hour12}:{minute:02}:{second:02}:{millis:03} {meridiem}"
    ))
}

/// The current time as a local Julian date, the way the header keeps its dates.
pub fn now_julian_local() -> f64 {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .unwrap_or(0.0);
    UNIX_EPOCH_JULIAN + seconds / SECONDS_PER_DAY + utc_offset_days()
}

/// `D days HH:MM:SS:mmm` for a span given in days, or `None` when the span is not
/// a usable number.
pub fn duration_text(days: f64) -> Option<String> {
    if !days.is_finite() || days < 0.0 {
        return None;
    }
    Some(clock_text((days * MS_PER_DAY).round() as u64))
}

/// `D days HH:MM:SS:mmm` for a span in milliseconds.
fn clock_text(total_ms: u64) -> String {
    let days = total_ms / 86_400_000;
    let rest = total_ms % 86_400_000;
    let hours = rest / 3_600_000;
    let minutes = rest / 60_000 % 60;
    let seconds = rest / 1000 % 60;
    let millis = rest % 1000;
    format!("{days} days {hours:02}:{minutes:02}:{seconds:02}:{millis:03}")
}

/// What TIME's autosave line says. An unchanged drawing has nothing to save. A
/// changed one counts down to the next autosave, which runs every SAVETIME minutes
/// on the clock from the app's launch. AutoCAD counts from the drawing's first
/// change instead; this build keeps no such instant, so the countdown is read from
/// the launch clock.
pub fn autosave_text(modified: bool, savetime_min: i32, since_launch: Duration) -> String {
    if !modified {
        return NO_MODIFICATIONS.to_string();
    }
    if savetime_min <= 0 {
        return "<autosave off>".to_string();
    }
    let interval_ms = u128::from(savetime_min.unsigned_abs()) * 60_000;
    let into_interval = since_launch.as_millis() % interval_ms;
    clock_text((interval_ms - into_interval) as u64)
}

/// The lines TIME prints for a drawing: the current time, when the drawing was
/// created and last saved, the editing time, the user elapsed timer with its
/// state, and the next automatic save.
///
/// The header keeps the editing and user totals as of its last save. The session
/// adds to the editing total always, and to the user timer only while that timer
/// is on.
pub fn time_lines(document: &codec::CadDocument, clock: &TimeClock) -> Vec<String> {
    let header = &document.header;
    let session_days = clock.session.as_secs_f64() / SECONDS_PER_DAY;
    let user_days = header.user_elapsed_time + if header.user_timer { session_days } else { 0.0 };
    let state = if header.user_timer { "on" } else { "off" };
    let mut lines = Vec::new();
    if let Some(text) = date_text(clock.now) {
        lines.push(format!("{:<26}{text}", "Current time:"));
    }
    lines.push("Times for this drawing:".to_string());
    if let Some(text) = date_text(header.create_date_julian) {
        lines.push(format!("{:<26}{text}", "  Created:"));
    }
    if let Some(text) = date_text(header.update_date_julian) {
        lines.push(format!("{:<26}{text}", "  Last updated:"));
    }
    if let Some(text) = duration_text(header.total_editing_time + session_days) {
        lines.push(format!("{:<26}{text}", "  Total editing time:"));
    }
    if let Some(text) = duration_text(user_days) {
        let label = format!("  Elapsed timer ({state}):");
        lines.push(format!("{label:<26}{text}"));
    }
    let autosave = autosave_text(clock.modified, clock.savetime_min, clock.since_launch);
    lines.push(format!("{:<26}{autosave}", "  Next automatic save in:"));
    lines
}

/// Applies a TIME ON, OFF or RESET to the drawing's header and reports whether
/// the drawing changed. This session's time is first folded into the stored
/// totals, so it is counted once, as the timer was before the change: into the
/// user timer only while it was on. ON and OFF set USRTIMER, and count as a change
/// when the state changes. RESET zeroes TDUSRTIMER, and counts as a change when the
/// shown value was not zero. The caller restarts the session clock.
pub fn change_user_timer(
    document: &mut codec::CadDocument,
    change: TimerChange,
    session: Duration,
) -> bool {
    let session_days = session.as_secs_f64() / SECONDS_PER_DAY;
    let header = &mut document.header;
    let was_on = header.user_timer;
    let shown_before = header.user_elapsed_time + if was_on { session_days } else { 0.0 };
    header.total_editing_time += session_days;
    if was_on {
        header.user_elapsed_time += session_days;
    }
    match change {
        TimerChange::On => header.user_timer = true,
        TimerChange::Off => header.user_timer = false,
        TimerChange::Reset => header.user_elapsed_time = 0.0,
    }
    match change {
        TimerChange::On | TimerChange::Off => header.user_timer != was_on,
        TimerChange::Reset => shown_before != 0.0,
    }
}

/// The TIME prompt. It asks for an option, and asks again after each one until
/// Enter ends the command (PA1-003). Each answer goes back to the command line as
/// `TIME <option>`, which carries it out.
pub struct TimeCommand;

impl CadCommand for TimeCommand {
    fn name(&self) -> &'static str {
        "TIME"
    }

    fn prompt(&self) -> String {
        TIME_PROMPT.to_string()
    }

    fn wants_text_input(&self) -> bool {
        true
    }

    fn input_kind(&self) -> InputKind {
        InputKind::SingleToken
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        if text.trim().is_empty() {
            return Some(self.on_enter());
        }
        Some(match TimeOption::from_word(text) {
            Some(option) => CmdResult::Dispatch(format!("TIME {}", option.keyword())),
            None => CmdResult::ReportError(crate::t!("Invalid option keyword.").into_owned()),
        })
    }

    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    /// Enter with nothing typed ends TIME.
    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
}

/// The lines STATUS prints: the drawing's objects, its model-space limits and
/// extents, the insertion base, the snap and grid spacing, the current space,
/// layer, color and linetype, the drafting modes and the object snaps. The
/// extents are measured from the model-space objects now, not read from the
/// header, which a drawing can keep stale.
pub fn status_lines(document: &codec::CadDocument, inputs: &StatusInputs) -> Vec<String> {
    let header = &document.header;
    let objects = document.entities().count();
    let onoff = |on: bool| if on { "on" } else { "off" };
    let mut lines = vec![format!("{objects} objects in {}", inputs.name)];

    let limits_state = if header.limit_check { "On" } else { "Off" };
    let low = header.model_space_limits_min;
    let high = header.model_space_limits_max;
    lines.push(format!(
        "{:<23}{}  ({limits_state})",
        "Model space limits are",
        xy(low.x, low.y)
    ));
    lines.push(format!("{:<23}{}", "", xy(high.x, high.y)));

    match model_space_extents(document) {
        Some((low, high)) => {
            lines.push(format!("{:<23}{}", "Model space uses", xy(low[0], low[1])));
            lines.push(format!("{:<23}{}", "", xy(high[0], high[1])));
        }
        None => lines.push(format!("{:<23}none", "Model space uses")),
    }

    let base = header.model_space_insertion_base;
    lines.push(format!(
        "{:<23}{}   Z:{:>10.4}",
        "Insertion base is",
        xy(base.x, base.y),
        base.z
    ));
    let (snap_x, snap_y) = inputs.snap_spacing;
    lines.push(format!(
        "{:<23}{}",
        "Snap resolution is",
        xy(snap_x, snap_y)
    ));
    let (grid_x, grid_y) = inputs.grid_spacing;
    lines.push(format!("{:<23}{}", "Grid spacing is", xy(grid_x, grid_y)));
    lines.push(String::new());

    let space = if inputs.paper_space {
        "Paper space"
    } else {
        "Model space"
    };
    lines.push(format!("{:<22}{space}", "Current space:"));
    lines.push(format!("{:<22}{}", "Current layout:", inputs.layout));
    lines.push(format!(
        "{:<22}\"{}\"",
        "Current layer:", header.current_layer_name
    ));
    lines.push(format!(
        "{:<22}{}",
        "Current color:",
        color_text(header.current_entity_color)
    ));
    lines.push(format!(
        "{:<22}\"{}\"",
        "Current linetype:", header.current_linetype_name
    ));
    lines.push(format!(
        "{:<22}{:.4}  thickness: {:.4}",
        "Current elevation:", header.elevation, header.thickness
    ));
    lines.push(format!(
        "Fill {}  Grid {}  Ortho {}  Snap {}  Tablet off",
        onoff(header.fill_mode),
        onoff(inputs.grid_on),
        onoff(inputs.ortho_on),
        onoff(inputs.snap_on)
    ));
    let snaps = if inputs.object_snaps.is_empty() {
        "None".to_string()
    } else {
        inputs.object_snaps.join(", ")
    };
    lines.push(format!("{:<22}{snaps}", "Object snap modes:"));
    lines.push(
        "Undo file size, display extents, disk and memory are not reported by this build."
            .to_string(),
    );
    lines
}

/// The name of an object snap mode, as the snap list shows it.
pub fn object_snap_name(mode: SnapType) -> String {
    crate::snap::ALL_SNAP_MODES
        .iter()
        .find(|(candidate, _, _)| *candidate == mode)
        .map(|(_, _, label)| label.to_string())
        .unwrap_or_else(|| format!("{mode:?}"))
}

/// `X:` and `Y:` at the width AutoCAD uses for coordinates.
fn xy(x: f64, y: f64) -> String {
    format!("X:{x:>10.4}   Y:{y:>10.4}")
}

/// A colour as STATUS names it: BYLAYER, BYBLOCK, or the index with the name the
/// first seven colours have.
fn color_text(color: codec::types::Color) -> String {
    use codec::types::Color;
    match color {
        Color::ByLayer => "BYLAYER".to_string(),
        Color::ByBlock => "BYBLOCK".to_string(),
        Color::Index(index @ 1..=7) => {
            const NAMES: [&str; 7] = ["red", "yellow", "green", "cyan", "blue", "magenta", "white"];
            format!("{index} ({})", NAMES[usize::from(index) - 1])
        }
        Color::Index(index) => index.to_string(),
        _ => "not reported by this build".to_string(),
    }
}

/// The box around every finite model-space object, or `None` when there is none.
fn model_space_extents(document: &codec::CadDocument) -> Option<([f64; 3], [f64; 3])> {
    let model = document
        .block_records
        .get("*Model_Space")
        .map(|record| record.handle);
    let mut bounds: Option<([f64; 3], [f64; 3])> = None;
    for entity in document.entities() {
        let owner = entity.common().owner_handle;
        if !(owner.is_null() || Some(owner) == model) {
            continue;
        }
        let (min, max) = crate::scene::convert::tess::entity_bounds(entity);
        if !min.iter().chain(max.iter()).all(|value| value.is_finite()) {
            continue;
        }
        bounds = Some(match bounds {
            None => (min, max),
            Some((low, high)) => (
                [low[0].min(min[0]), low[1].min(min[1]), low[2].min(min[2])],
                [
                    high[0].max(max[0]),
                    high[1].max(max[1]),
                    high[2].max(max[2]),
                ],
            ),
        });
    }
    bounds
}

/// The civil (proleptic Gregorian) year, month and day of a day count from
/// 1970-01-01.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-10-15 is 20 741 days after the Unix epoch, a Thursday.
    const OCT_15_2026: f64 = 20_741.0;

    /// A local Julian date for a time of day on a day that is `days` after the epoch.
    fn at(days: f64, hour: u32, minute: u32, second: u32) -> f64 {
        let seconds = f64::from(hour * 3600 + minute * 60 + second);
        UNIX_EPOCH_JULIAN + days + seconds / SECONDS_PER_DAY
    }

    /// J2000 is noon UTC on 2000-01-01; the Unix epoch is midnight 1970-01-01.
    #[test]
    fn dates_read_as_weekday_month_day_year_and_twelve_hour_clock() {
        assert_eq!(
            date_text(2_451_545.0).as_deref(),
            Some("Saturday, January 1, 2000  12:00:00:000 PM")
        );
        assert_eq!(
            date_text(UNIX_EPOCH_JULIAN).as_deref(),
            Some("Thursday, January 1, 1970  12:00:00:000 AM")
        );
        assert_eq!(date_text(0.0), None, "a zero date is absent, not 1970");
        assert_eq!(date_text(f64::NAN), None);
    }

    /// Julian day 2460000.5 is 00:00 UTC on 2023-02-25 (PA1-003's proof date).
    #[test]
    fn a_julian_date_of_2460000_5_is_2023_02_25() {
        assert_eq!(
            date_text(2_460_000.5).as_deref(),
            Some("Saturday, February 25, 2023  12:00:00:000 AM")
        );
    }

    /// The date line of the measured TIME log (pa1-003-time.log).
    #[test]
    fn a_local_time_reads_as_the_measured_date_line() {
        assert_eq!(
            date_text(at(OCT_15_2026, 8, 49, 14)).as_deref(),
            Some("Thursday, October 15, 2026  8:49:14:000 AM")
        );
    }

    #[test]
    fn spans_read_as_days_and_clock_time_to_the_millisecond() {
        assert_eq!(
            duration_text(1.0 / SECONDS_PER_DAY).as_deref(),
            Some("0 days 00:00:01:000")
        );
        assert_eq!(
            duration_text(10.0 / 1440.0).as_deref(),
            Some("0 days 00:10:00:000")
        );
        assert_eq!(duration_text(1.5).as_deref(), Some("1 days 12:00:00:000"));
        assert_eq!(duration_text(-1.0), None);
        assert_eq!(duration_text(f64::NAN), None);
    }

    /// The autosave line: unchanged drawings say so; changed ones count down.
    #[test]
    fn the_autosave_line_counts_down_from_the_interval_once_changed() {
        assert_eq!(
            autosave_text(false, 10, Duration::ZERO),
            "<no modifications yet>"
        );
        assert_eq!(
            autosave_text(true, 10, Duration::ZERO),
            "0 days 00:10:00:000"
        );
        assert_eq!(
            autosave_text(true, 10, Duration::from_millis(2)),
            "0 days 00:09:59:998"
        );
        assert_eq!(
            autosave_text(true, 10, Duration::from_millis(600_003)),
            "0 days 00:09:59:997",
            "the countdown restarts every interval"
        );
        assert_eq!(autosave_text(true, 0, Duration::ZERO), "<autosave off>");
    }

    /// The block TIME prints, measured in pa1-003-time.log: a fresh drawing with the
    /// timer on, then OFF, then RESET.
    #[test]
    fn time_lines_read_the_measured_block_for_on_off_and_reset() {
        let mut document = codec::CadDocument::new();
        document.header.create_date_julian = at(OCT_15_2026, 8, 49, 13);
        document.header.update_date_julian = at(OCT_15_2026, 8, 49, 13);
        document.header.total_editing_time = 0.0;
        document.header.user_elapsed_time = 0.0;
        document.header.user_timer = true;
        let mut clock = TimeClock {
            now: at(OCT_15_2026, 8, 49, 14),
            session: Duration::from_secs(1),
            modified: false,
            savetime_min: 10,
            since_launch: Duration::ZERO,
        };
        assert_eq!(
            time_lines(&document, &clock).join("\n"),
            "Current time:             Thursday, October 15, 2026  8:49:14:000 AM\n\
             Times for this drawing:\n\
             \x20 Created:                Thursday, October 15, 2026  8:49:13:000 AM\n\
             \x20 Last updated:           Thursday, October 15, 2026  8:49:13:000 AM\n\
             \x20 Total editing time:     0 days 00:00:01:000\n\
             \x20 Elapsed timer (on):     0 days 00:00:01:000\n\
             \x20 Next automatic save in: <no modifications yet>"
        );

        document.header.user_timer = false;
        document.header.user_elapsed_time = 1.0 / SECONDS_PER_DAY;
        document.header.total_editing_time = 1.0 / SECONDS_PER_DAY;
        clock.session = Duration::ZERO;
        clock.modified = true;
        let off = time_lines(&document, &clock);
        assert!(
            off.contains(&"  Elapsed timer (off):    0 days 00:00:01:000".to_string()),
            "{off:?}"
        );
        assert!(
            off.contains(&"  Next automatic save in: 0 days 00:10:00:000".to_string()),
            "{off:?}"
        );

        document.header.user_elapsed_time = 0.0;
        clock.since_launch = Duration::from_millis(3);
        let reset = time_lines(&document, &clock);
        assert!(
            reset.contains(&"  Elapsed timer (off):    0 days 00:00:00:000".to_string()),
            "{reset:?}"
        );
        assert!(
            reset.contains(&"  Next automatic save in: 0 days 00:09:59:997".to_string()),
            "{reset:?}"
        );
    }

    /// Lines the drawing has no value for are left out, not printed as zero.
    #[test]
    fn time_leaves_out_what_the_drawing_does_not_have() {
        let mut document = codec::CadDocument::new();
        document.header.create_date_julian = at(OCT_15_2026, 8, 49, 13);
        document.header.update_date_julian = 0.0;
        document.header.total_editing_time = f64::NAN;
        let clock = TimeClock {
            now: at(OCT_15_2026, 8, 49, 14),
            session: Duration::ZERO,
            modified: false,
            savetime_min: 10,
            since_launch: Duration::ZERO,
        };
        let lines = time_lines(&document, &clock);
        assert!(
            lines.iter().any(|line| line.starts_with("  Created:")),
            "{lines:?}"
        );
        assert!(
            !lines.iter().any(|line| line.starts_with("  Last updated:")),
            "{lines:?}"
        );
        assert!(
            !lines
                .iter()
                .any(|line| line.starts_with("  Total editing time:")),
            "{lines:?}"
        );
        assert!(
            lines
                .iter()
                .any(|line| line.starts_with("  Next automatic save in:")),
            "{lines:?}"
        );
    }

    /// The session adds to the editing total always, and to the user timer only
    /// while that timer is on.
    #[test]
    fn the_session_adds_to_the_editing_total_and_to_the_user_timer_while_it_is_on() {
        let mut document = codec::CadDocument::new();
        document.header.total_editing_time = 1.5;
        document.header.user_elapsed_time = 0.25;
        document.header.user_timer = true;
        let clock = TimeClock {
            now: at(OCT_15_2026, 8, 49, 14),
            session: Duration::from_secs(600),
            modified: false,
            savetime_min: 10,
            since_launch: Duration::ZERO,
        };
        let on = time_lines(&document, &clock);
        assert!(
            on.iter().any(|line| line.ends_with("1 days 12:10:00:000")),
            "{on:?}"
        );
        assert!(
            on.iter()
                .any(|line| line == "  Elapsed timer (on):     0 days 06:10:00:000"),
            "{on:?}"
        );

        document.header.user_timer = false;
        let off = time_lines(&document, &clock);
        assert!(
            off.iter()
                .any(|line| line == "  Elapsed timer (off):    0 days 06:00:00:000"),
            "{off:?}"
        );
    }

    /// TIME OFF stops the user timer and keeps what it has counted; ON starts it
    /// again; RESET zeroes it. Each reports whether it changed the drawing, and the
    /// session is counted once.
    #[test]
    fn timer_on_off_and_reset_change_the_header_and_count_each_session_once() {
        let mut document = codec::CadDocument::new();
        document.header.user_timer = true;
        document.header.user_elapsed_time = 0.5;
        document.header.total_editing_time = 1.0;

        assert!(change_user_timer(
            &mut document,
            TimerChange::Off,
            Duration::from_secs(600)
        ));
        assert!(!document.header.user_timer);
        assert!((document.header.user_elapsed_time - (0.5 + 600.0 / 86_400.0)).abs() < 1e-12);
        assert!((document.header.total_editing_time - (1.0 + 600.0 / 86_400.0)).abs() < 1e-12);

        assert!(
            !change_user_timer(&mut document, TimerChange::Off, Duration::from_secs(600)),
            "OFF on an off timer changes nothing"
        );
        assert!(
            (document.header.user_elapsed_time - (0.5 + 600.0 / 86_400.0)).abs() < 1e-12,
            "a stopped timer does not count the next session"
        );

        assert!(change_user_timer(
            &mut document,
            TimerChange::On,
            Duration::ZERO
        ));
        assert!(!change_user_timer(
            &mut document,
            TimerChange::On,
            Duration::ZERO
        ));

        assert!(change_user_timer(
            &mut document,
            TimerChange::Reset,
            Duration::from_secs(60)
        ));
        assert_eq!(document.header.user_elapsed_time, 0.0);
        assert!(!change_user_timer(
            &mut document,
            TimerChange::Reset,
            Duration::ZERO
        ));
    }

    /// The prompt's answers are read as the words the prompt names, and the
    /// capitals are the shortest forms.
    #[test]
    fn the_prompt_reads_each_option_word() {
        assert_eq!(TimeOption::from_word("d"), Some(TimeOption::Display));
        assert_eq!(TimeOption::from_word("Display"), Some(TimeOption::Display));
        assert_eq!(
            TimeOption::from_word("on"),
            Some(TimeOption::Timer(TimerChange::On))
        );
        assert_eq!(
            TimeOption::from_word("OFF"),
            Some(TimeOption::Timer(TimerChange::Off))
        );
        assert_eq!(
            TimeOption::from_word("r"),
            Some(TimeOption::Timer(TimerChange::Reset))
        );
        assert_eq!(TimeOption::from_word("maybe"), None);
    }

    /// STATUS names the drawing, counts its objects, measures the model-space
    /// extents from the objects, and says what it does not report.
    #[test]
    fn status_names_the_drawing_counts_and_measures_its_extents() {
        use codec::entities::Line;
        use codec::types::Vector3;
        use codec::EntityType;
        let mut document = codec::CadDocument::new();
        for (start, end) in [((0.0, 0.0), (10.0, 4.0)), ((-2.0, 1.0), (3.0, 9.0))] {
            let line = Line::from_points(
                Vector3::new(start.0, start.1, 0.0),
                Vector3::new(end.0, end.1, 0.0),
            );
            document.add_entity(EntityType::Line(line)).unwrap();
        }
        let inputs = StatusInputs {
            name: "plan.dwg".to_string(),
            layout: "Model".to_string(),
            paper_space: false,
            grid_on: true,
            ortho_on: false,
            snap_on: false,
            snap_spacing: (0.5, 0.5),
            grid_spacing: (0.5, 0.5),
            object_snaps: vec!["Endpoint".to_string(), "Extension".to_string()],
        };
        let lines = status_lines(&document, &inputs);
        assert_eq!(lines[0], "2 objects in plan.dwg", "{lines:?}");
        assert!(lines[1].starts_with("Model space limits are"), "{lines:?}");
        assert!(
            lines.contains(&"Model space uses       X:   -2.0000   Y:    0.0000".to_string()),
            "{lines:?}"
        );
        assert!(
            lines
                .iter()
                .any(|line| line == "Current space:        Model space"),
            "{lines:?}"
        );
        assert!(
            lines
                .iter()
                .any(|line| line == "Fill on  Grid on  Ortho off  Snap off  Tablet off"),
            "{lines:?}"
        );
        assert!(
            lines
                .iter()
                .any(|line| line == "Object snap modes:    Endpoint, Extension"),
            "{lines:?}"
        );
        assert!(
            lines
                .last()
                .is_some_and(|line| line.contains("not reported by this build")),
            "{lines:?}"
        );
    }
}
