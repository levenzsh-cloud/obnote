//! `.xml` 富文档进常驻索引的桥：把块树投影成 Markdown 形文本
//! （frontmatter + 标题 + `- [ ]` 待办 + `[[链接]]`），索引的
//! 搜索/反链/图谱/RAG/.base 行/插件 `vault.readNote` 全部读投影，
//! 与 `.md` 同一条路径。投影是只读视图，永不写回文件；对投影的
//! 写请求（属性、待办勾选）经 [`apply_projection_edit`] 翻译回
//! 块树再序列化，投影其余部分有任何变化都拒绝——宁可报错，
//! 不静默丢块（往返保真纪律，见 docs/qdoc.md）。
//!
//! Properties 方案：复用 qdoc `props`（`<properties>` 元素 ↔
//! YAML 文本，Quiet 格式），投影 frontmatter 即该 YAML，面板/
//! .base/插件读到的与 `.md` frontmatter 完全同形；写回走
//! `props::set/remove` 只改目标键行，再由 docxml 序列化——
//! 未知块/未知属性原样保留。

use std::collections::BTreeMap;

use crate::index::{extract_outlinks, LinkRef};
use crate::properties::{property_map, PropValue};
use crate::qdoc::model::{Block, BlockKind, Document, InlineKind, RichText};
use crate::qdoc::{docxml, props};
use crate::vault::{split_frontmatter, word_count, Heading};

/// Everything the resident index needs from one `.xml` file.
pub struct QdocExtract {
    /// Document title (plain), empty when the doc has none.
    pub title: String,
    /// Markdown-shaped projection (see module docs).
    pub projection: String,
    pub headings: Vec<Heading>,
    pub tags: Vec<String>,
    pub aliases: Vec<String>,
    pub props: BTreeMap<String, PropValue>,
    pub frontmatter: Vec<(String, String)>,
    pub outlinks: Vec<LinkRef>,
    pub word_count: usize,
}

/// Parse + project one `.xml` document. Err = not a readable
/// DocxXML document (caller indexes it by title only).
pub fn extract(xml: &str) -> Result<QdocExtract, String> {
    let doc = docxml::parse(xml).map_err(|e| format!("{e:#}"))?;
    Ok(extract_doc(&doc))
}

pub fn extract_doc(doc: &Document) -> QdocExtract {
    let (projection, headings) = project(doc);
    QdocExtract {
        title: doc.title.plain_text().trim().to_string(),
        props: property_map(&projection),
        frontmatter: split_frontmatter(&projection).0,
        outlinks: extract_outlinks(&projection),
        tags: doc.tags(),
        aliases: doc.aliases(),
        word_count: word_count(&projection),
        projection,
        headings,
    }
}

/// Markdown-shaped projection + heading offsets into it. The title
/// is the H1; block headings shift one level (capped at 6) so RAG
/// chunking and the outline keep their shape, while `headings`
/// records the original level for the outline panel.
fn project(doc: &Document) -> (String, Vec<Heading>) {
    let mut out = String::new();
    if let Some(yaml) = doc.props.as_deref().filter(|y| !y.trim().is_empty()) {
        out.push_str("---\n");
        out.push_str(yaml);
        if !yaml.ends_with('\n') {
            out.push('\n');
        }
        out.push_str("---\n\n");
    }
    let title = doc.title.plain_text();
    if !title.trim().is_empty() {
        out.push_str(&format!("# {}\n\n", title.trim()));
    }
    let mut headings = Vec::new();
    let mut line_no = out.matches('\n').count();
    for block in &doc.blocks {
        project_block(block, 0, &mut out, &mut headings, &mut line_no);
    }
    (out, headings)
}

fn push_line(out: &mut String, line_no: &mut usize, line: &str) {
    out.push_str(line);
    out.push('\n');
    *line_no += 1;
}

