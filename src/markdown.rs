//! A small Markdown block/inline parser producing a render model.
//!
//! S0 scope: headings, paragraphs, lists (incl. task items), blockquotes,
//! Obsidian callouts, fenced code, tables, rules, frontmatter properties,
//! and inline bold/italic/code/highlight/wikilinks/tags. This is a reading
//! view model, not yet a Live Preview editor.

use crate::vault::split_frontmatter;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub highlight: bool,
    /// Wikilink target if this span is a `[[link]]`, or the URL for
    /// `[label](url)` / bare URLs (see `external`).
    pub link: Option<String>,
    /// True when `link` is an external URL (http/https/mailto),
    /// false for wikilinks / vault-relative markdown links.
    pub external: bool,
    pub tag: bool,
    /// LaTeX 公式 span（text 为渲染后的 Unicode 形态）。
    pub math: bool,
}

impl Span {
    fn plain(text: impl Into<String>) -> Self {
        Span {
            text: text.into(),
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Properties(Vec<(String, String)>),
    Heading {
        level: usize,
        spans: Vec<Span>,
        line: usize,
    },
    Paragraph(Vec<Span>),
    ListItem {
        indent: usize,
        ordered: Option<String>,
        checked: Option<bool>,
        spans: Vec<Span>,
        /// 0-based source line (full content) for task write-back.
        line: usize,
    },
    Quote(Vec<Span>),
    Callout {
        kind: String,
        title: String,
        body: Vec<Vec<Span>>,
    },
    Code {
        lang: String,
        text: String,
    },
    Table {
        headers: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    Rule,
    /// Standalone embed line: `![[target]]` or `![[target|300]]`
    /// (image / .base / note embed; width from the `|N` suffix).
    Embed {
        target: String,
        width: Option<f32>,
    },
    /// Standalone Markdown image line: `![alt](src)`.
    Image {
        alt: String,
        src: String,
    },
}

pub fn parse(content: &str) -> Vec<Block> {
    let (props, body) = split_frontmatter(content);
    let line_base = content[..content.len() - body.len()].matches('\n').count();
    let mut blocks = Vec::new();
    if !props.is_empty() {
        blocks.push(Block::Properties(props));
    }
    let lines: Vec<&str> = body.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();
        if trimmed.is_empty() {
            i += 1;
            continue;
        }
        // fenced code
        if let Some(lang) = trimmed.strip_prefix("```") {
            let lang = lang.trim().to_string();
            let mut text = String::new();
            i += 1;
            while i < lines.len() && !lines[i].trim().starts_with("```") {
                text.push_str(lines[i]);
                text.push('\n');
                i += 1;
            }
            i += 1; // closing fence
            blocks.push(Block::Code {
                lang,
                text: text.trim_end_matches('\n').to_string(),
            });
            continue;
        }
        // standalone embed / image line
        if let Some(block) = parse_embed_line(trimmed) {
            blocks.push(block);
            i += 1;
            continue;
        }
        // heading
        let level = trimmed.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&level) && trimmed[level..].starts_with(' ') {
            blocks.push(Block::Heading {
                level,
                spans: parse_inline(trimmed[level..].trim()),
                line: line_base + i,
            });
            i += 1;
            continue;
        }
        // rule
        if trimmed == "---" || trimmed == "***" {
            blocks.push(Block::Rule);
            i += 1;
            continue;
        }
        // table: header row followed by | --- | separator
        if trimmed.starts_with('|')
            && i + 1 < lines.len()
            && lines[i + 1].trim().starts_with('|')
            && lines[i + 1].contains("---")
        {
            let headers = split_row(trimmed);
            let mut rows = Vec::new();
            i += 2;
            while i < lines.len() && lines[i].trim().starts_with('|') {
                rows.push(split_row(lines[i].trim()));
                i += 1;
            }
            blocks.push(Block::Table { headers, rows });
            continue;
        }
        // blockquote / callout
        if trimmed.starts_with('>') {
            let mut quote_lines = Vec::new();
            while i < lines.len() && lines[i].trim().starts_with('>') {
                quote_lines.push(lines[i].trim().trim_start_matches('>').trim().to_string());
                i += 1;
            }
            if let Some(first) = quote_lines.first() {
                if let Some(rest) = first.strip_prefix("[!") {
                    if let Some(close) = rest.find(']') {
                        let kind = rest[..close].to_lowercase();
                        let title = rest[close + 1..].trim().to_string();
                        let body = quote_lines[1..].iter().map(|l| parse_inline(l)).collect();
                        blocks.push(Block::Callout {
                            kind,
                            title: if title.is_empty() {
                                "提示".to_string()
                            } else {
                                title
                            },
                            body,
                        });
                        continue;
                    }
                }
            }
            blocks.push(Block::Quote(parse_inline(&quote_lines.join(" "))));
            continue;
        }
        // list item
        if let Some(mut item) = parse_list_item(line) {
            if let Block::ListItem { line: l, .. } = &mut item {
                *l = line_base + i;
            }
            blocks.push(item);
            i += 1;
            continue;
        }
        // paragraph: gather until blank line or block start.
        // Capped at 100 lines per block so a blank-line-free long
        // document still virtualizes in reading mode (a small
        // paragraph gap appears every 100 lines there).
        let mut para = vec![trimmed.to_string()];
        i += 1;
        while i < lines.len() && para.len() < 100 {
            let next = lines[i].trim();
            if next.is_empty()
                || next.starts_with('#')
                || next.starts_with('>')
                || next.starts_with("```")
                || parse_list_item(lines[i]).is_some()
            {
                break;
            }
            para.push(next.to_string());
            i += 1;
        }
        blocks.push(Block::Paragraph(parse_inline(&para.join(""))));
    }
    blocks
}

fn parse_embed_line(trimmed: &str) -> Option<Block> {
    if let Some(rest) = trimmed.strip_prefix("![[") {
        let inner = rest.strip_suffix("]]")?;
        let (target, width) = match inner.split_once('|') {
            Some((t, w)) => (t.trim().to_string(), w.trim().parse::<f32>().ok()),
            None => (inner.trim().to_string(), None),
        };
        if target.is_empty() {
            return None;
        }
        return Some(Block::Embed { target, width });
    }
    if let Some(rest) = trimmed.strip_prefix("![") {
        let (alt, rest) = rest.split_once("](")?;
        let src = rest.strip_suffix(')')?.trim();
        let src = src
            .strip_prefix('<')
            .and_then(|s| s.strip_suffix('>'))
            .unwrap_or(src);
        // Drop an optional "title" part.
        let src = src.split_whitespace().next().unwrap_or("");
        if src.is_empty() {
            return None;
        }
        return Some(Block::Image {
            alt: alt.to_string(),
            src: src.to_string(),
        });
    }
    None
}

fn split_row(row: &str) -> Vec<String> {
    row.trim_matches('|')
        .split('|')
        .map(|c| c.trim().to_string())
        .collect()
}

fn parse_list_item(line: &str) -> Option<Block> {
    let indent = line.len() - line.trim_start().len();
    let trimmed = line.trim_start();
    let (ordered, rest) = if let Some(rest) = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
    {
        (None, rest)
    } else {
        let digits: String = trimmed.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() {
            return None;
        }
        let rest = trimmed[digits.len()..].strip_prefix(". ")?;
        (Some(format!("{digits}.")), rest)
    };
    let (checked, rest) = if let Some(r) = rest.strip_prefix("[ ] ") {
        (Some(false), r)
    } else if let Some(r) = rest
        .strip_prefix("[x] ")
        .or_else(|| rest.strip_prefix("[X] "))
    {
        (Some(true), r)
    } else {
        (None, rest)
    };
    Some(Block::ListItem {
        indent: indent / 2,
        ordered,
        checked,
        spans: parse_inline(rest),
        line: 0,
    })
}

pub fn is_external_url(url: &str) -> bool {
    url.starts_with("http://")
        || url.starts_with("https://")
        || url.starts_with("mailto:")
        || url.starts_with("obsidian://")
}

/// Inline parsing: **bold**, *italic*, `code`, ==highlight==, [[link|alias]],
/// #tag. Deliberately small; nested emphasis beyond bold is out of S0 scope.
pub fn parse_inline(text: &str) -> Vec<Span> {
    // Byte-indexed scan (the previous char-indexed version built
    // `rest` String per char: O(n^2) on long paragraphs, which
    // froze reading mode on a 10k-line note). Marker searches are
    // capped at 8KiB so unmatched markers stay linear too; an
    // inline span longer than that renders as plain text.
    const MARKER_WINDOW: usize = 8192;
    fn find_capped(haystack: &str, needle: &str) -> Option<usize> {
        let mut end = haystack.len().min(MARKER_WINDOW);
        while end > 0 && !haystack.is_char_boundary(end) {
            end -= 1;
        }
        haystack[..end].find(needle)
    }
    fn prev_char(text: &str, i: usize) -> Option<char> {
        text[..i].chars().next_back()
    }
    let mut spans = Vec::new();
    let mut buf = String::new();
    let mut i = 0usize;
    macro_rules! flush {
        () => {
            if !buf.is_empty() {
                spans.push(Span::plain(std::mem::take(&mut buf)));
            }
        };
    }
    while i < text.len() {
        let rest = &text[i..];
        let ch = rest.chars().next().unwrap();
        if let Some(after) = rest.strip_prefix("[[") {
            if let Some(end) = find_capped(after, "]]") {
                let inner = &after[..end];
                let (target, label) = match inner.split_once('|') {
                    Some((t, l)) => (t.trim(), l.trim()),
                    None => (inner.trim(), inner.trim()),
                };
                flush!();
                spans.push(Span {
                    text: label.to_string(),
                    link: Some(target.to_string()),
                    ..Default::default()
                });
                i += 2 + end + 2;
                continue;
            }
        }
        if let Some(after) = rest.strip_prefix("**") {
            if let Some(end) = find_capped(after, "**") {
                flush!();
                spans.push(Span {
                    text: after[..end].to_string(),
                    bold: true,
                    ..Default::default()
                });
                i += 2 + end + 2;
                continue;
            }
        }
        if let Some(after) = rest.strip_prefix("==") {
            if let Some(end) = find_capped(after, "==") {
                flush!();
                spans.push(Span {
                    text: after[..end].to_string(),
                    highlight: true,
                    ..Default::default()
                });
                i += 2 + end + 2;
                continue;
            }
        }
        if ch == '$' {
            let delim = if rest.starts_with("$$") { "$$" } else { "$" };
            if let Some(end) = find_capped(&rest[delim.len()..], delim) {
                let inner = &rest[delim.len()..delim.len() + end];
                // 防货币误判：公式不以空格开头结尾，且含字母/命令/上下标。
                if !inner.is_empty()
                    && !inner.starts_with(char::is_whitespace)
                    && !inner.ends_with(char::is_whitespace)
                    && inner
                        .chars()
                        .any(|c| c.is_alphabetic() || "\\^_{}".contains(c))
                {
                    flush!();
                    spans.push(Span {
                        text: crate::latex::inline_label(inner),
                        italic: true,
                        math: true,
                        ..Default::default()
                    });
                    i += delim.len() + end + delim.len();
                    continue;
                }
            }
        }
        if ch == '`' {
            if let Some(end) = find_capped(&rest[1..], "`") {
                flush!();
                spans.push(Span {
                    text: rest[1..1 + end].to_string(),
                    code: true,
                    ..Default::default()
                });
                i += 1 + end + 1;
                continue;
            }
        }
        if ch == '*' && !rest.starts_with("**") {
            if let Some(end) = find_capped(&rest[1..], "*") {
                if end > 0 {
                    flush!();
                    spans.push(Span {
                        text: rest[1..1 + end].to_string(),
                        italic: true,
                        ..Default::default()
                    });
                    i += 1 + end + 1;
                    continue;
                }
            }
        }
        // [label](url) markdown link (not image: `![` handled by caller
        // for standalone lines; inline images degrade to a link span).
        if ch == '[' && prev_char(text, i) != Some('[') {
            if let Some(close) = find_capped(rest, "](") {
                if close > 1 {
                    if let Some(end) = find_capped(&rest[close + 2..], ")") {
                        let label = &rest[1..close];
                        let url = rest[close + 2..close + 2 + end]
                            .trim()
                            .trim_matches(|c| c == '<' || c == '>')
                            .split_whitespace()
                            .next()
                            .unwrap_or("");
                        if !url.is_empty() {
                            flush!();
                            spans.push(Span {
                                text: label.to_string(),
                                link: Some(url.to_string()),
                                external: is_external_url(url),
                                ..Default::default()
                            });
                            i += close + 2 + end + 1;
                            continue;
                        }
                    }
                }
            }
        }
        // Bare URL
        if (rest.starts_with("https://") || rest.starts_with("http://"))
            && prev_char(text, i).is_none_or(|c| c.is_whitespace() || c == '(')
        {
            let url_end = rest
                .find(|c: char| c.is_whitespace() || c == '<' || c == '>')
                .unwrap_or(rest.len());
            let url = rest[..url_end]
                .trim_end_matches(|c| matches!(c, '.' | ',' | ';' | ')' | '。' | '，'));
            if url.len() > 8 {
                flush!();
                spans.push(Span {
                    text: url.to_string(),
                    link: Some(url.to_string()),
                    external: true,
                    ..Default::default()
                });
                i += url.len();
                continue;
            }
        }
        if ch == '#'
            && prev_char(text, i).is_none_or(|c| c.is_whitespace())
            && rest[1..]
                .chars()
                .next()
                .is_some_and(|c| c.is_alphanumeric())
        {
            let tag_end = rest[1..]
                .find(|c: char| !(c.is_alphanumeric() || c == '-' || c == '_' || c == '/'))
                .map(|p| p + 1)
                .unwrap_or(rest.len());
            let tag = &rest[1..tag_end];
            if !tag.is_empty() {
                flush!();
                spans.push(Span {
                    text: format!("#{tag}"),
                    tag: true,
                    ..Default::default()
                });
                i += tag_end;
                continue;
            }
        }
        buf.push(ch);
        i += ch.len_utf8();
    }
    flush!();
    spans
}

/// One Live Preview widget block: source lines `start..=end`
/// render as `block` while the caret is outside, as source while
/// the caret is inside (Obsidian LP behaviour for tables,
/// callouts, fenced code and embeds/images).
#[derive(Debug, Clone, PartialEq)]
pub struct LpWidget {
    pub start: usize,
    pub end: usize,
    pub block: Block,
}

/// Detect LP widget blocks in raw source lines. Frontmatter is
/// skipped (the properties panel owns it). Plugin-handled code
/// languages are the caller's concern: every fenced block is
/// reported, the editor prefers the plugin schema when present.
pub fn lp_widgets(lines: &[&str]) -> Vec<LpWidget> {
    let mut out = Vec::new();
    let mut i = 0usize;
    // Skip frontmatter.
    if lines.first().map(|l| l.trim()) == Some("---") {
        if let Some(close) = lines[1..].iter().position(|l| l.trim() == "---") {
            i = close + 2;
        }
    }
    while i < lines.len() {
        let trimmed = lines[i].trim();
        // Fenced code.
        if let Some(lang) = trimmed.strip_prefix("```") {
            let lang = lang.trim().to_string();
            let mut j = i + 1;
            let mut text = String::new();
            while j < lines.len() && !lines[j].trim().starts_with("```") {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(lines[j]);
                j += 1;
            }
            if j < lines.len() {
                out.push(LpWidget {
                    start: i,
                    end: j,
                    block: Block::Code { lang, text },
                });
                i = j + 1;
                continue;
            }
            break;
        }
        // Table: header row + separator row + body rows.
        if trimmed.starts_with('|')
            && i + 1 < lines.len()
            && is_table_separator(lines[i + 1].trim())
        {
            let headers = split_table_row(trimmed);
            let mut rows = Vec::new();
            let mut j = i + 2;
            while j < lines.len() && lines[j].trim().starts_with('|') {
                rows.push(split_table_row(lines[j].trim()));
                j += 1;
            }
            out.push(LpWidget {
                start: i,
                end: j - 1,
                block: Block::Table { headers, rows },
            });
            i = j;
            continue;
        }
        // Callout: consecutive `>` lines whose first is `[!kind]`.
        if trimmed.starts_with('>') {
            let mut j = i;
            let mut quote_lines = Vec::new();
            while j < lines.len() && lines[j].trim().starts_with('>') {
                quote_lines.push(lines[j].trim().trim_start_matches('>').trim().to_string());
                j += 1;
            }
            if let Some(first) = quote_lines.first() {
                if let Some(rest) = first.strip_prefix("[!") {
                    if let Some(close) = rest.find(']') {
                        let kind = rest[..close].to_lowercase();
                        let title = rest[close + 1..].trim().to_string();
                        let body = quote_lines[1..].iter().map(|l| parse_inline(l)).collect();
                        out.push(LpWidget {
                            start: i,
                            end: j - 1,
                            block: Block::Callout {
                                kind,
                                title: if title.is_empty() {
                                    "提示".to_string()
                                } else {
                                    title
                                },
                                body,
                            },
                        });
                        i = j;
                        continue;
                    }
                }
            }
            i = j;
            continue;
        }
        // Standalone embed / image line.
        if let Some(block) = parse_embed_line(trimmed) {
            out.push(LpWidget {
                start: i,
                end: i,
                block,
            });
        }
        i += 1;
    }
    out
}

fn is_table_separator(line: &str) -> bool {
    line.starts_with('|')
        && line.trim_matches('|').split('|').all(|cell| {
            let cell = cell.trim().trim_matches(':');
            cell.len() >= 3 && cell.chars().all(|c| c == '-')
        })
}

fn split_table_row(line: &str) -> Vec<String> {
    line.trim()
        .trim_start_matches('|')
        .trim_end_matches('|')
        .split('|')
        .map(|c| c.trim().to_string())
        .collect()
}

/// Basic syntax-highlight token kinds for fenced code (reading +
/// LP widget). Deliberately small: keywords, strings, comments,
/// numbers — enough to read as highlighted code without a full
/// grammar per language.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeToken {
    Keyword,
    Str,
    Comment,
    Number,
}

