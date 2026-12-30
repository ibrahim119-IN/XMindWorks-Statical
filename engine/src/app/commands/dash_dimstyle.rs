//! `-DIMSTYLE`: AutoCAD's prompts over the dimension style table (Save,
//! Restore, STatus, Variables, Apply, ?), and the inline forms they finish with
//! (`DIMSTYLE SAVE|RESTORE|STATUS|VARIABLES|APPLY|LIST`). See `dash_forms`.

use super::*;
use crate::command::{CadCommand, CmdOption, CmdResult, InputKind};
use codec::tables::DimStyle;
use codec::Handle;
use glam::DVec3;

/// The one name an inline form carries (a quoted name keeps its spaces).
fn single_name(args: &str) -> Option<String> {
    let words = crate::command::split_quoted_words(args)?;
    match words.as_slice() {
        [name] if !name.is_empty() => Some(name.clone()),
        _ => None,
    }
}

impl OpenCADStudio {
    /// `-DIMSTYLE`: the option prompt over the dimension style table.
    pub(super) fn start_dim_style_form(&mut self, name: &str, args: &str) -> Task<Message> {
        let doc = &self.tabs[self.active_tab].scene.document;
        let flow = DimStyleFlow {
            step: DimStep::Option,
            styles: doc.dim_styles.iter().cloned().collect(),
            current: doc.header.current_dimstyle_name.clone(),
        };
        self.begin_dash_flow(Box::new(flow), name, args)
    }

