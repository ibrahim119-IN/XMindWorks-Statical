//! Layer filter expressions of the Layer Properties Manager, in AutoCAD's
//! syntax (`NAME=="E-*"`, `(NAME=="E-*") AND FROZEN`, ...).
//!
//! Supported:
//! - `NAME`, `LINETYPE` compared with `==` / `!=`; the text may use the
//!   wildcards `*` (any run of characters) and `?` (one character).
//! - `COLOR` and `LINEWEIGHT` (millimetres) compared with `==` / `!=`.
//! - The state words `ON`, `OFF`, `FROZEN`, `THAWED`, `LOCKED`, `UNLOCKED`,
//!   `PLOT`, `NOPLOT`.
//! - `AND`, `OR`, `NOT` and parentheses.
//!
//! Anything else is an error that names what it could not read. The caller keeps
//! the expression text and reports it; it is never read as "match every layer".

use codec::tables::Layer;
use codec::types::Color;

/// A parsed filter expression.
#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Not(Box<Expr>),
    /// `FIELD == value` (`equal`) or `FIELD != value`.
    Compare {
        field: Field,
        equal: bool,
        value: String,
    },
    /// A state word, true when the layer has that state.
    State(State),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Name,
    Color,
    Linetype,
    Lineweight,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    On,
    Off,
    Frozen,
    Thawed,
    Locked,
    Unlocked,
    Plot,
    NoPlot,
}

/// Parses a filter expression. `Err` names the part that is not supported.
pub fn parse(expression: &str) -> Result<Expr, String> {
    let tokens = tokenize(expression)?;
    if tokens.is_empty() {
        return Err("the expression is empty".to_string());
    }
    let mut parser = Parser { tokens, at: 0 };
    let expr = parser.or_expr()?;
    if let Some(token) = parser.tokens.get(parser.at) {
        return Err(format!(
            "unexpected {} after the expression",
            token.describe()
        ));
    }
    Ok(expr)
}

/// The properties of one layer that a filter reads.
#[derive(Debug, Clone, PartialEq)]
pub struct LayerFacts<'a> {
    pub name: &'a str,
    /// The ACI index when the layer colour is an index (1..=255).
    pub color_index: Option<u8>,
    pub linetype: &'a str,
    /// The layer's line weight in millimetres, when it has one.
    pub lineweight_mm: Option<f64>,
    pub off: bool,
    pub frozen: bool,
    pub locked: bool,
    pub plot: bool,
}

impl<'a> LayerFacts<'a> {
    pub fn of(layer: &'a Layer) -> Self {
        Self {
            name: &layer.name,
            color_index: match layer.color {
                Color::Index(index) => Some(index),
                _ => None,
            },
            linetype: &layer.line_type,
            lineweight_mm: layer.line_weight.millimeters(),
            off: layer.flags.off,
            frozen: layer.flags.frozen,
            locked: layer.flags.locked,
            plot: layer.is_plottable,
        }
    }
}

/// Whether a layer with `facts` passes the filter.
pub fn matches(expr: &Expr, facts: &LayerFacts) -> bool {
    match expr {
        Expr::And(left, right) => matches(left, facts) && matches(right, facts),
        Expr::Or(left, right) => matches(left, facts) || matches(right, facts),
        Expr::Not(inner) => !matches(inner, facts),
        Expr::Compare {
            field,
            equal,
            value,
        } => {
            let same = match field {
                Field::Name => wildcard_matches(value, facts.name),
                Field::Linetype => wildcard_matches(value, facts.linetype),
                Field::Color => match (facts.color_index, value.parse::<u16>()) {
                    (Some(index), Ok(wanted)) => u16::from(index) == wanted,
                    _ => false,
                },
                Field::Lineweight => match (facts.lineweight_mm, value.parse::<f64>()) {
                    (Some(mm), Ok(wanted)) => (mm - wanted).abs() < 1e-9,
                    _ => false,
                },
            };
            same == *equal
        }
        Expr::State(state) => match state {
            State::On => !facts.off,
            State::Off => facts.off,
            State::Frozen => facts.frozen,
            State::Thawed => !facts.frozen,
            State::Locked => facts.locked,
            State::Unlocked => !facts.locked,
            State::Plot => facts.plot,
            State::NoPlot => !facts.plot,
        },
    }
}

