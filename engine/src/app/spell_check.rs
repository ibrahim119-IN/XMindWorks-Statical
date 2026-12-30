//! SPELL: check the spelling of the text in the drawing and fix it in the
//! Spelling dialog.
//!
//! The main dictionary is the system speller. The custom dictionary is a plain
//! word list (one word per line) in the config directory; Add to Dictionary
//! appends to it. Text is checked in TEXT, MTEXT, attribute values and
//! attribute definitions, dimension override text, multileader text and table
//! cells. Changes go through the Find and Replace engine, so MTEXT formatting
//! codes are kept. A whole SPELL run is one undo group.
//!
//! A word is a run of at least two letters that is not glued to a digit or an
//! apostrophe, so units such as "mm2" and contractions are not checked.

#[cfg(test)]
use crate::app::test_outcome::succeeds;
use super::control::spellcheck::SystemSpeller;
use super::control::text_ops::{
    decode_dxf_escapes, entity_text_info, plain_mtext, TextFilter, TextMatcher,
};
use super::{FindMatchKey, FindScope, ModalKind, OpenCADStudio};
use codec::EntityType;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

const CUSTOM_DICTIONARY_FILE: &str = "custom_dictionary.txt";

/// One misspelled word the dialog shows, and where it is.
#[derive(Clone, Debug)]
pub(crate) struct SpellFinding {
    pub target: FindMatchKey,
    pub word: String,
    /// Which occurrence of `word` in `target` this is (0 is the first).
    pub ordinal: usize,
    pub suggestions: Vec<String>,
}

/// State of the open Spelling dialog. The app holds it while the dialog is open.
pub(crate) struct SpellSession {
    pub scope: FindScope,
    speller: SystemSpeller,
    /// Custom dictionary words, lower-cased for comparison.
    custom: BTreeSet<String>,
    /// Where Add to Dictionary writes; `None` when there is no config folder.
    custom_path: Option<PathBuf>,
    /// Words the session ignores everywhere (Ignore All).
    ignore_all: BTreeSet<String>,
    /// Occurrences the session skipped with Ignore: (target, word, ordinal).
    skipped: Vec<(FindMatchKey, String, usize)>,
    /// Speller answers per word, so each distinct word is asked once.
    cache: HashMap<String, (bool, Vec<String>)>,
    /// The misspelled word on screen, if any is left.
    pub current: Option<SpellFinding>,
    /// Misspelled occurrences not yet dealt with.
    pub remaining: usize,
    /// The text in the Change to box.
    pub replacement: String,
    /// The line under the dialog.
    pub status: String,
    /// Objects on locked layers that were not checked.
    pub locked_skipped: usize,
    /// True when SPELL opened the UNDO group that its run closes.
    opened_group: bool,
}

impl SpellSession {
    fn is_known(&self, word: &str) -> bool {
        self.ignore_all.contains(word) || self.custom.contains(&word.to_lowercase())
    }

    fn check(&mut self, word: &str) -> (bool, Vec<String>) {
        if let Some(hit) = self.cache.get(word) {
            return hit.clone();
        }
        let answer = self.speller.check_word(word, true);
        self.cache.insert(word.to_string(), answer.clone());
        answer
    }

    /// The language the main dictionary checks in, for the dialog.
    pub fn dictionary_name(&self) -> String {
        match self.custom_path {
            Some(_) => format!("{} (system) and custom dictionary", self.speller.language()),
            None => format!("{} (system)", self.speller.language()),
        }
    }
}

/// The custom dictionary file in the config directory.
pub(crate) fn custom_dictionary_path() -> Option<PathBuf> {
    crate::config::config_dir().map(|dir| dir.join(CUSTOM_DICTIONARY_FILE))
}

/// Read a custom dictionary, lower-cased. A missing file is an empty
/// dictionary; any other read error is returned.
pub(crate) fn read_custom_dictionary(path: &Path) -> std::io::Result<BTreeSet<String>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(text
            .lines()
            .map(str::trim)
            .filter(|word| !word.is_empty())
            .map(str::to_lowercase)
            .collect()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(BTreeSet::new()),
        Err(error) => Err(error),
    }
}

/// Append `word` to a custom dictionary, creating the file and its folder.
pub(crate) fn add_custom_dictionary_word(path: &Path, word: &str) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let needs_line_break = std::fs::read(path)
        .map(|bytes| !bytes.is_empty() && !bytes.ends_with(b"\n"))
        .unwrap_or(false);
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    if needs_line_break {
        writeln!(file)?;
    }
    writeln!(file, "{}", word.trim())
}