    /// The `DIMSTYLE` options that run from the command line: `SAVE`,
    /// `RESTORE`, `STATUS`, `VARIABLES` and the `LIST` of `?`.
    pub(super) fn dim_style_line(&mut self, i: usize, sub: &str, args: &str) {
        match sub {
            "SAVE" => {
                let Some(name) = single_name(args) else {
                    self.command_line
                        .push_error(crate::t!("Usage: DIMSTYLE SAVE <name>").as_ref());
                    return;
                };
                let doc = &self.tabs[i].scene.document;
                let Some(current) = doc.dim_styles.get(&doc.header.current_dimstyle_name).cloned() else {
                    self.command_line
                        .push_error(crate::t!("DIMSTYLE: the current dimension style is missing.").as_ref());
                    return;
                };
                // Saving under an existing name replaces that style with the
                // current settings, as AutoCAD does; the name and the xref
                // identity of the existing style are kept.
                let mut style = current;
                match doc.dim_styles.get(&name).cloned() {
                    Some(existing) => {
                        style.name = existing.name;
                        style.handle = existing.handle;
                        style.xref_reference = existing.xref_reference;
                        style.xref_resolved = existing.xref_resolved;
                        style.xref_dependent = existing.xref_dependent;
                        style.xref_handle = existing.xref_handle;
                    }
                    None => {
                        style.name = name.clone();
                        style.handle = codec::Handle::NULL;
                        style.xref_reference = false;
                        style.xref_resolved = false;
                        style.xref_dependent = false;
                        style.xref_handle = codec::Handle::NULL;
                    }
                }
                let saved = style.name.clone();
                let undo = self.begin_dim_style_undo(i, "DIMSTYLE SAVE", std::slice::from_ref(&saved));
                let doc = &mut self.tabs[i].scene.document;
                // A new style gets its own handle: AutoCAD's DXF reader refuses handle 0.
                if style.handle.is_null() {
                    style.handle = doc.allocate_handle();
                }
                match doc.dim_styles.get_mut(&saved) {
                    Some(slot) => *slot = style,
                    None => {
                        if let Err(message) = doc.dim_styles.add(style) {
                            self.command_line.push_error(&message);
                            return;
                        }
                    }
                }
                doc.header.current_dimstyle_name = saved.clone();
                self.tabs[i].scene.invalidate_dim_style_dependencies(&saved);
                self.tabs[i].dirty = true;
                self.commit_dim_style_undo(i, undo);
                self.command_line
                    .push_output(&format!("Current dimension style: {saved}"));
            }
            "RESTORE" => {
                let Some(name) = single_name(args) else {
                    self.command_line
                        .push_error(crate::t!("Usage: DIMSTYLE RESTORE <name>").as_ref());
                    return;
                };
                if !self.tabs[i].scene.document.dim_styles.contains(&name) {
                    self.command_line.push_error(
                        crate::tf!("DIMSTYLE: no dimension style named '{name}'.", name = name)
                            .as_ref(),
                    );
                    return;
                }
                let canonical = self.tabs[i]
                    .scene
                    .document
                    .dim_styles
                    .get(&name)
                    .map(|style| style.name.clone())
                    .unwrap_or(name);
                self.tabs[i].scene.document.header.current_dimstyle_name = canonical.clone();
                self.tabs[i].dirty = true;
                self.command_line
                    .push_output(&format!("Current dimension style: {canonical}"));
            }
            "STATUS" => {
                let doc = &self.tabs[i].scene.document;
                let current = doc.header.current_dimstyle_name.clone();
                match doc.dim_styles.get(&current) {
                    Some(style) => {
                        let lines = dim_status_lines(style);
                        self.command_line
                            .push_output(&format!("Current dimension style: {current}"));
                        for line in lines {
                            self.command_line.push_output(&line);
                        }
                    }
                    None => self
                        .command_line
                        .push_error(crate::t!("DIMSTYLE: the current dimension style is missing.").as_ref()),
                }
            }
            "VARIABLES" => {
                let Some(name) = single_name(args) else {
                    self.command_line
                        .push_error(crate::t!("Usage: DIMSTYLE VARIABLES <name>").as_ref());
                    return;
                };
                match self.tabs[i].scene.document.dim_styles.get(&name) {
                    Some(style) => {
                        let lines = dim_status_lines(style);
                        for line in lines {
                            self.command_line.push_output(&line);
                        }
                    }
                    None => self.command_line.push_error(
                        crate::tf!("DIMSTYLE: no dimension style named '{name}'.", name = name)
                            .as_ref(),
                    ),
                }
            }
            "APPLY" => self.apply_dim_style(i),
            _ => {}
        }
    }
    /// `DIMSTYLE APPLY`: sets the current dimension style on the selected
    /// dimensions. With nothing selected, the dimensions are gathered first.
    /// Each dimension keeps its own overrides.
    fn apply_dim_style(&mut self, i: usize) {
        let selected = self.tabs[i].scene.selected_handles_in_order();
        if selected.is_empty() {
            let gather = DimApplyCommand::default();
            self.command_line.push_info(&gather.prompt());
            self.tabs[i].active_cmd = Some(Box::new(gather));
            return;
        }
        let current = self.tabs[i].scene.document.header.current_dimstyle_name.clone();
        let dimensions: Vec<Handle> = selected
            .into_iter()
            .filter(|handle| {
                matches!(
                    self.tabs[i].scene.document.get_entity(*handle),
                    Some(codec::EntityType::Dimension(_))
                )
            })
            .collect();
        if dimensions.is_empty() {
            self.command_line
                .push_error(crate::t!("DIMSTYLE APPLY: the selection has no dimensions.").as_ref());
            return;
        }
        self.push_undo_snapshot(i, "DIMSTYLE APPLY");
        let doc = &mut self.tabs[i].scene.document;
        for handle in &dimensions {
            if let Some(codec::EntityType::Dimension(dimension)) = doc.get_entity_mut(*handle) {
                dimension.base_mut().style_name = current.clone();
            }
        }
        self.tabs[i].dirty = true;
        self.tabs[i].scene.bump_geometry();
        self.command_line.push_output(
            &format!(
                "DIMSTYLE APPLY: {} dimension(s) set to \"{current}\".",
                dimensions.len()
            ),
        );
    }
}