const CODE_KEYWORDS: &[&str] = &[
    "fn",
    "let",
    "mut",
    "pub",
    "struct",
    "enum",
    "impl",
    "trait",
    "for",
    "in",
    "if",
    "else",
    "match",
    "return",
    "const",
    "static",
    "use",
    "mod",
    "async",
    "await",
    "move",
    "ref",
    "self",
    "Self",
    "true",
    "false",
    "None",
    "Some",
    "Ok",
    "Err",
    "function",
    "var",
    "class",
    "extends",
    "new",
    "typeof",
    "instanceof",
    "void",
    "int",
    "float",
    "double",
    "bool",
    "char",
    "public",
    "private",
    "protected",
    "final",
    "def",
    "import",
    "from",
    "as",
    "pass",
    "lambda",
    "with",
    "try",
    "except",
    "raise",
    "yield",
    "global",
    "print",
    "package",
    "go",
    "defer",
    "chan",
    "interface",
    "type",
    "switch",
    "case",
    "break",
    "continue",
    "while",
    "do",
    "then",
    "end",
    "local",
    "nil",
];

/// Tokenize `text` into highlight ranges (byte ranges, sorted,
/// non-overlapping). `lang` only picks the comment syntax family.
pub fn highlight_code(lang: &str, text: &str) -> Vec<(std::ops::Range<usize>, CodeToken)> {
    let hash_comments = matches!(
        lang,
        "python"
            | "py"
            | "sh"
            | "bash"
            | "shell"
            | "zsh"
            | "ruby"
            | "rb"
            | "yaml"
            | "yml"
            | "toml"
            | "perl"
            | "r"
    );
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        // Comments. Byte-slice checks only: `i` walks byte by byte
        // and may sit inside a multibyte char (Chinese code comments
        // crashed here), so never slice `text[i..]` unguarded.
        if (!hash_comments && bytes[i..].starts_with(b"//")) || (hash_comments && b == b'#') {
            let end = bytes[i..]
                .iter()
                .position(|&c| c == b'\n')
                .map(|p| i + p)
                .unwrap_or(text.len());
            out.push((i..end, CodeToken::Comment));
            i = end;
            continue;
        }
        if !hash_comments && bytes[i..].starts_with(b"/*") {
            let end = bytes[i + 2..]
                .windows(2)
                .position(|w| w == b"*/")
                .map(|p| i + 2 + p + 2)
                .unwrap_or(text.len());
            out.push((i..end, CodeToken::Comment));
            i = end;
            continue;
        }
        // Strings (single/double/backtick, no newline crossing
        // except backtick template literals).
        if b == b'"' || b == b'\'' || b == b'`' {
            let quote = b;
            let mut j = i + 1;
            while j < bytes.len() {
                if bytes[j] == b'\\' {
                    // Skip the escaped char whole (may be multibyte).
                    j += 1 + text[j + 1..].chars().next().map_or(1, char::len_utf8);
                    continue;
                }
                if bytes[j] == quote {
                    j += 1;
                    break;
                }
                if bytes[j] == b'\n' && quote != b'`' {
                    break;
                }
                j += 1;
            }
            out.push((i..j.min(text.len()), CodeToken::Str));
            i = j;
            continue;
        }
        // Numbers.
        if b.is_ascii_digit()
            && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_'))
        {
            let mut j = i;
            while j < bytes.len()
                && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'.' || bytes[j] == b'_')
            {
                j += 1;
            }
            out.push((i..j, CodeToken::Number));
            i = j;
            continue;
        }
        // Identifiers / keywords.
        if b.is_ascii_alphabetic() || b == b'_' {
            let mut j = i;
            while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                j += 1;
            }
            if CODE_KEYWORDS.contains(&&text[i..j]) {
                out.push((i..j, CodeToken::Keyword));
            }
            i = j;
            continue;
        }
        // Advance a whole char so `i` always stays on a boundary.
        i += text[i..].chars().next().map_or(1, char::len_utf8);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_inline_long_paragraph_is_linear_and_correct() {
        // Regression: parse_inline used to rebuild `rest` per char
        // (O(n^2)); a 10k-line blank-line-free note froze reading.
        let line = "正文 **粗体** 与 [[双链]] 和 `代码` 及 #标签 混合。";
        let text = line.repeat(5000);
        let spans = parse_inline(&text);
        assert_eq!(spans.iter().filter(|s| s.bold).count(), 5000);
        assert_eq!(
            spans
                .iter()
                .filter(|s| s.link.as_deref() == Some("双链"))
                .count(),
            5000
        );
        assert_eq!(spans.iter().filter(|s| s.code).count(), 5000);
        // Unmatched markers stay plain and terminate.
        let spans = parse_inline(&"*未闭合 ".repeat(2000));
        assert!(!spans.is_empty());
    }

    #[test]
    fn long_paragraph_chunks_into_blocks() {
        let md = (0..250)
            .map(|i| format!("第 {i} 行正文"))
            .collect::<Vec<_>>()
            .join("\n");
        let blocks = parse(&md);
        assert_eq!(blocks.len(), 3);
        assert!(blocks.iter().all(|b| matches!(b, Block::Paragraph(_))));
    }

    #[test]
    fn parses_blocks_and_inline() {
        let md = "---\ntags: [a]\n---\n# 标题\n\n正文 **粗体** 与 [[双链|别名]] 和 #标签。\n\n- [x] 已完成\n- 普通项\n\n> [!tip] 提示\n> 内容\n\n```rust\nfn main() {}\n```\n\n| 列 | 值 |\n| --- | --- |\n| a | b |\n";
        let blocks = parse(md);
        assert!(matches!(blocks[0], Block::Properties(_)));
        assert!(matches!(blocks[1], Block::Heading { level: 1, .. }));
        let Block::Paragraph(spans) = &blocks[2] else {
            panic!("expected paragraph, got {:?}", blocks[2]);
        };
        assert!(spans.iter().any(|s| s.bold && s.text == "粗体"));
        assert!(spans
            .iter()
            .any(|s| s.link.as_deref() == Some("双链") && s.text == "别名"));
        assert!(spans.iter().any(|s| s.tag));
        assert!(matches!(
            blocks[3],
            Block::ListItem {
                checked: Some(true),
                ..
            }
        ));
        assert!(matches!(&blocks[5], Block::Callout { kind, .. } if kind == "tip"));
        assert!(matches!(&blocks[6], Block::Code { lang, .. } if lang == "rust"));
        assert!(matches!(&blocks[7], Block::Table { .. }));
        // External / markdown links + source lines.
        let blocks =
            parse("# T\n\n见 [官网](https://example.com) 与 https://a.b/c。\n\n- [ ] 任务\n");
        let Block::Paragraph(spans) = &blocks[1] else {
            panic!()
        };
        assert!(spans.iter().any(|s| s.external
            && s.link.as_deref() == Some("https://example.com")
            && s.text == "官网"));
        assert!(spans
            .iter()
            .any(|s| s.external && s.link.as_deref() == Some("https://a.b/c")));
        assert!(matches!(
            &blocks[2],
            Block::ListItem {
                checked: Some(false),
                line: 4,
                ..
            }
        ));
        assert!(matches!(&blocks[0], Block::Heading { line: 0, .. }));
    }
    #[test]
    fn lp_widgets_detect_blocks() {
        let md = "---\ntags: [a]\n---\n# T\n\n| 列 | 值 |\n| --- | --- |\n| a | b |\n\n> [!warning] 注意\n> 内容\n\n```rust\nfn main() {}\n```\n\n![[架构图.svg|300]]\n\n正文\n";
        let lines: Vec<&str> = md.split('\n').collect();
        let widgets = lp_widgets(&lines);
        assert_eq!(widgets.len(), 4, "{widgets:?}");
        assert!(
            matches!(&widgets[0].block, Block::Table { headers, rows } if headers.len() == 2 && rows.len() == 1)
        );
        assert_eq!((widgets[0].start, widgets[0].end), (5, 7));
        assert!(
            matches!(&widgets[1].block, Block::Callout { kind, title, .. } if kind == "warning" && title == "注意")
        );
        assert!(matches!(&widgets[2].block, Block::Code { lang, .. } if lang == "rust"));
        assert!(
            matches!(&widgets[3].block, Block::Embed { target, width } if target == "架构图.svg" && *width == Some(300.))
        );
        // Plain quote and unclosed fence are not widgets.
        let lines: Vec<&str> = "> 普通引用\n\n```rust\nfn x() {}\n".split('\n').collect();
        assert!(lp_widgets(&lines).is_empty());
    }

    #[test]
    fn highlight_code_tokens() {
        let code = "fn main() { let s = \"hi // not comment\"; // note\n let n = 42; }";
        let toks = highlight_code("rust", code);
        assert!(toks
            .iter()
            .any(|(r, k)| *k == CodeToken::Keyword && &code[r.clone()] == "fn"));
        assert!(toks
            .iter()
            .any(|(r, k)| *k == CodeToken::Str && code[r.clone()].contains("not comment")));
        assert!(toks
            .iter()
            .any(|(r, k)| *k == CodeToken::Comment && &code[r.clone()] == "// note"));
        assert!(toks
            .iter()
            .any(|(r, k)| *k == CodeToken::Number && &code[r.clone()] == "42"));
        let py = highlight_code("python", "def f(): # hi\n return 'x'");
        assert!(py.iter().any(|(_, k)| *k == CodeToken::Comment));
        assert!(py.iter().any(|(_, k)| *k == CodeToken::Keyword));
    }

    #[test]
    fn highlight_code_chinese_no_boundary_panic() {
        // Regression (Mac crash 2026-12-24): byte-wise walk sliced
        // text[i..] inside '标' (bytes 2..5) and aborted the app.
        let code = "标题变量 = \"值\\\\标\"; // 中文注释\n/* 块注释标 */ let 数量 = 42; 🎉";
        for lang in ["rust", "python", ""] {
            let toks = highlight_code(lang, code);
            for (r, _) in &toks {
                assert!(code.is_char_boundary(r.start) && code.is_char_boundary(r.end));
                let _ = &code[r.clone()];
            }
        }
        let toks = highlight_code("rust", code);
        assert!(toks
            .iter()
            .any(|(r, k)| *k == CodeToken::Comment && code[r.clone()].contains("中文注释")));
        assert!(toks
            .iter()
            .any(|(r, k)| *k == CodeToken::Number && &code[r.clone()] == "42"));
        // Whole-note path: Chinese heading + fenced code with Chinese.
        let md = "# 标题\n\n```rust\nlet 标 = 1; // 注释\n```\n";
        assert!(!parse(md).is_empty());
    }

    #[test]
    fn inline_math_span() {
        let spans = parse_inline(r"质能 $E = mc^2$ 与 $$\frac{a}{b}$$，价格 $5 和 $10 不算");
        let math: Vec<_> = spans.iter().filter(|s| s.math).collect();
        assert_eq!(math.len(), 2, "{spans:?}");
        assert_eq!(math[0].text, "E=mc²");
        assert_eq!(math[1].text, "(a)/(b)");
    }
}
