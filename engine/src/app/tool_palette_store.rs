//! Tool palettes: named palettes of tools (block, hatch and command tools),
//! kept in the user profile as one JSON file of our own.
//!
//! File `tool_palettes.json` in the OpenCADStudio config folder:
//!
//! ```json
//! {
//!   "format": "tyrex-tool-palettes",
//!   "version": 1,
//!   "palettes": [
//!     {
//!       "name": "Common",
//!       "tools": [
//!         { "name": "ANSI31", "description": "", "kind": "hatch",
//!           "pattern": "ANSI31", "scale": 1.0, "angle": 0.0, "layer": "" },
//!         { "name": "Line", "description": "", "kind": "command", "command": "LINE" },
//!         { "name": "Door", "description": "", "kind": "block", "block": "DOOR",
//!           "source": "", "scale": [1.0, 1.0, 1.0], "rotation": 0.0, "layer": "" }
//!       ]
//!     }
//!   ]
//! }
//! ```
//!
//! Angles and rotations are in degrees. A block's `source` is the drawing file
//! it comes from, `""` for the drawing it is used in. A `layer` of `""` is the
//! current layer. An unreadable file is reported and the default palette is
//! used; unknown keys are ignored.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The `format` value every tool palette file carries.
pub const FORMAT: &str = "tyrex-tool-palettes";
/// The file version this build writes and reads.
pub const VERSION: u32 = 1;
/// The file name in the OpenCADStudio config folder.
pub const FILE_NAME: &str = "tool_palettes.json";

fn unit_scale() -> [f64; 3] {
    [1.0; 3]
}

fn unit() -> f64 {
    1.0
}

/// What a tool does when it is clicked.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ToolKind {
    /// Insert a block with a stored scale, rotation and layer.
    Block {
        block: String,
        #[serde(default)]
        source: String,
        #[serde(default = "unit_scale")]
        scale: [f64; 3],
        #[serde(default)]
        rotation: f64,
        #[serde(default)]
        layer: String,
    },
    /// Start HATCH with a stored pattern, scale, angle and layer.
    Hatch {
        pattern: String,
        #[serde(default = "unit")]
        scale: f64,
        #[serde(default)]
        angle: f64,
        #[serde(default)]
        layer: String,
    },
    /// Run any command string.
    Command { command: String },
}

/// One tool of a palette.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tool {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(flatten)]
    pub kind: ToolKind,
}

/// A named palette of tools.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolPalette {
    pub name: String,
    #[serde(default)]
    pub tools: Vec<Tool>,
}

#[derive(Serialize, Deserialize)]
struct FileDoc {
    format: String,
    version: u32,
    palettes: Vec<ToolPalette>,
}

/// The palettes a new profile starts with: hatch and command tools only, so
/// the palette works in any drawing.
pub fn default_palettes() -> Vec<ToolPalette> {
    let hatch = |pattern: &str| Tool {
        name: pattern.to_string(),
        description: format!("Hatch with the {pattern} pattern"),
        kind: ToolKind::Hatch {
            pattern: pattern.to_string(),
            scale: 1.0,
            angle: 0.0,
            layer: String::new(),
        },
    };
    let command = |name: &str, command: &str| Tool {
        name: name.to_string(),
        description: format!("Start the {command} command"),
        kind: ToolKind::Command {
            command: command.to_string(),
        },
    };
    vec![ToolPalette {
        name: "Common".to_string(),
        tools: vec![
            hatch("ANSI31"),
            hatch("ANSI37"),
            hatch("SOLID"),
            command("Line", "LINE"),
            command("Circle", "CIRCLE"),
            command("Rectangle", "RECTANG"),
        ],
    }]
}

/// The file the palettes live in, in the user's OpenCADStudio config folder.
pub fn profile_path() -> Option<PathBuf> {
    crate::config::config_dir().map(|dir| dir.join(FILE_NAME))
}

/// The palettes at startup: the profile file's palettes, or the defaults. The
/// file is returned as the place to save to, or `None` when it could not be
/// read (so a broken file is not replaced); its error is returned too.
pub fn startup() -> (Vec<ToolPalette>, Option<PathBuf>, Option<String>) {
    let Some(path) = profile_path() else {
        return (
            default_palettes(),
            None,
            Some("The profile folder is not available: tool palettes are not saved.".to_string()),
        );
    };
    match load(&path) {
        Ok(palettes) => (palettes, Some(path), None),
        Err(error) => (default_palettes(), None, Some(error)),
    }
}