/// A dimension variable of the current dimension style, as a slot SETVAR reads
/// and sets. Lengths are `f64`, integers are `i16` in their range, flags are `bool`.
enum DimSlot<'a> {
    Length(&'a mut f64),
    Int(&'a mut i16, std::ops::RangeInclusive<i16>),
    /// One typed character, stored as its character code (DIMDSEP).
    Char(&'a mut i16),
    Flag(&'a mut bool),
}

/// The dimension variables SETVAR sets on the current style, by name. Each name
/// is the field DIMSTYLE VARIABLES lists for that variable (CD1-005).
macro_rules! dim_variables {
    (
        length { $($length_name:literal => $length_field:ident),* $(,)? }
        int { $($int_name:literal => $int_field:ident : $lo:literal ..= $hi:literal),* $(,)? }
        character { $($char_name:literal => $char_field:ident),* $(,)? }
        flag { $($flag_name:literal => $flag_field:ident),* $(,)? }
    ) => {
        fn dim_slot<'a>(style: &'a mut DimStyle, name: &str) -> Option<DimSlot<'a>> {
            match name {
                $($length_name => Some(DimSlot::Length(&mut style.$length_field)),)*
                $($int_name => Some(DimSlot::Int(&mut style.$int_field, $lo..=$hi)),)*
                $($char_name => Some(DimSlot::Char(&mut style.$char_field)),)*
                $($flag_name => Some(DimSlot::Flag(&mut style.$flag_field)),)*
                _ => None,
            }
        }

        /// Whether `name` is a dimension variable SETVAR takes.
        pub(super) fn is_dim_variable(name: &str) -> bool {
            const NAMES: &[&str] = &[$($length_name,)* $($int_name,)* $($char_name,)* $($flag_name,)*];
            NAMES.contains(&name)
        }

        /// The whole-number range SETVAR and the DIMSTYLE dialog enforce for `name`;
        /// `None` for a name that is not a whole-number variable.
        pub(crate) fn dim_int_range(name: &str) -> Option<std::ops::RangeInclusive<i16>> {
            match name {
                $($int_name => Some($lo..=$hi),)*
                _ => None,
            }
        }
    };
}

dim_variables! {
    length {
        "DIMALTF" => dimaltf,
        "DIMALTMZF" => dimaltmzf,
        "DIMALTRND" => dimaltrnd,
        "DIMASZ" => dimasz,
        "DIMCEN" => dimcen,
        "DIMDLE" => dimdle,
        "DIMDLI" => dimdli,
        "DIMEXE" => dimexe,
        "DIMEXO" => dimexo,
        "DIMFXL" => dimfxl,
        "DIMGAP" => dimgap,
        "DIMJOGANG" => dimjogang,
        "DIMLFAC" => dimlfac,
        "DIMMZF" => dimmzf,
        "DIMRND" => dimrnd,
        "DIMSCALE" => dimscale,
        "DIMTFAC" => dimtfac,
        "DIMTM" => dimtm,
        "DIMTP" => dimtp,
        "DIMTSZ" => dimtsz,
        "DIMTVP" => dimtvp,
        "DIMTXT" => dimtxt,
    }
    int {
        "DIMADEC" => dimadec : 0 ..= 8,
        "DIMALTD" => dimaltd : 0 ..= 8,
        "DIMALTTD" => dimalttd : 0 ..= 8,
        "DIMDEC" => dimdec : 0 ..= 8,
        "DIMTDEC" => dimtdec : 0 ..= 8,
        "DIMTAD" => dimtad : 0 ..= 4,
        "DIMJUST" => dimjust : 0 ..= 4,
        "DIMFRAC" => dimfrac : 0 ..= 2,
        // Measured on AutoCAD 2027 (plan/autocad/logs/dimint-ranges.txt): the range each
        // whole-number variable takes. DIMLWD and DIMLWE take -3 (Default), -2 (ByBlock)
        // and -1 (ByLayer) as well as the hundredths of a millimetre up to 211.
        "DIMLUNIT" => dimlunit : 1 ..= 6,
        "DIMUNIT" => dimunit : 1 ..= 8,
        "DIMALTU" => dimaltu : 1 ..= 8,
        "DIMCLRD" => dimclrd : 0 ..= 256,
        "DIMCLRE" => dimclre : 0 ..= 256,
        "DIMCLRT" => dimclrt : 0 ..= 256,
        "DIMTFILLCLR" => dimtfillclr : 0 ..= 256,
        "DIMARCSYM" => dimarcsym : 0 ..= 2,
        "DIMTFILL" => dimtfill : 0 ..= 2,
        "DIMTMOVE" => dimtmove : 0 ..= 2,
        "DIMTOLJ" => dimtolj : 0 ..= 2,
        "DIMATFIT" => dimatfit : 0 ..= 3,
        "DIMAZIN" => dimazin : 0 ..= 3,
        "DIMFIT" => dimfit : 0 ..= 5,
        "DIMAUNIT" => dimaunit : 0 ..= 4,
        "DIMZIN" => dimzin : 0 ..= 15,
        "DIMALTZ" => dimaltz : 0 ..= 15,
        "DIMALTTZ" => dimalttz : 0 ..= 15,
        "DIMTZIN" => dimtzin : 0 ..= 15,
        "DIMLWD" => dimlwd : -3 ..= 211,
        "DIMLWE" => dimlwe : -3 ..= 211,
    }
    character {
        "DIMDSEP" => dimdsep,
    }
    flag {
        "DIMALT" => dimalt,
        "DIMFXLON" => dimfxlon,
        "DIMLIM" => dimlim,
        "DIMSAH" => dimsah,
        "DIMSD1" => dimsd1,
        "DIMSD2" => dimsd2,
        "DIMSE1" => dimse1,
        "DIMSE2" => dimse2,
        "DIMSOXD" => dimsoxd,
        "DIMTIH" => dimtih,
        "DIMTIX" => dimtix,
        "DIMTOH" => dimtoh,
        "DIMTOL" => dimtol,
    }
}

/// The refusal for a DIMDSEP value that is not exactly one character. SETVAR and the
/// DIMSTYLE dialog both give this text (AutoCAD 2027 measured).
pub(crate) const DIMDSEP_REFUSAL: &str = "Cannot set DIMDSEP to that value.";

/// The character code DIMDSEP stores for `text` typed as its value: exactly one
/// printable ASCII character (the header keeps the code, as DIMOVERRIDE does).
/// Longer or empty text is `None`.
pub(crate) fn dimdsep_code(text: &str) -> Option<i16> {
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (Some(ch), None) if ch.is_ascii() && !ch.is_ascii_control() => Some(i16::from(ch as u8)),
        _ => None,
    }
}

