//! TSX → JS transpiler for the TSX plugin track (self-written, no
//! oxc/swc dependency: the plugin-source subset is small, and a
//! hand-written span-edit transpiler keeps the binary and the
//! supply chain lean — same precedent as the hand-written tar and
//! YAML subsets elsewhere in this codebase).
//!
//! Output runs inside a CommonJS-ish wrapper with scope:
//! `__h(type, props, ...children)`, `__Fragment`, `__require(spec)`,
//! `__exports`, `module` (module.exports aliases __exports).
//!
//! Transforms (everything else passes through verbatim for QuickJS,
//! which handles ES2020: async/await, class, private fields,
//! `?.`/`??`, spread, templates, destructuring):
//! - JSX elements/fragments → `__h(...)`; capitalized/member tags are
//!   identifier expressions, lowercase tags are strings (host
//!   degrades them with a hint); HTML entities in text/attrs decoded;
//!   JSX whitespace rules (newline segments trimmed + collapsed).
//! - TS type stripping: interface/type alias/import type/export
//!   type/declare deleted; var/param/return/class-field annotations,
//!   generic parameter lists, call generics (`useState<Task[]>([])`),
//!   `as`/`satisfies` casts, non-null `!`, optional params,
//!   parameter-property and member modifiers, `implements` clauses.
//! - import/export → `__require`/`__exports`; only relative
//!   `./`/`../` and bare `"obnote"`/`"react"` specifiers allowed.
//!
//! Unsupported (readable error with line/col): enum, namespace,
//! decorators, `accessor`, angle-bracket type assertions, bare/URL
//! imports. Known limits: JSX/types inside template-literal
//! `${...}` are transpiled recursively; a fully adjacent
//! `a<b>(c)` is parsed as a generic call (same as TS), so write
//! comparisons with spaces (`a < b > (c)`); class fields and
//! variable declarations rely on semicolons or simple ASI heuristics.
//!
//! Line numbers are preserved: deleted spans keep their newlines and
//! replacements are padded to the original newline count, so runtime
//! stack traces point at the right source line.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranspileError {
    pub message: String,
    pub line: usize,
    pub col: usize,
}

impl fmt::Display for TranspileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{} {}", self.line, self.col, self.message)
    }
}

impl std::error::Error for TranspileError {}

pub fn transpile(source: &str, _filename: &str) -> Result<String, TranspileError> {
    let mut walker = Walker::new(source);
    walker.run()?;
    Ok(apply_edits(source, walker.edits))
}

fn line_col(source: &str, offset: usize) -> (usize, usize) {
    let mut line = 1usize;
    let mut col = 1usize;
    for ch in source[..offset.min(source.len())].chars() {
        if ch == '\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
    }
    (line, col)
}

fn err_at(source: &str, offset: usize, message: impl Into<String>) -> TranspileError {
    let (line, col) = line_col(source, offset);
    TranspileError {
        message: message.into(),
        line,
        col,
    }
}

// ---------------------------------------------------------------------------
// Lexer (on-demand; JSX regions are consumed by the JSX parser, never
// lexed as code, so apostrophes/braces in JSX text cannot break it)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TokKind {
    Ident,
    Number,
    Str,
    Template,
    Regex,
    Punct,
    Eof,
}

#[derive(Debug, Clone, Copy)]
struct Tok {
    kind: TokKind,
    start: usize,
    end: usize,
}

impl Tok {
    fn text<'a>(&self, source: &'a str) -> &'a str {
        &source[self.start..self.end]
    }
}

#[derive(Clone)]
struct Lexer<'a> {
    source: &'a str,
    pos: usize,
}

impl<'a> Lexer<'a> {
    fn new(source: &'a str) -> Self {
        Lexer { source, pos: 0 }
    }

    fn skip_trivia(&mut self) {
        let bytes = self.source.as_bytes();
        loop {
            while self.pos < bytes.len() && bytes[self.pos].is_ascii_whitespace() {
                self.pos += 1;
            }
            if self.source[self.pos..].starts_with("//") {
                while self.pos < bytes.len() && bytes[self.pos] != b'\n' {
                    self.pos += 1;
                }
                continue;
            }
            if self.source[self.pos..].starts_with("/*") {
                match self.source[self.pos + 2..].find("*/") {
                    Some(idx) => self.pos += 2 + idx + 2,
                    None => self.pos = bytes.len(),
                }
                continue;
            }
            break;
        }
    }

    /// Lex one token. `regex_allowed` decides `/` meaning from the
    /// previous significant token (standard heuristic).
    fn next_token(&mut self, regex_allowed: bool) -> Tok {
        self.skip_trivia();
        let start = self.pos;
        let rest = &self.source[start..];
        if rest.is_empty() {
            return Tok {
                kind: TokKind::Eof,
                start,
                end: start,
            };
        }
        let ch = rest.chars().next().unwrap();
        // Identifiers (incl. #private and unicode letters).
        if ch.is_alphabetic() || ch == '_' || ch == '$' || ch == '#' {
            let mut end = start + ch.len_utf8();
            if ch == '#' && !rest[1..].starts_with(|c: char| c.is_alphabetic() || c == '_') {
                // Lone '#': punctuator (shebang handled by caller).
                self.pos = end;
                return Tok {
                    kind: TokKind::Punct,
                    start,
                    end,
                };
            }
            while end < self.source.len() {
                let c = self.source[end..].chars().next().unwrap();
                if c.is_alphanumeric() || c == '_' || c == '$' {
                    end += c.len_utf8();
                } else {
                    break;
                }
            }
            self.pos = end;
            return Tok {
                kind: TokKind::Ident,
                start,
                end,
            };
        }
        // Numbers (loose: digits, hex/oct/bin, separators, exponent).
        if ch.is_ascii_digit() || (ch == '.' && rest[1..].starts_with(|c: char| c.is_ascii_digit()))
        {
            let mut end = start;
            while end < self.source.len() {
                let c = self.source.as_bytes()[end] as char;
                if c.is_ascii_alphanumeric() || c == '.' || c == '_' {
                    // Stop `1.toString` style member access: a dot
                    // followed by a letter ends the number.
                    if c == '.'
                        && self.source[end + 1..]
                            .starts_with(|n: char| n.is_alphabetic() || n == '_')
                    {
                        break;
                    }
                    end += 1;
                } else if (c == '+' || c == '-')
                    && end > start
                    && matches!(self.source.as_bytes()[end - 1], b'e' | b'E')
                {
                    end += 1;
                } else {
                    break;
                }
            }
            self.pos = end;
            return Tok {
                kind: TokKind::Number,
                start,
                end,
            };
        }
        // Strings.
        if ch == '"' || ch == '\'' {
            let mut end = start + 1;
            while end < self.source.len() {
                let c = self.source.as_bytes()[end];
                if c == b'\\' {
                    end += 2;
                    continue;
                }
                end += 1;
                if c == ch as u8 || c == b'\n' {
                    break;
                }
            }
            let end = end.min(self.source.len());
            self.pos = end;
            return Tok {
                kind: TokKind::Str,
                start,
                end,
            };
        }
        // Template literal (raw span; ${} handled by the walker).
        if ch == '`' {
            let end = scan_template(self.source, start);
            self.pos = end;
            return Tok {
                kind: TokKind::Template,
                start,
                end,
            };
        }
        // Regex literal vs division.
        if ch == '/' && regex_allowed && !rest.starts_with("/=") {
            if let Some(end) = scan_regex(self.source, start) {
                self.pos = end;
                return Tok {
                    kind: TokKind::Regex,
                    start,
                    end,
                };
            }
        }
        // Punctuators, longest first. `<`/`>` are always single so
        // generic angle parsing never sees `>>` merged tokens; the
        // original source spans are copied verbatim on output, so
        // `a >> b` still round-trips.
        const PUNCTS: &[&str] = &[
            "===", "!==", "...", "?.", "??", "=>", "==", "!=", "<=", ">=", "&&", "||", "++", "--",
            "+=", "-=", "*=", "/=", "%=", "**=", "**", "&=", "|=", "^=", "&&=", "||=", "??=",
        ];
        for punct in PUNCTS {
            if rest.starts_with(punct) {
                // `a?.5:3` is a ternary, not optional chaining.
                if *punct == "?." && rest[2..].starts_with(|c: char| c.is_ascii_digit()) {
                    continue;
                }
                self.pos = start + punct.len();
                return Tok {
                    kind: TokKind::Punct,
                    start,
                    end: self.pos,
                };
            }
        }
        self.pos = start + ch.len_utf8();
        Tok {
            kind: TokKind::Punct,
            start,
            end: self.pos,
        }
    }
}

/// End offset (exclusive) of a template literal starting at `start`.
fn scan_template(source: &str, start: usize) -> usize {
    let bytes = source.as_bytes();
    let mut i = start + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'`' => return i + 1,
            b'$' if i + 1 < bytes.len() && bytes[i + 1] == b'{' => {
                i = scan_balanced(source, i + 1).unwrap_or(bytes.len());
            }
            _ => i += 1,
        }
    }
    bytes.len()
}

/// Given offset of `{`, return offset just past the matching `}`,
/// respecting strings/templates/comments/regex-ish slashes.
fn scan_balanced(source: &str, open: usize) -> Option<usize> {
    let mut lexer = Lexer { source, pos: open };
    let mut depth = 0i32;
    let mut prev_expr_end = false;
    let mut prev_punct = "";
    loop {
        let tok = lexer.next_token(!prev_expr_end);
        match tok.kind {
            TokKind::Eof => return None,
            TokKind::Punct => {
                let text = tok.text(source);
                match text {
                    "{" | "(" | "[" => {
                        depth += 1;
                        prev_expr_end = false;
                    }
                    "}" | ")" | "]" => {
                        depth -= 1;
                        if depth == 0 {
                            return Some(tok.end);
                        }
                        prev_expr_end = true;
                    }
                    // JSX element as a unit: lexing through it would
                    // read `</Tag>`'s slash as a regex start and
                    // swallow everything up to the next `/`.
                    "<" if !prev_expr_end || matches!(prev_punct, ";" | "{" | "}") => {
                        let next = source[tok.end..].chars().next();
                        if next
                            .map(|c| c.is_alphabetic() || c == '_' || c == '$' || c == '>')
                            .unwrap_or(false)
                        {
                            if let Ok((_, end)) = parse_jsx(source, tok.start) {
                                lexer.pos = end;
                                prev_expr_end = true;
                                prev_punct = "";
                                continue;
                            }
                        }
                        prev_expr_end = false;
                    }
                    _ => prev_expr_end = false,
                }
                prev_punct = text;
            }
            TokKind::Ident => {
                prev_expr_end = !NON_EXPR_END_IDENTS.contains(&tok.text(source));
                prev_punct = "";
            }
            TokKind::Number | TokKind::Str | TokKind::Template | TokKind::Regex => {
                prev_expr_end = true;
                prev_punct = "";
            }
        }
    }
}