/// The words of `plain` the speller checks, in order. See the module notes.
pub(crate) fn spell_words(plain: &str) -> Vec<&str> {
    let chars: Vec<(usize, char)> = plain.char_indices().collect();
    let mut words = Vec::new();
    let mut start: Option<usize> = None;
    for (k, &(_, c)) in chars.iter().enumerate() {
        if c.is_alphabetic() {
            start.get_or_insert(k);
        } else if let Some(s) = start.take() {
            push_spell_word(plain, &chars, s, k, &mut words);
        }
    }
    if let Some(s) = start {
        push_spell_word(plain, &chars, s, chars.len(), &mut words);
    }
    words
}

fn push_spell_word<'a>(
    plain: &'a str,
    chars: &[(usize, char)],
    start: usize,
    end: usize,
    words: &mut Vec<&'a str>,
) {
    if end - start < 2 {
        return;
    }
    let glued = |c: Option<char>| matches!(c, Some(c) if c.is_ascii_digit() || c == '\'' || c == '\u{2019}');
    let before = start.checked_sub(1).map(|k| chars[k].1);
    let after = chars.get(end).map(|&(_, c)| c);
    if glued(before) || glued(after) {
        return;
    }
    let from = chars[start].0;
    let to = chars.get(end).map_or(plain.len(), |&(byte, _)| byte);
    words.push(&plain[from..to]);
}

/// The (target, plain text) pairs an object's text is checked from. Block
/// attributes are checked per attribute; the other text belongs to the object.
fn spell_sources(entity: &EntityType, doc: &codec::CadDocument) -> Vec<(FindMatchKey, String)> {
    let handle = entity.common().handle;
    match entity {
        EntityType::Insert(insert) => insert
            .attributes
            .iter()
            .enumerate()
            .map(|(index, attribute)| {
                (
                    FindMatchKey::InsertAttribute {
                        insert: handle,
                        index,
                    },
                    decode_dxf_escapes(attribute.get_value()),
                )
            })
            .collect(),
        EntityType::MultiLeader(leader) => leader
            .text()
            .map(|raw| (FindMatchKey::Entity(handle), plain_mtext(raw)))
            .into_iter()
            .collect(),
        EntityType::Table(table) => table
            .rows
            .iter()
            .flat_map(|row| &row.cells)
            .filter(|cell| {
                !cell
                    .contents
                    .first()
                    .is_some_and(|c| c.field_handle.is_some())
            })
            .filter_map(|cell| {
                let raw = cell.text_value();
                (!raw.is_empty()).then(|| (FindMatchKey::Entity(handle), plain_mtext(raw)))
            })
            .collect(),
        _ => entity_text_info(entity, doc)
            .map(|(_, plain, _)| (FindMatchKey::Entity(handle), plain))
            .into_iter()
            .collect(),
    }
}

fn scope_phrase(scope: FindScope) -> &'static str {
    match scope {
        FindScope::EntireDrawing => "the drawing",
        FindScope::CurrentLayout => "the current layout",
        FindScope::Selection => "the selected objects",
    }
}

impl OpenCADStudio {
    /// SPELL: open the Spelling dialog on the whole drawing and show the first
    /// misspelled word. Refused with a message when no speller is available.
    pub(super) fn open_spell_check(&mut self) {
        if self.spell.is_some() {
            self.active_modal = Some(ModalKind::SpellCheck);
            return;
        }
        let i = self.active_tab;
        let speller = SystemSpeller::new(None);
        if !speller.is_available() {
            self.command_line
                .push_error("SPELL  No spelling dictionary is available on this system.");
            return;
        }
        let custom_path = custom_dictionary_path();
        let custom = match custom_path.as_deref().map(read_custom_dictionary) {
            Some(Ok(words)) => words,
            Some(Err(error)) => {
                self.command_line.push_error(&format!(
                    "SPELL  Cannot read the custom dictionary: {error}"
                ));
                return;
            }
            None => BTreeSet::new(),
        };
        let opened_group = !self.undo_group_open(i);
        if opened_group {
            self.begin_undo_group(i);
        }
        self.spell = Some(SpellSession {
            scope: FindScope::EntireDrawing,
            speller,
            custom,
            custom_path,
            ignore_all: BTreeSet::new(),
            skipped: Vec::new(),
            cache: HashMap::new(),
            current: None,
            remaining: 0,
            replacement: String::new(),
            status: String::new(),
            locked_skipped: 0,
            opened_group,
        });
        self.spell_refresh(None);
        self.active_modal = Some(ModalKind::SpellCheck);
        self.modal_offset = iced::Vector::ZERO;
        self.modal_resize = iced::Vector::ZERO;
    }

