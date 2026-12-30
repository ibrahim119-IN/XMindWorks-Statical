//! UI typefaces: IBM Plex Sans for interface text and IBM Plex Mono for
//! interface monospace. The files are IBM's unmodified OFL 1.1 releases; the
//! licence ships beside them as `assets/fonts/ui/OFL.txt`.
//!
//! Drawing-entity text (SHX, LFF and TrueType styles) is not touched here. It
//! is laid out by `scene::text` through `sysfont` and `ttf_glyph`, which keep
//! their own font databases and never see the faces registered below.

use iced::Font;

/// Family name of the UI sans-serif face, as the shipped files declare it.
pub const UI_SANS_FAMILY: &str = "IBM Plex Sans";
/// Family name of the UI monospace face, as the shipped files declare it.
pub const UI_MONO_FAMILY: &str = "IBM Plex Mono";

/// Regular IBM Plex Sans: the font of every widget that does not set one.
pub const UI_SANS: Font = Font::new(UI_SANS_FAMILY);
/// IBM Plex Mono: aligned columns and field codes in UI panels.
pub const UI_MONO: Font = Font::new(UI_MONO_FAMILY);

pub static IBM_PLEX_SANS_REGULAR: &[u8] =
    include_bytes!("../../assets/fonts/ui/IBMPlexSans-Regular.ttf");
pub static IBM_PLEX_SANS_MEDIUM: &[u8] =
    include_bytes!("../../assets/fonts/ui/IBMPlexSans-Medium.ttf");
pub static IBM_PLEX_SANS_SEMIBOLD: &[u8] =
    include_bytes!("../../assets/fonts/ui/IBMPlexSans-SemiBold.ttf");
pub static IBM_PLEX_SANS_BOLD: &[u8] = include_bytes!("../../assets/fonts/ui/IBMPlexSans-Bold.ttf");
pub static IBM_PLEX_MONO_REGULAR: &[u8] =
    include_bytes!("../../assets/fonts/ui/IBMPlexMono-Regular.ttf");
pub static IBM_PLEX_MONO_MEDIUM: &[u8] =
    include_bytes!("../../assets/fonts/ui/IBMPlexMono-Medium.ttf");

/// Points iced's generic families at the UI faces.
///
/// Widgets that ask for `Font::DEFAULT` (sans-serif, which is also what canvas
/// text uses when no font is set) or `Font::MONOSPACE` otherwise get the
/// platform's own mapping (Segoe UI and Consolas on Windows). Setting
/// `default_font` alone does not change those requests.
pub fn use_ui_families(db: &mut fontdb::Database) {
    db.set_sans_serif_family(UI_SANS_FAMILY);
    db.set_monospace_family(UI_MONO_FAMILY);
}

/// Applies [`use_ui_families`] to iced's global font system. Call before the
/// application runs, after the font bytes are registered in the builder.
pub fn install() {
    let mut fonts = iced::advanced::graphics::text::font_system()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    use_ui_families(fonts.raw().db_mut());
}

#[cfg(test)]
mod tests {
    use super::*;
    use fontdb::{Family, Query, Stretch, Style, Weight};
    use std::sync::Arc;

