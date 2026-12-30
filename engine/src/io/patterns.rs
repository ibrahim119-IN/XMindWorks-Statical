//! Hatch pattern catalogs: the built-in `assets/patterns/OpenCADStudio.pat` and the
//! custom `.pat` files that the hatch pattern search path holds.
//!
//! PAT line format:  `angle, x0, y0, dx, dy [, dash1, dash2, ...]`
//!   - `angle`      line direction in degrees
//!   - `x0, y0`     origin of the first line in the family
//!   - `dx, dy`     step vector to the next parallel line
//!   - `dash…`      positive = dash length, negative = gap length (omit = solid)
//!
//! The format is read strictly. A line that does not fit it is an error that names
//! the file and the line, so a custom file never loses a pattern without a word.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const PAT_SRC: &str = include_str!("../../assets/patterns/OpenCADStudio.pat");

// ── Public types ──────────────────────────────────────────────────────────

/// One line family inside a hatch pattern. All values are f64: the PAT decimals
/// are the geometry, and only the GPU upload narrows them.
#[derive(Clone, Debug)]
pub struct PatLineDef {
    /// Line direction in degrees.
    pub angle_deg: f64,
    /// Origin of the first line in the family.
    pub x0: f64,
    pub y0: f64,
    /// Step vector to the next parallel line.
    pub dx: f64,
    pub dy: f64,
    /// Dash/gap sequence (positive = dash, negative = gap, empty = solid).
    pub dashes: Vec<f64>,
}

/// One parsed hatch pattern.
#[derive(Clone, Debug)]
pub struct PatternDef {
    pub name: String,
    pub description: String,
    pub lines: Vec<PatLineDef>,
}

/// A line of `.pat` text that does not fit the format.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatParseError {
    /// 1-based line number in the text.
    pub line: usize,
    pub message: String,
}

/// A `.pat` file that could not be read or parsed, named by file and line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatFileError {
    /// The file's name, without its folder.
    pub file: String,
    /// The line in the file, when the parser found one.
    pub line: Option<usize>,
    pub message: String,
}

impl PatFileError {
    /// The message the command line shows: the file and line by name, then the problem.
    pub fn describe(&self) -> String {
        match self.line {
            Some(line) => format!("{}, line {line}: {}", self.file, self.message),
            None => format!("{}: {}", self.file, self.message),
        }
    }
}

// ── Static catalog ────────────────────────────────────────────────────────

static CATALOG: OnceLock<Vec<PatternDef>> = OnceLock::new();

/// All built-in patterns, in file order.
pub fn catalog() -> &'static [PatternDef] {
    CATALOG.get_or_init(|| parse_pat(PAT_SRC).expect("the built-in OpenCADStudio.pat is well formed"))
}

// ── Parser ────────────────────────────────────────────────────────────────

/// Parses `.pat` text. Every pattern returned has at least one line; a header
/// with no lines is an error at the header.
pub fn parse_pat(src: &str) -> Result<Vec<PatternDef>, PatParseError> {
    let mut result: Vec<PatternDef> = Vec::new();
    // The open pattern, with the line of its header for the no-lines error.
    let mut current: Option<(PatternDef, usize)> = None;

    for (index, raw) in src.lines().enumerate() {
        let line_no = index + 1;
        let line = raw.trim();

        // Skip blanks and comments.
        if line.is_empty() || line.starts_with(';') {
            continue;
        }

        if let Some(rest) = line.strip_prefix('*') {
            if let Some(done) = current.take() {
                push_finished(done, &mut result)?;
            }
            // Header: *NAME[,Description]
            let (name, description) = match rest.split_once(',') {
                Some((name, description)) => (name.trim(), description.trim()),
                None => (rest.trim(), ""),
            };
            if name.is_empty() {
                return Err(PatParseError {
                    line: line_no,
                    message: "a pattern header needs a name after the *".to_string(),
                });
            }
            current = Some((
                PatternDef {
                    name: name.to_string(),
                    description: description.to_string(),
                    lines: Vec::new(),
                },
                line_no,
            ));
            continue;
        }

        // Pattern line: angle, x0, y0, dx, dy [, d1, d2, ...]; `;` starts a comment.
        let data = line.split(';').next().unwrap_or("").trim();
        if data.is_empty() {
            continue;
        }
        let Some((pattern, _)) = current.as_mut() else {
            return Err(PatParseError {
                line: line_no,
                message: "a pattern line comes before any *NAME header".to_string(),
            });
        };
        let mut values: Vec<f64> = Vec::new();
        for part in data.split(',') {
            let text = part.trim();
            match text.parse::<f64>() {
                Ok(value) if value.is_finite() => values.push(value),
                _ => {
                    return Err(PatParseError {
                        line: line_no,
                        message: format!("\"{text}\" is not a number"),
                    })
                }
            }
        }
        if values.len() < 5 {
            return Err(PatParseError {
                line: line_no,
                message: "a pattern line needs an angle, x0, y0, dx and dy".to_string(),
            });
        }
        pattern.lines.push(PatLineDef {
            angle_deg: values[0],
            x0: values[1],
            y0: values[2],
            dx: values[3],
            dy: values[4],
            dashes: values[5..].to_vec(),
        });
    }

    if let Some(done) = current.take() {
        push_finished(done, &mut result)?;
    }
    Ok(result)
}