    /// Find the misspelled occurrences in the session's scope, in drawing order,
    /// leaving out the ignored words and occurrences. Returns them with the
    /// number of objects on locked layers that were left out.
    fn spell_scan(&self, i: usize, session: &mut SpellSession) -> (Vec<SpellFinding>, usize) {
        let scene = &self.tabs[i].scene;
        let doc = &scene.document;
        let filter: TextFilter = self.text_scope_filter(i, session.scope);
        let mut findings = Vec::new();
        let mut locked = 0usize;
        for entity in doc.entities() {
            if !filter.allows(scene, entity) {
                continue;
            }
            let sources = spell_sources(entity, doc);
            if sources.is_empty() {
                continue;
            }
            if scene.is_layer_locked(entity.common().handle) {
                locked += 1;
                continue;
            }
            // Ordinals count the misspelled occurrences of each word per target.
            let mut seen: Vec<(FindMatchKey, String, usize)> = Vec::new();
            for (target, plain) in sources {
                for word in spell_words(&plain) {
                    if session.is_known(word) {
                        continue;
                    }
                    let (correct, suggestions) = session.check(word);
                    if correct {
                        continue;
                    }
                    let ordinal = match seen.iter_mut().find(|(t, w, _)| *t == target && w == word)
                    {
                        Some(entry) => {
                            entry.2 += 1;
                            entry.2 - 1
                        }
                        None => {
                            seen.push((target, word.to_string(), 1));
                            0
                        }
                    };
                    let skipped = session
                        .skipped
                        .iter()
                        .any(|(t, w, o)| *t == target && w == word && *o == ordinal);
                    if !skipped {
                        findings.push(SpellFinding {
                            target,
                            word: word.to_string(),
                            ordinal,
                            suggestions,
                        });
                    }
                }
            }
        }
        (findings, locked)
    }

    /// Recompute the findings and show the first one left. `note` replaces the
    /// status line when an action has something to report.
    fn spell_refresh(&mut self, note: Option<String>) {
        let i = self.active_tab;
        let Some(mut session) = self.spell.take() else {
            return;
        };
        let (findings, locked) = self.spell_scan(i, &mut session);
        session.remaining = findings.len();
        session.locked_skipped = locked;
        let previous = session
            .current
            .as_ref()
            .map(|c| (c.target, c.word.clone(), c.ordinal));
        session.current = findings.into_iter().next();
        let now = session
            .current
            .as_ref()
            .map(|c| (c.target, c.word.clone(), c.ordinal));
        if now != previous {
            // A new word starts with its first suggestion in the Change to box.
            session.replacement = session
                .current
                .as_ref()
                .and_then(|c| c.suggestions.first().cloned())
                .unwrap_or_default();
        }
        session.status = match note {
            Some(note) => note,
            None if session.remaining == 0 => {
                let mut status = format!("No misspelled words in {}.", scope_phrase(session.scope));
                if locked > 0 {
                    status.push_str(&format!(
                        " {locked} object(s) on locked layers were not checked."
                    ));
                }
                status
            }
            None => format!("{} misspelled occurrence(s) to review.", session.remaining),
        };
        self.spell = Some(session);
    }

    pub(super) fn spell_set_scope(&mut self, scope: FindScope) {
        if let Some(session) = self.spell.as_mut() {
            session.scope = scope;
            session.skipped.clear();
        }
        self.spell_refresh(None);
    }

    pub(super) fn spell_set_replacement(&mut self, text: String) {
        if let Some(session) = self.spell.as_mut() {
            session.replacement = text;
        }
    }

    pub(super) fn spell_pick_suggestion(&mut self, word: String) {
        if let Some(session) = self.spell.as_mut() {
            session.replacement = word;
        }
    }

    /// Ignore: skip this occurrence and move on.
    pub(super) fn spell_ignore(&mut self) {
        if let Some(session) = self.spell.as_mut() {
            if let Some(finding) = session.current.take() {
                session
                    .skipped
                    .push((finding.target, finding.word, finding.ordinal));
            }
        }
        self.spell_refresh(None);
    }

