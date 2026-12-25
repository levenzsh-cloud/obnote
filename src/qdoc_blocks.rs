//! Plugin/Agent block addressing for `.xml` rich documents
//! (apiVersion 1.1: `editor.getBlocks/insertBlock/updateBlock/
//! deleteBlock/moveBlock`, MCP `doc.*` mirrors).
//!
//! Block ids are *path* ids: dot-joined child indices from the
//! document root (`"0"`, `"0.2"`, `"3.1.0"`). The in-memory
//! [`BlockId`] is not persisted in DocxXML, so a path is the only
//! deterministic address a plugin can hold across calls. Paths
//! shift when siblings are inserted/deleted/moved — callers should
//! re-read `getBlocks` after a write (the write result carries the
//! affected block's new path).
//!
//! Table cells: a table block's children in the JSON tree are the
//! cell blocks flattened in row-major slot order; a cell block's
//! path is `<table>.<slot>.<index-in-cell>` and its `props.cell`
//! is `[row, col]`.
//!
//! Safety: unknown (`Raw`) and unmodeled blocks (board, dataTable,
//! html, countdown, file, embed, subPageList, image, table) are
//! read-only through this API — update/delete/move of a block whose
//! subtree contains one is refused (`readonly_block`), so a plugin
//! can never silently destroy content it cannot model. Text is
//! capped; writes are whole-document serializations the caller
//! lands atomically (see `Effect::BlockWrite`).

use serde_json::{json, Value};

use crate::qdoc::docxml;
use crate::qdoc::model::{Block, BlockKind, Document, RichText};

/// Max characters in one block's text via this API.
pub const MAX_BLOCK_TEXT_CHARS: usize = 20_000;
/// Max blocks in one insert spec (including nested children).
pub const MAX_INSERT_BLOCKS: usize = 200;
/// Max nesting depth of an insert spec.
pub const MAX_INSERT_DEPTH: usize = 5;

#[derive(Debug, Clone, PartialEq)]
pub struct BlockError {
    pub code: &'static str,
    pub message: String,
}

impl BlockError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        BlockError {
            code,
            message: message.into(),
        }
    }
    fn invalid(message: impl Into<String>) -> Self {
        Self::new("invalid_block", message)
    }
    fn not_found(id: &str) -> Self {
        Self::new(
            "block_not_found",
            format!("块不存在：{id}（路径 id，写后请重新 getBlocks）"),
        )
    }
    fn readonly(what: &str) -> Self {
        Self::new(
            "readonly_block",
            format!("{what} 是未知/未建模块，插件 API 只读，拒绝改写以免丢数据"),
        )
    }
}

type BResult<T> = Result<T, BlockError>;

fn parse_doc(xml: &str) -> BResult<Document> {
    docxml::parse(xml)
        .map_err(|e| BlockError::new("invalid_document", format!("富文档解析失败：{e:#}")))
}

/// Stable type name for the JSON tree.
pub fn type_name(kind: &BlockKind) -> &'static str {
    match kind {
        BlockKind::Text => "text",
        BlockKind::Heading { .. } => "heading",
        BlockKind::Bullet => "bullet",
        BlockKind::Ordered { .. } => "ordered",
        BlockKind::Todo { .. } => "todo",
        BlockKind::Code { .. } => "code",
        BlockKind::Quote => "quote",
        BlockKind::Callout { .. } => "callout",
        BlockKind::Divider => "divider",
        BlockKind::Image { .. } => "image",
        BlockKind::Table(_) => "table",
        BlockKind::Grid => "grid",
        BlockKind::Column { .. } => "column",
        BlockKind::SubPageList => "subPageList",
        BlockKind::Html(_) => "html",
        BlockKind::Countdown(_) => "countdown",
        BlockKind::File(_) => "file",
        BlockKind::Embed { .. } => "embed",
        BlockKind::Board(_) => "board",
        BlockKind::DataTable(_) => "dataTable",
        BlockKind::Raw { .. } => "raw",
    }
}

