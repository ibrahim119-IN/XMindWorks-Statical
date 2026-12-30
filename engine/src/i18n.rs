//! Application language selection and embedded Fluent resources.

use i18n_embed::fluent::{fluent_language_loader, FluentLanguageLoader};
#[cfg(all(not(target_arch = "wasm32"), not(test)))]
use i18n_embed::DesktopLanguageRequester;
use i18n_embed::LanguageLoader;
#[cfg(target_arch = "wasm32")]
use i18n_embed::WebLanguageRequester;
use rust_embed::RustEmbed;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::fmt::{self, Write as _};
use std::sync::OnceLock;

#[path = "locale_catalog.rs"]
mod locale_catalog;

#[derive(RustEmbed)]
#[folder = "locales/"]
struct Localizations;

/// User-selectable UI language. `System` keeps following the platform's
/// preferred locale while explicit choices remain stable across restarts.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum Language {
    #[default]
    #[serde(rename = "system")]
    System,
    #[serde(rename = "en-US")]
    EnUs,
    #[serde(rename = "bg-BG")]
    BgBg,
    #[serde(rename = "tr-TR")]
    TrTr,
    #[serde(rename = "nl-NL")]
    NlNl,
    #[serde(rename = "fr-FR")]
    FrFr,
    #[serde(rename = "de-DE")]
    DeDe,
    #[serde(rename = "hi-IN")]
    HiIn,
    #[serde(rename = "ru-RU")]
    RuRu,
    #[serde(rename = "zh-CN")]
    ZhCn,
    #[serde(rename = "es-ES")]
    EsEs,
    #[serde(rename = "pt-BR")]
    PtBr,
    #[serde(rename = "ar-SA")]
    ArSa,
    #[serde(rename = "ja-JP")]
    JaJp,
    #[serde(rename = "ko-KR")]
    KoKr,
    #[serde(rename = "lo-LA")]
    LoLa,
    #[serde(rename = "cs-CZ")]
    CsCz,
    #[serde(rename = "it-IT")]
    ItIt,
    #[serde(rename = "fi-FI")]
    FiFi,
    #[serde(rename = "hu-HU")]
    HuHu,
    #[serde(rename = "pl-PL")]
    PlPl,
    #[serde(rename = "zh-TW")]
    ZhTw,
    #[serde(rename = "el-GR")]
    ElGr,
}

impl Language {
    pub const ALL: [Language; 23] = [
        Language::System,
        Language::EnUs,
        Language::BgBg,
        Language::PtBr,
        Language::CsCz,
        Language::NlNl,
        Language::FrFr,
        Language::FiFi,
        Language::DeDe,
        Language::ElGr,
        Language::HuHu,
        Language::ItIt,
        Language::JaJp,
        Language::KoKr,
        Language::LoLa,
        Language::PlPl,
        Language::RuRu,
        Language::ZhCn,
        Language::EsEs,
        Language::ZhTw,
        Language::TrTr,
        Language::HiIn,
        Language::ArSa,
    ];

    fn requested(self) -> Vec<i18n_embed::unic_langid::LanguageIdentifier> {
        match self {
            Language::System => system_languages(),
            Language::EnUs => vec!["en-US".parse().expect("valid locale")],
            Language::BgBg => vec!["bg-BG".parse().expect("valid locale")],
            Language::TrTr => vec!["tr-TR".parse().expect("valid locale")],
            Language::NlNl => vec!["nl-NL".parse().expect("valid locale")],
            Language::FrFr => vec!["fr-FR".parse().expect("valid locale")],
            Language::DeDe => vec!["de-DE".parse().expect("valid locale")],
            Language::HiIn => vec!["hi-IN".parse().expect("valid locale")],
            Language::RuRu => vec!["ru-RU".parse().expect("valid locale")],
            Language::ZhCn => vec!["zh-CN".parse().expect("valid locale")],
            Language::EsEs => vec!["es-ES".parse().expect("valid locale")],
            Language::PtBr => vec!["pt-BR".parse().expect("valid locale")],
            Language::ArSa => vec!["ar-SA".parse().expect("valid locale")],
            Language::JaJp => vec!["ja-JP".parse().expect("valid locale")],
            Language::KoKr => vec!["ko-KR".parse().expect("valid locale")],
            Language::LoLa => vec!["lo-LA".parse().expect("valid locale")],
            Language::CsCz => vec!["cs-CZ".parse().expect("valid locale")],
            Language::ItIt => vec!["it-IT".parse().expect("valid locale")],
            Language::FiFi => vec!["fi-FI".parse().expect("valid locale")],
            Language::HuHu => vec!["hu-HU".parse().expect("valid locale")],
            Language::PlPl => vec!["pl-PL".parse().expect("valid locale")],
            Language::ZhTw => vec!["zh-TW".parse().expect("valid locale")],
            Language::ElGr => vec!["el-GR".parse().expect("valid locale")],
        }
    }