/// The character a DIMDSEP code reads as: `.` for 0 and for a code that is not a character.
pub(crate) fn dimdsep_text(code: i16) -> char {
    u32::try_from(code)
        .ok()
        .and_then(char::from_u32)
        .filter(|ch| *ch != '\0')
        .unwrap_or('.')
}

/// The values a dimension length variable takes, as AutoCAD 2027 accepts them
/// (CD1-025, plan/autocad/scripts/cd1-dimvar-ranges.scr).
#[derive(Clone, Copy, PartialEq, Eq)]
enum LengthRange {
    /// Any finite value, negative included.
    Any,
    /// Any finite value but zero.
    NonZero,
    /// Above zero.
    Positive,
    /// Zero or more.
    ZeroOrMore,
}

fn length_range(name: &str) -> LengthRange {
    match name {
        "DIMCEN" | "DIMFXL" | "DIMGAP" | "DIMTM" | "DIMTP" | "DIMTVP" => LengthRange::Any,
        "DIMLFAC" => LengthRange::NonZero,
        "DIMALTF" | "DIMTFAC" | "DIMTXT" => LengthRange::Positive,
        // DIMSCALE (0 is valid: the view's scale is used), DIMASZ, DIMALTMZF,
        // DIMALTRND, DIMDLE, DIMDLI, DIMEXE, DIMEXO, DIMMZF, DIMRND, DIMTSZ.
        _ => LengthRange::ZeroOrMore,
    }
}

/// Whether the finite `value` is inside the range of dimension length `name`, the
/// same range SETVAR enforces. Names outside the length table are always in range.
pub(crate) fn dim_length_in_range(name: &str, value: f64) -> bool {
    match length_range(name) {
        LengthRange::Any => true,
        LengthRange::NonZero => value != 0.0,
        LengthRange::Positive => value > 0.0,
        LengthRange::ZeroOrMore => value >= 0.0,
    }
}

/// The range of dimension length `name` as a dialog message states it.
pub(crate) fn dim_length_range_text(name: &str) -> &'static str {
    match length_range(name) {
        LengthRange::Any => "any number",
        LengthRange::NonZero => "a number other than zero",
        LengthRange::Positive => "a number above zero",
        LengthRange::ZeroOrMore => "a number of zero or more",
    }
}

/// Whether a DIMJOGANG angle in degrees is one AutoCAD takes (5 to 90 degrees).
pub(crate) fn dim_jog_angle_in_range(degrees: f64) -> bool {
    (5.0..=90.0).contains(&degrees)
}