/// Blocks a plugin may not update/delete/move (directly or via an
/// ancestor): content the API cannot model must never be destroyed
/// by a write it cannot see. Structural containers (grid/quote/
/// callout) are writable when their subtree is clean; a column is
/// structural only (insert into it, don't move/delete it).
fn is_readonly(kind: &BlockKind) -> bool {
    matches!(
        kind,
        BlockKind::Raw { .. }
            | BlockKind::Board(_)
            | BlockKind::DataTable(_)
            | BlockKind::Html(_)
            | BlockKind::Countdown(_)
            | BlockKind::File(_)
            | BlockKind::Embed { .. }
            | BlockKind::SubPageList
            | BlockKind::Image { .. }
            | BlockKind::Table(_)
            | BlockKind::Column { .. }
    )
}

fn subtree_readonly(block: &Block) -> Option<&'static str> {
    if is_readonly(&block.kind) {
        return Some(type_name(&block.kind));
    }
    for child in &block.children {
        if let Some(t) = subtree_readonly(child) {
            return Some(t);
        }
    }
    if let BlockKind::Table(t) = &block.kind {
        for cell in t.rows.iter().flatten() {
            for child in &cell.blocks {
                if let Some(t) = subtree_readonly(child) {
                    return Some(t);
                }
            }
        }
    }
    None
}

fn props_json(block: &Block) -> Value {
    match &block.kind {
        BlockKind::Heading { level, .. } => json!({ "level": level }),
        BlockKind::Todo { done } => json!({ "done": done }),
        BlockKind::Ordered { seq } => json!({ "seq": seq }),
        BlockKind::Code { lang, .. } => json!({ "lang": lang }),
        BlockKind::Callout { emoji, .. } => json!({ "emoji": emoji }),
        BlockKind::Image { src, caption, .. } => json!({ "src": src, "caption": caption }),
        BlockKind::Column { ratio } => json!({ "ratio": ratio }),
        BlockKind::Table(t) => json!({
            "rows": t.rows.len(),
            "cols": t.ncols(),
            "headerRows": t.header_rows,
        }),
        BlockKind::Raw { tag, .. } => json!({ "tag": tag }),
        _ => json!({}),
    }
}

fn block_json(block: &Block, path: &str) -> Value {
    let mut children: Vec<Value> = Vec::new();
    if let BlockKind::Table(t) = &block.kind {
        let ncols = t.ncols().max(1);
        for (slot, cell) in t.rows.iter().flatten().enumerate() {
            for (i, child) in cell.blocks.iter().enumerate() {
                let mut node = block_json(child, &format!("{path}.{slot}.{i}"));
                node["props"]["cell"] = json!([slot / ncols, slot % ncols]);
                children.push(node);
            }
        }
    } else {
        for (i, child) in block.children.iter().enumerate() {
            children.push(block_json(child, &format!("{path}.{i}")));
        }
    }
    json!({
        "id": path,
        "type": type_name(&block.kind),
        "text": block.text.plain_text(),
        "props": props_json(block),
        "readonly": is_readonly(&block.kind),
        "children": children,
    })
}

/// `editor.getBlocks` result for one `.xml` document.
pub fn blocks_json(xml: &str) -> BResult<Value> {
    let doc = parse_doc(xml)?;
    Ok(json!({
        "title": doc.title.plain_text(),
        "blocks": doc.blocks.iter().enumerate()
            .map(|(i, b)| block_json(b, &i.to_string()))
            .collect::<Vec<_>>(),
    }))
}

// ---------------------------------------------------------------------------
// Path addressing
// ---------------------------------------------------------------------------

fn parse_path(id: &str) -> BResult<Vec<usize>> {
    if id.is_empty() {
        return Err(BlockError::invalid("块 id 不能为空"));
    }
    id.split('.')
        .map(|seg| {
            seg.parse::<usize>()
                .map_err(|_| BlockError::invalid(format!("块 id 格式错误：{id}")))
        })
        .collect()
}

fn path_str(path: &[usize]) -> String {
    path.iter()
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join(".")
}

fn block_ref<'a>(blocks: &'a [Block], path: &[usize]) -> Option<&'a Block> {
    let (first, rest) = path.split_first()?;
    let block = blocks.get(*first)?;
    if rest.is_empty() {
        return Some(block);
    }
    if let BlockKind::Table(t) = &block.kind {
        let (slot, inner) = rest.split_first()?;
        let cell = t.rows.iter().flatten().nth(*slot)?;
        return block_ref(&cell.blocks, inner);
    }
    block_ref(&block.children, rest)
}