    pub fn label(self) -> String {
        match self {
            Language::System => crate::tr!("language", "system"),
            Language::EnUs => crate::tr!("language", "english"),
            Language::BgBg => crate::tr!("language", "bulgarian"),
            Language::TrTr => crate::tr!("language", "turkish"),
            Language::NlNl => crate::tr!("language", "dutch"),
            Language::FrFr => crate::tr!("language", "french"),
            Language::DeDe => crate::tr!("language", "german"),
            Language::HiIn => crate::tr!("language", "hindi"),
            Language::RuRu => crate::tr!("language", "russian"),
            Language::ZhCn => crate::tr!("language", "chinese-simplified"),
            Language::EsEs => crate::tr!("language", "spanish"),
            Language::PtBr => crate::tr!("language", "portuguese"),
            Language::ArSa => crate::tr!("language", "arabic"),
            Language::JaJp => crate::tr!("language", "japanese"),
            Language::KoKr => crate::tr!("language", "korean"),
            Language::LoLa => crate::tr!("language", "lao"),
            Language::CsCz => crate::tr!("language", "czech"),
            Language::ItIt => crate::tr!("language", "italian"),
            Language::FiFi => crate::tr!("language", "finnish"),
            Language::HuHu => crate::tr!("language", "hungarian"),
            Language::PlPl => crate::tr!("language", "polish"),
            Language::ZhTw => crate::tr!("language", "chinese-traditional"),
            Language::ElGr => crate::tr!("language", "greek"),
        }
    }
}

impl std::fmt::Display for Language {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let label = self.label();
        f.write_str(&label)
    }
}

fn system_languages() -> Vec<i18n_embed::unic_langid::LanguageIdentifier> {
    // The unit tests compare English prompts and messages through one
    // process-wide loader, and every `apply_config` of a default config asks
    // for the system language, so the machine's locale must never reach
    // them — not even from a test that runs in parallel.
    #[cfg(test)]
    {
        vec!["en-US".parse().expect("en-US is a valid language identifier")]
    }

    #[cfg(not(test))]
    {
        #[cfg(target_arch = "wasm32")]
        let mut requested = WebLanguageRequester::requested_languages();
        #[cfg(not(target_arch = "wasm32"))]
        let requested = DesktopLanguageRequester::requested_languages();

        // `navigator.languages` may be empty in privacy-restricted browser
        // contexts. The singular preference is still exposed by mainstream
        // browsers, so keep it as the first fallback before English.
        #[cfg(target_arch = "wasm32")]
        if requested.is_empty() {
            if let Some(language) = web_sys::window()
                .and_then(|window| window.navigator().language())
                .and_then(|language| language.parse().ok())
            {
                requested.push(language);
            }
        }

        requested
    }
}

fn load_language(
    loader: &FluentLanguageLoader,
    language: Language,
) -> Result<(), i18n_embed::I18nEmbedError> {
    let mut requested = language.requested();
    if requested.is_empty() {
        requested.push(loader.fallback_language().clone());
    }
    #[allow(unused_variables)]
    let selected = i18n_embed::select(loader, &Localizations, &requested)?;
    #[cfg(target_arch = "wasm32")]
    if let Some(language) = selected.first() {
        if let Some(root) = web_sys::window()
            .and_then(|window| window.document())
            .and_then(|document| document.document_element())
        {
            let _ = root.set_attribute("lang", &language.to_string());
            let direction = if language.to_string().starts_with("ar") {
                "rtl"
            } else {
                "ltr"
            };
            let _ = root.set_attribute("dir", direction);
        }
    }
    Ok(())
}

pub fn loader() -> &'static FluentLanguageLoader {
    static LOADER: OnceLock<FluentLanguageLoader> = OnceLock::new();
    LOADER.get_or_init(|| {
        let loader = fluent_language_loader!();
        if let Err(error) = load_language(&loader, Language::System) {
            eprintln!("Unable to load system UI language: {error}");
            loader
                .load_languages(&Localizations, &[loader.fallback_language().clone()])
                .expect("fallback UI language must be embedded");
        }
        loader
    })
}