    /// Ignore All: skip every occurrence of the word for the rest of the run.
    pub(super) fn spell_ignore_all(&mut self) {
        if let Some(session) = self.spell.as_mut() {
            if let Some(finding) = session.current.as_ref() {
                session.ignore_all.insert(finding.word.clone());
            }
        }
        self.spell_refresh(None);
    }

    /// Change (one occurrence) or Change All (every occurrence in the scope).
    pub(super) fn spell_change(&mut self, all: bool) {
        let i = self.active_tab;
        let Some(session) = self.spell.as_ref() else {
            return;
        };
        let Some(finding) = session.current.clone() else {
            return;
        };
        let replacement = session.replacement.trim().to_string();
        let scope = session.scope;
        // An earlier occurrence in the same object was ignored: a one-occurrence
        // change would reach that ignored occurrence, so it is refused.
        let blocked_by_ignored = !all
            && session
                .skipped
                .iter()
                .any(|(t, w, _)| *t == finding.target && *w == finding.word);
        if replacement.is_empty() {
            self.spell_refresh(Some("Type the replacement word in Change to.".to_string()));
            return;
        }
        if replacement == finding.word {
            self.spell_refresh(Some("The replacement is the same word.".to_string()));
            return;
        }
        if blocked_by_ignored {
            self.spell_refresh(Some(format!(
                "\"{}\" also appears earlier in this object and was ignored. Use Change All, or Ignore this one too.",
                finding.word
            )));
            return;
        }

        let matcher = TextMatcher::new(finding.word.clone(), true, true, false);
        let replaced = if all {
            let filter = self.text_scope_filter(i, scope);
            self.apply_text_replace(
                i,
                &[(matcher, replacement.clone())],
                &filter,
                true,
                false,
                true,
                "SPELL",
            )
            .ok()
            .and_then(|result| result["replaced"].as_u64())
            .unwrap_or(0) as usize
        } else {
            match finding.target {
                FindMatchKey::InsertAttribute { insert, index } => {
                    self.replace_insert_attribute_once(i, insert, index, &matcher, &replacement)
                }
                FindMatchKey::Entity(handle)
                | FindMatchKey::BlockEntityInInsert { entity: handle, .. } => {
                    let filter = TextFilter {
                        scope: "all".to_string(),
                        handles: Some(vec![handle]),
                        ..TextFilter::default()
                    };
                    self.apply_text_replace(
                        i,
                        &[(matcher, replacement.clone())],
                        &filter,
                        false,
                        false,
                        true,
                        "SPELL",
                    )
                    .ok()
                    .and_then(|result| result["replaced"].as_u64())
                    .unwrap_or(0) as usize
                }
            }
        };

        if replaced > 0 {
            self.refresh_properties();
        }
        let note = if replaced == 0 {
            format!(
                "\"{}\" was not changed: the object is on a locked layer or no longer has it.",
                finding.word
            )
        } else if all {
            format!(
                "Changed {replaced} occurrence(s) of \"{}\" to \"{replacement}\".",
                finding.word
            )
        } else {
            format!("Changed \"{}\" to \"{replacement}\".", finding.word)
        };
        self.spell_refresh(Some(note));
    }

    /// Add to Dictionary: keep the word in the custom dictionary and skip it.
    pub(super) fn spell_add_to_dictionary(&mut self) {
        let Some(mut session) = self.spell.take() else {
            return;
        };
        let Some(finding) = session.current.clone() else {
            self.spell = Some(session);
            return;
        };
        let Some(path) = session.custom_path.clone() else {
            session.status = "No config folder: the custom dictionary cannot be saved.".to_string();
            self.spell = Some(session);
            return;
        };
        match add_custom_dictionary_word(&path, &finding.word) {
            Ok(()) => {
                session.custom.insert(finding.word.to_lowercase());
                self.spell = Some(session);
                self.spell_refresh(Some(format!(
                    "Added \"{}\" to the custom dictionary.",
                    finding.word
                )));
            }
            Err(error) => {
                session.status = format!("Could not save the custom dictionary: {error}");
                self.spell = Some(session);
            }
        }
    }

    /// Close the Spelling dialog. The run's changes stay as one undo group.
    pub(super) fn spell_close(&mut self) {
        let i = self.active_tab;
        if let Some(session) = self.spell.take() {
            if session.opened_group {
                self.end_undo_group(i);
            }
        }
        if self.active_modal == Some(ModalKind::SpellCheck) {
            self.active_modal = None;
            self.reset_modal_geometry();
        }
    }
}

