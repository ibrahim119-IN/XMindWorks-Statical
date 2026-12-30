//! The SHX font library bundled into the executable from `assets/fonts/shx/`.
//! `build.rs` generates the tables: `SHX_FONTS` holds each distinct font once,
//! `SHX_NAMES` maps every library file name to its font.

include!(concat!(env!("OUT_DIR"), "/shx_bundle.rs"));
