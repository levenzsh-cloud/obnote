//! Host Markdown component for plugin Schema UI: the `markdown`
//! node. Plugins feed Markdown text (model replies, note excerpts,
//! help text); the host parses it with the same block/inline parser
//! as reading mode ([`crate::markdown`]) and draws it with theme
//! tokens, so plugin-rendered Markdown matches the note surface.
//!
//! - Headings, paragraphs, lists (incl. task items), quotes,
//!   callouts, fenced code (highlight + copy button), tables,
//!   rules, vault images; frontmatter is dropped (it is metadata,
//!   not chat content) and `![[embed]]` degrades to a link chip.
//! - Link clicks fire the node's `eventLink` with
//!   `{href, external, text}`; the plugin decides what to do
//!   (open a note, notice, ignore). The host never navigates on
//!   plugin-supplied Markdown by itself.
//! - Text is drag-selectable across blocks inside one node;
//!   Cmd/Ctrl+C copies (wired in the app key handler via
//!   [`selection_text`]). Selection state is a thread-local like
//!   the drag session: the schema renderer itself is stateless.
//!   Code blocks and table cells do not start a selection (same
//!   limitation as reading mode); the code copy button covers
//!   the common case.
//!
//! Untrusted input bounds: text is capped, block count is capped,
//! remote images are never fetched (vault-relative only, confined
//! like the `image` node).

use std::cell::RefCell;
use std::ops::Range;

use gpui::{
    div, img, prelude::*, px, rgb, CursorStyle, Div, FontStyle, FontWeight, HighlightStyle,
    InteractiveText, MouseButton, SharedString, StyledText, UnderlineStyle,
};
use serde_json::{json, Value};

use crate::icons::icon;
use crate::markdown::{self, Block, Span};
use crate::schema_ui::{c, s, EventHandler, SchemaScope, SchemaTheme};

/// Markdown source cap per node (chars). Model replies and note
/// excerpts fit comfortably; a hostile plugin cannot make the
/// renderer parse megabytes per frame.
pub const MAX_MARKDOWN_CHARS: usize = 64_000;
const MAX_BLOCKS: usize = 400;

struct Selection {
    /// Owning node identity: plugin/view/path.
    key: String,
    anchor: (usize, usize),
    head: (usize, usize),
    /// Plain text per block at selection time (copy snapshot;
    /// streaming updates to the node do not rewrite a selection
    /// the user already made).
    texts: Vec<String>,
}

thread_local! {
    static SELECTION: RefCell<Option<Selection>> = const { RefCell::new(None) };
}

/// Copy text for the current Markdown-node selection, if any.
/// The app key handler calls this on Cmd/Ctrl+C when no editor /
/// plugin input owns the keyboard.
pub fn selection_text() -> Option<String> {
    SELECTION.with(|sel| {
        let sel = sel.borrow();
        let sel = sel.as_ref()?;
        if sel.anchor == sel.head {
            return None;
        }
        let text = crate::reading::assemble_copy(
            &sel.texts,
            crate::reading::SelPoint::new(sel.anchor.0, sel.anchor.1),
            crate::reading::SelPoint::new(sel.head.0, sel.head.1),
        );
        (!text.is_empty()).then_some(text)
    })
}

pub fn clear_selection() {
    SELECTION.with(|sel| *sel.borrow_mut() = None);
}

fn spans_text(spans: &[Span]) -> String {
    spans.iter().map(|s| s.text.as_str()).collect()
}