// ── Autocomplete registry ─────────────────────────────────
inventory::submit!(crate::command::CommandRegistration { names: &["SPELL"] });

#[cfg(test)]
mod tests {
    use super::*;
    use codec::entities::{MText, Text};
    use codec::types::Vector3;
    use codec::Handle;

    fn fresh_app() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app
    }

    fn add_text(app: &mut OpenCADStudio, value: &str) -> Handle {
        let mut text = Text::new();
        text.value = value.to_string();
        text.insertion_point = Vector3::new(0.0, 0.0, 0.0);
        let i = app.active_tab;
        app.tabs[i].scene.add_entity(EntityType::Text(text))
    }

    fn add_mtext(app: &mut OpenCADStudio, value: &str) -> Handle {
        let mut mtext = MText::new();
        mtext.value = value.to_string();
        mtext.insertion_point = Vector3::new(0.0, 10.0, 0.0);
        let i = app.active_tab;
        app.tabs[i].scene.add_entity(EntityType::MText(mtext))
    }

    fn value_of(app: &OpenCADStudio, handle: Handle) -> String {
        match app.tabs[app.active_tab].scene.document.get_entity(handle) {
            Some(EntityType::Text(text)) => text.value.clone(),
            Some(EntityType::MText(mtext)) => mtext.value.clone(),
            _ => panic!("expected TEXT or MTEXT"),
        }
    }

    fn session(app: &OpenCADStudio) -> &SpellSession {
        app.spell.as_ref().expect("the Spelling dialog is open")
    }

    fn current_word(app: &OpenCADStudio) -> Option<String> {
        session(app).current.as_ref().map(|c| c.word.clone())
    }

    fn undo_len(app: &OpenCADStudio) -> usize {
        app.tabs[app.active_tab].history.undo_stack.len()
    }

    fn require_speller() {
        assert!(
            SystemSpeller::new(None).is_available(),
            "SPELL tests need the system spelling dictionary"
        );
    }

    #[test]
    fn spell_words_skips_units_contractions_and_short_runs() {
        assert_eq!(
            spell_words("well-known wrold"),
            vec!["well", "known", "wrold"]
        );
        assert_eq!(spell_words("mm2 2mm don't a"), Vec::<&str>::new());
        assert_eq!(spell_words("cat's teh"), vec!["teh"]);
    }

    #[test]
    fn spell_finds_misspellings_in_text_and_mtext() {
        require_speller();
        let mut app = fresh_app();
        let text = add_text(&mut app, "wrold");
        let _ = add_mtext(&mut app, "{\\C1;hello} wrold");
        succeeds(&mut app, |a| a.run_command_line("SPELL"));
        assert_eq!(app.active_modal, Some(ModalKind::SpellCheck));
        assert_eq!(current_word(&app).as_deref(), Some("wrold"));
        assert_eq!(session(&app).remaining, 2);
        let _ = text;
    }

    #[test]
    fn change_fixes_one_occurrence_and_keeps_mtext_formatting() {
        require_speller();
        let mut app = fresh_app();
        let mtext = add_mtext(&mut app, "{\\C1;hello} wrold and wrold");
        succeeds(&mut app, |a| a.run_command_line("SPELL"));
        let _ = app.update(crate::app::Message::SpellReplacementChanged("world".into()));
        let _ = app.update(crate::app::Message::SpellChange);
        let raw = value_of(&app, mtext);
        assert!(raw.contains("{\\C1;hello}"), "formatting kept: {raw}");
        assert_eq!(
            raw.matches("world").count(),
            1,
            "one occurrence changed: {raw}"
        );
        assert_eq!(raw.matches("wrold").count(), 1, "the other stays: {raw}");
        assert_eq!(current_word(&app).as_deref(), Some("wrold"));
    }

    #[test]
    fn change_all_fixes_every_occurrence_as_one_undo_step() {
        require_speller();
        let mut app = fresh_app();
        let text = add_text(&mut app, "wrold");
        let mtext = add_mtext(&mut app, "wrold again");
        let before = undo_len(&app);
        succeeds(&mut app, |a| a.run_command_line("SPELL"));
        let _ = app.update(crate::app::Message::SpellReplacementChanged("world".into()));
        let _ = app.update(crate::app::Message::SpellChangeAll);
        assert_eq!(value_of(&app, text), "world");
        assert_eq!(value_of(&app, mtext), "world again");
        assert_eq!(current_word(&app), None);
        let _ = app.update(crate::app::Message::SpellClose);
        assert_eq!(undo_len(&app), before + 1, "the run is one undo group");
        let _ = app.update(crate::app::Message::Undo);
        assert_eq!(value_of(&app, text), "wrold");
        assert_eq!(value_of(&app, mtext), "wrold again");
    }

    #[test]
    fn ignore_moves_on_and_a_later_change_in_the_same_object_is_refused() {
        require_speller();
        let mut app = fresh_app();
        let mtext = add_mtext(&mut app, "wrold wrold");
        succeeds(&mut app, |a| a.run_command_line("SPELL"));
        let _ = app.update(crate::app::Message::SpellIgnore);
        assert_eq!(
            current_word(&app).as_deref(),
            Some("wrold"),
            "the second occurrence is next"
        );
        let _ = app.update(crate::app::Message::SpellReplacementChanged("world".into()));
        let _ = app.update(crate::app::Message::SpellChange);
        assert_eq!(
            value_of(&app, mtext),
            "wrold wrold",
            "the ignored occurrence is not changed"
        );
        assert!(session(&app).status.contains("also appears earlier"));
    }

    #[test]
    fn ignore_all_skips_the_word_everywhere() {
        require_speller();
        let mut app = fresh_app();
        let _ = add_text(&mut app, "wrold");
        let _ = add_text(&mut app, "wrold");
        succeeds(&mut app, |a| a.run_command_line("SPELL"));
        assert_eq!(session(&app).remaining, 2);
        let _ = app.update(crate::app::Message::SpellIgnoreAll);
        assert_eq!(current_word(&app), None);
        assert_eq!(session(&app).remaining, 0);
    }

    #[test]
    fn add_to_dictionary_persists_the_word_and_stops_flagging_it() {
        require_speller();
        let mut app = fresh_app();
        let _ = add_text(&mut app, "wrold");
        succeeds(&mut app, |a| a.run_command_line("SPELL"));
        let dir = std::env::temp_dir().join(format!("rg3_spell_{}", std::process::id()));
        let path = dir.join(CUSTOM_DICTIONARY_FILE);
        app.spell.as_mut().unwrap().custom_path = Some(path.clone());
        let _ = app.update(crate::app::Message::SpellAddToDictionary);
        assert_eq!(
            current_word(&app),
            None,
            "the added word is no longer flagged"
        );
        let words = read_custom_dictionary(&path).expect("the custom dictionary is readable");
        assert!(words.contains("wrold"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn closing_without_changes_leaves_no_undo_entry() {
        require_speller();
        let mut app = fresh_app();
        let _ = add_text(&mut app, "wrold");
        let before = undo_len(&app);
        succeeds(&mut app, |a| a.run_command_line("SPELL"));
        let _ = app.update(crate::app::Message::SpellClose);
        assert_eq!(app.active_modal, None);
        assert_eq!(undo_len(&app), before);
    }

    #[test]
    fn change_fixes_a_block_attribute_value() {
        require_speller();
        let mut app = fresh_app();
        let attribute =
            codec::entities::AttributeEntity::new("TAG".to_string(), "wrold".to_string());
        let mut insert = codec::entities::Insert::new("BLKA", Vector3::new(0.0, 0.0, 0.0));
        insert.attributes.push(attribute);
        let i = app.active_tab;
        let handle = app.tabs[i].scene.add_entity(EntityType::Insert(insert));
        succeeds(&mut app, |a| a.run_command_line("SPELL"));
        assert_eq!(current_word(&app).as_deref(), Some("wrold"));
        let _ = app.update(crate::app::Message::SpellReplacementChanged("world".into()));
        let _ = app.update(crate::app::Message::SpellChange);
        let value = match app.tabs[app.active_tab].scene.document.get_entity(handle) {
            Some(EntityType::Insert(ins)) => ins.attributes[0].get_value().to_string(),
            _ => panic!("expected the INSERT"),
        };
        assert_eq!(value, "world");
    }

    #[test]
    fn custom_dictionary_round_trips_and_missing_file_is_empty() {
        let dir = std::env::temp_dir().join(format!("rg3_dict_{}", std::process::id()));
        let path = dir.join("words.txt");
        assert!(read_custom_dictionary(&path).unwrap().is_empty());
        add_custom_dictionary_word(&path, "Zyxwv").unwrap();
        add_custom_dictionary_word(&path, "Qqqq").unwrap();
        let words = read_custom_dictionary(&path).unwrap();
        assert!(words.contains("zyxwv") && words.contains("qqqq"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
