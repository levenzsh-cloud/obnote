//! `when` context expressions for plugin contributions (Winc P1
//! borrow: VS Code-style when clauses, ideas only).
//!
//! A contribution (command / ribbon / menu / status bar / snippet /
//! keybinding) may carry a `when` string; the host evaluates it
//! against a small, side-effect-free context snapshot and hides or
//! disables the contribution when it is false. Evaluation is pure:
//! no IO, no plugin code, unknown keys degrade to `false` (and are
//! reported by `obnote plugin check` as warnings).
//!
//! Grammar (precedence: `!` > `&&` > `||`):
//!
//! ```text
//! expr    := or
//! or      := and ("||" and)*
//! and     := unary ("&&" unary)*
//! unary   := "!" unary | "(" expr ")" | atom
//! atom    := ident (("==" | "!=") literal)? | ident "(" string ")"
//! literal := string | "null" | "true" | "false"
//! ```
//!
//! Context keys:
//! - `activeNote` — vault-relative path of the active note, or null
//! - `hasActiveNote` — bool
//! - `view` — "markdown" | "canvas" | "base" | "graph" | "plugin" | "empty"
//! - `mode` — "reading" | "livePreview" | "source" | "" (non-markdown)
//! - `editorHasSelection` — bool
//! - `vaultTrusted` — bool (restricted mode off for this vault)
//! - `noteHasTag('x')` — active note carries tag `x` (`#` optional,
//!   parent tag matches subtags: `noteHasTag('项目')` matches
//!   `#项目/子`)
//! - `noteInFolder('项目')` — active note lives under that folder

/// Snapshot of the UI context a `when` expression reads. Built by
/// the app at render/dispatch time; never persisted.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Context {
    pub active_note: Option<String>,
    pub view: String,
    pub mode: String,
    pub editor_has_selection: bool,
    pub vault_trusted: bool,
    pub note_tags: Vec<String>,
}