/// DIMJOGANG is an angle that SETVAR reads and stores in radians. AutoCAD takes
/// 5 to 90 degrees: 1 radian is accepted, 0 and 100 are refused (CD1-025).
fn jog_angle_value(radians: f64) -> Result<f64, String> {
    let degrees = radians.to_degrees();
    if (5.0..=90.0).contains(&degrees) {
        Ok(radians)
    } else {
        Err(crate::t!("SETVAR: DIMJOGANG must be from 5 to 90 degrees (in radians, 0.0873 to 1.5708).")
            .into_owned())
    }
}

/// A dimension length SETVAR accepts: a finite number within the variable's range
/// (see [`length_range`]); DIMJOGANG is an angle (see [`jog_angle_value`]).
fn length_value(name: &str, text: &str) -> Result<f64, String> {
    let value = text
        .trim()
        .parse::<f64>()
        .map_err(|_| crate::t!("SETVAR: a number is required.").into_owned())?;
    if !value.is_finite() {
        return Err(crate::t!("SETVAR: a finite number is required.").into_owned());
    }
    if name == "DIMJOGANG" {
        return jog_angle_value(value);
    }
    match length_range(name) {
        LengthRange::Any => {}
        LengthRange::NonZero if value != 0.0 => {}
        LengthRange::NonZero => {
            return Err(crate::t!("SETVAR: a non-zero number is required.").into_owned());
        }
        LengthRange::Positive if value > 0.0 => {}
        LengthRange::Positive => {
            return Err(crate::t!("SETVAR: a positive number is required.").into_owned());
        }
        LengthRange::ZeroOrMore if value >= 0.0 => {}
        LengthRange::ZeroOrMore => {
            return Err(crate::t!("SETVAR: a number of zero or more is required.").into_owned());
        }
    }
    Ok(value)
}

/// A flag as SETVAR reads it: 0 or 1, ON or OFF.
fn flag_value(text: &str) -> Result<bool, String> {
    match text.trim().to_ascii_uppercase().as_str() {
        "1" | "ON" | "TRUE" => Ok(true),
        "0" | "OFF" | "FALSE" => Ok(false),
        _ => Err(crate::t!("SETVAR: 0 or 1 required.").into_owned()),
    }
}

/// Parses `text` as the slot's kind requires, stores it and returns the value as
/// the variable now reads.
fn set_dim_slot(slot: DimSlot<'_>, name: &str, text: &str) -> Result<String, String> {
    match slot {
        DimSlot::Length(value) => {
            *value = length_value(name, text)?;
            Ok(format!("{:.4}", *value))
        }
        DimSlot::Int(value, range) => match text.trim().parse::<i16>() {
            Ok(parsed) if range.contains(&parsed) => {
                *value = parsed;
                Ok(parsed.to_string())
            }
            _ => Err(crate::tf!(
                "SETVAR: integer from {lo} to {hi} required.",
                lo = range.start(),
                hi = range.end()
            )
            .into_owned()),
        },
        DimSlot::Char(value) => match dimdsep_code(text) {
            Some(code) => {
                *value = code;
                Ok(dimdsep_text(code).to_string())
            }
            None => Err(crate::t!(DIMDSEP_REFUSAL).into_owned()),
        },
        DimSlot::Flag(value) => {
            *value = flag_value(text)?;
            Ok((*value as i32).to_string())
        }
    }
}

/// The text a dimension variable reads as.
fn dim_slot_text(slot: DimSlot<'_>) -> String {
    match slot {
        DimSlot::Length(value) => format!("{:.4}", *value),
        DimSlot::Int(value, _) => value.to_string(),
        DimSlot::Char(value) => dimdsep_text(*value).to_string(),
        DimSlot::Flag(value) => (*value as i32).to_string(),
    }
}

/// Stores `text` in the variable `name` of `style`, when the style exists.
fn store_in_dim_style(
    style: Option<&mut DimStyle>,
    name: &str,
    text: &str,
) -> Result<String, String> {
    let style = style.ok_or_else(|| crate::t!("SETVAR: no current dimension style.").into_owned())?;
    let slot = dim_slot(style, name)
        .ok_or_else(|| crate::t!("SETVAR: unknown variable.").into_owned())?;
    set_dim_slot(slot, name, text)
}