/// Plain text per block, the copy/selection coordinate space.
fn block_plain_text(block: &Block) -> String {
    match block {
        Block::Properties(_) | Block::Rule => String::new(),
        Block::Heading { spans, .. } | Block::Paragraph(spans) | Block::Quote(spans) => {
            spans_text(spans)
        }
        Block::ListItem { spans, .. } => spans_text(spans),
        Block::Callout { title, body, .. } => {
            let mut parts = vec![title.clone()];
            parts.extend(body.iter().map(|line| spans_text(line)));
            parts.join("\n")
        }
        Block::Code { text, .. } => text.clone(),
        Block::Table { headers, rows } => {
            let mut lines = vec![headers.join(" | ")];
            lines.extend(rows.iter().map(|r| r.join(" | ")));
            lines.join("\n")
        }
        Block::Embed { target, .. } => target.clone(),
        Block::Image { alt, .. } => alt.clone(),
    }
}

/// Truncate to the char cap on a char boundary; returns
/// (text, was_truncated).
fn cap_text(text: &str) -> (String, bool) {
    if text.chars().count() <= MAX_MARKDOWN_CHARS {
        return (text.to_string(), false);
    }
    (text.chars().take(MAX_MARKDOWN_CHARS).collect(), true)
}

struct Ctx<'a> {
    t: &'a SchemaTheme,
    handler: &'a EventHandler,
    key: String,
    event_link: String,
    selectable: bool,
    texts: Vec<String>,
}

/// One inline-text block: StyledText highlights + InteractiveText
/// link clicks + drag selection. `text_base` is this text's byte
/// offset inside the block plain text (callout body lines).
fn inline_text(
    ctx: &Ctx,
    spans: &[Span],
    block_idx: usize,
    text_base: usize,
    size: f32,
    line_height: f32,
    color: u32,
) -> Div {
    let t = ctx.t;
    let mut text = String::new();
    let mut highlights: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    let mut click_ranges: Vec<Range<usize>> = Vec::new();
    let mut targets: Vec<(String, bool, String)> = Vec::new(); // href, external, label
    for span in spans {
        let start = text.len();
        text.push_str(&span.text);
        let end = text.len();
        if end == start {
            continue;
        }
        let mut style = HighlightStyle::default();
        let mut styled = false;
        if span.bold {
            style.font_weight = Some(FontWeight::BOLD);
            styled = true;
        }
        if span.italic {
            style.font_style = Some(FontStyle::Italic);
            styled = true;
        }
        if span.link.is_some() || span.tag {
            style.color = Some(c(t.accent));
            style.underline = Some(UnderlineStyle {
                color: Some(c(t.accent)),
                thickness: px(1.),
                wavy: false,
            });
            styled = true;
            if !ctx.event_link.is_empty() {
                click_ranges.push(start..end);
                if span.tag {
                    targets.push((
                        format!("#{}", span.text.trim_start_matches('#')),
                        false,
                        span.text.clone(),
                    ));
                } else {
                    targets.push((
                        span.link.clone().unwrap_or_default(),
                        span.external,
                        span.text.clone(),
                    ));
                }
            }
        }
        if span.code {
            style.color = Some(c(t.inline_code_fg));
            style.background_color = Some(c(t.inline_code_bg));
            styled = true;
        }
        if span.highlight {
            style.background_color = Some(rgb(0x8a6d00).opacity(0.45).into());
            styled = true;
        }
        if styled {
            highlights.push((start..end, style));
        }
    }
    // Selection highlight for this block slice.
    if ctx.selectable {
        let sel_range = SELECTION.with(|sel| {
            let sel = sel.borrow();
            let sel = sel.as_ref().filter(|sel| sel.key == ctx.key)?;
            let plain_len = ctx.texts.get(block_idx).map(|s| s.len()).unwrap_or(0);
            let range = crate::reading::range_for_block(
                crate::reading::SelPoint::new(sel.anchor.0, sel.anchor.1),
                crate::reading::SelPoint::new(sel.head.0, sel.head.1),
                block_idx,
                plain_len,
            )?;
            let from = range.start.max(text_base).saturating_sub(text_base);
            let to = range
                .end
                .min(text_base + text.len())
                .saturating_sub(text_base);
            (from < to).then_some(from..to)
        });
        if let Some(sel) = sel_range {
            highlights.push((
                sel,
                HighlightStyle {
                    background_color: Some(rgb(t.accent_deep).opacity(0.45).into()),
                    ..Default::default()
                },
            ));
        }
    }
    let plain_len = text.len();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    std::hash::Hasher::write(&mut hasher, ctx.key.as_bytes());
    std::hash::Hasher::write_usize(&mut hasher, block_idx);
    std::hash::Hasher::write_usize(&mut hasher, text_base);
    std::hash::Hasher::write(&mut hasher, text.as_bytes());
    let id_hash = std::hash::Hasher::finish(&hasher);
    let handler = ctx.handler.clone();
    let event_link = ctx.event_link.clone();
    let key = ctx.key.clone();
    let texts = ctx.texts.clone();
    let selectable = ctx.selectable;
    let interactive = InteractiveText::new(
        SharedString::from(format!("schema-md-{id_hash:x}")),
        StyledText::new(text).with_highlights(highlights),
    )
    .on_click(click_ranges, move |ix, window, app| {
        // A drag-selection ending on a link must not follow it.
        let dragged = SELECTION.with(|sel| {
            sel.borrow()
                .as_ref()
                .map(|sel| sel.anchor != sel.head)
                .unwrap_or(false)
        });
        if dragged || event_link.is_empty() {
            return;
        }
        if let Some((href, external, label)) = targets.get(ix).cloned() {
            handler(
                event_link.clone(),
                json!({"href": href, "external": external, "text": label}),
                window,
                app,
            );
        }
    })
    .on_hover(move |index, event, window, _app| {
        if !selectable || event.pressed_button != Some(MouseButton::Left) {
            return;
        }
        let Some(ix) = index else { return };
        let point = (block_idx, text_base + ix.min(plain_len));
        let changed = SELECTION.with(|sel| {
            let mut sel = sel.borrow_mut();
            match sel.as_mut() {
                Some(cur) if cur.key == key => {
                    if cur.head != point {
                        cur.head = point;
                        true
                    } else {
                        false
                    }
                }
                _ => {
                    *sel = Some(Selection {
                        key: key.clone(),
                        anchor: point,
                        head: point,
                        texts: texts.clone(),
                    });
                    true
                }
            }
        });
        if changed {
            window.refresh();
        }
    });
    div()
        .text_size(px(size))
        .line_height(px(line_height))
        .text_color(c(color))
        .when(ctx.selectable, |d| d.cursor(CursorStyle::IBeam))
        .child(interactive)
}