pub const BOOL_KEYS: &[&str] = &["hasActiveNote", "editorHasSelection", "vaultTrusted"];
pub const STRING_KEYS: &[&str] = &["activeNote", "view", "mode"];
pub const FUNC_KEYS: &[&str] = &["noteHasTag", "noteInFolder"];

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Literal {
    Str(String),
    Null,
    Bool(bool),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Atom {
    /// Bare key: truthiness (bool key, or non-null/non-empty string).
    Key(String),
    Compare {
        key: String,
        negate: bool,
        literal: Literal,
    },
    Call {
        func: String,
        arg: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Atom(Atom),
    Not(Box<Expr>),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
}

struct Parser<'a> {
    chars: Vec<char>,
    pos: usize,
    src: &'a str,
}

impl<'a> Parser<'a> {
    fn err(&self, what: &str) -> String {
        format!(
            "when 表达式在第 {} 个字符附近{what}：{:?}",
            self.pos + 1,
            self.src
        )
    }
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }
    fn skip_ws(&mut self) {
        while self.peek().map(|c| c.is_whitespace()).unwrap_or(false) {
            self.pos += 1;
        }
    }
    fn eat(&mut self, s: &str) -> bool {
        self.skip_ws();
        let want: Vec<char> = s.chars().collect();
        if self.chars.len() - self.pos >= want.len()
            && self.chars[self.pos..self.pos + want.len()] == want[..]
        {
            self.pos += want.len();
            true
        } else {
            false
        }
    }
    fn ident(&mut self) -> Result<String, String> {
        self.skip_ws();
        let start = self.pos;
        while let Some(c) = self.peek() {
            if c.is_ascii_alphanumeric() || c == '_' {
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.pos == start {
            return Err(self.err("缺少上下文键名"));
        }
        Ok(self.chars[start..self.pos].iter().collect())
    }
    fn string(&mut self) -> Result<String, String> {
        self.skip_ws();
        let quote = match self.peek() {
            Some(q @ ('\'' | '"')) => q,
            _ => return Err(self.err("需要字符串字面量（单引号或双引号）")),
        };
        self.pos += 1;
        let mut out = String::new();
        loop {
            match self.peek() {
                None => return Err(self.err("字符串未闭合")),
                Some('\\') => {
                    self.pos += 1;
                    match self.peek() {
                        Some(c) => {
                            out.push(c);
                            self.pos += 1;
                        }
                        None => return Err(self.err("字符串未闭合")),
                    }
                }
                Some(c) if c == quote => {
                    self.pos += 1;
                    return Ok(out);
                }
                Some(c) => {
                    out.push(c);
                    self.pos += 1;
                }
            }
        }
    }
    fn literal(&mut self) -> Result<Literal, String> {
        self.skip_ws();
        match self.peek() {
            Some('\'' | '"') => Ok(Literal::Str(self.string()?)),
            _ => {
                let word = self.ident()?;
                match word.as_str() {
                    "null" => Ok(Literal::Null),
                    "true" => Ok(Literal::Bool(true)),
                    "false" => Ok(Literal::Bool(false)),
                    _ => Err(self.err("比较右侧只支持字符串/null/true/false")),
                }
            }
        }
    }
    fn atom(&mut self) -> Result<Expr, String> {
        let key = self.ident()?;
        if self.eat("(") {
            let arg = self.string()?;
            if !self.eat(")") {
                return Err(self.err("函数调用缺少右括号"));
            }
            return Ok(Expr::Atom(Atom::Call { func: key, arg }));
        }
        let negate = if self.eat("==") {
            Some(false)
        } else if self.eat("!=") {
            Some(true)
        } else {
            None
        };
        match negate {
            Some(negate) => Ok(Expr::Atom(Atom::Compare {
                key,
                negate,
                literal: self.literal()?,
            })),
            None => Ok(Expr::Atom(Atom::Key(key))),
        }
    }
    fn unary(&mut self) -> Result<Expr, String> {
        self.skip_ws();
        if self.eat("!") {
            // `!=` is handled inside atom; a leading `!` here is NOT
            // unless directly followed by `=` (syntax error then).
            return Ok(Expr::Not(Box::new(self.unary()?)));
        }
        if self.eat("(") {
            let inner = self.or()?;
            if !self.eat(")") {
                return Err(self.err("缺少右括号"));
            }
            return Ok(inner);
        }
        self.atom()
    }
    fn and(&mut self) -> Result<Expr, String> {
        let mut lhs = self.unary()?;
        while self.eat("&&") {
            let rhs = self.unary()?;
            lhs = Expr::And(Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }
    fn or(&mut self) -> Result<Expr, String> {
        let mut lhs = self.and()?;
        while self.eat("||") {
            let rhs = self.and()?;
            lhs = Expr::Or(Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }
}

/// Parse a `when` expression. Syntax errors are hard errors (the
/// loader refuses the manifest, `plugin check` reports them);
/// unknown keys parse fine and degrade to false at evaluation.
pub fn parse(src: &str) -> Result<Expr, String> {
    let mut parser = Parser {
        chars: src.chars().collect(),
        pos: 0,
        src,
    };
    if src.trim().is_empty() {
        return Err("when 表达式为空".into());
    }
    let expr = parser.or()?;
    parser.skip_ws();
    if parser.pos != parser.chars.len() {
        return Err(parser.err("有多余内容"));
    }
    Ok(expr)
}

/// Keys/functions the expression references that this build does not
/// know. `plugin check` warns on these; evaluation treats them as
/// false so a typo hides the contribution instead of crashing.
pub fn unknown_keys(expr: &Expr) -> Vec<String> {
    fn walk(expr: &Expr, out: &mut Vec<String>) {
        match expr {
            Expr::Atom(Atom::Key(k)) | Expr::Atom(Atom::Compare { key: k, .. }) => {
                if !BOOL_KEYS.contains(&k.as_str()) && !STRING_KEYS.contains(&k.as_str()) {
                    out.push(k.clone());
                }
            }
            Expr::Atom(Atom::Call { func, .. }) => {
                if !FUNC_KEYS.contains(&func.as_str()) {
                    out.push(format!("{func}()"));
                }
            }
            Expr::Not(e) => walk(e, out),
            Expr::And(a, b) | Expr::Or(a, b) => {
                walk(a, out);
                walk(b, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(expr, &mut out);
    out.sort();
    out.dedup();
    out
}

impl Context {
    fn bool_key(&self, key: &str) -> Option<bool> {
        match key {
            "hasActiveNote" => Some(self.active_note.is_some()),
            "editorHasSelection" => Some(self.editor_has_selection),
            "vaultTrusted" => Some(self.vault_trusted),
            _ => None,
        }
    }
    fn string_key(&self, key: &str) -> Option<Option<&str>> {
        match key {
            "activeNote" => Some(self.active_note.as_deref()),
            "view" => Some(Some(self.view.as_str())),
            "mode" => Some(Some(self.mode.as_str())),
            _ => None,
        }
    }
    fn eval_atom(&self, atom: &Atom) -> bool {
        match atom {
            Atom::Key(key) => {
                if let Some(b) = self.bool_key(key) {
                    b
                } else if let Some(s) = self.string_key(key) {
                    s.map(|v| !v.is_empty()).unwrap_or(false)
                } else {
                    false
                }
            }
            Atom::Compare {
                key,
                negate,
                literal,
            } => {
                let equal = match literal {
                    Literal::Null => self.string_key(key).map(|s| s.is_none()).unwrap_or(false),
                    Literal::Bool(want) => self.bool_key(key).map(|b| b == *want).unwrap_or(false),
                    Literal::Str(want) => self
                        .string_key(key)
                        .and_then(|s| s)
                        .map(|v| v == want)
                        .unwrap_or(false),
                };
                equal != *negate
            }
            Atom::Call { func, arg } => match func.as_str() {
                "noteHasTag" => {
                    let want = arg.trim_start_matches('#');
                    self.note_tags.iter().any(|tag| {
                        let tag = tag.trim_start_matches('#');
                        tag == want
                            || tag
                                .strip_prefix(want)
                                .map(|rest| rest.starts_with('/'))
                                .unwrap_or(false)
                    })
                }
                "noteInFolder" => {
                    let folder = arg.trim_matches('/');
                    self.active_note
                        .as_deref()
                        .map(|rel| {
                            !folder.is_empty()
                                && rel
                                    .strip_prefix(folder)
                                    .map(|rest| rest.starts_with('/'))
                                    .unwrap_or(false)
                        })
                        .unwrap_or(false)
                }
                _ => false,
            },
        }
    }
    pub fn eval(&self, expr: &Expr) -> bool {
        match expr {
            Expr::Atom(atom) => self.eval_atom(atom),
            Expr::Not(e) => !self.eval(e),
            Expr::And(a, b) => self.eval(a) && self.eval(b),
            Expr::Or(a, b) => self.eval(a) || self.eval(b),
        }
    }
}

/// Convenience for contribution filtering: no `when` = always
/// visible; unparseable = hidden (loader rejects those manifests
/// up front, this is only a defensive fallback).
pub fn visible(when: Option<&str>, ctx: &Context) -> bool {
    match when {
        None => true,
        Some(src) => parse(src).map(|e| ctx.eval(&e)).unwrap_or(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> Context {
        Context {
            active_note: Some("项目/周报.md".into()),
            view: "markdown".into(),
            mode: "livePreview".into(),
            editor_has_selection: true,
            vault_trusted: false,
            note_tags: vec!["项目/子".into(), "周报".into()],
        }
    }

    fn eval(src: &str) -> bool {
        ctx().eval(&parse(src).unwrap())
    }

    #[test]
    fn atoms_and_comparisons() {
        assert!(eval("hasActiveNote"));
        assert!(eval("activeNote != null"));
        assert!(!eval("activeNote == null"));
        assert!(eval("activeNote == '项目/周报.md'"));
        assert!(eval("view == 'markdown'"));
        assert!(!eval("view == 'canvas'"));
        assert!(eval("mode != 'reading'"));
        assert!(eval("editorHasSelection"));
        assert!(eval("editorHasSelection == true"));
        assert!(!eval("vaultTrusted"));
        assert!(eval("vaultTrusted == false"));
        assert!(eval("noteHasTag('项目')")); // parent matches subtag
        assert!(eval("noteHasTag('#周报')"));
        assert!(!eval("noteHasTag('项目x')"));
        assert!(eval("noteInFolder('项目')"));
        assert!(!eval("noteInFolder('项')"));
    }

    #[test]
    fn precedence_parens_and_not() {
        // && binds tighter than ||.
        assert!(eval("vaultTrusted || hasActiveNote && editorHasSelection"));
        assert!(!eval("(vaultTrusted || hasActiveNote) && vaultTrusted"));
        assert!(eval("!vaultTrusted"));
        assert!(eval("!!hasActiveNote"));
        assert!(eval("!(view == 'canvas')"));
        assert!(eval(
            "hasActiveNote && (view == 'markdown' || view == 'canvas')"
        ));
    }

    #[test]
    fn unknown_keys_degrade_to_false_and_are_reported() {
        assert!(!eval("noSuchKey"));
        assert!(!eval("noSuchKey == 'x'"));
        assert!(!eval("noSuchFn('x')"));
        assert!(eval("!noSuchKey && hasActiveNote"));
        let expr = parse("noSuchKey || otherFn('a') && hasActiveNote").unwrap();
        assert_eq!(unknown_keys(&expr), vec!["noSuchKey", "otherFn()"]);
        assert!(unknown_keys(&parse("hasActiveNote && noteHasTag('x')").unwrap()).is_empty());
    }

    #[test]
    fn syntax_errors_are_reported() {
        for bad in [
            "",
            "hasActiveNote &&",
            "(hasActiveNote",
            "view ==",
            "view == markdown",
            "noteHasTag(项目)",
            "hasActiveNote extra",
            "&& hasActiveNote",
            "view == 'markdown",
        ] {
            assert!(parse(bad).is_err(), "{bad:?} should not parse");
        }
    }

    #[test]
    fn empty_context() {
        let empty = Context::default();
        assert!(visible(None, &empty));
        assert!(!visible(Some("hasActiveNote"), &empty));
        assert!(visible(Some("activeNote == null"), &empty));
        assert!(!visible(Some("not a valid !! expr"), &empty));
    }
}