/// Read the palettes at `path`. A missing file gives the default palettes; a
/// file of another format or an unreadable one is an error.
pub fn load(path: &Path) -> Result<Vec<ToolPalette>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(default_palettes()),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let doc: FileDoc =
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    if doc.format != FORMAT {
        return Err(format!("{}: not a tool palette file", path.display()));
    }
    if doc.version > VERSION {
        return Err(format!(
            "{}: written by a newer version (file version {})",
            path.display(),
            doc.version
        ));
    }
    Ok(doc.palettes)
}

/// Write `palettes` to `path`, replacing the file in one step.
pub fn save(path: &Path, palettes: &[ToolPalette]) -> Result<(), String> {
    let doc = FileDoc {
        format: FORMAT.to_string(),
        version: VERSION,
        palettes: palettes.to_vec(),
    };
    let text = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let temp = path.with_extension("json.tmp");
    std::fs::write(&temp, text).map_err(|e| format!("{}: {e}", temp.display()))?;
    std::fs::rename(&temp, path).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tyrex-tp-store-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join(FILE_NAME)
    }

    #[test]
    fn missing_file_gives_the_default_palette() {
        let path = scratch("missing");
        let palettes = load(&path).expect("missing file is not an error");
        assert_eq!(palettes, default_palettes());
        assert!(palettes[0]
            .tools
            .iter()
            .any(|t| matches!(t.kind, ToolKind::Hatch { .. })));
        assert!(palettes[0]
            .tools
            .iter()
            .any(|t| matches!(&t.kind, ToolKind::Command { command } if command == "LINE")));
    }

    #[test]
    fn palettes_round_trip_through_the_file() {
        let path = scratch("round-trip");
        let palettes = vec![ToolPalette {
            name: "Doors".to_string(),
            tools: vec![
                Tool {
                    name: "Door".to_string(),
                    description: "Single door".to_string(),
                    kind: ToolKind::Block {
                        block: "DOOR".to_string(),
                        source: "L:\\lib\\doors.dwg".to_string(),
                        scale: [2.0, 2.0, 1.0],
                        rotation: 90.0,
                        layer: "A-DOOR".to_string(),
                    },
                },
                Tool {
                    name: "Brick".to_string(),
                    description: String::new(),
                    kind: ToolKind::Hatch {
                        pattern: "ANSI31".to_string(),
                        scale: 0.5,
                        angle: 45.0,
                        layer: "A-HATCH".to_string(),
                    },
                },
                Tool {
                    name: "Circle".to_string(),
                    description: String::new(),
                    kind: ToolKind::Command {
                        command: "CIRCLE".to_string(),
                    },
                },
            ],
        }];
        save(&path, &palettes).expect("save");
        assert_eq!(load(&path).expect("load"), palettes);
    }

    #[test]
    fn a_file_of_another_format_is_refused() {
        let path = scratch("format");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, r#"{"format":"other","version":1,"palettes":[]}"#).unwrap();
        let error = load(&path).expect_err("another format is refused");
        assert!(error.contains("not a tool palette file"), "{error}");
    }

    #[test]
    fn a_newer_file_version_is_refused() {
        let path = scratch("newer");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            format!(
                r#"{{"format":"{FORMAT}","version":{},"palettes":[]}}"#,
                VERSION + 1
            ),
        )
        .unwrap();
        assert!(load(&path)
            .expect_err("newer version")
            .contains("newer version"));
    }

    #[test]
    fn optional_fields_take_their_defaults() {
        let path = scratch("defaults");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            format!(
                r#"{{"format":"{FORMAT}","version":1,"palettes":[{{"name":"P","tools":[
                {{"name":"B","kind":"block","block":"BLK"}},
                {{"name":"H","kind":"hatch","pattern":"ANSI31"}}]}}]}}"#
            ),
        )
        .unwrap();
        let palettes = load(&path).expect("load");
        let tools = &palettes[0].tools;
        assert_eq!(
            tools[0].kind,
            ToolKind::Block {
                block: "BLK".to_string(),
                source: String::new(),
                scale: [1.0; 3],
                rotation: 0.0,
                layer: String::new(),
            }
        );
        assert_eq!(
            tools[1].kind,
            ToolKind::Hatch {
                pattern: "ANSI31".to_string(),
                scale: 1.0,
                angle: 0.0,
                layer: String::new(),
            }
        );
    }
}
