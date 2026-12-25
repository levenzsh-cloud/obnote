//! Markdown → 富文档（.xml 块树）转换：供「用块编辑器打开当前笔记」
//! 生成副本。原 .md 文件永不改动——md→块→md 无法保真（注释、
//! 精确格式、HTML、脚注都会变样），所以块编辑只作用于副本，
//! 这是数据安全选择，设置页与状态栏都会写明。
//!
//! 覆盖常用构造：frontmatter（→ props 原样）、标题、段落、
//! 无序/有序/待办列表（缩进嵌套）、引用、callout、代码围栏、
//! 分割线、图片行、简单表格、行内粗/斜/删/代码/链接/双链。
//! 不能结构化的构造（HTML 块、脚注定义、嵌入）保留原文为代码/
//! 文本块并记入 warnings，字符不丢。

use crate::qdoc::model::{Block, BlockKind, Document, Marks, RichText, Table, TableCell};

pub struct Converted {
    pub doc: Document,
    /// 降级保留的构造说明（给用户看的中文短句，去重）。
    pub warnings: Vec<String>,
}

fn warn(warnings: &mut Vec<String>, msg: &str) {
    if !warnings.iter().any(|w| w == msg) {
        warnings.push(msg.to_string());
    }
}

/// 行内解析：**粗**、*斜*、_斜_、~~删~~、`代码`、[文](链)、[[双链]]。
/// 嵌套标记只处理一层（粗内斜等按字面保留），字符不丢。
pub fn parse_inline(s: &str) -> RichText {
    let mut out = RichText::default();
    let mut rest = s;
    let plain = Marks::default();
    while !rest.is_empty() {
        // 找最近的标记起点
        let mut best: Option<(usize, &str)> = None;
        for pat in ["**", "~~", "`", "[[", "](", "*", "_"] {
            if let Some(i) = rest.find(pat) {
                if best.map(|(b, _)| i < b).unwrap_or(true) {
                    best = Some((i, pat));
                }
            }
        }
        let Some((i, pat)) = best else {
            out.push(rest, plain.clone());
            break;
        };
        if pat == "](" {
            // 没有配对的 [ 在前面：按字面走过这个标记
            out.push(&rest[..i + 2], plain.clone());
            rest = &rest[i + 2..];
            continue;
        }
        if i > 0 {
            out.push(&rest[..i], plain.clone());
            rest = &rest[i..];
            continue;
        }
        // rest 以标记开头
        let after = &rest[pat.len()..];
        let close = match pat {
            "**" => after.find("**"),
            "~~" => after.find("~~"),
            "`" => after.find('`'),
            "[[" => after.find("]]"),
            "*" => after.find('*'),
            "_" => after.find('_'),
            _ => None,
        };
        match close {
            Some(j) if j > 0 => {
                let inner = &after[..j];
                let mut marks = Marks::default();
                match pat {
                    "**" => marks.bold = true,
                    "~~" => marks.strike = true,
                    "`" => marks.code = true,
                    "*" | "_" => marks.italic = true,
                    "[[" => {
                        // [[目标|显示]]：显示文本 + link=目标
                        let (target, label) = match inner.split_once('|') {
                            Some((t, l)) => (t.trim(), l.trim()),
                            None => (inner.trim(), inner.trim()),
                        };
                        marks.link = Some(target.to_string());
                        out.push(label, marks);
                        rest = &after[j + 2..];
                        continue;
                    }
                    _ => {}
                }
                out.push(inner, marks);
                rest = &after[j + pat.len()..];
            }
            _ => {
                // 无配对：字面保留
                out.push(pat, plain.clone());
                rest = after;
            }
        }
    }
    out
}