fn callout_accent(kind: &str, t: &SchemaTheme) -> (&'static str, u32) {
    match kind {
        "note" => ("pen-line", 0x4aa8e0),
        "abstract" | "summary" | "tldr" => ("clipboard-list", 0x4ac8e0),
        "info" => ("info", 0x4aa8e0),
        "todo" => ("circle-check", 0x4aa8e0),
        "tip" | "hint" | "important" => ("flame", 0x2fb8a6),
        "success" | "check" | "done" => ("check", 0x4caf7d),
        "question" | "help" | "faq" => ("circle-help", 0xe8a13a),
        "warning" | "caution" | "attention" => ("triangle-alert", 0xe8a13a),
        "failure" | "fail" | "missing" => ("circle-x", 0xe5534b),
        "danger" | "error" => ("zap", 0xe5534b),
        "bug" => ("bug", 0xe5534b),
        "example" => ("list", t.accent),
        "quote" | "cite" => ("quote", t.accent),
        _ => ("info", 0x4aa8e0),
    }
}

fn render_block(ctx: &Ctx, block: &Block, block_idx: usize, path: &str) -> Option<Div> {
    let t = ctx.t;
    let base = t.ui_font_size + 1.;
    let el = match block {
        // Frontmatter is metadata, not content.
        Block::Properties(_) => return None,
        Block::Heading { level, spans, .. } => {
            let size = match level {
                1 => 20.,
                2 => 17.,
                3 => 15.,
                _ => 14.,
            };
            div()
                .mt(px(if *level <= 2 { 10. } else { 6. }))
                .font_weight(FontWeight::SEMIBOLD)
                .child(inline_text(
                    ctx,
                    spans,
                    block_idx,
                    0,
                    size,
                    size * 1.35,
                    t.text,
                ))
        }
        Block::Paragraph(spans) => inline_text(ctx, spans, block_idx, 0, base, base * 1.55, t.text),
        Block::ListItem {
            indent,
            ordered,
            checked,
            spans,
            ..
        } => {
            let marker: Div = match checked {
                Some(done) => div()
                    .size(px(15.))
                    .mt(px(3.))
                    .flex_none()
                    .rounded(px(4.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(*done, |d| d.bg(c(t.accent_deep)))
                    .when(!*done, |d| {
                        d.bg(c(t.bg_primary)).border_1().border_color(c(t.border))
                    })
                    .when(*done, |d| {
                        d.child(div().text_size(px(10.)).text_color(c(0xffffff)).child("✓"))
                    }),
                None => div()
                    .flex_none()
                    .min_w(px(16.))
                    .text_size(px(base))
                    .line_height(px(base * 1.55))
                    .text_color(c(t.text_muted))
                    .child(ordered.clone().unwrap_or_else(|| "•".to_string())),
            };
            div()
                .flex()
                .gap(px(6.))
                .pl(px((*indent as f32) * 18.))
                .child(marker)
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .when(checked == &Some(true), |d| d.opacity(0.55))
                        .child(inline_text(
                            ctx,
                            spans,
                            block_idx,
                            0,
                            base,
                            base * 1.55,
                            t.text,
                        )),
                )
        }
        Block::Quote(spans) => div()
            .flex()
            .gap(px(10.))
            .child(
                div()
                    .w(px(3.))
                    .flex_none()
                    .rounded_full()
                    .bg(c(t.accent_deep)),
            )
            .child(div().flex_1().min_w(px(0.)).child(inline_text(
                ctx,
                spans,
                block_idx,
                0,
                base,
                base * 1.55,
                t.text_muted,
            ))),
        Block::Callout { kind, title, body } => {
            let (icon_name, accent) = callout_accent(kind, t);
            let mut inner = div().flex().flex_col().gap(px(4.)).child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .child(icon(icon_name, 15., c(accent)))
                    .child(
                        div()
                            .text_size(px(base))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(accent))
                            .child(title.clone()),
                    ),
            );
            let mut text_base = title.len() + 1;
            for line in body {
                let line_len: usize = line.iter().map(|s| s.text.len()).sum();
                inner = inner.child(inline_text(
                    ctx,
                    line,
                    block_idx,
                    text_base,
                    base,
                    base * 1.55,
                    t.text,
                ));
                text_base += line_len + 1;
            }
            div()
                .px(px(14.))
                .py(px(10.))
                .rounded(px(8.))
                .bg(rgb(accent).opacity(0.09))
                .border_l_2()
                .border_color(c(accent))
                .child(inner)
        }
        Block::Code { lang, text } => {
            let highlights: Vec<(Range<usize>, HighlightStyle)> =
                markdown::highlight_code(lang, text)
                    .into_iter()
                    .map(|(range, kind)| {
                        let mut style = HighlightStyle::default();
                        style.color = Some(c(match kind {
                            markdown::CodeToken::Keyword => 0xc792ea,
                            markdown::CodeToken::Str => 0x9ece6a,
                            markdown::CodeToken::Comment => t.text_faint,
                            markdown::CodeToken::Number => 0xe8a13a,
                        }));
                        if kind == markdown::CodeToken::Comment {
                            style.font_style = Some(FontStyle::Italic);
                        }
                        (range, style)
                    })
                    .collect();
            let handler = ctx.handler.clone();
            let code_text = text.clone();
            div()
                .rounded(px(8.))
                .bg(c(t.code_bg))
                .border_1()
                .border_color(c(t.border))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .px(px(12.))
                        .pt(px(7.))
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(11.))
                                .text_color(c(t.text_faint))
                                .child(if lang.is_empty() {
                                    "code".to_string()
                                } else {
                                    lang.clone()
                                }),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!(
                                    "schema-md-copy-{path}-{block_idx}"
                                )))
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .px(px(6.))
                                .py(px(2.))
                                .rounded(px(5.))
                                .cursor_pointer()
                                .hover(|st| st.bg(c(t.bg_hover)))
                                .child(icon("copy", 12., c(t.text_muted)))
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(c(t.text_muted))
                                        .child("复制"),
                                )
                                .on_click(move |_, window, app| {
                                    handler(
                                        "__copy_text".to_string(),
                                        json!({"text": code_text}),
                                        window,
                                        app,
                                    );
                                }),
                        ),
                )
                .child(
                    div()
                        .px(px(12.))
                        .pb(px(10.))
                        .pt(px(4.))
                        .font(crate::mono_font())
                        .text_size(px(t.ui_font_size))
                        .line_height(px(19.))
                        .text_color(c(t.code_fg))
                        .child(StyledText::new(text.clone()).with_highlights(highlights)),
                )
        }
        Block::Table { headers, rows } => {
            let mut table = div()
                .flex()
                .flex_col()
                .rounded(px(8.))
                .overflow_hidden()
                .border_1()
                .border_color(c(t.border));
            if !headers.is_empty() {
                table = table.child(div().flex().bg(c(t.bg_secondary)).children(
                    headers.iter().map(|h| {
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .px(px(10.))
                            .py(px(6.))
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(t.text))
                            .child(h.clone())
                    }),
                ));
            }
            for row in rows.iter().take(100) {
                table = table.child(
                    div()
                        .flex()
                        .border_t_1()
                        .border_color(c(t.border))
                        .children(row.iter().map(|cell| {
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .px(px(10.))
                                .py(px(6.))
                                .text_size(px(12.))
                                .text_color(c(t.text_muted))
                                .child(cell.clone())
                        })),
                );
            }
            table
        }
        Block::Rule => div().h(px(1.)).my(px(4.)).bg(c(t.border)),
        Block::Embed { target, .. } => {
            let handler = ctx.handler.clone();
            let event_link = ctx.event_link.clone();
            let target = target.clone();
            div().flex().child(
                div()
                    .id(SharedString::from(format!(
                        "schema-md-embed-{path}-{block_idx}"
                    )))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(10.))
                    .py(px(5.))
                    .rounded(px(6.))
                    .bg(c(t.bg_secondary))
                    .border_1()
                    .border_color(c(t.border))
                    .child(icon("link", 13., c(t.accent)))
                    .child(
                        div()
                            .text_size(px(t.ui_font_size))
                            .text_color(c(t.accent))
                            .child(target.clone()),
                    )
                    .when(!event_link.is_empty(), |d| {
                        d.cursor_pointer().hover(|st| st.bg(c(t.bg_hover)))
                    })
                    .on_click(move |_, window, app| {
                        if !event_link.is_empty() {
                            handler(
                                event_link.clone(),
                                json!({"href": target, "external": false, "text": target}),
                                window,
                                app,
                            );
                        }
                    }),
            )
        }
        Block::Image { alt, src } => {
            if crate::schema_ui::is_remote_src(src) {
                // Never fetch plugin/model-supplied URLs.
                div()
                    .px(px(12.))
                    .py(px(8.))
                    .rounded(px(8.))
                    .bg(c(t.bg_secondary))
                    .border_1()
                    .border_color(c(t.border))
                    .text_size(px(12.))
                    .text_color(c(t.text_muted))
                    .child(if alt.is_empty() {
                        format!("图片（远程，未加载）：{src}")
                    } else {
                        format!("{alt}（远程图片未加载）")
                    })
            } else {
                match crate::schema_ui::resolve_vault_image(t.vault_root.as_deref(), src) {
                    Some(path) => div().flex().child(img(path).max_w_full().rounded(px(8.))),
                    None => div()
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(px(8.))
                        .bg(c(t.bg_secondary))
                        .border_1()
                        .border_color(c(t.border))
                        .text_size(px(12.))
                        .text_color(c(t.text_muted))
                        .child(if alt.is_empty() {
                            format!("图片：{src}")
                        } else {
                            alt.clone()
                        }),
                }
            }
        }
    };
    Some(el)
}

