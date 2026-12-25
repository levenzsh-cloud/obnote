// Degraded stub for Quiet's paste engine (s1dashu/quiet-md @36fbe1d,
// MIT © 2026 s1dashu; upstream crates/core/src/paste.rs, 3,817 lines:
// Markdown/HTML rich paste). Not ported in this slice. Paste degrades to
// plain text: every character survives as paragraph text, only the
// Markdown structure interpretation is missing. The small pure helpers
// the editor core's typing shortcuts rely on (bare URLs, footnote
// definitions, money vs equation, equation source) are taken verbatim
// from upstream below. See THIRD_PARTY.md and src/qdoc/mod.rs.

use crate::qdoc::model::Block;

/// Which Markdown rules the paste target disables (upstream `Off`).
#[derive(Clone, Copy, Default)]
pub struct Off {
    pub bullet: bool,
    pub ordered: bool,
    pub todo: bool,
    pub quote: bool,
    pub code_divider: bool,
    /// Importing a whole file: blank lines only separate blocks, and a line
    /// holding just `![alt](src)` is an image.
    pub file: bool,
    /// A Markdown file edited as itself: an image keeps its alt text (as its caption).
    pub alt: bool,
}

/// Terminal copy detection (ANSI/agent output) is not ported: the text is
/// pasted as it stands.
pub fn terminal_text(_s: &str) -> Option<String> {
    None
}

/// Markdown paste without the Markdown parser: one text block per
/// non-blank line, blank lines separate. Nothing is dropped but the
/// interpretation; `off` (target-kind rule switches) has nothing to
/// switch off yet.
pub fn markdown_to_blocks(s: &str, _off: Off) -> Vec<Block> {
    s.lines()
        .filter(|l| !l.trim().is_empty())
        .map(Block::text)
        .collect()
}

/// Inline-Markdown paste, degraded the same way: a paragraph per line.
pub fn markdown_inline_lines(s: &str) -> Vec<Block> {
    s.lines()
        .filter(|l| !l.trim().is_empty())
        .map(Block::text)
        .collect()
}

pub fn markdown_equation_source(src: &str) -> String {
    let bytes = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    while i < src.len() {
        if bytes[i] == b'\\'
            && bytes.get(i + 1) == Some(&b'\\')
            && bytes.get(i + 2).is_some_and(u8::is_ascii_alphabetic)
        {
            out.push('\\');
            i += 2;
        } else {
            let c = src[i..].chars().next().unwrap();
            out.push(c);
            i += c.len_utf8();
        }
    }
    out
}

/// `$`…`$` around `inner` reads as two amounts, not an equation: a number after the first `$`,
/// no operator, and a space before the second (`$5 and $10`).
pub fn is_money(inner: &str) -> bool {
    inner.starts_with(|c: char| c.is_ascii_digit())
        && !is_numeric_math(inner)
        && inner.ends_with(char::is_whitespace)
}

pub fn is_numeric_math(src: &str) -> bool {
    src.contains('\\')
        || src.contains('=')
        || src.contains('+')
        || src.contains('/')
        || src.contains("×")
        || src.contains("÷")
}

/// Obsidian and GFM take: no spaces or brackets.
pub fn footnote_ref(s: &str) -> Option<(&str, usize)> {
    let body = s.strip_prefix("[^")?;
    let end = body.find(']')?;
    let id = &body[..end];
    (!id.is_empty() && !id.contains(|c: char| c.is_whitespace() || matches!(c, '[' | '^' | '\\')))
        .then_some((id, end + 3))
}

/// A footnote's definition line `[^id]: text`: its id.
pub fn footnote_def(s: &str) -> Option<&str> {
    footnote_ref(s)
        .filter(|(_, n)| s[*n..].starts_with(':'))
        .map(|(id, _)| id)
}

/// The length of the bare address `s` starts with, as read in a line's words (`https://…`, `www.…`).
pub fn bare_url(s: &str) -> Option<usize> {
    let l = s.get(..8).unwrap_or(s).to_ascii_lowercase();
    if !(l.starts_with("https://") || l.starts_with("http://") || l.starts_with("www.")) {
        return None;
    }
    // (an escape ends it: `\~` after an address is the text's `~`, as the writer escapes it)
    let escape = |k: usize| {
        s[k..].starts_with('\\') && s[k + 1..].starts_with(|c: char| c.is_ascii_punctuation())
    };
    let end = s
        .char_indices()
        .find(|&(k, c)| c.is_whitespace() || "<>\"'`".contains(c) || !c.is_ascii() || escape(k))
        .map_or(s.len(), |(k, _)| k);
    let url = s[..end].trim_end_matches(|c: char| ".,;:!?)]}*_~".contains(c));
    let host = url.splitn(2, "://").last().unwrap_or("");
    (host.len() > 3 && host.contains('.')).then_some(url.len())
}
