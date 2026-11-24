//! S-expression reader/writer for KiCad files.
//!
//! KiCad `.kicad_pcb` files are S-expressions. We parse them into a tree so the
//! rest of the crate can inspect and surgically edit nodes without reformatting
//! the whole file.

use crate::error::{Error, Result};

/// Marks an atom that was quoted in the source (or must be written quoted).
/// U+0001 is not a legal character in a KiCad symbol, so it cannot collide.
const QUOTED: char = '\u{1}';

#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Atom(String),
    List(Vec<Node>),
}

impl Node {
    /// First child list whose head atom equals `key`.
    pub fn find(&self, key: &str) -> Option<&Node> {
        self.find_all(key).into_iter().next()
    }

    /// All child lists whose head atom equals `key`.
    pub fn find_all(&self, key: &str) -> Vec<&Node> {
        match self {
            Node::List(items) => items.iter().filter(|n| n.head() == Some(key)).collect(),
            Node::Atom(_) => Vec::new(),
        }
    }

    /// All child lists whose head atom equals `key`, mutably.
    pub fn find_all_mut(&mut self, key: &str) -> Vec<&mut Node> {
        match self {
            Node::List(items) => items
                .iter_mut()
                .filter(|n| n.head() == Some(key))
                .collect(),
            Node::Atom(_) => Vec::new(),
        }
    }

    /// Mutable variant of [`Node::find`].
    pub fn find_mut(&mut self, key: &str) -> Option<&mut Node> {
        match self {
            Node::List(items) => items.iter_mut().find(|n| n.head() == Some(key)),
            Node::Atom(_) => None,
        }
    }

    /// The head atom of a list, if any.
    pub fn head(&self) -> Option<&str> {
        match self {
            Node::List(items) => items.first().and_then(Node::atom),
            Node::Atom(_) => None,
        }
    }

    /// This node as an atom string.
    pub fn atom(&self) -> Option<&str> {
        match self {
            Node::Atom(s) => Some(s.strip_prefix(QUOTED).unwrap_or(s)),
            Node::List(_) => None,
        }
    }

    /// An atom that must be written as a quoted string (a property value, for
    /// example: `27` is a number token and KiCad expects a string there).
    pub fn quoted(text: &str) -> Self {
        Node::Atom(format!("{QUOTED}{text}"))
    }

    /// Children after the head atom.
    pub fn args(&self) -> &[Node] {
        match self {
            Node::List(items) if !items.is_empty() => &items[1..],
            _ => &[],
        }
    }

    /// Text of the atom argument at `idx` (after the head).
    pub fn arg_atom(&self, idx: usize) -> Option<&str> {
        self.args().get(idx).and_then(Node::atom)
    }

    /// Parse the atom argument at `idx` as `f64`.
    pub fn arg_f64(&self, idx: usize) -> Option<f64> {
        self.arg_atom(idx).and_then(|s| s.parse().ok())
    }

    /// Parse the atom argument at `idx` as `i64`.
    pub fn arg_i64(&self, idx: usize) -> Option<i64> {
        self.arg_atom(idx).and_then(|s| s.parse().ok())
    }
}

/// Parse every top-level form in `input`.
pub fn parse(input: &str) -> Result<Vec<Node>> {
    let mut p = Parser {
        bytes: input.as_bytes(),
        pos: 0,
    };
    let mut forms = Vec::new();
    p.skip_trivia();
    while !p.eof() {
        forms.push(p.parse_node()?);
        p.skip_trivia();
    }
    Ok(forms)
}