/// Glob match ignoring case: `*` any run, `?` one character.
pub fn wildcard_matches(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.to_lowercase().chars().collect();
    let text: Vec<char> = text.to_lowercase().chars().collect();
    // Classic two-pointer glob with backtracking to the last `*`.
    let (mut p, mut t) = (0usize, 0usize);
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == text[t]) {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some((p, t));
            p += 1;
        } else if let Some((star_p, star_t)) = star {
            p = star_p + 1;
            t = star_t + 1;
            star = Some((star_p, star_t + 1));
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == '*' {
        p += 1;
    }
    p == pattern.len()
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Open,
    Close,
    Equal,
    NotEqual,
    /// A quoted string or a bare word, without its quotes.
    Word(String),
    And,
    Or,
    Not,
}

impl Token {
    fn describe(&self) -> String {
        match self {
            Token::Open => "\"(\"".to_string(),
            Token::Close => "\")\"".to_string(),
            Token::Equal => "\"==\"".to_string(),
            Token::NotEqual => "\"!=\"".to_string(),
            Token::Word(word) => format!("\"{word}\""),
            Token::And => "AND".to_string(),
            Token::Or => "OR".to_string(),
            Token::Not => "NOT".to_string(),
        }
    }
}

fn tokenize(input: &str) -> Result<Vec<Token>, String> {
    let chars: Vec<char> = input.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
        } else if c == '(' {
            tokens.push(Token::Open);
            i += 1;
        } else if c == ')' {
            tokens.push(Token::Close);
            i += 1;
        } else if c == '=' && chars.get(i + 1) == Some(&'=') {
            tokens.push(Token::Equal);
            i += 2;
        } else if c == '!' && chars.get(i + 1) == Some(&'=') {
            tokens.push(Token::NotEqual);
            i += 2;
        } else if c == '"' {
            let start = i + 1;
            let end = chars[start..]
                .iter()
                .position(|&ch| ch == '"')
                .map(|offset| start + offset)
                .ok_or_else(|| "a quoted text is not closed".to_string())?;
            tokens.push(Token::Word(chars[start..end].iter().collect()));
            i = end + 1;
        } else if is_word_char(c) {
            let start = i;
            while i < chars.len() && is_word_char(chars[i]) {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            tokens.push(match word.to_ascii_uppercase().as_str() {
                "AND" => Token::And,
                "OR" => Token::Or,
                "NOT" => Token::Not,
                _ => Token::Word(word),
            });
        } else {
            return Err(format!(
                "the character \"{c}\" is not part of a filter expression"
            ));
        }
    }
    Ok(tokens)
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '*' | '?' | '-' | '_' | '.' | '$' | '#' | '+')
}