/// Apply a user preference process-wide. The loader swaps resources atomically,
/// so the next Iced view pass immediately receives the new language.
pub fn set_language(language: Language) -> Result<(), i18n_embed::I18nEmbedError> {
    load_language(loader(), language)
}

#[cfg(target_arch = "wasm32")]
pub fn active_language_tag() -> String {
    loader()
        .current_languages()
        .into_iter()
        .next()
        .unwrap_or_else(|| loader().fallback_language().clone())
        .to_string()
}

/// Translate an application-facing source label from the complete UI catalog.
///
/// Stable semantic ids remain preferable for new code. This compatibility
/// layer lets existing UI surfaces move to Fluent without turning command
/// tokens, property ids, file-format values, or plug-in supplied text into
/// translatable data.
pub fn translate(source: impl AsRef<str>) -> Cow<'static, str> {
    let source = source.as_ref();
    locale_catalog::message_attribute(source)
        .map(|(message_id, attribute_id)| Cow::Owned(loader().get_attr(message_id, attribute_id)))
        .unwrap_or_else(|| Cow::Owned(source.to_string()))
}

/// Translate a catalog message and replace the named values used by legacy
/// command prompts. Markers preserve values through Fluent parsing.
pub fn translate_args(source: impl AsRef<str>, args: &[(&str, String)]) -> Cow<'static, str> {
    let source = source.as_ref();
    let mut translated = locale_catalog::message_attribute(source)
        .map(|(message_id, attribute_id)| loader().get_attr(message_id, attribute_id))
        .unwrap_or_else(|| source.to_string());
    for (name, value) in args {
        translated = translated.replace(&format!("__ocs_arg_{name}__"), value);
        translated = translated.replace(&format!("%{{{name}}}"), value);
    }
    Cow::Owned(translated)
}

/// Markers that bracket each value written through [`FormatValue`]. They are
/// private-use characters; [`marked_values`] rejects a rendering whose marker
/// count does not match the template, so a value that holds one is never split.
const VALUE_OPEN: char = '\u{E000}';
const VALUE_CLOSE: char = '\u{E001}';

/// One `tf!` argument. It renders its value with the placeholder's own format
/// spec, between markers, so [`translate_format`] knows where each value starts
/// and ends without searching the English text for them.
#[doc(hidden)]
pub struct FormatValue<'a, T: ?Sized>(pub &'a T);

macro_rules! format_value_traits {
    ($($trait:path),+ $(,)?) => {
        $(
            impl<T: ?Sized + $trait> $trait for FormatValue<'_, T> {
                fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    f.write_char(VALUE_OPEN)?;
                    <T as $trait>::fmt(self.0, f)?;
                    f.write_char(VALUE_CLOSE)
                }
            }
        )+
    };
}

format_value_traits!(
    fmt::Display,
    fmt::Debug,
    fmt::LowerHex,
    fmt::UpperHex,
    fmt::Octal,
    fmt::Binary,
    fmt::LowerExp,
    fmt::UpperExp,
    fmt::Pointer,
);

/// Translate a Rust formatting template after its values have been rendered.
///
/// `rendered` is what `format!` produced for `template`, with its values written
/// through [`FormatValue`]. Each value is placed by position in the localized
/// sentence, so a value that contains the English text around it stays whole.
/// A rendering without value markers (inline captures, or no values) recovers
/// the values from the English text instead.
pub fn translate_format(template: &str, rendered: String) -> Cow<'static, str> {
    translate_format_with(template, rendered, catalog_pattern)
}

fn translate_format_with(
    template: &str,
    rendered: String,
    pattern: impl Fn(&str) -> Option<String>,
) -> Cow<'static, str> {
    let plain: String = rendered
        .chars()
        .filter(|&ch| ch != VALUE_OPEN && ch != VALUE_CLOSE)
        .collect();
    let values = marked_values(template, &rendered).or_else(|| format_values(template, &plain));
    let localized = values.and_then(|values| Some(place_values(&pattern(template)?, &values)));
    Cow::Owned(localized.unwrap_or(plain))
}

fn catalog_pattern(source: &str) -> Option<String> {
    let (message_id, attribute_id) = locale_catalog::message_attribute(source)?;
    Some(loader().get_attr(message_id, attribute_id))
}

