//! Blocks → clipboard HTML: copying out of a rich document puts plain
//! text plus an HTML flavor on the clipboard, so pasting into Feishu /
//! Word / a browser keeps headings, lists, tables and inline marks.
//! Plain tags with inline styles (what those apps keep); everything
//! user-derived is escaped, links only http(s)/mailto. The CF_HTML
//! envelope (Windows) follows the same shape Quiet writes
//! (s1dashu/quiet-md, MIT); the block walk is ours, sized to what
//! `qdoc::paste::html_to_blocks` reads back.

use crate::qdoc::model::{Align, Block, BlockKind, RichText};
use crate::qdoc::palette;
use std::fmt::Write as _;

fn esc(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
}

fn rgba_hex(c: palette::Rgba) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b)
}

fn link_ok(href: &str) -> bool {
    let h = href.trim();
    h.starts_with("https://") || h.starts_with("http://") || h.starts_with("mailto:")
}

fn inline(rt: &RichText, out: &mut String) {
    for (range, marks) in rt.spans() {
        let seg = &rt.text[range];
        if let Some(inline) = &marks.inline {
            if let Some(src) = inline.equation() {
                let _ = write!(out, "<span data-latex=\"{}\">$", {
                    let mut e = String::new();
                    esc(src, &mut e);
                    e
                });
                esc(src, out);
                out.push_str("$</span>");
                continue;
            }
            // Other inline objects (mentions, buttons): their text only.
            esc(&seg.replace('\u{fffc}', ""), out);
            continue;
        }
        let mut open = String::new();
        let mut close = String::new();
        if let Some(href) = marks.link.as_deref().filter(|h| link_ok(h)) {
            open.push_str("<a href=\"");
            esc(href, &mut open);
            open.push_str("\">");
            close.insert_str(0, "</a>");
        }
        let mut style = String::new();
        if let Some(c) = &marks.text_color {
            if let Some(rgba) = palette::text_color(&c.0) {
                let _ = write!(style, "color:{};", rgba_hex(rgba));
            }
        }
        if let Some(c) = &marks.bg_color {
            if let Some(rgba) = palette::bg_swatch(&c.0) {
                let _ = write!(style, "background-color:{};", rgba_hex(rgba));
            }
        }
        if !style.is_empty() {
            open.push_str(&format!("<span style=\"{style}\">"));
            close.insert_str(0, "</span>");
        }
        for (on, tag) in [
            (marks.bold, "strong"),
            (marks.italic, "em"),
            (marks.underline, "u"),
            (marks.strike, "s"),
            (marks.code, "code"),
        ] {
            if on {
                open.push_str(&format!("<{tag}>"));
                close.insert_str(0, &format!("</{tag}>"));
            }
        }
        out.push_str(&open);
        // Soft line breaks inside a block stay breaks.
        let mut first = true;
        for part in seg.split('\n') {
            if !first {
                out.push_str("<br>");
            }
            first = false;
            esc(part, out);
        }
        out.push_str(&close);
    }
}

fn align_style(align: Align) -> &'static str {
    match align {
        Align::Left => "",
        Align::Center => " style=\"text-align:center\"",
        Align::Right => " style=\"text-align:right\"",
        Align::Justify => " style=\"text-align:justify\"",
    }
}

fn block_bg(b: &Block) -> String {
    match b.bg.as_ref().and_then(|n| palette::bg_swatch(&n.0)) {
        Some(rgba) => format!(" style=\"background-color:{}\"", rgba_hex(rgba)),
        None => String::new(),
    }
}