/// Parse exactly one top-level form, erroring if there are none or more than one.
pub fn parse_one(input: &str) -> Result<Node> {
    let mut forms = parse(input)?;
    match forms.len() {
        1 => Ok(forms.remove(0)),
        0 => Err(Error::msg("expected one S-expression, found none")),
        n => Err(Error::msg(format!(
            "expected one S-expression, found {n}"
        ))),
    }
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn eof(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_trivia(&mut self) {
        while let Some(b) = self.peek() {
            if b.is_ascii_whitespace() {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn parse_node(&mut self) -> Result<Node> {
        self.skip_trivia();
        match self.peek() {
            Some(b'(') => self.parse_list(),
            Some(b'"') => self.parse_quoted(),
            Some(b')') => Err(Error::msg(format!(
                "unexpected `)` at byte {}",
                self.pos
            ))),
            Some(_) => self.parse_atom(),
            None => Err(Error::msg(format!(
                "unexpected end of input at byte {}",
                self.pos
            ))),
        }
    }

    fn parse_list(&mut self) -> Result<Node> {
        let open = self.pos;
        self.pos += 1; // consume '('
        let mut items = Vec::new();
        loop {
            self.skip_trivia();
            match self.peek() {
                None => {
                    return Err(Error::msg(format!(
                        "unterminated list opened at byte {open}"
                    )))
                }
                Some(b')') => {
                    self.pos += 1;
                    return Ok(Node::List(items));
                }
                Some(_) => items.push(self.parse_node()?),
            }
        }
    }

    fn parse_quoted(&mut self) -> Result<Node> {
        let open = self.pos;
        self.pos += 1; // consume '"'
        let mut out = String::new();
        loop {
            match self.peek() {
                None => {
                    return Err(Error::msg(format!(
                        "unterminated string opened at byte {open}"
                    )))
                }
                Some(b'"') => {
                    self.pos += 1;
                    return Ok(Node::Atom(format!("{QUOTED}{out}")));
                }
                Some(b'\\') => {
                    self.pos += 1;
                    match self.peek() {
                        Some(b'n') => out.push('\n'),
                        Some(b'r') => out.push('\r'),
                        Some(b't') => out.push('\t'),
                        Some(b'"') => out.push('"'),
                        Some(b'\\') => out.push('\\'),
                        Some(other) => {
                            out.push('\\');
                            out.push(other as char);
                        }
                        None => {
                            return Err(Error::msg(format!(
                                "unterminated escape at byte {}",
                                self.pos
                            )))
                        }
                    }
                    self.pos += 1;
                }
                Some(_) => {
                    out.push(self.parse_next_char()?);
                }
            }
        }
    }

    /// Decode exactly one UTF-8 character from the current position.
    ///
    /// Validating `&bytes[pos..]` instead is quadratic: every character of a
    /// quoted string would re-check the entire remaining file.
    fn parse_next_char(&mut self) -> Result<char> {
        let first = self.bytes[self.pos];
        let len = match first {
            0x00..=0x7f => 1,
            0b1100_0000..=0b1101_1111 => 2,
            0b1110_0000..=0b1110_1111 => 3,
            0b1111_0000..=0b1111_0111 => 4,
            _ => return Err(Error::msg(format!("invalid UTF-8 leading byte at {}", self.pos))),
        };
        let end = self.pos + len;
        if end > self.bytes.len() {
            return Err(Error::msg(format!("truncated UTF-8 at byte {}", self.pos)));
        }
        let chunk = std::str::from_utf8(&self.bytes[self.pos..end])
            .map_err(|e| Error::msg(format!("invalid UTF-8: {e}")))?;
        let ch = chunk
            .chars()
            .next()
            .ok_or_else(|| Error::msg("unexpected end of string"))?;
        self.pos = end;
        Ok(ch)
    }

    fn parse_atom(&mut self) -> Result<Node> {
        let start = self.pos;
        while let Some(b) = self.peek() {
            if b.is_ascii_whitespace() || b == b'(' || b == b')' || b == b'"' {
                break;
            }
            self.pos += 1;
        }
        let text = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|e| Error::msg(format!("invalid UTF-8: {e}")))?;
        Ok(Node::Atom(text.to_string()))
    }
}

/// Serialize forms back to text, one form per line.
pub fn to_string(forms: &[Node]) -> String {
    let mut out = String::new();
    for form in forms {
        write_node(&mut out, form);
        out.push('\n');
    }
    out
}

fn needs_quotes(atom: &str) -> bool {
    atom.is_empty()
        || atom
            .chars()
            .any(|c| c.is_whitespace() || c == '(' || c == ')' || c == '"')
}

fn write_atom(out: &mut String, atom: &str) {
    if needs_quotes(atom) {
        write_quoted(out, atom);
    } else {
        out.push_str(atom);
    }
}

fn write_quoted(out: &mut String, text: &str) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            other => out.push(other),
        }
    }
    out.push('"');
}

fn write_node(out: &mut String, node: &Node) {
    match node {
        Node::Atom(s) => {
            if let Some(text) = s.strip_prefix(QUOTED) {
                write_quoted(out, text);
            } else {
                write_atom(out, s);
            }
        }
        Node::List(items) => {
            out.push('(');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(' ');
                }
                write_node(out, item);
            }
            out.push(')');
        }
    }
}