/// The values between the markers that [`FormatValue`] wrote for the
/// placeholders of `template`, in order. `None` unless the rendering matches the
/// template's literal text and carries exactly one marker pair per placeholder.
fn marked_values(template: &str, rendered: &str) -> Option<Vec<String>> {
    let literals = template_literals(template)?;
    let placeholders = literals.len() - 1;
    let mut rest = rendered.strip_prefix(literals[0].as_str())?;
    let mut values = Vec::with_capacity(placeholders);
    for literal in &literals[1..] {
        rest = rest.strip_prefix(VALUE_OPEN)?;
        let end = rest.find(VALUE_CLOSE)?;
        let value = &rest[..end];
        if value.contains(VALUE_OPEN) {
            return None;
        }
        values.push(value.to_string());
        rest = rest[end + VALUE_CLOSE.len_utf8()..].strip_prefix(literal.as_str())?;
    }
    let opens = rendered.matches(VALUE_OPEN).count();
    let closes = rendered.matches(VALUE_CLOSE).count();
    (rest.is_empty() && opens == placeholders && closes == placeholders).then_some(values)
}

/// The literal text of a template: the text before the first placeholder, then
/// the text after each placeholder, with `{{` and `}}` unescaped.
fn template_literals(template: &str) -> Option<Vec<String>> {
    let mut literals = vec![String::new()];
    let mut chars = template.chars().peekable();
    while let Some(ch) = chars.next() {
        match (ch, chars.peek().copied()) {
            ('{', Some('{')) => {
                chars.next();
                literals.last_mut()?.push('{');
            }
            ('}', Some('}')) => {
                chars.next();
                literals.last_mut()?.push('}');
            }
            ('{', _) => {
                let mut closed = false;
                for inner in chars.by_ref() {
                    if inner == '}' {
                        closed = true;
                        break;
                    }
                }
                if !closed {
                    return None;
                }
                literals.push(String::new());
            }
            ('}', _) => return None,
            _ => literals.last_mut()?.push(ch),
        }
    }
    Some(literals)
}

/// Values recovered from the English text by searching for each literal
/// separator. Only for renderings without value markers, which such a search can
/// split at the wrong place.
fn format_values(template: &str, rendered: &str) -> Option<Vec<String>> {
    let literals = template_literals(template)?;
    let mut cursor = 0;
    if !rendered.starts_with(&literals[0]) {
        return None;
    }
    cursor += literals[0].len();
    let mut values = Vec::with_capacity(literals.len().saturating_sub(1));
    for index in 1..literals.len() {
        let separator = &literals[index];
        if index + 1 == literals.len() && separator.is_empty() {
            values.push(rendered[cursor..].to_string());
            cursor = rendered.len();
        } else {
            let offset = rendered[cursor..].find(separator)?;
            values.push(rendered[cursor..cursor + offset].to_string());
            cursor += offset + separator.len();
        }
    }
    (cursor == rendered.len()).then_some(values)
}

/// Fills the `__ocs_fmt_<n>__` markers of a localized pattern with the values,
/// by position. A marker is replaced once, so a value that looks like a marker
/// is never replaced again.
fn place_values(pattern: &str, values: &[String]) -> String {
    const PREFIX: &str = "__ocs_fmt_";
    let mut placed = String::with_capacity(pattern.len());
    let mut rest = pattern;
    while let Some(start) = rest.find(PREFIX) {
        let after = &rest[start + PREFIX.len()..];
        let digits = after.bytes().take_while(u8::is_ascii_digit).count();
        let value = after[..digits]
            .parse::<usize>()
            .ok()
            .and_then(|index| values.get(index));
        match value {
            Some(value) if after[digits..].starts_with("__") => {
                placed.push_str(&rest[..start]);
                placed.push_str(value);
                rest = &after[digits + 2..];
            }
            _ => {
                placed.push_str(&rest[..start + PREFIX.len()]);
                rest = after;
            }
        }
    }
    placed.push_str(rest);
    placed
}