/// One block (and its children) as HTML. List items are emitted bare
/// (`<li>`); `blocks_html` wraps consecutive runs in `<ul>`/`<ol>`.
fn block_html(b: &Block, out: &mut String) {
    match &b.kind {
        BlockKind::Text => {
            let _ = write!(out, "<p{}{}>", align_style(b.align), "");
            inline(&b.text, out);
            out.push_str("</p>");
            children_html(b, out);
        }
        BlockKind::Heading { level, .. } => {
            let level = (*level).clamp(1, 6);
            let _ = write!(out, "<h{level}>");
            inline(&b.text, out);
            let _ = write!(out, "</h{level}>");
            children_html(b, out);
        }
        BlockKind::Bullet | BlockKind::Ordered { .. } | BlockKind::Todo { .. } => {
            out.push_str("<li>");
            if let BlockKind::Todo { done } = b.kind {
                let _ = write!(
                    out,
                    "<input type=\"checkbox\"{} disabled> ",
                    if done { " checked" } else { "" }
                );
            }
            inline(&b.text, out);
            if !b.children.is_empty() {
                blocks_html(&b.children, out);
            }
            out.push_str("</li>");
        }
        BlockKind::Quote => {
            out.push_str("<blockquote>");
            if !b.text.is_empty() {
                out.push_str("<p>");
                inline(&b.text, out);
                out.push_str("</p>");
            }
            blocks_html(&b.children, out);
            out.push_str("</blockquote>");
        }
        BlockKind::Callout { emoji, .. } => {
            out.push_str("<blockquote>");
            out.push_str("<p>");
            if !emoji.is_empty() {
                esc(emoji, out);
                out.push(' ');
            }
            inline(&b.text, out);
            out.push_str("</p>");
            blocks_html(&b.children, out);
            out.push_str("</blockquote>");
        }
        BlockKind::Code { lang, .. } => {
            out.push_str("<pre>");
            if lang.is_empty() {
                out.push_str("<code>");
            } else {
                out.push_str("<code class=\"language-");
                esc(lang, out);
                out.push_str("\">");
            }
            esc(&b.text.text, out);
            out.push_str("</code></pre>");
        }
        BlockKind::Divider => out.push_str("<hr>"),
        BlockKind::Image { src, caption, .. } => {
            // Remote images keep their address; vault-relative paths are
            // meaningless outside, so they degrade to their caption/alt.
            if src.starts_with("https://") || src.starts_with("http://") {
                out.push_str("<p><img src=\"");
                esc(src, out);
                out.push_str("\" alt=\"");
                esc(caption.as_deref().unwrap_or(""), out);
                out.push_str("\"></p>");
            } else if let Some(cap) = caption.as_deref().filter(|c| !c.is_empty()) {
                out.push_str("<p>[图片：");
                esc(cap, out);
                out.push_str("]</p>");
            } else {
                out.push_str("<p>[图片]</p>");
            }
        }
        BlockKind::Table(table) => {
            out.push_str("<table>");
            for (r, row) in table.rows.iter().enumerate() {
                out.push_str("<tr>");
                for cell in row.iter().filter(|c| !c.is_covered()) {
                    let tag = if r < table.header_rows { "th" } else { "td" };
                    let _ = write!(out, "<{tag}");
                    if cell.colspan > 1 {
                        let _ = write!(out, " colspan=\"{}\"", cell.colspan);
                    }
                    if cell.rowspan > 1 {
                        let _ = write!(out, " rowspan=\"{}\"", cell.rowspan);
                    }
                    out.push('>');
                    blocks_html(&cell.blocks, out);
                    let _ = write!(out, "</{tag}>");
                }
                out.push_str("</tr>");
            }
            out.push_str("</table>");
            if let Some(cap) = &table.caption {
                out.push_str("<p>");
                esc(cap, out);
                out.push_str("</p>");
            }
        }
        BlockKind::Grid | BlockKind::Column { .. } => {
            // Columns flatten in reading order; the structure is ours.
            blocks_html(&b.children, out);
        }
        BlockKind::DataTable(_) => out.push_str("<p>[多维表]</p>"),
        BlockKind::Board(_) => out.push_str("<p>[画板]</p>"),
        BlockKind::Embed { .. } | BlockKind::SubPageList => out.push_str("<p>[嵌入]</p>"),
        BlockKind::File(f) => {
            out.push_str("<p>[文件：");
            esc(&f.name, out);
            out.push_str("]</p>");
        }
        BlockKind::Countdown(_) => out.push_str("<p>[倒计时]</p>"),
        BlockKind::Html(_) | BlockKind::Raw { .. } => {
            // Never emit stored raw HTML onto the clipboard.
            if !b.text.is_empty() {
                out.push_str("<p>");
                inline(&b.text, out);
                out.push_str("</p>");
            }
        }
    }
    let _ = block_bg(b); // block background rides on <p> only via marks; keep simple
}

fn children_html(b: &Block, out: &mut String) {
    if !b.children.is_empty() {
        blocks_html(&b.children, out);
    }
}

/// A run of blocks, wrapping consecutive list items of one kind.
pub fn blocks_html(blocks: &[Block], out: &mut String) {
    let mut i = 0;
    while i < blocks.len() {
        let list_tag = match blocks[i].kind {
            BlockKind::Bullet | BlockKind::Todo { .. } => Some("ul"),
            BlockKind::Ordered { .. } => Some("ol"),
            _ => None,
        };
        match list_tag {
            Some(tag) => {
                let _ = write!(out, "<{tag}>");
                while i < blocks.len()
                    && matches!(
                        (&blocks[i].kind, tag),
                        (BlockKind::Bullet | BlockKind::Todo { .. }, "ul")
                            | (BlockKind::Ordered { .. }, "ol")
                    )
                {
                    block_html(&blocks[i], out);
                    i += 1;
                }
                let _ = write!(out, "</{tag}>");
            }
            None => {
                block_html(&blocks[i], out);
                i += 1;
            }
        }
    }
}