fn scan_regex(source: &str, start: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    let mut i = start + 1;
    let mut in_class = false;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'[' => {
                in_class = true;
                i += 1;
            }
            b']' => {
                in_class = false;
                i += 1;
            }
            b'/' if !in_class => {
                i += 1;
                while i < bytes.len() && (bytes[i] as char).is_alphabetic() {
                    i += 1;
                }
                return Some(i);
            }
            b'\n' => return None,
            _ => i += 1,
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Edits
// ---------------------------------------------------------------------------

struct Edit {
    start: usize,
    end: usize,
    text: String,
}

fn apply_edits(source: &str, mut edits: Vec<Edit>) -> String {
    edits.sort_by_key(|e| (e.start, e.end));
    let mut out = String::with_capacity(source.len());
    let mut cursor = 0usize;
    for edit in edits {
        // A deletion may contain earlier smaller edits (e.g.
        // deleting an abstract method signature whose modifiers
        // were already deleted): extend it from the cursor.
        let start = if edit.start < cursor && edit.text.is_empty() {
            cursor
        } else {
            edit.start
        };
        if start < cursor || start > edit.end {
            continue;
        }
        if start == edit.end && edit.text.is_empty() {
            continue;
        }
        out.push_str(&source[cursor..start]);
        // Preserve line count of the replaced span.
        let original_newlines = source[start..edit.end].matches('\n').count();
        let replacement_newlines = edit.text.matches('\n').count();
        out.push_str(&edit.text);
        for _ in replacement_newlines..original_newlines {
            out.push('\n');
        }
        cursor = edit.end;
    }
    out.push_str(&source[cursor..]);
    out
}

// ---------------------------------------------------------------------------
// Type-expression parser (token level, loose but bounded)
// ---------------------------------------------------------------------------

fn collect_tokens(source: &str, from: usize, max: usize) -> Vec<Tok> {
    let mut lexer = Lexer { source, pos: from };
    let mut out = Vec::new();
    for _ in 0..max {
        let tok = lexer.next_token(false);
        if tok.kind == TokKind::Eof {
            break;
        }
        out.push(tok);
    }
    out
}

fn tok_is(source: &str, toks: &[Tok], i: usize, text: &str) -> bool {
    toks.get(i).map(|t| t.text(source) == text).unwrap_or(false)
}

/// Consume a balanced bracket group starting at toks[i] (one of
/// `{[(`); returns index just past the matching close.
fn consume_balanced(source: &str, toks: &[Tok], mut i: usize) -> Option<usize> {
    let mut depth = 0i32;
    while i < toks.len() {
        match toks[i].text(source) {
            "{" | "[" | "(" => depth += 1,
            "}" | "]" | ")" => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
                if depth < 0 {
                    return None;
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Consume `<...>` starting at toks[i] == "<"; returns index past `>`.
fn consume_angle(source: &str, toks: &[Tok], mut i: usize) -> Option<usize> {
    if !tok_is(source, toks, i, "<") {
        return None;
    }
    let mut angle = 0i32;
    let mut other = 0i32;
    while i < toks.len() {
        match toks[i].text(source) {
            "{" | "[" | "(" => other += 1,
            "}" | "]" | ")" => {
                other -= 1;
                if other < 0 {
                    return None;
                }
            }
            "<" if other == 0 => angle += 1,
            ">" if other == 0 => {
                angle -= 1;
                if angle == 0 {
                    return Some(i + 1);
                }
            }
            ";" if other == 0 && angle <= 1 => return None,
            _ => {}
        }
        i += 1;
    }
    None
}

/// Parse a TS type expression in toks starting at i; returns the
/// index just past it, or None if toks[i] cannot start a type.
fn parse_type(source: &str, toks: &[Tok], mut i: usize) -> Option<usize> {
    // Leading union/intersection bars: `: | "a" | "b"`.
    while tok_is(source, toks, i, "|") || tok_is(source, toks, i, "&") {
        i += 1;
    }
    // Prefix operators.
    loop {
        match toks.get(i).map(|t| t.text(source)) {
            Some("readonly") | Some("keyof") | Some("unique") => i += 1,
            Some("typeof") => {
                i += 1;
                // typeof import("x").Y / typeof value
                i = parse_type_primary(source, toks, i)?;
                return parse_type_tail(source, toks, i);
            }
            Some("infer") => {
                i += 1;
                if toks.get(i).map(|t| t.kind) == Some(TokKind::Ident) {
                    i += 1;
                }
                return parse_type_tail(source, toks, i);
            }
            _ => break,
        }
    }
    i = parse_type_primary(source, toks, i)?;
    parse_type_tail(source, toks, i)
}

fn parse_type_primary(source: &str, toks: &[Tok], mut i: usize) -> Option<usize> {
    let tok = toks.get(i)?;
    match tok.kind {
        TokKind::Ident => {
            let name = tok.text(source);
            if name == "new" {
                // Constructor type: new (args) => T
                i += 1;
                if tok_is(source, toks, i, "<") {
                    i = consume_angle(source, toks, i)?;
                }
                if tok_is(source, toks, i, "(") {
                    i = consume_balanced(source, toks, i)?;
                }
                if tok_is(source, toks, i, "=>") {
                    return parse_type(source, toks, i + 1);
                }
                return Some(i);
            }
            i += 1;
            // Qualified name a.b.c
            while tok_is(source, toks, i, ".")
                && toks.get(i + 1).map(|t| t.kind) == Some(TokKind::Ident)
            {
                i += 2;
            }
            // Generic arguments.
            if tok_is(source, toks, i, "<") {
                if let Some(end) = consume_angle(source, toks, i) {
                    i = end;
                }
            }
            // import("x") type
            if name == "import" && tok_is(source, toks, i, "(") {
                i = consume_balanced(source, toks, i)?;
                while tok_is(source, toks, i, ".")
                    && toks.get(i + 1).map(|t| t.kind) == Some(TokKind::Ident)
                {
                    i += 2;
                }
                if tok_is(source, toks, i, "<") {
                    if let Some(end) = consume_angle(source, toks, i) {
                        i = end;
                    }
                }
            }
            Some(i)
        }
        TokKind::Str | TokKind::Number => Some(i + 1),
        TokKind::Template => Some(i + 1),
        TokKind::Punct => match tok.text(source) {
            "{" | "[" => consume_balanced(source, toks, i),
            "(" => {
                let end = consume_balanced(source, toks, i)?;
                if tok_is(source, toks, end, "=>") {
                    parse_type(source, toks, end + 1)
                } else {
                    Some(end)
                }
            }
            "-" => {
                if toks.get(i + 1).map(|t| t.kind) == Some(TokKind::Number) {
                    Some(i + 2)
                } else {
                    None
                }
            }
            _ => None,
        },
        _ => None,
    }
}

fn parse_type_tail(source: &str, toks: &[Tok], mut i: usize) -> Option<usize> {
    loop {
        // Postfix array / indexed access: T[] / T[K]
        if tok_is(source, toks, i, "[") {
            i = consume_balanced(source, toks, i)?;
            continue;
        }
        // Conditional type: T extends U ? X : Y
        if tok_is(source, toks, i, "extends") {
            let after = parse_type(source, toks, i + 1)?;
            if tok_is(source, toks, after, "?") {
                let then_end = parse_type(source, toks, after + 1)?;
                if tok_is(source, toks, then_end, ":") {
                    return parse_type(source, toks, then_end + 1);
                }
            }
            return Some(after);
        }
        // Union / intersection.
        if tok_is(source, toks, i, "|") || tok_is(source, toks, i, "&") {
            i = parse_type(source, toks, i + 1)?;
            continue;
        }
        return Some(i);
    }
}

/// End offset of the type expression starting at byte `from`.
fn type_end_at(source: &str, from: usize) -> Option<usize> {
    let toks = collect_tokens(source, from, 600);
    let end = parse_type(source, &toks, 0)?;
    if end == 0 {
        return None;
    }
    Some(toks[end - 1].end)
}

// ---------------------------------------------------------------------------
// JSX parser → __h(...) call
// ---------------------------------------------------------------------------

fn json_quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn decode_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(idx) = rest.find('&') {
        out.push_str(&rest[..idx]);
        let tail = &rest[idx..];
        let Some(semi) = tail.find(';').filter(|&s| s <= 12) else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let entity = &tail[1..semi];
        let decoded = match entity {
            "amp" => Some("&".to_string()),
            "lt" => Some("<".to_string()),
            "gt" => Some(">".to_string()),
            "quot" => Some("\"".to_string()),
            "apos" => Some("'".to_string()),
            "nbsp" => Some("\u{00a0}".to_string()),
            _ => {
                let code =
                    if let Some(hex) = entity.strip_prefix("#x").or(entity.strip_prefix("#X")) {
                        u32::from_str_radix(hex, 16).ok()
                    } else if let Some(dec) = entity.strip_prefix('#') {
                        dec.parse::<u32>().ok()
                    } else {
                        None
                    };
                code.and_then(char::from_u32).map(|c| c.to_string())
            }
        };
        match decoded {
            Some(text) => {
                out.push_str(&text);
                rest = &tail[semi + 1..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// JSX text whitespace: segments containing newlines are trimmed per
/// line and joined with single spaces; same-line text is kept.
fn normalize_jsx_text(raw: &str) -> Option<String> {
    if !raw.contains('\n') {
        if raw.is_empty() {
            return None;
        }
        return Some(decode_entities(raw));
    }
    let parts: Vec<&str> = raw
        .lines()
        .map(|line| line.trim())
        .filter(|line| !line.is_empty())
        .collect();
    if parts.is_empty() {
        return None;
    }
    Some(decode_entities(&parts.join(" ")))
}

fn is_comment_only(text: &str) -> bool {
    let mut rest = text.trim();
    loop {
        if rest.is_empty() {
            return true;
        }
        if let Some(stripped) = rest.strip_prefix("/*") {
            match stripped.find("*/") {
                Some(idx) => rest = stripped[idx + 2..].trim(),
                None => return false,
            }
        } else if let Some(stripped) = rest.strip_prefix("//") {
            match stripped.find('\n') {
                Some(idx) => rest = stripped[idx + 1..].trim(),
                None => return true,
            }
        } else {
            return false;
        }
    }
}

struct JsxParser<'a> {
    source: &'a str,
    pos: usize,
}

impl<'a> JsxParser<'a> {
    fn error(&self, offset: usize, message: impl Into<String>) -> TranspileError {
        err_at(self.source, offset, message)
    }

    fn skip_ws(&mut self) {
        while self.pos < self.source.len() && self.source.as_bytes()[self.pos].is_ascii_whitespace()
        {
            self.pos += 1;
        }
    }

    fn peek_char(&self) -> Option<char> {
        self.source[self.pos..].chars().next()
    }

    fn parse_name(&mut self) -> Option<String> {
        let start = self.pos;
        let mut chars = self.source[start..].chars();
        let first = chars.next()?;
        if !(first.is_alphabetic() || first == '_' || first == '$') {
            return None;
        }
        self.pos += first.len_utf8();
        while self.pos < self.source.len() {
            let ch = self.source[self.pos..].chars().next().unwrap();
            if ch.is_alphanumeric() || matches!(ch, '_' | '$' | '-' | '.' | ':') {
                self.pos += ch.len_utf8();
            } else {
                break;
            }
        }
        Some(self.source[start..self.pos].to_string())
    }

    /// `{expr}` container → transpiled expression (None if empty or
    /// comment-only).
    fn parse_expr_container(&mut self) -> Result<Option<String>, TranspileError> {
        let open = self.pos;
        let end = scan_balanced(self.source, open)
            .ok_or_else(|| self.error(open, "JSX 表达式容器未闭合"))?;
        let inner = &self.source[open + 1..end - 1];
        self.pos = end;
        if is_comment_only(inner) {
            return Ok(None);
        }
        let transpiled = transpile(inner, "jsx-expr").map_err(|mut e| {
            let (base_line, _) = line_col(self.source, open + 1);
            e.line += base_line - 1;
            e
        })?;
        Ok(Some(transpiled.trim().to_string()))
    }

    fn parse_element(&mut self) -> Result<String, TranspileError> {
        let start = self.pos;
        // Caller guarantees '<' + adjacent name or '>'.
        self.pos += 1;
        if self.peek_char() == Some('>') {
            self.pos += 1;
            let children = self.parse_children(None, start)?;
            return Ok(format!("__h(__Fragment, null{})", join_children(&children)));
        }
        let tag = self
            .parse_name()
            .ok_or_else(|| self.error(start, "JSX 标签名不合法"))?;
        // Attributes.
        enum Segment {
            Object(Vec<(String, String)>),
            Spread(String),
        }
        let mut segments: Vec<Segment> = Vec::new();
        let self_closing;
        loop {
            self.skip_ws();
            if self.source[self.pos..].starts_with("/>") {
                self.pos += 2;
                self_closing = true;
                break;
            }
            if self.peek_char() == Some('>') {
                self.pos += 1;
                self_closing = false;
                break;
            }
            if self.pos >= self.source.len() {
                return Err(self.error(start, format!("JSX 标签 <{tag}> 未闭合")));
            }
            if self.peek_char() == Some('{') {
                let expr = self
                    .parse_expr_container()?
                    .ok_or_else(|| self.error(self.pos, "JSX spread 属性不能为空"))?;
                let spread = expr
                    .strip_prefix("...")
                    .ok_or_else(|| self.error(start, "JSX 属性容器只支持 {...spread}"))?
                    .trim()
                    .to_string();
                segments.push(Segment::Spread(spread));
                continue;
            }
            let attr_start = self.pos;
            let name = self
                .parse_name()
                .ok_or_else(|| self.error(attr_start, "JSX 属性名不合法"))?;
            self.skip_ws();
            let value = if self.peek_char() == Some('=') {
                self.pos += 1;
                self.skip_ws();
                match self.peek_char() {
                    Some('"') | Some('\'') => {
                        let quote = self.peek_char().unwrap();
                        self.pos += 1;
                        let value_start = self.pos;
                        while self.pos < self.source.len()
                            && self.source[self.pos..].chars().next() != Some(quote)
                        {
                            self.pos += self.source[self.pos..].chars().next().unwrap().len_utf8();
                        }
                        let raw = &self.source[value_start..self.pos];
                        if self.peek_char() == Some(quote) {
                            self.pos += 1;
                        }
                        json_quote(&decode_entities(raw))
                    }
                    Some('{') => self
                        .parse_expr_container()?
                        .ok_or_else(|| self.error(attr_start, "JSX 属性表达式不能为空"))?,
                    _ => return Err(self.error(self.pos, "JSX 属性值不合法")),
                }
            } else {
                "true".to_string()
            };
            match segments.last_mut() {
                Some(Segment::Object(attrs)) => attrs.push((name, value)),
                _ => segments.push(Segment::Object(vec![(name, value)])),
            }
        }
        let props = if segments.is_empty() {
            "null".to_string()
        } else if segments.len() == 1 {
            match &segments[0] {
                Segment::Object(attrs) => format!("{{{}}}", format_attrs(attrs)),
                Segment::Spread(expr) => format!("Object.assign({{}}, {expr})"),
            }
        } else {
            let parts: Vec<String> = segments
                .iter()
                .map(|segment| match segment {
                    Segment::Object(attrs) => format!("{{{}}}", format_attrs(attrs)),
                    Segment::Spread(expr) => expr.clone(),
                })
                .collect();
            format!("Object.assign({{}}, {})", parts.join(", "))
        };
        let tag_expr = if tag
            .chars()
            .next()
            .map(|c| c.is_uppercase() || c == '_' || c == '$')
            .unwrap_or(false)
            || tag.contains('.')
        {
            tag.clone()
        } else {
            json_quote(&tag)
        };
        if self_closing {
            return Ok(format!("__h({tag_expr}, {props})"));
        }
        let children = self.parse_children(Some(&tag), start)?;
        Ok(format!(
            "__h({tag_expr}, {props}{})",
            join_children(&children)
        ))
    }

    fn parse_children(
        &mut self,
        tag: Option<&str>,
        element_start: usize,
    ) -> Result<Vec<String>, TranspileError> {
        let mut children = Vec::new();
        loop {
            if self.pos >= self.source.len() {
                let name = tag.unwrap_or("");
                return Err(self.error(
                    element_start,
                    format!("JSX 标签 <{name}> 未闭合（缺少 </{name}>）"),
                ));
            }
            if self.source[self.pos..].starts_with("</") {
                self.pos += 2;
                if tag.is_none() {
                    if self.peek_char() == Some('>') {
                        self.pos += 1;
                        return Ok(children);
                    }
                    return Err(self.error(self.pos, "JSX fragment 闭合标签应为 </>"));
                }
                let close = self.parse_name().unwrap_or_default();
                self.skip_ws();
                if self.peek_char() == Some('>') {
                    self.pos += 1;
                } else {
                    return Err(self.error(self.pos, "JSX 闭合标签不合法"));
                }
                if Some(close.as_str()) != tag {
                    return Err(self.error(
                        element_start,
                        format!("JSX 闭合标签不匹配：<{}> 对 </{close}>", tag.unwrap_or("")),
                    ));
                }
                return Ok(children);
            }
            match self.peek_char() {
                Some('<') => {
                    let next = self.source[self.pos + 1..].chars().next();
                    if next
                        .map(|c| c.is_alphabetic() || c == '_' || c == '$' || c == '>')
                        .unwrap_or(false)
                    {
                        children.push(self.parse_element()?);
                    } else {
                        return Err(
                            self.error(self.pos, "JSX 子内容中的 < 不合法（文本请用 &lt;）")
                        );
                    }
                }
                Some('{') => {
                    if let Some(expr) = self.parse_expr_container()? {
                        if expr.starts_with("...") {
                            return Err(self.error(self.pos, "JSX 子内容不支持 {...spread}"));
                        }
                        children.push(expr);
                    }
                }
                _ => {
                    let text_start = self.pos;
                    while self.pos < self.source.len() {
                        let ch = self.source[self.pos..].chars().next().unwrap();
                        if ch == '<' || ch == '{' {
                            break;
                        }
                        self.pos += ch.len_utf8();
                    }
                    if let Some(text) = normalize_jsx_text(&self.source[text_start..self.pos]) {
                        children.push(json_quote(&text));
                    }
                }
            }
        }
    }
}

fn format_attrs(attrs: &[(String, String)]) -> String {
    attrs
        .iter()
        .map(|(name, value)| {
            let key = if name
                .chars()
                .all(|c| c.is_alphanumeric() || c == '_' || c == '$')
                && !name
                    .chars()
                    .next()
                    .map(|c| c.is_ascii_digit())
                    .unwrap_or(false)
            {
                name.clone()
            } else {
                json_quote(name)
            };
            format!("{key}: {value}")
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn join_children(children: &[String]) -> String {
    if children.is_empty() {
        String::new()
    } else {
        format!(", {}", children.join(", "))
    }
}

/// Parse a JSX element at byte `start` (the `<`); returns the
/// generated `__h(...)` code and the offset just past the element.
fn parse_jsx(source: &str, start: usize) -> Result<(String, usize), TranspileError> {
    let mut parser = JsxParser { source, pos: start };
    let code = parser.parse_element()?;
    Ok((code, parser.pos))
}

// ---------------------------------------------------------------------------
// Walker: linear scan + targeted consumption, recording span edits
// ---------------------------------------------------------------------------

const NON_EXPR_END_IDENTS: &[&str] = &[
    "return",
    "typeof",
    "void",
    "delete",
    "in",
    "of",
    "instanceof",
    "new",
    "case",
    "throw",
    "yield",
    "await",
    "else",
    "do",
    "extends",
    "implements",
];

struct Walker<'a> {
    source: &'a str,
    lexer: Lexer<'a>,
    peeked: Option<Tok>,
    prev: Option<Tok>,
    prev_jsx_value: bool,
    edits: Vec<Edit>,
    brace_depth: i32,
    temp_counter: usize,
}

impl<'a> Walker<'a> {
    fn new(source: &'a str) -> Self {
        let mut walker = Walker {
            source,
            lexer: Lexer::new(source),
            peeked: None,
            prev: None,
            prev_jsx_value: false,
            edits: Vec::new(),
            brace_depth: 0,
            temp_counter: 0,
        };
        // Shebang.
        if source.starts_with("#!") {
            if let Some(nl) = source.find('\n') {
                walker.lexer.pos = nl;
            }
        }
        walker
    }

    fn text(&self, tok: Tok) -> &'a str {
        tok.text(self.source)
    }

    fn prev_expr_end(&self) -> bool {
        if self.prev_jsx_value {
            return true;
        }
        match self.prev {
            None => false,
            Some(tok) => match tok.kind {
                TokKind::Number | TokKind::Str | TokKind::Template | TokKind::Regex => true,
                TokKind::Ident => !NON_EXPR_END_IDENTS.contains(&self.text(tok)),
                TokKind::Punct => matches!(self.text(tok), ")" | "]" | "}" | "++" | "--"),
                TokKind::Eof => false,
            },
        }
    }

    fn peek(&mut self) -> Tok {
        if let Some(tok) = self.peeked {
            return tok;
        }
        let regex_allowed = !self.prev_expr_end();
        let tok = self.lexer.next_token(regex_allowed);
        self.peeked = Some(tok);
        tok
    }

    fn bump(&mut self) -> Tok {
        let tok = self.peek();
        self.peeked = None;
        self.prev = Some(tok);
        self.prev_jsx_value = false;
        tok
    }

    fn at_punct(&mut self, text: &str) -> bool {
        let tok = self.peek();
        tok.kind == TokKind::Punct && self.text(tok) == text
    }

    fn at_ident(&mut self, text: &str) -> bool {
        let tok = self.peek();
        tok.kind == TokKind::Ident && self.text(tok) == text
    }

    fn eat_punct(&mut self, text: &str) -> Option<Tok> {
        if self.at_punct(text) {
            Some(self.bump())
        } else {
            None
        }
    }

    /// Token after the peeked token (lookahead, no consumption).
    fn peek_second(&mut self) -> Tok {
        let first = self.peek();
        let mut lexer = self.lexer.clone();
        let regex_allowed = !matches!(
            first.kind,
            TokKind::Ident | TokKind::Number | TokKind::Str | TokKind::Template | TokKind::Regex
        ) && !(first.kind == TokKind::Punct
            && matches!(self.text(first), ")" | "]" | "}"));
        lexer.next_token(regex_allowed)
    }

    fn delete(&mut self, start: usize, end: usize) {
        if start < end {
            self.edits.push(Edit {
                start,
                end,
                text: String::new(),
            });
        }
    }

    fn replace(&mut self, start: usize, end: usize, text: String) {
        self.edits.push(Edit { start, end, text });
    }

    fn insert_at(&mut self, offset: usize, text: String) {
        self.edits.push(Edit {
            start: offset,
            end: offset,
            text,
        });
    }

    /// Jump the lexer to `end` without lexing the skipped span.
    /// Lexing through a JSX element (or a deleted type span) reads
    /// `</Tag>`'s slash as a regex start and swallows following
    /// code up to the next `/` — the root cause of "second JSX
    /// element / nested-ternary branch not transpiled".
    fn skip_to(&mut self, end: usize) {
        self.peeked = None;
        if end > self.lexer.pos {
            self.lexer.pos = end;
        }
        // Reconstruct `prev` as the last significant token of the
        // skipped span: statement-position and expression-end
        // checks read it (e.g. `import type ...;` followed by an
        // interface needs prev == `;`).
        let bytes = self.source.as_bytes();
        let mut i = end.min(bytes.len());
        while i > 0 && bytes[i - 1].is_ascii_whitespace() {
            i -= 1;
        }
        if i == 0 {
            return;
        }
        let last = self.source[..i].chars().next_back().unwrap();
        if last.is_alphanumeric() || last == '_' || last == '$' {
            let mut start = i - last.len_utf8();
            while start > 0 {
                let ch = self.source[..start].chars().next_back().unwrap();
                if ch.is_alphanumeric() || ch == '_' || ch == '$' {
                    start -= ch.len_utf8();
                } else {
                    break;
                }
            }
            self.prev = Some(Tok {
                kind: TokKind::Ident,
                start,
                end: i,
            });
        } else {
            self.prev = Some(Tok {
                kind: TokKind::Punct,
                start: i - last.len_utf8(),
                end: i,
            });
        }
        self.prev_jsx_value = false;
    }

    fn error(&self, offset: usize, message: impl Into<String>) -> TranspileError {
        err_at(self.source, offset, message)
    }

    fn statement_position(&self) -> bool {
        match self.prev {
            None => true,
            Some(tok) => tok.kind == TokKind::Punct && matches!(self.text(tok), ";" | "{" | "}"),
        }
    }

    /// Matching close token for the bracket at `open`, skipping JSX
    /// elements as units. Returns (close token, offset past it).
    fn scan_matching(&self, open: Tok) -> Option<(Tok, usize)> {
        let mut lexer = Lexer {
            source: self.source,
            pos: open.start,
        };
        let mut depth = 0i32;
        let mut prev_expr_end = false;
        let mut prev_punct = "";
        loop {
            let tok = lexer.next_token(!prev_expr_end);
            match tok.kind {
                TokKind::Eof => return None,
                TokKind::Punct => {
                    let text = tok.text(self.source);
                    match text {
                        "{" | "(" | "[" => {
                            depth += 1;
                            prev_expr_end = false;
                        }
                        "}" | ")" | "]" => {
                            depth -= 1;
                            if depth == 0 {
                                return Some((tok, tok.end));
                            }
                            prev_expr_end = true;
                        }
                        "<" if !prev_expr_end || matches!(prev_punct, ";" | "{" | "}") => {
                            // Possible JSX: skip the whole element.
                            let next = self.source[tok.end..].chars().next();
                            if next
                                .map(|c| c.is_alphabetic() || c == '_' || c == '$' || c == '>')
                                .unwrap_or(false)
                            {
                                if let Ok((_, end)) = parse_jsx(self.source, tok.start) {
                                    lexer.pos = end;
                                    prev_expr_end = true;
                                    prev_punct = "";
                                    continue;
                                }
                            }
                            prev_expr_end = false;
                        }
                        _ => prev_expr_end = false,
                    }
                    prev_punct = text;
                }
                TokKind::Ident => {
                    prev_expr_end = !NON_EXPR_END_IDENTS.contains(&tok.text(self.source));
                    prev_punct = "";
                }
                _ => {
                    prev_expr_end = true;
                    prev_punct = "";
                }
            }
        }
    }

    fn run(&mut self) -> Result<(), TranspileError> {
        loop {
            let tok = self.peek();
            if tok.kind == TokKind::Eof {
                return Ok(());
            }
            self.step()?;
        }
    }

    /// Walk until a stop punctuator at relative depth 0 (not
    /// consumed) or EOF. `asi_idents` stops before a newline-led
    /// keyword when the previous token can end an expression.
    /// The segment end is pre-scanned (JSX-aware) so units that
    /// step() consumes whole (params, functions, classes) cannot
    /// disturb depth accounting.
    fn walk_until(&mut self, stops: &[&str], asi_idents: &[&str]) -> Result<(), TranspileError> {
        let end = self.scan_segment_end(stops, asi_idents);
        loop {
            let tok = self.peek();
            if tok.kind == TokKind::Eof || tok.start >= end {
                return Ok(());
            }
            self.step()?;
        }
    }

    fn scan_segment_end(&mut self, stops: &[&str], asi_idents: &[&str]) -> usize {
        let start = self.peek().start;
        let mut lexer = Lexer {
            source: self.source,
            pos: start,
        };
        let mut depth = 0i32;
        let mut prev_expr_end = self.prev_expr_end();
        let mut prev_end = self.prev.map(|t| t.end).unwrap_or(start);
        let mut prev_punct = "";
        loop {
            let tok = lexer.next_token(!prev_expr_end);
            if tok.kind == TokKind::Eof {
                return tok.start;
            }
            if depth == 0 {
                if tok.kind == TokKind::Punct && stops.contains(&tok.text(self.source)) {
                    return tok.start;
                }
                if tok.kind == TokKind::Ident
                    && asi_idents.contains(&tok.text(self.source))
                    && (tok.text(self.source) == "implements"
                        || (prev_expr_end && self.source[prev_end..tok.start].contains('\n')))
                {
                    return tok.start;
                }
            }
            match tok.kind {
                TokKind::Punct => {
                    let text = tok.text(self.source);
                    match text {
                        "{" | "(" | "[" => {
                            depth += 1;
                            prev_expr_end = false;
                        }
                        "}" | ")" | "]" => {
                            if depth == 0 {
                                return tok.start;
                            }
                            depth -= 1;
                            prev_expr_end = true;
                        }
                        "<" if !prev_expr_end || matches!(prev_punct, ";" | "{" | "}") => {
                            let next = self.source[tok.end..].chars().next();
                            if next
                                .map(|c| c.is_alphabetic() || c == '_' || c == '$' || c == '>')
                                .unwrap_or(false)
                            {
                                if let Ok((_, end)) = parse_jsx(self.source, tok.start) {
                                    lexer.pos = end;
                                    prev_expr_end = true;
                                    prev_end = end;
                                    prev_punct = "";
                                    continue;
                                }
                            }
                            prev_expr_end = false;
                        }
                        _ => prev_expr_end = false,
                    }
                    prev_punct = text;
                }
                TokKind::Ident => {
                    prev_expr_end = !NON_EXPR_END_IDENTS.contains(&tok.text(self.source));
                    prev_punct = "";
                }
                _ => {
                    prev_expr_end = true;
                    prev_punct = "";
                }
            }
            prev_end = tok.end;
        }
    }

    fn step(&mut self) -> Result<(), TranspileError> {
        let tok = self.peek();
        match tok.kind {
            TokKind::Template => {
                self.bump();
                self.process_template(tok)?;
                Ok(())
            }
            TokKind::Ident => self.step_ident(tok),
            TokKind::Punct => self.step_punct(tok),
            _ => {
                self.bump();
                Ok(())
            }
        }
    }

    fn process_template(&mut self, tok: Tok) -> Result<(), TranspileError> {
        let raw = self.text(tok);
        if !raw.contains("${") {
            return Ok(());
        }
        let mut out = String::new();
        let bytes = raw.as_bytes();
        let mut i = 0usize;
        let mut changed = false;
        while i < bytes.len() {
            if bytes[i] == b'\\' {
                out.push_str(&raw[i..(i + 2).min(raw.len())]);
                i += 2;
                continue;
            }
            if bytes[i] == b'$' && i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                let open = tok.start + i + 1;
                let end = scan_balanced(self.source, open)
                    .ok_or_else(|| self.error(open, "模板表达式未闭合"))?;
                let inner = &self.source[open + 1..end - 1];
                let transpiled = transpile(inner, "template-expr").map_err(|mut e| {
                    let (base_line, _) = line_col(self.source, open + 1);
                    e.line += base_line - 1;
                    e
                })?;
                if transpiled != inner {
                    changed = true;
                }
                out.push_str("${");
                out.push_str(&transpiled);
                out.push('}');
                i = end - tok.start;
                continue;
            }
            let ch_len = raw[i..].chars().next().unwrap().len_utf8();
            out.push_str(&raw[i..i + ch_len]);
            i += ch_len;
        }
        if changed {
            self.replace(tok.start, tok.end, out);
        }
        Ok(())
    }
}

impl<'a> Walker<'a> {
    fn step_ident(&mut self, tok: Tok) -> Result<(), TranspileError> {
        let name = self.text(tok);
        let second = self.peek_second();
        let second_text = self.text(second);
        match name {
            "import" if second_text != "(" && second_text != "." => {
                return self.walk_import();
            }
            "export" if self.brace_depth == 0 && self.statement_position() => {
                return self.walk_export();
            }
            "interface" if self.statement_position() && second.kind == TokKind::Ident => {
                return self.delete_interface();
            }
            "type"
                if self.statement_position() && second.kind == TokKind::Ident && {
                    let toks = collect_tokens(self.source, tok.start, 8);
                    tok_is(self.source, &toks, 2, "=") || tok_is(self.source, &toks, 2, "<")
                } =>
            {
                return self.delete_type_alias();
            }
            "declare" if self.statement_position() => {
                return self.delete_declare();
            }
            "enum" if second.kind == TokKind::Ident => {
                return Err(self.error(
                    tok.start,
                    "TSX 插件不支持 enum（请用 const 对象 + as const）",
                ));
            }
            "namespace"
                if self.statement_position()
                    && (second.kind == TokKind::Ident || second_text == "{") =>
            {
                return Err(self.error(tok.start, "TSX 插件不支持 namespace"));
            }
            "abstract" if second_text == "class" => {
                self.bump();
                self.delete(tok.start, tok.end);
                self.walk_class()?;
                return Ok(());
            }
            "function" => {
                self.walk_function()?;
                return Ok(());
            }
            "class"
                if second.kind == TokKind::Ident
                    || second_text == "{"
                    || second_text == "extends" =>
            {
                // `x.class` / `{class: 1}` are not declarations.
                let prev_is_dot = self.prev.map(|p| self.text(p) == ".").unwrap_or(false);
                if !prev_is_dot {
                    self.walk_class()?;
                    return Ok(());
                }
            }
            "const" | "let" | "var" => {
                let prev_is_dot = self.prev.map(|p| self.text(p) == ".").unwrap_or(false);
                if !prev_is_dot
                    && (second.kind == TokKind::Ident || second_text == "{" || second_text == "[")
                {
                    if name == "const" && second_text == "enum" {
                        return Err(self.error(
                            tok.start,
                            "TSX 插件不支持 const enum（请用 const 对象 + as const）",
                        ));
                    }
                    self.walk_var()?;
                    return Ok(());
                }
            }
            "as" | "satisfies" => {
                if self.prev_expr_end() && second_text != ":" {
                    if let Some(end) = type_end_at(self.source, second.start) {
                        self.delete(tok.start, end);
                        self.skip_to(end);
                        // The cast result is still an expression end.
                        self.prev_jsx_value = true;
                        return Ok(());
                    }
                }
            }
            "catch" if second_text == "(" => {
                // catch (e: any) / catch ({message}: any): strip
                // the binding annotation (only `any`/`unknown` are
                // legal TS here, but strip any type).
                self.bump(); // catch
                self.bump(); // (
                let binding = self.peek();
                if binding.kind == TokKind::Ident {
                    self.bump();
                } else if self.at_punct("{") || self.at_punct("[") {
                    self.walk_pattern()?;
                }
                if self.at_punct(":") {
                    let colon = self.peek();
                    let after = self.peek_second();
                    if let Some(end) = type_end_at(self.source, after.start) {
                        self.delete(colon.start, end);
                        self.skip_to(end);
                    }
                }
                return Ok(());
            }
            "require" if second_text == "(" => {
                let prev_is_dot = self.prev.map(|p| self.text(p) == ".").unwrap_or(false);
                if !prev_is_dot {
                    self.bump();
                    self.replace(tok.start, tok.end, "__require".to_string());
                    return Ok(());
                }
            }
            _ => {}
        }
        // Call generics: foo<Type>(args) — adjacency required and
        // the type segment must look like a type, so comparison
        // chains (`a < b > (c)`) are never mangled.
        if second_text == "<" && second.start == tok.end {
            let heritage = self
                .prev
                .map(|p| self.text(p) == "extends")
                .unwrap_or(false);
            let generic_end = if heritage {
                self.call_generic_end_followers(second, &["(", "{", "implements"])
            } else {
                self.call_generic_end(second)
            };
            if let Some(end) = generic_end {
                let ident = self.bump();
                let lt = self.bump(); // <
                self.delete(lt.start, end);
                self.skip_to(end);
                // The call paren follows the ident, not the `<`:
                // keeps is_param_list from reading a ternary colon
                // after the call as a return-type annotation.
                self.prev = Some(ident);
                return Ok(());
            }
        }
        self.bump();
        Ok(())
    }

    /// If the `<` at `lt` opens call generic arguments ending right
    /// before a `(`, return the offset past the closing `>`.
    fn call_generic_end(&self, lt: Tok) -> Option<usize> {
        self.call_generic_end_followers(lt, &["("])
    }

    fn call_generic_end_followers(&self, lt: Tok, followers: &[&str]) -> Option<usize> {
        let toks = collect_tokens(self.source, lt.start, 300);
        let end_idx = consume_angle(self.source, &toks, 0)?;
        if !toks
            .get(end_idx)
            .map(|t| followers.contains(&t.text(self.source)))
            .unwrap_or(false)
        {
            return None;
        }
        // Type-ish segment check.
        let segment = &toks[1..end_idx - 1];
        if segment.is_empty() {
            return None;
        }
        const TYPE_KEYWORDS: &[&str] = &[
            "string",
            "number",
            "boolean",
            "any",
            "unknown",
            "never",
            "void",
            "object",
            "symbol",
            "bigint",
            "undefined",
            "null",
            "true",
            "false",
            "this",
            "keyof",
            "typeof",
            "readonly",
            "infer",
        ];
        // Single lowercase type name (`foo<bar>(x)`,
        // `obj.method<bar>(x)`, `new Foo<bar>()`): TS parses this
        // as a generic call, not a comparison chain, when `>` is
        // immediately followed by `(`. Require that adjacency so
        // spaced comparisons (`a < b > (c)`) stay untouched.
        if segment.len() == 1 && segment[0].kind == TokKind::Ident {
            let gt = &toks[end_idx - 1];
            let paren = &toks[end_idx];
            if paren.text(self.source) == "(" && paren.start == gt.end {
                return Some(gt.end);
            }
            // Heritage clause: `class A extends Base<bar> {}`.
            if followers.contains(&"{") {
                return Some(gt.end);
            }
        }
        let typeish = segment.iter().any(|t| {
            let text = t.text(self.source);
            (t.kind == TokKind::Ident
                && (text
                    .chars()
                    .next()
                    .map(|c| c.is_uppercase())
                    .unwrap_or(false)
                    || TYPE_KEYWORDS.contains(&text)))
                || matches!(text, "[" | "|" | "&" | "{" | "." | "<" | ",")
                || t.kind == TokKind::Str
        });
        if !typeish {
            return None;
        }
        Some(toks[end_idx - 1].end)
    }

    fn step_punct(&mut self, tok: Tok) -> Result<(), TranspileError> {
        match self.text(tok) {
            "{" => {
                self.brace_depth += 1;
                self.bump();
                Ok(())
            }
            "}" => {
                self.brace_depth -= 1;
                self.bump();
                Ok(())
            }
            "(" => {
                if self.is_param_list(tok) {
                    let _ = self.walk_params()?;
                    self.walk_return_type()?;
                } else {
                    self.bump();
                }
                Ok(())
            }
            "<" => self.step_angle(tok),
            "!" => {
                // Non-null assertion: expr! followed by . ( [ ; , ) ] } : ? ops
                let second = self.peek_second();
                let second_text = self.text(second);
                if self.prev_expr_end()
                    && (second.kind == TokKind::Eof
                        || matches!(
                            second_text,
                            "." | "("
                                | "["
                                | ";"
                                | ","
                                | ")"
                                | "]"
                                | "}"
                                | ":"
                                | "?"
                                | "&&"
                                | "||"
                                | "??"
                                | "=="
                                | "==="
                                | "!="
                                | "!=="
                                | "<"
                                | ">"
                                | "<="
                                | ">="
                                | "+"
                                | "-"
                                | "*"
                                | "/"
                                | "%"
                                | "**"
                                | "&"
                                | "|"
                                | "^"
                                | "<<"
                                | ">>"
                        ))
                {
                    self.bump();
                    self.delete(tok.start, tok.end);
                    self.prev_jsx_value = true;
                    return Ok(());
                }
                self.bump();
                Ok(())
            }
            "@" => Err(self.error(tok.start, "TSX 插件不支持装饰器（@）")),
            _ => {
                self.bump();
                Ok(())
            }
        }
    }

    fn step_angle(&mut self, tok: Tok) -> Result<(), TranspileError> {
        // Generic arrow: <T,>(x: T) => ... / <T extends U>(...) => ...
        let next = self.source[tok.end..].chars().next();
        let adjacent_name = next
            .map(|c| c.is_alphabetic() || c == '_' || c == '$')
            .unwrap_or(false);
        if adjacent_name && !self.prev_expr_end() {
            let toks = collect_tokens(self.source, tok.start, 300);
            if let Some(angle_end) = consume_angle(self.source, &toks, 0) {
                if tok_is(self.source, &toks, angle_end, "(") {
                    // Confirm arrow: matching ) then => or : Type =>
                    let open = toks[angle_end];
                    if let Some((close, _)) = self.scan_matching(open) {
                        let after = collect_tokens(self.source, close.end, 4);
                        let is_arrow = tok_is(self.source, &after, 0, "=>")
                            || (tok_is(self.source, &after, 0, ":")
                                && type_end_at(self.source, after[1].start)
                                    .map(|end| self.source[end..].trim_start().starts_with("=>"))
                                    .unwrap_or(false));
                        if is_arrow {
                            let generics_end = toks[angle_end - 1].end;
                            self.delete(tok.start, generics_end);
                            self.skip_to(generics_end);
                            // Now at '(' params.
                            let _ = self.walk_params()?;
                            self.walk_return_type()?;
                            return Ok(());
                        }
                    }
                }
            }
        }
        // JSX element.
        let jsx_position = !self.prev_expr_end()
            || matches!(
                self.prev.map(|p| self.text(p)),
                Some(";") | Some("{") | Some("}")
            );
        let next_is_tag = next
            .map(|c| c.is_alphabetic() || c == '_' || c == '$' || c == '>')
            .unwrap_or(false);
        if jsx_position && next_is_tag {
            let (code, end) = parse_jsx(self.source, tok.start).map_err(|e| {
                if e.message.contains("未闭合") || e.message.contains("不匹配") {
                    e
                } else {
                    e
                }
            })?;
            self.replace(tok.start, end, code);
            self.skip_to(end);
            self.prev_jsx_value = true;
            return Ok(());
        }
        self.bump();
        Ok(())
    }

    /// Is the paren group at `open` a parameter list? Decided by
    /// what follows the matching `)`: `=>`, `{`, or `: Type` then
    /// `{`/`=>`/`;`. Control-flow parens are excluded by prev token.
    fn is_param_list(&mut self, open: Tok) -> bool {
        if let Some(prev) = self.prev {
            if prev.kind == TokKind::Ident
                && matches!(
                    self.text(prev),
                    "if" | "for" | "while" | "switch" | "catch" | "with"
                )
            {
                return false;
            }
        }
        let Some((close, _)) = self.scan_matching(open) else {
            return false;
        };
        let after = collect_tokens(self.source, close.end, 4);
        if tok_is(self.source, &after, 0, "=>") || tok_is(self.source, &after, 0, "{") {
            return true;
        }
        if tok_is(self.source, &after, 0, ":") && after.len() > 1 {
            // Type predicate `: x is T =>` / `: asserts x is T =>`
            // cannot be a ternary colon (`is` is not a JS operator).
            if (after[1].kind == TokKind::Ident && tok_is(self.source, &after, 2, "is"))
                || (self.text(after[1]) == "asserts"
                    && after.get(2).map(|t| t.kind) == Some(TokKind::Ident))
            {
                return true;
            }
            if let Some(end) = type_end_at(self.source, after[1].start) {
                let rest = self.source[end..].trim_start();
                if rest.starts_with('{') {
                    // Method/function body after a return type.
                    // A ternary else-branch cannot be `Type {}`.
                    return true;
                }
                if rest.starts_with("=>") || rest.starts_with(';') {
                    // Arrow return type / overload signature — but
                    // `cond ? foo(x) : null;`, `cond ? (expr) : y;`
                    // and `cond ? (expr) : y => y` have the same
                    // shape with the colon belonging to the ternary.
                    // Annotations inside the parens cannot occur in
                    // a call or parenthesized expression, so they
                    // force the params reading.
                    if self.params_have_annotation(open, close) {
                        return true;
                    }
                    if rest.starts_with(';') {
                        // Overload / call signature: only in
                        // declaration position. In expression
                        // position (`?`, operators, `(`, `,`, `=`…)
                        // the colon is a ternary colon and the
                        // "type" is the else branch.
                        return match self.prev {
                            None => true,
                            Some(prev) => match prev.kind {
                                TokKind::Punct => {
                                    matches!(self.text(prev), "{" | ";" | "}")
                                }
                                TokKind::Ident => {
                                    matches!(self.text(prev), "new" | "function")
                                }
                                _ => false,
                            },
                        };
                    }
                    // `=>` after the would-be type: arrow params,
                    // unless the parens are an operand of an
                    // enclosing expression (`cond ? (expr) : y => y`,
                    // `cond ? a ?? (expr) : y => y` — the colon is
                    // the ternary's and the arrow is the else
                    // branch; oxc reads it the same way). Empty,
                    // multi-param and rest params cannot be a
                    // parenthesized expression, so they force the
                    // arrow reading even after `?`.
                    let operand_prev = match self.prev {
                        Some(prev) => match prev.kind {
                            TokKind::Punct => matches!(
                                self.text(prev),
                                "?" | "??"
                                    | "||"
                                    | "&&"
                                    | "+"
                                    | "-"
                                    | "*"
                                    | "/"
                                    | "%"
                                    | "**"
                                    | "!"
                                    | "~"
                                    | "<"
                                    | ">"
                                    | "<="
                                    | ">="
                                    | "=="
                                    | "==="
                                    | "!="
                                    | "!=="
                                    | "&"
                                    | "|"
                                    | "^"
                                    | "<<"
                                    | ">>"
                                    | ">>>"
                            ),
                            TokKind::Ident => matches!(
                                self.text(prev),
                                "typeof"
                                    | "void"
                                    | "delete"
                                    | "await"
                                    | "yield"
                                    | "instanceof"
                                    | "in"
                                    | "case"
                            ),
                            _ => false,
                        },
                        None => false,
                    };
                    if operand_prev {
                        return self.parens_force_arrow(open, close);
                    }
                    let prev_callable_end = self.prev_jsx_value
                        || match self.prev {
                            Some(prev) => match prev.kind {
                                // `async (): Promise<void> =>` params follow `async`.
                                TokKind::Ident => {
                                    self.text(prev) != "async"
                                        && !NON_EXPR_END_IDENTS.contains(&self.text(prev))
                                }
                                TokKind::Punct => {
                                    matches!(self.text(prev), ")" | "]" | "++" | "--")
                                }
                                TokKind::Number
                                | TokKind::Str
                                | TokKind::Template
                                | TokKind::Regex => true,
                                TokKind::Eof => false,
                            },
                            None => false,
                        };
                    return !prev_callable_end;
                }
            }
        }
        false
    }

    /// Do the parens contain a top-level parameter annotation
    /// (`name: Type`, `name?: Type`, modifier)? A call argument
    /// list never does (ternary colons are preceded by `?`).
    fn params_have_annotation(&self, open: Tok, close: Tok) -> bool {
        let toks = collect_tokens(self.source, open.end, 400);
        let mut depth = 0i32;
        let mut question = 0i32;
        for (i, tok) in toks.iter().enumerate() {
            if tok.start >= close.start {
                break;
            }
            match tok.text(self.source) {
                "{" | "(" | "[" | "<" => depth += 1,
                "}" | ")" | "]" | ">" => depth -= 1,
                "?" if depth == 0 => {
                    // `name?:` optional marker vs ternary `a ? b : c`.
                    if tok_is(self.source, &toks, i + 1, ":") {
                        return true;
                    }
                    question += 1;
                }
                ":" if depth == 0 => {
                    // A colon right after a nested `)` belongs to
                    // an inner arrow's return type / type predicate
                    // (`filter((f): f is string => …)`,
                    // `call((): string => …)`), never to a parameter
                    // annotation — params are not parenthesized.
                    let after_paren = i > 0 && tok_is(self.source, &toks, i - 1, ")");
                    if question > 0 {
                        question -= 1;
                    } else if !after_paren {
                        return true;
                    }
                }
                "public" | "private" | "protected" | "readonly" | "override"
                    if depth == 0 && tok.kind == TokKind::Ident =>
                {
                    // Modifier only when a parameter name follows;
                    // `readonly`/`override` are also plain
                    // identifiers (`identity(readonly)`).
                    if toks
                        .get(i + 1)
                        .map(|next| next.kind == TokKind::Ident && next.start < close.start)
                        .unwrap_or(false)
                    {
                        return true;
                    }
                }
                _ => {}
            }
        }
        false
    }

    /// Can these parens only be arrow parameters, never a
    /// parenthesized expression? Empty, multi-param (top-level
    /// comma) and rest (`...`) params qualify.
    fn parens_force_arrow(&self, open: Tok, close: Tok) -> bool {
        let toks = collect_tokens(self.source, open.end, 400);
        let mut depth = 0i32;
        let mut seen = false;
        for tok in &toks {
            if tok.start >= close.start {
                break;
            }
            if !seen && tok.text(self.source) == "..." {
                return true;
            }
            seen = true;
            match tok.text(self.source) {
                "{" | "(" | "[" => depth += 1,
                "}" | ")" | "]" => depth -= 1,
                "," if depth == 0 => return true,
                _ => {}
            }
        }
        !seen
    }

    /// Consume `(...)` stripping param annotations/modifiers.
    /// Caller guarantees peek is `(`. Returns parameter-property
    /// names (`constructor(private x: T)`) for the caller to assign.
    fn walk_params(&mut self) -> Result<Vec<String>, TranspileError> {
        self.bump(); // (
        let mut param_props: Vec<String> = Vec::new();
        let mut pending_prop = false;
        loop {
            let tok = self.peek();
            if tok.kind == TokKind::Eof {
                return Ok(param_props);
            }
            if self.at_punct(")") {
                self.bump();
                return Ok(param_props);
            }
            if self.at_punct(",") {
                self.bump();
                pending_prop = false;
                continue;
            }
            // Parameter-property / override modifiers.
            if tok.kind == TokKind::Ident
                && matches!(
                    self.text(tok),
                    "public" | "private" | "protected" | "readonly" | "override"
                )
            {
                let second = self.peek_second();
                if second.kind == TokKind::Ident || matches!(self.text(second), "{" | "[" | "...") {
                    if self.text(tok) != "override" {
                        pending_prop = true;
                    }
                    self.bump();
                    self.delete(tok.start, tok.end);
                    continue;
                }
            }
            self.eat_punct("...");
            // Name or destructuring pattern.
            let name_tok = self.peek();
            if name_tok.kind == TokKind::Ident {
                if pending_prop {
                    param_props.push(self.text(name_tok).to_string());
                    pending_prop = false;
                }
                self.bump();
            } else if self.at_punct("{") || self.at_punct("[") {
                pending_prop = false;
                self.walk_pattern()?;
            } else {
                // Unexpected segment (call-arg expression that
                // looked like params): walk it verbatim.
                self.walk_until(&[",", ")"], &[])?;
                continue;
            }
            // Optional marker.
            if self.at_punct("?") {
                let second = self.peek_second();
                if matches!(self.text(second), ":" | "," | ")" | "=") {
                    let q = self.bump();
                    self.delete(q.start, q.end);
                }
            }
            // Type annotation.
            if self.at_punct(":") {
                let colon = self.peek();
                let after = self.peek_second();
                if let Some(end) = type_end_at(self.source, after.start) {
                    self.delete(colon.start, end);
                    self.skip_to(end);
                }
            }
            // Default value.
            if self.at_punct("=") {
                self.bump();
                self.walk_until(&[",", ")"], &[])?;
            } else if !self.at_punct(",") && !self.at_punct(")") {
                // Expression segment (ternary etc.): verbatim.
                self.walk_until(&[",", ")"], &[])?;
            }
        }
    }

    /// After params: strip `: ReturnType` when followed by body,
    /// arrow, or `;` (overload/abstract signature).
    fn walk_return_type(&mut self) -> Result<(), TranspileError> {
        if !self.at_punct(":") {
            return Ok(());
        }
        let colon = self.peek();
        let after = self.peek_second();
        // Type predicate `: x is T` / `: asserts x is T`: the type
        // proper starts after `is`.
        let toks = collect_tokens(self.source, after.start, 4);
        let type_start = if toks.len() > 2
            && toks[0].kind == TokKind::Ident
            && toks[1].text(self.source) == "is"
        {
            toks[2].start
        } else if toks.len() > 3
            && toks[0].text(self.source) == "asserts"
            && toks[2].text(self.source) == "is"
        {
            toks[3].start
        } else {
            after.start
        };
        let Some(end) = type_end_at(self.source, type_start) else {
            return Ok(());
        };
        let rest = self.source[end..].trim_start();
        if rest.starts_with('{') || rest.starts_with("=>") || rest.starts_with(';') {
            self.delete(colon.start, end);
            self.skip_to(end);
        }
        Ok(())
    }

    /// Consume a destructuring pattern `{...}` / `[...]` walking
    /// defaults (which may contain JSX / nested arrows).
    fn walk_pattern(&mut self) -> Result<(), TranspileError> {
        let open = self.peek();
        let Some((close, _)) = self.scan_matching(open) else {
            self.bump();
            return Ok(());
        };
        // Walk inside until the matching close token.
        self.bump(); // open
        self.brace_depth += 1;
        while self.peek().kind != TokKind::Eof && self.peek().start < close.start {
            self.step()?;
        }
        self.brace_depth -= 1;
        if self.peek().start == close.start {
            self.bump();
        }
        Ok(())
    }

    /// Generic parameter list `<...>` if present and followed by
    /// one of `followers`; deletes it. Returns true if consumed.
    fn eat_generics(&mut self, followers: &[&str]) -> bool {
        if !self.at_punct("<") {
            return false;
        }
        let lt = self.peek();
        let toks = collect_tokens(self.source, lt.start, 400);
        let Some(end_idx) = consume_angle(self.source, &toks, 0) else {
            return false;
        };
        let follower_ok = toks
            .get(end_idx)
            .map(|t| followers.contains(&t.text(self.source)))
            .unwrap_or(false);
        if !follower_ok {
            return false;
        }
        let end = toks[end_idx - 1].end;
        self.delete(lt.start, end);
        self.skip_to(end);
        true
    }

    /// Walk a `{...}` block body (peek at `{`) through its close.
    fn walk_block(&mut self) -> Result<(), TranspileError> {
        let open = self.peek();
        let Some((close, _)) = self.scan_matching(open) else {
            self.bump();
            return Ok(());
        };
        self.bump(); // {
        self.brace_depth += 1;
        while self.peek().kind != TokKind::Eof && self.peek().start < close.start {
            self.step()?;
        }
        self.brace_depth -= 1;
        if self.peek().start == close.start {
            self.bump();
        }
        Ok(())
    }

    /// function [*] [name] [<generics>] (params) [: type] { body }
    /// Returns the declared name if any.
    fn walk_function(&mut self) -> Result<Option<String>, TranspileError> {
        let start = self.peek().start;
        self.bump(); // function
        self.eat_punct("*");
        let mut name = None;
        if self.peek().kind == TokKind::Ident {
            name = Some(self.peek().text(self.source).to_string());
            self.bump();
        }
        self.eat_generics(&["("]);
        if self.at_punct("(") {
            let _ = self.walk_params()?;
            self.walk_return_type()?;
        }
        if self.at_punct("{") {
            self.walk_block()?;
            Ok(name)
        } else {
            // Overload signature: no body, delete the whole
            // declaration (leaving `function f(x);` is a JS
            // syntax error).
            let end = match self.eat_punct(";") {
                Some(semi) => semi.end,
                None => self.prev.map(|t| t.end).unwrap_or(start),
            };
            self.delete(start, end);
            Ok(None)
        }
    }

    /// class [name] [<generics>] [extends expr] [implements ...] { body }
    fn walk_class(&mut self) -> Result<Option<String>, TranspileError> {
        self.bump(); // class
        let mut name = None;
        if self.peek().kind == TokKind::Ident && !self.at_ident("extends") {
            name = Some(self.peek().text(self.source).to_string());
            self.bump();
        }
        self.eat_generics(&["{", "extends", "implements"]);
        if self.at_ident("extends") {
            self.bump();
            // Heritage expression; generics in it (`extends
            // Base<Props>`) are stripped by the call-generic path
            // only before '(' — handle the `{`/`implements` case:
            self.walk_until(&["{"], &["implements"])?;
            // walk_until stops at implements only via ASI rule;
            // check explicitly:
            if self.at_ident("implements") {
                self.delete_implements()?;
            }
        } else if self.at_ident("implements") {
            self.delete_implements()?;
        }
        if self.at_punct("{") {
            self.walk_class_body()?;
        }
        Ok(name)
    }

    fn delete_implements(&mut self) -> Result<(), TranspileError> {
        let start = self.peek().start;
        // Scan to the body brace at depth 0.
        let mut lexer = Lexer {
            source: self.source,
            pos: start,
        };
        let mut depth = 0i32;
        let end = loop {
            let tok = lexer.next_token(false);
            match tok.text(self.source) {
                "{" if depth == 0 => break tok.start,
                "(" | "[" | "<" => depth += 1,
                ")" | "]" | ">" => depth -= 1,
                _ => {}
            }
            if tok.kind == TokKind::Eof {
                break tok.start;
            }
        };
        self.delete(start, end);
        self.skip_to(end);
        Ok(())
    }

    /// Peek is at a constructor body `{`. Insert
    /// `this.x = x;` assignments for parameter properties, after
    /// a leading `super(...);` when present.
    fn inject_param_props(&mut self, props: &[String]) {
        let brace = self.peek();
        let mut insert_at = brace.end;
        let toks = collect_tokens(self.source, brace.end, 8);
        if tok_is(self.source, &toks, 0, "super") && tok_is(self.source, &toks, 1, "(") {
            if let Some((_, end)) = self.scan_matching(toks[1]) {
                insert_at = end;
                let after = collect_tokens(self.source, end, 2);
                if tok_is(self.source, &after, 0, ";") {
                    insert_at = after[0].end;
                }
            }
        }
        let assignments = props
            .iter()
            .map(|name| format!("this.{name} = {name};"))
            .collect::<Vec<_>>()
            .join(" ");
        self.insert_at(insert_at, format!(" {assignments}"));
    }

    fn walk_class_body(&mut self) -> Result<(), TranspileError> {
        self.bump(); // {
        self.brace_depth += 1;
        loop {
            let tok = self.peek();
            if tok.kind == TokKind::Eof {
                break;
            }
            if self.at_punct("}") {
                self.bump();
                break;
            }
            if self.at_punct(";") {
                self.bump();
                continue;
            }
            let member_start = tok.start;
            // Member modifiers.
            let mut consumed_modifier = true;
            while consumed_modifier {
                consumed_modifier = false;
                let tok = self.peek();
                if tok.kind == TokKind::Ident {
                    match self.text(tok) {
                        "public" | "private" | "protected" | "readonly" | "abstract"
                        | "declare" | "override" => {
                            let second = self.peek_second();
                            if second.kind == TokKind::Ident
                                || matches!(
                                    self.text(second),
                                    "{" | "[" | "#" | "static" | "async" | "get" | "set"
                                )
                                || second.text(self.source).starts_with('#')
                            {
                                self.bump();
                                self.delete(tok.start, tok.end);
                                consumed_modifier = true;
                            }
                        }
                        "accessor" => {
                            let second = self.peek_second();
                            if second.kind == TokKind::Ident {
                                return Err(self.error(tok.start, "TSX 插件不支持 accessor 字段"));
                            }
                        }
                        _ => {}
                    }
                }
            }
            // static/async/get/set/* kept verbatim.
            loop {
                let tok = self.peek();
                if tok.kind == TokKind::Ident
                    && matches!(self.text(tok), "static" | "async" | "get" | "set")
                {
                    let second = self.peek_second();
                    // `static {}` block, or modifier before a member.
                    if self.text(tok) == "static" && self.text(second) == "{" {
                        self.bump();
                        self.walk_block()?;
                        consumed_modifier = true;
                        break;
                    }
                    if second.kind == TokKind::Ident
                        || matches!(self.text(second), "[" | "*" | "#")
                        || second.text(self.source).starts_with('#')
                    {
                        self.bump();
                        continue;
                    }
                }
                if self.at_punct("*") {
                    self.bump();
                    continue;
                }
                break;
            }
            if consumed_modifier && self.at_punct("}") {
                continue;
            }
            // Member name.
            let name_tok = self.peek();
            let mut member_name: Option<String> = None;
            if name_tok.kind == TokKind::Ident
                || name_tok.kind == TokKind::Str
                || name_tok.kind == TokKind::Number
            {
                member_name = Some(self.text(name_tok).to_string());
                self.bump();
            } else if self.at_punct("[") {
                // Computed name.
                let open = self.peek();
                if let Some((close, _)) = self.scan_matching(open) {
                    self.bump();
                    while self.peek().kind != TokKind::Eof && self.peek().start < close.start {
                        self.step()?;
                    }
                    if self.peek().start == close.start {
                        self.bump();
                    }
                } else {
                    self.bump();
                }
            } else if self.at_punct("}") {
                continue;
            } else {
                self.bump();
                continue;
            }
            self.eat_generics(&["("]);
            if self.at_punct("(") {
                let param_props = self.walk_params()?;
                self.walk_return_type()?;
                if self.at_punct("{") {
                    if member_name.as_deref() == Some("constructor") && !param_props.is_empty() {
                        self.inject_param_props(&param_props);
                    }
                    self.walk_block()?;
                } else {
                    // Abstract/overload method signature: delete
                    // the whole member (`m(x);` is invalid JS).
                    let end = match self.eat_punct(";") {
                        Some(semi) => semi.end,
                        None => self.prev.map(|t| t.end).unwrap_or(member_start),
                    };
                    self.delete(member_start, end);
                }
                continue;
            }
            // Field: optional ? / !, annotation, initializer.
            if self.at_punct("?") || self.at_punct("!") {
                let second = self.peek_second();
                if matches!(self.text(second), ":" | "=" | ";" | "}") {
                    let mark = self.bump();
                    self.delete(mark.start, mark.end);
                }
            }
            if self.at_punct(":") {
                let colon = self.peek();
                let after = self.peek_second();
                if let Some(end) = type_end_at(self.source, after.start) {
                    self.delete(colon.start, end);
                    self.skip_to(end);
                }
            }
            if self.at_punct("=") {
                self.bump();
                self.walk_until(
                    &[";", "}"],
                    &[
                        "public",
                        "private",
                        "protected",
                        "readonly",
                        "static",
                        "async",
                        "abstract",
                        "declare",
                        "override",
                        "get",
                        "set",
                    ],
                )?;
            }
            self.eat_punct(";");
        }
        self.brace_depth -= 1;
        Ok(())
    }

    /// const/let/var declarators. Returns bound names.
    fn walk_var(&mut self) -> Result<Vec<String>, TranspileError> {
        self.bump(); // const/let/var
        let mut names = Vec::new();
        loop {
            let tok = self.peek();
            if tok.kind == TokKind::Ident {
                names.push(self.text(tok).to_string());
                self.bump();
            } else if self.at_punct("{") || self.at_punct("[") {
                names.extend(self.pattern_names());
                self.walk_pattern()?;
            } else {
                break;
            }
            // Annotation.
            if self.at_punct(":") {
                let colon = self.peek();
                let after = self.peek_second();
                if let Some(end) = type_end_at(self.source, after.start) {
                    self.delete(colon.start, end);
                    self.skip_to(end);
                }
            }
            // for-of / for-in: leave the rest to the normal scan.
            if self.at_ident("of") || self.at_ident("in") {
                break;
            }
            if self.at_punct("=") {
                self.bump();
                self.walk_until(
                    &[",", ";", ")"],
                    &[
                        "const", "let", "var", "function", "class", "import", "export", "return",
                        "if", "for", "while", "switch", "throw", "try", "do",
                    ],
                )?;
            }
            if self.at_punct(",") {
                self.bump();
                continue;
            }
            break;
        }
        Ok(names)
    }

    /// Bound names inside the pattern at peek (lookahead only).
    fn pattern_names(&mut self) -> Vec<String> {
        let open = self.peek();
        let Some((close, _)) = self.scan_matching(open) else {
            return Vec::new();
        };
        let toks = collect_tokens(self.source, open.start, 400);
        let mut names = Vec::new();
        for (i, tok) in toks.iter().enumerate() {
            if tok.start >= close.start {
                break;
            }
            if tok.kind != TokKind::Ident {
                continue;
            }
            let prev = if i == 0 {
                ""
            } else {
                toks[i - 1].text(self.source)
            };
            let next = toks.get(i + 1).map(|t| t.text(self.source)).unwrap_or("");
            if matches!(prev, "{" | "," | "[" | ":" | "...") && next != ":" {
                names.push(tok.text(self.source).to_string());
            }
        }
        names
    }
}

impl<'a> Walker<'a> {
    fn validate_spec(&self, spec: &str, offset: usize) -> Result<(), TranspileError> {
        if spec == "obnote" || spec == "react" {
            return Ok(());
        }
        if spec.starts_with("./") || spec.starts_with("../") {
            if spec.ends_with(".json") || spec.ends_with(".css") {
                return Err(self.error(
                    offset,
                    format!("TSX 插件不支持 import {spec}（只支持同目录 .ts/.tsx 模块）"),
                ));
            }
            return Ok(());
        }
        Err(self.error(
            offset,
            format!("TSX 插件只允许相对 import 与 \"obnote\"，不允许裸模块/网络 import：{spec}"),
        ))
    }

    fn string_value(&self, tok: Tok) -> String {
        let raw = self.text(tok);
        let inner = raw
            .strip_prefix('"')
            .and_then(|r| r.strip_suffix('"'))
            .or_else(|| raw.strip_prefix('\'').and_then(|r| r.strip_suffix('\'')))
            .unwrap_or(raw);
        inner.to_string()
    }

    /// Consume through the end of a statement starting at peek:
    /// to `;` at depth 0, or through a balanced block. Returns end
    /// offset. Used for deletions (interface/declare/type).
    fn scan_statement_end(&self, from: usize) -> usize {
        let mut lexer = Lexer {
            source: self.source,
            pos: from,
        };
        let mut depth = 0i32;
        let mut prev_expr_end = false;
        loop {
            let tok = lexer.next_token(!prev_expr_end);
            match tok.kind {
                TokKind::Eof => return tok.start,
                TokKind::Punct => match tok.text(self.source) {
                    "{" => {
                        if depth == 0 {
                            // Balanced block ends the statement
                            // (interface/declare module/class sig).
                            if let Some((_, end)) = self.scan_matching(tok) {
                                let mut after = Lexer {
                                    source: self.source,
                                    pos: end,
                                };
                                let next = after.next_token(false);
                                if next.text(self.source) == ";" {
                                    return next.end;
                                }
                                return end;
                            }
                            return tok.end;
                        }
                        depth += 1;
                        prev_expr_end = false;
                    }
                    "(" | "[" => {
                        depth += 1;
                        prev_expr_end = false;
                    }
                    "}" | ")" | "]" => {
                        depth -= 1;
                        prev_expr_end = true;
                    }
                    ";" if depth == 0 => return tok.end,
                    _ => prev_expr_end = false,
                },
                TokKind::Ident => {
                    prev_expr_end = !NON_EXPR_END_IDENTS.contains(&tok.text(self.source));
                }
                _ => prev_expr_end = true,
            }
        }
    }

    fn scan_to_semicolon(&self, from: usize) -> usize {
        let mut lexer = Lexer {
            source: self.source,
            pos: from,
        };
        let mut depth = 0i32;
        loop {
            let tok = lexer.next_token(false);
            match tok.text(self.source) {
                "{" | "(" | "[" => depth += 1,
                "}" | ")" | "]" => depth -= 1,
                ";" if depth == 0 => return tok.end,
                _ => {}
            }
            if tok.kind == TokKind::Eof {
                return tok.start;
            }
        }
    }

    fn delete_span_to(&mut self, start: usize, end: usize) {
        self.delete(start, end);
        self.skip_to(end);
    }

    fn delete_interface(&mut self) -> Result<(), TranspileError> {
        let start = self.peek().start;
        let end = self.scan_statement_end(start);
        self.delete_span_to(start, end);
        Ok(())
    }

    fn delete_type_alias(&mut self) -> Result<(), TranspileError> {
        let start = self.peek().start;
        // type Name [<generics>] = Type ;
        let toks = collect_tokens(self.source, start, 800);
        let mut i = 2; // type Name
        if tok_is(self.source, &toks, i, "<") {
            if let Some(end) = consume_angle(self.source, &toks, i) {
                i = end;
            }
        }
        if tok_is(self.source, &toks, i, "=") {
            if let Some(type_end) = parse_type(self.source, &toks, i + 1) {
                let mut end = toks[type_end - 1].end;
                if tok_is(self.source, &toks, type_end, ";") {
                    end = toks[type_end].end;
                }
                self.delete_span_to(start, end);
                return Ok(());
            }
        }
        let end = self.scan_statement_end(start);
        self.delete_span_to(start, end);
        Ok(())
    }

    fn delete_declare(&mut self) -> Result<(), TranspileError> {
        let start = self.peek().start;
        let end = self.scan_statement_end(start);
        self.delete_span_to(start, end);
        Ok(())
    }

    fn walk_import(&mut self) -> Result<(), TranspileError> {
        let start_tok = self.bump(); // import
        let start = start_tok.start;
        // import type ... -> delete whole statement.
        if self.at_ident("type") {
            let second = self.peek_second();
            if self.text(second) != "," && self.text(second) != "from" {
                let end = self.scan_to_semicolon(start);
                self.delete_span_to(start, end);
                return Ok(());
            }
        }
        // Side-effect import: import "./x";
        if self.peek().kind == TokKind::Str {
            let spec_tok = self.bump();
            let spec = self.string_value(spec_tok);
            self.validate_spec(&spec, spec_tok.start)?;
            let mut end = spec_tok.end;
            if let Some(semi) = self.eat_punct(";") {
                end = semi.end;
            }
            self.replace(start, end, format!("__require({});", json_quote(&spec)));
            return Ok(());
        }
        let mut default_name: Option<String> = None;
        let mut namespace_name: Option<String> = None;
        let mut named: Vec<(String, String)> = Vec::new();
        // Default binding.
        if self.peek().kind == TokKind::Ident && !self.at_ident("from") {
            default_name = Some(self.peek().text(self.source).to_string());
            self.bump();
            self.eat_punct(",");
        }
        if self.at_punct("*") {
            self.bump();
            if self.at_ident("as") {
                self.bump();
            }
            if self.peek().kind == TokKind::Ident {
                namespace_name = Some(self.peek().text(self.source).to_string());
                self.bump();
            }
        } else if self.at_punct("{") {
            self.bump();
            loop {
                let tok = self.peek();
                if tok.kind == TokKind::Eof || self.at_punct("}") {
                    self.eat_punct("}");
                    break;
                }
                if self.at_punct(",") {
                    self.bump();
                    continue;
                }
                // Inline type specifier: { type Foo, bar }
                if self.at_ident("type") {
                    let second = self.peek_second();
                    if second.kind == TokKind::Ident && self.text(second) != "as" {
                        self.bump(); // type
                        self.bump(); // name
                        if self.at_ident("as") {
                            self.bump();
                            if self.peek().kind == TokKind::Ident {
                                self.bump();
                            }
                        }
                        continue;
                    }
                }
                if tok.kind == TokKind::Ident || tok.kind == TokKind::Str {
                    let imported = if tok.kind == TokKind::Str {
                        self.string_value(tok)
                    } else {
                        self.text(tok).to_string()
                    };
                    self.bump();
                    let mut local = imported.clone();
                    if self.at_ident("as") {
                        self.bump();
                        if self.peek().kind == TokKind::Ident {
                            local = self.peek().text(self.source).to_string();
                            self.bump();
                        }
                    }
                    named.push((imported, local));
                } else {
                    self.bump();
                }
            }
        }
        if !self.at_ident("from") {
            return Err(err_at(
                self.source,
                self.peek().start,
                "import 语句缺少 from",
            ));
        }
        self.bump(); // from
        let spec_tok = self.peek();
        if spec_tok.kind != TokKind::Str {
            return Err(self.error(spec_tok.start, "import 来源必须是字符串字面量"));
        }
        self.bump();
        let spec = self.string_value(spec_tok);
        self.validate_spec(&spec, spec_tok.start)?;
        let mut end = spec_tok.end;
        if let Some(semi) = self.eat_punct(";") {
            end = semi.end;
        }
        let require = format!("__require({})", json_quote(&spec));
        let code = match (&default_name, &namespace_name, named.is_empty()) {
            (Some(default), None, true) => {
                format!("const {default} = {require}.default;")
            }
            (None, Some(ns), true) => format!("const {ns} = {require};"),
            (None, None, false) => {
                format!("const {{{}}} = {require};", format_named(&named))
            }
            _ => {
                self.temp_counter += 1;
                let tmp = format!("__imp{}", self.temp_counter);
                let mut parts = vec![format!("const {tmp} = {require};")];
                if let Some(default) = &default_name {
                    parts.push(format!("const {default} = {tmp}.default;"));
                }
                if let Some(ns) = &namespace_name {
                    parts.push(format!("const {ns} = {tmp};"));
                }
                if !named.is_empty() {
                    parts.push(format!("const {{{}}} = {tmp};", format_named(&named)));
                }
                parts.join(" ")
            }
        };
        self.replace(start, end, code);
        Ok(())
    }

    fn walk_export(&mut self) -> Result<(), TranspileError> {
        let export_tok = self.bump(); // export
        let start = export_tok.start;
        // export type / interface / declare -> delete.
        if self.at_ident("type") || self.at_ident("interface") {
            let second = self.peek_second();
            if second.kind == TokKind::Ident || self.text(second) == "{" {
                if self.at_ident("type") && self.text(second) == "{" {
                    // export type { A, B } [from "..."]
                    let end = self.scan_to_semicolon(start);
                    self.delete_span_to(start, end);
                    return Ok(());
                }
                let end = self.scan_statement_end(start);
                self.delete_span_to(start, end);
                return Ok(());
            }
        }
        if self.at_ident("declare") {
            let end = self.scan_statement_end(start);
            self.delete_span_to(start, end);
            return Ok(());
        }
        // export default ...
        if self.at_ident("default") {
            let default_tok = self.bump();
            if self.at_ident("function")
                || self.at_ident("class")
                || (self.at_ident("async") && self.peek_second().text(self.source) == "function")
                || (self.at_ident("abstract") && self.peek_second().text(self.source) == "class")
            {
                // Anonymous declaration needs assignment form:
                // export default function () {} / class extends B {}
                let toks = collect_tokens(self.source, self.peek().start, 6);
                let anonymous = {
                    let mut i = 0;
                    if tok_is(self.source, &toks, i, "async")
                        || tok_is(self.source, &toks, i, "abstract")
                    {
                        i += 1;
                    }
                    i += 1; // function/class
                    if tok_is(self.source, &toks, i, "*") {
                        i += 1;
                    }
                    !toks
                        .get(i)
                        .map(|t| t.kind == TokKind::Ident && t.text(self.source) != "extends")
                        .unwrap_or(false)
                };
                if anonymous {
                    self.replace(start, default_tok.end, "__exports.default =".to_string());
                    self.walk_declaration()?;
                } else {
                    self.delete(start, default_tok.end);
                    let name = self.walk_declaration()?;
                    if let Some(name) = name {
                        let at = self.prev.map(|t| t.end).unwrap_or(default_tok.end);
                        self.insert_at(at, format!(";__exports.default = {name};"));
                    }
                }
                return Ok(());
            }
            self.replace(start, default_tok.end, "__exports.default =".to_string());
            self.walk_until(&[";"], &[])?;
            self.eat_punct(";");
            return Ok(());
        }
        // export * [as ns] from "..."
        if self.at_punct("*") {
            self.bump();
            let mut ns: Option<String> = None;
            if self.at_ident("as") {
                self.bump();
                if self.peek().kind == TokKind::Ident {
                    ns = Some(self.peek().text(self.source).to_string());
                    self.bump();
                }
            }
            if !self.at_ident("from") {
                return Err(err_at(self.source, self.peek().start, "export * 缺少 from"));
            }
            self.bump();
            let spec_tok = self.peek();
            if spec_tok.kind != TokKind::Str {
                return Err(self.error(spec_tok.start, "export 来源必须是字符串字面量"));
            }
            self.bump();
            let spec = self.string_value(spec_tok);
            self.validate_spec(&spec, spec_tok.start)?;
            let mut end = spec_tok.end;
            if let Some(semi) = self.eat_punct(";") {
                end = semi.end;
            }
            let code = match ns {
                Some(ns) => format!("__exports.{ns} = __require({});", json_quote(&spec)),
                None => format!(
                    "Object.assign(__exports, __require({}));",
                    json_quote(&spec)
                ),
            };
            self.replace(start, end, code);
            return Ok(());
        }
        // export { a, b as c } [from "..."]
        if self.at_punct("{") {
            self.bump();
            let mut items: Vec<(String, String)> = Vec::new();
            loop {
                let tok = self.peek();
                if tok.kind == TokKind::Eof || self.at_punct("}") {
                    self.eat_punct("}");
                    break;
                }
                if self.at_punct(",") {
                    self.bump();
                    continue;
                }
                if self.at_ident("type") {
                    let second = self.peek_second();
                    if second.kind == TokKind::Ident && self.text(second) != "as" {
                        self.bump();
                        self.bump();
                        if self.at_ident("as") {
                            self.bump();
                            if self.peek().kind == TokKind::Ident {
                                self.bump();
                            }
                        }
                        continue;
                    }
                }
                if tok.kind == TokKind::Ident || tok.kind == TokKind::Str {
                    let local = if tok.kind == TokKind::Str {
                        self.string_value(tok)
                    } else {
                        self.text(tok).to_string()
                    };
                    self.bump();
                    let mut exported = local.clone();
                    if self.at_ident("as") {
                        self.bump();
                        let name_tok = self.peek();
                        if name_tok.kind == TokKind::Ident || name_tok.kind == TokKind::Str {
                            exported = if name_tok.kind == TokKind::Str {
                                self.string_value(name_tok)
                            } else {
                                self.text(name_tok).to_string()
                            };
                            self.bump();
                        }
                    }
                    items.push((local, exported));
                } else {
                    self.bump();
                }
            }
            let mut end = self.prev.map(|t| t.end).unwrap_or(start);
            let code = if self.at_ident("from") {
                self.bump();
                let spec_tok = self.peek();
                if spec_tok.kind != TokKind::Str {
                    return Err(self.error(spec_tok.start, "export 来源必须是字符串字面量"));
                }
                self.bump();
                let spec = self.string_value(spec_tok);
                self.validate_spec(&spec, spec_tok.start)?;
                end = spec_tok.end;
                if let Some(semi) = self.eat_punct(";") {
                    end = semi.end;
                }
                self.temp_counter += 1;
                let tmp = format!("__re{}", self.temp_counter);
                let mut parts = vec![format!("const {tmp} = __require({});", json_quote(&spec))];
                for (local, exported) in &items {
                    parts.push(format!(
                        "__exports[{}] = {tmp}[{}];",
                        json_quote(exported),
                        json_quote(local)
                    ));
                }
                parts.join(" ")
            } else {
                if let Some(semi) = self.eat_punct(";") {
                    end = semi.end;
                }
                items
                    .iter()
                    .map(|(local, exported)| {
                        format!("__exports[{}] = {local};", json_quote(exported))
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            self.replace(start, end, code);
            return Ok(());
        }
        // export <declaration>
        self.delete(start, export_tok.end);
        let names = self.walk_declaration_names()?;
        let at = self.prev.map(|t| t.end).unwrap_or(export_tok.end);
        if !names.is_empty() {
            let assignments = names
                .iter()
                .map(|name| format!("__exports.{name} = {name};"))
                .collect::<Vec<_>>()
                .join(" ");
            self.insert_at(at, format!(";{assignments}"));
        }
        Ok(())
    }

    /// function/class/async function/abstract class declaration;
    /// returns its name.
    fn walk_declaration(&mut self) -> Result<Option<String>, TranspileError> {
        if self.at_ident("async") && self.peek_second().text(self.source) == "function" {
            self.bump(); // async
            return self.walk_function();
        }
        if self.at_ident("abstract") {
            let tok = self.bump();
            self.delete(tok.start, tok.end);
            return self.walk_class();
        }
        if self.at_ident("function") {
            return self.walk_function();
        }
        if self.at_ident("class") {
            return self.walk_class();
        }
        Ok(None)
    }

    fn walk_declaration_names(&mut self) -> Result<Vec<String>, TranspileError> {
        if self.at_ident("const") || self.at_ident("let") || self.at_ident("var") {
            if self.at_ident("const") && self.peek_second().text(self.source) == "enum" {
                return Err(err_at(
                    self.source,
                    self.peek().start,
                    "TSX 插件不支持 const enum（请用 const 对象 + as const）",
                ));
            }
            let names = self.walk_var()?;
            self.eat_punct(";");
            return Ok(names);
        }
        match self.walk_declaration()? {
            Some(name) => Ok(vec![name]),
            None => Ok(Vec::new()),
        }
    }
}

fn format_named(named: &[(String, String)]) -> String {
    named
        .iter()
        .map(|(imported, local)| {
            if imported == local {
                imported.clone()
            } else {
                format!("{imported}: {local}")
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(source: &str) -> String {
        transpile(source, "main.tsx").unwrap()
    }

    #[test]
    fn jsx_basic_and_children() {
        let out = t("const x = <View style={{gap: 8}}><Text>你好 {name}</Text><Button onClick={() => go()}>点</Button></View>;");
        assert!(out.contains("__h(View, {style: {gap: 8}}"), "{out}");
        assert!(out.contains("__h(Text, null, \"你好 \", name)"), "{out}");
        assert!(
            out.contains("__h(Button, {onClick: () => go()}, \"点\")"),
            "{out}"
        );
    }

    #[test]
    fn jsx_fragment_spread_boolean_entities() {
        let out = t("const x = <><Card {...props} title=\"a &amp; b\" hidden /><div>裸 &lt;标签&gt;</div></>;");
        assert!(out.contains("__h(__Fragment, null,"), "{out}");
        assert!(
            out.contains("Object.assign({}, props, {title: \"a & b\", hidden: true})"),
            "{out}"
        );
        assert!(out.contains("__h(\"div\", null, \"裸 <标签>\")"), "{out}");
    }

    #[test]
    fn jsx_whitespace_and_comment_children() {
        let out = t("const x = (\n  <View>\n    第一行\n    第二行\n    {/* 注释 */}\n    <Text>x</Text>\n  </View>\n);");
        assert!(out.contains("\"第一行 第二行\""), "{out}");
        assert!(!out.contains("注释"), "{out}");
    }

    #[test]
    fn jsx_mismatched_tag_errors_with_position() {
        let err = transpile("const x = <View><Text></View>;", "main.tsx").unwrap_err();
        assert!(err.message.contains("不匹配"), "{err}");
        assert_eq!(err.line, 1);
    }

    #[test]
    fn comparison_not_jsx() {
        let out =
            t("if (a < b && c > d) { x = a < b ? 1 : 2; } const y = list.filter(n => n < 3);");
        assert!(!out.contains("__h("), "{out}");
        assert!(out.contains("a < b"), "{out}");
    }

    #[test]
    fn imports_all_forms() {
        let out = t("import def, { a, b as c, type T } from \"./mod\";\nimport * as ns from \"obnote\";\nimport \"./side\";\nimport type { X } from \"./types\";");
        assert!(
            out.contains("const __imp1 = __require(\"./mod\");"),
            "{out}"
        );
        assert!(out.contains("const def = __imp1.default;"), "{out}");
        assert!(out.contains("const {a, b: c} = __imp1;"), "{out}");
        assert!(out.contains("const ns = __require(\"obnote\");"), "{out}");
        assert!(out.contains("__require(\"./side\");"), "{out}");
        assert!(!out.contains("types"), "{out}");
    }

    #[test]
    fn bare_import_rejected() {
        let err = transpile("import React from \"react-dom\";", "main.tsx").unwrap_err();
        assert!(err.message.contains("裸模块"), "{err}");
        assert!(transpile("import { useState } from \"react\";", "m").is_ok());
    }

    #[test]
    fn exports_all_forms() {
        let out = t("export const a = 1;\nexport function f() {}\nexport { a as b };\nexport default function main() {}\nexport * from \"./re\";");
        assert!(out.contains("const a = 1;"), "{out}");
        assert!(out.contains("__exports.a = a;"), "{out}");
        assert!(out.contains("__exports.f = f;"), "{out}");
        assert!(out.contains("__exports[\"b\"] = a;"), "{out}");
        assert!(out.contains("__exports.default = main;"), "{out}");
        assert!(
            out.contains("Object.assign(__exports, __require(\"./re\"));"),
            "{out}"
        );
    }

    #[test]
    fn type_stripping_declarations() {
        let out = t("interface Props { title: string }\ntype ID = string | number;\nconst x: number = 1;\nlet y: Array<string> = [];\nfunction f(a: string, b?: number): boolean { return true; }");
        assert!(!out.contains("interface"), "{out}");
        assert!(!out.contains("type ID"), "{out}");
        assert!(out.contains("const x = 1;"), "{out}");
        assert!(out.contains("let y = [];"), "{out}");
        assert!(out.contains("function f(a, b)"), "{out}");
    }

    #[test]
    fn generics_and_casts() {
        let out = t("const [n, setN] = useState<number>(0);\nconst m = new Map<string, number>();\nconst v = (x as string).length;\nconst w = y satisfies Record<string, number>;\nconst z = maybe!.field;");
        assert!(out.contains("useState(0)"), "{out}");
        assert!(out.contains("new Map()"), "{out}");
        assert!(
            out.contains("(x ).length") || out.contains("(x).length"),
            "{out}"
        );
        assert!(out.contains("const w = y"), "{out}");
        assert!(out.contains("maybe.field"), "{out}");
    }

    #[test]
    fn arrow_annotations_and_generic_arrow() {
        let out = t("const f = (a: string, {b}: Props): number => a.length + b;\nconst id = <T,>(x: T): T => x;");
        assert!(out.contains("const f = (a, {b}) =>"), "{out}");
        assert!(out.contains("const id = (x) => x;"), "{out}");
    }

    #[test]
    fn class_members_stripped() {
        let out = t("class Foo extends Base<Props> implements Bar {\n  private count: number = 0;\n  readonly name?: string;\n  constructor(private svc: Svc) {}\n  async load(id: string): Promise<void> {}\n  get size(): number { return 1; }\n}");
        assert!(out.contains("class Foo extends Base"), "{out}");
        assert!(!out.contains("implements"), "{out}");
        assert!(out.contains("count = 0;"), "{out}");
        assert!(out.contains("name;"), "{out}");
        assert!(
            out.contains("constructor( svc)") || out.contains("constructor(svc)"),
            "{out}"
        );
        assert!(out.contains("async load(id)"), "{out}");
        assert!(out.contains("get size()"), "{out}");
    }

    #[test]
    fn object_literals_and_ternary_untouched() {
        let out = t("const o = {a: 1, b: {c: 2}};\nconst v = cond ? {x: 1} : {y: 2};\nfoo({a: 1}, b ? c : d);");
        assert!(out.contains("{a: 1, b: {c: 2}}"), "{out}");
        assert!(out.contains("cond ? {x: 1} : {y: 2}"), "{out}");
        assert!(out.contains("foo({a: 1}, b ? c : d);"), "{out}");
    }

    #[test]
    fn strings_templates_regex_untouched() {
        let out = t("const s = \"<View> not jsx\";\nconst r = /a<b>\\/c/g;\nconst tpl = `值 ${x as number} 与 ${<Text>hi</Text>}`;");
        assert!(out.contains("\"<View> not jsx\""), "{out}");
        assert!(out.contains("/a<b>\\/c/g"), "{out}");
        assert!(out.contains("${x }") || out.contains("${x}"), "{out}");
        assert!(out.contains("${__h(Text, null, \"hi\")}"), "{out}");
    }

    #[test]
    fn enum_and_namespace_and_decorator_rejected() {
        assert!(transpile("enum Color { Red }", "m").is_err());
        assert!(transpile("namespace Foo { export const x = 1; }", "m").is_err());
        assert!(transpile("@observable class Foo {}", "m").is_err());
    }

    #[test]
    fn line_numbers_preserved() {
        let out = t("interface A {\n  x: string;\n}\nconst y: number = 2;");
        let lines: Vec<&str> = out.lines().collect();
        assert!(lines[3].contains("const y = 2;"), "{out}");
    }

    #[test]
    fn task_board_like_source() {
        let out = t(r#"
import { useState, useEffect, View, Text, Checkbox } from "obnote";
interface Task { text: string; done: boolean }
obnote.views.register("main", () => {
  const [tasks, setTasks] = useState<Task[]>([]);
  useEffect(() => { obnote.vault.listNotes().then(r => setTasks([])); }, []);
  return (
    <View style={{ gap: 8 }}>
      {tasks.map((task) => (
        <Checkbox key={task.text} checked={task.done} onChange={(c) => toggle(task, c)} />
      ))}
      {tasks.length === 0 ? <Text muted>空</Text> : null}
    </View>
  );
});
"#);
        assert!(out.contains("useState([])"), "{out}");
        assert!(out.contains("__h(Checkbox,"), "{out}");
        assert!(out.contains("__h(Text, {muted: true}, \"空\")"), "{out}");
        assert!(!out.contains("interface"), "{out}");
    }

    #[test]
    fn destructuring_defaults_and_rest() {
        let out = t("function f({a = 1, ...rest}: Props, [x, y]: Pair) { return a + x; }\nconst {p, q: renamed = 2} = obj as Obj;");
        assert!(
            out.contains("function f({a = 1, ...rest}, [x, y])"),
            "{out}"
        );
        assert!(out.contains("const {p, q: renamed = 2} = obj"), "{out}");
    }

    #[test]
    fn method_and_accessor_in_object() {
        let out = t("const o = { run(x: string): void {}, get val(): number { return 1; } };");
        assert!(out.contains("run(x)"), "{out}");
        assert!(out.contains("get val()"), "{out}");
    }

    #[test]
    fn lowercase_call_generics_stripped() {
        let out = t("const a = foo<bar>(1);\nconst b = obj.method<bar>(2);\nconst c = new Foo<bar>();\nconst d = a ? foo<bar>(1) : null;\nclass E extends Base<bar> {}");
        assert!(out.contains("foo(1)"), "{out}");
        assert!(out.contains("obj.method(2)"), "{out}");
        assert!(out.contains("new Foo()"), "{out}");
        assert!(out.contains("a ? foo(1) : null"), "{out}");
        assert!(out.contains("extends Base"), "{out}");
        assert!(!out.contains("<bar>"), "{out}");
        // Spaced comparison chain stays untouched.
        let out = t("const x = a < b > (c);");
        assert!(out.contains("a < b > (c)"), "{out}");
    }

    #[test]
    fn ternary_colon_not_return_type() {
        let out = t("const a = cond ? foo(1) : null;\nconst b = cond ? foo(1) : y => y;\nconst c = cond ? <Text>x</Text> : other ? <Text>y</Text> : null;");
        assert!(out.contains("cond ? foo(1) : null"), "{out}");
        assert!(out.contains("cond ? foo(1) : y => y"), "{out}");
        assert!(
            out.contains("cond ? __h(Text, null, \"x\") : other ? __h(Text, null, \"y\") : null"),
            "{out}"
        );
        // Real return types / overloads still stripped.
        let out =
            t("const f = (x): string => x;\nfunction g(x: string): void;\nfunction g(x: any) {}");
        assert!(out.contains("const f = (x) => x;"), "{out}");
        assert!(!out.contains("function g(x);"), "{out}");
        assert!(out.contains("function g(x) {}"), "{out}");
        let out = t("const reload = async (): Promise<void> => {};");
        assert!(out.contains("async () =>"), "{out}");
    }

    #[test]
    fn type_predicate_return_stripped() {
        // Calendar plugin regression: `(f): f is string => …`
        // inside a filter call.
        let out = t("const fields = raw.filter((f): f is string => typeof f === \"string\");\nfunction isNote(x: unknown): x is Note { return true; }\nfunction assertNote(x: unknown): asserts x is Note {}");
        assert!(
            out.contains("raw.filter((f) => typeof f === \"string\")"),
            "{out}"
        );
        assert!(out.contains("function isNote(x) { return true; }"), "{out}");
        assert!(out.contains("function assertNote(x) {}"), "{out}");
        assert!(!out.contains(" is "), "{out}");
    }

    #[test]
    fn jsx_after_jsx_and_in_containers() {
        // Regression: lexing through a JSX element read `</Tag>`'s
        // slash as a regex start, swallowing the next element.
        let out = t("const a = [<Text>x</Text>, <Text>y</Text>];\nconst el = <View>{ok && <Text>deep</Text>}{a ? <Text>1</Text> : <Text>2</Text>}</View>;");
        assert_eq!(out.matches("__h(Text").count(), 5, "{out}");
        assert!(!out.contains("</Text>"), "{out}");
    }

    #[test]
    fn catch_annotation_stripped() {
        let out = t(
            "try {} catch (e: any) { log(e); }\ntry {} catch ({ message }: any) { log(message); }",
        );
        assert!(out.contains("catch (e)"), "{out}");
        assert!(out.contains("catch ({ message })"), "{out}");
    }

    #[test]
    fn param_props_and_signature_deletion() {
        let out = t("class Box { constructor(private v: number, readonly label: string) {} }\nclass Sub extends Base { constructor(private x: number) { super(); log(); } }\nabstract class Shape { abstract area(): number; }\nfunction fmt(x: string): string;\nfunction fmt(x: any) { return String(x); }");
        assert!(out.contains("this.v = v;"), "{out}");
        assert!(out.contains("this.label = label;"), "{out}");
        assert!(out.contains("super(); this.x = x;"), "{out}");
        assert!(!out.contains("area()"), "{out}");
        assert!(!out.contains("function fmt(x);"), "{out}");
        assert!(out.contains("function fmt(x)"), "{out}");
    }

    #[test]
    fn ternary_paren_expr_not_params() {
        // Regression (dogfood in tasks/ai-chat): a parenthesized
        // consequent `(expr) : else` was misread as arrow params
        // plus a return type, deleting the ternary colon and the
        // else branch. Same family: call args carrying a type
        // predicate / return-typed arrow made the outer call look
        // annotated when the call sat in a ternary consequent.
        let out = t("const a = true ? (b ?? \"fb\") : \"y\";\nconst c = true ? (v as string) : \"\";\nconst d = true ? (1 + 2) : 0;\nconst e = true ? maybe ?? (x) : 0;\nconst f = true ? raw.filter((g): g is string => typeof g === \"string\") : [];\nconst h = true ? call((): string => \"r\") : \"o\";\nconst i = true ? identity(readonly) : 0;");
        assert!(out.contains("true ? (b ?? \"fb\") : \"y\""), "{out}");
        assert!(out.contains("true ? (v ) : \"\""), "{out}");
        assert!(out.contains("true ? (1 + 2) : 0"), "{out}");
        assert!(out.contains("maybe ?? (x) : 0"), "{out}");
        assert!(
            out.contains("raw.filter((g) => typeof g === \"string\") : []"),
            "{out}"
        );
        assert!(out.contains("call(() => \"r\") : \"o\""), "{out}");
        assert!(out.contains("identity(readonly) : 0"), "{out}");
        // Real arrows in the consequent still strip return types:
        // annotated / empty / multi-param params force the arrow
        // reading; a lone unannotated paren is the else-arrow
        // reading (oxc agrees).
        let out = t("const a = true ? (x: string): string => x : (s) => s;\nconst b = true ? (): string => \"e\" : () => \"o\";\nconst c = true ? (x, y): number => x + y : (n) => n;\nconst d = true ? (7) : y => y;");
        assert!(out.contains("(x) => x : (s) => s"), "{out}");
        assert!(out.contains("() => \"e\" : () => \"o\""), "{out}");
        assert!(out.contains("(x, y) => x + y : (n) => n"), "{out}");
        assert!(out.contains("true ? (7) : y => y"), "{out}");
    }

    #[test]
    fn fixture_samples_transpile() {
        // 54-sample corpus shared with the oxc dual-run bench
        // (scripts/oxc-bench). 51 must transpile; enum/namespace/
        // decorator samples must fail with the readable errors.
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/tsx-samples");
        let mut names: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().map(|x| x == "tsx").unwrap_or(false))
            .collect();
        names.sort();
        assert_eq!(names.len(), 54, "样本数应为 54");
        // Optional: dump outputs for the oxc semantic dual-run
        // (scripts/tsx-dual-run.mjs).
        let dump_dir = std::env::var("OBNOTE_TSX_SAMPLE_OUT").ok();
        if let Some(dir) = &dump_dir {
            std::fs::create_dir_all(dir).unwrap();
        }
        let mut ok = 0;
        for path in &names {
            let src = std::fs::read_to_string(path).unwrap();
            let name = path.file_stem().unwrap().to_string_lossy().to_string();
            match transpile(&src, "main.tsx") {
                Ok(out) => {
                    ok += 1;
                    if let Some(dir) = &dump_dir {
                        std::fs::write(format!("{dir}/{name}.js"), out).unwrap();
                    }
                }
                Err(e) => assert!(
                    name.contains("unsupported"),
                    "{name} 应转译成功，却报错：{e}"
                ),
            }
        }
        assert_eq!(ok, 51);
    }

    #[test]
    fn export_default_anonymous_and_expression() {
        let out = t("export default function () { return 1; }");
        assert!(out.contains("__exports.default = function ()"), "{out}");
        let out = t("export default { a: 1 };");
        assert!(out.contains("__exports.default = { a: 1 };"), "{out}");
    }
}