    /// Each shipped face with the family and weight its file declares.
    fn faces() -> [(&'static str, &'static [u8], &'static str, u16); 6] {
        [
            (
                "IBMPlexSans-Regular.ttf",
                IBM_PLEX_SANS_REGULAR,
                UI_SANS_FAMILY,
                400,
            ),
            (
                "IBMPlexSans-Medium.ttf",
                IBM_PLEX_SANS_MEDIUM,
                UI_SANS_FAMILY,
                500,
            ),
            (
                "IBMPlexSans-SemiBold.ttf",
                IBM_PLEX_SANS_SEMIBOLD,
                UI_SANS_FAMILY,
                600,
            ),
            (
                "IBMPlexSans-Bold.ttf",
                IBM_PLEX_SANS_BOLD,
                UI_SANS_FAMILY,
                700,
            ),
            (
                "IBMPlexMono-Regular.ttf",
                IBM_PLEX_MONO_REGULAR,
                UI_MONO_FAMILY,
                400,
            ),
            (
                "IBMPlexMono-Medium.ttf",
                IBM_PLEX_MONO_MEDIUM,
                UI_MONO_FAMILY,
                500,
            ),
        ]
    }

    /// A font database holding exactly the six UI faces, loaded the way the
    /// application registers them.
    fn ui_database() -> fontdb::Database {
        let mut db = fontdb::Database::new();
        for (file, bytes, _, _) in faces() {
            let ids = db.load_font_source(fontdb::Source::Binary(Arc::new(bytes)));
            assert_eq!(ids.len(), 1, "{file} holds one face");
        }
        db
    }

    fn query_face(db: &fontdb::Database, family: Family<'_>, weight: Weight) -> (String, u16) {
        let id = db
            .query(&Query {
                families: &[family],
                weight,
                stretch: Stretch::Normal,
                style: Style::Normal,
            })
            .unwrap_or_else(|| panic!("no face for {family:?} at {weight:?}"));
        let info = db.face(id).expect("queried face exists");
        (info.families[0].0.clone(), info.weight.0)
    }

    #[test]
    fn ui_faces_parse_and_declare_their_family_and_weight() {
        for (file, bytes, family, weight) in faces() {
            ttf_parser::Face::parse(bytes, 0).unwrap_or_else(|e| panic!("{file}: {e}"));

            let mut db = fontdb::Database::new();
            let ids = db.load_font_source(fontdb::Source::Binary(Arc::new(bytes)));
            let info = db.face(ids[0]).expect("face");
            assert_eq!(info.families[0].0, family, "{file} family");
            assert_eq!(info.weight.0, weight, "{file} weight");
            assert_eq!(info.style, Style::Normal, "{file} is upright");
        }
    }

    #[test]
    fn ui_font_constants_name_the_shipped_families() {
        assert_eq!(UI_SANS.family, iced::font::Family::Name("IBM Plex Sans"));
        assert_eq!(UI_MONO.family, iced::font::Family::Name("IBM Plex Mono"));

        let db = ui_database();
        let (sans, _) = query_face(&db, Family::Name(UI_SANS_FAMILY), Weight::NORMAL);
        let (mono, _) = query_face(&db, Family::Name(UI_MONO_FAMILY), Weight::NORMAL);
        assert_eq!(sans, UI_SANS_FAMILY);
        assert_eq!(mono, UI_MONO_FAMILY);
    }

    #[test]
    fn ui_sans_serves_each_weight_the_interface_asks_for() {
        let db = ui_database();
        for requested in [
            Weight::NORMAL,
            Weight::MEDIUM,
            Weight::SEMIBOLD,
            Weight::BOLD,
        ] {
            let (family, weight) = query_face(&db, Family::Name(UI_SANS_FAMILY), requested);
            assert_eq!(family, UI_SANS_FAMILY);
            assert_eq!(weight, requested.0, "IBM Plex Sans {requested:?}");
        }
    }

    #[test]
    fn generic_families_resolve_to_ui_faces_once_installed() {
        let mut db = ui_database();
        use_ui_families(&mut db);

        let (sans, _) = query_face(&db, Family::SansSerif, Weight::NORMAL);
        assert_eq!(sans, UI_SANS_FAMILY, "Font::DEFAULT and canvas text");

        let (bold, weight) = query_face(&db, Family::SansSerif, Weight::BOLD);
        assert_eq!(
            (bold.as_str(), weight),
            (UI_SANS_FAMILY, 700),
            "bold Font::DEFAULT"
        );

        let (mono, _) = query_face(&db, Family::Monospace, Weight::NORMAL);
        assert_eq!(mono, UI_MONO_FAMILY, "Font::MONOSPACE");
    }

    #[test]
    fn ofl_licence_ships_beside_the_ui_fonts() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/fonts/ui");
        let licence =
            std::fs::read_to_string(dir.join("OFL.txt")).expect("OFL.txt next to the fonts");
        assert!(licence.contains("SIL OPEN FONT LICENSE Version 1.1"));
        assert!(licence.contains("Reserved Font Name \"Plex\""));
        for (file, ..) in faces() {
            assert!(dir.join(file).is_file(), "{file} is next to OFL.txt");
        }
    }
}