/// [文](链) 在 parse_inline 里单独处理太绕，这里先把链接改写成
/// 占位再解析？不——直接在段落层用正则式扫描替换为 [[链|文]]
/// 形式复用双链分支，http 链接同样保留为 link mark。
fn normalize_links(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(open) = rest.find('[') {
        // 跳过完整 [[…]] 双链（原样保留给 parse_inline）与 ![[ 嵌入
        if rest[open..].starts_with("[[") {
            match rest[open..].find("]]") {
                Some(end) => {
                    out.push_str(&rest[..open + end + 2]);
                    rest = &rest[open + end + 2..];
                }
                None => {
                    out.push_str(&rest[..open + 2]);
                    rest = &rest[open + 2..];
                }
            }
            continue;
        }
        if open > 0 && rest.as_bytes()[open - 1] == b'!' {
            out.push_str(&rest[..open + 1]);
            rest = &rest[open + 1..];
            continue;
        }
        let Some(close) = rest[open..].find("](") else {
            break;
        };
        let label = &rest[open + 1..open + close];
        let url_start = open + close + 2;
        let Some(url_end) = rest[url_start..].find(')') else {
            break;
        };
        let url = rest[url_start..url_start + url_end].trim();
        out.push_str(&rest[..open]);
        out.push_str(&format!("[[{url}|{label}]]"));
        rest = &rest[url_start + url_end + 1..];
    }
    out.push_str(rest);
    out
}

fn inline(s: &str) -> RichText {
    parse_inline(&normalize_links(s))
}

fn indent_of(line: &str) -> usize {
    let mut n = 0;
    for ch in line.chars() {
        match ch {
            ' ' => n += 1,
            '\t' => n += 4,
            _ => break,
        }
    }
    n
}

/// 列表项：返回 (kind, 内容)
fn list_item(trimmed: &str) -> Option<(BlockKind, &str)> {
    for pat in ["- [ ] ", "- [x] ", "- [X] ", "* [ ] ", "* [x] ", "* [X] "] {
        if let Some(rest) = trimmed.strip_prefix(pat) {
            return Some((
                BlockKind::Todo {
                    done: pat.contains("[x]") || pat.contains("[X]"),
                },
                rest,
            ));
        }
    }
    for pat in ["- ", "* ", "+ "] {
        if let Some(rest) = trimmed.strip_prefix(pat) {
            return Some((BlockKind::Bullet, rest));
        }
    }
    // 有序：数字. 或 数字)
    let digits: usize = trimmed.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 && digits <= 9 {
        let rest = &trimmed[digits..];
        if let Some(r) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
            let seq: u32 = trimmed[..digits].parse().unwrap_or(1);
            return Some((BlockKind::Ordered { seq: Some(seq) }, r));
        }
    }
    None
}

fn is_divider(trimmed: &str) -> bool {
    let t = trimmed.replace(' ', "");
    t.len() >= 3
        && (t.chars().all(|c| c == '-')
            || t.chars().all(|c| c == '*')
            || t.chars().all(|c| c == '_'))
}

fn table_row(line: &str) -> Vec<String> {
    line.trim()
        .trim_matches('|')
        .split('|')
        .map(|c| c.trim().to_string())
        .collect()
}

fn is_table_sep(line: &str) -> bool {
    let t = line.trim();
    t.contains('-') && t.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '))
}