struct Parser {
    tokens: Vec<Token>,
    at: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at)
    }

    fn next(&mut self) -> Option<Token> {
        let token = self.tokens.get(self.at).cloned();
        self.at += 1;
        token
    }

    fn or_expr(&mut self) -> Result<Expr, String> {
        let mut left = self.and_expr()?;
        while self.peek() == Some(&Token::Or) {
            self.at += 1;
            let right = self.and_expr()?;
            left = Expr::Or(Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn and_expr(&mut self) -> Result<Expr, String> {
        let mut left = self.not_expr()?;
        while self.peek() == Some(&Token::And) {
            self.at += 1;
            let right = self.not_expr()?;
            left = Expr::And(Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn not_expr(&mut self) -> Result<Expr, String> {
        if self.peek() == Some(&Token::Not) {
            self.at += 1;
            return Ok(Expr::Not(Box::new(self.not_expr()?)));
        }
        self.primary()
    }

    fn primary(&mut self) -> Result<Expr, String> {
        match self.next() {
            Some(Token::Open) => {
                let inner = self.or_expr()?;
                match self.next() {
                    Some(Token::Close) => Ok(inner),
                    _ => Err("a \"(\" is not closed".to_string()),
                }
            }
            Some(Token::Word(word)) => {
                let upper = word.to_ascii_uppercase();
                if let Some(field) = field_named(&upper) {
                    let equal = match self.next() {
                        Some(Token::Equal) => true,
                        Some(Token::NotEqual) => false,
                        _ => return Err(format!("{upper} needs == or != and a value")),
                    };
                    let value = match self.next() {
                        Some(Token::Word(value)) => value,
                        _ => return Err(format!("{upper} needs a value after == or !=")),
                    };
                    return Ok(Expr::Compare {
                        field,
                        equal,
                        value,
                    });
                }
                match state_named(&upper) {
                    Some(state) => Ok(Expr::State(state)),
                    None => Err(format!(
                        "\"{word}\" is not a layer property this filter reads"
                    )),
                }
            }
            Some(token) => Err(format!(
                "{} is where a condition was expected",
                token.describe()
            )),
            None => Err("the expression ends where a condition was expected".to_string()),
        }
    }
}

fn field_named(upper: &str) -> Option<Field> {
    match upper {
        "NAME" => Some(Field::Name),
        "COLOR" => Some(Field::Color),
        "LINETYPE" => Some(Field::Linetype),
        "LINEWEIGHT" => Some(Field::Lineweight),
        _ => None,
    }
}

fn state_named(upper: &str) -> Option<State> {
    match upper {
        "ON" => Some(State::On),
        "OFF" => Some(State::Off),
        "FROZEN" => Some(State::Frozen),
        "THAWED" => Some(State::Thawed),
        "LOCKED" => Some(State::Locked),
        "UNLOCKED" => Some(State::Unlocked),
        "PLOT" => Some(State::Plot),
        "NOPLOT" => Some(State::NoPlot),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matches(expr: &Expr, layer: &Layer) -> bool {
        super::matches(expr, &LayerFacts::of(layer))
    }

    fn layer(name: &str) -> Layer {
        Layer::new(name)
    }

    #[test]
    fn name_wildcards_match_ignoring_case() {
        assert!(wildcard_matches("E-*", "e-walls"));
        assert!(wildcard_matches("A?C", "abc"));
        assert!(!wildcard_matches("A?C", "abbc"));
        assert!(wildcard_matches("*", ""));
        assert!(!wildcard_matches("E-*", "ARCH"));
    }

    #[test]
    fn the_reference_expression_selects_the_e_layers() {
        let expr = parse("NAME==\"E-*\"").expect("parses");
        assert!(matches(&expr, &layer("E-WALLS")));
        assert!(!matches(&expr, &layer("ARCH")));
    }

    #[test]
    fn and_or_not_and_parentheses_combine_conditions() {
        let mut frozen = layer("E-OLD");
        frozen.freeze();
        let expr = parse("(NAME==\"E-*\") AND NOT FROZEN").expect("parses");
        assert!(!matches(&expr, &frozen));
        assert!(matches(&expr, &layer("E-NEW")));
        let either = parse("NAME==\"A*\" OR NAME==\"B*\"").expect("parses");
        assert!(matches(&either, &layer("b1")));
        assert!(!matches(&either, &layer("c1")));
    }

    #[test]
    fn state_words_read_the_layer_flags() {
        let mut off = layer("X");
        off.turn_off();
        off.lock();
        assert!(matches(&parse("OFF").unwrap(), &off));
        assert!(matches(&parse("LOCKED").unwrap(), &off));
        assert!(!matches(&parse("ON").unwrap(), &off));
        assert!(matches(&parse("THAWED").unwrap(), &off));
    }

    #[test]
    fn color_compares_the_aci_index() {
        let mut red = layer("R");
        red.color = Color::Index(1);
        assert!(matches(&parse("COLOR==1").unwrap(), &red));
        assert!(matches(&parse("COLOR!=2").unwrap(), &red));
    }

    #[test]
    fn an_expression_it_cannot_read_is_an_error_not_a_match() {
        let error = parse("NAME==\"E-*\" AND PLOTSTYLE==\"x\"").unwrap_err();
        assert!(error.contains("PLOTSTYLE"), "{error}");
        assert!(parse("NAME==").is_err());
        assert!(parse("(NAME==\"E\"").is_err());
        assert!(parse("").is_err());
    }
}