/// The HTML fragment for a copy (no page wrapper).
pub fn blocks_to_html(blocks: &[Block]) -> String {
    let mut out = String::new();
    blocks_html(blocks, &mut out);
    out
}

/// A whole page around the fragment: what macOS `public.html` and
/// Linux `text/html` hold.
pub fn html_page(fragment: &str) -> String {
    format!("<html><body><!--StartFragment-->{fragment}<!--EndFragment--></body></html>")
}

/// The fragment in Windows' CF_HTML envelope (UTF-8 byte offsets).
#[cfg_attr(not(target_os = "windows"), allow(dead_code))] // Windows CF_HTML envelope
pub fn cf_html(fragment: &str) -> String {
    let page = html_page(fragment);
    let header_len = 105; // fixed-width fields below
    let start_html = header_len;
    let start_frag = start_html + page.find("<!--StartFragment-->").unwrap() + 20;
    let end_frag = start_html + page.find("<!--EndFragment-->").unwrap();
    let end_html = start_html + page.len();
    format!(
        "Version:0.9\r\nStartHTML:{start_html:010}\r\nEndHTML:{end_html:010}\r\nStartFragment:{start_frag:010}\r\nEndFragment:{end_frag:010}\r\n{page}"
    )
}

/// The page inside a CF_HTML payload (or the payload itself when it
/// isn't CF_HTML): what Windows paste hands us.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))] // Windows CF_HTML envelope
pub fn cf_html_page(s: &str) -> String {
    let Some(frag) = cf_html_fragment(s) else {
        return s.to_string();
    };
    frag.to_string()
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))] // Windows CF_HTML envelope
fn cf_html_fragment(s: &str) -> Option<&str> {
    let field = |name: &str| -> Option<usize> {
        let at = s.find(name)? + name.len();
        s[at..at + 10].trim().parse().ok()
    };
    let (start, end) = (field("StartFragment:")?, field("EndFragment:")?);
    s.get(start..end)
}

/// Marks helper for tests/callers building a one-run RichText.

#[cfg(test)]
mod tests {
    use super::*;
    use crate::qdoc::model::Marks;

    fn text_block(s: &str) -> Block {
        Block::text(s)
    }

    #[test]
    fn escapes_and_marks() {
        let mut rt = RichText::default();
        rt.push(
            "<b>&",
            Marks {
                bold: true,
                ..Default::default()
            },
        );
        rt.push(
            "链",
            Marks {
                link: Some("https://example.com/?a=1&b=2".into()),
                ..Default::default()
            },
        );
        rt.push(
            "坏链",
            Marks {
                link: Some("javascript:alert(1)".into()),
                ..Default::default()
            },
        );
        let html = blocks_to_html(&[Block::new(BlockKind::Text, rt)]);
        assert!(html.contains("<strong>&lt;b&gt;&amp;</strong>"), "{html}");
        assert!(
            html.contains("href=\"https://example.com/?a=1&amp;b=2\""),
            "{html}"
        );
        assert!(!html.contains("javascript:"), "{html}");
    }

    #[test]
    fn lists_tables_and_headings() {
        let mut item = Block::new(BlockKind::Bullet, RichText::plain("甲"));
        item.children = vec![Block::new(BlockKind::Bullet, RichText::plain("乙"))];
        let blocks = vec![
            Block::new(
                BlockKind::Heading {
                    level: 2,
                    seq_auto: false,
                },
                RichText::plain("标题"),
            ),
            item,
            Block::new(BlockKind::Todo { done: true }, RichText::plain("做完")),
            text_block("尾"),
        ];
        let html = blocks_to_html(&blocks);
        assert!(html.contains("<h2>标题</h2>"), "{html}");
        assert!(
            html.contains("<ul><li>甲<ul><li>乙</li></ul></li>"),
            "{html}"
        );
        assert!(html.contains("type=\"checkbox\" checked"), "{html}");
        assert!(html.ends_with("<p>尾</p>"), "{html}");
    }

    #[test]
    fn cf_html_round_trip() {
        let frag = "<p>中文 <strong>粗</strong></p>";
        let payload = cf_html(frag);
        assert_eq!(cf_html_page(&payload), frag);
        assert_eq!(cf_html_page("<p>plain</p>"), "<p>plain</p>");
    }

    #[test]
    fn raw_html_never_emitted() {
        let b = Block::new(
            BlockKind::Raw {
                tag: "script".into(),
                xml: "<script>alert(1)</script>".into(),
            },
            RichText::default(),
        );
        assert!(!blocks_to_html(&[b]).contains("script"));
    }
}