/// Built-in ribbon modules have stable ids; plug-ins keep their supplied title
/// until they provide their own localization bundle.
pub fn ribbon_module_title(id: &str, fallback: &str) -> String {
    match id {
        "draw" => crate::tr!("ribbon-tab", "draw"),
        "parametric" => crate::tr!("ribbon-tab", "parametric"),
        "annotate" => crate::tr!("ribbon-tab", "annotate"),
        "insert" => crate::tr!("ribbon-tab", "insert"),
        "model" => crate::tr!("ribbon-tab", "model"),
        "layout" => crate::tr!("ribbon-tab", "layout"),
        "manage" => crate::tr!("ribbon-tab", "manage"),
        "view" => crate::tr!("ribbon-tab", "view"),
        _ => fallback.to_string(),
    }
}

#[macro_export]
macro_rules! tr {
    ($message_id:literal, $attribute_id:literal $(,)?) => {
        i18n_embed_fl::fl!($crate::i18n::loader(), $message_id, $attribute_id)
    };
    ($message_id:literal, $attribute_id:literal, $($name:ident = $value:expr),+ $(,)?) => {
        i18n_embed_fl::fl!(
            $crate::i18n::loader(),
            $message_id,
            $attribute_id,
            $($name = $value),+
        )
    };
    ($message_id:literal $(,)?) => {
        i18n_embed_fl::fl!($crate::i18n::loader(), $message_id)
    };
    ($message_id:literal, $($name:ident = $value:expr),+ $(,)?) => {
        i18n_embed_fl::fl!(
            $crate::i18n::loader(),
            $message_id,
            $($name = $value),+
        )
    };
}

/// Source-catalog compatibility macro used while the existing interface is
/// migrated to semantic Fluent ids. Named arguments mirror the command prompt
/// placeholders already present in the source catalog.
#[macro_export]
macro_rules! t {
    ($source:expr $(,)?) => {
        $crate::i18n::translate($source)
    };
    ($source:expr, $($name:ident = $value:expr),+ $(,)?) => {
        $crate::i18n::translate_args(
            $source,
            &[$((stringify!($name), ($value).to_string())),+],
        )
    };
}