impl OpenCADStudio {
    /// `SETVAR <DIM variable> [value]` on the current dimension style. A query
    /// reads it; a value sets it with one undo step and refreshes the dimensions
    /// that use the style. A refused value changes nothing. `None` when `name`
    /// is not a dimension variable.
    pub(super) fn setvar_dim_variable(
        &mut self,
        i: usize,
        name: &str,
        value: Option<&str>,
    ) -> Option<Result<(String, bool), String>> {
        if !is_dim_variable(name) {
            return None;
        }
        let style_name = self.tabs[i].scene.document.header.current_dimstyle_name.clone();
        let Some(current) = self.tabs[i].scene.document.dim_styles.get(&style_name).cloned() else {
            return Some(Err(crate::t!("SETVAR: no current dimension style.").into_owned()));
        };
        let Some(text) = value else {
            let mut probe = current;
            let read = dim_slot(&mut probe, name).map(dim_slot_text)?;
            return Some(Ok((format!("{name} = {read}"), false)));
        };
        // The value is checked on a copy first, so a refused value leaves the
        // style and the undo history as they were.
        let mut trial = current;
        match store_in_dim_style(Some(&mut trial), name, text) {
            Ok(_) => {}
            Err(error) => return Some(Err(error)),
        }
        let undo = self.begin_dim_style_undo(
            i,
            format!("SETVAR {name}"),
            std::slice::from_ref(&style_name),
        );
        let stored = store_in_dim_style(
            self.tabs[i].scene.document.dim_styles.get_mut(&style_name),
            name,
            text,
        );
        match stored {
            Ok(shown) => {
                self.tabs[i].dirty = true;
                self.tabs[i].scene.invalidate_dim_style_dependencies(&style_name);
                self.commit_dim_style_undo(i, undo);
                Some(Ok((format!("{name} = {shown}"), true)))
            }
            Err(error) => {
                self.commit_dim_style_undo(i, undo);
                Some(Err(error))
            }
        }
    }
}

