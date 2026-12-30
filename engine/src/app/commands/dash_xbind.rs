//! `-XBIND` (and XBIND): AutoCAD's prompts for binding named symbols of an attached
//! drawing into this one: blocks, dimension styles, layers, linetypes and text
//! styles. The flow asks the symbol type, then the names, and finishes with the
//! inline form `XBIND <type> <name> ...`, which does the binding (see
//! `io::xref::bind_named_symbols`). Plain XBIND runs the same prompts: this build
//! has no XBIND dialog, so the command line is the only form.

use super::*;
use crate::command::{CadCommand, CmdOption, CmdResult, InputKind};
use crate::io::xref::{bind_named_symbols, named_symbol_matches, XbindKind};
use glam::DVec3;

/// The symbol type a keyword names: `B`/`BLOCK`, `D`/`DIMSTYLE`, `LA`/`LAYER`,
/// `LT`/`LTYPE`/`LINETYPE`, `S`/`ST`/`STYLE`.
fn kind_of(keyword: &str) -> Option<XbindKind> {
    match keyword.to_ascii_uppercase().as_str() {
        "B" | "BLOCK" => Some(XbindKind::Block),
        "D" | "DIMSTYLE" => Some(XbindKind::Dimstyle),
        "LA" | "LAYER" => Some(XbindKind::Layer),
        "LT" | "LTYPE" | "LINETYPE" => Some(XbindKind::Linetype),
        "S" | "ST" | "STYLE" => Some(XbindKind::Style),
        _ => None,
    }
}

/// The keyword the inline form takes for `kind`.
fn keyword_of(kind: XbindKind) -> &'static str {
    match kind {
        XbindKind::Block => "BLOCK",
        XbindKind::Dimstyle => "DIMSTYLE",
        XbindKind::Layer => "LAYER",
        XbindKind::Linetype => "LTYPE",
        XbindKind::Style => "STYLE",
    }
}

#[derive(Clone, Copy)]
enum XbindStep {
    /// The symbol type.
    Type,
    /// The names of `XbindKind`.
    Names(XbindKind),
}

/// The XBIND prompts: the symbol type, then the names.
pub struct XbindFlow {
    step: XbindStep,
}

impl XbindFlow {
    fn new() -> Self {
        Self {
            step: XbindStep::Type,
        }
    }
}

impl CadCommand for XbindFlow {
    fn name(&self) -> &'static str {
        "XBIND"
    }

    fn prompt(&self) -> String {
        match self.step {
            XbindStep::Type => {
                crate::t!("XBIND  Enter symbol type to bind [Block/Dimstyle/LAyer/LType/Style]:")
                    .into_owned()
            }
            XbindStep::Names(kind) => {
                let noun = kind.noun();
                crate::tf!("XBIND  Enter dependent {noun} name(s):", noun = noun).into_owned()
            }
        }
    }

    fn options(&self) -> Vec<CmdOption> {
        match self.step {
            XbindStep::Type => [
                ("Block", "B"),
                ("Dimstyle", "D"),
                ("LAyer", "LA"),
                ("LType", "LT"),
                ("Style", "S"),
            ]
            .into_iter()
            .map(|(label, keyword)| CmdOption::new(label, keyword))
            .collect(),
            XbindStep::Names(_) => Vec::new(),
        }
    }

    fn input_kind(&self) -> InputKind {
        match self.step {
            XbindStep::Type => InputKind::SingleToken,
            XbindStep::Names(_) => InputKind::FreeText,
        }
    }

    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Cancel
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let answer = text.trim();
        if answer.is_empty() {
            return Some(self.on_enter());
        }
        match self.step {
            XbindStep::Type => match kind_of(answer) {
                Some(kind) => {
                    self.step = XbindStep::Names(kind);
                    Some(CmdResult::NeedPoint)
                }
                None => Some(CmdResult::ReportError(
                    crate::t!("Invalid option keyword.").into_owned(),
                )),
            },
            XbindStep::Names(kind) => Some(CmdResult::Dispatch(format!(
                "XBIND {} {answer}",
                keyword_of(kind)
            ))),
        }
    }
}

impl OpenCADStudio {
    /// `-XBIND [type name ...]`: the prompts, with any words given fed as answers.
    pub(super) fn start_xbind_form(&mut self, name: &str, args: &str) -> Task<Message> {
        self.begin_dash_flow(Box::new(XbindFlow::new()), name, args)
    }

    /// Plain XBIND with nothing after it: the same prompts.
    pub(super) fn start_xbind_prompts(&mut self) {
        let i = self.active_tab;
        let flow = XbindFlow::new();
        self.command_line.push_info(&flow.prompt());
        self.command_line.set_step_options(flow.options());
        self.tabs[i].active_cmd = Some(Box::new(flow));
    }

    /// `XBIND <type> <name> ...`: binds the named symbols and their dependencies.
    /// The symbol type comes first, then the names (commas separate names too).
    /// Nothing changes unless a name matches a symbol the attached drawings
    /// define, and then the whole binding is one undo step.
    pub(super) fn xbind_line(&mut self, i: usize, args: &str) {
        let Some(words) = crate::command::split_quoted_words(args) else {
            self.command_line
                .push_error(crate::t!("XBIND: a quoted name needs a closing quote.").as_ref());
            return;
        };
        let usage = crate::t!("Usage: XBIND <Block|Dimstyle|LAyer|LType|Style> <xref|name> ...");
        let Some((keyword, rest)) = words.split_first() else {
            self.command_line.push_error(usage.as_ref());
            return;
        };
        let Some(kind) = kind_of(keyword) else {
            self.command_line
                .push_error(crate::t!("Invalid option keyword.").as_ref());
            return;
        };
        let patterns: Vec<String> = rest
            .iter()
            .flat_map(|word| word.split(','))
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .collect();
        if patterns.is_empty() {
            self.command_line.push_error(usage.as_ref());
            return;
        }
        let (matched, unmatched) =
            named_symbol_matches(&self.tabs[i].scene.document, kind, &patterns);
        let noun = kind.noun();
        if !matched.is_empty() {
            self.push_undo_snapshot(i, "XBIND");
            match bind_named_symbols(&mut self.tabs[i].scene.document, kind, &matched) {
                Ok(bound) => {
                    self.tabs[i].dirty = true;
                    self.post_ref_op(i);
                    self.command_line.push_output(
                        crate::tf!("{bound} {noun}(s) bound.", bound = bound, noun = noun).as_ref(),
                    );
                }
                Err(message) => self.command_line.push_error(&message),
            }
        }
        for _ in &unmatched {
            self.command_line
                .push_error(crate::tf!("No matching {noun} names found.", noun = noun).as_ref());
        }
    }
}

inventory::submit!(crate::command::CommandRegistration { names: &["XBIND"] });