/// 把 Markdown 文本转成块文档。`fallback_title` 是文件名（无扩展名）。
pub fn markdown_to_document(md: &str, fallback_title: &str) -> Converted {
    let mut warnings = Vec::new();
    let mut doc = Document::default();
    doc.blocks.clear();
    let mut body = md;

    // frontmatter → props 原样（YAML 文本就是 props 的真相形态）
    if let Some(rest) = body
        .strip_prefix("---\n")
        .or_else(|| body.strip_prefix("---\r\n"))
    {
        if let Some(end) = rest.find("\n---") {
            let yaml = &rest[..end];
            doc.props = Some(yaml.to_string());
            body = &rest[end + 4..];
            body = body.strip_prefix('\n').unwrap_or(body);
        }
    }

    let lines: Vec<&str> = body.lines().collect();
    let mut i = 0;
    // 列表嵌套栈：(indent, block) 待挂到父块 children
    let mut list_stack: Vec<(usize, Block)> = Vec::new();
    let flush_list = |doc: &mut Document, stack: &mut Vec<(usize, Block)>| {
        while let Some((_, block)) = stack.pop() {
            match stack.last_mut() {
                Some((_, parent)) => parent.children.push(block),
                None => doc.blocks.push(block),
            }
        }
    };

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();
        if trimmed.is_empty() {
            i += 1;
            continue;
        }
        // 代码围栏
        if let Some(fence) = trimmed
            .strip_prefix("```")
            .or_else(|| trimmed.strip_prefix("~~~"))
        {
            flush_list(&mut doc, &mut list_stack);
            let lang = fence.trim().to_string();
            let marker = if trimmed.starts_with("```") {
                "```"
            } else {
                "~~~"
            };
            let mut code = Vec::new();
            i += 1;
            while i < lines.len() && !lines[i].trim().starts_with(marker) {
                code.push(lines[i]);
                i += 1;
            }
            i += 1; // 跳过闭合围栏（或越界）
            doc.blocks.push(Block::new(
                BlockKind::Code {
                    lang,
                    caption: None,
                    wrap: false,
                    show_code: false,
                    raw: false,
                    lines: true,
                },
                RichText::plain(code.join("\n")),
            ));
            continue;
        }
        // 标题
        let hashes = trimmed.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(' ') {
            flush_list(&mut doc, &mut list_stack);
            let text = trimmed[hashes..].trim().trim_end_matches('#').trim();
            doc.blocks.push(Block::new(
                BlockKind::Heading {
                    level: hashes.min(6) as u8,
                    seq_auto: false,
                },
                inline(text),
            ));
            i += 1;
            continue;
        }
        if is_divider(trimmed) {
            flush_list(&mut doc, &mut list_stack);
            doc.blocks
                .push(Block::new(BlockKind::Divider, RichText::default()));
            i += 1;
            continue;
        }
        // 表格：当前行含 | 且下一行是分隔行
        if trimmed.contains('|') && i + 1 < lines.len() && is_table_sep(lines[i + 1]) {
            flush_list(&mut doc, &mut list_stack);
            let header = table_row(trimmed);
            let cols = header.len();
            let mut rows = vec![header];
            i += 2;
            while i < lines.len() && lines[i].contains('|') && !lines[i].trim().is_empty() {
                let mut row = table_row(lines[i]);
                row.resize(cols, String::new());
                rows.push(row);
                i += 1;
            }
            let table = Table {
                col_widths: vec![160.0; cols],
                header_rows: 1,
                header_col: false,
                caption: None,
                rows: rows
                    .into_iter()
                    .map(|row| {
                        row.into_iter()
                            .map(|cell| TableCell {
                                blocks: vec![Block::new(BlockKind::Text, inline(&cell))],
                                bg: None,
                                valign: None,
                                colspan: 1,
                                rowspan: 1,
                            })
                            .collect()
                    })
                    .collect(),
                nowrap: vec![],
            };
            doc.blocks
                .push(Block::new(BlockKind::Table(table), RichText::default()));
            continue;
        }
        // 引用 / callout（连续 > 行合并）
        if trimmed.starts_with('>') {
            flush_list(&mut doc, &mut list_stack);
            let mut parts = Vec::new();
            while i < lines.len() && lines[i].trim().starts_with('>') {
                parts.push(lines[i].trim().trim_start_matches('>').trim().to_string());
                i += 1;
            }
            let first = parts.first().cloned().unwrap_or_default();
            if let Some(rest) = first.strip_prefix("[!") {
                if let Some(end) = rest.find(']') {
                    let kind = rest[..end].trim().to_lowercase();
                    let title = rest[end + 1..].trim().trim_start_matches(['+', '-']).trim();
                    let mut text = if title.is_empty() {
                        kind.clone()
                    } else {
                        title.to_string()
                    };
                    let body_text = parts[1..].join("\n");
                    if !body_text.trim().is_empty() {
                        text.push('\n');
                        text.push_str(&body_text);
                    }
                    doc.blocks.push(Block::new(
                        BlockKind::Callout {
                            emoji: "💡".into(),
                            bg: None,
                            border: None,
                            text_color: None,
                            md: Some(kind),
                        },
                        inline(&text),
                    ));
                    continue;
                }
            }
            doc.blocks
                .push(Block::new(BlockKind::Quote, inline(&parts.join("\n"))));
            continue;
        }
        // 图片行 / 嵌入行
        if let Some(rest) = trimmed.strip_prefix("![[") {
            if let Some(end) = rest.find("]]") {
                flush_list(&mut doc, &mut list_stack);
                let target = rest[..end].split('|').next().unwrap_or("").trim();
                let lower = target.to_lowercase();
                if [".png", ".jpg", ".jpeg", ".gif", ".webp", ".svg"]
                    .iter()
                    .any(|e| lower.ends_with(e))
                {
                    doc.blocks.push(Block::new(
                        BlockKind::Image {
                            src_kind: "path".into(),
                            src: target.to_string(),
                            width: None,
                            height: None,
                            caption: None,
                            crop: None,
                            share: None,
                        },
                        RichText::default(),
                    ));
                } else {
                    warn(&mut warnings, "嵌入（![[…]]）保留为文本，未结构化");
                    doc.blocks.push(Block::text(trimmed));
                }
                i += 1;
                continue;
            }
        }
        if trimmed.starts_with("![") {
            if let Some(mid) = trimmed.find("](") {
                if trimmed.ends_with(')') {
                    flush_list(&mut doc, &mut list_stack);
                    let alt = &trimmed[2..mid];
                    let src = trimmed[mid + 2..trimmed.len() - 1].trim();
                    doc.blocks.push(Block::new(
                        BlockKind::Image {
                            src_kind: "path".into(),
                            src: src.to_string(),
                            width: None,
                            height: None,
                            caption: if alt.is_empty() {
                                None
                            } else {
                                Some(alt.to_string())
                            },
                            crop: None,
                            share: None,
                        },
                        RichText::default(),
                    ));
                    i += 1;
                    continue;
                }
            }
        }
        // HTML 块：原文保留为 raw 代码块
        if trimmed.starts_with('<') && !trimmed.starts_with("<!--") {
            flush_list(&mut doc, &mut list_stack);
            warn(&mut warnings, "HTML 块保留原文，未结构化");
            let mut html = vec![line];
            i += 1;
            while i < lines.len() && !lines[i].trim().is_empty() {
                html.push(lines[i]);
                i += 1;
            }
            doc.blocks.push(Block::new(
                BlockKind::Code {
                    lang: "html".into(),
                    caption: None,
                    wrap: false,
                    show_code: false,
                    raw: true,
                    lines: false,
                },
                RichText::plain(html.join("\n")),
            ));
            continue;
        }
        if trimmed.starts_with("<!--") {
            warn(&mut warnings, "HTML 注释未带入副本");
            i += 1;
            continue;
        }
        if trimmed.starts_with("[^") && trimmed.contains("]:") {
            warn(&mut warnings, "脚注定义保留为文本，未结构化");
        }
        // 列表项（带缩进嵌套）
        if let Some((kind, content)) = list_item(trimmed) {
            let indent = indent_of(line);
            let block = Block::new(kind, inline(content.trim()));
            while let Some((top_indent, _)) = list_stack.last() {
                if *top_indent >= indent {
                    let (_, done) = list_stack.pop().unwrap();
                    match list_stack.last_mut() {
                        Some((_, parent)) => parent.children.push(done),
                        None => doc.blocks.push(done),
                    }
                } else {
                    break;
                }
            }
            list_stack.push((indent, block));
            i += 1;
            continue;
        }
        // 普通段落：连续非空行合并（遇到结构行停）
        flush_list(&mut doc, &mut list_stack);
        let mut parts = vec![trimmed.to_string()];
        i += 1;
        while i < lines.len() {
            let next = lines[i].trim();
            if next.is_empty()
                || next.starts_with('#')
                || next.starts_with('>')
                || next.starts_with("```")
                || next.starts_with("~~~")
                || is_divider(next)
                || list_item(next).is_some()
            {
                break;
            }
            parts.push(next.to_string());
            i += 1;
        }
        doc.blocks
            .push(Block::new(BlockKind::Text, inline(&parts.join(" "))));
    }
    flush_list(&mut doc, &mut list_stack);

    // 标题：首块是 H1 就用它（并移除，避免与页标题重复），否则文件名
    let first_is_h1 = matches!(
        doc.blocks.first().map(|b| &b.kind),
        Some(BlockKind::Heading { level: 1, .. })
    );
    if first_is_h1 {
        let h1 = doc.blocks.remove(0);
        doc.title = h1.text;
    } else {
        doc.title = RichText::plain(fallback_title);
    }
    if doc.blocks.is_empty() {
        doc.blocks.push(Block::text(""));
    }
    Converted { doc, warnings }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_common_constructs() {
        let md = "---\nstatus: 进行中\ntags: [a]\n---\n# 标题一\n\n正文 **粗** 与 [[双链|显示]] 和 [站](https://example.com)。\n\n- 甲\n  - 乙\n- [x] 完成\n\n> [!tip] 提示\n> 内容\n\n```rust\nfn main() {}\n```\n\n| A | B |\n|---|---|\n| 1 | 2 |\n";
        let out = markdown_to_document(md, "文件名");
        assert_eq!(out.doc.title.text, "标题一");
        assert_eq!(out.doc.props.as_deref(), Some("status: 进行中\ntags: [a]"));
        let kinds: Vec<String> = out
            .doc
            .blocks
            .iter()
            .map(|b| {
                format!("{:?}", b.kind)
                    .split([' ', '{', '('])
                    .next()
                    .unwrap()
                    .to_string()
            })
            .collect();
        assert_eq!(
            kinds,
            ["Text", "Bullet", "Todo", "Callout", "Code", "Table"]
        );
        // 嵌套：乙是甲的 children
        assert_eq!(out.doc.blocks[1].children.len(), 1);
        assert_eq!(out.doc.blocks[1].children[0].text.text, "乙");
        // 行内标记
        let para = &out.doc.blocks[0].text;
        assert!(para.text.contains("粗"));
        assert!(para.runs.iter().any(|r| r.marks.bold));
        assert!(para
            .runs
            .iter()
            .any(|r| r.marks.link.as_deref() == Some("双链")));
        assert!(para
            .runs
            .iter()
            .any(|r| r.marks.link.as_deref() == Some("https://example.com")));
    }

    #[test]
    fn degradation_keeps_characters_and_warns() {
        let md = "正文\n\n<div>html</div>\n\n![[别的笔记]]\n";
        let out = markdown_to_document(md, "x");
        assert_eq!(out.doc.title.text, "x");
        assert!(!out.warnings.is_empty());
        let all: String = out
            .doc
            .blocks
            .iter()
            .map(|b| b.text.text.clone())
            .collect::<Vec<_>>()
            .join("|");
        assert!(all.contains("<div>html</div>"));
        assert!(all.contains("![[别的笔记]]"));
    }

    #[test]
    fn empty_and_title_only() {
        let out = markdown_to_document("", "空笔记");
        assert_eq!(out.doc.title.text, "空笔记");
        assert_eq!(out.doc.blocks.len(), 1);
    }
}