fn project_block(
    block: &Block,
    depth: usize,
    out: &mut String,
    headings: &mut Vec<Heading>,
    line_no: &mut usize,
) {
    let indent = "  ".repeat(depth);
    let text = rich_text_md(&block.text);
    match &block.kind {
        BlockKind::Heading { level, .. } => {
            let lvl = (*level as usize).clamp(1, 6);
            headings.push(Heading {
                level: lvl,
                text: block.text.plain_text().trim().to_string(),
                offset: out.len(),
                line: *line_no,
            });
            push_line(
                out,
                line_no,
                &format!("{} {}", "#".repeat((lvl + 1).min(6)), text.trim()),
            );
        }
        BlockKind::Todo { done } => {
            push_line(
                out,
                line_no,
                &format!(
                    "{indent}- [{}] {}",
                    if *done { "x" } else { " " },
                    text.trim()
                ),
            );
        }
        BlockKind::Bullet => {
            push_line(out, line_no, &format!("{indent}- {}", text.trim()));
        }
        BlockKind::Ordered { seq } => {
            push_line(
                out,
                line_no,
                &format!("{indent}{}. {}", seq.unwrap_or(1), text.trim()),
            );
        }
        BlockKind::Quote | BlockKind::Callout { .. } => {
            if !text.trim().is_empty() {
                push_line(out, line_no, &format!("> {}", text.trim()));
            }
        }
        BlockKind::Code { lang, .. } => {
            push_line(out, line_no, &format!("```{lang}"));
            for line in block.text.plain_text().lines() {
                push_line(out, line_no, line);
            }
            push_line(out, line_no, "```");
        }
        BlockKind::Divider => push_line(out, line_no, "---"),
        BlockKind::DataTable(tref) => {
            // Searchable placeholder: file stem + table/view names
            // (plain text, not a wikilink — .sqlite is not a note).
            let stem = tref
                .src
                .rsplit('/')
                .next()
                .unwrap_or(&tref.src)
                .trim_end_matches(".sqlite");
            let mut line = format!("多维表 {stem}");
            if let Some(table) = &tref.table {
                line.push_str(&format!(" {table}"));
            }
            if let Some(view) = &tref.view {
                line.push_str(&format!(" {view}"));
            }
            push_line(out, line_no, &line);
        }
        BlockKind::Image { src, caption, .. } => {
            let cap = caption.clone().unwrap_or_default();
            push_line(out, line_no, &format!("![{cap}]({src})"));
            if !cap.is_empty() {
                push_line(out, line_no, &cap);
            }
        }
        BlockKind::Table(table) => {
            for row in &table.rows {
                let cells: Vec<String> = row
                    .iter()
                    .map(|cell| {
                        cell.blocks
                            .iter()
                            .map(|b| rich_text_md(&b.text).trim().to_string())
                            .filter(|s| !s.is_empty())
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .collect();
                push_line(out, line_no, &format!("| {} |", cells.join(" | ")));
            }
        }
        _ => {
            if !text.trim().is_empty() {
                push_line(out, line_no, text.trim());
            }
        }
    }
    let child_depth = match block.kind {
        BlockKind::Bullet | BlockKind::Ordered { .. } | BlockKind::Todo { .. } => depth + 1,
        _ => depth,
    };
    for child in &block.children {
        project_block(child, child_depth, out, headings, line_no);
    }
    if let BlockKind::Table(table) = &block.kind {
        // Cell block text already flattened into the row lines;
        // nested lists inside cells still project for search.
        for cell in table.rows.iter().flatten() {
            for b in &cell.blocks {
                for child in &b.children {
                    project_block(child, depth, out, headings, line_no);
                }
            }
        }
    }
}

/// Rich text as Markdown inline: internal links become wikilinks
/// (so outlink extraction/resolution is the `.md` path), external
/// links stay Markdown links, @文档 mentions become wikilinks.
fn rich_text_md(rt: &RichText) -> String {
    let mut out = String::new();
    for (range, marks) in rt.spans() {
        let seg = &rt.text[range];
        if let Some(inline) = &marks.inline {
            match &inline.kind {
                InlineKind::DocLink(l) => {
                    if l.title.is_empty() || l.title == l.id {
                        out.push_str(&format!("[[{}]]", l.id));
                    } else {
                        out.push_str(&format!("[[{}|{}]]", l.id, l.title));
                    }
                }
                InlineKind::Equation(src) => out.push_str(&format!("${src}$")),
                InlineKind::Footnote(id) => out.push_str(&format!("[^{id}]")),
                _ => {}
            }
            continue;
        }
        let seg = seg.replace('\u{fffc}', "");
        if seg.is_empty() {
            continue;
        }
        match &marks.link {
            Some(href) if is_internal_href(href) => {
                let target = href.trim();
                if seg.trim() == target {
                    out.push_str(&format!("[[{target}]]"));
                } else {
                    out.push_str(&format!("[[{target}|{}]]", seg.trim()));
                }
            }
            Some(href) => out.push_str(&format!("[{}]({href})", seg.trim())),
            None => out.push_str(&seg),
        }
    }
    out
}

fn is_internal_href(href: &str) -> bool {
    let h = href.trim();
    !h.is_empty()
        && !h.contains("://")
        && !h.starts_with("mailto:")
        && !h.starts_with('#')
        && !h.starts_with("tel:")
}

// ---------------------------------------------------------------------------
// Write-back: projection edits -> block tree
// ---------------------------------------------------------------------------

/// Set/remove one property on a `.xml` document (raw XML in, raw
/// XML out). `value` is qdoc props YAML value; None removes.
pub fn set_property_xml(
    xml: &str,
    key: &str,
    value: Option<props::Value>,
) -> Result<String, String> {
    let mut doc = docxml::parse(xml).map_err(|e| format!("{e:#}"))?;
    let yaml = doc.props.clone().unwrap_or_default();
    let next = match value {
        Some(v) => props::set(&yaml, key, &v),
        None => props::remove(&yaml, key),
    };
    doc.props = if next.trim().is_empty() {
        None
    } else {
        Some(next)
    };
    Ok(docxml::serialize(&doc))
}

/// Translate a projection edit (plugin `vault.updateNote` /
/// `data.setProperty`, tasks checkbox toggle) back to the block
/// tree. Only frontmatter property changes and todo checkbox
/// flips are applied; any other difference is rejected so a
/// projection can never silently overwrite the document.
pub fn apply_projection_edit(xml: &str, edited: &str) -> Result<String, String> {
    let mut doc = docxml::parse(xml).map_err(|e| format!("{e:#}"))?;
    let before = extract_doc(&doc).projection;
    if before == edited {
        return Ok(xml.to_string());
    }
    // Split both projections into frontmatter + body lines.
    let (old_fm, old_body) = split_projection(&before);
    let (new_fm, new_body) = split_projection(edited);
    // Body: identical except todo checkbox state on matching lines.
    let old_lines: Vec<&str> = old_body.lines().collect();
    let new_lines: Vec<&str> = new_body.lines().collect();
    if old_lines.len() != new_lines.len() {
        return Err("富文档投影只支持属性与待办勾选写回，正文请在富文档编辑器中修改".into());
    }
    let mut flips: Vec<(usize, bool)> = Vec::new(); // todo ordinal -> done
    let mut todo_ord = 0usize;
    for (old, new) in old_lines.iter().zip(new_lines.iter()) {
        if let Some(done) = todo_line_state(old) {
            if old != new {
                match todo_line_state(new) {
                    Some(new_done) if normalize_todo_line(old) == normalize_todo_line(new) => {
                        flips.push((todo_ord, new_done));
                        let _ = done;
                    }
                    _ => {
                        return Err(
                            "富文档投影只支持属性与待办勾选写回，正文请在富文档编辑器中修改".into(),
                        )
                    }
                }
            }
            todo_ord += 1;
        } else if old != new {
            return Err("富文档投影只支持属性与待办勾选写回，正文请在富文档编辑器中修改".into());
        }
    }
    // Frontmatter: apply per-key diffs through props (line-level).
    if old_fm != new_fm {
        let mut yaml = doc.props.clone().unwrap_or_default();
        let old_props = props::parse(&old_fm);
        let new_props = props::parse(&new_fm);
        for p in &new_props {
            let old = old_props.iter().find(|o| o.key == p.key);
            if old.map(|o| &o.value) != Some(&p.value) {
                yaml = props::set(&yaml, &p.key, &p.value);
            }
        }
        for p in &old_props {
            if !new_props.iter().any(|n| n.key == p.key) {
                yaml = props::remove(&yaml, &p.key);
            }
        }
        doc.props = if yaml.trim().is_empty() {
            None
        } else {
            Some(yaml)
        };
    }
    if !flips.is_empty() {
        let mut ord = 0usize;
        let mut apply = |block: &mut Block| {
            if let BlockKind::Todo { done } = &mut block.kind {
                if let Some((_, new_done)) = flips.iter().find(|(o, _)| *o == ord) {
                    *done = *new_done;
                }
                ord += 1;
            }
        };
        crate::qdoc::model::each_block_mut(&mut doc.blocks, &mut apply);
    }
    Ok(docxml::serialize(&doc))
}

fn split_projection(text: &str) -> (String, String) {
    let (fm, body) = split_frontmatter(text);
    if fm.is_empty() && !text.starts_with("---") {
        return (String::new(), text.to_string());
    }
    // split_frontmatter returns pairs; re-derive the raw YAML block.
    let mut lines = text.lines();
    if lines.next().map(str::trim) == Some("---") {
        let mut yaml = String::new();
        let mut rest_start = None;
        let mut offset = text.lines().next().map(|l| l.len() + 1).unwrap_or(0);
        for line in text[offset..].lines() {
            if line.trim() == "---" {
                rest_start = Some(offset + line.len() + 1);
                break;
            }
            yaml.push_str(line);
            yaml.push('\n');
            offset += line.len() + 1;
        }
        if let Some(start) = rest_start {
            let body = text[start.min(text.len())..]
                .trim_start_matches('\n')
                .to_string();
            return (yaml, body);
        }
    }
    (String::new(), body.to_string())
}

fn todo_line_state(line: &str) -> Option<bool> {
    let t = line.trim_start();
    if let Some(rest) = t.strip_prefix("- [ ] ") {
        let _ = rest;
        Some(false)
    } else if t.starts_with("- [x] ") || t.starts_with("- [X] ") {
        Some(true)
    } else {
        None
    }
}

fn normalize_todo_line(line: &str) -> String {
    line.replacen("- [x] ", "- [ ] ", 1)
        .replacen("- [X] ", "- [ ] ", 1)
}

// ---------------------------------------------------------------------------
// Rename: rewrite references inside a `.xml` document
// ---------------------------------------------------------------------------

/// Rewrite links inside a `.xml` document that resolve (via
/// `resolve`, from this doc) to `old_rel`, pointing at `new_rel`.
/// Covers link marks, @文档 mentions, `[[wikilink]]` text and
/// property relation lists. Returns new XML when changed.
pub fn rewrite_links_xml(
    xml: &str,
    resolve: &dyn Fn(&str) -> Option<String>,
    old_rel: &str,
    new_rel: &str,
) -> Option<String> {
    let mut doc = docxml::parse(xml).ok()?;
    let new_title = crate::index::title_of(new_rel);
    let new_no_ext = new_rel
        .strip_suffix(".md")
        .or_else(|| new_rel.strip_suffix(".xml"))
        .unwrap_or(new_rel);
    let mut changed = false;
    // Link marks + mentions.
    let map_changed = doc.map_links(&mut |href: &str| {
        if is_internal_href(href) && resolve(href).as_deref() == Some(old_rel) {
            Some(if href.contains('/') {
                new_no_ext.to_string()
            } else {
                new_title.clone()
            })
        } else {
            None
        }
    });
    changed |= map_changed;
    // [[wikilink]] in block text (single-run occurrences).
    crate::qdoc::model::each_block_mut(&mut doc.blocks, &mut |block: &mut Block| {
        if block.text.text.contains("[[") {
            let mut out = RichText::default();
            for (range, marks) in block.text.spans() {
                let seg = &block.text.text[range];
                let rewritten = rewrite_wikilinks(seg, resolve, old_rel, &new_title, new_no_ext);
                if rewritten != seg {
                    changed = true;
                }
                out.push(&rewritten, marks.clone());
            }
            block.text = out;
        }
    });
    // Property relation lists / link values in the YAML text.
    if let Some(yaml) = doc.props.clone() {
        let rewritten = rewrite_wikilinks(&yaml, resolve, old_rel, &new_title, new_no_ext);
        if rewritten != yaml {
            changed = true;
            doc.props = Some(rewritten);
        }
    }
    changed.then(|| docxml::serialize(&doc))
}

fn rewrite_wikilinks(
    text: &str,
    resolve: &dyn Fn(&str) -> Option<String>,
    old_rel: &str,
    new_title: &str,
    new_no_ext: &str,
) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("[[") {
        let after = &rest[at + 2..];
        let Some(end) = after.find("]]") else {
            break;
        };
        let inner = &after[..end];
        let (target_part, alias) = match inner.split_once('|') {
            Some((t, a)) => (t, Some(a)),
            None => (inner, None),
        };
        let (target, anchor) = match target_part.split_once('#') {
            Some((t, a)) => (t.trim(), Some(a)),
            None => (target_part.trim(), None),
        };
        out.push_str(&rest[..at]);
        if resolve(target).as_deref() == Some(old_rel) {
            let new_target = if target.contains('/') {
                new_no_ext.to_string()
            } else {
                new_title.to_string()
            };
            out.push_str("[[");
            out.push_str(&new_target);
            if let Some(a) = anchor {
                out.push('#');
                out.push_str(a);
            }
            if let Some(a) = alias {
                out.push('|');
                out.push_str(a);
            }
            out.push_str("]]");
        } else {
            out.push_str(&rest[at..at + 2 + end + 2]);
        }
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    out
}

/// Rewrite image/attachment sources inside a `.xml` document
/// (asset rename). `map` receives each source as written.
pub fn rewrite_sources_xml(xml: &str, map: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let mut doc = docxml::parse(xml).ok()?;
    let mut changed = false;
    doc.map_sources(|src| {
        let next = map(src);
        if next.is_some() {
            changed = true;
        }
        next
    });
    changed.then(|| docxml::serialize(&doc))
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = "<title>富文档演示</title>\n<properties>\n  <property name=\"status\">进行中</property>\n  <property name=\"priority\" type=\"number\">2</property>\n  <property name=\"due\" type=\"date\">2026-12-30</property>\n  <property name=\"tags\" type=\"list\"><item>项目</item><item>富文档</item></property>\n  <property name=\"aliases\" type=\"list\"><item>块编辑器演示</item></property>\n  <property name=\"任务\" type=\"list\"><item>[[任务/甲]]</item></property>\n</properties>\n<p>正文提到 [[双链与图谱]] 与 <a href=\"../知识库/双链与图谱.md\">链接</a> 和 <a href=\"https://example.com\">外链</a> #主题</p>\n<h1>一级</h1>\n<checkbox done=\"true\">已完成待办</checkbox>\n<checkbox done=\"false\">未完成待办 📅 2026-12-31</checkbox>\n<future-block data-x=\"1\">未知块</future-block>\n";

    #[test]
    fn extract_projects_searchable_markdown() {
        let ex = extract(XML).unwrap();
        assert_eq!(ex.title, "富文档演示");
        assert!(ex.projection.starts_with("---\n"), "{}", ex.projection);
        assert!(ex.projection.contains("# 富文档演示"));
        assert!(ex.projection.contains("- [x] 已完成待办"));
        assert!(ex.projection.contains("- [ ] 未完成待办 📅 2026-12-31"));
        assert_eq!(ex.headings.len(), 1);
        assert_eq!(ex.headings[0].text, "一级");
        assert!(ex.tags.contains(&"项目".to_string()));
        assert!(ex.tags.contains(&"主题".to_string()));
        assert_eq!(ex.aliases, vec!["块编辑器演示".to_string()]);
        assert_eq!(
            ex.props.get("status"),
            Some(&PropValue::Text("进行中".into()))
        );
        assert_eq!(ex.props.get("priority"), Some(&PropValue::Number(2.0)));
        assert_eq!(
            ex.props.get("due"),
            Some(&PropValue::Date("2026-12-30".into()))
        );
        let targets: Vec<&str> = ex.outlinks.iter().map(|l| l.target.as_str()).collect();
        assert!(targets.contains(&"双链与图谱"), "{targets:?}");
        assert!(targets.contains(&"../知识库/双链与图谱.md"), "{targets:?}");
        assert!(targets.contains(&"任务/甲"), "{targets:?}");
    }

    #[test]
    fn property_writeback_roundtrips_and_keeps_unknown() {
        let out =
            set_property_xml(XML, "status", Some(props::Value::Text("已完成".into()))).unwrap();
        assert!(out.contains("已完成"));
        assert!(out.contains("<future-block"), "unknown block kept: {out}");
        let ex = extract(&out).unwrap();
        assert_eq!(
            ex.props.get("status"),
            Some(&PropValue::Text("已完成".into()))
        );
        let out = set_property_xml(&out, "status", None).unwrap();
        assert!(!extract(&out).unwrap().props.contains_key("status"));
        // New property on a doc without <properties>.
        let out = set_property_xml(
            "<title>甲</title>\n<p>正文</p>\n",
            "due",
            Some(props::Value::Date("2027-01-01".into())),
        )
        .unwrap();
        assert_eq!(
            extract(&out).unwrap().props.get("due"),
            Some(&PropValue::Date("2027-01-01".into()))
        );
    }

    #[test]
    fn projection_edit_applies_todo_flip_and_props_only() {
        let before = extract(XML).unwrap().projection;
        let edited = before
            .replace("- [ ] 未完成待办", "- [x] 未完成待办")
            .replace("status: 进行中", "status: 已完成");
        let out = apply_projection_edit(XML, &edited).unwrap();
        assert!(out.contains("done=\"true\">未完成待办"), "{out}");
        assert_eq!(
            extract(&out).unwrap().props.get("status"),
            Some(&PropValue::Text("已完成".into()))
        );
        assert!(out.contains("<future-block"));
        // Body edits are rejected, never silently applied.
        let edited = before.replace("正文提到", "改过的正文");
        assert!(apply_projection_edit(XML, &edited).is_err());
        let edited = format!("{before}- [ ] 新增待办\n");
        assert!(apply_projection_edit(XML, &edited).is_err());
    }

    #[test]
    fn datatable_projection_line_and_source_rewrite() {
        let xml = "<title>t</title>\n<datatable src=\"项目/项目管理.sqlite\" table=\"项目管理\" view=\"表格\" height=\"320\"/>\n";
        let ex = extract(xml).unwrap();
        assert!(
            ex.projection.contains("多维表 项目管理 项目管理 表格"),
            "{}",
            ex.projection
        );
        // Asset rename rewrites the datatable src like an image's.
        let out = rewrite_sources_xml(xml, &|src| {
            (src == "项目/项目管理.sqlite").then(|| "项目/项目总表.sqlite".to_string())
        })
        .unwrap();
        assert!(out.contains("src=\"项目/项目总表.sqlite\""), "{out}");
        assert!(rewrite_sources_xml(xml, &|_| None).is_none());
    }

    #[test]
    fn rewrite_links_inside_xml() {
        let resolve = |t: &str| -> Option<String> {
            match t {
                "双链与图谱" | "../知识库/双链与图谱.md" => {
                    Some("知识库/双链与图谱.md".to_string())
                }
                "任务/甲" => Some("任务/甲.md".to_string()),
                _ => None,
            }
        };
        let out =
            rewrite_links_xml(XML, &resolve, "知识库/双链与图谱.md", "知识库/链接图谱.md").unwrap();
        assert!(out.contains("[[链接图谱]]"), "{out}");
        assert!(out.contains("href=\"知识库/链接图谱\""), "{out}");
        let out = rewrite_links_xml(XML, &resolve, "任务/甲.md", "任务/乙.md").unwrap();
        assert!(out.contains("[[任务/乙]]"), "{out}");
        assert!(rewrite_links_xml(XML, &resolve, "无关.md", "新.md").is_none());
    }
}