fn block_mut<'a>(blocks: &'a mut [Block], path: &[usize]) -> Option<&'a mut Block> {
    let (first, rest) = path.split_first()?;
    let block = blocks.get_mut(*first)?;
    if rest.is_empty() {
        return Some(block);
    }
    if matches!(block.kind, BlockKind::Table(_)) {
        let (slot, inner) = rest.split_first()?;
        let BlockKind::Table(t) = &mut block.kind else {
            unreachable!()
        };
        let cell = t.rows.iter_mut().flatten().nth(*slot)?;
        return block_mut(&mut cell.blocks, inner);
    }
    block_mut(&mut block.children, rest)
}

/// The `Vec<Block>` identified by a list path: `[]` = document root,
/// `[.., i]` = children of block `i`, `[.., table, slot]` = that
/// table cell's blocks (decided by the parent block's kind).
fn list_mut<'a>(doc: &'a mut Document, list_path: &[usize]) -> Option<&'a mut Vec<Block>> {
    if list_path.is_empty() {
        return Some(&mut doc.blocks);
    }
    // A table cell list is two segments past the table block.
    if list_path.len() >= 2 {
        let (parent_path, last) = list_path.split_at(list_path.len() - 1);
        if let Some(parent) = block_ref(&doc.blocks, parent_path) {
            if matches!(parent.kind, BlockKind::Table(_)) {
                let slot = last[0];
                let table = block_mut(&mut doc.blocks, parent_path)?;
                let BlockKind::Table(t) = &mut table.kind else {
                    unreachable!()
                };
                let cell = t.rows.iter_mut().flatten().nth(slot)?;
                return Some(&mut cell.blocks);
            }
        }
    }
    let parent = block_mut(&mut doc.blocks, list_path)?;
    Some(&mut parent.children)
}

/// List path + index addressing the block at `path`.
fn parent_list_of(path: &[usize]) -> (Vec<usize>, usize) {
    let (last, parent) = path.split_last().expect("non-empty path");
    (parent.to_vec(), *last)
}

// ---------------------------------------------------------------------------
// Block spec (insert / type conversion)
// ---------------------------------------------------------------------------

fn check_text(text: &str) -> BResult<()> {
    if text.chars().count() > MAX_BLOCK_TEXT_CHARS {
        return Err(BlockError::invalid(format!(
            "块文本超过 {MAX_BLOCK_TEXT_CHARS} 字符上限"
        )));
    }
    Ok(())
}

fn kind_from_spec(spec: &Value, existing: Option<&BlockKind>) -> BResult<BlockKind> {
    let ty = spec.get("type").and_then(|t| t.as_str()).unwrap_or("text");
    let props = spec.get("props").cloned().unwrap_or_else(|| json!({}));
    let level = props
        .get("level")
        .and_then(|v| v.as_u64())
        .unwrap_or(1)
        .clamp(1, 6) as u8;
    let done = props.get("done").and_then(|v| v.as_bool()).unwrap_or(false);
    let lang = props
        .get("lang")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .chars()
        .take(32)
        .collect::<String>();
    Ok(match ty {
        "text" => BlockKind::Text,
        "heading" => BlockKind::Heading {
            level,
            seq_auto: false,
        },
        "bullet" => BlockKind::Bullet,
        "ordered" => BlockKind::Ordered { seq: None },
        "todo" => BlockKind::Todo { done },
        "code" => match existing {
            // Converting to code keeps an existing code block's
            // display options; only the language may change.
            Some(BlockKind::Code {
                caption,
                wrap,
                show_code,
                raw,
                lines,
                ..
            }) => BlockKind::Code {
                lang,
                caption: caption.clone(),
                wrap: *wrap,
                show_code: *show_code,
                raw: *raw,
                lines: *lines,
            },
            _ => BlockKind::code(lang),
        },
        "quote" => BlockKind::Quote,
        "callout" => BlockKind::Callout {
            emoji: props
                .get("emoji")
                .and_then(|v| v.as_str())
                .unwrap_or("💡")
                .chars()
                .take(8)
                .collect(),
            bg: None,
            border: None,
            text_color: None,
            md: None,
        },
        "divider" => BlockKind::Divider,
        other => {
            return Err(BlockError::invalid(format!(
                "不支持的块类型 {other}（可写：text/heading/bullet/ordered/todo/code/quote/callout/divider）"
            )))
        }
    })
}