/// `markdown` node: `{text, eventLink?, selectable?}`.
pub fn render_markdown(
    node: &Value,
    t: &SchemaTheme,
    handler: &EventHandler,
    scope: SchemaScope,
    path: &str,
) -> Div {
    let (text, truncated) = cap_text(s(node, "text"));
    let blocks = markdown::parse(&text);
    let texts: Vec<String> = blocks.iter().map(block_plain_text).collect();
    let ctx = Ctx {
        t,
        handler,
        key: format!("{}/{}/{}", scope.plugin, scope.view, path),
        event_link: s(node, "eventLink").to_string(),
        selectable: node
            .get("selectable")
            .and_then(|v| v.as_bool())
            .unwrap_or(true),
        texts,
    };
    let mut col = div().flex().flex_col().gap(px(8.)).min_w(px(0.));
    for (i, block) in blocks.iter().take(MAX_BLOCKS).enumerate() {
        if let Some(el) = render_block(&ctx, block, i, path) {
            col = col.child(el);
        }
    }
    if truncated || blocks.len() > MAX_BLOCKS {
        col = col.child(
            div()
                .text_size(px(11.))
                .text_color(c(t.text_faint))
                .child("内容过长，已截断显示"),
        );
    }
    if blocks.is_empty() {
        col = col.child(div().text_size(px(t.ui_font_size)).child(""));
    }
    col
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cap_text_truncates_on_char_boundary() {
        let long = "汉".repeat(MAX_MARKDOWN_CHARS + 10);
        let (capped, truncated) = cap_text(&long);
        assert!(truncated);
        assert_eq!(capped.chars().count(), MAX_MARKDOWN_CHARS);
        let (short, truncated) = cap_text("你好");
        assert!(!truncated);
        assert_eq!(short, "你好");
    }

    #[test]
    fn block_plain_text_covers_copy_space() {
        let blocks = markdown::parse(
            "# 标题\n\n正文 **粗** [链接](https://example.com)\n\n- [ ] 任务\n\n```rust\nfn main() {}\n```\n\n| a | b |\n| --- | --- |\n| 1 | 2 |\n",
        );
        let texts: Vec<String> = blocks.iter().map(block_plain_text).collect();
        assert_eq!(texts[0], "标题");
        assert_eq!(texts[1], "正文 粗 链接");
        assert_eq!(texts[2], "任务");
        assert_eq!(texts[3], "fn main() {}");
        assert_eq!(texts[4], "a | b\n1 | 2");
    }

    #[test]
    fn frontmatter_is_not_content() {
        let blocks = markdown::parse("---\ntitle: x\n---\n\n正文");
        assert!(matches!(blocks[0], Block::Properties(_)));
        assert_eq!(block_plain_text(&blocks[0]), "");
    }

    #[test]
    fn selection_copy_roundtrip() {
        clear_selection();
        assert_eq!(selection_text(), None);
        SELECTION.with(|sel| {
            *sel.borrow_mut() = Some(Selection {
                key: "p/v/root".into(),
                anchor: (0, 0),
                head: (1, 6),
                texts: vec!["标题".into(), "第一段".into()],
            });
        });
        assert_eq!(selection_text().as_deref(), Some("标题\n\n第一"));
        clear_selection();
        assert_eq!(selection_text(), None);
    }
}