/// The variables of a dimension style: name and value, in listing order.
pub(super) fn dim_status_values(style: &DimStyle) -> Vec<(&'static str, String)> {
    let flag = |value: bool| if value { "On" } else { "Off" }.to_string();
    let length = |value: f64| format!("{value:.4}");
    let vars: Vec<(&str, String)> = vec![
        ("DIMADEC", style.dimadec.to_string()),
        ("DIMALT", flag(style.dimalt)),
        ("DIMALTD", style.dimaltd.to_string()),
        ("DIMALTF", length(style.dimaltf)),
        ("DIMALTMZF", length(style.dimaltmzf)),
        ("DIMALTMZS", style.dimaltmzs.clone()),
        ("DIMALTRND", length(style.dimaltrnd)),
        ("DIMALTTD", style.dimalttd.to_string()),
        ("DIMALTTZ", style.dimalttz.to_string()),
        ("DIMALTU", style.dimaltu.to_string()),
        ("DIMALTZ", style.dimaltz.to_string()),
        ("DIMAPOST", style.dimapost.clone()),
        ("DIMARCSYM", style.dimarcsym.to_string()),
        ("DIMASZ", length(style.dimasz)),
        ("DIMATFIT", style.dimatfit.to_string()),
        ("DIMAUNIT", style.dimaunit.to_string()),
        ("DIMAZIN", style.dimazin.to_string()),
        ("DIMBLK", style.dimblk_name.clone()),
        ("DIMBLK1", style.dimblk1_name.clone()),
        ("DIMBLK2", style.dimblk2_name.clone()),
        ("DIMCEN", length(style.dimcen)),
        ("DIMCLRD", style.dimclrd.to_string()),
        ("DIMCLRE", style.dimclre.to_string()),
        ("DIMCLRT", style.dimclrt.to_string()),
        ("DIMDEC", style.dimdec.to_string()),
        ("DIMDLE", length(style.dimdle)),
        ("DIMDLI", length(style.dimdli)),
        ("DIMDSEP", dimdsep_text(style.dimdsep).to_string()),
        ("DIMEXE", length(style.dimexe)),
        ("DIMEXO", length(style.dimexo)),
        ("DIMFRAC", style.dimfrac.to_string()),
        ("DIMFXL", length(style.dimfxl)),
        ("DIMFXLON", flag(style.dimfxlon)),
        ("DIMGAP", length(style.dimgap)),
        ("DIMJOGANG", length(style.dimjogang)),
        ("DIMJUST", style.dimjust.to_string()),
        ("DIMLFAC", length(style.dimlfac)),
        ("DIMLIM", flag(style.dimlim)),
        ("DIMLUNIT", style.dimlunit.to_string()),
        ("DIMLWD", style.dimlwd.to_string()),
        ("DIMLWE", style.dimlwe.to_string()),
        ("DIMMZF", length(style.dimmzf)),
        ("DIMMZS", style.dimmzs.clone()),
        ("DIMPOST", style.dimpost.clone()),
        ("DIMRND", length(style.dimrnd)),
        ("DIMSAH", flag(style.dimsah)),
        ("DIMSCALE", length(style.dimscale)),
        ("DIMSD1", flag(style.dimsd1)),
        ("DIMSD2", flag(style.dimsd2)),
        ("DIMSE1", flag(style.dimse1)),
        ("DIMSE2", flag(style.dimse2)),
        ("DIMSOXD", flag(style.dimsoxd)),
        ("DIMTAD", style.dimtad.to_string()),
        ("DIMTDEC", style.dimtdec.to_string()),
        ("DIMTFAC", length(style.dimtfac)),
        ("DIMTFILL", style.dimtfill.to_string()),
        ("DIMTFILLCLR", style.dimtfillclr.to_string()),
        ("DIMTIH", flag(style.dimtih)),
        ("DIMTIX", flag(style.dimtix)),
        ("DIMTM", length(style.dimtm)),
        ("DIMTMOVE", style.dimtmove.to_string()),
        ("DIMTOFL", flag(style.dimtofl)),
        ("DIMTOH", flag(style.dimtoh)),
        ("DIMTOL", flag(style.dimtol)),
        ("DIMTOLJ", style.dimtolj.to_string()),
        ("DIMTP", length(style.dimtp)),
        ("DIMTSZ", length(style.dimtsz)),
        ("DIMTVP", length(style.dimtvp)),
        ("DIMTXSTY", style.dimtxsty.clone()),
        ("DIMTXT", length(style.dimtxt)),
        ("DIMTXTDIRECTION", flag(style.dimtxtdirection)),
        ("DIMTZIN", style.dimtzin.to_string()),
        ("DIMUPT", flag(style.dimupt)),
        ("DIMZIN", style.dimzin.to_string()),
    ];
    vars
}

/// The variables of a dimension style, one line each: name and value.
fn dim_status_lines(style: &DimStyle) -> Vec<String> {
    dim_status_values(style)
        .into_iter()
        .map(|(name, value)| format!("{name:<16}{value}"))
        .collect()
}

/// `DIMSTYLE APPLY` with nothing selected: the dimensions are gathered first
/// (Enter confirms), then the current style is applied to them.
#[derive(Default)]
struct DimApplyCommand {
    selected: Vec<Handle>,
}