fn block_from_spec(spec: &Value, depth: usize, budget: &mut usize) -> BResult<Block> {
    if depth > MAX_INSERT_DEPTH {
        return Err(BlockError::invalid(format!(
            "插入块嵌套超过 {MAX_INSERT_DEPTH} 层"
        )));
    }
    *budget = budget
        .checked_sub(1)
        .ok_or_else(|| BlockError::invalid(format!("一次插入超过 {MAX_INSERT_BLOCKS} 个块")))?;
    let kind = kind_from_spec(spec, None)?;
    let text = spec.get("text").and_then(|t| t.as_str()).unwrap_or("");
    check_text(text)?;
    let mut children: Vec<Block> = Vec::new();
    if let Some(kids) = spec.get("children").and_then(|c| c.as_array()) {
        for kid in kids {
            children.push(block_from_spec(kid, depth + 1, budget)?);
        }
    }
    // Quote/callout hold their text in a child paragraph.
    if matches!(kind, BlockKind::Quote | BlockKind::Callout { .. }) {
        if children.is_empty() {
            children.push(Block::text(text));
        }
        return Ok(Block::new(kind, RichText::default()).with_children(children));
    }
    if matches!(kind, BlockKind::Divider) && !text.is_empty() {
        return Err(BlockError::invalid("divider 块没有文本"));
    }
    Ok(Block::new(kind, RichText::plain(text)).with_children(children))
}

// ---------------------------------------------------------------------------
// Operations. `op` is the JSON the plugin/MCP caller sent, tagged by
// `kind`: insert / update / delete / move (host method names map
// 1:1). Returns (new xml, human summary, result json).
// ---------------------------------------------------------------------------

fn truncate(s: &str, n: usize) -> String {
    let mut out: String = s.chars().take(n).collect();
    if s.chars().count() > n {
        out.push('…');
    }
    out
}

fn type_label(ty: &str) -> &'static str {
    match ty {
        "text" => "文本",
        "heading" => "标题",
        "bullet" => "列表项",
        "ordered" => "有序项",
        "todo" => "待办",
        "code" => "代码",
        "quote" => "引用",
        "callout" => "高亮块",
        "divider" => "分割线",
        _ => "块",
    }
}

/// Resolve where an insert/move lands: (list path, index).
/// `afterId`/`beforeId` = sibling of that block; `parentId` (+
/// optional `index`) = child of that block; neither = document end.
fn landing(doc: &Document, params: &Value) -> BResult<(Vec<usize>, usize)> {
    if let Some(after) = params.get("afterId").and_then(|v| v.as_str()) {
        let path = parse_path(after)?;
        if block_ref(&doc.blocks, &path).is_none() {
            return Err(BlockError::not_found(after));
        }
        let (list, idx) = parent_list_of(&path);
        return Ok((list, idx + 1));
    }
    if let Some(before) = params.get("beforeId").and_then(|v| v.as_str()) {
        let path = parse_path(before)?;
        if block_ref(&doc.blocks, &path).is_none() {
            return Err(BlockError::not_found(before));
        }
        let (list, idx) = parent_list_of(&path);
        return Ok((list, idx));
    }
    if let Some(parent) = params.get("parentId").and_then(|v| v.as_str()) {
        let path = parse_path(parent)?;
        let block = block_ref(&doc.blocks, &path).ok_or_else(|| BlockError::not_found(parent))?;
        match &block.kind {
            BlockKind::Quote | BlockKind::Callout { .. } | BlockKind::Column { .. } => {}
            k if k.nests() => {}
            BlockKind::Grid => {
                return Err(BlockError::invalid(
                    "不能直接插入分栏容器，请插入到某一列（column）内",
                ))
            }
            BlockKind::Table(_) => {
                return Err(BlockError::invalid(
                    "不能插入表格块本身，请以 afterId/beforeId 定位到单元格内的块",
                ))
            }
            other => {
                return Err(BlockError::invalid(format!(
                    "{} 块不能容纳子块",
                    type_name(other)
                )))
            }
        }
        let index = params
            .get("index")
            .and_then(|v| v.as_u64())
            .map(|i| i as usize)
            .unwrap_or(usize::MAX);
        return Ok((path, index));
    }
    Ok((Vec::new(), usize::MAX))
}