fn push_finished(
    (pattern, header_line): (PatternDef, usize),
    result: &mut Vec<PatternDef>,
) -> Result<(), PatParseError> {
    if pattern.lines.is_empty() {
        return Err(PatParseError {
            line: header_line,
            message: format!("pattern {} has no pattern lines", pattern.name),
        });
    }
    result.push(pattern);
    Ok(())
}

// ── Files ─────────────────────────────────────────────────────────────────

/// Reads and parses one `.pat` file. The error names the file, and the line when the
/// parser found one.
pub fn load_pat_file(path: &Path) -> Result<Vec<PatternDef>, PatFileError> {
    let file = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    let bytes = std::fs::read(path).map_err(|error| PatFileError {
        file: file.clone(),
        line: None,
        message: format!("cannot be read ({error})"),
    })?;
    let text = String::from_utf8_lossy(&bytes);
    parse_pat(&text).map_err(|error| PatFileError {
        file,
        line: Some(error.line),
        message: error.message,
    })
}

/// The `.pat` files in `folder`, sorted by name. A folder that does not exist holds none.
pub fn pat_files_in(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| {
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("pat"))
                && path.is_file()
        })
        .collect();
    files.sort();
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_catalog_parses_strictly() {
        let patterns = catalog();
        assert!(patterns.iter().any(|pattern| pattern.name == "ANSI31"));
        assert!(patterns.iter().all(|pattern| !pattern.lines.is_empty()));
    }

    #[test]
    fn decimals_are_kept_as_f64() {
        let patterns = parse_pat("*GRID,Grid\n0, 0.25,0.5, 0,7.125\n90,0,0,0,7.125,2.5,-1.25\n")
            .expect("well formed");
        let lines = &patterns[0].lines;
        assert_eq!(lines[0].x0, 0.25);
        assert_eq!(lines[0].y0, 0.5);
        assert_eq!(lines[0].dy, 7.125);
        assert_eq!(lines[1].dashes, vec![2.5, -1.25]);
    }

    #[test]
    fn a_bad_value_names_its_line() {
        let error = parse_pat("*BAD\n0,0,0,1,1\n45, 0, 0, x, 2\n").unwrap_err();
        assert_eq!(error.line, 3);
        assert!(error.message.contains("\"x\""), "{}", error.message);
    }

    #[test]
    fn a_short_line_and_a_headerless_line_are_errors() {
        assert_eq!(parse_pat("*A\n0,0,0,1\n").unwrap_err().line, 2);
        assert_eq!(parse_pat("0,0,0,1,1\n").unwrap_err().line, 1);
    }

    #[test]
    fn a_header_with_no_lines_is_an_error_at_its_header() {
        let error = parse_pat("*ONE\n0,0,0,1,1\n*EMPTY,nothing\n").unwrap_err();
        assert_eq!(error.line, 3);
        assert!(error.message.contains("EMPTY"));
    }

    #[test]
    fn the_file_error_names_the_file_and_line() {
        let folder = std::env::temp_dir().join(format!("h5-pat-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("scratch folder");
        let path = folder.join("BROKEN.pat");
        std::fs::write(&path, "*BROKEN\n0,0,0,1,1\n45,0,0,oops,1\n").expect("write");
        let error = load_pat_file(&path).unwrap_err();
        assert_eq!(error.file, "BROKEN.pat");
        assert_eq!(error.line, Some(3));
        assert!(error.describe().starts_with("BROKEN.pat, line 3: "));
        let _ = std::fs::remove_dir_all(&folder);
    }
}