/// Localized counterpart of `format!` for application-facing messages. Each
/// value goes through `FormatValue`, so the localized sentence places it by
/// position, never by searching the English text.
///
/// Values are passed for every placeholder, inline captures included:
/// - `tf!("{a} of {b}", a = a, b = b)` for named values;
/// - `tf!("{} of {}", a, b)` for positional values;
/// - `tf!("{} of {total}", a; total = total)` for positional values followed
///   by named ones. The `;` marks where the named values start, because
///   `macro_rules!` cannot tell an expression from a `name = expr` at a comma.
#[macro_export]
macro_rules! tf {
    ($template:literal $(,)?) => {{
        let rendered = format!($template);
        $crate::i18n::translate_format($template, rendered)
    }};
    ($template:literal, $($name:ident = $value:expr),+ $(,)?) => {{
        let rendered = format!(
            $template,
            $($name = $crate::i18n::FormatValue(&$value)),+
        );
        $crate::i18n::translate_format($template, rendered)
    }};
    ($template:literal, $($value:expr),+ ; $($name:ident = $named:expr),+ $(,)?) => {{
        let rendered = format!(
            $template,
            $($crate::i18n::FormatValue(&$value)),+,
            $($name = $crate::i18n::FormatValue(&$named)),+
        );
        $crate::i18n::translate_format($template, rendered)
    }};
    ($template:literal, $($value:expr),+ $(,)?) => {{
        let rendered = format!(
            $template,
            $($crate::i18n::FormatValue(&$value)),+
        );
        $crate::i18n::translate_format($template, rendered)
    }};
    ($template:literal $($args:tt)*) => {{
        let rendered = format!($template $($args)*);
        $crate::i18n::translate_format($template, rendered)
    }};
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn every_catalog_covers_and_formats_the_source_catalog() {
        let loader = FluentLanguageLoader::new("opencadstudio", "en-US".parse().unwrap());
        load_language(&loader, Language::EnUs).expect("English Fluent resources must parse");
        let keys = |loader: &FluentLanguageLoader, language: Language| {
            loader.with_message_iter(&language.requested()[0], |messages| {
                let entries: Vec<_> = messages
                    .flat_map(|message| {
                        std::iter::once((message.id.name.to_owned(), String::new())).chain(
                            message.attributes.iter().map(|attribute| {
                                (message.id.name.to_owned(), attribute.id.name.to_owned())
                            }),
                        )
                    })
                    .collect();
                let unique: BTreeSet<_> = entries.iter().cloned().collect();
                assert_eq!(
                    entries.len(),
                    unique.len(),
                    "duplicate keys in {language:?}"
                );
                unique
            })
        };
        let source = keys(&loader, Language::EnUs);
        assert!(!source.is_empty());

        let english = Localizations::get("en-US/opencadstudio.ftl").unwrap();
        let english = std::str::from_utf8(&english.data).unwrap();
        let variables: Vec<_> = english
            .split('$')
            .skip(1)
            .map(|tail| {
                tail.split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_' && ch != '-')
                    .next()
                    .unwrap()
            })
            .collect();
        let args = variables.into_iter().map(|name| (name, 2)).collect();
        let render = |loader: &FluentLanguageLoader, message: &str, attribute: &str| {
            loader
                .with_fluent_message_and_bundle(message, |fluent_message, bundle| {
                    let pattern = if attribute.is_empty() {
                        fluent_message.value()
                    } else {
                        fluent_message
                            .get_attribute(attribute)
                            .map(|attr| attr.value())
                    };
                    pattern
                        .map(|pattern| {
                            let mut errors = Vec::new();
                            let text = bundle.format_pattern(pattern, Some(&args), &mut errors);
                            assert!(errors.is_empty(), "{message}.{attribute}: {errors:?}");
                            text.into_owned()
                        })
                        .unwrap_or_default()
                })
                .unwrap()
        };
        let markers = |text: &str| -> BTreeSet<String> {
            text.split("__ocs_")
                .skip(1)
                .filter_map(|tail| tail.split_once("__").map(|(marker, _)| marker.to_owned()))
                .collect()
        };
        for language in Language::ALL.into_iter().filter(|l| *l != Language::System) {
            let resource =
                Localizations::get(&format!("{}/opencadstudio.ftl", language.requested()[0]))
                    .unwrap();
            let text = std::str::from_utf8(&resource.data).unwrap();
            if let Err((_, errors)) = fluent_syntax::parser::parse(text) {
                panic!("Invalid Fluent syntax in {language:?}: {errors:?}");
            }
            let localized = FluentLanguageLoader::new("opencadstudio", "en-US".parse().unwrap());
            load_language(&localized, language).expect("Fluent resources must parse");
            let actual = keys(&localized, language);
            let extra: Vec<_> = actual.difference(&source).collect();
            assert!(extra.is_empty(), "extra keys in {language:?}: {extra:?}");
            let missing: Vec<_> = source.difference(&actual).collect();
            assert!(
                missing.is_empty(),
                "{} missing keys in {language:?}: {:?}",
                missing.len(),
                &missing[..missing.len().min(10)]
            );
            for (message, attribute) in &source {
                let expected = render(&loader, message, attribute);
                let translated = render(&localized, message, attribute);
                assert_eq!(
                    markers(&translated),
                    markers(&expected),
                    "{language:?}: {message}.{attribute}"
                );
                assert_eq!(
                    translated.is_empty(),
                    expected.is_empty(),
                    "{language:?}: {message}.{attribute}"
                );
            }
        }
    }

    /// The product is TYREX CAD in every language. No locale value, and no
    /// installer string, may still show the old product name ("Open CAD Studio",
    /// "OpenCADStudio") or its short form "OCS" as a whole word.
    #[test]
    fn no_locale_shows_the_old_product_name() {
        fn has_word(text: &str, word: &str) -> bool {
            text.match_indices(word).any(|(at, _)| {
                let before = text[..at].chars().next_back();
                let after = text[at + word.len()..].chars().next();
                !before.is_some_and(|ch| ch.is_ascii_alphanumeric())
                    && !after.is_some_and(|ch| ch.is_ascii_alphanumeric())
            })
        }
        let shows_old_name = |line: &str| {
            line.contains("Open CAD Studio")
                || line.contains("OpenCADStudio")
                || has_word(line, "OCS")
        };
        let mut found = Vec::new();
        for path in Localizations::iter().filter(|path| path.ends_with("opencadstudio.ftl")) {
            let resource = Localizations::get(&path).unwrap();
            let text = std::str::from_utf8(&resource.data).unwrap();
            for (number, line) in text.lines().enumerate() {
                if shows_old_name(line) {
                    found.push(format!("locales/{path}:{}: {}", number + 1, line.trim()));
                }
            }
        }
        let installer = include_str!("../packaging/windows/strings.en-US.wxl");
        for (number, line) in installer.lines().enumerate() {
            if shows_old_name(line) {
                found.push(format!(
                    "packaging/windows/strings.en-US.wxl:{}: {}",
                    number + 1,
                    line.trim()
                ));
            }
        }
        assert!(
            found.is_empty(),
            "old product name still shown:\n{}",
            found.join("\n")
        );
    }

    #[test]
    fn a_value_containing_the_following_text_is_placed_by_position() {
        let marked = format!(
            "{a} with {b}",
            a = FormatValue(&"x with y"),
            b = FormatValue(&"z"),
        );
        let localized = |source: &str| {
            (source == "{a} with {b}").then(|| "__ocs_fmt_1__ con __ocs_fmt_0__".to_string())
        };
        assert_eq!(
            translate_format_with("{a} with {b}", marked, localized),
            "z con x with y"
        );
    }

    #[test]
    fn tf_renders_each_value_with_its_own_format_spec() {
        // No catalog entry matches this English text, so it is returned as rendered.
        let text = crate::tf!("Spec check {:>6.2} | {:?} | {:>4}", 3.14159, "a b", 7);
        let expected = format!("Spec check {:>6.2} | {:?} | {:>4}", 3.14159, "a b", 7);
        assert_eq!(&*text, expected);
    }

    #[test]
    fn greek_language_setting_round_trips() {
        let loader = FluentLanguageLoader::new("opencadstudio", "en-US".parse().unwrap());
        load_language(&loader, Language::ElGr).expect("Greek Fluent resources must parse");
        assert_eq!(loader.get_attr("language", "greek"), "Ελληνικά");
        assert_eq!(serde_json::to_string(&Language::ElGr).unwrap(), "\"el-GR\"");
    }

    /// A2-022: `tf!` places each value by position, so every `{name}` capture of a
    /// template must be passed as `name = ...`. A capture left inline is recovered
    /// from the English text, which is the route the fix removes.
    #[test]
    fn tf_inline_captures_are_passed_as_arguments() {
        // The scanner is checked on examples first, so an empty walk cannot pass.
        assert_eq!(tf_call_problems(r#"tf!("a {b}")"#).1.len(), 1);
        assert!(tf_call_problems(r#"tf!("a {b}", b = b)"#).1.is_empty());
        assert_eq!(tf_call_problems(r#"tf!("{} {x}", a)"#).1.len(), 1);
        assert!(tf_call_problems(r#"tf!("{} {x:>w$}", a; x = x, w = w)"#)
            .1
            .is_empty());
        assert!(tf_call_problems(r#"tf!("{{x}} {n}", n = n)"#).1.is_empty());

        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut calls = 0;
        let mut problems = Vec::new();
        let mut pending = vec![root];
        while let Some(dir) = pending.pop() {
            for entry in std::fs::read_dir(&dir).expect("src is readable") {
                let path = entry.expect("src entry").path();
                if path.is_dir() {
                    pending.push(path);
                } else if path.extension().is_some_and(|ext| ext == "rs") {
                    let text = std::fs::read_to_string(&path).expect("source is UTF-8");
                    let (seen, found) = tf_call_problems(&text);
                    calls += seen;
                    problems.extend(
                        found
                            .into_iter()
                            .map(|p| format!("{}: {p}", path.display())),
                    );
                }
            }
        }
        assert!(calls > 0, "the walk found no tf! calls");
        assert!(
            problems.is_empty(),
            "{} tf! capture(s) not passed as arguments:\n{}",
            problems.len(),
            problems[..problems.len().min(30)].join("\n")
        );
    }

    /// Scans source text for tf! macro calls. Returns how many it saw and a description
    /// of each `{name}` capture that its call does not pass as `name = ...`.
    fn tf_call_problems(text: &str) -> (usize, Vec<String>) {
        let bytes = text.as_bytes();
        let (mut calls, mut problems) = (0, Vec::new());
        let mut from = 0;
        while let Some(offset) = text[from..].find("tf!(") {
            let at = from + offset;
            from = at + "tf!(".len();
            // `r#"tf!("` in a test string is not a call.
            if at > 0
                && matches!(bytes[at - 1], b'"' | b'_' | b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z')
            {
                continue;
            }
            calls += 1;
            let line = text[..at].matches('\n').count() + 1;
            let mut start = from;
            while bytes.get(start).is_some_and(u8::is_ascii_whitespace) {
                start += 1;
            }
            if bytes.get(start) != Some(&b'"') {
                problems.push(format!("line {line}: the template is not a string literal"));
                continue;
            }
            let (template, after) = string_literal(bytes, start);
            let args_end = call_end(bytes, after);
            let named: Vec<&str> = split_arguments(&text[after..args_end])
                .into_iter()
                .filter_map(named_argument)
                .collect();
            for name in capture_names(&template) {
                if !named.contains(&name.as_str()) {
                    problems.push(format!(
                        "line {line}: `{{{name}}}` is not passed as `{name} = ...`"
                    ));
                }
            }
        }
        (calls, problems)
    }

    /// The template text of the string literal at `start`, with escapes resolved to
    /// one character each (a `\u{..}` escape never leaves braces behind), and the
    /// index after its closing quote.
    fn string_literal(bytes: &[u8], start: usize) -> (String, usize) {
        let mut out = String::new();
        let mut i = start + 1;
        while i < bytes.len() && bytes[i] != b'"' {
            if bytes[i] != b'\\' {
                out.push(bytes[i] as char);
                i += 1;
                continue;
            }
            i += 1;
            match bytes.get(i).copied() {
                Some(b'u') => {
                    while i < bytes.len() && bytes[i] != b'}' {
                        i += 1;
                    }
                    out.push('u');
                }
                Some(b'\n' | b'\r') => {
                    while bytes.get(i).is_some_and(u8::is_ascii_whitespace) {
                        i += 1;
                    }
                    continue;
                }
                Some(c) => out.push(c as char),
                None => break,
            }
            i += 1;
        }
        (out, (i + 1).min(bytes.len()))
    }

    /// The index of the `)` that closes a call whose arguments start at `from`.
    fn call_end(bytes: &[u8], from: usize) -> usize {
        let mut depth = 0usize;
        let mut i = from;
        while i < bytes.len() {
            match bytes[i] {
                b'"' => {
                    i = string_literal(bytes, i).1;
                    continue;
                }
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' if depth == 0 => return i,
                b')' | b']' | b'}' => depth -= 1,
                _ => {}
            }
            i += 1;
        }
        bytes.len()
    }

    /// The arguments of a call, split at its top-level commas and semicolons.
    fn split_arguments(args: &str) -> Vec<&str> {
        let bytes = args.as_bytes();
        let (mut pieces, mut depth, mut start, mut i) = (Vec::new(), 0usize, 0usize, 0usize);
        while i < bytes.len() {
            match bytes[i] {
                b'"' => {
                    i = string_literal(bytes, i).1;
                    continue;
                }
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => depth = depth.saturating_sub(1),
                b',' | b';' if depth == 0 => {
                    pieces.push(&args[start..i]);
                    start = i + 1;
                }
                _ => {}
            }
            i += 1;
        }
        pieces.push(&args[start..]);
        pieces
    }

    /// The name of a `name = value` argument.
    fn named_argument(piece: &str) -> Option<&str> {
        let piece = piece.trim();
        let name_len = piece
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
            .count();
        let (name, rest) = piece.split_at(name_len);
        let rest = rest.trim_start();
        (is_identifier(name) && rest.starts_with('=') && !rest.starts_with("==")).then_some(name)
    }

    /// The names a template captures: `{name}` and `{name:spec}`, plus the `name$`
    /// width or precision references in a spec.
    fn capture_names(template: &str) -> Vec<String> {
        let bytes = template.as_bytes();
        let mut names = Vec::new();
        let mut i = 0;
        while i < bytes.len() {
            let doubled = bytes.get(i + 1).copied();
            if (bytes[i] == b'{' || bytes[i] == b'}') && doubled == Some(bytes[i]) {
                i += 2;
                continue;
            }
            if bytes[i] != b'{' {
                i += 1;
                continue;
            }
            let Some(close) = template[i..].find('}') else {
                break;
            };
            let inner = &template[i + 1..i + close];
            let (arg, spec) = inner.split_once(':').unwrap_or((inner, ""));
            if is_identifier(arg.trim()) {
                names.push(arg.trim().to_string());
            }
            for (at, _) in spec.match_indices('$') {
                let head = &spec[..at];
                let len = head
                    .bytes()
                    .rev()
                    .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
                    .count();
                let ident = &head[head.len() - len..];
                if is_identifier(ident) {
                    names.push(ident.to_string());
                }
            }
            i += close + 1;
        }
        names
    }

    fn is_identifier(text: &str) -> bool {
        !text.is_empty()
            && !text.as_bytes()[0].is_ascii_digit()
            && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    }
}