pub fn apply_op(xml: &str, op: &Value) -> BResult<(String, String, Value)> {
    let mut doc = parse_doc(xml)?;
    let kind = op.get("kind").and_then(|k| k.as_str()).unwrap_or("");
    let (summary, result) = match kind {
        "insert" => {
            let spec = op.get("block").cloned().unwrap_or_else(|| op.clone());
            let mut budget = MAX_INSERT_BLOCKS;
            let block = block_from_spec(&spec, 0, &mut budget)?;
            let label = type_label(type_name(&block.kind));
            let preview = truncate(&block.text.plain_text(), 30);
            let (list_path, index) = landing(&doc, op)?;
            let list = list_mut(&mut doc, &list_path)
                .ok_or_else(|| BlockError::invalid("插入位置不存在"))?;
            let index = index.min(list.len());
            list.insert(index, block);
            let mut new_path = list_path.clone();
            new_path.push(index);
            (
                format!("插入{label}块「{preview}」"),
                json!({ "id": path_str(&new_path) }),
            )
        }
        "update" => {
            let id = op.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let path = parse_path(id)?;
            let block =
                block_mut(&mut doc.blocks, &path).ok_or_else(|| BlockError::not_found(id))?;
            if is_readonly(&block.kind) {
                return Err(BlockError::readonly(type_name(&block.kind)));
            }
            if let Some(ty) = op.get("type").and_then(|t| t.as_str()) {
                let writable = matches!(
                    block.kind,
                    BlockKind::Text
                        | BlockKind::Heading { .. }
                        | BlockKind::Bullet
                        | BlockKind::Ordered { .. }
                        | BlockKind::Todo { .. }
                        | BlockKind::Code { .. }
                        | BlockKind::Divider
                );
                if !writable {
                    return Err(BlockError::invalid(format!(
                        "{} 块不能转换类型（容器块请改其子块）",
                        type_name(&block.kind)
                    )));
                }
                if matches!(ty, "quote" | "callout") {
                    return Err(BlockError::invalid(
                        "不能把文本块转换成引用/高亮块（请 insert 新块后 delete 旧块）",
                    ));
                }
                let spec = json!({ "type": ty, "props": op.get("props").cloned().unwrap_or_else(|| json!({})) });
                block.kind = kind_from_spec(&spec, Some(&block.kind.clone()))?;
            } else if let Some(props) = op.get("props") {
                // Props-only update on the existing kind.
                match &mut block.kind {
                    BlockKind::Todo { done } => {
                        if let Some(d) = props.get("done").and_then(|v| v.as_bool()) {
                            *done = d;
                        }
                    }
                    BlockKind::Heading { level, .. } => {
                        if let Some(l) = props.get("level").and_then(|v| v.as_u64()) {
                            *level = l.clamp(1, 6) as u8;
                        }
                    }
                    BlockKind::Code { lang, .. } => {
                        if let Some(l) = props.get("lang").and_then(|v| v.as_str()) {
                            *lang = l.chars().take(32).collect();
                        }
                    }
                    _ => {}
                }
            }
            if let Some(text) = op.get("text").and_then(|t| t.as_str()) {
                if matches!(block.kind, BlockKind::Divider) {
                    return Err(BlockError::invalid("divider 块没有文本"));
                }
                if !block.kind.has_text() {
                    return Err(BlockError::invalid(format!(
                        "{} 块没有自身文本（请改其子块）",
                        type_name(&block.kind)
                    )));
                }
                check_text(text)?;
                // Plain-text replacement: inline marks reset
                // (documented in the SDK).
                block.text = RichText::plain(text);
            }
            let preview = truncate(&block.text.plain_text(), 30);
            (
                format!("更新{}块「{preview}」", type_label(type_name(&block.kind))),
                json!({ "id": id }),
            )
        }
        "delete" => {
            let id = op.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let path = parse_path(id)?;
            let block = block_ref(&doc.blocks, &path).ok_or_else(|| BlockError::not_found(id))?;
            if let Some(t) = subtree_readonly(block) {
                return Err(BlockError::readonly(t));
            }
            let preview = truncate(&block.text.plain_text(), 30);
            let label = type_label(type_name(&block.kind));
            let (list_path, index) = parent_list_of(&path);
            let list = list_mut(&mut doc, &list_path).ok_or_else(|| BlockError::not_found(id))?;
            list.remove(index);
            if doc.blocks.is_empty() {
                doc.blocks.push(Block::text(""));
            }
            (format!("删除{label}块「{preview}」"), json!({ "id": id }))
        }
        "move" => {
            let id = op.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let path = parse_path(id)?;
            let block = block_ref(&doc.blocks, &path).ok_or_else(|| BlockError::not_found(id))?;
            if let Some(t) = subtree_readonly(block) {
                return Err(BlockError::readonly(t));
            }
            let preview = truncate(&block.text.plain_text(), 30);
            // Landing must not be inside the moved subtree.
            for key in ["afterId", "beforeId", "parentId"] {
                if let Some(target) = op.get(key).and_then(|v| v.as_str()) {
                    let tpath = parse_path(target)?;
                    if tpath.len() > path.len() && tpath[..path.len()] == path[..] {
                        return Err(BlockError::invalid("不能把块移动到自己的子块里"));
                    }
                    if tpath == path && key != "parentId" {
                        return Err(BlockError::invalid("移动目标不能是块自身"));
                    }
                }
            }
            let (list_path, mut index) = landing(&doc, op)?;
            let (src_list, src_index) = parent_list_of(&path);
            let moved = {
                let list =
                    list_mut(&mut doc, &src_list).ok_or_else(|| BlockError::not_found(id))?;
                list.remove(src_index)
            };
            if list_path == src_list && src_index < index {
                index -= 1;
            }
            let list = list_mut(&mut doc, &list_path)
                .ok_or_else(|| BlockError::invalid("移动位置不存在"))?;
            let index = index.min(list.len());
            list.insert(index, moved);
            if doc.blocks.is_empty() {
                doc.blocks.push(Block::text(""));
            }
            let mut new_path = list_path.clone();
            new_path.push(index);
            (
                format!("移动块「{preview}」到 {}", path_str(&new_path)),
                json!({ "id": path_str(&new_path) }),
            )
        }
        other => {
            return Err(BlockError::invalid(format!(
                "未知块操作 {other}（insert/update/delete/move）"
            )))
        }
    };
    Ok((docxml::serialize(&doc), summary, result))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = "<title>演示</title>\n<h1>标题</h1>\n<p>第一段</p>\n<checkbox done=\"false\">待办一</checkbox>\n<blockquote><p>引用内</p></blockquote>\n<future-block x=\"1\">未知</future-block>\n";

    #[test]
    fn get_blocks_tree_with_path_ids() {
        let v = blocks_json(DOC).unwrap();
        assert_eq!(v["title"], "演示");
        let blocks = v["blocks"].as_array().unwrap();
        assert_eq!(blocks.len(), 5);
        assert_eq!(blocks[0]["type"], "heading");
        assert_eq!(blocks[0]["props"]["level"], 1);
        assert_eq!(blocks[2]["type"], "todo");
        assert_eq!(blocks[2]["props"]["done"], false);
        assert_eq!(blocks[3]["children"][0]["id"], "3.0");
        assert_eq!(blocks[3]["children"][0]["text"], "引用内");
        assert_eq!(blocks[4]["type"], "raw");
        assert_eq!(blocks[4]["readonly"], true);
    }

    #[test]
    fn insert_update_delete_move_roundtrip() {
        // Insert a todo after block 1, check it lands + reparses.
        let (xml, summary, result) = apply_op(
            DOC,
            &json!({"kind":"insert","afterId":"1","block":{"type":"todo","text":"新待办"}}),
        )
        .unwrap();
        assert!(summary.contains("插入待办块"));
        assert_eq!(result["id"], "2");
        let v = blocks_json(&xml).unwrap();
        assert_eq!(v["blocks"][2]["text"], "新待办");
        // Unknown block survives verbatim.
        assert!(xml.contains("<future-block x=\"1\">未知</future-block>"));

        // Update text + done, convert to bullet.
        let (xml, _, _) = apply_op(
            &xml,
            &json!({"kind":"update","id":"2","text":"改过的待办","props":{"done":true}}),
        )
        .unwrap();
        let v = blocks_json(&xml).unwrap();
        assert_eq!(v["blocks"][2]["text"], "改过的待办");
        assert_eq!(v["blocks"][2]["props"]["done"], true);

        // Move it to the top.
        let (xml, _, result) =
            apply_op(&xml, &json!({"kind":"move","id":"2","beforeId":"0"})).unwrap();
        assert_eq!(result["id"], "0");
        let v = blocks_json(&xml).unwrap();
        assert_eq!(v["blocks"][0]["text"], "改过的待办");

        // Delete it; document keeps the rest.
        let (xml, _, _) = apply_op(&xml, &json!({"kind":"delete","id":"0"})).unwrap();
        let v = blocks_json(&xml).unwrap();
        assert_eq!(v["blocks"][0]["type"], "heading");
    }

    #[test]
    fn readonly_and_invalid_ops_refused() {
        // Raw block (id 4) cannot be updated/deleted/moved.
        for op in [
            json!({"kind":"update","id":"4","text":"x"}),
            json!({"kind":"delete","id":"4"}),
            json!({"kind":"move","id":"4","beforeId":"0"}),
        ] {
            let err = apply_op(DOC, &op).unwrap_err();
            assert_eq!(err.code, "readonly_block", "{op}");
        }
        // Missing block / bad id / oversize text / unknown type.
        assert_eq!(
            apply_op(DOC, &json!({"kind":"delete","id":"99"}))
                .unwrap_err()
                .code,
            "block_not_found"
        );
        assert_eq!(
            apply_op(DOC, &json!({"kind":"delete","id":"a.b"}))
                .unwrap_err()
                .code,
            "invalid_block"
        );
        let big = "字".repeat(MAX_BLOCK_TEXT_CHARS + 1);
        assert_eq!(
            apply_op(
                DOC,
                &json!({"kind":"insert","block":{"type":"text","text":big}})
            )
            .unwrap_err()
            .code,
            "invalid_block"
        );
        assert_eq!(
            apply_op(
                DOC,
                &json!({"kind":"insert","block":{"type":"board","text":""}})
            )
            .unwrap_err()
            .code,
            "invalid_block"
        );
        // Move into own subtree refused.
        assert_eq!(
            apply_op(DOC, &json!({"kind":"move","id":"3","parentId":"3.0"}))
                .unwrap_err()
                .code,
            "invalid_block"
        );
    }

    #[test]
    fn insert_into_container_and_table_cell_addressing() {
        // Insert into the quote (id 3).
        let (xml, _, result) = apply_op(
            DOC,
            &json!({"kind":"insert","parentId":"3","block":{"type":"text","text":"引用第二段"}}),
        )
        .unwrap();
        assert_eq!(result["id"], "3.1");
        let v = blocks_json(&xml).unwrap();
        assert_eq!(v["blocks"][3]["children"][1]["text"], "引用第二段");

        // Table cell blocks are addressable and editable.
        let table_doc =
            "<title>t</title>\n<table><tr><td><p>甲</p></td><td><p>乙</p></td></tr></table>\n";
        let v = blocks_json(table_doc).unwrap();
        let cell = &v["blocks"][0]["children"][1];
        assert_eq!(cell["id"], "0.1.0");
        assert_eq!(cell["props"]["cell"], json!([0, 1]));
        let (xml, _, _) = apply_op(
            table_doc,
            &json!({"kind":"update","id":"0.1.0","text":"乙改"}),
        )
        .unwrap();
        assert!(xml.contains("乙改"));
        // The table itself is readonly.
        assert_eq!(
            apply_op(table_doc, &json!({"kind":"delete","id":"0"}))
                .unwrap_err()
                .code,
            "readonly_block"
        );
    }
}