impl CadCommand for DimApplyCommand {
    fn name(&self) -> &'static str {
        "DIMSTYLE"
    }

    fn prompt(&self) -> String {
        "DIMSTYLE  Select dimensions to apply the current style to, then press Enter:".to_string()
    }

    fn is_selection_gathering(&self) -> bool {
        true
    }

    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CmdResult {
        self.selected = handles;
        CmdResult::NeedPoint
    }

    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_enter(&mut self) -> CmdResult {
        if self.selected.is_empty() {
            CmdResult::Cancel
        } else {
            CmdResult::Relaunch("DIMSTYLE APPLY".to_string(), std::mem::take(&mut self.selected))
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DimStep {
    Option,
    SaveName,
    RestoreName,
    VariablesName,
    ListPattern,
}

/// `-DIMSTYLE`: AutoCAD's option prompt over the dimension style table.
struct DimStyleFlow {
    step: DimStep,
    styles: Vec<DimStyle>,
    current: String,
}

impl DimStyleFlow {
    fn named(&self, answer: &str) -> Result<String, CmdResult> {
        if self.styles.iter().any(|style| style.name.eq_ignore_ascii_case(answer)) {
            Ok(answer.to_string())
        } else {
            Err(CmdResult::ReportError(
                crate::tf!(
                    "DIMSTYLE: no dimension style named '{answer}'.",
                    answer = answer
                )
                .into_owned(),
            ))
        }
    }

    fn answer(&mut self, text: &str) -> CmdResult {
        let answer = text.trim();
        match self.step {
            DimStep::Option => {
                match answer.to_ascii_uppercase().as_str() {
                    "" | "R" | "RESTORE" => self.step = DimStep::RestoreName,
                    "S" | "SAVE" => self.step = DimStep::SaveName,
                    "ST" | "STATUS" => return CmdResult::Dispatch("DIMSTYLE STATUS".to_string()),
                    "V" | "VARIABLES" => self.step = DimStep::VariablesName,
                    "A" | "APPLY" => return CmdResult::Dispatch("DIMSTYLE APPLY".to_string()),
                    "?" => self.step = DimStep::ListPattern,
                    _ => {
                        return CmdResult::ReportError(
                            crate::tf!("DIMSTYLE: \"{answer}\" is not an option.", answer = answer)
                                .into_owned(),
                        )
                    }
                }
                CmdResult::NeedPoint
            }
            DimStep::SaveName => {
                if answer == "?" {
                    return CmdResult::Dispatch("DIMSTYLE LIST".to_string());
                }
                if answer.is_empty() || answer.contains('"') {
                    return CmdResult::ReportError(
                        crate::t!("DIMSTYLE: enter a name for the new dimension style.").into_owned(),
                    );
                }
                CmdResult::Dispatch(format!(
                    "DIMSTYLE SAVE {}",
                    crate::command::quote_name(answer)
                ))
            }
            DimStep::RestoreName | DimStep::VariablesName => {
                if answer == "?" {
                    return CmdResult::Dispatch("DIMSTYLE LIST".to_string());
                }
                let name = if answer.is_empty() {
                    self.current.clone()
                } else {
                    match self.named(answer) {
                        Ok(name) => name,
                        Err(refused) => return refused,
                    }
                };
                let sub = if self.step == DimStep::RestoreName {
                    "RESTORE"
                } else {
                    "VARIABLES"
                };
                CmdResult::Dispatch(format!("DIMSTYLE {sub} {}", crate::command::quote_name(&name)))
            }
            DimStep::ListPattern => {
                let pattern = if answer.is_empty() { "*" } else { answer };
                CmdResult::Dispatch(format!(
                    "DIMSTYLE LIST {}",
                    crate::command::quote_name(pattern)
                ))
            }
        }
    }
}

impl CadCommand for DimStyleFlow {
    fn name(&self) -> &'static str {
        "DIMSTYLE"
    }

    fn prompt(&self) -> String {
        match self.step {
            DimStep::Option => {
                "DIMSTYLE  Enter a dimension style option [Save/Restore/STatus/Variables/Apply/?] <Restore>:"
                    .to_string()
            }
            DimStep::SaveName => "DIMSTYLE  Enter name for new dimension style or [?]:".to_string(),
            DimStep::RestoreName => format!(
                "DIMSTYLE  Enter a dimension style name or [?] <{}>:",
                self.current
            ),
            DimStep::VariablesName => "DIMSTYLE  Enter a dimension style name or [?]:".to_string(),
            DimStep::ListPattern => "DIMSTYLE  Enter dimension style(s) to list <*>:".to_string(),
        }
    }

    fn input_kind(&self) -> InputKind {
        match self.step {
            DimStep::SaveName | DimStep::ListPattern => InputKind::FreeText,
            _ => InputKind::SingleToken,
        }
    }

    fn options(&self) -> Vec<CmdOption> {
        match self.step {
            DimStep::Option => [
                ("Save", "SAVE"),
                ("Restore", "RESTORE"),
                ("STatus", "STATUS"),
                ("Variables", "VARIABLES"),
                ("Apply", "APPLY"),
                ("?", "?"),
            ]
            .into_iter()
            .map(|(label, keyword)| CmdOption::new(label, keyword))
            .collect(),
            _ => Vec::new(),
        }
    }

    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_enter(&mut self) -> CmdResult {
        self.answer("")
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        Some(self.answer(text))
    }
}
